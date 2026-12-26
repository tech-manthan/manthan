//! Cluster mode in the server: what [`crate::boot`] connects when `cluster.mode = "cluster"`, and
//! the background jobs that run on exactly one replica (on the only one in single mode).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use manthan_auth::{
    AttemptLimiter, CredentialCache, MemoryAttemptLimiter, SessionRegistry, TtlCredentialCache,
};
use manthan_cluster::{
    AuthTargets, Cluster, NodeInfo, SharedAttemptLimiter, SharedCredentialCache, listen_auth,
};
use manthan_config::Config;
use manthan_db::{
    Database, LeaderElection, Leadership, RepoError, Repos, SingleNodeLeader, run_leader_job,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_gateway::AppState;
use manthan_gateway::chat::ChatRuntime;
use manthan_gateway::cluster::ClusterPeers;
use manthan_gateway::health::ReadyCheck;
use manthan_protocol::manthan::cluster::{ClusterNode, ClusterStatus};
use manthan_protocol::time::{Clock, UnixMillis};
use uuid::Uuid;

use crate::boot::{Error, fail};

const DAY_MS: i64 = 86_400_000;

/// `/readyz` fails with `valkey` while Valkey does not answer.
pub struct ValkeyReady(pub Arc<Cluster>);

#[async_trait::async_trait]
impl ReadyCheck for ValkeyReady {
    fn name(&self) -> &'static str {
        "valkey"
    }

    async fn ready(&self) -> bool {
        self.0.valkey.ping().await.is_ok()
    }
}

/// In cluster mode while serving: Valkey, connected (one `PING`) and subscribed. The leader is a
/// database lease in cluster mode (also for commands, which run no jobs), else this process.
///
/// # Errors
/// Valkey cannot be reached.
pub async fn connect(
    config: &Config,
    db: &Database,
    clock: &Arc<dyn Clock>,
    serving: bool,
) -> Result<(Option<Arc<Cluster>>, Arc<TrackingLeader>), Error> {
    if !config.cluster.is_cluster() {
        let single = Arc::new(SingleNodeLeader::new(clock.clone()));
        return Ok((None, Arc::new(TrackingLeader::new(single, clock.clone()))));
    }
    let cluster = if serving {
        let cluster = Cluster::connect(&config.cluster)
            .await
            .map_err(|e| fail(format!("cluster.valkey_url: {e}")))?;
        tracing::info!(node_id = %cluster.node_id, "cluster mode: Valkey connected");
        Some(Arc::new(cluster))
    } else {
        None
    };
    let node = cluster
        .as_ref()
        .map_or(config.cluster.node_id.as_str(), |c| c.node_id.as_str());
    let leader = Arc::new(db.leader(node, clock.clone()));
    Ok((
        cluster,
        Arc::new(TrackingLeader::new(leader, clock.clone())),
    ))
}

/// A [`LeaderElection`] that remembers which jobs this replica leads, for `GET /admin/cluster`
/// and the replica announcement.
pub struct TrackingLeader {
    inner: Arc<dyn LeaderElection>,
    clock: Arc<dyn Clock>,
    /// Job name → end of the lease this replica holds.
    led: Mutex<HashMap<String, UnixMillis>>,
}

impl TrackingLeader {
    /// Around `inner`.
    #[must_use]
    pub fn new(inner: Arc<dyn LeaderElection>, clock: Arc<dyn Clock>) -> Self {
        Self {
            inner,
            clock,
            led: Mutex::default(),
        }
    }

    /// The jobs whose lease this replica holds now, sorted.
    #[must_use]
    pub fn leads(&self) -> Vec<String> {
        let now = self.clock.now();
        let led = self.led.lock().unwrap_or_else(PoisonError::into_inner);
        let mut jobs: Vec<String> = led
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(job, _)| job.clone())
            .collect();
        jobs.sort();
        jobs
    }

    fn note(&self, job: &str, result: &Result<Leadership, RepoError>) {
        let mut led = self.led.lock().unwrap_or_else(PoisonError::into_inner);
        match result {
            Ok(Leadership::Leader { until, .. }) => {
                led.insert(job.to_owned(), *until);
            }
            Ok(Leadership::Follower { .. }) | Err(_) => {
                led.remove(job);
            }
        }
    }
}

#[async_trait::async_trait]
impl LeaderElection for TrackingLeader {
    fn holder(&self) -> &str {
        self.inner.holder()
    }

    async fn acquire(&self, job: &str, ttl: Duration) -> Result<Leadership, RepoError> {
        let result = self.inner.acquire(job, ttl).await;
        self.note(job, &result);
        result
    }

    async fn renew(&self, job: &str, ttl: Duration) -> Result<Leadership, RepoError> {
        let result = self.inner.renew(job, ttl).await;
        self.note(job, &result);
        result
    }

    async fn release(&self, job: &str) -> Result<(), RepoError> {
        self.led
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(job);
        self.inner.release(job).await
    }
}

/// The gateway's view of the other replicas: in cluster mode through Valkey, else this process.
pub struct Peers {
    cluster: Option<Arc<Cluster>>,
    leader: Arc<TrackingLeader>,
    node_id: String,
    clock: Arc<dyn Clock>,
}

impl Peers {
    /// For this replica. With a cluster, stops that other replicas send here end the answers of
    /// `chat`.
    #[must_use]
    pub fn start(
        config: &Config,
        cluster: Option<Arc<Cluster>>,
        leader: Arc<TrackingLeader>,
        chat: &Arc<ChatRuntime>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let node_id = match &cluster {
            Some(cluster) => cluster.node_id.clone(),
            None if config.cluster.node_id.is_empty() => "local".to_owned(),
            None => config.cluster.node_id.clone(),
        };
        if let Some(cluster) = &cluster {
            let chat = chat.clone();
            manthan_cluster::listen_chat_stops(
                &cluster.subscription,
                cluster.node_id.clone(),
                cluster.stop_token(),
                move |conversation| {
                    if chat.stop(conversation) {
                        tracing::debug!(%conversation, "chat answer stopped for another replica");
                    }
                },
            );
        }
        Self {
            cluster,
            leader,
            node_id,
            clock,
        }
    }

    fn this_node(&self) -> ClusterNode {
        ClusterNode {
            node_id: self.node_id.clone(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            last_seen_at: self.clock.now().as_secs(),
            leads: self.leader.leads(),
        }
    }
}

#[async_trait::async_trait]
impl ClusterPeers for Peers {
    async fn status(&self) -> ClusterStatus {
        let mut status = ClusterStatus {
            object: "cluster".to_owned(),
            node_id: self.node_id.clone(),
            mode: "single".to_owned(),
            shared_store: "memory".to_owned(),
            shared_store_ok: true,
            nodes: vec![self.this_node()],
        };
        let Some(cluster) = &self.cluster else {
            return status;
        };
        "cluster".clone_into(&mut status.mode);
        "valkey".clone_into(&mut status.shared_store);
        match cluster.nodes().await {
            Ok(nodes) => {
                let mut seen: Vec<ClusterNode> = nodes
                    .into_iter()
                    .filter(|n| n.node_id != self.node_id)
                    .map(|n| ClusterNode {
                        node_id: n.node_id,
                        version: n.version,
                        last_seen_at: (if n.seen_at > 0 {
                            n.seen_at
                        } else {
                            n.started_at
                        })
                        .div_euclid(1000),
                        leads: n.leads,
                    })
                    .collect();
                seen.push(self.this_node());
                seen.sort_by(|a, b| a.node_id.cmp(&b.node_id));
                status.nodes = seen;
            }
            Err(error) => {
                tracing::warn!(%error, "replicas could not be read from valkey");
                status.shared_store_ok = false;
            }
        }
        status
    }

    async fn answer_started(&self, conversation: Uuid, ttl: Duration) {
        if let Some(cluster) = &self.cluster
            && let Err(error) = cluster.chat_stops().started(conversation, ttl).await
        {
            tracing::warn!(%error, "chat answer not noted in valkey; stop works only here");
        }
    }

    async fn answer_finished(&self, conversation: Uuid) {
        if let Some(cluster) = &self.cluster
            && let Err(error) = cluster.chat_stops().finished(conversation).await
        {
            tracing::debug!(%error, "chat answer note not removed; it expires");
        }
    }

    async fn stop_answer(&self, conversation: Uuid) -> bool {
        let Some(cluster) = &self.cluster else {
            return false;
        };
        match cluster.chat_stops().stop(conversation).await {
            Ok(sent) => sent,
            Err(error) => {
                tracing::warn!(%error, "chat stop not sent to the other replicas");
                false
            }
        }
    }
}

/// The attempt limiter and credential cache: in this process, and with a cluster also told to
/// and from the other replicas (as are the session revocations of `sessions`).
pub fn share_auth(
    cluster: Option<&Cluster>,
    sessions: &Arc<SessionRegistry>,
    clock: &Arc<dyn Clock>,
) -> (Arc<dyn AttemptLimiter>, Arc<dyn CredentialCache>) {
    let attempts = Arc::new(MemoryAttemptLimiter::new(clock.clone()));
    let cache = Arc::new(TtlCredentialCache::new(clock.clone()));
    let Some(cluster) = cluster else {
        return (attempts, cache);
    };
    sessions.set_peer(Arc::new(cluster.bus.clone()));
    listen_auth(
        &cluster.subscription,
        cluster.node_id.clone(),
        AuthTargets {
            sessions: sessions.clone(),
            cache: cache.clone(),
            attempts: attempts.clone(),
            clock: clock.clone(),
        },
        cluster.stop_token(),
    );
    (
        Arc::new(SharedAttemptLimiter::new(attempts, cluster.bus.clone())),
        Arc::new(SharedCredentialCache::new(cache, cluster.bus.clone())),
    )
}

/// What this replica announces to the others (`doctor` compares them).
#[must_use]
pub fn node_info(cluster: &Cluster, config: &Config, jwt_kid: &str, now: UnixMillis) -> NodeInfo {
    let sealing_key_id = config
        .secrets
        .sealing_key
        .as_ref()
        .and_then(|key| manthan_auth::sealer::ChaChaSealer::parse(key).ok())
        .map(|s| s.sealing_key_id().to_owned())
        .unwrap_or_default();
    NodeInfo {
        node_id: cluster.node_id.clone(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        jwt_kid: jwt_kid.to_owned(),
        sealing_key_id,
        started_at: now.0,
        seen_at: now.0,
        leads: Vec::new(),
    }
}

/// Starts the timer jobs under `leader`, each on one replica at a time, until shutdown:
/// - `files_sweep`: expired uploads (`expires_after_seconds`, `files.default_ttl`);
/// - `auth_challenges`: expired email codes and sign-in challenges;
/// - `retention`: usage and audit rows older than `privacy.usage_retention_days` and
///   `privacy.audit_retention_days`.
pub fn spawn_jobs(
    state: &AppState,
    leader: &Arc<dyn LeaderElection>,
    lease: Duration,
    every: Duration,
) {
    let cancel = state.shutdown.clone();
    {
        let state = state.clone();
        tokio::spawn(run_leader_job(
            leader.clone(),
            "files_sweep",
            lease,
            every,
            cancel.clone(),
            move |_term| {
                let state = state.clone();
                async move {
                    match manthan_gateway::files_api::sweep_once(&state).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!(deleted = n, "expired uploads deleted"),
                        Err(error) => tracing::warn!(%error, "expired upload sweep failed"),
                    }
                }
            },
        ));
    }
    {
        let repos = state.repos.clone();
        let clock = state.clock.clone();
        tokio::spawn(run_leader_job(
            leader.clone(),
            "auth_challenges",
            lease,
            every,
            cancel.clone(),
            move |_term| {
                let repos = repos.clone();
                let now = clock.now();
                async move {
                    match repos.identity.purge_challenges(now).await {
                        Ok(0) => {}
                        Ok(n) => tracing::debug!(deleted = n, "expired sign-in challenges deleted"),
                        Err(error) => tracing::warn!(%error, "challenge clean-up failed"),
                    }
                }
            },
        ));
    }
    {
        let state = state.clone();
        tokio::spawn(run_leader_job(
            leader.clone(),
            "chat_retention",
            lease,
            every,
            cancel.clone(),
            move |_term| {
                let state = state.clone();
                async move { manthan_gateway::chat::retention_sweep_once_logged(&state).await }
            },
        ));
    }
    {
        let state = state.clone();
        tokio::spawn(run_leader_job(
            leader.clone(),
            "retention",
            lease,
            every,
            cancel,
            move |_term| {
                let state = state.clone();
                async move { retention(&state.repos, &state).await }
            },
        ));
    }
}

async fn retention(repos: &Repos, state: &AppState) {
    let global = EvalContext::default();
    let now = state.clock.now().0;
    let usage_days = i64::from(state.flags.privacy_usage_retention_days(&global));
    let audit_days = i64::from(state.flags.privacy_audit_retention_days(&global));
    let usage_before = UnixMillis(now.saturating_sub(usage_days.saturating_mul(DAY_MS)));
    let audit_before = UnixMillis(now.saturating_sub(audit_days.saturating_mul(DAY_MS)));
    match repos.usage.delete_before(usage_before).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(deleted = n, "usage events past their retention deleted"),
        Err(error) => tracing::warn!(%error, "usage retention failed"),
    }
    match repos.audit.delete_before(audit_before).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(deleted = n, "audit entries past their retention deleted"),
        Err(error) => tracing::warn!(%error, "audit retention failed"),
    }
}
