//! `GET /public/info` and `GET /` with the front page (flag `features.front_page`).

use std::collections::BTreeSet;
use std::sync::Arc;

use http::StatusCode;
use manthan_gateway::edge::{JSON_CSP, SPA_CSP};
use manthan_gateway::testing::MODEL;
use serde_json::{Value, json};

use crate::common::*;

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

/// Exactly these fields, nothing else: no secrets, user data or internal hosts.
#[tokio::test]
async fn public_info_has_exactly_the_documented_fields() {
    let app = app();
    app.flags.set(
        "ui.brand.description",
        json!("Private models for the research group."),
    );
    let response = send(&app.state, get("/public/info", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-security-policy"], JSON_CSP);
    let body = json(response).await;
    let expected: BTreeSet<String> = [
        "object",
        "description",
        "signup_mode",
        "waitlist_enabled",
        "base_url",
        "docs_enabled",
        "show_powered_by",
        "models",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(keys(&body), expected, "{body}");
    assert_eq!(body["object"], "public_info");
    assert_eq!(
        body["description"],
        "Private models for the research group."
    );
    assert_eq!(body["signup_mode"], "invite_only");
    assert_eq!(body["waitlist_enabled"], true);
    assert_eq!(body["base_url"], "https://manthan.test/v1");
    assert_eq!(body["docs_enabled"], true);
    assert_eq!(body["show_powered_by"], true);
    let models = body["models"].as_array().unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["id"], MODEL);
    let model_keys: BTreeSet<String> = ["id", "capabilities", "state"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(keys(&models[0]), model_keys);
    // Nothing from the config's internals (bind address, paths, database) shows up.
    let text = body.to_string();
    for internal in [
        "127.0.0.1",
        "0.0.0.0",
        "sqlite",
        "postgres",
        ".gguf",
        "models_dir",
    ] {
        assert!(!text.contains(internal), "{internal} in {text}");
    }
}

/// No sign-in needed, and a bearer changes nothing.
#[tokio::test]
async fn public_info_is_the_same_for_everyone() {
    let app = app();
    let anonymous = json(send(&app.state, get("/public/info", None)).await).await;
    let admin = json(send(&app.state, get("/public/info", Some(ADMIN))).await).await;
    assert_eq!(anonymous, admin);
}

#[tokio::test]
async fn public_info_follows_the_sign_up_mode() {
    let app = app();
    for (mode, waitlist_flag, waitlist) in [
        ("invite_only", true, true),
        ("invite_only", false, false),
        ("approval", false, true),
        ("open", true, false),
        ("closed", true, true),
        ("closed", false, false),
    ] {
        app.flags.set("auth.signup.mode", json!(mode));
        app.flags.set("auth.waitlist.enabled", json!(waitlist_flag));
        let body = json(send(&app.state, get("/public/info", None)).await).await;
        assert_eq!(body["signup_mode"], mode);
        assert_eq!(body["waitlist_enabled"], waitlist, "{mode} {waitlist_flag}");
    }
}

/// `ui.front_page.show_models` off: no model names at all.
#[tokio::test]
async fn public_info_without_models() {
    let app = app();
    app.flags.set("ui.front_page.show_models", json!(false));
    let body = json(send(&app.state, get("/public/info", None)).await).await;
    assert!(body.get("models").is_none(), "{body}");
    assert!(!body.to_string().contains(MODEL));
}

#[tokio::test]
async fn public_info_flags_off() {
    let app = app();
    app.flags.set("features.docs", json!(false));
    app.flags.set("ui.front_page.show_powered_by", json!(false));
    let body = json(send(&app.state, get("/public/info", None)).await).await;
    assert_eq!(body["docs_enabled"], false);
    assert_eq!(body["show_powered_by"], false);
    assert_eq!(body["description"], "");

    app.flags.set("features.front_page", json!(false));
    let response = send(&app.state, get("/public/info", None)).await;
    assert_eq!(
        error(response).await,
        (StatusCode::NOT_FOUND, "not_found".into())
    );
}

/// The sign-up plan is missing: the page still gets its data, without models.
#[tokio::test]
async fn public_info_without_the_sign_up_plan() {
    let app = app();
    app.flags.set("plans.open_signup", json!("no-such-plan"));
    let body = json(send(&app.state, get("/public/info", None)).await).await;
    assert_eq!(body["models"], json!([]));
}

/// Throttled per client IP: past the limit, 429 `too_many_attempts` with `Retry-After`.
#[tokio::test]
async fn public_info_is_rate_limited() {
    let mut app = app();
    app.state.attempts = Arc::new(manthan_auth::MemoryAttemptLimiter::new(
        app.state.clock.clone(),
    ));
    for _ in 0..manthan_gateway::public::PER_IP {
        let response = send(&app.state, get("/public/info", None)).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let response = send(&app.state, get("/public/info", None)).await;
    assert!(response.headers().contains_key("retry-after"));
    assert_eq!(
        error(response).await,
        (StatusCode::TOO_MANY_REQUESTS, "too_many_attempts".into())
    );
}

/// `GET /` is the SPA's index (the front page) with the SPA CSP while the flag is on, and the
/// old redirect while it is off.
#[tokio::test]
async fn root_serves_the_front_page_while_the_flag_is_on() {
    let app = app();
    let response = send(&app.state, get("/", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-security-policy"], SPA_CSP);
    assert_eq!(response.headers()["cache-control"], "no-cache");
    let html = text(response).await;
    assert!(
        html.contains("<meta name=\"manthan-base\" content=\"/ui\">"),
        "{html}"
    );
    assert!(!html.contains("<script>"), "no inline script: {html}");

    app.flags.set("features.front_page", json!(false));
    let response = send(&app.state, get("/", None)).await;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()["location"], "/ui/");
}

/// Off by default; on, the overall state and one state per model, cacheable, nothing more.
#[tokio::test]
async fn public_status_is_off_by_default_and_small_when_on() {
    let app = app();
    let off = send(&app.state, get("/public/status", None)).await;
    let status = off.status();
    let body = json(off).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["param"], "ops.status_page.enabled");

    app.flags.set("ops.status_page.enabled", json!(true));
    let response = send(&app.state, get("/public/status", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "public, max-age=15");
    let body = json(response).await;
    let expected: BTreeSet<String> = ["object", "state", "models", "updated_at"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(keys(&body), expected, "{body}");
    assert_eq!(body["object"], "status");
    assert!(
        ["operational", "degraded", "down"].contains(&body["state"].as_str().unwrap()),
        "{body}"
    );
    let models = body["models"].as_array().unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["name"], MODEL);
    let model_keys: BTreeSet<String> = ["name", "state"].into_iter().map(str::to_owned).collect();
    assert_eq!(keys(&models[0]), model_keys);
    assert!(body["updated_at"].as_i64().is_some());
}

/// The operator's note is shown; maintenance wins the overall state and, without a note, brings
/// its own message.
#[tokio::test]
async fn public_status_shows_maintenance_and_the_operators_note() {
    let app = app();
    app.flags.set("ops.status_page.enabled", json!(true));
    app.flags.set("ops.maintenance.enabled", json!(true));
    app.flags
        .set("ops.maintenance.message", json!("Back at noon."));
    let body = json(send(&app.state, get("/public/status", None)).await).await;
    assert_eq!(body["state"], "maintenance");
    assert_eq!(body["message"], "Back at noon.");
    app.flags.set(
        "ops.status_page.message",
        json!("Slow answers since 10:00."),
    );
    let body = json(send(&app.state, get("/public/status", None)).await).await;
    assert_eq!(body["message"], "Slow answers since 10:00.");
}

/// The database is down: the page says so without saying why.
#[tokio::test]
async fn public_status_is_down_without_details_when_the_database_fails() {
    let mut app = app();
    app.flags.set("ops.status_page.enabled", json!(true));
    app.state.repos.health = Arc::new(FailingHealth);
    let text = text(send(&app.state, get("/public/status", None)).await).await;
    let body: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body["state"], "down");
    assert!(
        !text.contains("database") && !text.contains("sqlite"),
        "{text}"
    );
}

/// Throttled per client IP like `/public/info`, with its own counter.
#[tokio::test]
async fn public_status_is_rate_limited() {
    let mut app = app();
    app.flags.set("ops.status_page.enabled", json!(true));
    app.state.attempts = Arc::new(manthan_auth::MemoryAttemptLimiter::new(
        app.state.clock.clone(),
    ));
    for _ in 0..manthan_gateway::public::PER_IP {
        let response = send(&app.state, get("/public/status", None)).await;
        assert_eq!(response.status(), StatusCode::OK);
    }
    let response = send(&app.state, get("/public/status", None)).await;
    assert_eq!(
        error(response).await,
        (StatusCode::TOO_MANY_REQUESTS, "too_many_attempts".into())
    );
    let info = send(&app.state, get("/public/info", None)).await;
    assert_eq!(info.status(), StatusCode::OK);
}

struct FailingHealth;

#[async_trait::async_trait]
impl manthan_db::HealthRepo for FailingHealth {
    async fn ping(&self) -> Result<(), manthan_db::RepoError> {
        Err(manthan_db::RepoError::Database(
            "sqlite: database is locked".to_owned(),
        ))
    }
}
