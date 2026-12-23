//! Model providers: one trait, [`ModelProvider`], and adapters for Manthan Server, Anthropic
//! Messages, OpenAI, and any OpenAI-compatible endpoint (workstream 2.A).
//!
//! Adapters normalise tool calls, stop reasons, usage and errors into the types here, so the
//! agent core never sees a provider's wire format. Base URLs and model ids always come from
//! [`config::ProviderConfig`]; nothing here has a built-in endpoint or model name.
//!
//! Contract: `docs/specs/agent-interfaces.md` § Providers.

pub mod chat;
pub mod config;
pub mod error;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use async_trait::async_trait;
use futures::stream::BoxStream;

pub use chat::{
    CachePoint, ChatRequest, ContentBlock, Message, ProviderEvent, ReasoningEffort, Role,
    StopReason, ToolChoice,
};
pub use config::{ProviderConfig, ProviderKind};
pub use error::ProviderError;

/// What a model can do. Comes from the provider (Manthan Server `/v1/models`, Anthropic model
/// list) with `[providers.<name>.models.<id>]` config overriding each field.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent capability flags, not a state machine
pub struct ModelCapabilities {
    /// Context window in tokens.
    pub context_window: u64,
    /// Largest `max_output_tokens` the model accepts.
    pub max_output_tokens: u64,
    /// Accepts images.
    pub vision: bool,
    /// Supports native tool calling (otherwise the adapter refuses tool requests).
    pub tool_calling: bool,
    /// Can return several tool calls in one response.
    pub parallel_tool_calls: bool,
    /// Emits reasoning ("thinking") content.
    pub reasoning: bool,
    /// How prompt caching works for this model.
    pub prompt_cache: PromptCache,
}

/// Prompt-cache behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptCache {
    /// No cache; [`CachePoint`]s are ignored.
    None,
    /// The server reuses the longest matching prefix by itself (llama.cpp, vLLM, OpenAI):
    /// keep the prefix byte-stable.
    AutomaticPrefix,
    /// Explicit breakpoints (Anthropic `cache_control`); [`CachePoint`]s are honoured.
    Breakpoints,
}

/// A model the provider offers.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelInfo {
    /// Model id as the provider names it.
    pub id: String,
    /// Capabilities, if the provider reports them (else from config, else unknown).
    pub capabilities: Option<ModelCapabilities>,
}

/// A token count for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TokenCount {
    /// Tokens the request's prompt (system + tools + messages) takes.
    pub tokens: u64,
    /// `true` when counted by the model's tokenizer (Manthan Server `/tokenize`, Anthropic
    /// `count_tokens`), `false` for an estimate.
    pub exact: bool,
}

/// Stream of normalised events for one model call. Dropping it cancels the HTTP request.
pub type ProviderStream = BoxStream<'static, Result<ProviderEvent, ProviderError>>;

/// One configured model provider. Cheap to share as `Arc<dyn ModelProvider>`.
#[async_trait]
pub trait ModelProvider: Send + Sync + 'static {
    /// The provider's config name (`[providers.<name>]`).
    fn name(&self) -> &str;

    /// Models the provider offers (for `/model`).
    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError>;

    /// Capabilities of one model: provider-reported values with config overrides applied.
    async fn capabilities(&self, model: &str) -> Result<ModelCapabilities, ProviderError>;

    /// Starts a streaming chat call. Retries on 429/5xx with backoff (respecting
    /// `Retry-After`) happen inside, before the first event; once events flow, an error ends
    /// the stream. The stream ends after exactly one [`ProviderEvent::Stop`] or an error.
    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError>;

    /// Counts the prompt tokens of `request` (its `max_output_tokens` is ignored).
    async fn count_tokens(&self, request: &ChatRequest) -> Result<TokenCount, ProviderError>;
}

/// Pre-approved dependencies this crate's workstream will use
/// (`docs/specs/agent-interfaces.md` § Dependencies). Referenced so `Cargo.lock` already holds
/// them; delete a line once the crate uses that dependency for real.
mod reserved_deps {
    use reqwest as _;
}
