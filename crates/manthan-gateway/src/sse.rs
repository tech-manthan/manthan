//! SSE exactly as `docs/specs/streaming.md`: headers, queue comments, keep-alives, typed
//! re-framing, `[DONE]`, mid-stream errors, disconnects, stalls, timeouts and shutdown.

use std::convert::Infallible;
use std::time::Duration;

use axum::body::Body;
use axum::response::Response;
use bytes::Bytes;
use futures::StreamExt as _;
use futures::stream::BoxStream;
use http::{HeaderValue, StatusCode, header};
use manthan_backends::BackendError;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::openai::{ChatCompletionChunk, TextCompletion, Usage};
use manthan_protocol::sse::{QueuePosition, SseFrame};
use manthan_router::{AdmissionError, Lease, QueueTicket};
use manthan_telemetry::DisconnectPhase;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};
use tokio_util::sync::CancellationToken;
use tracing::Instrument as _;

use crate::error::ApiError;
use crate::usage::Recorder;

/// Frames waiting for the socket. Small, so a stalled reader is noticed quickly.
const BUFFER: usize = 8;

/// A streamed chunk type: chat chunks or completion pieces.
pub trait Chunk: serde::Serialize + Send + 'static {
    /// Rewrites model, id and created to the first chunk's, strips `system_fingerprint`, and
    /// applies the usage rules. `None` = do not send it (a usage chunk the client did not ask for).
    fn fix(&mut self, fixed: &Fixed) -> bool;
    /// The usage carried by a usage chunk.
    fn usage(&self) -> Option<&Usage>;
    /// Hides the cached-token count.
    fn hide_cached(&mut self);
    /// Output text in this chunk, for counting and prompt logging.
    fn text(&self) -> String;
    /// Id and created of the chunk.
    fn ident(&self) -> (String, i64);
    /// The JSON of the frame.
    fn wire(&self, _fixed: &Fixed) -> Option<String> {
        serde_json::to_string(self).ok()
    }
    /// The frames of this chunk: one `data:` frame of [`Self::wire`] by default.
    fn frames(&self, fixed: &Fixed) -> Vec<SseFrame> {
        self.wire(fixed).map(SseFrame::Data).into_iter().collect()
    }
    /// The last frame of a complete stream: `data: [DONE]` by default.
    fn done_frame() -> Option<SseFrame> {
        Some(SseFrame::Done)
    }
    /// A mid-stream error: the OpenAI error body by default. Codes that are not mid-stream
    /// codes become `backend_error`.
    fn error_frame(error: &ApiError) -> SseFrame {
        let json = serde_json::to_string(&error.body()).unwrap_or_default();
        SseFrame::Data(json)
    }
}

/// A mid-stream error, its code limited to the mid-stream codes.
pub(crate) fn mid_stream(error: &ApiError) -> ApiError {
    if ErrorCode::MID_STREAM.contains(&error.code) {
        error.clone()
    } else {
        ApiError::new(ErrorCode::BackendError)
    }
}

/// What every chunk of one response shares.
pub struct Fixed {
    /// Resolved model name.
    pub model: String,
    /// Id and created of the first chunk.
    pub ident: Option<(String, i64)>,
    /// The client asked for `stream_options.include_usage`.
    pub include_usage: bool,
    /// `features.reasoning_content`.
    pub reasoning: bool,
    /// No chunk with content was sent yet (rule 1).
    pub first: bool,
}

impl Chunk for ChatCompletionChunk {
    fn fix(&mut self, fixed: &Fixed) -> bool {
        self.model.clone_from(&fixed.model);
        self.system_fingerprint = None;
        if let Some((id, created)) = &fixed.ident {
            self.id.clone_from(id);
            self.created = *created;
        }
        if self.choices.is_empty() {
            return fixed.include_usage && matches!(self.usage, Some(Some(_)));
        }
        self.usage = fixed.include_usage.then_some(None);
        for choice in &mut self.choices {
            if !fixed.reasoning {
                choice.delta.reasoning_content = None;
            }
            if fixed.first && choice.delta.role.is_none() {
                choice.delta.role = Some("assistant".to_owned());
            }
        }
        true
    }
    fn usage(&self) -> Option<&Usage> {
        self.usage.as_ref().and_then(Option::as_ref)
    }
    fn hide_cached(&mut self) {
        if let Some(Some(usage)) = &mut self.usage {
            hide_cached(usage);
        }
    }
    fn text(&self) -> String {
        let mut text = String::new();
        for choice in &self.choices {
            text.push_str(choice.delta.content.as_deref().unwrap_or_default());
            for call in choice.delta.tool_calls.iter().flatten() {
                if let Some(f) = &call.function {
                    text.push_str(f.arguments.as_deref().unwrap_or_default());
                }
            }
        }
        text
    }
    fn ident(&self) -> (String, i64) {
        (self.id.clone(), self.created)
    }
}

impl Chunk for TextCompletion {
    /// With `include_usage`, every chunk but the usage chunk carries `"usage": null`, as for chat
    /// (the protocol type omits a `None`).
    fn wire(&self, fixed: &Fixed) -> Option<String> {
        let mut value = serde_json::to_value(self).ok()?;
        if fixed.include_usage
            && let serde_json::Value::Object(map) = &mut value
        {
            map.entry("usage").or_insert(serde_json::Value::Null);
        }
        serde_json::to_string(&value).ok()
    }
    fn fix(&mut self, fixed: &Fixed) -> bool {
        self.model.clone_from(&fixed.model);
        self.system_fingerprint = None;
        if let Some((id, created)) = &fixed.ident {
            self.id.clone_from(id);
            self.created = *created;
        }
        if self.choices.is_empty() {
            return fixed.include_usage && self.usage.is_some();
        }
        if !fixed.include_usage {
            self.usage = None;
        }
        true
    }
    fn usage(&self) -> Option<&Usage> {
        self.usage.as_ref()
    }
    fn hide_cached(&mut self) {
        if let Some(usage) = &mut self.usage {
            hide_cached(usage);
        }
    }
    fn text(&self) -> String {
        self.choices.iter().map(|c| c.text.as_str()).collect()
    }
    fn ident(&self) -> (String, i64) {
        (self.id.clone(), self.created)
    }
}

/// Reports `cached_tokens` as 0.
pub fn hide_cached(usage: &mut Usage) {
    if let Some(details) = &mut usage.prompt_tokens_details
        && details.cached_tokens.is_some()
    {
        details.cached_tokens = Some(0);
    }
}

/// Timing and shutdown settings of one stream.
pub struct StreamSettings {
    /// `streaming.keepalive_interval`.
    pub keepalive: Duration,
    /// `streaming.queue_position_comments`.
    pub queue_comments: bool,
    /// `limits.upstream_idle_timeout`.
    pub idle: Duration,
    /// `limits.request_timeout`, counted from dequeue.
    pub total: Duration,
    /// `limits.stream_write_stall_timeout`.
    pub stall: Duration,
    /// `server.shutdown_grace`.
    pub grace: Duration,
    /// Cancelled when shutdown begins.
    pub shutdown: CancellationToken,
    /// `privacy.expose_cached_tokens`.
    pub expose_cached: bool,
}

/// Opens the backend stream once a lease is granted.
pub type Open<C> = Box<
    dyn FnOnce(
            Lease,
            CancellationToken,
        ) -> futures::future::BoxFuture<
            'static,
            (
                Lease,
                Result<BoxStream<'static, Result<C, BackendError>>, BackendError>,
            ),
        > + Send,
>;

/// The SSE response: headers now, frames from a task that owns the ticket and the lease.
pub fn respond<C: Chunk>(
    ticket: QueueTicket,
    open: Open<C>,
    fixed: Fixed,
    settings: StreamSettings,
    recorder: Recorder,
    extra_headers: http::HeaderMap,
) -> Response {
    let (tx, rx) = mpsc::channel::<Bytes>(BUFFER);
    // The task keeps the request id (5xx messages, logs) and the request span.
    let pump =
        pump(ticket, open, fixed, settings, recorder, tx).instrument(tracing::Span::current());
    match crate::error::current_request_id() {
        Some(id) => tokio::spawn(crate::error::REQUEST_ID.scope(id, pump)),
        None => tokio::spawn(pump),
    };
    let body = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|b| (Ok::<_, Infallible>(b), rx))
    });
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.extend(extra_headers);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// Why the frame could not be written.
enum Gone {
    /// The client left or stopped reading.
    Client,
}

struct Writer {
    tx: mpsc::Sender<Bytes>,
    stall: Duration,
    last: Instant,
}

impl Writer {
    async fn frame(&mut self, frame: &SseFrame) -> Result<(), Gone> {
        let Ok(wire) = frame.to_wire() else {
            return Ok(());
        };
        match tokio::time::timeout(self.stall, self.tx.send(Bytes::from(wire))).await {
            Ok(Ok(())) => {
                self.last = Instant::now();
                Ok(())
            }
            _ => Err(Gone::Client),
        }
    }

    async fn error<C: Chunk>(&mut self, error: &ApiError) -> Result<(), Gone> {
        self.frame(&C::error_frame(&mid_stream(error))).await
    }
}

#[allow(clippy::too_many_lines)]
async fn pump<C: Chunk>(
    ticket: QueueTicket,
    open: Open<C>,
    mut fixed: Fixed,
    settings: StreamSettings,
    mut recorder: Recorder,
    tx: mpsc::Sender<Bytes>,
) {
    let mut out = Writer {
        tx: tx.clone(),
        stall: settings.stall,
        last: Instant::now(),
    };
    // ---- Queued ----
    let position = ticket.position();
    let ready = ticket.ready();
    tokio::pin!(ready);
    let mut sent_position = None;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let granted = loop {
        tokio::select! {
            biased;
            () = tx.closed() => {
                recorder.disconnected(DisconnectPhase::Queued);
                return;
            }
            () = settings.shutdown.cancelled() => {
                let _ = out.error::<C>(&ApiError::new(ErrorCode::ShuttingDown)).await;
                recorder.failed(ErrorCode::ShuttingDown);
                return;
            }
            result = &mut ready => break result,
            _ = tick.tick(), if settings.queue_comments => {
                // On entering the queue, then on each change, at most once per second.
                let status = *position.borrow();
                if sent_position != Some(status.position) {
                    sent_position = Some(status.position);
                    let comment = QueuePosition {
                        position: status.position.saturating_add(1),
                        wait_ms: u64::try_from(status.waited.as_millis()).unwrap_or(u64::MAX),
                    };
                    if out.frame(&SseFrame::Comment(comment.to_comment())).await.is_err() {
                        recorder.disconnected(DisconnectPhase::Queued);
                        return;
                    }
                }
            }
            () = sleep_until(out.last + settings.keepalive) => {
                if out.frame(&SseFrame::keepalive()).await.is_err() {
                    recorder.disconnected(DisconnectPhase::Queued);
                    return;
                }
            }
        }
    };
    let lease = match granted {
        Ok(lease) => lease,
        Err(error) => {
            let error = admission_error(error);
            let _ = out.error::<C>(&error).await;
            recorder.failed(error.code);
            return;
        }
    };
    recorder.dequeued();
    // ---- Running ----
    let cancel = CancellationToken::new();
    let _abort = cancel.clone().drop_guard();
    let deadline = Instant::now() + settings.total;
    // Opening can take a while (prompt processing): keep-alives and shutdown still apply (L3).
    let opening = open(lease, cancel.clone());
    tokio::pin!(opening);
    let (lease, opened) = loop {
        tokio::select! {
            biased;
            () = tx.closed() => {
                recorder.disconnected(DisconnectPhase::Running);
                return;
            }
            () = settings.shutdown.cancelled() => {
                cancel.cancel();
                let _ = out.error::<C>(&ApiError::new(ErrorCode::ShuttingDown)).await;
                recorder.failed(ErrorCode::ShuttingDown);
                return;
            }
            opened = &mut opening => break opened,
            () = sleep_until(deadline) => {
                cancel.cancel();
                let _ = out.error::<C>(&ApiError::new(ErrorCode::BackendTimeout)).await;
                recorder.failed(ErrorCode::BackendTimeout);
                return;
            }
            () = sleep_until(out.last + settings.keepalive) => {
                if out.frame(&SseFrame::keepalive()).await.is_err() {
                    recorder.disconnected(DisconnectPhase::Running);
                    return;
                }
            }
        }
    };
    recorder.lease(lease);
    let mut stream = match opened {
        Ok(stream) => stream,
        Err(error) => {
            let error = ApiError::from(error);
            let _ = out.error::<C>(&error).await;
            recorder.failed(error.code);
            return;
        }
    };
    let mut last_backend = Instant::now();
    let grace = async {
        settings.shutdown.cancelled().await;
        tokio::time::sleep(settings.grace).await;
    };
    tokio::pin!(grace);
    loop {
        let item = tokio::select! {
            biased;
            () = tx.closed() => {
                cancel.cancel();
                recorder.disconnected(DisconnectPhase::Running);
                return;
            }
            () = &mut grace => {
                cancel.cancel();
                let _ = out.error::<C>(&ApiError::new(ErrorCode::ShuttingDown)).await;
                recorder.failed(ErrorCode::ShuttingDown);
                return;
            }
            () = sleep_until(deadline.min(last_backend + settings.idle)) => {
                cancel.cancel();
                let _ = out.error::<C>(&ApiError::new(ErrorCode::BackendTimeout)).await;
                recorder.failed(ErrorCode::BackendTimeout);
                return;
            }
            () = sleep_until(out.last + settings.keepalive) => {
                if out.frame(&SseFrame::keepalive()).await.is_err() {
                    cancel.cancel();
                    recorder.disconnected(DisconnectPhase::Running);
                    return;
                }
                continue;
            }
            item = stream.next() => item,
        };
        last_backend = Instant::now();
        let mut chunk = match item {
            None => {
                let done = match C::done_frame() {
                    Some(frame) => out.frame(&frame).await,
                    None => Ok(()),
                };
                if done.is_err() {
                    recorder.disconnected(DisconnectPhase::Running);
                } else {
                    recorder.succeeded();
                }
                return;
            }
            Some(Err(error)) => {
                let error = ApiError::from(error);
                let _ = out.error::<C>(&error).await;
                recorder.failed(error.code);
                return;
            }
            Some(Ok(chunk)) => chunk,
        };
        if let Some(usage) = chunk.usage() {
            recorder.usage(usage);
        }
        if !settings.expose_cached {
            chunk.hide_cached();
        }
        if fixed.ident.is_none() {
            fixed.ident = Some(chunk.ident());
        }
        let text = chunk.text();
        if !chunk.fix(&fixed) {
            continue;
        }
        if !text.is_empty() {
            recorder.produced(&text);
        }
        if chunk.usage().is_none() {
            fixed.first = false;
        }
        for frame in chunk.frames(&fixed) {
            if out.frame(&frame).await.is_err() {
                cancel.cancel();
                recorder.disconnected(DisconnectPhase::Running);
                return;
            }
        }
    }
}

/// The error of a request whose queue wait failed.
pub fn admission_error(error: AdmissionError) -> ApiError {
    ApiError::from(error)
}
