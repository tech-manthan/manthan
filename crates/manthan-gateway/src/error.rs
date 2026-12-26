//! `ApiError`: every error answer of the HTTP API, in the body of ADR-0012 (`docs/specs/errors.md`).

use std::time::Duration;

use axum::response::{IntoResponse, Response};
use http::{HeaderValue, StatusCode, header};
use manthan_auth::AuthError;
use manthan_backends::BackendError;
use manthan_db::RepoError;
use manthan_protocol::error::{ErrorBody, ErrorCode};
use manthan_protocol::ids::RequestId;
use manthan_protocol::openai::ValidationError;
use manthan_router::AdmissionError;

tokio::task_local! {
    /// The id of the request being handled, set by the request-id middleware. 5xx messages end
    /// with it.
    pub(crate) static REQUEST_ID: RequestId;
}

/// The request id of the current task, if any.
pub(crate) fn current_request_id() -> Option<RequestId> {
    REQUEST_ID.try_with(|id| *id).ok()
}

/// An error answer: code, safe message, offending field and `Retry-After`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    /// The errors.md code; decides the status and the type.
    pub code: ErrorCode,
    /// Safe to show to end users. Replaced by a generic text for 5xx.
    pub message: String,
    /// The offending request field.
    pub param: Option<String>,
    /// `Retry-After`, rounded up to seconds.
    pub retry_after: Option<Duration>,
}

impl ApiError {
    /// An error with the code's default message.
    #[must_use]
    pub fn new(code: ErrorCode) -> Self {
        Self {
            code,
            message: default_message(code).to_owned(),
            param: None,
            retry_after: None,
        }
    }

    /// Replaces the message (ignored for 5xx, which are always generic).
    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    /// Names the offending field.
    #[must_use]
    pub fn param(mut self, param: impl Into<String>) -> Self {
        self.param = Some(param.into());
        self
    }

    /// Sets `Retry-After`.
    #[must_use]
    pub const fn retry_after(mut self, after: Option<Duration>) -> Self {
        self.retry_after = after;
        self
    }

    /// A 500 for an unexpected failure. The cause goes to the log under the request id, never
    /// to the client.
    pub fn internal(cause: impl std::fmt::Display) -> Self {
        tracing::error!(request_id = ?current_request_id(), %cause, "internal error");
        Self::new(ErrorCode::InternalError)
    }

    /// The HTTP status of the code.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        StatusCode::from_u16(self.code.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// The body, with the generic 5xx message and the request id where needed.
    #[must_use]
    pub fn body(&self) -> ErrorBody {
        let message = if self.code.status() >= 500 && self.code.status() != 503 {
            let id = current_request_id().map_or_else(String::new, |id| id.to_string());
            format!("{} (request id: {id})", default_message(self.code))
        } else {
            self.message.clone()
        };
        self.code.body(message, self.param.clone())
    }
}

/// Seconds for `Retry-After`: rounded up, at least 1.
pub(crate) fn retry_seconds(after: Duration) -> u64 {
    let seconds = after.as_secs() + u64::from(after.subsec_nanos() > 0);
    seconds.max(1)
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = serde_json::to_vec(&self.body()).unwrap_or_default();
        let mut response = (self.status(), body).into_response();
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json; charset=utf-8"),
        );
        let retry = self.retry_after.or_else(|| {
            // Every 429 carries one (errors.md).
            (self.code.status() == 429).then_some(Duration::from_secs(1))
        });
        if let Some(after) = retry {
            headers.insert(header::RETRY_AFTER, HeaderValue::from(retry_seconds(after)));
        }
        response.extensions_mut().insert(self);
        response
    }
}

impl From<ErrorCode> for ApiError {
    fn from(code: ErrorCode) -> Self {
        Self::new(code)
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        let mut api = Self::new(error.code).retry_after(error.retry_after);
        api.param = error.param.map(str::to_owned);
        if let Some(message) = error.message {
            message.clone_into(&mut api.message);
        }
        api
    }
}

impl From<ValidationError> for ApiError {
    fn from(error: ValidationError) -> Self {
        Self::new(error.code)
            .message(error.message)
            .param(error.param)
    }
}

impl From<RepoError> for ApiError {
    fn from(error: RepoError) -> Self {
        match error {
            RepoError::NotFound => Self::new(ErrorCode::NotFound),
            other => Self::internal(other),
        }
    }
}

impl From<BackendError> for ApiError {
    fn from(error: BackendError) -> Self {
        match error {
            BackendError::Upstream { status, message } => {
                // The upstream body stays in the log (T-PRIV: backend_error_body_not_forwarded).
                tracing::warn!(status, %message, request_id = ?current_request_id(), "backend error");
                Self::new(ErrorCode::BackendError)
            }
            BackendError::Cancelled => Self::new(ErrorCode::BackendError),
            BackendError::Timeout => Self::new(ErrorCode::BackendTimeout),
            BackendError::Unavailable {
                message,
                retry_after,
            } => {
                tracing::info!(%message, "model unavailable");
                Self::new(ErrorCode::ModelUnavailable)
                    .retry_after(Some(retry_after.unwrap_or(Duration::from_secs(5))))
            }
            BackendError::BadRequest {
                code,
                message,
                param,
            } => Self {
                code,
                message,
                param,
                retry_after: None,
            },
        }
    }
}

impl From<AdmissionError> for ApiError {
    fn from(error: AdmissionError) -> Self {
        let retry = error.retry_after();
        match error {
            AdmissionError::Backend(backend) => Self::from(backend),
            other => Self::new(other.code()).retry_after(retry),
        }
    }
}

/// The message for a code when the handler gives none. Never names paths, models or values.
#[must_use]
pub fn default_message(code: ErrorCode) -> &'static str {
    use ErrorCode as C;
    match code {
        C::InvalidJson => "The body is not a valid JSON object.",
        C::InvalidBody => "The request body is invalid.",
        C::UnsupportedMediaType => "The request needs content-type: application/json.",
        C::RequestTooLarge => "The request body is too large.",
        C::MethodNotAllowed => "This method is not allowed on this route.",
        C::MisdirectedRequest => "This server does not answer for that host.",
        C::MissingCredentials => "No credentials were sent.",
        C::InvalidApiKey => "The API key is not valid.",
        C::InvalidAccessToken => "The access token is not valid.",
        C::AccessTokenExpired => "The access token has expired.",
        C::InvalidCredentials => "Invalid email or password.",
        C::InsufficientScope => "The API key lacks the scope this route needs.",
        C::ApiKeyNotAllowed => "This route does not accept API keys.",
        C::AdminRequired => "This route needs an administrator.",
        C::DeviceSessionNotAllowed => "Sessions from the device flow cannot use this route.",
        C::EmailNotVerified => "Verify your email address first.",
        C::CsrfFailed => "The CSRF check failed.",
        C::FeatureDisabled => "This feature is turned off.",
        C::NotFound => "Not found.",
        C::ModelNotFound => "The model does not exist or you do not have access to it.",
        C::ModelNotAllowed => "Your plan may not use this model.",
        C::RateLimitExceeded => "Too many requests. Slow down.",
        C::TokensPerDayExceeded => "The daily token budget is used up.",
        C::ConcurrencyLimitExceeded => "Too many requests at the same time.",
        C::QueueFull => "The model is busy. Try again shortly.",
        C::PriorityNotAllowed => "Your plan does not allow this priority.",
        C::TooManyAttempts => "Too many attempts. Try again later.",
        C::Maintenance => "The server is under maintenance.",
        C::ModelUnavailable => "The model is not available right now.",
        C::NotReady => "The server is not ready.",
        C::ShuttingDown => "The server is shutting down.",
        C::QueueTimeout => "The request waited too long in the queue.",
        C::BackendTimeout => "The model took too long to answer.",
        C::BackendError => "The model backend failed.",
        C::InternalError => "Internal error.",
        C::NotImplemented => "This feature is not available on this server yet.",
        C::ContentFlagged => {
            "The message was flagged by the content check and not sent to the model."
        }
        C::ModerationUnavailable => {
            "The content check is not available right now. Try again shortly."
        }
        _ => "The request failed.",
    }
}

impl From<manthan_flags::FlagError> for ApiError {
    fn from(error: manthan_flags::FlagError) -> Self {
        match error {
            manthan_flags::FlagError::Unknown(_) => Self::new(ErrorCode::FlagNotFound),
            manthan_flags::FlagError::InvalidValue { key, reason } => {
                Self::new(ErrorCode::InvalidFlagValue)
                    .param("value")
                    .message(format!("Invalid value for {key}: {reason}"))
            }
        }
    }
}
