//! A configuration in a temporary directory, log capture and HTTP helpers.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use manthan_auth::{Caller, RequestMeta};
use manthan_config::{LoadOptions, Loaded, LogFormat, TelemetryConfig};
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::admin::{AdminUser, CreateUserRequest};
use manthan_server::serve::{self, Running};
use manthan_telemetry::Telemetry;
use serde_json::{Value, json};
use tempfile::TempDir;

pub const PASSWORD: &str = "correct-horse-battery-9";
pub const MODEL: &str = "mock-chat";

/// `manthan.toml` in a new temporary directory, plus `extra` TOML, loaded without the process
/// environment.
pub fn config(extra: &str) -> (TempDir, Loaded) {
    let tmp = tempfile::tempdir().unwrap();
    // Forward slashes: a Windows path in a TOML basic string would read `\U...` as an escape,
    // and SQLite URLs take them on every OS.
    let root = tmp.path().display().to_string().replace('\\', "/");
    let toml = format!(
        r#"
[server]
bind = "127.0.0.1:0"
shutdown_grace = "1s"

[data]
dir = "{root}/data"

[database]
url = "sqlite://{root}/data/manthan.db?mode=rwc"
auto_migrate = true

[backends]
models_dir = "{root}/models"

[telemetry.metrics]
bind = "127.0.0.1:0"

[[models]]
name = "{MODEL}"
backend = "mock"
capabilities = ["chat", "completions"]
load_mode = "always"
{extra}
"#
    );
    let file = tmp.path().join("manthan.toml");
    std::fs::write(&file, toml).unwrap();
    (tmp, reload(&file))
}

pub fn reload(file: &std::path::Path) -> Loaded {
    let options = LoadOptions {
        path: Some(file.to_path_buf()),
        env: BTreeMap::new(),
        cli: manthan_config::CliOverrides::default(),
    };
    manthan_config::load(&options).unwrap()
}

pub async fn start(loaded: Loaded) -> Running {
    serve::start(loaded, BTreeMap::new(), None).await.unwrap()
}

pub fn base(running: &Running) -> String {
    format!("http://{}", running.addr.unwrap())
}

pub fn meta() -> RequestMeta {
    RequestMeta {
        request_id: RequestId::new_v7(),
        ip: None,
        user_agent: "test".to_owned(),
        origin: None,
    }
}

/// A verified user with [`PASSWORD`], made through the accounts service.
pub async fn user(running: &Running, email: &str, role: Role) -> AdminUser {
    let req = CreateUserRequest {
        email: email.to_owned(),
        display_name: None,
        role,
        plan: None,
        password: Some(PASSWORD.to_owned()),
        send_reset_link: None,
        email_verified: Some(true),
    };
    running
        .state
        .accounts
        .create_user(&Caller::Cli, req, &meta())
        .await
        .unwrap()
}

/// An access token for `email`.
pub async fn login(running: &Running, email: &str) -> String {
    let body = json!({"email": email, "password": PASSWORD, "token_delivery": "body"});
    let answer: Value = reqwest::Client::new()
        .post(format!("{}/auth/login", base(running)))
        .json(&body)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    answer["access_token"]
        .as_str()
        .unwrap_or_else(|| panic!("login failed: {answer}"))
        .to_owned()
}

/// Sends a request with a bearer; returns status and JSON body (`null` when empty).
pub async fn call(
    running: &Running,
    method: reqwest::Method,
    path: &str,
    bearer: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = reqwest::Client::new()
        .request(method, format!("{}{path}", base(running)))
        .bearer_auth(bearer);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    let text = response.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// Captured log output.
#[derive(Clone, Default)]
pub struct Captured(Arc<Mutex<Vec<u8>>>);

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
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

/// JSON logs at `debug` for this thread (current-thread runtime).
pub fn capture() -> (Captured, tracing::dispatcher::DefaultGuard) {
    let out = Captured::default();
    let writer = out.clone();
    let config = TelemetryConfig {
        log_format: LogFormat::Json,
        ..TelemetryConfig::default()
    };
    let (dispatch, _telemetry) =
        Telemetry::build(&config, "debug", move || writer.clone()).unwrap();
    (out, tracing::dispatcher::set_default(&dispatch))
}
