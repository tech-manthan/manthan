//! `/auth/*`, `/v1/me*` and `/v1/flags`: cookies, CSRF and the device endpoints.

use axum::body::Body;
use http::StatusCode;
use manthan_auth::testing::REFRESH_TOKEN;
use manthan_flags::FlagAdmin as _;
use serde_json::json;

use crate::common::*;

fn login(delivery: &str) -> http::Request<Body> {
    json_req(
        "POST",
        "/auth/login",
        None,
        &json!({"email": "a@example.test", "password": "pw-long-enough", "token_delivery": delivery}),
    )
}

fn set_cookies(response: &http::Response<Body>) -> Vec<String> {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

/// T-SESS-01, T-CSRF-01 (ADR-0007).
#[tokio::test]
async fn refresh_cookie_attributes() {
    let mut app = app();
    let response = send(&app.state, login("cookie")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let cookies = set_cookies(&response);
    let refresh = cookies
        .iter()
        .find(|c| c.starts_with("manthan_refresh="))
        .unwrap();
    for part in ["HttpOnly", "Secure", "SameSite=Strict", "Path=/auth"] {
        assert!(refresh.contains(part), "{refresh}");
    }
    assert!(!refresh.to_ascii_lowercase().contains("domain"));
    let csrf = cookies
        .iter()
        .find(|c| c.starts_with("__Host-manthan_csrf="))
        .unwrap();
    assert!(
        csrf.contains("Secure") && csrf.contains("Path=/") && !csrf.contains("HttpOnly"),
        "{csrf}"
    );
    let body = json(response).await;
    assert!(
        body["refresh_token"].is_null() && body["csrf_token"].is_string(),
        "{body}"
    );

    with_public_url(&mut app.state, "http://127.0.0.1:8080");
    let mut request = login("cookie");
    request
        .headers_mut()
        .insert("host", "127.0.0.1:8080".parse().unwrap());
    let cookies = set_cookies(&send(&app.state, request).await);
    assert!(cookies.iter().all(|c| !c.contains("Secure")), "{cookies:?}");
    assert!(cookies.iter().any(|c| c.starts_with("manthan_csrf=")));
    // Startup refusing `http://example.test` is the config loader's check, run by `serve`.
}

#[tokio::test]
async fn body_delivery_sets_no_cookies() {
    let app = app();
    let response = send(&app.state, login("body")).await;
    assert_eq!(set_cookies(&response), Vec::<String>::new());
    let body = json(response).await;
    assert_eq!(body["refresh_token"], REFRESH_TOKEN);
    assert!(body["csrf_token"].is_null());
}

fn refresh(
    cookies: &str,
    header: Option<&str>,
    origin: Option<&str>,
    fetch_site: Option<&str>,
) -> http::Request<Body> {
    let mut b = req("POST", "/auth/refresh")
        .header("content-type", "application/json")
        .header("cookie", cookies);
    if let Some(h) = header {
        b = b.header("x-csrf-token", h);
    }
    if let Some(o) = origin {
        b = b.header("origin", o);
    }
    if let Some(s) = fetch_site {
        b = b.header("sec-fetch-site", s);
    }
    b.body(Body::from("{}")).unwrap()
}

const COOKIES: &str = "manthan_refresh=test-refresh; __Host-manthan_csrf=c5rf";

/// T-CSRF-01.
#[tokio::test]
async fn csrf_refresh_rejected_without_matching_header() {
    let app = app();
    for header in [None, Some("wrong")] {
        let response = send(&app.state, refresh(COOKIES, header, None, None)).await;
        assert!(set_cookies(&response).is_empty(), "rotated");
        assert_eq!(
            error(response).await,
            (StatusCode::FORBIDDEN, "csrf_failed".to_owned())
        );
    }
    let response = send(
        &app.state,
        refresh(COOKIES, Some("c5rf"), Some("https://manthan.test"), None),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(set_cookies(&response).len(), 2);
}

/// T-CSRF-01.
#[tokio::test]
async fn csrf_refresh_rejected_foreign_origin() {
    let app = app();
    let response = send(
        &app.state,
        refresh(COOKIES, Some("c5rf"), Some("https://evil.example"), None),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::FORBIDDEN, "csrf_failed".to_owned())
    );
}

/// T-CSRF-01.
#[tokio::test]
async fn csrf_logout_rejected_cross_site() {
    let app = app();
    let request = req("POST", "/auth/logout")
        .header("content-type", "application/json")
        .header("cookie", COOKIES)
        .header("x-csrf-token", "c5rf")
        .header("sec-fetch-site", "cross-site")
        .body(Body::from("{}"))
        .unwrap();
    let response = send(&app.state, request).await;
    assert_eq!(
        error(response).await,
        (StatusCode::FORBIDDEN, "csrf_failed".to_owned())
    );
}

/// T-CSRF-02.
#[tokio::test]
async fn v1_and_admin_routes_ignore_cookies() {
    let app = app();
    for uri in ["/v1/me", "/admin/users"] {
        let request = req("GET", uri)
            .header("cookie", COOKIES)
            .body(Body::empty())
            .unwrap();
        let response = send(&app.state, request).await;
        assert_eq!(
            error(response).await,
            (StatusCode::UNAUTHORIZED, "missing_credentials".to_owned()),
            "{uri}"
        );
    }
}

/// T-DOS-01.
#[tokio::test]
async fn auth_body_over_64kib_returns_413() {
    let app = app();
    let big = json!({"email": "a@example.test", "password": "x".repeat(70 * 1024)});
    let response = send(&app.state, json_req("POST", "/auth/login", None, &big)).await;
    assert_eq!(
        error(response).await,
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large".to_owned()
        )
    );
}

#[tokio::test]
async fn device_endpoints_take_forms_and_answer_in_rfc_format() {
    let app = app();
    let form = |uri: &str, body: &str| {
        req("POST", uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let response = send(
        &app.state,
        form("/auth/device/code", "client_id=manthan-cli"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    // L6: a form is a small body like any other.
    let huge = format!("client_id=manthan-cli&pad={}", "a".repeat(70 * 1024));
    let response = send(&app.state, form("/auth/device/code", &huge)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = send(&app.state, form("/auth/device/code", "nope=1")).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(response).await["error"], "invalid_request");
    app.auth.fail_with(Some(manthan_auth::AuthError {
        code: manthan_protocol::error::ErrorCode::InvalidBody,
        retry_after: None,
        param: Some("client_id"),
        message: None,
    }));
    let response = send(&app.state, form("/auth/device/code", "client_id=unknown")).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(json(response).await["error"], "invalid_client");
    app.auth.fail_with(None);
    app.auth.fail_device_token(Some(
        manthan_protocol::error::DeviceTokenErrorCode::AuthorizationPending,
    ));
    let grant = "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code&device_code=d&client_id=manthan-cli";
    let response = send(&app.state, form("/auth/device/token", grant)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(response).await["error"], "authorization_pending");
}

#[tokio::test]
async fn me_routes_check_credentials() {
    let app = app();
    let response = send(&app.state, get("/v1/me", Some(KEY))).await;
    assert_eq!(error(response).await.1, "insufficient_scope");
    let response = send(&app.state, get("/v1/me", Some(MEMBER))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json!({"name": "laptop"});
    let response = send(
        &app.state,
        json_req("POST", "/v1/me/api-keys", Some(KEY), &body),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::FORBIDDEN, "api_key_not_allowed".to_owned())
    );
    // The person's preferences are for the apps they sign in to, not for API keys.
    let response = send(&app.state, get("/v1/me/preferences", Some(KEY))).await;
    assert_eq!(error(response).await.1, "api_key_not_allowed");
    let body = json!({"theme": "dark"});
    let response = send(
        &app.state,
        json_req("PATCH", "/v1/me/preferences", Some(KEY), &body),
    )
    .await;
    assert_eq!(error(response).await.1, "api_key_not_allowed");
    let response = send(&app.state, get("/v1/me/api-keys?limit=0", Some(MEMBER))).await;
    assert_eq!(error(response).await.1, "invalid_body");
    let response = send(&app.state, get("/v1/me/api-keys?after=usr_x", Some(MEMBER))).await;
    assert_eq!(error(response).await.1, "invalid_cursor");
    let response = send(&app.state, get("/v1/me/api-keys", Some(MEMBER))).await;
    assert_eq!(json(response).await["object"], "list");
    let response = send(
        &app.state,
        req("DELETE", "/v1/me/api-keys/nope")
            .header("authorization", format!("Bearer {MEMBER}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::NOT_FOUND, "not_found".to_owned())
    );
}

/// T-INFO-03.
#[tokio::test]
async fn v1_flags_returns_only_client_visible_keys() {
    let app = app();
    let response = send(&app.state, get("/v1/flags", Some(MEMBER))).await;
    let etag = response.headers()["etag"].to_str().unwrap().to_owned();
    let body = json(response).await;
    let keys: std::collections::BTreeSet<String> =
        body["flags"].as_object().unwrap().keys().cloned().collect();
    let visible: std::collections::BTreeSet<String> = app
        .flags
        .definitions()
        .into_iter()
        .filter(|(_, d)| d.client_visible)
        .map(|(k, _)| k)
        .collect();
    assert_eq!(keys, visible);
    assert_eq!(body["etag"], etag);
    let mut again = get("/v1/flags", Some(MEMBER));
    again
        .headers_mut()
        .insert("if-none-match", etag.parse().unwrap());
    assert_eq!(
        send(&app.state, again).await.status(),
        StatusCode::NOT_MODIFIED
    );
}

#[tokio::test]
async fn maintenance_blocks_login_but_not_refresh() {
    let app = app();
    app.flags.set("ops.maintenance.enabled", json!(true));
    let response = send(&app.state, login("body")).await;
    assert_eq!(error(response).await.1, "maintenance");
    let body = json!({"refresh_token": REFRESH_TOKEN, "token_delivery": "body"});
    let response = send(&app.state, json_req("POST", "/auth/refresh", None, &body)).await;
    assert_eq!(response.status(), StatusCode::OK);
}
