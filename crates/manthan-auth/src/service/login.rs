//! Password checks and their throttles (flags.md § Login throttling semantics).

use std::time::Duration;

use manthan_config::Secret;
use manthan_db::{Actor, AuditQuery, ClientKind, Outcome, PageReq, UserRow};
use manthan_flags::{BackoffScope, CaptchaProvider, EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::UserId;
use manthan_protocol::manthan::SignupSource;
use manthan_protocol::manthan::auth::{LoginRequest, TokenDelivery};
use serde_json::json;
use tokio::sync::OwnedMutexGuard;
use uuid::Uuid;

use super::sessions::before;
use super::{DAY, Inner, ip_subject, optional};
use crate::bounded::lock;
use crate::secrets::{new_token, sha256_hex};
use crate::text::Email;
use crate::{
    AttemptDecision, AttemptKey, AttemptPolicy, AuthError, IssuedTokens, RequestMeta, ip_key,
};

/// An IP that logged in to an account this recently is not slowed down by strangers' failures.
const KNOWN_IP_FOR: Duration = Duration::from_hours(90 * 24);
/// How many recent logins of an account are searched for a known IP.
const KNOWN_IP_LOGINS: u32 = 200;
/// Told to a client whose login waited too long for its turn.
const BUSY_RETRY_AFTER: Duration = Duration::from_secs(5);

/// Who is guessing which account.
struct Guess {
    /// Hash of the email, so that junk input costs no memory.
    account: String,
    ip: String,
}

impl Guess {
    fn new(email: &str, meta: &RequestMeta) -> Self {
        Self {
            account: sha256_hex(email),
            ip: ip_subject(meta),
        }
    }
}

type Turn = (OwnedMutexGuard<()>, Option<OwnedMutexGuard<()>>);

pub(super) fn client_kind(delivery: TokenDelivery) -> ClientKind {
    match delivery {
        TokenDelivery::Cookie => ClientKind::Browser,
        TokenDelivery::Body => ClientKind::Cli,
    }
}

impl Inner {
    pub(super) fn password_login_enabled(&self) -> Result<(), AuthError> {
        if self
            .flags
            .auth_providers_password_enabled(&EvalContext::default())
        {
            Ok(())
        } else {
            Err(AuthError::disabled("auth.providers.password.enabled"))
        }
    }

    fn account_scope(&self) -> BackoffScope {
        self.flags.auth_login_backoff_scope(&EvalContext::default())
    }

    fn per_ip(&self, guess: &Guess) -> (AttemptKey, AttemptPolicy) {
        let cx = EvalContext::default();
        let key = AttemptKey {
            scope: "login_ip",
            subject: guess.ip.clone(),
        };
        let policy = AttemptPolicy::Window {
            max: self.flags.auth_login_max_failures_per_ip(&cx),
            window: self.flags.auth_login_ip_window(&cx),
        };
        (key, policy)
    }

    fn per_account(&self, guess: &Guess) -> (AttemptKey, AttemptPolicy) {
        let cx = EvalContext::default();
        let subject = match self.account_scope() {
            BackoffScope::AccountIp => format!("{} {}", guess.account, guess.ip),
            BackoffScope::Account => guess.account.clone(),
        };
        let key = AttemptKey {
            scope: "login_account",
            subject,
        };
        let policy = AttemptPolicy::Backoff {
            free: self.flags.auth_login_max_failures_per_account(&cx),
            base: self.flags.auth_login_lockout_base(&cx),
            max_backoff: self.flags.auth_login_lockout_max(&cx),
        };
        (key, policy)
    }

    fn account_everywhere(&self, guess: &Guess) -> (AttemptKey, AttemptPolicy) {
        let cx = EvalContext::default();
        let key = AttemptKey {
            scope: "login_account_global",
            subject: guess.account.clone(),
        };
        let policy = AttemptPolicy::Window {
            max: self.flags.auth_login_max_failures_per_account_global(&cx),
            window: DAY,
        };
        (key, policy)
    }

    /// One guess at a time per client (and per account if that is the backoff key): otherwise a
    /// burst of parallel guesses would all pass the check before the first failure is counted.
    async fn login_turn(&self, guess: &Guess) -> Result<Turn, AuthError> {
        let turn = async {
            let ip = self.login_turns.lock(format!("ip {}", guess.ip)).await;
            let account = match self.account_scope() {
                BackoffScope::AccountIp => None,
                BackoffScope::Account => {
                    let key = format!("account {}", guess.account);
                    Some(self.login_turns.lock(key).await)
                }
            };
            (ip, account)
        };
        tokio::time::timeout(self.settings.login_queue_timeout, turn)
            .await
            .map_err(|_| AuthError::too_many(BUSY_RETRY_AFTER))
    }

    /// Refuses during a backoff, before any hashing.
    fn guess_allowed(&self, guess: &Guess) -> Result<(), AuthError> {
        for (key, policy) in [self.per_ip(guess), self.per_account(guess)] {
            self.allowed(&key, &policy)?;
        }
        Ok(())
    }

    /// Past the failure limit over all IPs: needs a CAPTCHA or, if there is none, lets IPs that
    /// this account does not know share one attempt per `lockout_base`. Never a lockout. Counted
    /// by email, so unknown accounts behave the same (R4-4).
    async fn extra_check(
        &self,
        guess: &Guess,
        email: Option<&str>,
        captcha_token: Option<&str>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let (key, policy) = self.account_everywhere(guess);
        if self.attempts.check(&key, &policy) == AttemptDecision::Allowed {
            return Ok(());
        }
        let cx = EvalContext::default();
        if self.flags.auth_signup_captcha(&cx) != CaptchaProvider::Off {
            let solved = self.check_captcha(captcha_token, meta).await;
            if solved.is_err() && captcha_token.is_some() {
                let (key, policy) = self.per_ip(guess);
                self.attempts.record_failure(&key, &policy);
            }
            return solved;
        }
        if self.is_known_ip(guess, email).await? {
            return Ok(());
        }
        let window = self.flags.auth_login_lockout_base(&cx);
        self.attempt("login_unknown_ips", guess.account.clone(), 1, window)
    }

    /// Whether this client logged in to this account lately. After a restart the audit log knows.
    /// Unknown accounts run the same queries.
    async fn is_known_ip(&self, guess: &Guess, email: Option<&str>) -> Result<bool, AuthError> {
        let now = self.now();
        let pair = (guess.account.clone(), guess.ip.clone());
        let last_login = lock(&self.known_ips).get(&pair).copied();
        if last_login.is_some_and(|t| t.saturating_add(KNOWN_IP_FOR) > now) {
            return Ok(true);
        }
        let row = match email {
            Some(email) => optional(self.repos.users.get_by_email(email).await)?,
            None => None,
        };
        let logins = AuditQuery {
            actor_user_id: Some(row.map_or(Uuid::nil(), |r| r.id)),
            action_prefix: Some("auth.login.success".to_owned()),
            from: Some(before(now, KNOWN_IP_FOR)),
            ..AuditQuery::default()
        };
        let page = PageReq {
            limit: KNOWN_IP_LOGINS,
            after: None,
        };
        let logins = self.repos.audit.list(logins, page).await?.items;
        let found = logins.iter().find(|login| {
            let ip = login.ip.parse().ok();
            ip.map(ip_key).as_ref() == Some(&guess.ip)
        });
        if let Some(login) = found {
            let at = login.occurred_at;
            lock(&self.known_ips).insert(pair, at, now.0);
        }
        Ok(found.is_some())
    }

    /// Passes when CAPTCHA is off; fails closed on every error.
    pub(super) async fn check_captcha(
        &self,
        token: Option<&str>,
        meta: &RequestMeta,
    ) -> Result<(), AuthError> {
        let failed = || AuthError::new(ErrorCode::CaptchaFailed).param("captcha_token");
        match self.flags.auth_signup_captcha(&EvalContext::default()) {
            CaptchaProvider::Off => return Ok(()),
            CaptchaProvider::Turnstile => {}
            CaptchaProvider::Hcaptcha => {
                tracing::warn!("auth.signup.captcha = hcaptcha is not implemented");
                return Err(failed());
            }
        }
        let token = token.filter(|t| !t.is_empty()).ok_or_else(failed)?;
        match self.captcha.verify(token, meta.ip).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(failed()),
            Err(error) => {
                tracing::warn!(%error, "could not check a CAPTCHA token");
                Err(failed())
            }
        }
    }

    pub(super) fn is_too_long(&self, password: &str) -> bool {
        let max = self.flags.auth_password_max_length(&EvalContext::default());
        password.chars().count() > max as usize
    }

    /// Verified for accounts that do not exist. Not `PasswordHasher::verify_dummy`, which cannot
    /// report a full hash queue: a known account would then answer 429 and an unknown one 401.
    async fn dummy_phc(&self) -> Result<&str, AuthError> {
        let phc = self
            .dummy_phc
            .get_or_try_init(|| self.hasher.hash(new_token()));
        Ok(phc.await?)
    }

    /// While sign-up hides existing accounts, a self sign-up logs in only once its address is
    /// verified: otherwise signing up with a password and logging in with it would tell whether
    /// the address was free (request 10). The answer is the usual `invalid_credentials`.
    fn must_verify_first(&self, row: &UserRow) -> bool {
        let self_signup = matches!(
            row.signup_source,
            SignupSource::Open | SignupSource::Invite | SignupSource::Waitlist
        );
        self_signup
            && row.email_verified_at.is_none()
            && self
                .flags
                .auth_signup_hide_existing_accounts(&EvalContext::default())
    }

    pub(super) async fn login(
        &self,
        req: LoginRequest,
        meta: &RequestMeta,
    ) -> Result<IssuedTokens, AuthError> {
        self.password_login_enabled()?;
        let email = Email::parse(&req.email).ok().map(|e| e.normalized);
        let guess = Guess::new(email.as_deref().unwrap_or(req.email.trim()), meta);
        let _turn = self.login_turn(&guess).await?;
        self.guess_allowed(&guess)?;
        let captcha_token = req.captcha_token.as_deref();
        self.extra_check(&guess, email.as_deref(), captcha_token, meta)
            .await?;

        // From here to the answer, an unknown account takes the same steps as a known one.
        let password = Secret::new(req.password);
        let row = match &email {
            Some(email) => optional(self.repos.users.get_by_email(email).await)?,
            None => None,
        };
        let id = row.as_ref().map_or(Uuid::nil(), |r| r.id);
        let phc = self.repos.credentials.get_password_hash(id).await?;
        let (mut ok, mut weak) = (false, false);
        if !self.is_too_long(password.expose()) {
            let dummy = self.dummy_phc().await?;
            let stored = phc.as_deref().unwrap_or(dummy);
            let check = self.hasher.verify(password.clone(), stored).await?;
            (ok, weak) = (check.ok && phc.is_some(), check.needs_rehash);
        }
        let known = row.map(|r| (r.id, r.email_normalized));
        if !ok {
            let reason = if known.is_some() {
                "wrong_password"
            } else {
                "unknown_email"
            };
            return Err(self.login_failed(&guess, known, reason, meta).await);
        }
        let stronger = if weak {
            // Best effort: a full queue must not fail a correct login.
            self.hasher.hash(password).await.ok()
        } else {
            None
        };

        let _user = self.user_locks.lock(id).await;
        let mut account = self.account(id).await?;
        if !account.is_active() {
            return Err(self.login_failed(&guess, known, "disabled", meta).await);
        }
        if self.must_verify_first(&account.row) {
            let reason = "email_not_verified";
            return Err(self.login_failed(&guess, known, reason, meta).await);
        }

        let now = self.now();
        // The hash the session is bound to: the one verified, or its stronger replacement.
        let mut verified = phc.clone().unwrap_or_default();
        if let Some(stronger) = stronger {
            let credentials = &self.repos.credentials;
            // False: the password changed meanwhile; the session below is refused.
            if credentials
                .replace_password_hash(id, &verified, &stronger, now)
                .await?
            {
                verified = stronger;
            }
        }
        self.attempts.reset(&self.per_account(&guess).0);
        lock(&self.known_ips).insert((guess.account.clone(), guess.ip.clone()), now, now.0);
        self.repos.users.touch_login(id, now).await?;
        account.row.last_login_at = Some(now);
        let kind = client_kind(req.token_delivery);
        let issued = self
            .open_session(&account, kind, now, meta, now, Some(&verified))
            .await;
        let issued = match issued {
            Err(e) if e.code == ErrorCode::InvalidCredentials => {
                let reason = "password_changed_meanwhile";
                return Err(self.login_failed(&guess, known, reason, meta).await);
            }
            other => other?,
        };
        self.record(
            meta,
            Actor::User(id),
            "auth.login.success",
            ("user", &UserId::from_uuid(id)),
            Outcome::Success,
            json!({"client": kind.as_str()}),
        )
        .await?;
        Ok(issued)
    }

    /// Counts and audits a failed password check. The one answer for every reason.
    async fn login_failed(
        &self,
        guess: &Guess,
        known: Option<(Uuid, String)>,
        reason: &str,
        meta: &RequestMeta,
    ) -> AuthError {
        for (key, policy) in [
            self.per_ip(guess),
            self.per_account(guess),
            self.account_everywhere(guess),
        ] {
            self.attempts.record_failure(&key, &policy);
        }
        // Addresses that have no account are not collected.
        let (target, email) = known
            .map(|(id, email)| (UserId::from_uuid(id).to_string(), email))
            .unzip();
        let target = target.unwrap_or_default();
        let recorded = self.record(
            meta,
            Actor::Anonymous,
            "auth.login.failure",
            ("user", &target),
            Outcome::Failure,
            json!({"email": email, "reason": reason}),
        );
        match recorded.await {
            Ok(()) => ErrorCode::InvalidCredentials.into(),
            Err(error) => error,
        }
    }

    /// Checks the password of a logged-in user and returns the hash it matched. Failures count
    /// toward the login throttles and also per user, so that a stolen session cannot guess from
    /// many addresses.
    pub(super) async fn check_current_password(
        &self,
        id: Uuid,
        password: Secret<String>,
        meta: &RequestMeta,
    ) -> Result<String, AuthError> {
        let row = self.repos.users.get(id).await?;
        let guess = Guess::new(&row.email_normalized, meta);
        let _turn = self.login_turn(&guess).await?;
        self.guess_allowed(&guess)?;
        let reauth = AttemptKey {
            scope: "reauth",
            subject: id.to_string(),
        };
        let (account_key, policy) = self.per_account(&guess);
        self.allowed(&reauth, &policy)?;
        let phc = self.repos.credentials.get_password_hash(id).await?;
        if let Some(phc) = phc.filter(|_| !self.is_too_long(password.expose()))
            && self.hasher.verify(password, &phc).await?.ok
        {
            self.attempts.reset(&reauth);
            self.attempts.reset(&account_key);
            return Ok(phc);
        }
        self.attempts.record_failure(&reauth, &policy);
        let known = Some((id, row.email_normalized));
        let error = self.login_failed(&guess, known, "current_password", meta);
        Err(error.await.param("current_password"))
    }
}
