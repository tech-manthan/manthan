//! Token usage and context-window fill.

use serde::{Deserialize, Serialize};

/// Tokens one model call (or a sum of calls) used, normalised across providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Usage {
    /// Prompt tokens processed, excluding cache reads.
    pub input_tokens: u64,
    /// Generated tokens, including reasoning tokens.
    pub output_tokens: u64,
    /// Prompt tokens served from the provider's prompt cache.
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// Prompt tokens written to the provider's prompt cache (Anthropic reports these).
    #[serde(default)]
    pub cache_write_tokens: u64,
}

/// How full the context window is, for the token meter and compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ContextUsage {
    /// Tokens the next request would send (system + tools + memory + history).
    pub used_tokens: u64,
    /// The model's context window (from provider capabilities or config).
    pub limit_tokens: u64,
    /// `true` when `used_tokens` came from the model's tokenizer, `false` for an estimate.
    pub exact: bool,
}
