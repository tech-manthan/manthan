//! An [`AppState`] made of fakes, with handles to look inside them.

// The fields of `TestApp` are named after the fakes they hold.
#![allow(missing_docs)]

use std::sync::Arc;

use manthan_auth::testing::StaticAuth;
use manthan_auth::{AttemptDecision, AttemptKey, AttemptLimiter, AttemptPolicy};
use manthan_backends::testing::{MockBackend, StaticModelManager};
use manthan_config::Config;
use manthan_db::testing::MemoryDb;
use manthan_flags::testing::StaticFlags;
use manthan_protocol::time::{Clock, FakeClock, UnixMillis};
use manthan_router::testing::AdmitAll;
use manthan_telemetry::testing::{RecordingAuditSink, RecordingUsageSink};
use tokio_util::sync::CancellationToken;

use crate::AppState;

/// The one model of [`TestApp`].
pub const MODEL: &str = "mock-model";

/// The fakes behind `state`.
pub struct TestApp {
    pub state: AppState,
    pub auth: Arc<StaticAuth>,
    pub flags: Arc<StaticFlags>,
    pub backend: Arc<MockBackend>,
    pub router: Arc<AdmitAll>,
    pub audit: Arc<RecordingAuditSink>,
    pub usage: Arc<RecordingUsageSink>,
    pub clock: Arc<FakeClock>,
}

/// Never blocks.
struct NoLimit;

impl AttemptLimiter for NoLimit {
    fn check(&self, _key: &AttemptKey, _policy: &AttemptPolicy) -> AttemptDecision {
        AttemptDecision::Allowed
    }
    fn record_failure(&self, _key: &AttemptKey, _policy: &AttemptPolicy) {}
    fn reset(&self, _key: &AttemptKey) {}
}

impl Default for TestApp {
    fn default() -> Self {
        Self::new()
    }
}

impl TestApp {
    /// Default config and flags, an empty database, no known bearers, one mock model.
    ///
    /// # Panics
    /// Never: the URL is a constant.
    pub fn new() -> Self {
        let clock = Arc::new(FakeClock::new(UnixMillis(1_800_000_000_000)));
        let auth = Arc::new(StaticAuth::new());
        let flags = Arc::new(StaticFlags::new());
        let backend = Arc::new(MockBackend::new(MODEL));
        let models = Arc::new(StaticModelManager::new([backend.clone() as _]));
        let router = Arc::new(AdmitAll::new(models.clone()).with_model(MODEL));
        let audit = Arc::new(RecordingAuditSink::default());
        let usage = Arc::new(RecordingUsageSink::default());
        let public_url: url::Url = "https://manthan.test".parse().expect("a valid URL");
        let config = Config::default();
        let site = crate::site::Site::new(&public_url, &config);
        let client_ip = crate::client_ip::ClientIpRule::new(&config, None);
        let repos = MemoryDb::repos();
        let registrar = crate::admin_catalog::GatewayRegistrar::new();
        let catalog = manthan_catalog::Catalog::new(
            &config,
            flags.clone(),
            repos.clone(),
            registrar.clone(),
            clock.clone(),
        )
        .expect("the default catalog config is valid");
        let state = AppState {
            config: Arc::new(config),
            public_url: Arc::new(public_url),
            repos,
            flags: flags.clone(),
            auth: auth.clone(),
            accounts: auth.clone(),
            signin: auth.clone(),
            attempts: Arc::new(NoLimit),
            router: router.clone(),
            quotas: Arc::new(manthan_router::PeriodQuotas::new(
                Arc::new(manthan_router::MemoryRateLimitStore::new(clock.clone())),
                clock.clone(),
            )),
            models,
            audit: audit.clone(),
            usage: usage.clone(),
            clock: clock.clone(),
            shutdown: CancellationToken::new(),
            started_at: clock.now(),
            site: Arc::new(site),
            client_ip: Arc::new(client_ip),
            metrics: Arc::new(manthan_telemetry::Metrics::new(
                crate::ROUTES.iter().copied(),
            )),
            parses: Arc::new(tokio::sync::Semaphore::new(4)),
            ready: Arc::default(),
            catalog,
            files: Arc::new(manthan_db::testing::MemoryFileStore::default()),
            chat: Arc::new(crate::chat::ChatRuntime::new(
                crate::chat::FetchSettings::default(),
            )),
            workers: Arc::new(manthan_backends::WorkerDirectory::new(
                reqwest::Client::new(),
                None,
                flags.clone(),
                clock.clone(),
            )),
            cluster: None,
            moderation: Arc::new(crate::moderation::Moderator::none()),
        };
        registrar.bind(state.clone());
        Self {
            state,
            auth,
            flags,
            backend,
            router,
            audit,
            usage,
            clock,
        }
    }
}

#[tokio::test]
async fn the_fakes_fit_together() {
    use std::time::Duration;

    use manthan_auth::testing::{session, user};
    use manthan_auth::{Principal, RequestMeta};
    use manthan_backends::{Backend as _, BackendRequestCtx};
    use manthan_flags::{EvalContext, FlagsExt as _};
    use manthan_protocol::ids::{RequestId, UserId};
    use manthan_protocol::manthan::{Priority, Role, SignupMode};
    use manthan_router::Admission;

    let app = TestApp::new();
    let state = app.state.clone();
    app.auth
        .insert("jwt", session(user(Role::Member), app.clock.now()));
    let request_id = RequestId::new_v7();
    let meta = RequestMeta {
        request_id,
        ip: None,
        user_agent: String::new(),
        origin: None,
    };
    let caller = state.auth.authenticate_bearer("jwt", &meta).await;
    let Principal { user, .. } = caller.unwrap();

    let who = EvalContext::default();
    assert_eq!(state.flags.auth_signup_mode(&who), SignupMode::InviteOnly);
    app.flags.set("auth.signup.mode", "open".into());
    assert_eq!(state.flags.auth_signup_mode(&who), SignupMode::Open);

    let model = state.router.resolve_model(MODEL, &who, &user.plan).unwrap();
    let admission = Admission {
        request_id,
        user_id: UserId::from_uuid(user.id),
        api_key_id: None,
        role: Role::Member,
        plan: user.plan.clone(),
        model: model.name,
        priority: Priority::Interactive,
        estimated_tokens: 10,
    };
    let lease = state.router.admit(admission).await.unwrap().ready().await;
    let lease = lease.unwrap();
    let body = serde_json::json!({
        "model": MODEL,
        "messages": [{"role": "user", "content": "hello"}],
    });
    let ctx = BackendRequestCtx {
        request_id,
        cancel: state.shutdown.child_token(),
        deadline: tokio::time::Instant::now() + Duration::from_mins(1),
    };
    let request = serde_json::from_value(body).unwrap();
    let answer = lease.backend.chat(request, ctx).await.unwrap();
    lease.finish(1, 16);
    assert_eq!(answer.model, app.backend.model_name());
    assert_eq!(app.router.finished(), [(1, 16)]);
    assert!(state.repos.health.ping().await.is_ok());
    assert_eq!(app.audit.events(), []);
    assert_eq!(app.usage.events(), []);
}
