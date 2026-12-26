//! Cluster mode in the server: what [`crate::boot`] connects when `cluster.mode = "cluster"`, and
//! the background jobs that run on exactly one replica (on the only one in single mode).

use std::sync::Arc;
use std::time::Duration;

use manthan_auth::{
    AttemptLimiter, CredentialCache, MemoryAttemptLimiter, SessionRegistry, TtlCredentialCache,
};
use manthan_cluster::{
    AuthTargets, Cluster, NodeInfo, SharedAttemptLimiter, SharedCredentialCache, listen_auth,
};
use manthan_config::Config;
use manthan_db::{Database, LeaderElection, Repos, SingleNodeLeader, run_leader_job};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_gateway::AppState;
use manthan_gateway::health::ReadyCheck;
use manthan_protocol::time::{Clock, UnixMillis};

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
) -> Result<(Option<Arc<Cluster>>, Arc<dyn LeaderElection>), Error> {
    if !config.cluster.is_cluster() {
        return Ok((None, Arc::new(SingleNodeLeader::new(clock.clone()))));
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
    Ok((cluster, leader))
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
