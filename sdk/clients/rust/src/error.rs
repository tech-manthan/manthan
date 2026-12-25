//! Typed errors. [`ApiError::kind`] follows the HTTP status (as in the OpenAI libraries);
//! [`ApiError::code`] is the server's stable error code, so callers can branch on it.

use std::time::Duration;

use manthan_protocol::error::ErrorCode;
use serde_json::Value;

/// Everything a call can fail with.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server answered with an error, or sent one inside a stream.
    #[error(transparent)]
    Api(Box<ApiError>),
    /// The server could not be reached, or the connection broke.
    #[error("connection error: {0}")]
    Connection(String),
    /// The request (or, for a stream, the wait for the next bytes) took longer than the timeout.
    #[error("timed out after {0:?}")]
    Timeout(Duration),
    /// The server sent something this library cannot read.
    #[error("could not read the answer: {0}")]
    Decode(String),
    /// The client is not configured (no base URL, a bad header) or a call is malformed.
    #[error("{0}")]
    Config(String),
}

impl Error {
    /// The API error, if this is one.
    #[must_use]
    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Self::Api(e) => Some(e),
            _ => None,
        }
    }
}

impl From<ApiError> for Error {
    fn from(e: ApiError) -> Self {
        Self::Api(Box::new(e))
    }
}

/// The class of an API error, by HTTP status (and code where it says more).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// 400 (and 405, 413, 415, 421).
    BadRequest,
    /// 401: missing, invalid or expired credentials.
    Authentication,
    /// 403: signed in, but not allowed.
    PermissionDenied,
    /// 403 `feature_disabled`: a flag turns the route off; `param` names it.
    FeatureDisabled,
    /// 404.
    NotFound,
    /// 409.
    Conflict,
    /// 422.
    UnprocessableEntity,
    /// 429: a rate, quota, concurrency or queue limit.
    RateLimit,
    /// 501 `not_implemented`: the route exists, the feature is not built yet.
    NotAvailableYet,
    /// 503: maintenance, not ready, or the model is not available right now.
    ServiceUnavailable,
    /// Other 5xx.
    InternalServer,
    /// Any other status.
    Other,
}

/// What the server said about an error.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{status}{}: {message}", code.as_deref().map(|c| format!(" {c}")).unwrap_or_default())]
pub struct ApiError {
    /// HTTP status; for an error inside a stream, the status its code stands for.
    pub status: u16,
    /// Message, safe to show to end users.
    pub message: String,
    /// Stable error code such as `model_not_found`.
    pub code: Option<String>,
    /// Error type such as `not_found_error`.
    pub error_type: Option<String>,
    /// The request field the error is about, as a JSON path.
    pub param: Option<String>,
    /// `x-request-id` of the response.
    pub request_id: Option<String>,
    /// `Retry-After` of the response.
    pub retry_after: Option<Duration>,
    /// The body as JSON (or a JSON string of its text).
    pub body: Value,
    /// True when the error arrived inside a stream, after the response had started.
    pub in_stream: bool,
}

impl ApiError {
    /// The class of this error.
    #[must_use]
    pub fn kind(&self) -> ErrorKind {
        match (self.status, self.code.as_deref()) {
            (403, Some("feature_disabled")) => ErrorKind::FeatureDisabled,
            (401, _) => ErrorKind::Authentication,
            (403, _) => ErrorKind::PermissionDenied,
            (404, _) => ErrorKind::NotFound,
            (409, _) => ErrorKind::Conflict,
            (422, _) => ErrorKind::UnprocessableEntity,
            (429, _) => ErrorKind::RateLimit,
            (501, _) => ErrorKind::NotAvailableYet,
            (503, _) => ErrorKind::ServiceUnavailable,
            (500..=599, _) => ErrorKind::InternalServer,
            (400..=499, _) => ErrorKind::BadRequest,
            _ => ErrorKind::Other,
        }
    }

    /// The code as a known Manthan error code (`None` for a foreign or missing code).
    #[must_use]
    pub fn error_code(&self) -> Option<ErrorCode> {
        self.code.as_deref().and_then(ErrorCode::from_code)
    }

    /// Reads an error body: `{"error": {message, type, code, param}}` or the RFC 6749 shape.
    pub(crate) fn from_body(status: u16, body: Value, fallback: &str) -> Self {
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let (message, code, error_type, param) = match &body["error"] {
            Value::Object(e) => (
                e.get("message")
                    .and_then(Value::as_str)
                    .unwrap_or(fallback)
                    .to_owned(),
                e.get("code").and_then(text),
                e.get("type").and_then(text),
                e.get("param").and_then(text),
            ),
            Value::String(code) => (
                body["error_description"]
                    .as_str()
                    .unwrap_or(code)
                    .to_owned(),
                Some(code.clone()),
                None,
                None,
            ),
            _ => (fallback.to_owned(), None, None, None),
        };
        Self {
            status,
            message,
            code,
            error_type,
            param,
            request_id: None,
            retry_after: None,
            body,
            in_stream: false,
        }
    }

    /// The error of an `{"error": …}` event inside a stream.
    pub(crate) fn from_event(body: Value) -> Self {
        let code = body["error"]["code"]
            .as_str()
            .and_then(ErrorCode::from_code);
        let status = code.map_or(500, ErrorCode::status);
        let mut e = Self::from_body(status, body, "The stream failed.");
        e.in_stream = true;
        e
    }
}

/// A `Result` with this crate's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;
