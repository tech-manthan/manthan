//! The device authorization flow (RFC 8628) for the CLI.

use std::time::Duration;

use manthan_e2e::{Resp, Server, fill_path, operations, read};
use manthan_protocol::manthan::Role;
use reqwest::Method;
use serde_json::{Value, json};

/// Short polling interval so the test does not wait 5 s per poll.
const FAST: &str = "\n[flags.auth.device_flow]\npoll_interval = \"1s\"\n";

async fn code(server: &Server) -> Value {
    // RFC clients send forms.
    let response = server
        .http
        .post(format!("{}/auth/device/code", server.base))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("client_id=manthan-cli&scope=")
        .send()
        .await
        .unwrap();
    let r = read(response).await;
    assert_eq!(r.status, 200, "{}", r.text);
    r.body
}

async fn token(server: &Server, device_code: &str) -> Resp {
    server
        .post(
            "/auth/device/token",
            "",
            json!({"grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                   "device_code": device_code, "client_id": "manthan-cli"}),
        )
        .await
}

/// Approve in the browser, get tokens on the device; the device code is used once.
/// Threat: T-DEV-03, T-SESS-06.
#[tokio::test]
async fn device_flow_end_to_end() {
    let server = Server::start(FAST).await;
    server.user("cli@example.test", Role::Member).await;
    let browser = server.login("cli@example.test").await;

    let started = code(&server).await;
    let device_code = started["device_code"].as_str().unwrap().to_owned();
    let user_code = started["user_code"].as_str().unwrap().to_owned();
    assert_eq!(user_code.len(), 9, "{user_code}");
    let public_url = server
        .running
        .state
        .public_url
        .as_str()
        .trim_end_matches('/')
        .to_owned();
    let uri = started["verification_uri"].as_str().unwrap();
    assert!(
        uri.starts_with(&public_url) && uri.ends_with("/device"),
        "{uri}"
    );
    assert!(started["interval"].as_u64().unwrap() >= 1);

    let r = token(&server, &device_code).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (400, "authorization_pending"),
        "{}",
        r.text
    );

    let r = server
        .post(
            "/auth/device/approve",
            &browser,
            json!({"user_code": user_code, "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["status"], "approved");
    let r = server
        .post(
            "/auth/device/approve",
            &browser,
            json!({"user_code": user_code, "decision": "approve"}),
        )
        .await;
    assert_ne!(r.status, 200, "decided once: {}", r.text);

    tokio::time::sleep(Duration::from_millis(1100)).await;
    let r = token(&server, &device_code).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let access = r.body["access_token"].as_str().unwrap().to_owned();
    assert!(r.body["refresh_token"].is_string());
    let me = server.get("/v1/me", &access).await;
    assert_eq!(me.status, 200, "{}", me.text);
    assert_eq!(me.body["email"], "cli@example.test");
    assert_eq!(server.chat(&access, "hi").await.status, 200);

    // Issued once.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let r = token(&server, &device_code).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (400, "invalid_grant"),
        "{}",
        r.text
    );

    // A device session cannot mint long-lived credentials.
    let r = server
        .post("/v1/me/api-keys", &access, json!({"name": "x"}))
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (403, "device_session_not_allowed"),
        "{}",
        r.text
    );
    server.stop().await;
}

/// Threat: T-DEV-01. `device_approve_page_shows_request_details`: the lookup (case-insensitive,
/// dash optional) shows client, status, IP and times; an unknown code is 400 `invalid_user_code`.
#[tokio::test]
async fn device_approve_page_shows_request_details() {
    let server = Server::start(FAST).await;
    server.user("look@example.test", Role::Member).await;
    let browser = server.login("look@example.test").await;
    let started = code(&server).await;
    let user_code = started["user_code"].as_str().unwrap().to_owned();
    // Lookup: case-insensitive, dash optional.
    let typed = user_code.replace('-', "").to_lowercase();
    let r = server
        .get(&format!("/auth/device/lookup?user_code={typed}"), &browser)
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert_eq!(r.body["client_id"], "manthan-cli");
    assert_eq!(r.body["status"], "pending");
    for field in ["ip", "created_at", "expires_at"] {
        assert!(!r.body[field].is_null(), "{field}: {}", r.text);
    }
    let r = server
        .get("/auth/device/lookup?user_code=BBBB-BBBB", &browser)
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (400, "invalid_user_code"),
        "{}",
        r.text
    );

    server.stop().await;
}

/// Denied requests and unknown clients use the RFC error format.
#[tokio::test]
async fn device_flow_denied_and_unknown_client() {
    let server = Server::start(FAST).await;
    server.user("deny@example.test", Role::Member).await;
    let browser = server.login("deny@example.test").await;
    let started = code(&server).await;
    let r = server
        .post(
            "/auth/device/approve",
            &browser,
            json!({"user_code": started["user_code"], "decision": "deny"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let r = token(&server, started["device_code"].as_str().unwrap()).await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (400, "access_denied"),
        "{}",
        r.text
    );

    let r = server
        .post(
            "/auth/device/code",
            "",
            json!({"client_id": "not-registered"}),
        )
        .await;
    assert_eq!(
        (r.status, r.code().as_str()),
        (401, "invalid_client"),
        "{}",
        r.text
    );
    server.stop().await;
}

/// Threat: T-DEV-01 (R4-2). `device_session_rejected_on_admin_routes`: an admin's device session
/// gets 403 `device_session_not_allowed` on every `/admin/*` route; with
/// `auth.device_flow.allow_admin` on, it may read them.
#[tokio::test]
async fn device_session_rejected_on_admin_routes() {
    let server = Server::start(FAST).await;
    let (_, admin) = server.admin().await;
    let openapi = server.get("/openapi.json", &admin).await;
    let routes = operations(&openapi.body, "/admin");
    assert!(routes.len() > 40, "{}", routes.len());

    let started = code(&server).await;
    let r = server
        .post(
            "/auth/device/approve",
            &admin,
            json!({"user_code": started["user_code"], "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let r = token(&server, started["device_code"].as_str().unwrap()).await;
    assert_eq!(r.status, 200, "{}", r.text);
    let device = r.body["access_token"].as_str().unwrap().to_owned();

    for (method, path) in &routes {
        let body = (*method != Method::GET && *method != Method::DELETE).then(|| json!({}));
        let r = server
            .call(method.clone(), &fill_path(path), &device, body)
            .await;
        assert_eq!(
            (r.status, r.code().as_str()),
            (403, "device_session_not_allowed"),
            "{method} {path}: {}",
            r.text
        );
    }
    server
        .set_flag(&admin, "auth.device_flow.allow_admin", json!(true))
        .await;
    for path in ["/admin/users", "/admin/stats", "/admin/flags"] {
        let r = server.get(path, &device).await;
        assert_eq!(r.status, 200, "{path}: {}", r.text);
    }
    server.stop().await;
}
