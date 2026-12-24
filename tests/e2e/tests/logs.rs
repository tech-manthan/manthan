//! No secrets or prompts in the logs or the database (exit criterion 8).
//!
//! Its own test binary: it installs a process-wide JSON log subscriber at `debug`, so the events
//! of every task and thread of the in-process server are captured.

use std::io;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use manthan_config::{LogFormat, TelemetryConfig};
use manthan_e2e::{MODEL, PASSWORD, Server, read};
use manthan_telemetry::Telemetry;
use reqwest::Method;
use serde_json::{Value, json};

const PROMPT: &str = "SENTINEL_PROMPT_7f3a";
/// Consecutive words of the mock's fixed answer (`tok0 tok1 …`): the completion sentinel.
const COMPLETION: &str = "tok2 tok3 tok4";
const NEW_PASSWORD: &str = "sentinel-horse-battery-5";

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// JSON logs at `debug`, for the whole process, installed once.
fn logs() -> &'static Captured {
    static LOGS: OnceLock<(Captured, Telemetry)> = OnceLock::new();
    &LOGS
        .get_or_init(|| {
            let out = Captured::default();
            let writer = out.clone();
            let config = TelemetryConfig {
                log_format: LogFormat::Json,
                ..TelemetryConfig::default()
            };
            let (dispatch, telemetry) =
                Telemetry::build(&config, "debug", move || writer.clone()).expect("telemetry");
            tracing::dispatcher::set_global_default(dispatch).expect("global subscriber");
            (out, telemetry)
        })
        .0
}

/// Every secret the flow handled.
#[derive(Debug, Default)]
struct Secrets {
    list: Vec<(&'static str, String)>,
}

impl Secrets {
    fn add(&mut self, what: &'static str, value: &Value) {
        let value = value.as_str().unwrap_or_else(|| panic!("{what}: {value}"));
        assert!(
            value.len() >= 8,
            "{what} is too short to search for: {value}"
        );
        self.list.push((what, value.to_owned()));
    }
    fn add_str(&mut self, what: &'static str, value: &str) {
        self.add(what, &json!(value));
    }
}

/// Sign-up with an invite, verify, login (cookie and body mode), refresh, API key create and use,
/// a chat completion with the prompt sentinel (plain and streamed), password reset, the device
/// flow and a flag change.
#[allow(clippy::too_many_lines)]
async fn flow(server: &Server, email: &str) -> Secrets {
    let mut s = Secrets::default();
    s.add_str("password", PASSWORD);
    s.add_str("new password", NEW_PASSWORD);
    let (_, admin) = server.admin().await;
    s.add_str("admin access token", &admin);

    let r = server
        .post("/admin/invites", &admin, json!({"role": "member"}))
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    s.add("invite code", &r.body["code"]);
    let r = server
        .post(
            "/auth/signup",
            "",
            json!({"email": email, "password": PASSWORD, "invite_code": r.body["code"],
                   "token_delivery": "body"}),
        )
        .await;
    // `auth.signup.hide_existing_accounts` (default): no session until the address is verified.
    assert_eq!(r.status, 202, "{}", r.text);
    let verify = server.mail_secret(email, "#token=").await;
    s.add_str("verify token", &verify);
    let r = server
        .post("/auth/verify-email", "", json!({"token": verify}))
        .await;
    assert_eq!(r.status, 200, "{}", r.text);

    // Cookie mode, then a refresh with the cookie.
    let r = server
        .post(
            "/auth/login",
            "",
            json!({"email": email, "password": PASSWORD, "token_delivery": "cookie"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let csrf = r.body["csrf_token"].as_str().unwrap().to_owned();
    s.add_str("csrf token", &csrf);
    let refresh_cookie = r.cookie("manthan_refresh").unwrap();
    s.add_str("cookie refresh token", &refresh_cookie);
    let csrf_name = if r.cookie("manthan_csrf").is_some() {
        "manthan_csrf"
    } else {
        "__Host-manthan_csrf"
    };
    let cookie = format!("manthan_refresh={refresh_cookie}; {csrf_name}={csrf}");
    let r = server
        .send(
            Method::POST,
            "/auth/refresh",
            "",
            Some(json!({})),
            &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    s.add("refreshed access token", &r.body["access_token"]);

    // Body mode.
    let body = server.login_body(email).await;
    s.add("access token", &body["access_token"]);
    s.add("refresh token", &body["refresh_token"]);
    let r = server
        .post(
            "/auth/refresh",
            "",
            json!({"refresh_token": body["refresh_token"], "token_delivery": "body"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let token = r.body["access_token"].as_str().unwrap().to_owned();
    s.add_str("rotated access token", &token);
    s.add("rotated refresh token", &r.body["refresh_token"]);

    let (key, _) = server.api_key(&token, json!({"name": "sentinel"})).await;
    s.add_str("api key", &key);
    let r = server.chat(&key, PROMPT).await;
    assert_eq!(r.status, 200, "{}", r.text);
    assert!(r.text.contains(COMPLETION), "{}", r.text);
    let r = server
        .post(
            "/v1/chat/completions",
            &key,
            json!({"model": MODEL, "stream": true, "messages": [{"role": "user", "content": PROMPT}]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);

    // Device flow.
    let response = server
        .http
        .post(format!("{}/auth/device/code", server.base))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("client_id=manthan-cli")
        .send()
        .await
        .unwrap();
    let started = read(response).await;
    assert_eq!(started.status, 200, "{}", started.text);
    s.add("device code", &started.body["device_code"]);
    let r = server
        .post(
            "/auth/device/approve",
            &token,
            json!({"user_code": started.body["user_code"], "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let r = server
        .post(
            "/auth/device/token",
            "",
            json!({"grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                   "device_code": started.body["device_code"], "client_id": "manthan-cli"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    s.add("device access token", &r.body["access_token"]);
    s.add("device refresh token", &r.body["refresh_token"]);

    // Password reset.
    let r = server
        .post("/auth/password/forgot", "", json!({"email": email}))
        .await;
    assert_eq!(r.status, 202);
    let reset = server
        .mail_secret_except(email, "#token=", &[verify.as_str()])
        .await;
    s.add_str("reset token", &reset);
    let r = server
        .post(
            "/auth/password/reset",
            "",
            json!({"token": reset, "new_password": NEW_PASSWORD}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);

    server
        .set_flag(&admin, "features.logprobs", json!(true))
        .await;
    s
}

fn leaks<'a>(text: &str, secrets: &'a Secrets) -> Vec<&'a str> {
    let mut found: Vec<&str> = secrets
        .list
        .iter()
        .filter(|(_, v)| text.contains(v.as_str()))
        .map(|(what, _)| *what)
        .collect();
    if text.contains(PROMPT) {
        found.push("prompt");
    }
    if text.contains(COMPLETION) {
        found.push("completion");
    }
    found
}

fn server_config() -> &'static str {
    "\n[flags.auth.device_flow]\npoll_interval = \"1s\"\n"
}

/// Threat: T-PRIV-01. `logs_contain_no_secrets_or_prompts`: after the whole flow with JSON logs at
/// `debug`, no password, token, key, CSRF value, invite code, email token, device code, prompt or
/// completion appears in the logs. Then, with `privacy.log_prompts` on for that user, the prompt
/// does appear (so the test can see it when it is there).
#[tokio::test]
async fn logs_contain_no_secrets_or_prompts() {
    let logs = logs();
    let server = Server::start(server_config()).await;
    let email = "logs@example.test";
    let secrets = flow(&server, email).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let text = logs.text();
    assert!(
        text.contains("\"level\""),
        "JSON logs were captured: {}",
        &text[..text.len().min(500)]
    );
    assert!(text.lines().count() > 50, "debug logs were captured");
    let found = leaks(&text, &secrets);
    assert!(found.is_empty(), "found in the logs: {found:?}");

    // Positive control.
    let r = server
        .post(
            "/auth/login",
            "",
            json!({"email": email, "password": NEW_PASSWORD, "token_delivery": "body"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.text);
    let token = r.body["access_token"].as_str().unwrap().to_owned();
    let user_id = r.body["user"]["id"].as_str().unwrap().to_owned();
    let admin = server.login("admin@example.test").await;
    let r = server
        .post(
            "/admin/flags/privacy.log_prompts/rules",
            &admin,
            json!({"match": {"users": [user_id]}, "value": true, "priority": 100,
                   "enabled": true, "description": "control"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text);
    let r = server.chat(&token, PROMPT).await;
    assert_eq!(r.status, 200, "{}", r.text);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        logs.text().contains(PROMPT),
        "with privacy.log_prompts on, the prompt is logged"
    );
    server.stop().await;
}

/// Threat: T-DATA-02. `db_contains_no_plaintext_secrets`: after the same flow, a text dump of
/// every table holds no password, token, key, code, prompt or completion. (The device flow's
/// short user code is stored in clear by design, db-schema.md, and is not in the list.)
#[tokio::test]
async fn db_contains_no_plaintext_secrets() {
    let _ = logs();
    let server = Server::start(server_config()).await;
    let secrets = flow(&server, "db@example.test").await;
    let dir = server.stop().await;
    let server = Server::start_in(dir).await;
    let dump = server.dump_db().await;
    assert!(
        dump.contains("db@example.test"),
        "the dump has the user rows"
    );
    assert!(dump.lines().count() > 20, "{dump}");
    let found = leaks(&dump, &secrets);
    assert!(found.is_empty(), "found in the database: {found:?}");
    server.stop().await;
}
