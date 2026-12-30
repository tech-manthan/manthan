//! The edge layer: hosts, headers, request ids, content types, CORS, health.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use axum::body::Body;
use http::StatusCode;
use manthan_db::{HealthRepo, RepoError};
use manthan_gateway::edge::JSON_CSP;
use serde_json::json;

use crate::common::*;

/// T-NET-04.
#[tokio::test]
async fn gateway_rejects_unknown_host_header() {
    let app = app();
    let evil = req("GET", "/v1/models")
        .header("host", "evil.example")
        .body(Body::empty());
    let mut evil = evil.unwrap();
    evil.headers_mut()
        .insert("host", "evil.example".parse().unwrap());
    let response = send(&app.state, evil).await;
    assert_eq!(
        error(response).await,
        (
            StatusCode::MISDIRECTED_REQUEST,
            "misdirected_request".to_owned()
        )
    );
    for host in ["manthan.test", "127.0.0.1:45678"] {
        let mut ok = get("/healthz", None);
        ok.headers_mut().insert("host", host.parse().unwrap());
        assert_eq!(
            send(&app.state, ok).await.status(),
            StatusCode::OK,
            "{host}"
        );
    }
}

/// T-UI-02, T-EXPO-04: framing forbidden on JSON (and SPA, see ui tests); no server header.
#[tokio::test]
async fn responses_have_no_server_version_header() {
    let app = app();
    let response = send(&app.state, get("/healthz", None)).await;
    let h = response.headers();
    assert!(h.get("server").is_none() && h.get("x-powered-by").is_none());
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["referrer-policy"], "no-referrer");
    assert_eq!(h["x-frame-options"], "DENY");
    assert_eq!(h["content-security-policy"], JSON_CSP);
    let id = h["x-request-id"].to_str().unwrap();
    assert!(id.starts_with("req_"), "{id}");
}

/// T-EXPO-02.
#[tokio::test]
async fn security_headers_hsts_when_public_url_https() {
    let mut app = app();
    let response = send(&app.state, get("/healthz", None)).await;
    let hsts = response.headers()["strict-transport-security"]
        .to_str()
        .unwrap();
    assert_eq!(hsts, "max-age=31536000");
    with_public_url(&mut app.state, "http://127.0.0.1:8080");
    let response = send(&app.state, get("/healthz", None)).await;
    assert!(
        response
            .headers()
            .get("strict-transport-security")
            .is_none()
    );
}

#[tokio::test]
async fn a_client_request_id_is_not_trusted() {
    let app = app();
    let mut request = get("/healthz", None);
    request
        .headers_mut()
        .insert("x-request-id", "req_mine".parse().unwrap());
    let response = send(&app.state, request).await;
    assert_ne!(response.headers()["x-request-id"], "req_mine");
}

#[tokio::test]
async fn unknown_routes_and_methods_use_the_error_format() {
    let app = app();
    let response = send(&app.state, get("/nope", None)).await;
    assert_eq!(
        error(response).await,
        (StatusCode::NOT_FOUND, "not_found".to_owned())
    );
    let response = send(&app.state, json_req("POST", "/healthz", None, &json!({}))).await;
    assert_eq!(
        error(response).await,
        (
            StatusCode::METHOD_NOT_ALLOWED,
            "method_not_allowed".to_owned()
        )
    );
}

/// T-CSRF-02.
#[tokio::test]
async fn login_rejects_form_content_type() {
    let app = app();
    for uri in ["/auth/login", "/auth/signup"] {
        let request = req("POST", uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from("email=a&password=b"))
            .unwrap();
        let response = send(&app.state, request).await;
        assert!(response.headers().get("set-cookie").is_none());
        assert_eq!(
            error(response).await,
            (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type".to_owned()
            )
        );
    }
}

/// T-CSRF-02.
#[tokio::test]
async fn cors_rejects_foreign_origin_with_credentials() {
    let app = app();
    let preflight = |origin: &str| {
        req("OPTIONS", "/v1/models")
            .header("origin", origin)
            .header("access-control-request-method", "GET")
            .header("access-control-request-headers", "authorization")
            .body(Body::empty())
            .unwrap()
    };
    let response = send(&app.state, preflight("https://evil.example")).await;
    assert!(
        response
            .headers()
            .get("access-control-allow-origin")
            .is_none()
    );
    let response = send(&app.state, preflight("https://manthan.test")).await;
    let h = response.headers();
    assert_eq!(h["access-control-allow-origin"], "https://manthan.test");
    assert_eq!(h["access-control-allow-credentials"], "true");
    assert_eq!(h["access-control-max-age"], "600");
    let allowed = h["access-control-allow-headers"]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(allowed.contains("if-none-match"), "{allowed}");
}

struct CountingHealth(Arc<AtomicUsize>, bool);

#[async_trait]
impl HealthRepo for CountingHealth {
    async fn ping(&self) -> Result<(), RepoError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        if self.1 {
            Ok(())
        } else {
            Err(RepoError::Database(
                "unable to open /var/secret/manthan.db: sqlite error".to_owned(),
            ))
        }
    }
}

/// T-DOS-08.
#[tokio::test]
async fn readyz_result_cached() {
    let mut app = app();
    let pings = Arc::new(AtomicUsize::new(0));
    app.state.repos.health = Arc::new(CountingHealth(pings.clone(), true));
    let started = std::time::Instant::now();
    let calls = (0..100).map(|_| send(&app.state, get("/readyz", None)));
    for response in futures::future::join_all(calls).await {
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
    // One check per cache period serves them all; a slow machine may take more than one
    // period for the 100 requests. Without the cache there would be 100.
    let periods =
        started.elapsed().as_secs_f64() / manthan_gateway::health::READY_TTL.as_secs_f64();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let allowed = 1 + periods.ceil() as usize;
    let pings = pings.load(Ordering::SeqCst);
    assert!(
        (1..=allowed).contains(&pings) && pings < 100,
        "{pings} health checks for 100 requests in {periods:.1} cache periods"
    );
}

/// The readiness gauge shows every check, also those after the one that failed.
#[tokio::test]
async fn readiness_checks_are_shown_in_the_metrics() {
    let mut app = app();
    app.state.repos.health = Arc::new(CountingHealth(Arc::default(), false));
    let response = send(&app.state, get("/readyz", None)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let text = app.state.metrics.render();
    for line in [
        r#"manthan_ready{check="database"} 0"#,
        r#"manthan_ready{check="models"} 0"#,
    ] {
        assert!(text.lines().any(|l| l == line), "{line} not in:\n{text}");
    }
}

/// T-INFO-02.
#[tokio::test]
async fn readyz_unauthenticated_body_has_no_detail() {
    let mut app = app();
    app.state.repos.health = Arc::new(CountingHealth(Arc::default(), false));
    let response = send(&app.state, get("/readyz", None)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = text(response).await;
    assert!(
        body.contains("not_ready") && body.contains("database"),
        "{body}"
    );
    assert!(!body.contains("/var") && !body.contains("sqlite"), "{body}");
}

/// T-EXPO-01.
#[tokio::test]
async fn metrics_on_main_listener_requires_admin() {
    let app = app();
    let response = send(&app.state, get("/metrics", None)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = send(&app.state, get("/metrics", Some(MEMBER))).await;
    assert_eq!(
        error(response).await,
        (StatusCode::FORBIDDEN, "admin_required".to_owned())
    );
    let response = send(&app.state, get("/metrics", Some(KEY))).await;
    assert_eq!(
        error(response).await,
        (StatusCode::FORBIDDEN, "api_key_not_allowed".to_owned())
    );
    let response = send(&app.state, get("/metrics", Some(ADMIN))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(text(response).await.contains("manthan_http_requests_total"));
}

#[tokio::test]
async fn healthz_is_ok() {
    let app = app();
    let response = send(&app.state, get("/healthz", None)).await;
    assert_eq!(json(response).await, json!({"status": "ok"}));
}

/// L1: malformed query strings answer in the API's error format, naming the parameter.
#[tokio::test]
async fn query_rejections_use_the_error_format() {
    let app = app();
    let response = send(&app.state, get("/admin/users?limit=abc", Some(ADMIN))).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json(response).await;
    assert_eq!(body["error"]["code"], "invalid_body", "{body}");
    assert_eq!(body["error"]["type"], "invalid_request_error");

    let response = send(&app.state, get("/auth/device/lookup", Some(MEMBER))).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = json(response).await;
    assert_eq!(body["error"]["code"], "invalid_body", "{body}");
    assert_eq!(body["error"]["param"], "user_code", "{body}");
}

/// L11: the bearer scheme is case-insensitive.
#[tokio::test]
async fn bearer_scheme_is_case_insensitive() {
    let app = app();
    for scheme in ["Bearer", "bearer", "BEARER", "bEaReR"] {
        let request = req("GET", "/v1/models")
            .header("authorization", format!("{scheme} {KEY}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            send(&app.state, request).await.status(),
            StatusCode::OK,
            "{scheme}"
        );
    }
    let request = req("GET", "/v1/models")
        .header("authorization", format!("Basic {KEY}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        send(&app.state, request).await.status(),
        StatusCode::UNAUTHORIZED
    );
}

/// L7: `limits.max_concurrent_parses` applies at runtime, up and down.
#[tokio::test]
async fn parse_limit_follows_the_flag() {
    let app = app();
    let task = manthan_gateway::body::watch_parse_limit(&app.state);
    let permits = || app.state.parses.available_permits();
    assert_eq!(permits(), 4);
    for (value, expected) in [(1, 1), (6, 6), (2, 2)] {
        app.flags.set("limits.max_concurrent_parses", json!(value));
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        while permits() != expected && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(permits(), expected, "after setting {value}");
    }
    app.state.shutdown.cancel();
    task.await.unwrap();
}

fn readiness_model(
    name: &str,
    backend: manthan_protocol::manthan::admin::BackendKind,
    url: Option<&str>,
    now: manthan_protocol::time::UnixMillis,
) -> manthan_db::NewModel {
    manthan_db::NewModel {
        id: uuid::Uuid::now_v7(),
        name: name.to_owned(),
        display_name: name.to_owned(),
        source: manthan_db::ModelSource::Admin,
        backend,
        capabilities: vec!["chat".to_owned()],
        path: None,
        sha256: None,
        mmproj_path: None,
        mmproj_sha256: None,
        url: url.map(str::to_owned),
        settings: manthan_db::ModelSettings::default(),
        ctx_size: 8192,
        max_context: 4096,
        max_output_tokens: 1024,
        load_mode: manthan_protocol::manthan::admin::LoadMode::OnDemand,
        idle_unload_ms: 600_000,
        memory_estimate_mb: 1,
        allowed_plans: vec!["*".to_owned()],
        enabled: true,
        owned_by: "manthan".to_owned(),
        created_at: now,
    }
}

/// A model that only registered workers serve does not make the server not ready; a local model
/// whose file is missing still does.
#[tokio::test]
async fn worker_served_model_keeps_server_ready() {
    use manthan_protocol::manthan::admin::BackendKind;
    use manthan_protocol::time::Clock as _;
    let app = app();
    let models = app.state.repos.models.clone();
    let now = app.clock.now();
    for model in models.list(false).await.unwrap() {
        models.soft_delete(model.id, now).await.unwrap();
    }
    models
        .create(readiness_model("local", BackendKind::Mock, None, now))
        .await
        .unwrap();
    models
        .create(readiness_model(
            "on-workers",
            BackendKind::OpenaiCompat,
            None,
            now,
        ))
        .await
        .unwrap();
    assert!(manthan_gateway::health::models_ready(&app.state).await);
    models
        .create(readiness_model(
            "missing",
            BackendKind::LlamaServer,
            None,
            now,
        ))
        .await
        .unwrap();
    assert!(!manthan_gateway::health::models_ready(&app.state).await);
}
