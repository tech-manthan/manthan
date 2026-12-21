use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::RequestId;
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, CompletionRequest,
    EmbeddingRequest, EmbeddingResponse, TextCompletion,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Per-request control, next to the OpenAI body.
#[derive(Clone, Debug)]
pub struct BackendRequestCtx {
    /// The request id.
    pub request_id: RequestId,
    /// Cancelled on client disconnect or timeout.
    pub cancel: CancellationToken,
    /// From `limits.request_timeout`.
    pub deadline: Instant,
}

/// One loaded model endpoint: a running sidecar, a remote URL, or the mock.
///
/// The gateway passes requests that already went through `validate()`, with `max_tokens` set to the
/// effective cap and `extra` replaced by the result of `backend_params()`. Backends build the
/// upstream body from typed fields, `extra` and the gateway-owned values of `docs/specs/config.md`
/// § Backend request body, and re-emit typed chunks; raw upstream frames are never relayed.
#[async_trait]
pub trait Backend: Send + Sync + 'static {
    /// The model served.
    fn model_name(&self) -> &str;

    /// Chat completion in one piece.
    async fn chat(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<ChatCompletion, BackendError>;

    /// Dropping the stream (or cancelling `ctx.cancel`) aborts the upstream request.
    async fn chat_stream(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError>;

    /// Text completion in one piece.
    async fn completion(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<TextCompletion, BackendError>;

    /// Like [`Backend::chat_stream`] for text completions.
    async fn completion_stream(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError>;

    /// Embeddings.
    async fn embed(
        &self,
        req: EmbeddingRequest,
        ctx: BackendRequestCtx,
    ) -> Result<EmbeddingResponse, BackendError>;

    /// Token count for context checks (llama-server `/tokenize`).
    async fn count_tokens(&self, text: &str) -> Result<u32, BackendError>;

    /// Asks the endpoint.
    async fn health(&self) -> BackendHealth;

    /// Slots for the router (llama-server `/slots` or `/metrics`), from memory.
    fn capacity(&self) -> Capacity;
}

/// Parallel requests a backend can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capacity {
    /// Slots in total.
    pub slots_total: u32,
    /// Slots in use.
    pub slots_busy: u32,
}

/// Whether a backend can serve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendHealth {
    /// Serving.
    Ready,
    /// Starting up.
    Loading,
    /// Broken, and why.
    Unhealthy(String),
}

/// Why a backend call failed.
#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    /// The upstream answered with an error → `backend_error`.
    #[error("upstream error {status}: {message}")]
    Upstream {
        /// HTTP status.
        status: u16,
        /// For logs only.
        message: String,
    },
    /// → `backend_timeout`.
    #[error("timeout")]
    Timeout,
    /// The client is gone; nobody reads the answer.
    #[error("cancelled")]
    Cancelled,
    /// → `model_unavailable`, with `Retry-After` when the delay is known.
    #[error("unavailable: {message}")]
    Unavailable {
        /// For logs only.
        message: String,
        /// When trying again may succeed: the rest of a restart backoff or of
        /// `models.min_resident`. `None` when unknown.
        retry_after: Option<std::time::Duration>,
    },
    /// The request itself is at fault, e.g. `context_length_exceeded` from upstream.
    #[error("bad request: {message}")]
    BadRequest {
        /// Code for the client.
        code: ErrorCode,
        /// Message for the client.
        message: String,
        /// The offending field.
        param: Option<String>,
    },
}

impl BackendError {
    /// [`BackendError::Unavailable`] with no known delay.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::Unavailable {
            message: message.into(),
            retry_after: None,
        }
    }
}
