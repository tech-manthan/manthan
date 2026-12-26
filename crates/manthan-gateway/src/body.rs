//! JSON bodies: size limits, the parse semaphore and the error codes of a bad body.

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
pub const MODEL_ROUTES: [&str; 6] = [
    "/v1/chat/completions",
    "/v1/responses",
    "/v1/messages",
    "/v1/completions",
    "/v1/embeddings",
    "/v1/rerank",
];

/// The body limit for a path, for the caller when known (`limits.max_request_bytes` can be
/// targeted by user, role and plan).
pub(crate) fn limit_for(state: &AppState, path: &str, who: Option<&EvalContext>) -> usize {
    if MODEL_ROUTES.contains(&path) {
        let bytes = state
            .flags
            .limits_max_request_bytes(who.unwrap_or(&EvalContext::default()));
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
        let who = req
            .extensions()
            .get::<crate::authz::CallerContext>()
            .map(|c| c.0.clone());
        let limit = limit_for(state, req.uri().path(), who.as_ref());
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

/// `Content-Type: application/scim+json`, which SCIM clients send (RFC 7644 §3.1).
pub(crate) fn is_scim_json(headers: &http::HeaderMap) -> bool {
    headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|m| m.trim().eq_ignore_ascii_case("application/scim+json"))
}

/// A query string of type `T`; a malformed one answers in the API's error format (400
/// `invalid_body`, the parameter named when serde names it) instead of axum's plain text.
pub struct ApiQuery<T>(pub T);

impl<T: DeserializeOwned + Send, S: Send + Sync> axum::extract::FromRequestParts<S>
    for ApiQuery<T>
{
    type Rejection = ApiError;

    #[allow(clippy::unused_async_trait_impl)]
    async fn from_request_parts(
        parts: &mut http::request::Parts,
        _state: &S,
    ) -> Result<Self, ApiError> {
        axum::extract::Query::<T>::try_from_uri(&parts.uri)
            .map(|axum::extract::Query(v)| Self(v))
            .map_err(|e| query_error(&e.body_text()))
    }
}

/// 400 `invalid_body` for a query string or form that does not deserialize.
pub(crate) fn query_error(detail: &str) -> ApiError {
    let detail = detail.trim_start_matches("Failed to deserialize query string: ");
    let mut error = ApiError::new(ErrorCode::InvalidBody)
        .message(format!("The parameters are invalid: {detail}."));
    if let Some(field) = field_named(detail) {
        error = error.param(field);
    }
    error
}

/// An `application/x-www-form-urlencoded` body, at most `limit` bytes.
///
/// # Errors
/// 413 over the limit, 400 when it does not deserialize.
pub(crate) async fn form<T: DeserializeOwned>(
    state: &AppState,
    body: axum::body::Body,
    limit: usize,
) -> Result<T, ApiError> {
    let bytes = read(state, body, limit).await?;
    let text = std::str::from_utf8(&bytes).map_err(|_| query_error("not UTF-8"))?;
    let uri: http::Uri = format!("/?{text}")
        .parse()
        .map_err(|_| query_error("not URL-encoded"))?;
    axum::extract::Query::<T>::try_from_uri(&uri)
        .map(|axum::extract::Query(v)| v)
        .map_err(|e| query_error(&e.body_text()))
}

/// A path parameter of type `T`, rejected in the API's error format.
pub struct ApiPath<T>(pub T);

impl<T: DeserializeOwned + Send, S: Send + Sync> axum::extract::FromRequestParts<S> for ApiPath<T> {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut http::request::Parts,
        state: &S,
    ) -> Result<Self, ApiError> {
        axum::extract::Path::<T>::from_request_parts(parts, state)
            .await
            .map(|axum::extract::Path(v)| Self(v))
            .map_err(|e| {
                ApiError::new(ErrorCode::InvalidBody)
                    .message(format!("The path is invalid: {}.", e.body_text()))
            })
    }
}

/// The field in serde's "missing field `x`" or "...: field `x`" messages.
fn field_named(detail: &str) -> Option<String> {
    let start = detail.find('`')? + 1;
    let len = detail[start..].find('`')?;
    Some(detail[start..start + len].to_owned())
}

/// Keeps `state.parses` at `limits.max_concurrent_parses` as the flag changes (L7): grows at
/// once, shrinks as permits come back. Ends at shutdown.
pub fn watch_parse_limit(state: &AppState) -> tokio::task::JoinHandle<()> {
    let (flags, parses, stop) = (
        state.flags.clone(),
        state.parses.clone(),
        state.shutdown.clone(),
    );
    let wanted = move || {
        usize::try_from(
            flags
                .limits_max_concurrent_parses(&EvalContext::default())
                .max(1),
        )
        .unwrap_or(1)
    };
    let mut changes = state.flags.subscribe();
    let mut current = parses.available_permits();
    tokio::spawn(async move {
        loop {
            let target = wanted();
            if target > current {
                parses.add_permits(target - current);
                current = target;
            } else if target < current {
                let take = u32::try_from(current - target).unwrap_or(u32::MAX);
                tokio::select! {
                    permits = parses.acquire_many(take) => {
                        if let Ok(permits) = permits {
                            permits.forget();
                            current = target;
                        }
                    }
                    () = stop.cancelled() => return,
                }
            }
            tokio::select! {
                next = changes.changed() => if next.is_err() { return },
                () = stop.cancelled() => return,
            }
        }
    })
}
