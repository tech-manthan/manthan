//! Helpers: build the app, send requests, read JSON.

#![allow(dead_code)]

use std::sync::Arc;

use axum::body::Body;
use http::{Request, Response, StatusCode};
use http_body_util::BodyExt as _;
use manthan_auth::testing::{api_key, session, user};
use manthan_gateway::testing::TestApp;
use manthan_gateway::{AppState, router};
use manthan_protocol::manthan::{ApiKeyScope, Role};
use manthan_protocol::time::Clock as _;
use serde_json::Value;
use tower::ServiceExt as _;

pub const HOST: &str = "manthan.test";

/// Bearers known to the fake auth.
pub const ADMIN: &str = "jwt-admin";
pub const MEMBER: &str = "jwt-member";
pub const KEY: &str = "mk_live_inference";
pub const KEY_NO_SCOPE: &str = "mk_live_flags";

/// A test app with an admin, a member and two API keys.
pub fn app() -> TestApp {
    let app = TestApp::new();
    let now = app.clock.now();
    let mut admin = user(Role::Admin);
    admin.email_verified = true;
    app.auth.insert(ADMIN, session(admin, now));
    app.auth.insert(MEMBER, session(user(Role::Member), now));
    app.auth.insert(
        KEY,
        api_key(user(Role::Member), vec![ApiKeyScope::Inference]),
    );
    app.auth.insert(
        KEY_NO_SCOPE,
        api_key(user(Role::Member), vec![ApiKeyScope::FlagsRead]),
    );
    app
}

/// A request builder with the allowed `Host`.
pub fn req(method: &str, uri: &str) -> http::request::Builder {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("host", HOST)
}

pub fn json_req(method: &str, uri: &str, bearer: Option<&str>, body: &Value) -> Request<Body> {
    let mut b = req(method, uri).header("content-type", "application/json");
    if let Some(bearer) = bearer {
        b = b.header("authorization", format!("Bearer {bearer}"));
    }
    b.body(Body::from(body.to_string())).unwrap()
}

pub fn get(uri: &str, bearer: Option<&str>) -> Request<Body> {
    let mut b = req("GET", uri);
    if let Some(bearer) = bearer {
        b = b.header("authorization", format!("Bearer {bearer}"));
    }
    b.body(Body::empty()).unwrap()
}

pub async fn send(state: &AppState, request: Request<Body>) -> Response<Body> {
    router(state.clone()).oneshot(request).await.unwrap()
}

pub async fn text(response: Response<Body>) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8(bytes.to_vec()).unwrap()
}

pub async fn json(response: Response<Body>) -> Value {
    let text = text(response).await;
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

/// Status and error code of an error response.
pub async fn error(response: Response<Body>) -> (StatusCode, String) {
    let status = response.status();
    let body = json(response).await;
    (
        status,
        body["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

/// Replaces the site (public URL) of a state.
pub fn with_public_url(state: &mut AppState, url: &str) {
    let url: url::Url = url.parse().unwrap();
    state.site = Arc::new(manthan_gateway::site::Site::new(&url, &state.config));
    state.public_url = Arc::new(url);
}
