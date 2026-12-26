//! The embedded SPA, the `/` redirect and `/openapi.json`. The front page at `/` is in `public.rs`.

use std::collections::BTreeSet;

use http::StatusCode;
use manthan_gateway::edge::{JSON_CSP, SPA_CSP};
use manthan_gateway::openapi::{ENDPOINTS, UI_BASE};
use serde_json::json;

use crate::common::*;

/// T-UI-01: the SPA CSP, exactly, on the index, a deep SPA route and a bundle file.
#[tokio::test]
async fn spa_csp_header_exact() {
    let app = app();
    for path in [
        "/ui/",
        "/ui/admin/users",
        "/ui/index.html",
        "/ui/favicon.svg",
    ] {
        let response = send(&app.state, get(path, None)).await;
        let status = response.status();
        let csp = response.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(csp, SPA_CSP, "{path} ({status})");
        assert!(!csp.contains("unsafe-inline") && !csp.contains("unsafe-eval"));
    }
    let index = send(&app.state, get("/ui/", None)).await;
    assert_eq!(index.status(), StatusCode::OK);
    assert_eq!(index.headers()["content-type"], "text/html; charset=utf-8");
    assert_eq!(index.headers()["cache-control"], "no-cache");
    let html = text(index).await;
    assert!(
        html.contains("<meta name=\"manthan-base\" content=\"/ui\">"),
        "{html}"
    );
    assert!(!html.contains("<script>"), "no inline script: {html}");
}

/// T-UI-01 with a captcha configured: the widget origin (from `auth.turnstile.script_origin`)
/// may load its script and frame, nothing else changes, and `/auth/config` names the script.
/// JSON responses keep their CSP.
#[tokio::test]
async fn spa_csp_header_exact_with_captcha() {
    let mut app = app();
    let mut config = (*app.state.config).clone();
    config.auth.turnstile.site_key = "0xSITEKEY".to_owned();
    config.auth.turnstile.secret = Some(manthan_config::Secret::new("s".to_owned()));
    config.auth.turnstile.script_origin = "https://captcha.example".to_owned();
    app.state.config = std::sync::Arc::new(config);
    with_public_url(&mut app.state, "https://manthan.test");
    let expected = "default-src 'self'; script-src 'self' https://captcha.example; \
                    style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; \
                    frame-src https://captcha.example; object-src 'none'; base-uri 'none'; \
                    form-action 'self'; frame-ancestors 'none'";
    for path in ["/ui/", "/ui/login"] {
        let response = send(&app.state, get(path, None)).await;
        let csp = response.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(csp, expected, "{path}");
        assert!(!csp.contains("unsafe-inline") && !csp.contains("unsafe-eval"));
    }
    let response = send(&app.state, get("/auth/config", None)).await;
    assert_eq!(response.headers()["content-security-policy"], JSON_CSP);
    let body = json(response).await;
    assert_eq!(body["captcha"]["site_key"], "0xSITEKEY");
    let script = body["captcha"]["script_url"].as_str().unwrap();
    assert!(script.starts_with("https://captcha.example/"), "{script}");

    // Without a captcha the CSP is exactly api.md's and `/auth/config` names no script.
    let plain = crate::common::app();
    let response = send(&plain.state, get("/ui/", None)).await;
    assert_eq!(response.headers()["content-security-policy"], SPA_CSP);
    let body = json(send(&plain.state, get("/auth/config", None)).await).await;
    assert_eq!(body["captcha"]["site_key"], serde_json::Value::Null);
    assert_eq!(body["captcha"]["script_url"], serde_json::Value::Null);
}

/// T-UI-02: both framing headers on SPA and JSON responses.
#[tokio::test]
async fn spa_and_api_forbid_framing() {
    let app = app();
    for (path, csp) in [
        ("/ui/", SPA_CSP),
        ("/healthz", JSON_CSP),
        ("/v1/models", JSON_CSP),
    ] {
        let response = send(&app.state, get(path, None)).await;
        let h = response.headers();
        assert_eq!(h["x-frame-options"], "DENY", "{path}");
        assert_eq!(h["content-security-policy"], csp, "{path}");
        assert!(csp.contains("frame-ancestors 'none'"));
    }
}

#[tokio::test]
async fn root_redirects_to_the_ui_while_the_flag_is_on() {
    let app = app();
    // Without the front page (tests/gateway/public.rs covers it with the flag on).
    app.flags.set("features.front_page", json!(false));
    let response = send(&app.state, get("/", None)).await;
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(response.headers()["location"], "/ui/");
    let bare = send(&app.state, get("/ui", None)).await;
    assert_eq!(bare.headers()["location"], "/ui/");

    app.flags.set("features.admin_ui", json!(false));
    for path in ["/", "/ui", "/ui/", "/ui/login"] {
        let response = send(&app.state, get(path, None)).await;
        assert_eq!(
            error(response).await,
            (StatusCode::NOT_FOUND, "not_found".into()),
            "{path}"
        );
    }
    // The JSON API does not depend on the flag.
    assert_eq!(
        send(&app.state, get("/healthz", None)).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_missing_bundle_file_is_404_not_the_index() {
    let app = app();
    let response = send(&app.state, get("/ui/assets/missing-0000.js", None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// T-EXPO-03: anonymous → 401; with the override on → 200 without restart.
#[tokio::test]
async fn openapi_requires_jwt_unless_flag_on() {
    let app = app();
    let anonymous = send(&app.state, get("/openapi.json", None)).await;
    assert_eq!(
        error(anonymous).await,
        (StatusCode::UNAUTHORIZED, "missing_credentials".into())
    );
    let key = send(&app.state, get("/openapi.json", Some(KEY))).await;
    assert_eq!(key.status(), StatusCode::FORBIDDEN);
    let member = send(&app.state, get("/openapi.json", Some(MEMBER))).await;
    assert_eq!(member.status(), StatusCode::OK);

    app.flags.set("api.openapi.public", json!(true));
    let public = send(&app.state, get("/openapi.json", None)).await;
    assert_eq!(public.status(), StatusCode::OK);
    let doc = json(public).await;
    assert!(doc["openapi"].as_str().unwrap().starts_with("3.1"));
}

/// The (method, path) pairs of api.md's endpoint tables: the index and the admin
/// table.
fn spec_endpoints() -> BTreeSet<(String, String)> {
    let spec = include_str!("../../../../docs/specs/api.md");
    let mut out = BTreeSet::new();
    for line in spec.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        // ["", "#", "METHOD", "`path`", …]
        if cells.len() < 5 || cells[1].parse::<u32>().is_err() {
            continue;
        }
        let method = cells[2];
        if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&method) {
            continue;
        }
        let path = cells[3]
            .trim_matches('`')
            .replace("{ui.base_path}/*", "{ui.base_path}/{path}");
        out.insert((method.to_owned(), path));
    }
    out
}

/// api.md: "a CI test diffs the route list".
#[tokio::test]
async fn openapi_routes_equal_the_api_spec() {
    let spec = spec_endpoints();
    assert_eq!(spec.len(), 205, "api.md lists 205 endpoints");
    let table: BTreeSet<_> = ENDPOINTS
        .iter()
        .map(|(m, p, ..)| ((*m).to_owned(), (*p).to_owned()))
        .collect();
    pretty_assertions::assert_eq!(table, spec);

    let app = app();
    let doc = json(send(&app.state, get("/openapi.json", Some(ADMIN))).await).await;
    let mut served = BTreeSet::new();
    for (path, item) in doc["paths"].as_object().unwrap() {
        for method in item.as_object().unwrap().keys() {
            let path = path.replacen("/ui/", &format!("{UI_BASE}/"), 1);
            served.insert((method.to_ascii_uppercase(), path));
        }
    }
    pretty_assertions::assert_eq!(served, spec);
}

/// Every documented endpoint is routed: the request reaches a route template (the metrics label
/// is never `other`, which the fallback gets) and the method is not 405.
#[tokio::test]
async fn every_documented_endpoint_is_routed() {
    let app = app();
    for (method, template, ..) in ENDPOINTS {
        if template.starts_with(UI_BASE) || *template == "/" {
            continue; // the SPA routes are built from ui.base_path; tested above
        }
        let path = template
            .split('/')
            .map(|s| if s.starts_with('{') { "x_1" } else { s })
            .collect::<Vec<_>>()
            .join("/");
        let request = json_req(method, &path, Some(ADMIN), &json!({}));
        let status = send(&app.state, request).await.status();
        assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        let metrics = app.state.metrics.render();
        assert!(
            !metrics.contains("route=\"other\""),
            "{method} {path} hit the fallback"
        );
    }
}

/// The /v1 and auth operations carry component schemas for their bodies, and every
/// `$ref` in the document resolves to a schema in `components`.
#[tokio::test]
async fn openapi_bodies_are_component_schemas() {
    let app = app();
    let doc = json(send(&app.state, get("/openapi.json", Some(ADMIN))).await).await;
    let schemas = doc["components"]["schemas"].as_object().unwrap();
    let op = |path: &str, verb: &str| doc["paths"][path][verb].clone();
    let request_ref = |path: &str, verb: &str| {
        op(path, verb)["requestBody"]["content"]["application/json"]["schema"]["$ref"]
            .as_str()
            .map(str::to_owned)
    };
    for (path, schema) in [
        ("/v1/chat/completions", "ChatCompletionRequest"),
        ("/v1/completions", "CompletionRequest"),
        ("/v1/embeddings", "EmbeddingRequest"),
        ("/v1/me/api-keys", "CreateApiKeyRequest"),
        ("/auth/signup", "SignupRequest"),
        ("/auth/login", "LoginRequest"),
        ("/auth/device/token", "DeviceTokenRequest"),
        ("/admin/users", "CreateUserRequest"),
    ] {
        let want = format!("#/components/schemas/{schema}");
        assert_eq!(
            request_ref(path, "post").as_deref(),
            Some(want.as_str()),
            "{path}"
        );
    }
    let chat = op("/v1/chat/completions", "post");
    assert_eq!(
        chat["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ChatCompletion"
    );
    assert_eq!(
        chat["responses"]["200"]["content"]["text/event-stream"]["schema"]["$ref"],
        "#/components/schemas/ChatCompletionChunk"
    );
    assert_eq!(
        op("/v1/models", "get")["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ModelList"
    );
    assert_eq!(
        op("/auth/login", "post")["responses"]["default"]["content"]["application/json"]["schema"]
            ["$ref"],
        "#/components/schemas/ErrorBody"
    );
    // Every reference resolves.
    let text = doc.to_string();
    for part in text.split("\"#/components/schemas/").skip(1) {
        let name = &part[..part.find('"').unwrap()];
        assert!(schemas.contains_key(name), "dangling $ref {name}");
    }
    assert!(schemas["ChatCompletionRequest"]["properties"]["messages"].is_object());
    assert!(
        schemas["Id_usr"]["pattern"]
            .as_str()
            .unwrap()
            .starts_with("^usr_")
    );
}

/// `GET /auth/config` has no `theme` while every `ui.theme.*` flag keeps its default, and then
/// exactly the fields that were changed, in snake_case, trimmed.
#[tokio::test]
async fn auth_config_publishes_only_the_changed_theme_fields() {
    let app = crate::common::app();
    let body = json(send(&app.state, get("/auth/config", None)).await).await;
    assert!(body.get("theme").is_none(), "{body}");

    app.flags.set("ui.theme.product_name", json!("  Acme AI "));
    app.flags.set("ui.theme.accent", json!("#0A7"));
    app.flags.set("ui.theme.mode", json!("dark"));
    app.flags.set("ui.theme.font", json!("plex"));
    app.flags
        .set("ui.theme.logo.light", json!("/brand/logo.svg"));
    app.flags.set("ui.theme.dark.plate_fg", json!("#FAFAFA"));
    // A value that slipped past the checks (here: set straight into the fake) is never published.
    app.flags.set("ui.theme.light.bg", json!("red"));
    let body = json(send(&app.state, get("/auth/config", None)).await).await;
    assert_eq!(
        body["theme"],
        json!({
            "product_name": "Acme AI",
            "accent": "#0A7",
            "mode": "dark",
            "logo": {"light": "/brand/logo.svg"},
            "dark": {"plate_fg": "#FAFAFA"},
        }),
    );
}

/// A saved light or dark choice (the `manthan_theme` cookie) is on the console page and the
/// front page before the app runs; anything else is ignored. The page varies by cookie.
#[tokio::test]
async fn the_console_page_gets_the_saved_theme_from_its_cookie() {
    let app = app();
    app.flags.set("features.front_page", json!(true));
    for path in [
        "/",
        "/ui/",
        "/ui/login",
        "/ui/index.html",
        "/ui/admin/users",
    ] {
        let request = req("GET", path)
            .header("cookie", "a=b; manthan_theme=dark")
            .body(axum::body::Body::empty())
            .unwrap();
        let response = send(&app.state, request).await;
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()["vary"], "cookie", "{path}");
        let html = text(response).await;
        assert!(
            html.contains(r#"<html data-theme="dark" "#),
            "{path}: {html}"
        );
        assert_eq!(html.matches("data-theme").count(), 1, "{path}");
    }
    let request = req("GET", "/ui/")
        .header("cookie", "manthan_theme=light")
        .body(axum::body::Body::empty())
        .unwrap();
    let html = text(send(&app.state, request).await).await;
    assert!(html.contains(r#"<html data-theme="light" "#), "{html}");
    for bad in [
        "manthan_theme=system",
        "manthan_theme=\"><script>",
        "manthan_theme=dark<",
        "manthan_chat_theme=dark",
    ] {
        let request = req("GET", "/ui/")
            .header("cookie", bad)
            .body(axum::body::Body::empty())
            .unwrap();
        let html = text(send(&app.state, request).await).await;
        assert!(!html.contains("data-theme"), "{bad}: {html}");
    }
    let html = text(send(&app.state, get("/ui/", None)).await).await;
    assert!(!html.contains("data-theme"), "{html}");
}
