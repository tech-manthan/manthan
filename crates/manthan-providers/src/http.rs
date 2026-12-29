//! The HTTP layer every adapter shares: base URL joining, auth headers, timeouts, retries with
//! backoff on 429/5xx (respecting `Retry-After`), error normalisation, and the SSE event stream.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::StreamExt;
use futures::stream::BoxStream;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use serde_json::Value;

use crate::credentials::{Credentials, Secret, TokenSource};
use crate::sse::{SseData, SseDecoder, SseError};
use crate::{ProviderConfig, ProviderError, ProviderEvent, ProviderStream};

/// Cap on an error body we read (the message is cut much shorter).
const MAX_ERROR_BODY: usize = 64 * 1024;
/// Cap on a non-streamed JSON body (model lists, token counts).
const MAX_JSON_BODY: usize = 8 * 1024 * 1024;
/// Longest provider message kept in a [`ProviderError`].
const MAX_MESSAGE_CHARS: usize = 500;

/// Header names that carry secrets: config may not set them (keys come from env or login).
const SECRET_HEADERS: [&str; 6] = [
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
    "cookie",
];

/// How the adapter authenticates.
#[derive(Clone)]
pub(crate) enum Auth {
    /// No credential.
    None,
    /// `Authorization: Bearer <key>`.
    Bearer(Secret),
    /// `x-api-key: <key>` (Anthropic).
    XApiKey(Secret),
    /// `Authorization: Bearer <token>`, refreshed once on 401.
    Source(Arc<dyn TokenSource>),
}

impl Auth {
    /// The auth for `credentials`, with API keys in `x-api-key` when `x_api_key` is set.
    pub(crate) fn new(credentials: &Credentials, x_api_key: bool) -> Self {
        match credentials {
            Credentials::None => Self::None,
            Credentials::ApiKey(key) if x_api_key => Self::XApiKey(key.clone()),
            Credentials::ApiKey(key) => Self::Bearer(key.clone()),
            Credentials::Token(source) => Self::Source(Arc::clone(source)),
        }
    }
}

/// Retry limits from config.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RetryPolicy {
    pub max_retries: u32,
    pub initial: Duration,
    pub max_backoff: Duration,
    pub max_wait: Duration,
}

impl RetryPolicy {
    pub(crate) fn from_config(config: &ProviderConfig) -> Self {
        Self {
            max_retries: config.max_retries,
            initial: Duration::from_millis(config.retry_initial_backoff_ms),
            max_backoff: Duration::from_millis(config.retry_max_backoff_ms),
            max_wait: Duration::from_secs(config.retry_max_wait_secs),
        }
    }

    /// Exponential backoff for retry `attempt` (0-based), with up to 25 % jitter, capped.
    pub(crate) fn backoff(&self, attempt: u32) -> Duration {
        let base = self
            .initial
            .saturating_mul(1u32 << attempt.min(16))
            .min(self.max_backoff);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let jitter = base.mul_f64(f64::from(nanos % 1000) / 4000.0);
        (base + jitter).min(self.max_backoff)
    }
}

/// One adapter's HTTP client.
#[derive(Clone)]
pub(crate) struct Http {
    client: reqwest::Client,
    base: String,
    headers: HeaderMap,
    auth: Auth,
    retry: RetryPolicy,
    first_byte_timeout: Duration,
}

/// A request body.
pub(crate) enum Payload<'a> {
    /// No body.
    None,
    /// JSON.
    Json(&'a Value),
    /// Raw bytes with their content type (a `multipart/form-data` upload).
    Bytes {
        /// `Content-Type`.
        content_type: String,
        /// The body; cloned per attempt (cheap: reference counted).
        bytes: bytes::Bytes,
    },
}

/// A failed attempt, before deciding whether to retry.
struct Failure {
    error: ProviderError,
    retryable: bool,
    retry_after: Option<Duration>,
}

impl Http {
    /// A client for `config` with these fixed headers (e.g. `anthropic-version`), which config
    /// headers of the same name replace.
    pub(crate) fn new(
        config: &ProviderConfig,
        auth: Auth,
        fixed: &[(&'static str, &'static str)],
    ) -> Result<Self, ProviderError> {
        if !matches!(config.base_url.scheme(), "http" | "https") {
            return Err(ProviderError::Config(format!(
                "base_url must be http or https, not {}",
                config.base_url.scheme()
            )));
        }
        let mut headers = HeaderMap::new();
        for (name, value) in fixed {
            headers.insert(*name, HeaderValue::from_static(value));
        }
        for (name, value) in &config.headers {
            let name = HeaderName::try_from(name.as_str())
                .map_err(|_| ProviderError::Config(format!("invalid header name {name:?}")))?;
            if SECRET_HEADERS.contains(&name.as_str()) {
                return Err(ProviderError::Config(format!(
                    "header {name} carries a secret; use api_key_env (or manthan login) instead"
                )));
            }
            let value = HeaderValue::try_from(value.as_str())
                .map_err(|_| ProviderError::Config(format!("invalid value for header {name}")))?;
            headers.insert(name, value);
        }
        let client = reqwest::Client::builder()
            .connect_timeout(config.first_byte_timeout)
            // Between body chunks of a stream: a stalled stream fails instead of hanging.
            .read_timeout(config.first_byte_timeout)
            .build()
            .map_err(|e| ProviderError::Config(format!("HTTP client: {e}")))?;
        Ok(Self {
            client,
            base: config.base_url.as_str().trim_end_matches('/').to_owned(),
            headers,
            auth,
            retry: RetryPolicy::from_config(config),
            first_byte_timeout: config.first_byte_timeout,
        })
    }

    /// `<base_url>/<path>`.
    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base, path.trim_start_matches('/'))
    }

    /// Sends a request, retrying 408/429/5xx and connection failures with backoff, and refreshing
    /// a token source once on 401. Returns the successful response (headers received).
    /// `model` names the model in [`ProviderError::UnknownModel`].
    pub(crate) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        model: Option<&str>,
    ) -> Result<reqwest::Response, ProviderError> {
        let payload = body.map_or(Payload::None, Payload::Json);
        self.send_payload(method, path, &payload, model).await
    }

    /// [`Self::send`] with any [`Payload`] (a form upload, say).
    pub(crate) async fn send_payload(
        &self,
        method: Method,
        path: &str,
        payload: &Payload<'_>,
        model: Option<&str>,
    ) -> Result<reqwest::Response, ProviderError> {
        let url = self.url(path);
        let mut token = match &self.auth {
            Auth::Source(source) => Some(source.token().await?),
            _ => None,
        };
        let mut refreshed = false;
        let mut attempt = 0;
        loop {
            let mut request = self
                .client
                .request(method.clone(), &url)
                .headers(self.headers.clone());
            request = match (&self.auth, &token) {
                (Auth::Bearer(key), _) => request.bearer_auth(key.expose()),
                (Auth::XApiKey(key), _) => request.header("x-api-key", key.expose()),
                (Auth::Source(_), Some(token)) => request.bearer_auth(token.expose()),
                _ => request,
            };
            match payload {
                Payload::None => {}
                Payload::Json(body) => request = request.json(body),
                Payload::Bytes {
                    content_type,
                    bytes,
                } => {
                    request = request
                        .header(reqwest::header::CONTENT_TYPE, content_type.as_str())
                        .body(bytes.clone());
                }
            }
            let failure = match tokio::time::timeout(self.first_byte_timeout, request.send()).await
            {
                Err(_) => Failure {
                    error: ProviderError::Unavailable(format!(
                        "no response within {}s",
                        self.first_byte_timeout.as_secs()
                    )),
                    retryable: true,
                    retry_after: None,
                },
                Ok(Err(e)) => Failure {
                    error: ProviderError::Unavailable(describe_send_error(e, &self.base)),
                    retryable: true,
                    retry_after: None,
                },
                Ok(Ok(response)) if response.status().is_success() => return Ok(response),
                Ok(Ok(response)) => {
                    let status = response.status();
                    if status == StatusCode::UNAUTHORIZED
                        && !refreshed
                        && let Auth::Source(source) = &self.auth
                    {
                        refreshed = true;
                        tracing::debug!("provider answered 401; refreshing the token once");
                        token = Some(source.refresh().await?);
                        continue;
                    }
                    let headers = response.headers().clone();
                    let text = read_prefix(response, MAX_ERROR_BODY).await;
                    let text = redact(&text, self.secret(token.as_ref()));
                    failure_from_response(status, &headers, &text, model)
                }
            };
            if !failure.retryable || attempt >= self.retry.max_retries {
                return Err(failure.error);
            }
            let wait = match failure.retry_after {
                Some(wait) if wait > self.retry.max_wait => return Err(failure.error),
                Some(wait) => wait,
                None => self.retry.backoff(attempt),
            };
            tracing::debug!(
                attempt,
                wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                error = %failure.error,
                "retrying provider request"
            );
            tokio::time::sleep(wait).await;
            attempt += 1;
        }
    }

    /// The credential this client sends, if any (`token` is a token source's current value).
    fn secret<'a>(&'a self, token: Option<&'a Secret>) -> Option<&'a str> {
        match &self.auth {
            Auth::Bearer(key) | Auth::XApiKey(key) => Some(key.expose()),
            Auth::Source(_) => token.map(Secret::expose),
            Auth::None => None,
        }
    }

    /// Sends and parses a JSON response body.
    pub(crate) async fn json<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        model: Option<&str>,
    ) -> Result<T, ProviderError> {
        let response = self.send(method, path, body, model).await?;
        let text = read_capped(response, MAX_JSON_BODY).await?;
        serde_json::from_str(&text)
            .map_err(|e| ProviderError::Protocol(format!("invalid JSON from {path}: {e}")))
    }
}

/// Shortest credential that is redacted from error bodies; shorter values (test keys like `k`)
/// would mangle ordinary words and are no real secret.
const MIN_REDACTED_LEN: usize = 8;

/// `text` with every occurrence of `secret` replaced by `***` (servers sometimes echo the
/// credential they rejected).
fn redact(text: &str, secret: Option<&str>) -> String {
    match secret {
        Some(secret) if secret.len() >= MIN_REDACTED_LEN && text.contains(secret) => {
            text.replace(secret, "***")
        }
        _ => text.to_owned(),
    }
}

/// Reads at most `cap` bytes of a body as text (an error beyond).
pub(crate) async fn read_body(
    response: reqwest::Response,
    cap: usize,
) -> Result<String, ProviderError> {
    read_capped(response, cap).await
}

/// Reads at most `cap` bytes of a body as text.
async fn read_capped(response: reqwest::Response, cap: usize) -> Result<String, ProviderError> {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| {
            ProviderError::Unavailable(format!("reading body: {}", e.without_url()))
        })?;
        if body.len() + chunk.len() > cap {
            return Err(ProviderError::Protocol(format!(
                "response body larger than {cap} bytes"
            )));
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).map_err(|_| ProviderError::Protocol("body is not UTF-8".into()))
}

/// The first `cap` bytes of an error body as text (lossy, cut at a character boundary); the
/// rest is not read. A body that breaks off gives what arrived.
async fn read_prefix(response: reqwest::Response, cap: usize) -> String {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while body.len() < cap
        && let Some(Ok(chunk)) = stream.next().await
    {
        let room = cap - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
    }
    let text = String::from_utf8_lossy(&body);
    // A character cut at the cap shows as a trailing U+FFFD; drop it.
    text.trim_end_matches('\u{fffd}').to_owned()
}

fn failure_from_response(
    status: StatusCode,
    headers: &HeaderMap,
    text: &str,
    model: Option<&str>,
) -> Failure {
    let detail = ErrorDetail::parse(text);
    let error = classify(Some(status.as_u16()), &detail, model, retry_after(headers));
    let should_retry = headers
        .get("x-should-retry")
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    let retryable = match should_retry {
        Some("false") => false,
        Some("true") => true,
        _ => {
            (status == StatusCode::REQUEST_TIMEOUT
                || status == StatusCode::TOO_MANY_REQUESTS
                || status.is_server_error())
                && !detail.is_hard_limit()
        }
    };
    Failure {
        error,
        retryable,
        retry_after: retry_after(headers),
    }
}

/// The `type`, `code` and `message` of an error body in any of the shapes the providers use:
/// OpenAI/Manthan `{"error": {"message", "type", "code"}}`, Anthropic `{"type": "error", "error":
/// {"type", "message", "details": {"error_code"}}}`, llama-server `{"error": {"code": 400,
/// "message", "type"}}`, or plain text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ErrorDetail {
    pub kind: String,
    pub code: String,
    pub message: String,
}

impl ErrorDetail {
    pub(crate) fn parse(text: &str) -> Self {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return Self {
                message: cut(text.trim()),
                ..Self::default()
            };
        };
        let error = value.get("error").unwrap_or(&value);
        if let Some(message) = error.as_str() {
            return Self {
                message: cut(message),
                ..Self::default()
            };
        }
        let string = |v: Option<&Value>| match v {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        };
        let code = string(error.get("code"));
        Self {
            kind: string(error.get("type")),
            code: if code.is_empty() {
                string(error.pointer("/details/error_code"))
            } else {
                code
            },
            message: cut(&string(error.get("message"))),
        }
    }

    pub(crate) fn from_value(error: &Value) -> Self {
        Self::parse(&serde_json::json!({ "error": error }).to_string())
    }

    /// Limits that retrying cannot fix soon (daily quota, spend cap).
    fn is_hard_limit(&self) -> bool {
        matches!(
            self.code.as_str(),
            "tokens_per_day_exceeded" | "enforced_spend_limit_reached" | "insufficient_quota"
        )
    }

    fn is_context_length(&self) -> bool {
        let message = self.message.to_ascii_lowercase();
        self.code == "context_length_exceeded"
            || self.kind == "exceed_context_size_error"
            || [
                "context length",
                "context_length",
                "context window",
                "context size",
                "prompt is too long",
                "maximum context",
            ]
            .iter()
            .any(|p| message.contains(p))
    }

    fn text(&self) -> String {
        match (self.message.is_empty(), self.code.is_empty()) {
            (false, true) => self.message.clone(),
            (false, false) => format!("{} ({})", self.message, self.code),
            (true, false) => self.code.clone(),
            (true, true) if !self.kind.is_empty() => self.kind.clone(),
            (true, true) => "no details".into(),
        }
    }
}

fn cut(text: &str) -> String {
    if text.chars().count() <= MAX_MESSAGE_CHARS {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(MAX_MESSAGE_CHARS).collect();
    out.push('…');
    out
}

/// Maps an error (HTTP status, or `None` for one inside a stream) to a [`ProviderError`].
pub(crate) fn classify(
    status: Option<u16>,
    detail: &ErrorDetail,
    model: Option<&str>,
    retry_after: Option<Duration>,
) -> ProviderError {
    let text = detail.text();
    let unknown_model = || ProviderError::UnknownModel(model.unwrap_or("(none)").to_owned());
    match (status, detail.kind.as_str()) {
        (Some(401 | 403), _)
        | (None, "authentication_error" | "permission_error" | "permission_denied") => {
            ProviderError::Auth(text)
        }
        (Some(429), _) | (None, "rate_limit_error" | "rate_limit_exceeded") => {
            ProviderError::RateLimited { retry_after }
        }
        _ if detail.code == "model_not_found" => unknown_model(),
        (Some(404), _) if model.is_some() => unknown_model(),
        _ if detail.is_context_length() => ProviderError::ContextLength(text),
        (Some(s), _) if s == 408 || s >= 500 => {
            ProviderError::Unavailable(format!("HTTP {s}: {text}"))
        }
        (Some(s), _) => ProviderError::InvalidRequest(format!("HTTP {s}: {text}")),
        (
            None,
            "overloaded_error"
            | "api_error"
            | "timeout_error"
            | "server_error"
            | "service_unavailable_error",
        ) => ProviderError::Unavailable(text),
        (None, _) => ProviderError::InvalidRequest(text),
    }
}

/// `retry-after-ms`, then `retry-after` (seconds or an HTTP date).
pub(crate) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let get = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
    };
    if let Some(ms) = get("retry-after-ms").and_then(|v| v.parse::<f64>().ok())
        && ms.is_finite()
        && ms >= 0.0
    {
        return Some(secs_f64(ms / 1000.0));
    }
    let value = get("retry-after")?;
    if let Ok(secs) = value.parse::<f64>() {
        return (secs.is_finite() && secs >= 0.0).then(|| secs_f64(secs));
    }
    let at = parse_http_date(value)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(at.saturating_sub(now)))
}

/// A finite, non-negative number of seconds as a `Duration`; one too large for it (a server's
/// `1e300`) saturates instead of panicking, so it reads as longer than any allowed wait.
fn secs_f64(secs: f64) -> Duration {
    Duration::try_from_secs_f64(secs).unwrap_or(Duration::MAX)
}

/// Parses an IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`) into Unix seconds.
pub(crate) fn parse_http_date(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let _weekday = parts.next()?;
    let day: u64 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    // Four-digit years only (as the format says), so the arithmetic below cannot overflow.
    let year: i64 = parts
        .next()?
        .parse()
        .ok()
        .filter(|y| (1970..=9999).contains(y))?;
    let mut hms = parts.next()?.split(':').map(str::parse::<u64>);
    let (h, m, s) = (hms.next()?.ok()?, hms.next()?.ok()?, hms.next()?.ok()?);
    if parts.next()? != "GMT" || !(1..=31).contains(&day) || h > 23 || m > 59 || s > 60 {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let (y, mo) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * mo + 2) / 5 + i64::try_from(day).ok()? - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days)
        .ok()
        .map(|d| d * 86_400 + h * 3600 + m * 60 + s)
}

/// Turns a provider's SSE `data:` payloads into normalised events.
pub(crate) trait EventDecoder: Send + 'static {
    /// One JSON payload.
    fn data(&mut self, json: &str, out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError>;
    /// `data: [DONE]`.
    fn done(&mut self, out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError>;
    /// The body ended.
    fn eof(&mut self, out: &mut Vec<ProviderEvent>) -> Result<(), ProviderError>;
    /// `Stop` has been emitted; nothing more is read.
    fn finished(&self) -> bool;
}

struct StreamState<D> {
    body: BoxStream<'static, Result<bytes::Bytes, reqwest::Error>>,
    sse: SseDecoder,
    decoder: D,
    queue: VecDeque<Result<ProviderEvent, ProviderError>>,
    ended: bool,
}

impl<D: EventDecoder> StreamState<D> {
    fn absorb(&mut self, result: Result<Vec<ProviderEvent>, ProviderError>) {
        match result {
            Ok(events) => self.queue.extend(events.into_iter().map(Ok)),
            Err(e) => {
                self.queue.push_back(Err(e));
                self.ended = true;
            }
        }
        if self.decoder.finished() {
            self.ended = true;
        }
    }

    fn feed(&mut self, bytes: Option<&[u8]>) {
        let frames = match bytes {
            Some(bytes) => self.sse.push(bytes),
            None => self.sse.finish(),
        };
        let frames = match frames {
            Ok(frames) => frames,
            Err(e) => {
                let why = match e {
                    SseError::TooLong => "an SSE event is too large",
                    SseError::NotUtf8 => "an SSE event is not UTF-8",
                };
                self.absorb(Err(ProviderError::Protocol(why.into())));
                return;
            }
        };
        for frame in frames {
            if self.ended {
                break;
            }
            let mut out = Vec::new();
            let result = match frame {
                SseData::Json(json) => self.decoder.data(&json, &mut out),
                SseData::Done => self.decoder.done(&mut out),
            };
            self.absorb(result.map(|()| out));
        }
    }
}

/// The event stream of an SSE response. Dropping it drops the body, which closes the connection.
pub(crate) fn event_stream<D: EventDecoder>(
    response: reqwest::Response,
    decoder: D,
) -> ProviderStream {
    let state = StreamState {
        body: response.bytes_stream().boxed(),
        sse: SseDecoder::default(),
        decoder,
        queue: VecDeque::new(),
        ended: false,
    };
    futures::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(item) = state.queue.pop_front() {
                return Some((item, state));
            }
            if state.ended {
                return None;
            }
            match state.body.next().await {
                Some(Ok(bytes)) => state.feed(Some(&bytes)),
                Some(Err(e)) => {
                    let why = if e.is_timeout() {
                        "the stream stalled (read timeout)".to_owned()
                    } else {
                        format!("the stream broke: {}", e.without_url())
                    };
                    state.absorb(Err(ProviderError::Unavailable(why)));
                }
                None => {
                    state.feed(None);
                    if state.ended {
                        continue;
                    }
                    let mut out = Vec::new();
                    let result = state.decoder.eof(&mut out).map(|()| out);
                    state.absorb(result);
                    state.ended = true;
                }
            }
        }
    })
    .boxed()
}

/// What went wrong sending a request, for the user: where it went (scheme, host and port of
/// the provider's base URL, never a path, query or credentials) and the innermost cause, such
/// as "Connection refused" or a DNS or TLS failure, which reqwest's own message leaves out.
pub(crate) fn describe_send_error(e: reqwest::Error, base: &str) -> String {
    let place = url::Url::parse(base).ok().and_then(|u| {
        let host = u.host_str()?.to_owned();
        Some(match u.port_or_known_default() {
            Some(port) => format!("{}://{host}:{port}", u.scheme()),
            None => format!("{}://{host}", u.scheme()),
        })
    });
    let mut cause: Option<String> = None;
    let mut source = std::error::Error::source(&e);
    while let Some(inner) = source {
        cause = Some(inner.to_string());
        source = inner.source();
    }
    let what = if e.is_connect() {
        "could not connect"
    } else if e.is_timeout() {
        "timed out"
    } else {
        "request failed"
    };
    let mut text = match place {
        Some(place) => format!("{what} to {place}"),
        None => what.to_owned(),
    };
    let cause = cause
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| e.without_url().to_string());
    text.push_str(": ");
    text.push_str(&cause);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_dates_parse() {
        assert_eq!(
            parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT"),
            Some(784_111_777)
        );
        assert_eq!(parse_http_date("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(parse_http_date("Sun, 06 Nov 1994 08:49:37 PST"), None);
        assert_eq!(parse_http_date("tomorrow"), None);
    }

    #[test]
    fn retry_after_forms() {
        let headers = |pairs: &[(&'static str, &'static str)]| {
            let mut map = HeaderMap::new();
            for (k, v) in pairs {
                map.insert(*k, HeaderValue::from_static(v));
            }
            map
        };
        assert_eq!(
            retry_after(&headers(&[("retry-after", "3")])),
            Some(Duration::from_secs(3))
        );
        assert_eq!(
            retry_after(&headers(&[("retry-after", "3"), ("retry-after-ms", "250")])),
            Some(Duration::from_millis(250))
        );
        assert_eq!(
            retry_after(&headers(&[(
                "retry-after",
                "Thu, 01 Jan 1970 00:00:00 GMT"
            )])),
            Some(Duration::ZERO)
        );
        assert_eq!(retry_after(&headers(&[("retry-after", "-1")])), None);
        assert_eq!(retry_after(&headers(&[])), None);
    }

    #[test]
    fn absurd_retry_after_values_do_not_panic() {
        let one = |name: &'static str, value: &'static str| {
            let mut map = HeaderMap::new();
            map.insert(name, HeaderValue::from_static(value));
            retry_after(&map)
        };
        // Too large for a `Duration`: treated as "longer than any wait" (fails at once).
        assert_eq!(one("retry-after-ms", "1e300"), Some(Duration::MAX));
        assert_eq!(one("retry-after", "1e300"), Some(Duration::MAX));
        assert_eq!(one("retry-after", "NaN"), None);
        assert_eq!(one("retry-after", "inf"), None);
        // Years far outside any real date neither overflow nor parse.
        assert_eq!(
            parse_http_date("Sun, 06 Nov 9223372036854775807 08:49:37 GMT"),
            None
        );
        assert_eq!(
            parse_http_date("Sun, 06 Nov -9223372036854775807 08:49:37 GMT"),
            None
        );
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let policy = RetryPolicy {
            max_retries: 9,
            initial: Duration::from_millis(100),
            max_backoff: Duration::from_millis(1000),
            max_wait: Duration::from_secs(1),
        };
        let b0 = policy.backoff(0);
        assert!(
            b0 >= Duration::from_millis(100) && b0 <= Duration::from_millis(125),
            "{b0:?}"
        );
        let b2 = policy.backoff(2);
        assert!(
            b2 >= Duration::from_millis(400) && b2 <= Duration::from_millis(500),
            "{b2:?}"
        );
        assert_eq!(policy.backoff(30), Duration::from_millis(1000));
    }

    #[test]
    fn error_bodies_of_every_shape_classify() {
        let cases: &[(Option<u16>, &str, Option<&str>, ProviderError)] = &[
            (
                Some(401),
                r#"{"error":{"message":"bad key","type":"authentication_error","code":"invalid_api_key","param":null}}"#,
                None,
                ProviderError::Auth("bad key (invalid_api_key)".into()),
            ),
            (
                Some(400),
                r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long: 210000 tokens > 200000 maximum"},"request_id":"req_1"}"#,
                Some("m"),
                ProviderError::ContextLength("prompt is too long: 210000 tokens > 200000 maximum".into()),
            ),
            (
                Some(400),
                r#"{"error":{"message":"The prompt plus `max_tokens` exceeds the context of 4096 tokens.","type":"invalid_request_error","code":"context_length_exceeded","param":"messages"}}"#,
                Some("m"),
                ProviderError::ContextLength("The prompt plus `max_tokens` exceeds the context of 4096 tokens. (context_length_exceeded)".into()),
            ),
            (
                Some(400),
                r#"{"error":{"code":400,"message":"the request exceeds the available context size","type":"exceed_context_size_error"}}"#,
                Some("m"),
                ProviderError::ContextLength("the request exceeds the available context size (400)".into()),
            ),
            (
                Some(404),
                r#"{"error":{"message":"The model `x` does not exist","type":"not_found_error","code":"model_not_found","param":"model"}}"#,
                Some("x"),
                ProviderError::UnknownModel("x".into()),
            ),
            (
                Some(529),
                r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                None,
                ProviderError::Unavailable("HTTP 529: Overloaded".into()),
            ),
            (
                Some(422),
                "plain text failure",
                None,
                ProviderError::InvalidRequest("HTTP 422: plain text failure".into()),
            ),
            (
                None,
                r#"{"error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                None,
                ProviderError::Unavailable("Overloaded".into()),
            ),
            (
                None,
                r#"{"error":{"message":"The request waited too long in the queue.","type":"server_error","code":"queue_timeout","param":null}}"#,
                None,
                ProviderError::Unavailable("The request waited too long in the queue. (queue_timeout)".into()),
            ),
        ];
        for (status, body, model, expected) in cases {
            let detail = ErrorDetail::parse(body);
            assert_eq!(
                &classify(*status, &detail, *model, None),
                expected,
                "{body}"
            );
        }
    }

    #[test]
    fn long_messages_are_cut() {
        let long = "x".repeat(2000);
        let detail = ErrorDetail::parse(&long);
        assert_eq!(detail.message.chars().count(), MAX_MESSAGE_CHARS + 1);
    }
}
