use std::sync::Arc;

use manthan_auth::{Accounts, AttemptLimiter, Auth};
use manthan_backends::ModelManager;
use manthan_config::Config;
use manthan_db::Repos;
use manthan_flags::FlagAdmin;
use manthan_protocol::time::{Clock, UnixMillis};
use manthan_router::Router;
use manthan_telemetry::{AuditSink, UsageSink};
use tokio_util::sync::CancellationToken;
use url::Url;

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
    /// Throttles that belong to handlers, not to `auth`.
    pub attempts: Arc<dyn AttemptLimiter>,
    /// Model resolution, limits and queueing.
    pub router: Arc<dyn Router>,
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
}
