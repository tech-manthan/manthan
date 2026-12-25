//! State shared by the replicas of a cluster (`docs/specs/server-v1.md` § Cluster mode):
//! [`LeaderElection`] for background jobs that must run once, and [`WorkerRepo`] for inference
//! engines that register themselves.
//!
//! One server uses [`SingleNodeLeader`]: it always leads. A cluster uses a lease, either in the
//! `leader_leases` table or in Valkey; both implement the same trait.

#![allow(missing_docs)]

use std::time::Duration;

use async_trait::async_trait;
use manthan_protocol::time::UnixMillis;
use serde_json::Value;
use uuid::Uuid;

use crate::repo::RepoError;

/// Who holds a job's lease after a call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Leadership {
    /// This replica leads until `until`; renew before then.
    Leader { until: UnixMillis },
    /// Another replica leads (its id, when known).
    Follower { holder: Option<String> },
}

impl Leadership {
    pub const fn is_leader(&self) -> bool {
        matches!(self, Self::Leader { .. })
    }
}

/// Leader election per job name (`retention`, `usage_rollup`, `budget_alerts`, ...).
///
/// A job runs a step only while `acquire` (or `renew`) said `Leader`, and stops when a renewal
/// fails. Holders are random per process, so a restarted replica is a new holder.
#[async_trait]
pub trait LeaderElection: Send + Sync + 'static {
    /// This replica's holder id.
    fn holder(&self) -> &str;
    /// Takes the lease if it is free or expired, or keeps it if this replica holds it.
    async fn acquire(&self, job: &str, ttl: Duration) -> Result<Leadership, RepoError>;
    /// Extends a held lease; `Follower` if it was lost meanwhile.
    async fn renew(&self, job: &str, ttl: Duration) -> Result<Leadership, RepoError>;
    /// Gives the lease up (on shutdown), so another replica need not wait for it to expire.
    async fn release(&self, job: &str) -> Result<(), RepoError>;
}

/// The election of a single server: always the leader.
#[derive(Clone)]
pub struct SingleNodeLeader {
    holder: String,
    clock: std::sync::Arc<dyn manthan_protocol::time::Clock>,
}

impl std::fmt::Debug for SingleNodeLeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SingleNodeLeader")
            .field("holder", &self.holder)
            .finish_non_exhaustive()
    }
}

impl SingleNodeLeader {
    pub fn new(clock: std::sync::Arc<dyn manthan_protocol::time::Clock>) -> Self {
        Self {
            holder: format!("single-{}", Uuid::now_v7().simple()),
            clock,
        }
    }
}

#[async_trait]
impl LeaderElection for SingleNodeLeader {
    fn holder(&self) -> &str {
        &self.holder
    }

    async fn acquire(&self, _job: &str, ttl: Duration) -> Result<Leadership, RepoError> {
        Ok(Leadership::Leader {
            until: self.clock.now().saturating_add(ttl),
        })
    }

    async fn renew(&self, job: &str, ttl: Duration) -> Result<Leadership, RepoError> {
        self.acquire(job, ttl).await
    }

    async fn release(&self, _job: &str) -> Result<(), RepoError> {
        Ok(())
    }
}

text_enum! {
    /// `workers.engine`.
    WorkerEngine { LlamaServer => "llama_server", Vllm => "vllm", Sglang => "sglang" }
}
text_enum! {
    /// `workers.status`.
    WorkerStatus { Ready => "ready", Draining => "draining", Down => "down" }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkerRow {
    pub id: Uuid,
    pub name: String,
    pub engine: WorkerEngine,
    pub base_url: String,
    pub models: Vec<String>,
    pub status: WorkerStatus,
    /// Engine-reported capacity: `kv_blocks_total`, `kv_blocks_free`, `max_seqs`, `loras`.
    pub capacity: Value,
    pub token_hash: String,
    pub registered_at: UnixMillis,
    pub last_heartbeat_at: UnixMillis,
}

/// Registered inference workers.
#[async_trait]
pub trait WorkerRepo: Send + Sync + 'static {
    /// Inserts, or replaces the row of the same `name` (a worker that restarted).
    async fn register(&self, row: WorkerRow) -> Result<WorkerRow, RepoError>;
    async fn by_token(&self, token_hash: &str) -> Result<WorkerRow, RepoError>;
    /// Updates status, models, capacity and `last_heartbeat_at`.
    async fn heartbeat(
        &self,
        id: Uuid,
        status: WorkerStatus,
        models: Vec<String>,
        capacity: Value,
        now: UnixMillis,
    ) -> Result<WorkerRow, RepoError>;
    /// By name.
    async fn list(&self) -> Result<Vec<WorkerRow>, RepoError>;
    async fn remove(&self, id: Uuid) -> Result<(), RepoError>;
    /// Marks workers silent since `before` as `down`; returns how many.
    async fn mark_silent_down(&self, before: UnixMillis) -> Result<u64, RepoError>;
}
