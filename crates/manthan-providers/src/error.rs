//! Provider errors, normalised across providers.

use std::time::Duration;

/// A failed provider call. Messages never contain API keys or tokens.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderError {
    /// 401/403: missing, wrong or expired credentials.
    #[error("authentication failed: {0}")]
    Auth(String),
    /// 429 after the configured retries.
    #[error("rate limited")]
    RateLimited {
        /// The provider's `Retry-After`, if sent.
        retry_after: Option<Duration>,
    },
    /// 5xx, overload, or a connection failure after the configured retries.
    #[error("provider unavailable: {0}")]
    Unavailable(String),
    /// The prompt does not fit the model's context window.
    #[error("context length exceeded: {0}")]
    ContextLength(String),
    /// The provider rejected the request (4xx other than the above).
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// The model is unknown to the provider.
    #[error("unknown model {0}")]
    UnknownModel(String),
    /// The response could not be parsed (broken SSE, bad JSON).
    #[error("protocol error: {0}")]
    Protocol(String),
    /// The provider or model cannot do what was asked (e.g. tools on a model without them).
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The configuration is unusable (missing key env variable, bad URL).
    #[error("config: {0}")]
    Config(String),
}
