//! Client library for Manthan Server.
//!
//! OpenAI-shaped chat, completions, embeddings and models, plus the Manthan parts: API keys,
//! the account with its plan and usage, invites, flags, sign-in, public info and the admin API
//! (people, invites, waitlist, models, aliases, plans, flags, usage, audit, model catalog).
//! Request and response types are the server's own wire types ([`types`], the
//! `manthan-protocol` crate); any other operation of the HTTP API is reachable through
//! [`Client::call`] and [`OPERATIONS`].
//!
//! Retries with backoff on 429, 5xx (except 501) and connection errors, honouring
//! `Retry-After`; typed errors ([`ApiError::kind`], [`ApiError::code`]); timeouts; no telemetry.
//!
//! ```no_run
//! # async fn demo() -> manthan_client::Result<()> {
//! use manthan_client::Client;
//! use manthan_client::types::openai::chat::ChatCompletionRequest;
//!
//! let client = Client::builder().base_url("https://your-server").api_key("mk_live_…").build()?;
//! let request: ChatCompletionRequest = serde_json::from_value(serde_json::json!({
//!     "model": "main-chat",
//!     "messages": [{"role": "user", "content": "Hi"}],
//! })).expect("valid request");
//! let reply = client.chat().create(&request).await?;
//! println!("{:?}", reply.choices[0].message.content);
//! # Ok(()) }
//! ```

mod error;
mod generated;
mod resources;
mod sse;

use std::fmt::Write as _;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use error::{ApiError, Error, ErrorKind, Result};
pub use generated::OPERATIONS;
pub use manthan_protocol as types;
pub use resources::*;
pub use sse::{EventStream, SseDecoder};

use manthan_protocol::manthan::auth::TokenResponse;

/// Environment variable with the server address, read by [`Client::from_env`].
pub const ENV_BASE_URL: &str = "MANTHANSDK_BASE_URL";
/// Environment variable with the API key, read by [`Client::from_env`].
pub const ENV_API_KEY: &str = "MANTHANSDK_API_KEY";
/// The library version, sent in `user-agent`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// One operation of the HTTP API (from the OpenAPI snapshot).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Operation {
    /// Operation id, e.g. `post_v1_chat_completions`.
    pub id: &'static str,
    /// HTTP method.
    pub method: &'static str,
    /// Path template with `{name}` segments.
    pub path: &'static str,
    /// Who may call it.
    pub auth: &'static str,
    /// One line.
    pub summary: &'static str,
    /// `false` while the server still answers it with a placeholder (403 `feature_disabled`
    /// while its flags are off, then 501 `not_implemented`).
    pub available: bool,
    /// The flags that switch a placeholder route on.
    pub flags: &'static [&'static str],
}

/// The operation with this id.
#[must_use]
pub fn operation(id: &str) -> Option<&'static Operation> {
    OPERATIONS.iter().find(|op| op.id == id)
}

/// Builds a [`Client`].
#[derive(Debug, Clone)]
pub struct ClientBuilder {
    base_url: Option<String>,
    api_key: Option<String>,
    timeout: Duration,
    max_retries: u32,
    headers: Vec<(String, String)>,
}

impl Default for ClientBuilder {
    fn default() -> Self {
        Self {
            base_url: None,
            api_key: None,
            timeout: Duration::from_secs(600),
            max_retries: 2,
            headers: Vec::new(),
        }
    }
}

impl ClientBuilder {
    /// The server's address (its `public_url`); a trailing `/v1` is dropped.
    #[must_use]
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = Some(url.into());
        self
    }

    /// An API key (`mk_live_…`) or an access token.
    #[must_use]
    pub fn api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    /// Per request; for streams, per wait for the next bytes. Default 600 s.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Retries on 429, 5xx (except 501) and connection errors. Default 2.
    #[must_use]
    pub fn max_retries(mut self, retries: u32) -> Self {
        self.max_retries = retries;
        self
    }

    /// A header sent on every request, e.g. `x-manthan-org`.
    #[must_use]
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Fills the base URL and key from [`ENV_BASE_URL`] and [`ENV_API_KEY`] where not set.
    #[must_use]
    pub fn from_env(mut self) -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        self.base_url = self.base_url.or_else(|| var(ENV_BASE_URL));
        self.api_key = self.api_key.or_else(|| var(ENV_API_KEY));
        self
    }

    /// Builds the client.
    ///
    /// # Errors
    /// No base URL, a base URL that is not http(s), or a header that is not valid.
    pub fn build(self) -> Result<Client> {
        let base = self.base_url.ok_or_else(|| {
            Error::Config(format!(
                "no server address: set a base URL or {ENV_BASE_URL}"
            ))
        })?;
        let base = base.trim_end_matches('/');
        let base = base.strip_suffix("/v1").unwrap_or(base).to_owned();
        let parsed = url::Url::parse(&base).map_err(|e| Error::Config(format!("base URL: {e}")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(Error::Config("base URL must be http or https".into()));
        }
        let mut headers = HeaderMap::new();
        for (name, value) in &self.headers {
            let name = HeaderName::try_from(name.as_str())
                .map_err(|e| Error::Config(format!("header {name}: {e}")))?;
            let value = HeaderValue::try_from(value.as_str())
                .map_err(|e| Error::Config(format!("header {name}: {e}")))?;
            headers.insert(name, value);
        }
        let http = reqwest::Client::builder()
            .connect_timeout(self.timeout)
            .user_agent(format!("manthan-client-rust/{VERSION}"))
            .build()
            .map_err(|e| Error::Config(e.to_string()))?;
        Ok(Client {
            inner: Arc::new(Inner {
                http,
                base,
                token: RwLock::new(self.api_key),
                refresh: RwLock::new(None),
                timeout: self.timeout,
                max_retries: self.max_retries,
                headers,
            }),
        })
    }
}

struct Inner {
    http: reqwest::Client,
    base: String,
    token: RwLock<Option<String>>,
    refresh: RwLock<Option<String>>,
    timeout: Duration,
    max_retries: u32,
    headers: HeaderMap,
}

/// The Manthan Server client. Cheap to clone; clones share the connection pool and tokens.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("base_url", &self.inner.base)
            .finish_non_exhaustive()
    }
}

/// Query parameters of a request.
pub type Query<'a> = &'a [(&'a str, String)];

/// Seconds of a `Retry-After` value (delta seconds; HTTP dates are not read).
#[must_use]
pub fn parse_retry_after(value: &str) -> Option<Duration> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(Duration::from_secs_f64)
}

/// The wait before retry `attempt` (0-based): `Retry-After` if given (at most 60 s), else
/// exponential backoff from 0.5 s up to 8 s with jitter.
#[must_use]
pub fn retry_delay(attempt: u32, retry_after: Option<Duration>) -> Duration {
    if let Some(d) = retry_after {
        return d.min(Duration::from_secs(60));
    }
    let base = (0.5 * 2f64.powi(i32::try_from(attempt.min(8)).unwrap_or(8))).min(8.0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let jitter = f64::from(nanos % 1000) / 1000.0 * 0.25;
    Duration::from_secs_f64(base * (1.0 - jitter))
}

/// Statuses worth retrying: 429 and 5xx except 501.
#[must_use]
pub fn retryable(status: u16) -> bool {
    status == 429 || (status >= 500 && status != 501)
}

impl Client {
    /// A builder.
    #[must_use]
    pub fn builder() -> ClientBuilder {
        ClientBuilder::default()
    }

    /// A client configured from [`ENV_BASE_URL`] and [`ENV_API_KEY`].
    ///
    /// # Errors
    /// As [`ClientBuilder::build`].
    pub fn from_env() -> Result<Self> {
        ClientBuilder::default().from_env().build()
    }

    /// The server's address.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.inner.base
    }

    /// Replaces the bearer credential (an API key or an access token).
    pub fn set_api_key(&self, key: Option<String>) {
        *self
            .inner
            .token
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = key;
    }

    /// Uses the tokens of a sign-in or refresh for the next requests.
    pub fn use_tokens(&self, tokens: &TokenResponse) {
        self.set_api_key(Some(tokens.access_token.clone()));
        if let Some(refresh) = &tokens.refresh_token {
            *self
                .inner
                .refresh
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(refresh.clone());
        }
    }

    fn token(&self) -> Option<String> {
        self.inner
            .token
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn refresh_token(&self) -> Option<String> {
        self.inner
            .refresh
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// A JSON request: the parsed body (`T = ()` or `Value` for 204).
    ///
    /// # Errors
    /// An [`Error::Api`] for an error status, or a connection, timeout or decode error.
    pub async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: Query<'_>,
        body: Option<&(impl Serialize + Sync)>,
    ) -> Result<T> {
        let response = self.send(method, path, query, body, false).await?;
        let status = response.status();
        let bytes = tokio::time::timeout(self.inner.timeout, response.bytes())
            .await
            .map_err(|_| Error::Timeout(self.inner.timeout))?
            .map_err(|e| Error::Connection(e.to_string()))?;
        let text = if status == StatusCode::NO_CONTENT || bytes.is_empty() {
            b"null".as_slice()
        } else {
            &bytes
        };
        serde_json::from_slice(text).map_err(|e| Error::Decode(e.to_string()))
    }

    /// A streaming request: returns once the response headers arrived.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn stream<T: DeserializeOwned + Send + 'static>(
        &self,
        method: Method,
        path: &str,
        body: Option<&(impl Serialize + Sync)>,
    ) -> Result<EventStream<T>> {
        let response = self.send(method, path, &[], body, true).await?;
        Ok(sse::events(response, self.inner.timeout))
    }

    /// Every item of a list endpoint, following `last_id` page by page.
    ///
    /// # Errors
    /// As [`Client::request`].
    pub async fn list_all<T: DeserializeOwned>(
        &self,
        path: &str,
        query: Query<'_>,
    ) -> Result<Vec<T>> {
        let mut out = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let mut q: Vec<(&str, String)> = query.to_vec();
            if let Some(a) = &after {
                q.push(("after", a.clone()));
            }
            let page: types::manthan::ListPage<T> =
                self.request(Method::GET, path, &q, None::<&()>).await?;
            out.extend(page.data);
            match page.last_id {
                Some(last) if page.has_more => after = Some(last),
                _ => return Ok(out),
            }
        }
    }

    /// Calls any operation by its id (see [`OPERATIONS`]), filling `{name}` path segments from
    /// `params`. Operations with `available: false` are placeholders on the server for now.
    ///
    /// # Errors
    /// An unknown operation or a missing path parameter ([`Error::Config`]), else as
    /// [`Client::request`].
    pub async fn call(
        &self,
        operation_id: &str,
        params: &[(&str, &str)],
        query: Query<'_>,
        body: Option<&Value>,
    ) -> Result<Value> {
        let op = operation(operation_id)
            .ok_or_else(|| Error::Config(format!("unknown operation {operation_id}")))?;
        let mut path = String::new();
        for (i, part) in op.path.split('/').enumerate() {
            if i > 0 {
                path.push('/');
            }
            match part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
                Some(name) => {
                    let value = params
                        .iter()
                        .find(|(n, _)| *n == name)
                        .map(|(_, v)| *v)
                        .ok_or_else(|| {
                            Error::Config(format!("{operation_id}: missing path parameter {name}"))
                        })?;
                    path.push_str(&seg(value));
                }
                None => path.push_str(part),
            }
        }
        let method =
            Method::from_bytes(op.method.as_bytes()).map_err(|e| Error::Config(e.to_string()))?;
        self.request(method, &path, query, body).await
    }

    /// Exchanges the refresh token for a new access token (and refresh token).
    ///
    /// # Errors
    /// No refresh token ([`Error::Config`]), else as [`Client::request`].
    pub async fn refresh(&self) -> Result<TokenResponse> {
        let token = self
            .refresh_token()
            .ok_or_else(|| Error::Config("no refresh token: sign in first".into()))?;
        let body = serde_json::json!({"refresh_token": token, "token_delivery": "body"});
        let tokens: TokenResponse = self
            .request(Method::POST, "/auth/refresh", &[], Some(&body))
            .await?;
        self.use_tokens(&tokens);
        Ok(tokens)
    }

    fn url(&self, path: &str, query: Query<'_>) -> Result<url::Url> {
        let sep = if path.starts_with('/') { "" } else { "/" };
        let mut url = url::Url::parse(&format!("{}{sep}{path}", self.inner.base))
            .map_err(|e| Error::Config(format!("path {path}: {e}")))?;
        if !query.is_empty() {
            url.query_pairs_mut()
                .extend_pairs(query.iter().map(|(k, v)| (*k, v.as_str())));
        }
        Ok(url)
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        query: Query<'_>,
        body: Option<&(impl Serialize + Sync)>,
        stream: bool,
    ) -> Result<reqwest::Response> {
        let url = self.url(path, query)?;
        let body = body
            .map(serde_json::to_vec)
            .transpose()
            .map_err(|e| Error::Config(format!("request body: {e}")))?;
        let timeout = self.inner.timeout;
        let mut refreshed = false;
        let mut attempt = 0;
        loop {
            let mut req = self
                .inner
                .http
                .request(method.clone(), url.clone())
                .headers(self.inner.headers.clone())
                .header(
                    "accept",
                    if stream {
                        "text/event-stream"
                    } else {
                        "application/json"
                    },
                );
            if let Some(token) = self.token() {
                req = req.bearer_auth(token);
            }
            if let Some(body) = &body {
                req = req
                    .header("content-type", "application/json")
                    .body(body.clone());
            }
            let result = tokio::time::timeout(timeout, req.send()).await;
            let response = match result {
                Err(_) | Ok(Err(_)) if attempt < self.inner.max_retries => {
                    tokio::time::sleep(retry_delay(attempt, None)).await;
                    attempt += 1;
                    continue;
                }
                Err(_) => return Err(Error::Timeout(timeout)),
                Ok(Err(e)) if e.is_timeout() => return Err(Error::Timeout(timeout)),
                Ok(Err(e)) => return Err(Error::Connection(e.to_string())),
                Ok(Ok(r)) => r,
            };
            let status = response.status().as_u16();
            if response.status().is_success() {
                return Ok(response);
            }
            let header = |name: &str| {
                response
                    .headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned)
            };
            let request_id = header("x-request-id");
            let retry_after = header("retry-after").as_deref().and_then(parse_retry_after);
            let bytes = tokio::time::timeout(timeout, response.bytes())
                .await
                .ok()
                .and_then(std::result::Result::ok)
                .unwrap_or_default();
            let parsed = serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
            let mut error = ApiError::from_body(status, parsed, &format!("HTTP {status}"));
            error.request_id = request_id;
            error.retry_after = retry_after;
            if status == 401
                && error.code.as_deref() == Some("access_token_expired")
                && !refreshed
                && path != "/auth/refresh"
                && self.refresh_token().is_some()
            {
                refreshed = true;
                Box::pin(self.refresh()).await?;
                continue;
            }
            if retryable(status) && attempt < self.inner.max_retries {
                tokio::time::sleep(retry_delay(attempt, retry_after)).await;
                attempt += 1;
                continue;
            }
            return Err(error.into());
        }
    }
}

/// Percent-encodes one path segment.
pub(crate) fn seg(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}
