//! `/admin/*`: admin gate, model registry safety (SSRF, T-SIDE-05) and flag writes.

use http::StatusCode;
use serde_json::{Value, json};

use crate::common::*;

fn model(extra: &Value) -> Value {
    let mut body = json!({
        "name": "added", "backend": "mock", "capabilities": ["chat"],
        "ctx_size": 4096, "max_output_tokens": 512
    });
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    body
}

async fn create(
    app: &manthan_gateway::testing::TestApp,
    body: &Value,
) -> http::Response<axum::body::Body> {
    send(
        &app.state,
        json_req("POST", "/admin/models", Some(ADMIN), body),
    )
    .await
}

#[tokio::test]
async fn admin_routes_need_an_admin() {
    let app = app();
    let response = send(&app.state, get("/admin/users", Some(MEMBER))).await;
    assert_eq!(error(response).await.0, StatusCode::FORBIDDEN);
    let response = send(&app.state, get("/admin/users", Some(KEY))).await;
    assert_eq!(error(response).await.0, StatusCode::FORBIDDEN);
    let response = send(&app.state, get("/admin/plans", Some(ADMIN))).await;
    assert_eq!(response.status(), StatusCode::OK);
}

/// Reserved `llama-server` flags in `extra_args` are refused.
#[tokio::test]
async fn admin_model_extra_args_rejected() {
    let app = app();
    for key in ["extra_args", "api_key_env"] {
        let body = model(&json!({"settings": {key: ["--rpc", "x"]}}));
        let response = create(&app, &body).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = json(response).await;
        assert_eq!(body["error"]["code"], "invalid_body");
        assert_eq!(body["error"]["param"], format!("settings.{key}"));
    }
}

/// T-SSRF-01.
#[tokio::test]
async fn admin_create_openai_compat_model_rejected() {
    let app = app();
    let body = model(&json!({"backend": "openai_compat", "url": "http://169.254.169.254/"}));
    let response = create(&app, &body).await;
    let body = json(response).await;
    assert_eq!(body["error"]["code"], "invalid_body");
    assert_eq!(body["error"]["param"], "backend");
}

/// T-SSRF-01.
#[tokio::test]
async fn admin_patch_cannot_change_model_url() {
    let app = app();
    let response = create(&app, &model(&json!({}))).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let id = json(response).await["id"].as_str().unwrap().to_owned();
    let patch = json!({"settings": {"url": "http://127.0.0.1:1/"}});
    let response = send(
        &app.state,
        json_req("PATCH", &format!("/admin/models/{id}"), Some(ADMIN), &patch),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::BAD_REQUEST, "invalid_body".to_owned())
    );
    let response = send(&app.state, get(&format!("/admin/models/{id}"), Some(ADMIN))).await;
    assert!(json(response).await["url"].is_null());
}

/// T-SIDE-05.
#[tokio::test]
async fn admin_model_path_traversal_rejected() {
    let app = app();
    for path in [
        "../etc/passwd",
        "/etc/passwd",
        "a/../../b.gguf",
        "a\\b.gguf",
        "%2e%2e/x.gguf",
    ] {
        let body = model(&json!({"backend": "llama_server", "path": path}));
        let response = create(&app, &body).await;
        assert_eq!(
            error(response).await,
            (StatusCode::BAD_REQUEST, "invalid_model_path".to_owned()),
            "{path}"
        );
    }
}

/// T-INFO-02.
#[tokio::test]
async fn invalid_model_path_error_has_no_absolute_path() {
    let app = app();
    let body = model(&json!({"backend": "llama_server", "path": "/Users/someone/models/x.gguf"}));
    let text = text(create(&app, &body).await).await;
    assert!(!text.contains("/Users"), "{text}");
    let dir = app.state.config.backends.models_dir.display().to_string();
    assert!(!dir.starts_with('/') || !text.contains(&dir), "{text}");
}

/// The admin of [`app`] as a stored user, so writes that record `updated_by` find it.
async fn admin_app() -> manthan_gateway::testing::TestApp {
    use manthan_auth::testing::{session, user};
    use manthan_protocol::time::Clock as _;
    let app = app();
    let plan = app.state.repos.plans.list().await.unwrap().remove(0);
    let mut admin = user(manthan_protocol::manthan::Role::Admin);
    admin.email_verified = true;
    let now = app.clock.now();
    let new = manthan_db::NewUser {
        id: admin.id,
        email: admin.email.clone(),
        email_normalized: admin.email.to_lowercase(),
        display_name: "Admin".to_owned(),
        role: admin.role,
        plan_id: plan.id,
        signup_source: manthan_protocol::manthan::SignupSource::Admin,
        invited_by: None,
        email_verified_at: Some(now),
        created_at: now,
    };
    app.state.repos.users.create(new, None, None).await.unwrap();
    app.auth.insert(ADMIN, session(admin, now));
    app
}

#[tokio::test]
async fn model_flags_become_overrides_and_are_audited() {
    let app = admin_app().await;
    let id = json(create(&app, &model(&json!({}))).await).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let patch = json!({"enabled": false});
    let response = send(
        &app.state,
        json_req("PATCH", &format!("/admin/models/{id}"), Some(ADMIN), &patch),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        text(response).await
    );
    let actions: Vec<String> = app
        .audit
        .events()
        .iter()
        .map(|e| e.action.to_owned())
        .collect();
    for action in ["model.create", "flag.override.set", "model.update"] {
        assert!(actions.iter().any(|a| a == action), "{actions:?}");
    }
}

#[tokio::test]
async fn file_rules_are_read_only_and_bad_rule_ids_are_404() {
    let app = app();
    let uri = |id: &str| format!("/admin/flags/features.vision/rules/{id}");
    let response = send(
        &app.state,
        json_req(
            "PATCH",
            &uri("rul_file_99"),
            Some(ADMIN),
            &json!({"enabled": false}),
        ),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::CONFLICT, "read_only_resource".to_owned())
    );
    let response = send(
        &app.state,
        json_req(
            "PATCH",
            &uri("nonsense"),
            Some(ADMIN),
            &json!({"enabled": false}),
        ),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::NOT_FOUND, "not_found".to_owned())
    );
    let response = send(&app.state, get("/admin/flags/no.such.flag", Some(ADMIN))).await;
    assert_eq!(
        error(response).await,
        (StatusCode::NOT_FOUND, "flag_not_found".to_owned())
    );
}

/// Row 35 (b).
#[tokio::test]
async fn plan_flags_must_name_an_existing_plan() {
    let app = app();
    let body = json!({"value": "no-such-plan"});
    let response = send(
        &app.state,
        json_req(
            "PUT",
            "/admin/flags/plans.invited/override",
            Some(ADMIN),
            &body,
        ),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::BAD_REQUEST, "invalid_flag_value".to_owned())
    );
}

/// L8: extreme or inverted ranges are a 400, never an overflow.
#[tokio::test]
async fn usage_ranges_are_checked() {
    let app = app();
    for query in [
        "from=-9223372036854775808",
        "to=9223372036854775807",
        "to=-9223372036854775808",
        "from=100&to=10",
        "from=0&to=99999999",
    ] {
        let response = send(
            &app.state,
            get(&format!("/admin/usage?{query}"), Some(ADMIN)),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
    }
    let ok = send(&app.state, get("/admin/usage?from=0&to=86400", Some(ADMIN))).await;
    assert_eq!(ok.status(), StatusCode::OK);
}

/// L9: PATCH checks `ctx_size` and `max_output_tokens` as create does; create checks the
/// `mmproj_sha256` format.
#[tokio::test]
async fn admin_model_sizes_and_hashes_are_checked_on_patch_and_create() {
    let app = app();
    let bad_hash = model(&json!({"settings": {"mmproj_sha256": "not-a-hash"}}));
    let response = create(&app, &bad_hash).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        json(response).await["error"]["param"],
        "settings.mmproj_sha256"
    );

    let response = create(&app, &model(&json!({}))).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let id = json(response).await["id"].as_str().unwrap().to_owned();
    for settings in [
        json!({"ctx_size": 0}),
        json!({"max_output_tokens": 0}),
        json!({"max_output_tokens": 8192}),
        json!({"ctx_size": 256}),
    ] {
        let patch = json!({ "settings": settings });
        let response = send(
            &app.state,
            json_req("PATCH", &format!("/admin/models/{id}"), Some(ADMIN), &patch),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{patch}");
    }
    let patch = json!({"settings": {"ctx_size": 8192, "max_output_tokens": 2048}});
    let response = send(
        &app.state,
        json_req("PATCH", &format!("/admin/models/{id}"), Some(ADMIN), &patch),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
}

/// Email status and test mail are admin routes; the status never names a password.
#[tokio::test]
async fn email_status_and_test_are_admin_only() {
    let app = app();
    for (method, path) in [
        ("GET", "/admin/email/status"),
        ("POST", "/admin/email/test"),
    ] {
        let response = send(&app.state, json_req(method, path, Some(MEMBER), &json!({}))).await;
        assert_eq!(error(response).await.0, StatusCode::FORBIDDEN, "{path}");
        let response = send(&app.state, json_req(method, path, Some(KEY), &json!({}))).await;
        assert_eq!(error(response).await.0, StatusCode::FORBIDDEN, "{path}");
    }
    let status = send(&app.state, get("/admin/email/status", Some(ADMIN))).await;
    assert_eq!(status.status(), StatusCode::OK);
    let status = json(status).await;
    assert_eq!(status["mailer"], "log");
    assert!(status.get("password").is_none());
    let body = json!({"to": "ops@example.test"});
    let sent = send(
        &app.state,
        json_req("POST", "/admin/email/test", Some(ADMIN), &body),
    )
    .await;
    assert_eq!(sent.status(), StatusCode::OK);
    let sent = json(sent).await;
    assert_eq!(sent["sent"], true);
    assert_eq!(sent["to"], "ops@example.test");
    let unknown = json!({"to": "ops@example.test", "cc": "x@example.test"});
    let refused = send(
        &app.state,
        json_req("POST", "/admin/email/test", Some(ADMIN), &unknown),
    )
    .await;
    assert_eq!(error(refused).await.0, StatusCode::BAD_REQUEST);
}

/// Theme values are checked on the way in, as the web UI checks what it receives.
#[tokio::test]
async fn theme_flags_refuse_unsafe_values() {
    let app = admin_app().await;
    let put = |key: &str, value: serde_json::Value| {
        json_req(
            "PUT",
            &format!("/admin/flags/{key}/override"),
            Some(ADMIN),
            &json!({"value": value}),
        )
    };
    for (key, value) in [
        ("ui.theme.accent", json!("orange")),
        ("ui.theme.light.bg", json!("#fff;background:url(//x)")),
        (
            "ui.theme.logo.light",
            json!("https://elsewhere.example/logo.png"),
        ),
        ("ui.theme.logo.dark", json!("//elsewhere.example/logo.png")),
        ("ui.theme.logo.light", json!("data:image/gif;base64,R0lGOD")),
        ("ui.theme.product_name", json!("Acme\nAI")),
        ("ui.theme.sign_in_headline", json!("x".repeat(121))),
        ("ui.theme.mode", json!("sepia")),
    ] {
        let response = send(&app.state, put(key, value.clone())).await;
        assert_eq!(
            error(response).await,
            (StatusCode::BAD_REQUEST, "invalid_flag_value".to_owned()),
            "{key} = {value}"
        );
    }
    let logo = format!("data:image/png;base64,{}", "A".repeat(50_000));
    for (key, value) in [
        ("ui.theme.accent", json!("#FF5B1F")),
        ("ui.theme.logo.light", json!(logo)),
        ("ui.theme.product_name", json!("Acme AI")),
        ("ui.theme.dark.hl", json!("")),
    ] {
        let response = send(&app.state, put(key, value)).await;
        assert_eq!(response.status(), StatusCode::OK, "{key}");
    }
}

#[tokio::test]
async fn the_cluster_status_of_one_server_shows_this_replica() {
    let app = app();
    let response = send(&app.state, get("/admin/cluster", Some(ADMIN))).await;
    assert_eq!(response.status(), http::StatusCode::OK);
    let body = json(response).await;
    assert_eq!(body["object"], "cluster");
    assert_eq!(body["mode"], "single");
    assert_eq!(body["shared_store"], "memory");
    assert_eq!(body["shared_store_ok"], true);
    assert_eq!(body["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(body["nodes"][0]["node_id"], body["node_id"]);
    let response = send(&app.state, get("/admin/cluster", Some(MEMBER))).await;
    assert_eq!(response.status(), http::StatusCode::FORBIDDEN);
}
