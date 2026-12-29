//! Errors that end a turn or appear as error items.

use serde::{Deserialize, Serialize};

/// What went wrong, as a stable code clients can match on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentErrorCode {
    /// The provider rejected the credentials (log in again or fix the key).
    ProviderAuth,
    /// The provider rate-limited us and retries ran out.
    ProviderRateLimited,
    /// The provider failed (5xx, overload, broken stream) and retries ran out.
    ProviderUnavailable,
    /// The provider rejected the request (bad parameters, unknown model).
    ProviderInvalidRequest,
    /// The conversation no longer fits the model's context window, even after compaction.
    ContextOverflow,
    /// A tool failed in a way the agent could not hand back to the model.
    ToolFailed,
    /// The session store or a settings file could not be read or written.
    Storage,
    /// Configuration is missing or invalid (no provider, no model, bad settings file).
    Config,
    /// The user interrupted the turn.
    Interrupted,
    /// A bug: an invariant did not hold.
    Internal,
}

/// An error with a human-readable message. Never contains secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[error("{code:?}: {message}")]
pub struct AgentError {
    /// Stable code.
    pub code: AgentErrorCode,
    /// What happened and, where possible, what to do about it.
    pub message: String,
}
