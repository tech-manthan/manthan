//! The HTTP side shared by llama-server and remote OpenAI-compatible endpoints.
//!
//! Upstream text never enters an error: bodies can echo prompts, and reqwest's own messages hold
//! the URL (T-PRIV-03, T-EXPO-04).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::{self, BoxStream};
use manthan_config::Secret;
use manthan_flags::{EvalContext, Flags, FlagsExt};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::openai::{ChatCompletion, ChatCompletionChunk, EmbeddingResponse, Usage};
use manthan_protocol::openai::{ChoiceLogprobs, TextCompletion};
use reqwest::{Response, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout};
use url::Url;

use crate::sse::{SseData, SseDecoder};
use crate::{BackendError, BackendRequestCtx, Capacity};

/// Cap on a non-streaming answer (a batch of embeddings is the largest).
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
/// An error body is read only to find its type.
const MAX_ERROR_BYTES: usize = 64 * 1024;
/// Chunks waiting for the reader. The upstream is not read further when it is full.
const STREAM_BUFFER: usize = 32;
/// Same as the default of `limits.upstream_idle_timeout`, for a backend without flags.
const DEFAULT_IDLE: Duration = Duration::from_secs(120);
/// Small internal calls: health, tokenize, slots.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long an abandoned request may keep its slot before we stop waiting for proof.
const RELEASE_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) struct Client {
    pub model: Arc<str>,
    base: Url,
    key: Option<Secret<String>>,
    http: reqwest::Client,
    pub slots: u32,
    pub max_tokens: u32,
    pub flags: Option<Arc<dyn Flags>>,
    in_flight: Arc<AtomicU32>,
    /// llama-server: hide its build and timings, and wait for `/slots` after a cancel.
    pub llama: bool,
}

impl Client {
    pub fn new(
        mut base: Url,
        key: Option<Secret<String>>,
        http: reqwest::Client,
        llama: bool,
    ) -> Self {
        if !base.path().ends_with('/') {
            base.set_path(&format!("{}/", base.path()));
        }
        Self {
            model: "".into(),
            base,
            key,
            http,
            slots: 1,
            max_tokens: 4096,
            flags: None,
            in_flight: Arc::default(),
            llama,
        }
    }

    pub fn capacity(&self) -> Capacity {
        Capacity {
            slots_total: self.slots,
            slots_busy: self.in_flight.load(Ordering::Acquire),
        }
    }

    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, BackendError> {
        let url = self.base.join(path).map_err(|_| protocol_error())?;
        let request = self.http.request(method, url);
        Ok(match &self.key {
            Some(key) => request.bearer_auth(key.expose()),
            None => request,
        })
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Response, BackendError> {
        self.send(path, Payload::Json(body)).await
    }

    async fn send(&self, path: &str, body: Payload<'_>) -> Result<Response, BackendError> {
        let request = self.request(reqwest::Method::POST, path)?;
        let request = match body {
            Payload::Json(value) => request.json(value),
            Payload::Form { content_type, body } => request
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(body),
        };
        let response = request.send().await.map_err(|e| transport_error(&e))?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let body = read_capped(response, MAX_ERROR_BYTES)
            .await
            .unwrap_or_default();
        Err(status_error(status, &body))
    }

    /// One answer in one piece.
    pub async fn call<T: Upstream>(
        &self,
        path: &str,
        body: &Value,
        ctx: &BackendRequestCtx,
    ) -> Result<T, BackendError> {
        self.call_with(path, Payload::Json(body), ctx).await
    }

    /// [`Self::call`] with a `multipart/form-data` body.
    pub async fn call_form<T: Upstream>(
        &self,
        path: &str,
        form: Form,
        ctx: &BackendRequestCtx,
    ) -> Result<T, BackendError> {
        let (content_type, body) = form.finish();
        let payload = Payload::Form { content_type, body };
        self.call_with(path, payload, ctx).await
    }

    async fn call_with<T: Upstream>(
        &self,
        path: &str,
        body: Payload<'_>,
        ctx: &BackendRequestCtx,
    ) -> Result<T, BackendError> {
        let slot = Slot::take(self);
        let work = async {
            let response = self.send(path, body).await?;
            let bytes = read_capped(response, MAX_BODY_BYTES).await?;
            serde_json::from_slice::<T>(&bytes).map_err(|_| protocol_error())
        };
        let result = tokio::select! {
            biased;
            () = ctx.cancel.cancelled() => Err(BackendError::Cancelled),
            () = tokio::time::sleep_until(ctx.deadline) => Err(BackendError::Timeout),
            result = work => result,
        };
        if !matches!(result, Err(BackendError::Cancelled | BackendError::Timeout)) {
            slot.finished();
        }
        let mut answer = result?;
        answer.clean(&self.model, self.llama);
        Ok(answer)
    }

    /// A stream of chunks. A task reads the upstream, so cancelling and the deadline work even
    /// while nobody polls the stream.
    pub async fn stream<T: Upstream>(
        &self,
        path: &str,
        body: &Value,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<T, BackendError>>, BackendError> {
        let slot = Slot::take(self);
        let flags = self.flags.as_ref();
        let idle = flags.map_or(DEFAULT_IDLE, |f| {
            f.limits_upstream_idle_timeout(&EvalContext::default())
        });
        let started = tokio::select! {
            biased;
            () = ctx.cancel.cancelled() => Err(BackendError::Cancelled),
            () = tokio::time::sleep_until(ctx.deadline) => Err(BackendError::Timeout),
            response = timeout(idle, self.post(path, body)) => {
                response.map_err(|_| BackendError::Timeout).flatten()
            }
        };
        let response = match started {
            Ok(response) => response,
            Err(error) => {
                if !matches!(error, BackendError::Cancelled | BackendError::Timeout) {
                    slot.finished();
                }
                return Err(error);
            }
        };
        let (tx, rx) = mpsc::channel(STREAM_BUFFER);
        let (end_tx, end_rx) = oneshot::channel();
        let pump = Pump {
            model: self.model.clone(),
            llama: self.llama,
            idle,
            ctx,
            tx,
        };
        tokio::spawn(async move {
            let result = pump.run(response).await;
            if result.is_ok() {
                slot.finished();
            }
            let _ = end_tx.send(result);
        });
        Ok(stream::unfold((rx, Some(end_rx)), next_chunk).boxed())
    }

    /// `GET` on an internal endpoint, bounded in time and size.
    pub async fn probe(&self, path: &str) -> Result<(StatusCode, Vec<u8>), BackendError> {
        let work = async {
            let request = self.request(reqwest::Method::GET, path)?;
            let response = request.send().await.map_err(|e| transport_error(&e))?;
            let status = response.status();
            Ok((status, read_capped(response, MAX_BODY_BYTES).await?))
        };
        timeout(PROBE_TIMEOUT, work)
            .await
            .map_err(|_| BackendError::Timeout)?
    }

    /// A small internal `POST`, e.g. tokenize.
    pub async fn ask(&self, path: &str, body: &Value) -> Result<Value, BackendError> {
        let work = async {
            let response = self.post(path, body).await?;
            let bytes = read_capped(response, MAX_BODY_BYTES).await?;
            serde_json::from_slice(&bytes).map_err(|_| protocol_error())
        };
        timeout(PROBE_TIMEOUT, work)
            .await
            .map_err(|_| BackendError::Timeout)?
    }

    /// `path` from the root of the host, whatever the base path is.
    pub fn at_root(&self) -> Self {
        let mut root = self.clone();
        root.base.set_path("/");
        root
    }

    async fn busy_upstream(&self) -> Option<u32> {
        let (status, body) = self.probe("slots").await.ok()?;
        let slots: Vec<Value> = serde_json::from_slice(&body).ok()?;
        let busy = slots.iter().filter(|s| s["is_processing"] == true).count();
        status
            .is_success()
            .then(|| u32::try_from(busy).unwrap_or(u32::MAX))
    }
}

/// A request body.
enum Payload<'a> {
    Json(&'a Value),
    Form { content_type: String, body: Vec<u8> },
}

/// A `multipart/form-data` body, built in memory (the parts are small, except the one file).
pub(crate) struct Form {
    boundary: String,
    body: Vec<u8>,
}

impl Form {
    pub fn new() -> Self {
        let tail: [u8; 12] = rand::random();
        let boundary = tail.iter().fold(String::from("manthan-"), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        });
        Self {
            boundary,
            body: Vec::new(),
        }
    }

    fn head(&mut self, disposition: &str, content_type: Option<&str>) {
        let mut head = format!(
            "--{}\r\nContent-Disposition: form-data; {disposition}\r\n",
            self.boundary
        );
        if let Some(content_type) = content_type {
            head = format!("{head}Content-Type: {content_type}\r\n");
        }
        head.push_str("\r\n");
        self.body.extend_from_slice(head.as_bytes());
    }

    /// A text field. Names are ours; values have their line breaks kept, which multipart allows.
    pub fn text(mut self, name: &str, value: &str) -> Self {
        self.head(&format!("name=\"{name}\""), None);
        self.body.extend_from_slice(value.as_bytes());
        self.body.extend_from_slice(b"\r\n");
        self
    }

    /// The file field. `filename` must be a plain name chosen by the caller of this crate.
    pub fn file(mut self, name: &str, filename: &str, content_type: &str, data: &[u8]) -> Self {
        let filename: String = filename
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .collect();
        let content_type: String = content_type
            .chars()
            .filter(char::is_ascii_graphic)
            .collect();
        self.head(
            &format!("name=\"{name}\"; filename=\"{filename}\""),
            Some(&content_type),
        );
        self.body.extend_from_slice(data);
        self.body.extend_from_slice(b"\r\n");
        self
    }

    fn finish(mut self) -> (String, Vec<u8>) {
        self.body
            .extend_from_slice(format!("--{}--\r\n", self.boundary).as_bytes());
        (
            format!("multipart/form-data; boundary={}", self.boundary),
            self.body,
        )
    }
}

type Incoming<T> = (
    mpsc::Receiver<T>,
    Option<oneshot::Receiver<Result<(), BackendError>>>,
);

/// The buffered chunks, then the error that ended the stream, if any.
async fn next_chunk<T>(
    (mut rx, mut end): Incoming<T>,
) -> Option<(Result<T, BackendError>, Incoming<T>)> {
    if let Some(chunk) = rx.recv().await {
        return Some((Ok(chunk), (rx, end)));
    }
    let error = match end.take()?.await {
        Ok(Ok(())) => return None,
        Ok(Err(error)) => error,
        Err(_) => protocol_error(),
    };
    Some((Err(error), (rx, None)))
}

struct Pump<T> {
    model: Arc<str>,
    llama: bool,
    idle: Duration,
    ctx: BackendRequestCtx,
    tx: mpsc::Sender<T>,
}

impl<T: Upstream> Pump<T> {
    /// Reads until `[DONE]`. Returning drops the response, which closes the connection.
    async fn run(&self, mut response: Response) -> Result<(), BackendError> {
        let mut decoder = SseDecoder::default();
        loop {
            let read = timeout(self.idle, response.chunk());
            let bytes = self
                .guarded(read)
                .await?
                .map_err(|_| BackendError::Timeout)?;
            let Some(bytes) = bytes.map_err(|e| transport_error(&e))? else {
                // The sidecar died or closed early: never let that look like a complete answer.
                return Err(protocol_error());
            };
            for event in decoder.push(&bytes).map_err(|_| protocol_error())? {
                let SseData::Json(json) = event else {
                    return Ok(());
                };
                let mut chunk: T = serde_json::from_str(&json).map_err(|_| stream_error(&json))?;
                chunk.clean(&self.model, self.llama);
                let sent = self.guarded(self.tx.send(chunk)).await?;
                sent.map_err(|_| BackendError::Cancelled)?;
            }
        }
    }

    async fn guarded<F: Future>(&self, work: F) -> Result<F::Output, BackendError> {
        tokio::select! {
            biased;
            () = self.ctx.cancel.cancelled() => Err(BackendError::Cancelled),
            () = self.tx.closed() => Err(BackendError::Cancelled),
            () = tokio::time::sleep_until(self.ctx.deadline) => Err(BackendError::Timeout),
            out = work => Ok(out),
        }
    }
}

/// One used slot. After an abandoned request it stays busy until llama-server has let go, so the
/// router does not send a request into a slot that is still generating.
struct Slot(Option<Client>);

impl Slot {
    fn take(client: &Client) -> Self {
        client.in_flight.fetch_add(1, Ordering::AcqRel);
        Self(Some(client.clone()))
    }

    fn finished(mut self) {
        if let Some(client) = self.0.take() {
            client.in_flight.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let Some(client) = self.0.take() else { return };
        let runtime = tokio::runtime::Handle::try_current();
        let (true, Ok(runtime)) = (client.llama, runtime) else {
            client.in_flight.fetch_sub(1, Ordering::AcqRel);
            return;
        };
        runtime.spawn(async move {
            let start = Instant::now();
            // Any failure means the sidecar is gone, and the slot with it.
            while start.elapsed() < RELEASE_LIMIT {
                let ours = client.in_flight.load(Ordering::Acquire);
                if client.busy_upstream().await.is_none_or(|busy| busy < ours) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            client.in_flight.fetch_sub(1, Ordering::AcqRel);
            metrics::histogram!("manthan_cancel_seconds", "model" => client.model.to_string())
                .record(start.elapsed().as_secs_f64());
        });
    }
}

async fn read_capped(mut response: Response, cap: usize) -> Result<Vec<u8>, BackendError> {
    let mut body = Vec::new();
    while let Some(bytes) = response.chunk().await.map_err(|e| transport_error(&e))? {
        if body.len() + bytes.len() > cap {
            return Err(protocol_error());
        }
        body.extend_from_slice(&bytes);
    }
    Ok(body)
}

fn upstream(status: u16, message: &str) -> BackendError {
    BackendError::Upstream {
        status,
        message: message.to_owned(),
    }
}

pub(crate) fn protocol_error() -> BackendError {
    upstream(502, "the model server sent an invalid or incomplete answer")
}

fn transport_error(error: &reqwest::Error) -> BackendError {
    if error.is_timeout() {
        BackendError::Timeout
    } else if error.is_connect() {
        BackendError::unavailable("the model server is not reachable".to_owned())
    } else {
        upstream(502, "the connection to the model server broke")
    }
}

/// A payload that is no chunk: an error object, or garbage.
fn stream_error(json: &str) -> BackendError {
    let value: Value = serde_json::from_str(json).unwrap_or_default();
    let code = value["error"]["code"]
        .as_u64()
        .and_then(|c| u16::try_from(c).ok());
    let status = code.and_then(|c| StatusCode::from_u16(c).ok());
    if value["error"].is_object() {
        status_error(
            status.unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            json.as_bytes(),
        )
    } else {
        protocol_error()
    }
}

fn status_error(status: StatusCode, body: &[u8]) -> BackendError {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    let error = &body["error"];
    let is = |field: &str, value: &str| error[field].as_str() == Some(value);
    let bad_request = |code, message: String| BackendError::BadRequest {
        code,
        message,
        param: None,
    };
    if is("type", "exceed_context_size_error") || is("code", "context_length_exceeded") {
        let message = match (error["n_prompt_tokens"].as_u64(), error["n_ctx"].as_u64()) {
            (Some(prompt), Some(ctx)) => {
                format!("the prompt has {prompt} tokens, but the model's context is {ctx}")
            }
            _ => "the prompt does not fit in the model's context".to_owned(),
        };
        return bad_request(ErrorCode::ContextLengthExceeded, message);
    }
    match status.as_u16() {
        400 | 422 => bad_request(
            ErrorCode::InvalidBody,
            "the model server rejected the request".to_owned(),
        ),
        408 | 504 => BackendError::Timeout,
        429 | 503 => BackendError::unavailable("the model server is busy or loading".to_owned()),
        code => upstream(code, "the model server returned an error"),
    }
}

/// An upstream answer, cleaned before it goes on: our model name, and no field we do not know.
pub(crate) trait Upstream: DeserializeOwned + Send + 'static {
    fn clean(&mut self, model: &str, llama: bool);
}

fn clean_usage(usage: Option<&mut Usage>) {
    let Some(usage) = usage else { return };
    usage.extra.clear();
    if let Some(details) = &mut usage.prompt_tokens_details {
        details.extra.clear();
    }
    if let Some(details) = &mut usage.completion_tokens_details {
        details.extra.clear();
    }
}

fn clean_logprobs(logprobs: Option<&mut ChoiceLogprobs>) {
    if let Some(logprobs) = logprobs {
        logprobs.extra.clear();
    }
}

/// llama-server puts its build number in the fingerprint (T-SIDE-09).
macro_rules! clean_head {
    ($self:ident, $model:ident, $llama:ident) => {
        $model.clone_into(&mut $self.model);
        $self.extra.clear();
        if $llama {
            $self.system_fingerprint = None;
        }
    };
}

impl Upstream for ChatCompletion {
    fn clean(&mut self, model: &str, llama: bool) {
        clean_head!(self, model, llama);
        clean_usage(self.usage.as_mut());
        for choice in &mut self.choices {
            choice.extra.clear();
            choice.message.extra.clear();
            clean_logprobs(choice.logprobs.as_mut());
        }
    }
}

impl Upstream for ChatCompletionChunk {
    fn clean(&mut self, model: &str, llama: bool) {
        clean_head!(self, model, llama);
        clean_usage(self.usage.as_mut().and_then(Option::as_mut));
        for choice in &mut self.choices {
            choice.extra.clear();
            choice.delta.extra.clear();
            clean_logprobs(choice.logprobs.as_mut());
        }
    }
}

impl Upstream for TextCompletion {
    fn clean(&mut self, model: &str, llama: bool) {
        clean_head!(self, model, llama);
        clean_usage(self.usage.as_mut());
        for choice in &mut self.choices {
            choice.extra.clear();
        }
    }
}

impl Upstream for EmbeddingResponse {
    fn clean(&mut self, model: &str, _llama: bool) {
        model.clone_into(&mut self.model);
        self.extra.clear();
        self.usage.extra.clear();
        for item in &mut self.data {
            item.extra.clear();
        }
    }
}

/// llama-server, vLLM and Jina answers of `/rerank`: only what the gateway uses.
#[derive(serde::Deserialize)]
pub(crate) struct UpstreamRerank {
    pub results: Vec<UpstreamRerankResult>,
    #[serde(default)]
    pub usage: Option<UpstreamRerankUsage>,
}

#[derive(serde::Deserialize)]
pub(crate) struct UpstreamRerankResult {
    pub index: u32,
    pub relevance_score: f64,
}

#[derive(serde::Deserialize)]
pub(crate) struct UpstreamRerankUsage {
    #[serde(default)]
    pub total_tokens: Option<u64>,
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
}

impl Upstream for UpstreamRerank {
    fn clean(&mut self, _model: &str, _llama: bool) {}
}

/// A `verbose_json` transcription (whisper-server, vLLM, OpenAI): only what the gateway uses.
#[derive(serde::Deserialize)]
pub(crate) struct UpstreamTranscription {
    pub text: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub segments: Vec<UpstreamSegment>,
}

#[derive(serde::Deserialize)]
pub(crate) struct UpstreamSegment {
    #[serde(default)]
    pub id: Option<u32>,
    pub start: f64,
    pub end: f64,
    pub text: String,
}

impl Upstream for UpstreamTranscription {
    fn clean(&mut self, _model: &str, _llama: bool) {}
}
