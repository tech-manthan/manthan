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
