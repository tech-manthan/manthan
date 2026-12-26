use std::time::Duration;

use async_trait::async_trait;
use manthan_db::{PlanLimits, RepoError};
use manthan_flags::EvalContext;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::UserId;
use manthan_protocol::openai::ModelList;
use uuid::Uuid;

use crate::{Admission, AdmissionError, QueueTicket};

/// Resolves models and admits requests to them.
#[async_trait]
pub trait Router: Send + Sync + 'static {
    /// Checks requests per minute, tokens per day, concurrency and queue depth, then enqueues.
    /// An error becomes a 429 before any byte is sent.
    async fn admit(&self, a: Admission) -> Result<QueueTicket, AdmissionError>;

    /// Resolves a name or alias, checking `models.<name>.enabled` (for `who`) and plan access.
    /// Errors: `model_not_found`, `model_not_allowed`.
    fn resolve_model(
        &self,
        requested: &str,
        who: &EvalContext,
        plan: &PlanLimits,
    ) -> Result<ResolvedModel, ErrorCode>;

    /// `GET /v1/models`: the enabled models this plan may use, plus their aliases, sorted by id.
    fn list_models(&self, who: &EvalContext, plan: &PlanLimits) -> ModelList;

    /// The user's remaining budget, for the `x-ratelimit-*` headers. Consumes nothing.
    async fn limits(&self, user: UserId, plan: &PlanLimits) -> RateLimitSnapshot;

    /// Load of one resolved model; zeros for an unknown one.
    fn queue_stats(&self, model: &str) -> QueueStats;

    /// Re-reads models and aliases after they changed.
    async fn reload_models(&self) -> Result<(), RepoError>;

    /// What the gateway needs beyond [`ResolvedModel`] to send a request and to recover from a
    /// failure: the LoRA adapter named, the fallback chain, the tool-call format. Empty by default.
    fn details(&self, resolved: &ResolvedModel) -> ModelDetails {
        let _ = resolved;
        ModelDetails::default()
    }
}

/// See [`Router::details`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelDetails {
    /// The LoRA adapter the request named (`routing.lora_adapters`): sent upstream as `model`.
    pub adapter: Option<String>,
    /// Model names (aliases resolved) to try in order when this one cannot serve.
    pub fallbacks: Vec<String>,
    /// How the model writes tool calls as text.
    pub tool_call_format: Option<manthan_config::ToolCallFormat>,
    /// The engine behind the model, when known.
    pub engine: Option<manthan_config::ModelEngine>,
    /// The model is served through the `openai_compat` backend (a remote engine, a vLLM or SGLang
    /// sidecar, or registered workers).
    pub openai_compat: bool,
}

/// Result of resolving `model` in a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedModel {
    /// `models.id`.
    pub model_id: Uuid,
    /// Model name (`x-manthan-model`, and `model` in the body).
    pub name: String,
    /// What the client sent, name or alias, for `usage_events`.
    pub requested: String,
    /// `chat`, `completions`, `embeddings`, `tools`, `vision`, `json_schema`, `reasoning`.
    pub capabilities: Vec<String>,
    /// The smaller of the model's and the plan's.
    pub max_context: u32,
    /// The smallest of the model's, the plan's and `limits.max_output_tokens`.
    pub max_output_tokens: u32,
}

/// The values of the `x-ratelimit-*` headers (`docs/specs/api.md` § Rate-limit headers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateLimitSnapshot {
    /// Requests per minute.
    pub limit_requests: u32,
    /// Requests left now.
    pub remaining_requests: u32,
    /// Until the request budget is full again.
    pub reset_requests: Duration,
    /// Tokens per UTC day.
    pub limit_tokens: u64,
    /// Tokens left today.
    pub remaining_tokens: u64,
    /// Until the UTC day ends.
    pub reset_tokens: Duration,
}

/// Load of one model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueStats {
    /// Requests waiting.
    pub queued: u32,
    /// Requests holding a lease.
    pub active: u32,
}

/// Counter store behind the limits: in memory for one server, Valkey for a cluster
/// (`docs/specs/server-v1.md` § Cluster mode). A shared store that cannot be reached fails
/// closed for `take` (an `Err` with a short retry) and logs; counters read as 0.
#[async_trait]
pub trait RateLimitStore: Send + Sync + 'static {
    /// Takes `cost` from a token bucket. `Ok(remaining)`, or `Err(retry_after)` and takes nothing.
    async fn take(
        &self,
        key: &str,
        cost: u32,
        capacity: u32,
        refill_per_sec: f64,
    ) -> Result<u32, Duration>;

    /// Adds to a daily counter and returns the new total. The key includes the UTC day.
    async fn add_daily(&self, key: &str, amount: u64) -> u64;

    /// Reads a daily counter.
    async fn get_daily(&self, key: &str) -> u64;

    /// Adds to a counter that lives for `ttl` after its first write and returns the new total.
    /// The key names its period (for example the UTC month of a monthly token quota or an org
    /// budget), so a new period starts at zero. The default keeps it like a daily counter, which
    /// is right for stores that never forget a key.
    async fn add_window(&self, key: &str, amount: u64, ttl: Duration) -> u64 {
        let _ = ttl;
        self.add_daily(key, amount).await
    }

    /// Reads a counter of [`Self::add_window`].
    async fn get_window(&self, key: &str) -> u64 {
        self.get_daily(key).await
    }

    /// Takes one of `limit` concurrent slots under `key` (concurrent streams per user or key
    /// across every replica), held at most `lease` unless released first. `false`: all taken.
    ///
    /// A single server already counts streams in process, so the default always grants; a
    /// shared store (Valkey) counts for real and drops slots whose holder died with the lease.
    async fn acquire_slot(&self, key: &str, holder: &str, limit: u32, lease: Duration) -> bool {
        let _ = (key, holder, limit, lease);
        true
    }

    /// Gives back a slot of [`Self::acquire_slot`].
    async fn release_slot(&self, key: &str, holder: &str) {
        let _ = (key, holder);
    }

    /// `Some(lease)` when this store counts concurrent streams across replicas: the router then
    /// takes a slot here for each request, held at most `lease` unless renewed (every third of
    /// it while the request runs) or released. `None` (the default): the router counts in
    /// process only, as one server needs.
    fn slot_lease(&self) -> Option<Duration> {
        None
    }

    /// For `/readyz` and `doctor`: `Err` with a message (no credentials) when the store cannot
    /// be reached. Memory stores are always fine.
    async fn check(&self) -> Result<(), String> {
        Ok(())
    }
}
