use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use manthan_backends::{Backend, BackendError};
use manthan_db::PlanLimits;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ApiKeyId, RequestId, UserId};
use manthan_protocol::manthan::{Priority, Role};
use tokio::sync::watch;

/// A request asking for a slot.
#[derive(Clone, Debug)]
pub struct Admission {
    /// The request id.
    pub request_id: RequestId,
    /// Who pays.
    pub user_id: UserId,
    /// The key used, if any.
    pub api_key_id: Option<ApiKeyId>,
    /// The caller's current role (from the database, not a token), for flag rules with `roles`.
    pub role: Role,
    /// Plan row with the flag caps applied.
    pub plan: Arc<PlanLimits>,
    /// Resolved model name, not an alias.
    pub model: String,
    /// Already clamped to the plan's `priority_max`.
    pub priority: Priority,
    /// Prompt tokens + `max_tokens`, for the daily-quota pre-check.
    pub estimated_tokens: u32,
}

/// Why a request was refused.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum AdmissionError {
    /// → `rate_limit_exceeded`.
    #[error("rate limited")]
    RateLimited {
        /// When a request will pass.
        retry_after: Duration,
    },
    /// → `tokens_per_day_exceeded`.
    #[error("daily tokens")]
    TokensPerDay {
        /// Until the UTC day ends.
        retry_after: Duration,
    },
    /// → `concurrency_limit_exceeded`.
    #[error("concurrency")]
    Concurrency,
    /// → `queue_full`.
    #[error("queue full")]
    QueueFull {
        /// Estimate.
        retry_after: Duration,
    },
    /// → `queue_timeout`.
    #[error("queue timeout")]
    QueueTimeout,
    /// The model could not be loaded.
    #[error(transparent)]
    Backend(#[from] BackendError),
}

impl AdmissionError {
    /// The code for the client (`docs/specs/errors.md`).
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::RateLimited { .. } => ErrorCode::RateLimitExceeded,
            Self::TokensPerDay { .. } => ErrorCode::TokensPerDayExceeded,
            Self::Concurrency => ErrorCode::ConcurrencyLimitExceeded,
            Self::QueueFull { .. } => ErrorCode::QueueFull,
            Self::QueueTimeout => ErrorCode::QueueTimeout,
            Self::Backend(error) => match error {
                BackendError::Upstream { .. } | BackendError::Cancelled => ErrorCode::BackendError,
                BackendError::Timeout => ErrorCode::BackendTimeout,
                BackendError::Unavailable { .. } => ErrorCode::ModelUnavailable,
                BackendError::BadRequest { code, .. } => *code,
            },
        }
    }

    /// For the `Retry-After` header (round up to seconds). Every 429 has one.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::RateLimited { retry_after }
            | Self::TokensPerDay { retry_after }
            | Self::QueueFull { retry_after } => Some(*retry_after),
            // When one of the user's own requests ends is unknown.
            Self::Concurrency => Some(Duration::from_secs(1)),
            Self::Backend(BackendError::Unavailable { retry_after, .. }) => *retry_after,
            Self::QueueTimeout | Self::Backend(_) => None,
        }
    }
}

/// Where a queued request stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueStatus {
    /// Requests ahead, 0 = next.
    pub position: u32,
    /// Time in the queue so far.
    pub waited: Duration,
}

/// Held while queued. Dropping it removes the request from the queue.
pub struct QueueTicket {
    position: watch::Receiver<QueueStatus>,
    ready: BoxFuture<'static, Result<Lease, AdmissionError>>,
}

impl QueueTicket {
    /// `ready` resolves when a slot is granted, with `QueueTimeout` after `ops.queue.max_wait`.
    /// Dropping it must take the request out of the queue.
    pub fn new(
        position: watch::Receiver<QueueStatus>,
        ready: BoxFuture<'static, Result<Lease, AdmissionError>>,
    ) -> Self {
        Self { position, ready }
    }

    /// Updates for the `: queue position=` comments.
    pub fn position(&self) -> watch::Receiver<QueueStatus> {
        self.position.clone()
    }

    /// Waits for a slot.
    pub async fn ready(self) -> Result<Lease, AdmissionError> {
        self.ready.await
    }
}

impl fmt::Debug for QueueTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueueTicket")
            .field("status", &*self.position.borrow())
            .finish_non_exhaustive()
    }
}

/// What the router keeps inside a [`Lease`]. Dropping it releases the slot and the concurrency
/// count, whether or not `finish` was called.
pub trait LeaseGuard: Send {
    /// Records the actual usage, then releases.
    fn finish(self: Box<Self>, prompt_tokens: u32, completion_tokens: u32);
}

/// Held while the backend runs. Dropping it releases the slot and the concurrency count.
pub struct Lease {
    /// The loaded model.
    pub backend: Arc<dyn Backend>,
    guard: Option<Box<dyn LeaseGuard>>,
}

impl Lease {
    /// `None` = nothing to release.
    pub fn new(backend: Arc<dyn Backend>, guard: Option<Box<dyn LeaseGuard>>) -> Self {
        Self { backend, guard }
    }

    /// Records the actual usage (for tokens per day) when the request ends.
    pub fn finish(self, prompt_tokens: u32, completion_tokens: u32) {
        if let Some(guard) = self.guard {
            guard.finish(prompt_tokens, completion_tokens);
        }
    }
}

impl fmt::Debug for Lease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lease")
            .field("model", &self.backend.model_name())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use manthan_backends::BackendError;

    use super::AdmissionError;

    /// Row 51: a 503 `model_unavailable` carries the delay the model manager knows.
    #[test]
    fn model_unavailable_keeps_the_backend_delay() {
        let later = BackendError::Unavailable {
            message: "busy".to_owned(),
            retry_after: Some(Duration::from_secs(7)),
        };
        let error = AdmissionError::Backend(later);
        assert_eq!(error.retry_after(), Some(Duration::from_secs(7)));
        let unknown = AdmissionError::Backend(BackendError::unavailable("gone"));
        assert_eq!(unknown.retry_after(), None);
    }
}
