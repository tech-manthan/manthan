//! JSON bodies: size limits, the parse semaphore (R1-1) and the error codes of a bad body.

use axum::body::Body;
use axum::extract::{FromRequest, Request};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use serde::de::DeserializeOwned;

use crate::AppState;
use crate::error::ApiError;

/// Body limit of every route that is not a model route (api.md § General rules).
pub const SMALL_BODY: usize = 64 * 1024;

/// The model routes, whose limit is the flag `limits.max_request_bytes`.
pub const MODEL_ROUTES: [&str; 3] = ["/v1/chat/completions", "/v1/completions", "/v1/embeddings"];

/// The body limit for a path.
pub(crate) fn limit_for(state: &AppState, path: &str) -> usize {
    if MODEL_ROUTES.contains(&path) {
        let bytes = state
            .flags
            .limits_max_request_bytes(&EvalContext::default());
        usize::try_from(bytes).unwrap_or(usize::MAX)
    } else {
        SMALL_BODY
    }
}

/// Reads the whole body, enforcing `limit` (413 `request_too_large`) and
/// `server.body_read_timeout`.
pub(crate) async fn read(
    state: &AppState,
    body: Body,
    limit: usize,
) -> Result<bytes::Bytes, ApiError> {
    let timeout = state.config.server.body_read_timeout;
    let read = axum::body::to_bytes(body, limit);
    match tokio::time::timeout(timeout, read).await {
        Ok(Ok(bytes)) => Ok(bytes),
        Ok(Err(error)) => {
            let too_large =
                std::iter::successors(Some(&error as &(dyn std::error::Error + 'static)), |e| {
                    e.source()
                })
                .any(<dyn std::error::Error>::is::<http_body_util::LengthLimitError>);
            if too_large {
                Err(ApiError::new(ErrorCode::RequestTooLarge))
            } else {
                Err(ApiError::new(ErrorCode::InvalidBody).message("The body could not be read."))
            }
        }
        Err(_) => {
            Err(ApiError::new(ErrorCode::InvalidBody).message("The body arrived too slowly."))
        }
    }
}

/// Parses JSON while holding a parse permit. Not an object → `invalid_json`; wrong shapes,
/// over-large counts and duplicate keys → `invalid_body`.
pub(crate) async fn parse<T: DeserializeOwned>(
    state: &AppState,
    bytes: &[u8],
) -> Result<T, ApiError> {
    let _permit = state
        .parses
        .acquire()
        .await
        .map_err(|_| ApiError::new(ErrorCode::ShuttingDown))?;
    let first = bytes.iter().find(|b| !b.is_ascii_whitespace());
    if first != Some(&b'{') {
        return Err(ApiError::new(ErrorCode::InvalidJson));
    }
    serde_json::from_slice(bytes).map_err(|error| {
        if error.is_data() {
            ApiError::new(ErrorCode::InvalidBody).message(trim_position(&error.to_string()))
        } else {
            ApiError::new(ErrorCode::InvalidJson)
        }
    })
}

/// serde_json appends "at line 1 column 42"; the client does not need it.
fn trim_position(message: &str) -> String {
    message
        .split(" at line ")
        .next()
        .unwrap_or(message)
        .chars()
        .take(300)
        .collect()
}

/// A JSON body of type `T`. Put it last in a handler, after [`crate::authz::Caller`], so the body is
/// parsed only after authentication.
pub struct ApiJson<T>(pub T);

impl<T: DeserializeOwned + Send> FromRequest<AppState> for ApiJson<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &AppState) -> Result<Self, ApiError> {
        let limit = limit_for(state, req.uri().path());
        if let Some(length) = req
            .headers()
            .get(http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
            && length > limit as u64
        {
            return Err(ApiError::new(ErrorCode::RequestTooLarge));
        }
        let bytes = read(state, req.into_body(), limit).await?;
        parse(state, &bytes).await.map(Self)
    }
}

/// `415` unless the content type is JSON.
pub(crate) fn is_json(headers: &http::HeaderMap) -> bool {
    headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/json"))
}
