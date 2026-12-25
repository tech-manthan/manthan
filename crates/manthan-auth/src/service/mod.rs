//! [`AuthService`]: the one implementation of [`Auth`] and [`Accounts`].
//!
//! Lock order, outermost first: login turn, session family, admin changes, user. Work that revokes
//! a user's credentials and work that creates new ones both hold the user lock, so nothing created
//! from an old password or session survives the revocation.

mod device;
mod email;
mod invites;
mod keys;
mod login;
mod password;
mod sessions;
mod signin;
mod signup;
#[cfg(test)]
mod tests;
mod traits;
mod users;

pub use invites::{invite_view, waitlist_view};
pub use keys::api_key_view;

use std::fmt::Display;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use manthan_config::{Config, EmailConfig, MailerKind, SmtpTls};
use manthan_db::{Actor, ClientKind, Outcome, PlanLimits, PlanRow, RepoError, Repos, UserRow};
use manthan_flags::{EvalContext, Flags, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{PlanId, UserId};
use manthan_protocol::manthan::me::{Plan, User};
use manthan_protocol::manthan::{Role, UserStatus};
use manthan_protocol::time::{Clock, UnixMillis};
use manthan_telemetry::{AuditEvent, AuditSink};
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, OnceCell};
use url::Url;
use uuid::Uuid;

use crate::bounded::{BoundedMap, KeyedLocks, lock};
use crate::emails::{Brand, Composer};
use crate::outbox::{Delivery, Outbox};
use crate::text::clip;
use crate::{
    AttemptDecision, AttemptKey, AttemptLimiter, AttemptPolicy, AuthError, AuthMethod,
    CaptchaVerifier, CredentialCache, FamilyState, Mailer, PasswordHasher, Principal, RequestMeta,
    SessionRegistry, TokenService, UserAuth, ip_key,
};

/// Refresh answers kept for the idempotent replay.
const MAX_REPLAYS: usize = 1000;
const MAX_KNOWN_IPS: usize = 50_000;
const MAX_KEY_USES: usize = 10_000;
/// Stored `User-Agent` bytes.
const MAX_USER_AGENT: usize = 512;
const MAX_DISPLAY_NAME: usize = 100;
const DAY: Duration = Duration::from_hours(24);

/// The configuration that the auth flows need.
#[derive(Clone, Debug)]
pub struct AuthSettings {
    /// The source of every link.
    pub public_url: Url,
    /// `ui.base_path`.
    pub ui_base_path: String,
    /// `auth.device_flow.client_ids`.
    pub device_client_ids: Vec<String>,
    /// `auth.password.hash_queue_timeout`: also how long a login waits for its turn.
    pub login_queue_timeout: Duration,
    /// `[email]`: branding, delivery and what the status endpoint shows.
    pub mail: MailSettings,
}

/// The parts of `[email]` that the auth service uses. Never holds the SMTP password.
#[derive(Clone, Debug)]
pub struct MailSettings {
    /// Product name and accent of the mails.
    pub brand: Brand,
    /// Timeout and retries.
    pub delivery: Delivery,
    /// `email.mailer`: `log` or `smtp`.
    pub mailer: String,
    /// `email.from`.
    pub from: String,
    /// `email.reply_to`, if set.
    pub reply_to: Option<String>,
    /// SMTP host, port and TLS mode (`smtp` only).
    pub smtp: Option<(String, u16, String)>,
    /// A username is configured.
    pub authenticated: bool,
}

impl Default for MailSettings {
    fn default() -> Self {
        Self::from_config(&EmailConfig::default())
    }
}

impl MailSettings {
    /// From `[email]`.
    pub fn from_config(email: &EmailConfig) -> Self {
        let smtp = (email.mailer == MailerKind::Smtp).then(|| {
            let tls = match email.smtp.tls {
                SmtpTls::Starttls => "starttls",
                SmtpTls::Tls => "tls",
                SmtpTls::None => "none",
            };
            (email.smtp.host.clone(), email.smtp.port, tls.to_owned())
        });
        Self {
            brand: Brand {
                product_name: email.product_name.trim().to_owned(),
                accent: email.accent.clone(),
            },
            delivery: Delivery::from_config(email),
            mailer: match email.mailer {
                MailerKind::Log => "log",
                MailerKind::Smtp => "smtp",
            }
            .to_owned(),
            from: email.from.trim().to_owned(),
            reply_to: Some(email.reply_to.trim().to_owned()).filter(|r| !r.is_empty()),
            authenticated: smtp.is_some() && !email.smtp.username.is_empty(),
            smtp,
        }
    }
}

impl AuthSettings {
    /// `public_url` is the effective one (`AppState::public_url`), never empty.
    pub fn from_config(config: &Config, public_url: Url) -> Self {
        Self {
            public_url,
            ui_base_path: config.ui.base_path.clone(),
            device_client_ids: config.auth.device_flow.client_ids.clone(),
            login_queue_timeout: config.auth.password.hash_queue_timeout,
            mail: MailSettings::from_config(&config.email),
        }
    }
}

/// What [`AuthService`] is built from. `sessions` must be the registry that was given to
/// [`crate::JwtService`].
#[allow(missing_docs)]
pub struct AuthDeps {
    pub repos: Repos,
    pub flags: Arc<dyn Flags>,
    pub audit: Arc<dyn AuditSink>,
    pub clock: Arc<dyn Clock>,
    pub hasher: Arc<dyn PasswordHasher>,
    pub tokens: Arc<dyn TokenService>,
    pub sessions: Arc<SessionRegistry>,
    pub attempts: Arc<dyn AttemptLimiter>,
    pub cache: Arc<dyn CredentialCache>,
    pub captcha: Arc<dyn CaptchaVerifier>,
    pub mailer: Arc<dyn Mailer>,
    pub settings: AuthSettings,
}

impl std::fmt::Debug for AuthDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthDeps")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// Sign-up, login, sessions, API keys, invites, the device flow and user administration. Its
/// methods need a Tokio runtime.
pub struct AuthService(Arc<Inner>);

impl std::fmt::Debug for AuthService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthService").finish_non_exhaustive()
    }
}

struct Inner {
    repos: Repos,
    flags: Arc<dyn Flags>,
    audit: Arc<dyn AuditSink>,
    clock: Arc<dyn Clock>,
    hasher: Arc<dyn PasswordHasher>,
    tokens: Arc<dyn TokenService>,
    sessions: Arc<SessionRegistry>,
    attempts: Arc<dyn AttemptLimiter>,
    cache: Arc<dyn CredentialCache>,
    captcha: Arc<dyn CaptchaVerifier>,
    settings: AuthSettings,
    outbox: Outbox,
    login_turns: KeyedLocks<String>,
    family_locks: KeyedLocks<Uuid>,
    user_locks: KeyedLocks<Uuid>,
    /// Two admins must not demote each other at the same time.
    admin_changes: AsyncMutex<()>,
    /// Makes check-and-count of a pure rate limit one step.
    counting: Mutex<()>,
    /// Hash of a random password, verified when an account does not exist.
    dummy_phc: OnceCell<String>,
    /// (account, IP) pairs that have logged in, and when.
    known_ips: Mutex<BoundedMap<(String, String), UnixMillis>>,
    replays: Mutex<BoundedMap<Uuid, sessions::Replay>>,
    key_uses: Mutex<sessions::KeyUses>,
    /// Bumped by every invalidation, so that a lookup that raced with one is not cached.
    cache_epoch: AtomicU64,
    last_sync: AtomicI64,
    /// Sealer, organisations and providers of the sign-in methods.
    signin: signin::SignInState,
}

impl AuthService {
    /// Wires the service up, without a sealing key or organisations. Does no work yet.
    pub fn new(deps: AuthDeps) -> Self {
        let signin = crate::SignInDeps::new(Arc::clone(&deps.clock));
        Self::with_sign_in(deps, signin)
    }

    /// Wires the service up with what the sign-in methods need. Does no work yet.
    pub fn with_sign_in(deps: AuthDeps, mut signin: crate::SignInDeps) -> Self {
        // Organisations that require two-step sign-in come from the same database by default.
        signin
            .orgs
            .get_or_insert_with(|| Arc::clone(&deps.repos.orgs));
        Self(Arc::new(Inner {
            signin: signin::SignInState::new(signin),
            outbox: Outbox::new(
                deps.mailer,
                Arc::clone(&deps.clock),
                deps.settings.mail.delivery,
            ),
            repos: deps.repos,
            flags: deps.flags,
            audit: deps.audit,
            clock: deps.clock,
            hasher: deps.hasher,
            tokens: deps.tokens,
            sessions: deps.sessions,
            attempts: deps.attempts,
            cache: deps.cache,
            captcha: deps.captcha,
            settings: deps.settings,
            login_turns: KeyedLocks::default(),
            family_locks: KeyedLocks::default(),
            user_locks: KeyedLocks::default(),
            admin_changes: AsyncMutex::new(()),
            counting: Mutex::new(()),
            dummy_phc: OnceCell::new(),
            known_ips: Mutex::new(BoundedMap::new(MAX_KNOWN_IPS)),
            replays: Mutex::new(BoundedMap::new(MAX_REPLAYS)),
            key_uses: Mutex::new(sessions::KeyUses::new(MAX_KEY_USES)),
            cache_epoch: AtomicU64::new(0),
            last_sync: AtomicI64::new(i64::MIN),
        }))
    }

    /// Waits for queued mail and other background work. `serve` calls it during shutdown, the CLI
    /// before it exits.
    pub async fn drain(&self) {
        self.0.outbox.drain().await;
    }
}

/// The rule of every `/admin/*` route. The gateway's admin extractor calls this, and
/// so does every admin operation of [`crate::Accounts`].
pub fn require_admin(who: &Principal, flags: &dyn Flags) -> Result<(), AuthError> {
    let AuthMethod::AccessToken { client_kind, .. } = &who.via else {
        return Err(ErrorCode::ApiKeyNotAllowed.into());
    };
    if who.user.role != Role::Admin {
        return Err(ErrorCode::AdminRequired.into());
    }
    let allow_device = flags.auth_device_flow_allow_admin(&EvalContext::default());
    if *client_kind == ClientKind::Device && !allow_device {
        return Err(ErrorCode::DeviceSessionNotAllowed.into());
    }
    if !who.user.email_verified {
        return Err(ErrorCode::EmailNotVerified.into());
    }
    Ok(())
}

/// The session behind a caller.
#[derive(Clone, Copy)]
struct Session {
    family: Uuid,
    kind: ClientKind,
    auth_time: UnixMillis,
}

/// Refuses API keys.
fn require_session(who: &Principal) -> Result<Session, AuthError> {
    match who.via {
        AuthMethod::AccessToken {
            session_family,
            client_kind,
            auth_time,
            ..
        } => Ok(Session {
            family: session_family,
            kind: client_kind,
            auth_time,
        }),
        AuthMethod::ApiKey(_) => Err(ErrorCode::ApiKeyNotAllowed.into()),
    }
}

/// Refuses API keys and device-flow sessions.
fn require_own_session(who: &Principal) -> Result<Session, AuthError> {
    let session = require_session(who)?;
    if session.kind == ClientKind::Device {
        return Err(ErrorCode::DeviceSessionNotAllowed.into());
    }
    Ok(session)
}

/// A user with their plan.
struct Account {
    row: UserRow,
    plan: PlanRow,
}

impl Account {
    fn is_active(&self) -> bool {
        self.row.deleted_at.is_none() && self.row.status == UserStatus::Active
    }

    /// For flags that can target users.
    fn context(&self) -> EvalContext {
        EvalContext {
            user_id: Some(UserId::from_uuid(self.row.id)),
            role: Some(self.row.role),
            plan: Some(self.plan.name.clone()),
        }
    }

    fn max_output_tokens(&self, flags: &dyn Flags) -> u32 {
        let cap = flags.limits_max_output_tokens(&self.context());
        self.plan.max_output_tokens.min(cap)
    }

    fn user_auth(&self, flags: &dyn Flags) -> UserAuth {
        UserAuth {
            id: self.row.id,
            email: self.row.email.clone(),
            role: self.row.role,
            status: self.row.status,
            email_verified: self.row.email_verified_at.is_some(),
            prompt_logging: flags.privacy_log_prompts(&self.context()),
            plan: Arc::new(PlanLimits {
                tokens_per_month: self.plan.tokens_per_month,
                plan_id: self.plan.id,
                name: self.plan.name.clone(),
                rpm: self.plan.rpm,
                tokens_per_day: self.plan.tokens_per_day,
                concurrent_streams: self.plan.concurrent_streams,
                max_context: self.plan.max_context,
                max_output_tokens: self.max_output_tokens(flags),
                allowed_models: self.plan.allowed_models.clone(),
                priority_max: self.plan.priority_max,
            }),
        }
    }
}

/// `NotFound` as `None`.
fn optional<T>(result: Result<T, RepoError>) -> Result<Option<T>, AuthError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(RepoError::NotFound) => Ok(None),
        Err(other) => Err(other.into()),
    }
}

fn ip_text(meta: &RequestMeta) -> String {
    meta.ip.map(|ip| ip.to_string()).unwrap_or_default()
}

/// The client in every per-IP limit. Requests without a known address share one bucket.
fn ip_subject(meta: &RequestMeta) -> String {
    meta.ip.map_or_else(|| "unknown".to_owned(), ip_key)
}

impl Inner {
    fn now(&self) -> UnixMillis {
        self.clock.now()
    }

    /// The mail templates with the configured brand and flag `email.html`.
    fn letters(&self) -> Composer<'_> {
        let html = self.flags.email_html(&EvalContext::default());
        Composer::new(&self.settings.mail.brand, html)
    }

    /// Writes one audit entry. `details` never holds secrets.
    async fn record(
        &self,
        meta: &RequestMeta,
        actor: Actor,
        action: &'static str,
        target: (&'static str, &dyn DisplaySync),
        outcome: Outcome,
        details: Value,
    ) -> Result<(), AuthError> {
        let event = AuditEvent {
            actor,
            action,
            target_kind: target.0,
            target_id: target.1.to_string(),
            outcome,
            ip: meta.ip,
            user_agent: Some(clip(&meta.user_agent, MAX_USER_AGENT)).filter(|ua| !ua.is_empty()),
            request_id: Some(meta.request_id),
            details,
        };
        self.audit.record(event).await.map_err(|error| {
            tracing::error!(%error, action, "could not write the audit log");
            ErrorCode::InternalError.into()
        })
    }

    /// Counts one attempt, or refuses it. For limits where every attempt counts.
    fn attempt(
        &self,
        scope: &'static str,
        subject: String,
        max: u32,
        window: Duration,
    ) -> Result<(), AuthError> {
        let key = AttemptKey { scope, subject };
        let policy = AttemptPolicy::Window { max, window };
        let _one_step = lock(&self.counting);
        self.allowed(&key, &policy)?;
        self.attempts.record_failure(&key, &policy);
        Ok(())
    }

    fn allowed(&self, key: &AttemptKey, policy: &AttemptPolicy) -> Result<(), AuthError> {
        match self.attempts.check(key, policy) {
            AttemptDecision::Allowed => Ok(()),
            AttemptDecision::Blocked { retry_after } => Err(AuthError::too_many(retry_after)),
        }
    }

    /// Deleted users included; unknown → `not_found`.
    async fn account(&self, id: Uuid) -> Result<Account, AuthError> {
        let row = self.repos.users.get(id).await?;
        let plan = self.repos.plans.get(row.plan_id).await?;
        Ok(Account { row, plan })
    }

    async fn live_account(&self, id: Uuid) -> Result<Account, AuthError> {
        let account = self.account(id).await?;
        if account.row.deleted_at.is_some() {
            return Err(ErrorCode::NotFound.into());
        }
        Ok(account)
    }

    async fn user_view_of(&self, account: &Account) -> Result<User, AuthError> {
        let day = i64::try_from(DAY.as_millis()).unwrap_or(i64::MAX);
        let today = UnixMillis(self.now().0.div_euclid(day) * day);
        let usage_today = self.repos.usage.tokens_since(account.row.id, today).await?;
        let (row, plan) = (&account.row, &account.plan);
        Ok(User {
            id: UserId::from_uuid(row.id),
            object: "user".to_owned(),
            email: row.email.clone(),
            display_name: row.display_name.clone(),
            role: row.role,
            status: row.status,
            email_verified: row.email_verified_at.is_some(),
            plan: Plan {
                tokens_per_month: plan.tokens_per_month,
                id: PlanId::from_uuid(plan.id),
                name: plan.name.clone(),
                display_name: plan.display_name.clone(),
                rpm: plan.rpm,
                tokens_per_day: plan.tokens_per_day,
                concurrent_streams: plan.concurrent_streams,
                max_context: plan.max_context,
                max_output_tokens: account.max_output_tokens(&*self.flags),
                allowed_models: plan.allowed_models.clone(),
                priority_max: plan.priority_max,
                description: None,
                builtin: None,
                users_count: None,
                created_at: None,
                updated_at: None,
            },
            usage_today,
            created_at: row.created_at.as_secs(),
            last_login_at: row.last_login_at.map(UnixMillis::as_secs),
            prompt_logging: self.flags.privacy_log_prompts(&account.context()),
        })
    }

    /// `{public_url}{ui.base_path}{path}`.
    fn link(&self, path: &str) -> String {
        let base = self.settings.public_url.as_str().trim_end_matches('/');
        let ui = self.settings.ui_base_path.trim_end_matches('/');
        format!("{base}{ui}{path}")
    }

    /// Runs before a call that revoked something returns, so that the next request sees it.
    fn forget_credentials(&self, user: Uuid) {
        self.cache_epoch.fetch_add(1, Ordering::SeqCst);
        self.cache.invalidate_user(user);
        self.cache.clear_api_keys();
    }

    /// Like [`Self::forget_credentials`], for a key whose owner keeps the rest.
    fn forget_keys(&self) {
        self.cache_epoch.fetch_add(1, Ordering::SeqCst);
        self.cache.clear_api_keys();
    }

    /// Takes the families revoked since `since` out of service. `ours`: this replica revoked
    /// them just now, so the other replicas are told too.
    async fn sync_revoked(&self, since: UnixMillis, ours: bool) -> Result<(), AuthError> {
        let now = self.now();
        for family in self.repos.sessions.revoked_families_since(since).await? {
            if ours {
                self.sessions.revoke(family, now);
            } else {
                self.sessions.mark_revoked(family, now);
            }
        }
        Ok(())
    }

    /// What the user was logged in with was revoked at `now`.
    async fn credentials_revoked(&self, user: Uuid, now: UnixMillis) -> Result<(), AuthError> {
        self.sessions.revoke_user(user, now);
        self.forget_credentials(user);
        self.sync_revoked(now, true).await
    }

    /// Re-checks a caller under the user lock: their session may have been revoked while the
    /// request waited.
    async fn still_valid(&self, who: &Principal) -> Result<Account, AuthError> {
        let session = require_session(who)?;
        let account = self.account(who.user.id).await?;
        let revoked = self.sessions.state(session.family) == FamilyState::Revoked;
        if revoked || !account.is_active() {
            return Err(ErrorCode::InvalidAccessToken.into());
        }
        Ok(account)
    }
}

/// A public id, or text. `Sync` because the audit future is held across an await.
trait DisplaySync: Display + Sync {}
impl<T: Display + Sync> DisplaySync for T {}
