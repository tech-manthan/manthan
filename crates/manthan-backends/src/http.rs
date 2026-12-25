//! [`LlamaServerBackend`] and [`OpenAiCompatBackend`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_config::Secret;
use manthan_flags::Flags;
use manthan_protocol::openai::audio::Transcription;
use manthan_protocol::openai::rerank::{RerankRequest, RerankResponse};
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, CompletionRequest,
    EmbeddingRequest, EmbeddingResponse, TextCompletion,
};
use serde_json::json;
use tokio::time::Instant;
use url::Url;

use crate::backend::unsupported;
use crate::body::{self, Owned};
use crate::client::{Client, UpstreamRerank, UpstreamTranscription, protocol_error};
use crate::extra;
use crate::{Backend, BackendError, BackendHealth, BackendRequestCtx, Capacity, TranscriptionJob};

/// The HTTP client for backends: no proxy (a sidecar is local, and a proxy would see its key) and
/// no redirects (they could carry the key elsewhere).
pub fn backend_http_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .build()
}

/// One llama-server sidecar.
#[derive(Clone)]
pub struct LlamaServerBackend {
    client: Client,
}

impl LlamaServerBackend {
    /// Every HTTP call to the sidecar sends `Authorization: Bearer <api_key>`.
    pub fn new(base_url: Url, api_key: Secret<String>, http: reqwest::Client) -> Self {
        let client = Client::new(base_url, Some(api_key), http, true);
        Self { client }
    }
}

/// A remote endpoint that speaks the OpenAI API, e.g. vLLM.
#[derive(Clone)]
pub struct OpenAiCompatBackend {
    client: Client,
    no_tokenizer: Arc<AtomicBool>,
}

/// One whisper.cpp `whisper-server` sidecar (started with
/// `--inference-path /v1/audio/transcriptions`). It has no API key and serves one request at a
/// time; it only transcribes.
#[derive(Clone)]
pub struct WhisperBackend {
    client: Client,
}

impl WhisperBackend {
    /// `base_url` is the sidecar's root, e.g. `http://127.0.0.1:<port>/`.
    pub fn new(base_url: Url, http: reqwest::Client) -> Self {
        Self {
            client: Client::new(base_url, None, http, false),
        }
    }

    /// The model name it reports.
    #[must_use]
    pub fn with_model(mut self, name: &str) -> Self {
        self.client.model = name.into();
        self.client.slots = 1;
        self
    }
}

impl OpenAiCompatBackend {
    /// `base_url` is the part before `/chat/completions`, e.g. `https://host/v1`. It and the key
    /// come from the config file only (T-SSRF-02).
    pub fn new(base_url: Url, api_key: Option<Secret<String>>, http: reqwest::Client) -> Self {
        Self {
            client: Client::new(base_url, api_key, http, false),
            no_tokenizer: Arc::default(),
        }
    }
}

macro_rules! builders {
    ($backend:ty) => {
        impl $backend {
            /// The model name it reports and sends, and how many requests it takes at once.
            #[must_use]
            pub fn with_model(mut self, name: &str, slots: u32) -> Self {
                self.client.model = name.into();
                self.client.slots = slots;
                self
            }

            /// Ceiling for `max_tokens`, also used when a request has none.
            #[must_use]
            pub fn with_max_output_tokens(mut self, max: u32) -> Self {
                self.client.max_tokens = max;
                self
            }

            /// Reads `limits.upstream_idle_timeout` from these flags for each stream.
            #[must_use]
            pub fn with_flags(mut self, flags: Arc<dyn Flags>) -> Self {
                self.client.flags = Some(flags);
                self
            }
        }
    };
}
builders!(LlamaServerBackend);
builders!(OpenAiCompatBackend);

impl Client {
    fn owned(&self, stream: bool, deadline: Instant) -> Owned<'_> {
        Owned {
            model: &self.model,
            max_tokens: self.max_tokens,
            stream,
            llama: self.llama.then_some(deadline),
        }
    }
}

/// Implements [`Backend`]: the calls that are the same for both, with the path prefix of the
/// endpoint, then the backend's own methods.
macro_rules! backend {
    ($backend:ty, $prefix:literal, $($own:tt)*) => {
        #[async_trait]
        impl Backend for $backend {
        fn model_name(&self) -> &str {
            &self.client.model
        }

        async fn chat(
            &self,
            req: ChatCompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<ChatCompletion, BackendError> {
            let body = body::chat(&req, &self.client.owned(false, ctx.deadline))?;
            let path = concat!($prefix, "chat/completions");
            self.client.call(path, &body, &ctx).await
        }

        async fn chat_stream(
            &self,
            req: ChatCompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError> {
            let body = body::chat(&req, &self.client.owned(true, ctx.deadline))?;
            let path = concat!($prefix, "chat/completions");
            self.client.stream(path, &body, ctx).await
        }

        async fn completion(
            &self,
            req: CompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<TextCompletion, BackendError> {
            let body = body::completion(&req, &self.client.owned(false, ctx.deadline))?;
            let path = concat!($prefix, "completions");
            self.client.call(path, &body, &ctx).await
        }

        async fn completion_stream(
            &self,
            req: CompletionRequest,
            ctx: BackendRequestCtx,
        ) -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError> {
            let body = body::completion(&req, &self.client.owned(true, ctx.deadline))?;
            let path = concat!($prefix, "completions");
            self.client.stream(path, &body, ctx).await
        }

        async fn embed(
            &self,
            req: EmbeddingRequest,
            ctx: BackendRequestCtx,
        ) -> Result<EmbeddingResponse, BackendError> {
            let body = body::embedding(&req, &self.client.model)?;
            let path = concat!($prefix, "embeddings");
            self.client.call(path, &body, &ctx).await
        }

        async fn rerank(
            &self,
            req: RerankRequest,
            ctx: BackendRequestCtx,
        ) -> Result<RerankResponse, BackendError> {
            let body = extra::rerank_body(&req, &self.client.model);
            let path = concat!($prefix, "rerank");
            let answer: UpstreamRerank = self.client.call(path, &body, &ctx).await?;
            extra::rerank_answer(answer, &req, &self.client.model)
        }

        /// Requests running through this backend. A cancelled one counts until its slot is free.
        fn capacity(&self) -> Capacity {
            self.client.capacity()
        }

        $($own)*
        }
    };
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

backend! {
    LlamaServerBackend, "v1/",

    async fn count_tokens(&self, text: &str) -> Result<u32, BackendError> {
        let answer = self
            .client
            .ask("tokenize", &json!({"content": text}))
            .await?;
        let tokens = answer["tokens"].as_array().ok_or_else(protocol_error)?;
        Ok(count(tokens.len()))
    }

    async fn health(&self) -> BackendHealth {
        match self.client.probe("health").await {
            Ok((status, _)) if status.is_success() => BackendHealth::Ready,
            Ok((status, _)) if status.as_u16() == 503 => BackendHealth::Loading,
            Ok((status, _)) => BackendHealth::Unhealthy(format!("health check got {status}")),
            Err(error) => BackendHealth::Unhealthy(error.to_string()),
        }
    }
}

backend! {
    OpenAiCompatBackend, "",

    async fn transcribe(
        &self,
        req: TranscriptionJob,
        ctx: BackendRequestCtx,
    ) -> Result<Transcription, BackendError> {
        let form = extra::transcription_form(&req, &self.client.model);
        let answer: UpstreamTranscription =
            self.client.call_form("audio/transcriptions", form, &ctx).await?;
        Ok(extra::transcription_answer(answer))
    }

    /// Uses vLLM's `/tokenize` when the server has it, else a cautious estimate of one token per
    /// three bytes: the OpenAI API has no tokenizer endpoint.
    async fn count_tokens(&self, text: &str) -> Result<u32, BackendError> {
        let estimate = count(text.len().div_ceil(3));
        if self.no_tokenizer.load(Ordering::Relaxed) {
            return Ok(estimate);
        }
        let body = json!({"model": &*self.client.model, "prompt": text});
        match self.client.at_root().ask("tokenize", &body).await {
            Ok(answer) => {
                let tokens = answer["count"].as_u64();
                Ok(tokens.map_or(estimate, |n| u32::try_from(n).unwrap_or(u32::MAX)))
            }
            Err(BackendError::Upstream { .. } | BackendError::BadRequest { .. }) => {
                self.no_tokenizer.store(true, Ordering::Relaxed);
                Ok(estimate)
            }
            Err(error) => Err(error),
        }
    }

    async fn health(&self) -> BackendHealth {
        match self.client.probe("models").await {
            Ok((status, _)) if status.is_success() => BackendHealth::Ready,
            Ok((status, _)) if status.as_u16() == 503 => BackendHealth::Loading,
            Ok((status, _)) => BackendHealth::Unhealthy(format!("health check got {status}")),
            Err(error) => BackendHealth::Unhealthy(error.to_string()),
        }
    }
}

#[async_trait]
impl Backend for WhisperBackend {
    fn model_name(&self) -> &str {
        &self.client.model
    }

    async fn chat(
        &self,
        _req: ChatCompletionRequest,
        _ctx: BackendRequestCtx,
    ) -> Result<ChatCompletion, BackendError> {
        Err(unsupported("chat"))
    }

    async fn chat_stream(
        &self,
        _req: ChatCompletionRequest,
        _ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError> {
        Err(unsupported("chat"))
    }

    async fn completion(
        &self,
        _req: CompletionRequest,
        _ctx: BackendRequestCtx,
    ) -> Result<TextCompletion, BackendError> {
        Err(unsupported("completions"))
    }

    async fn completion_stream(
        &self,
        _req: CompletionRequest,
        _ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError> {
        Err(unsupported("completions"))
    }

    async fn embed(
        &self,
        _req: EmbeddingRequest,
        _ctx: BackendRequestCtx,
    ) -> Result<EmbeddingResponse, BackendError> {
        Err(unsupported("embeddings"))
    }

    async fn transcribe(
        &self,
        req: TranscriptionJob,
        ctx: BackendRequestCtx,
    ) -> Result<Transcription, BackendError> {
        let form = extra::transcription_form(&req, &self.client.model);
        let path = "v1/audio/transcriptions";
        let answer: UpstreamTranscription = self.client.call_form(path, form, &ctx).await?;
        Ok(extra::transcription_answer(answer))
    }

    /// Audio has no text tokens to count.
    async fn count_tokens(&self, _text: &str) -> Result<u32, BackendError> {
        Ok(0)
    }

    async fn health(&self) -> BackendHealth {
        match self.client.probe("health").await {
            Ok((status, _)) if status.is_success() => BackendHealth::Ready,
            Ok((status, _)) if status.as_u16() == 503 => BackendHealth::Loading,
            Ok((status, _)) => BackendHealth::Unhealthy(format!("health check got {status}")),
            Err(error) => BackendHealth::Unhealthy(error.to_string()),
        }
    }

    fn capacity(&self) -> Capacity {
        self.client.capacity()
    }
}
