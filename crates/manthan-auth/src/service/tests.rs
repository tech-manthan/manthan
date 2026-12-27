//! Behaviour of [`AuthService`] through its public traits. Every test runs on the in-memory
//! repositories and again on a real SQLite file.

mod counters;
mod device;
mod email;
mod keys;
mod login;
mod mappings;
mod passwords;
mod sessions;
mod signin;
mod signup;
mod users;

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use manthan_config::{DatabaseConfig, JwtConfig, Secret};
use manthan_db::testing::{MemoryAppDb, MemoryDb};
use manthan_db::{Database, Repos};
use manthan_flags::testing::StaticFlags;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{RequestId, UserId};
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::auth::{LoginRequest, SignupRequest};
use manthan_protocol::manthan::me::{CreateInviteRequest, CreatedInvite};
use manthan_protocol::time::{Clock as _, FakeClock, UnixMillis};
use manthan_telemetry::testing::RecordingAuditSink;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tempfile::TempDir;
use url::Url;

use super::{AuthDeps, AuthService, AuthSettings};
use crate::testing::{FakeSealer, PlainHasher, RecordingMailer, StaticIdentityProviders};
use crate::{
    Accounts as _, Auth as _, AuthError, Caller, CaptchaError, CaptchaVerifier, EmailKind,
    EmailMessage, IssuedTokens, JwtService, MailError, Mailer, MemoryAttemptLimiter, PasswordCheck,
    PasswordHasher, Principal, RequestMeta, SessionRegistry, SignupOutcome, TtlCredentialCache,
};

const PASSWORD: &str = "violet-harbour-71";
const NEW_PASSWORD: &str = "granite-meadow-42";
const IP: &str = "192.0.2.1";
const CLIENT: &str = "manthan-cli";

/// Counts hash computations, real or not.
#[derive(Default)]
struct CountingHasher(AtomicUsize);

impl CountingHasher {
    fn calls(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl PasswordHasher for CountingHasher {
    async fn hash(&self, password: Secret<String>) -> Result<String, AuthError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        PlainHasher.hash(password).await
    }

    async fn verify(
        &self,
        password: Secret<String>,
        phc: &str,
    ) -> Result<PasswordCheck, AuthError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        // Lets other requests in, as the real one does.
        tokio::task::yield_now().await;
        PlainHasher.verify(password, phc).await
    }

    async fn verify_dummy(&self, _password: Secret<String>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// Accepts the token `solved`.
struct FakeCaptcha;

#[async_trait]
impl CaptchaVerifier for FakeCaptcha {
    async fn verify(&self, token: &str, _ip: Option<IpAddr>) -> Result<bool, CaptchaError> {
        Ok(token == "solved")
    }
}

/// Records mail; can be made slow.
#[derive(Default)]
struct SlowMailer {
    recorded: RecordingMailer,
    slow: AtomicBool,
}

#[async_trait]
impl Mailer for SlowMailer {
    async fn send(&self, message: EmailMessage) -> Result<(), MailError> {
        if self.slow.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        self.recorded.send(message).await
    }
}

/// One service with everything around it under control.
struct World {
    svc: Arc<AuthService>,
    repos: Repos,
    flags: Arc<StaticFlags>,
    audit: Arc<RecordingAuditSink>,
    clock: Arc<FakeClock>,
    hasher: Arc<CountingHasher>,
    mailer: Arc<SlowMailer>,
    dir: Arc<TempDir>,
    /// The providers the sign-in methods build, by slug.
    idps: Arc<StaticIdentityProviders>,
    /// Organisations, for their MFA rule and group roles.
    orgs: Arc<MemoryAppDb>,
}

fn request<T: DeserializeOwned>(body: Value) -> T {
    serde_json::from_value(body).unwrap()
}

fn code<T>(result: Result<T, AuthError>) -> ErrorCode {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error.code,
    }
}

/// Leaked, so that calls can borrow it without a name.
fn from_ip(ip: &str) -> &'static RequestMeta {
    Box::leak(Box::new(RequestMeta {
        request_id: RequestId::new_v7(),
        ip: Some(ip.parse().unwrap()),
        user_agent: "test-agent".to_owned(),
        origin: None,
    }))
}

fn meta() -> &'static RequestMeta {
    from_ip(IP)
}

/// The secret in the fragment of a mailed link.
fn secret_of(mail: &EmailMessage) -> String {
    let line = mail.text_body.lines().find(|l| l.starts_with("https://"));
    let (_, fragment) = line.unwrap().split_once('#').unwrap();
    fragment.split_once('=').unwrap().1.to_owned()
}

impl World {
    fn new(repos: Repos, dir: Arc<TempDir>) -> Self {
        let flags = StaticFlags::with([]);
        let clock = Arc::new(FakeClock::new(UnixMillis(1_797_700_000_000)));
        let audit = Arc::new(RecordingAuditSink::default());
        let (hasher, mailer) = (Arc::default(), Arc::default());
        let (idps, orgs) = (Arc::default(), MemoryAppDb::new());
        let extra = (&idps, &orgs);
        Self {
            svc: Arc::new(build(
                &repos, &flags, &audit, &clock, &hasher, &mailer, &dir, extra,
            )),
            idps,
            orgs,
            repos,
            flags,
            audit,
            clock,
            hasher,
            mailer,
            dir,
        }
    }

    /// The same database and signing key in a new process.
    fn restart(&mut self) {
        let (flags, audit) = (&self.flags, &self.audit);
        let (clock, hasher, mailer) = (&self.clock, &self.hasher, &self.mailer);
        let dir = &self.dir;
        let extra = (&self.idps, &self.orgs);
        let svc = build(&self.repos, flags, audit, clock, hasher, mailer, dir, extra);
        self.svc = Arc::new(svc);
    }

    fn now(&self) -> UnixMillis {
        self.clock.now()
    }

    fn after(&self, d: Duration) {
        self.clock.advance(d);
    }

    fn secs(&self, secs: u64) {
        self.after(Duration::from_secs(secs));
    }

    /// An active, verified user with [`PASSWORD`].
    async fn user(&self, email: &str, role: Role) -> UserId {
        let body = json!({"email": email, "role": role, "password": PASSWORD,
            "email_verified": true});
        let created = self.svc.create_user(&Caller::Cli, request(body), meta());
        created.await.unwrap().user.id
    }

    async fn try_login(
        &self,
        email: &str,
        password: &str,
        ip: &str,
    ) -> Result<IssuedTokens, AuthError> {
        let body = json!({"email": email, "password": password, "token_delivery": "body"});
        let body: LoginRequest = request(body);
        self.svc.login(body, from_ip(ip)).await
    }

    async fn login(&self, email: &str) -> IssuedTokens {
        self.try_login(email, PASSWORD, IP).await.unwrap()
    }

    async fn who(&self, tokens: &IssuedTokens) -> Principal {
        self.bearer(tokens.access_token.expose()).await.unwrap()
    }

    async fn bearer(&self, bearer: &str) -> Result<Principal, AuthError> {
        self.svc.authenticate_bearer(bearer, meta()).await
    }

    /// A caller who has just logged in.
    async fn session(&self, email: &str) -> Principal {
        let tokens = self.login(email).await;
        self.who(&tokens).await
    }

    async fn refresh(&self, tokens: &IssuedTokens) -> Result<IssuedTokens, AuthError> {
        let token = tokens.refresh_token.clone();
        self.svc.refresh(token, meta()).await
    }

    async fn signup(&self, body: Value) -> Result<SignupOutcome, AuthError> {
        self.signup_from(body, IP).await
    }

    async fn signup_from(&self, mut body: Value, ip: &str) -> Result<SignupOutcome, AuthError> {
        let fields = body.as_object_mut().unwrap();
        fields.entry("password").or_insert(json!(PASSWORD));
        fields.entry("token_delivery").or_insert(json!("body"));
        let body: SignupRequest = request(body);
        self.svc.signup(body, from_ip(ip)).await
    }

    async fn invite(&self, body: Value) -> CreatedInvite {
        let body: CreateInviteRequest = request(body);
        let created = self.svc.create_invite(&Caller::Cli, body, meta());
        created.await.unwrap()
    }

    /// Mail sent so far of one kind, oldest first.
    async fn mails(&self, kind: EmailKind) -> Vec<EmailMessage> {
        self.svc.drain().await;
        let mut mails = self.mailer.recorded.sent();
        mails.retain(|m| m.kind == kind);
        mails
    }

    fn audited(&self, action: &str) -> Vec<Value> {
        let events = self.audit.events().into_iter();
        let events = events.filter(|e| e.action == action);
        events.map(|e| e.details).collect()
    }
}

#[allow(clippy::too_many_arguments)]
fn build(
    repos: &Repos,
    flags: &Arc<StaticFlags>,
    audit: &Arc<RecordingAuditSink>,
    clock: &Arc<FakeClock>,
    hasher: &Arc<CountingHasher>,
    mailer: &Arc<SlowMailer>,
    dir: &Arc<TempDir>,
    (idps, orgs): (&Arc<StaticIdentityProviders>, &Arc<MemoryAppDb>),
) -> AuthService {
    let public_url = Url::parse("https://manthan.test").unwrap();
    let sessions = Arc::new(SessionRegistry::new());
    let tokens = JwtService::new(
        &JwtConfig::default(),
        dir.path(),
        &public_url,
        flags.clone(),
        Arc::clone(&sessions),
    );
    let signin = crate::SignInDeps {
        sealer: Arc::new(FakeSealer),
        orgs: Some(orgs.clone()),
        providers: idps.clone(),
        config_secrets: std::collections::BTreeMap::new(),
    };
    AuthService::with_sign_in(
        AuthDeps {
            repos: repos.clone(),
            flags: flags.clone(),
            audit: audit.clone(),
            clock: clock.clone(),
            hasher: hasher.clone(),
            tokens: Arc::new(tokens.unwrap()),
            sessions,
            attempts: Arc::new(MemoryAttemptLimiter::new(clock.clone())),
            cache: Arc::new(TtlCredentialCache::new(clock.clone())),
            captcha: Arc::new(FakeCaptcha),
            mailer: mailer.clone(),
            settings: AuthSettings {
                public_url,
                ui_base_path: "/".to_owned(),
                device_client_ids: vec![CLIENT.to_owned()],
                login_queue_timeout: Duration::from_secs(10),
                mail: super::MailSettings::default(),
            },
        },
        signin,
    )
}

async fn sqlite() -> World {
    let dir = Arc::new(tempfile::tempdir().unwrap());
    let path = dir.path().join("manthan.db");
    let config = DatabaseConfig {
        url: Secret::new(format!("sqlite://{}?mode=rwc", path.display())),
        ..DatabaseConfig::default()
    };
    let db = Database::connect(&config).await.unwrap();
    db.migrate().await.unwrap();
    World::new(db.repos(), dir)
}

/// The fakes first, then SQLite. The name of each is printed, so that a failure tells which.
async fn worlds() -> impl Iterator<Item = World> {
    let memory = World::new(MemoryDb::repos(), Arc::new(tempfile::tempdir().unwrap()));
    let worlds = [("memory", memory), ("sqlite", sqlite().await)];
    worlds.into_iter().map(|(name, world)| {
        println!("repositories: {name}");
        world
    })
}

/// Polls all futures together, in one task (`futures` is not a dependency).
async fn join_all<F: Future>(futures: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut running: Vec<_> = futures.map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        for (future, output) in &mut running {
            if output.is_none()
                && let std::task::Poll::Ready(done) = future.as_mut().poll(cx)
            {
                *output = Some(done);
            }
        }
        if running.iter().all(|(_, output)| output.is_some()) {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    running
        .into_iter()
        .filter_map(|(_, output)| output)
        .collect()
}
