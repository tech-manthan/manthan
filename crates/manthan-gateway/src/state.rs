use std::sync::Arc;

use manthan_auth::{Accounts, AttemptLimiter, Auth, SignIn};
use manthan_backends::ModelManager;
use manthan_config::Config;
use manthan_db::{FileStore, Repos};
use manthan_flags::FlagAdmin;
use manthan_protocol::time::{Clock, UnixMillis};
use manthan_router::{PeriodQuotas, Router};
use manthan_telemetry::{AuditSink, Metrics, UsageSink};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::client_ip::ClientIpRule;
use crate::health::ReadyCache;
use crate::site::Site;

/// Everything a handler can reach. Cheap to clone; built once by `serve`, or from fakes in tests.
#[derive(Clone)]
pub struct AppState {
    /// The configuration the server started with.
    pub config: Arc<Config>,
    /// `exposure.public_url`, or the URL derived from the listener when that is empty. The source
    /// of every externally visible URL.
    pub public_url: Arc<Url>,
    /// Reads and plain admin writes. Anything with secrets, audit or mail goes through `accounts`.
    pub repos: Repos,
    /// Flag evaluation and administration.
    pub flags: Arc<dyn FlagAdmin>,
    /// Authentication and the `/auth/*` flows.
    pub auth: Arc<dyn Auth>,
    /// Users, invites, API keys and the waitlist.
    pub accounts: Arc<dyn Accounts>,
    /// Sign-in methods beyond the password, and the password login with its second step.
    pub signin: Arc<dyn SignIn>,
    /// Throttles that belong to handlers, not to `auth`.
    pub attempts: Arc<dyn AttemptLimiter>,
    /// Model resolution, limits and queueing.
    pub router: Arc<dyn Router>,
    /// Tokens per month and organisation budgets, in the router's counter store.
    pub quotas: Arc<PeriodQuotas>,
    /// Model lifecycle, for the admin API and readiness.
    pub models: Arc<dyn ModelManager>,
    /// Audit log.
    pub audit: Arc<dyn AuditSink>,
    /// Usage events.
    pub usage: Arc<dyn UsageSink>,
    /// Wall-clock time.
    pub clock: Arc<dyn Clock>,
    /// Cancelled when shutdown begins: readiness fails and streams get `server.shutdown_grace`.
    pub shutdown: CancellationToken,
    /// When the server started.
    pub started_at: UnixMillis,
    /// Hosts, origins and cookie rules derived from `public_url`.
    pub site: Arc<Site>,
    /// Where the client IP comes from.
    pub client_ip: Arc<ClientIpRule>,
    /// Prometheus metrics (installed as the global recorder by `serve`, not by tests).
    pub metrics: Arc<Metrics>,
    /// `limits.max_concurrent_parses` permits: bodies are parsed only while holding one.
    pub parses: Arc<Semaphore>,
    /// The `/readyz` result, cached for 2 s.
    pub ready: Arc<ReadyCache>,
    /// The model catalog.
    pub catalog: Arc<manthan_catalog::Catalog>,
    /// The bytes of uploaded files (`files.store`).
    pub files: Arc<dyn FileStore>,
    /// The web chat's running answers and tool providers.
    pub chat: Arc<crate::chat::ChatRuntime>,
    /// Registered inference workers, shared with the model manager.
    pub workers: Arc<manthan_backends::WorkerDirectory>,
    /// The other replicas of a cluster (`GET /admin/cluster`, chat stops); `None` = this
    /// server alone.
    pub cluster: Option<Arc<dyn crate::cluster::ClusterPeers>>,
    /// The moderation endpoint of config `abuse.moderation` (used while
    /// `abuse.moderation.enabled` is on).
    pub moderation: Arc<crate::moderation::Moderator>,
}
