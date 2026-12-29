//! `GET /v1/agent/policy` (`docs/specs/api.md` § Agent policy): the organisation's settings for
//! the coding agent, the flag `agent.policy` evaluated for the caller (so `plan`, `role` and
//! `user` rules choose it). The body is a settings file as JSON; the agent puts it above the
//! person's own settings. The ETag hashes the body, so `If-None-Match` answers 304 cheaply.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderValue, header};
use manthan_flags::FlagsExt as _;
use manthan_protocol::manthan::ApiKeyScope;
use sha2::Digest as _;

use crate::AppState;
use crate::authz::Caller;
use crate::error::ApiError;

/// `GET /v1/agent/policy`.
///
/// # Errors
/// 401; 403 `insufficient_scope`.
pub async fn policy(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
) -> Result<Response, ApiError> {
    caller.key_or_jwt(ApiKeyScope::FlagsRead)?;
    let body = state.flags.agent_policy(&caller.who());
    let canonical = serde_json::to_vec(&body).unwrap_or_default();
    let digest = sha2::Sha256::digest(&canonical);
    let short: String = digest.iter().take(8).fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    });
    let etag = format!("\"p-{short}\"");
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Json(body).into_response()
    };
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    Ok(response)
}
