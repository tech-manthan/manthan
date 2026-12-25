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
    /// `chat`, `completions`, `embeddings`, `tools`, `vision`, `json_schema`.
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

/// Counter store behind the limits, so Valkey can replace memory later (multi-server).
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
}
