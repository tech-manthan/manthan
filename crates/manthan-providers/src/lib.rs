//! Model providers: one trait, [`ModelProvider`], and adapters for Manthan Server, Anthropic
//! Messages, OpenAI, and any OpenAI-compatible endpoint.
//!
//! Adapters normalise tool calls, stop reasons, usage and errors into the types here, so the
//! agent core never sees a provider's wire format. Base URLs and model ids always come from
//! [`config::ProviderConfig`]; nothing here has a built-in endpoint or model name.
//!
//! Contract: `docs/specs/agent-interfaces.md` § Providers.

pub mod anthropic;
mod caps;
pub mod chat;
pub mod config;
pub mod credentials;
pub mod error;
mod http;
mod openai;
mod sse;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod think;

use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;

pub use caps::IMAGE_TOKENS;
pub use chat::{
    CachePoint, ChatRequest, ContentBlock, Message, ProviderEvent, ReasoningEffort, Role,
    StopReason, ToolChoice,
};
pub use config::{ModelOverrides, ProviderConfig, ProviderKind};
pub use credentials::{Credentials, Secret, TokenSource};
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

    /// Embeddings of `inputs` by `model`, one vector per input, in order (`POST
    /// /embeddings`, OpenAI format). Providers without an embeddings endpoint answer
    /// [`ProviderError::Unsupported`].
    async fn embed(&self, model: &str, inputs: &[String]) -> Result<Vec<Vec<f32>>, ProviderError> {
        let _ = (model, inputs);
        Err(ProviderError::Unsupported(format!(
            "provider {} offers no embeddings",
            self.name()
        )))
    }

    /// Transcribes audio (`POST /audio/transcriptions` on Manthan Server, OpenAI and
    /// compatible servers). Providers without such an endpoint answer
    /// [`ProviderError::Unsupported`].
    async fn transcribe(
        &self,
        request: TranscriptionRequest,
    ) -> Result<Transcription, ProviderError> {
        let _ = request;
        Err(ProviderError::Unsupported(format!(
            "provider {} cannot transcribe audio",
            self.name()
        )))
    }
}

/// Audio to transcribe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptionRequest {
    /// Model id as the provider names it (a model with the transcription capability).
    pub model: String,
    /// File name sent with the audio (its extension tells some servers the format).
    pub file_name: String,
    /// The audio bytes.
    pub audio: Vec<u8>,
    /// ISO 639-1 language (`None`: the server detects it).
    pub language: Option<String>,
}

/// A transcript with timed segments when the server gives them.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Transcription {
    /// The whole text.
    #[serde(default)]
    pub text: String,
    /// Timed segments.
    #[serde(default)]
    pub segments: Vec<TranscriptionSegment>,
}

/// One timed piece of a transcript.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TranscriptionSegment {
    /// Start, in seconds.
    pub start: f64,
    /// End, in seconds.
    pub end: f64,
    /// Text.
    pub text: String,
}

/// Builds the provider configured as `[providers.<name>]`.
///
/// `manthan-server` needs the device-login token ([`Credentials::Token`]) or an API key;
/// `anthropic` and `openai` need an API key (from `api_key_env`, see
/// [`Credentials::from_env`]); `openai-compatible` takes either or none.
///
/// # Errors
/// [`ProviderError::Config`] for missing credentials, a non-HTTP `base_url`, or a bad or
/// secret-carrying header in `headers`.
pub fn build(
    name: &str,
    config: &ProviderConfig,
    credentials: &Credentials,
) -> Result<Arc<dyn ModelProvider>, ProviderError> {
    use http::{Auth, Http};
    let missing = |what: &str| ProviderError::Config(format!("provider {name}: {what}"));
    match (config.kind, credentials) {
        (ProviderKind::ManthanServer, Credentials::None) => {
            return Err(missing(
                "not logged in (run `manthan login`) and no api_key_env",
            ));
        }
        (ProviderKind::Anthropic | ProviderKind::Openai, Credentials::None) => {
            return Err(missing("no API key (set api_key_env)"));
        }
        (ProviderKind::Anthropic | ProviderKind::Openai, Credentials::Token(_)) => {
            return Err(missing("needs an API key, not a login token"));
        }
        _ => {}
    }
    Ok(match config.kind {
        ProviderKind::Anthropic => {
            let http = Http::new(
                config,
                Auth::new(credentials, true),
                &[("anthropic-version", anthropic::API_VERSION)],
            )?;
            Arc::new(anthropic::AnthropicProvider::new(name, config, http))
        }
        kind => {
            let flavor = match kind {
                ProviderKind::ManthanServer => openai::Flavor::Manthan,
                ProviderKind::Openai => openai::Flavor::OpenAi,
                _ => openai::Flavor::Compatible,
            };
            let http = Http::new(config, Auth::new(credentials, false), &[])?;
            Arc::new(openai::OpenAiProvider::new(name, flavor, config, http))
        }
    })
}
