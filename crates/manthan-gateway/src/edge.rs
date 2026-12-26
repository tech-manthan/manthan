//! The layer every request passes first: request id, Host allow-list, client IP, shutdown,
//! content type, request log and metrics; then the security headers on every response.

use std::time::Instant;

use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::FutureExt as _;
use http::{HeaderValue, Method, header};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::RequestId;
use tracing::Instrument as _;

use crate::AppState;
use crate::authz::ClientIp;
use crate::body;
use crate::client_ip::{PROXY_SECRET_HEADER, Peer};
use crate::error::{ApiError, REQUEST_ID};

/// CSP of JSON and SSE responses.
pub const JSON_CSP: &str = "default-src 'none'; frame-ancestors 'none'";
/// CSP of the SPA (`{ui.base_path}/*` and `/`).
pub const SPA_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// CSP of the documentation site (`/docs/*`): the SPA policy plus `'wasm-unsafe-eval'`, which
/// Pagefind's search needs to compile its WebAssembly module; it does not allow `eval` of
/// strings. The pages have no inline scripts or styles (`docs/site/scripts/check-dist.mjs`), no
/// forms, and load nothing from another origin.
pub const DOCS_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The SPA CSP. Without a captcha it is exactly [`SPA_CSP`] (api.md); with one, the widget's
/// origin is allowed to load its script and frame, and nothing else changes (T-UI-01).
#[must_use]
pub fn spa_csp(captcha_origin: Option<&str>) -> String {
    match captcha_origin {
        None => SPA_CSP.to_owned(),
        Some(origin) => format!(
            "default-src 'self'; script-src 'self' {origin}; style-src 'self'; img-src 'self' data:; \
             connect-src 'self'; font-src 'self'; frame-src {origin}; object-src 'none'; \
             base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
        ),
    }
}

/// Routes that take `application/x-www-form-urlencoded` (RFC 8628) and use no cookies.
const FORM_ROUTES: [&str; 2] = ["/auth/device/code", "/auth/device/token"];

/// The edge middleware.
pub async fn edge(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let started = Instant::now();
    let request_id = RequestId::new_v7();
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let client_request_id = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.chars().take(128).collect::<String>());
    let span = manthan_telemetry::request_span(&request_id, method.as_str(), &path);
    if let Some(client) = &client_request_id {
        tracing::debug!(parent: &span, client_request_id = %client, "client request id");
    }
    req.extensions_mut().insert(request_id);
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "other".to_owned(), |m| m.as_str().to_owned());

    let work = async {
        if let Some(refusal) = refuse(&state, &mut req) {
            return refusal.into_response();
        }
        // A panicking handler answers 500 `internal_error` with the request id, like any other
        // internal failure (T-EXPO-04); the panic itself goes to the log.
        match std::panic::AssertUnwindSafe(next.run(req))
            .catch_unwind()
            .await
        {
            Ok(response) => response,
            Err(panic) => {
                let what = panic
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                ApiError::internal(format_args!("handler panicked: {what}")).into_response()
            }
        }
    };
    let mut response = REQUEST_ID
        .scope(request_id, work.instrument(span.clone()))
        .await;
    let status = response.status().as_u16();
    let took = started.elapsed();
    span.in_scope(|| tracing::info!(status, latency_ms = took.as_millis(), "request"));
    state
        .metrics
        .http_request(method.as_str(), &route, status, took);
    if status == 429
        && let Some(error) = response.extensions().get::<ApiError>()
        && !body::MODEL_ROUTES.contains(&path.as_str())
    {
        state.metrics.rate_limited(error.code);
    }
    let page = if is_docs(&path) {
        Page::Docs
    } else if is_spa(&state, &path) {
        Page::Spa
    } else {
        Page::Json
    };
    secure_headers(&state, &mut response, page);
    if let Ok(value) = HeaderValue::from_str(&request_id.to_string()) {
        response.headers_mut().insert("x-request-id", value);
    }
    response
}

/// Checks that need no handler. `None` = go on.
fn refuse(state: &AppState, req: &mut Request) -> Option<ApiError> {
    let authority = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| req.uri().authority().map(|a| a.as_str().to_owned()));
    if !authority.is_some_and(|a| state.site.host_allowed(&a)) {
        return Some(ApiError::new(ErrorCode::MisdirectedRequest));
    }
    let peer = req.extensions().get::<Peer>().copied();
    let ip = state.client_ip.resolve(peer, req.headers());
    req.headers_mut().remove(PROXY_SECRET_HEADER);
    req.extensions_mut().insert(ClientIp(ip));
    let path = req.uri().path();
    if state.shutdown.is_cancelled() && path != "/healthz" && path != "/readyz" {
        return Some(ApiError::new(ErrorCode::ShuttingDown));
    }
    let writes = [Method::POST, Method::PUT, Method::PATCH];
    if req.method() == Method::POST && crate::upload::MULTIPART_ROUTES.contains(&path) {
        if !crate::upload::is_multipart(req.headers()) {
            return Some(ApiError::new(ErrorCode::UnsupportedMediaType));
        }
        return None;
    }
    // A provider's form post (`response_mode=form_post`) comes back as a form.
    let callback = path.starts_with("/auth/callback/");
    let json = body::is_json(req.headers())
        || (path.starts_with("/scim/v2/") && body::is_scim_json(req.headers()));
    if writes.contains(req.method()) && !FORM_ROUTES.contains(&path) && !callback && !json {
        return Some(ApiError::new(ErrorCode::UnsupportedMediaType));
    }
    None
}

/// Which CSP a response gets.
#[derive(Clone, Copy)]
enum Page {
    Json,
    Spa,
    Docs,
}

fn is_docs(path: &str) -> bool {
    let base = crate::docs::DOCS_BASE;
    path == base
        || path
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Under the base path, and `/` (the front page is the SPA's `index.html`).
fn is_spa(state: &AppState, path: &str) -> bool {
    let under = |base: &str| {
        path == base
            || path
                .strip_prefix(base)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    path == "/"
        || under(state.site.ui_base.as_str())
        || under(state.config.ui.chat_base_path.trim_end_matches('/'))
}

/// The exact headers of api.md § Security headers.
fn secure_headers(state: &AppState, response: &mut Response, page: Page) {
    let headers = response.headers_mut();
    headers.remove(header::SERVER);
    headers.remove("x-powered-by");
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    if state.site.https {
        headers.insert(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        );
    }
    let csp = match page {
        Page::Spa => {
            HeaderValue::from_str(&state.site.spa_csp).unwrap_or(HeaderValue::from_static(SPA_CSP))
        }
        Page::Docs => HeaderValue::from_static(DOCS_CSP),
        Page::Json => HeaderValue::from_static(JSON_CSP),
    };
    headers.insert(header::CONTENT_SECURITY_POLICY, csp);
}

/// Routes that do not exist answer 404 `not_found` in the error format.
pub async fn not_found() -> ApiError {
    ApiError::new(ErrorCode::NotFound)
}

/// A route with the wrong method: 405 `method_not_allowed`.
pub async fn method_not_allowed(req: Request, next: Next) -> Response {
    let response = next.run(req).await;
    if response.status() == http::StatusCode::METHOD_NOT_ALLOWED
        && response.extensions().get::<ApiError>().is_none()
    {
        let allow = response.headers().get(header::ALLOW).cloned();
        let mut error = ApiError::new(ErrorCode::MethodNotAllowed).into_response();
        if let Some(allow) = allow {
            error.headers_mut().insert(header::ALLOW, allow);
        }
        return error;
    }
    response
}
