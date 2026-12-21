//! The axum router: every route of `docs/specs/api.md` and the layers around them.

use std::time::Duration;

use axum::Router;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::routing::{get, post};
use http::{HeaderName, HeaderValue, Method, header};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::{AppState, edge, health, v1};

/// Headers a browser may send cross-origin.
const ALLOWED_HEADERS: [HeaderName; 6] = [
    header::AUTHORIZATION,
    header::CONTENT_TYPE,
    HeaderName::from_static("x-csrf-token"),
    HeaderName::from_static("x-request-id"),
    HeaderName::from_static("x-manthan-priority"),
    header::ACCEPT,
];

/// Headers a browser script may read.
const EXPOSED_HEADERS: [HeaderName; 4] = [
    HeaderName::from_static("x-request-id"),
    HeaderName::from_static("x-manthan-model"),
    header::RETRY_AFTER,
    header::ETAG,
];

/// CORS from config: the origin of `public_url` plus `exposure.extra_origins`, with
/// credentials, preflight cached 10 min (api.md § General rules).
fn cors(state: &AppState) -> CorsLayer {
    let origins: Vec<HeaderValue> = state
        .site
        .cors_origins
        .iter()
        .filter_map(|o| HeaderValue::from_str(o).ok())
        .collect();
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_credentials(true)
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::PATCH,
            Method::DELETE,
        ])
        .allow_headers(ALLOWED_HEADERS)
        .expose_headers(EXPOSED_HEADERS)
        .max_age(Duration::from_secs(600))
}

/// The route templates, for the metrics `route` label.
pub const ROUTES: &[&str] = &[
    "/healthz",
    "/readyz",
    "/metrics",
    "/v1/chat/completions",
    "/v1/completions",
    "/v1/embeddings",
    "/v1/models",
    "/v1/models/{model}",
];

/// The whole HTTP API on one router.
pub fn router(state: AppState) -> Router {
    let routes = Router::new()
        .route("/healthz", get(health::healthz))
        .route("/readyz", get(health::readyz))
        .route("/metrics", get(health::metrics))
        .route("/v1/chat/completions", post(v1::chat))
        .route("/v1/completions", post(v1::completions))
        .route("/v1/embeddings", post(v1::embeddings))
        .route("/v1/models", get(v1::models))
        .route("/v1/models/{model}", get(v1::model));
    routes
        .fallback(edge::not_found)
        .layer(from_fn(edge::method_not_allowed))
        .layer(cors(&state))
        .layer(from_fn_with_state(state.clone(), edge::edge))
        .with_state(state)
}
