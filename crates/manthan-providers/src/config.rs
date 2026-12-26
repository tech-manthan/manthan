//! `[providers.<name>]` in `~/.manthan/config.toml`.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

/// Which wire protocol a provider speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    /// Manthan Server: OpenAI format, device-login token, `/tokenize`, `/v1/flags`.
    ManthanServer,
    /// Anthropic Messages API.
    Anthropic,
    /// OpenAI Chat Completions API.
    Openai,
    /// Any OpenAI-compatible endpoint (Ollama, vLLM, llama-server, OpenRouter, ...).
    OpenaiCompatible,
}

/// One provider's settings. There are no defaults for `base_url` or model ids.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    /// Wire protocol.
    pub kind: ProviderKind,
    /// API base, e.g. the server's `public_url` + `/v1`. Required.
    pub base_url: Url,
    /// Name of the env variable holding the API key (`manthan-server` providers use the
    /// stored device-login token instead).
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Extra HTTP headers (no secrets: those come from env).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Per-request timeout until the first byte.
    #[serde(default = "default_connect_timeout", with = "duration_secs")]
    pub first_byte_timeout: Duration,
    /// Retries of a failed model call before giving up: 408, 429 and 5xx answers and
    /// connection failures (here, before the response starts), and streams that break before
    /// anything of them was shown (by the agent, unless `agent.stream_retries` is set). `0`:
    /// no retry at all.
    #[serde(default = "default_max_retries")]
    pub max_retries: u32,
    /// First backoff between retries, in milliseconds; it doubles per attempt (with jitter) up
    /// to `retry_max_backoff_ms`. A `Retry-After` from the provider replaces it.
    #[serde(default = "default_retry_initial_backoff_ms")]
    pub retry_initial_backoff_ms: u64,
    /// Longest computed backoff, in milliseconds.
    #[serde(default = "default_retry_max_backoff_ms")]
    pub retry_max_backoff_ms: u64,
    /// Longest `Retry-After` the adapter waits for, in seconds; a longer one fails at once with
    /// [`crate::ProviderError::RateLimited`] carrying the provider's value.
    #[serde(default = "default_retry_max_wait_secs")]
    pub retry_max_wait_secs: u64,
    /// Place prompt-cache breakpoints (Anthropic `cache_control`) at the request's
    /// [`crate::CachePoint`]s. `false` sends none.
    #[serde(default = "default_prompt_cache")]
    pub prompt_cache: bool,
    /// Read `<think>…</think>` at the start of an answer (open-weight models whose server
    /// leaves the model's thinking in the text) as the model's reasoning, shown folded like
    /// any other thinking. `false` keeps the text as the model wrote it. OpenAI-format
    /// providers only.
    #[serde(default = "default_think_tags")]
    pub think_tags: bool,
    /// Per-model capability overrides, keyed by model id.
    #[serde(default)]
    pub models: BTreeMap<String, ModelOverrides>,
}

/// Capability overrides for one model (any field left out keeps the provider's value).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelOverrides {
    /// Context window.
    pub context_window: Option<u64>,
    /// Output cap.
    pub max_output_tokens: Option<u64>,
    /// Vision.
    pub vision: Option<bool>,
    /// Tool calling.
    pub tool_calling: Option<bool>,
}

fn default_connect_timeout() -> Duration {
    Duration::from_secs(120)
}

/// `max_retries` when the config leaves it out.
pub const DEFAULT_MAX_RETRIES: u32 = 4;

fn default_max_retries() -> u32 {
    DEFAULT_MAX_RETRIES
}

fn default_retry_initial_backoff_ms() -> u64 {
    500
}

fn default_retry_max_backoff_ms() -> u64 {
    8_000
}

fn default_retry_max_wait_secs() -> u64 {
    60
}

fn default_prompt_cache() -> bool {
    true
}

fn default_think_tags() -> bool {
    true
}

/// Serde for a `Duration` as whole seconds.
mod duration_secs {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u64(d.as_secs())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        u64::deserialize(d).map(Duration::from_secs)
    }
}
