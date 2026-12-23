//! Helpers for the workspace end-to-end tests (1.J).
//!
//! Each test starts the real server (`manthan_server::serve::start`, the code path of
//! `manthan-server serve`) with a `mock` model, a temporary `data.dir` and a SQLite database, on a
//! free loopback port, and drives it over HTTP with `reqwest`. Nothing here touches the
//! repository's `manthan.toml` or `data/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use manthan_auth::{Caller, RequestMeta};
use manthan_config::{LoadOptions, Loaded};
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::Role;
use manthan_protocol::manthan::admin::{AdminUser, CreateUserRequest};
use manthan_server::serve::{self, Running};
use reqwest::Method;
use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use tempfile::TempDir;

/// The password of every user made with [`Server::user`].
pub const PASSWORD: &str = "correct-horse-battery-9";
/// The name of the mock chat model.
pub const MODEL: &str = "mock-chat";
/// The name of the mock embedding model.
pub const EMBED_MODEL: &str = "mock-embed";

/// One HTTP answer.
#[derive(Debug)]
pub struct Resp {
    /// Status code.
    pub status: u16,
    /// Response headers.
    pub headers: HeaderMap,
    /// JSON body, `Value::Null` when empty or not JSON.
    pub body: Value,
    /// Raw body text.
    pub text: String,
}

impl Resp {
    /// `error.code` of an OpenAI-style error body, or `error` of an RFC 8628 body.
    pub fn code(&self) -> String {
        self.body["error"]["code"]
            .as_str()
            .or_else(|| self.body["error"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    /// A header as text.
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    }

    /// Every `set-cookie` value.
    pub fn cookies(&self) -> Vec<String> {
        self.headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(str::to_owned)
            .collect()
    }

    /// The value of the cookie `name` from `set-cookie`.
    pub fn cookie(&self, name: &str) -> Option<String> {
        self.cookies().iter().find_map(|c| {
            let pair = c.split(';').next()?;
            let (key, value) = pair.split_once('=')?;
            (key.trim() == name).then(|| value.trim().to_owned())
        })
    }
}

/// A running server with its temporary directory.
pub struct Server {
    /// The temporary directory holding `manthan.toml`, `data/` and `models/`.
    pub dir: TempDir,
    /// The running server.
    pub running: Running,
    /// `http://127.0.0.1:<port>`.
    pub base: String,
    /// The HTTP client (no cookie store: cookies are handled explicitly).
    pub http: reqwest::Client,
}

/// The `manthan.toml` used by every test, with `extra` appended.
pub fn config_text(root: &Path, extra: &str) -> String {
    // Forward slashes: a Windows path in a TOML basic string would read `\U...` as an escape,
    // and SQLite URLs take them on every OS.
    let root = root.display().to_string().replace('\\', "/");
    format!(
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

[email]
mailer = "log"

[telemetry.metrics]
bind = "127.0.0.1:0"

[[models]]
name = "{MODEL}"
backend = "mock"
capabilities = ["chat", "completions", "tools", "json_schema"]
load_mode = "always"

[[models]]
name = "{EMBED_MODEL}"
backend = "mock"
capabilities = ["embeddings"]
load_mode = "on_demand"
{extra}
"#
    )
}

/// Loads `file` without the process environment.
///
/// # Panics
/// The configuration is invalid.
pub fn load(file: &Path) -> Loaded {
    let options = LoadOptions {
        path: Some(file.to_path_buf()),
        env: BTreeMap::new(),
        cli: manthan_config::CliOverrides::default(),
    };
    manthan_config::load(&options).unwrap_or_else(|e| panic!("config: {e}"))
}

/// Request metadata for calls into the services (CLI-style).
pub fn meta() -> RequestMeta {
    RequestMeta {
        request_id: RequestId::new_v7(),
        ip: None,
        user_agent: "e2e".to_owned(),
        origin: None,
    }
}

impl Server {
    /// Starts a server with the default test config plus `extra` TOML (e.g. a `[flags]` table).
    ///
    /// # Panics
    /// The server does not start.
    pub async fn start(extra: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("models")).expect("models dir");
        let file = dir.path().join("manthan.toml");
        std::fs::write(&file, config_text(dir.path(), extra)).expect("write config");
        Self::start_in(dir).await
    }

    /// Starts (or restarts) a server on the `manthan.toml` already in `dir`.
    ///
    /// # Panics
    /// The server does not start.
    pub async fn start_in(dir: TempDir) -> Self {
        let loaded = load(&dir.path().join("manthan.toml"));
        let running = serve::start(loaded, BTreeMap::new(), None)
            .await
            .unwrap_or_else(|e| panic!("serve: {e}"));
        let base = format!("http://{}", running.addr.expect("tcp listener"));
        Self {
            dir,
            running,
            base,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("client"),
        }
    }

    /// Graceful shutdown; returns the directory so the same data can be served again.
    pub async fn stop(self) -> TempDir {
        self.running.shutdown().await;
        self.dir
    }

    /// `{data.dir}`.
    pub fn data_dir(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    /// Sends a request. `bearer` may be empty (no `Authorization`). `body` is sent as JSON.
    ///
    /// # Panics
    /// The request cannot be sent.
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        bearer: &str,
        body: Option<Value>,
    ) -> Resp {
        self.send(method, path, bearer, body, &[]).await
    }

    /// Like [`Server::call`], with extra headers.
    ///
    /// # Panics
    /// The request cannot be sent.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        bearer: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> Resp {
        let mut request = self.http.request(method, format!("{}{path}", self.base));
        if !bearer.is_empty() {
            request = request.bearer_auth(bearer);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.expect("send");
        read(response).await
    }

    /// `GET`.
    pub async fn get(&self, path: &str, bearer: &str) -> Resp {
        self.call(Method::GET, path, bearer, None).await
    }

    /// `POST` with a JSON body.
    pub async fn post(&self, path: &str, bearer: &str, body: Value) -> Resp {
        self.call(Method::POST, path, bearer, Some(body)).await
    }

    /// A user with [`PASSWORD`], made through the accounts service as the CLI would.
    ///
    /// # Panics
    /// The user cannot be created.
    pub async fn user_with(&self, email: &str, role: Role, verified: bool) -> AdminUser {
        let req = CreateUserRequest {
            email: email.to_owned(),
            display_name: None,
            role,
            plan: None,
            password: Some(PASSWORD.to_owned()),
            send_reset_link: None,
            email_verified: Some(verified),
        };
        self.running
            .state
            .accounts
            .create_user(&Caller::Cli, req, &meta())
            .await
            .unwrap_or_else(|e| panic!("create_user {email}: {e:?}"))
    }

    /// A verified user with [`PASSWORD`].
    pub async fn user(&self, email: &str, role: Role) -> AdminUser {
        self.user_with(email, role, true).await
    }

    /// Body-mode login: the token response.
    ///
    /// # Panics
    /// The login fails.
    pub async fn login_body(&self, email: &str) -> Value {
        let r = self
            .post(
                "/auth/login",
                "",
                json!({"email": email, "password": PASSWORD, "token_delivery": "body"}),
            )
            .await;
        assert_eq!(r.status, 200, "login {email}: {}", r.text);
        r.body
    }

    /// An access token for `email`.
    ///
    /// # Panics
    /// The login fails.
    pub async fn login(&self, email: &str) -> String {
        self.login_body(email).await["access_token"]
            .as_str()
            .expect("access_token")
            .to_owned()
    }

    /// A verified admin `admin@example.test` and its access token.
    pub async fn admin(&self) -> (AdminUser, String) {
        let admin = self.user("admin@example.test", Role::Admin).await;
        let token = self.login("admin@example.test").await;
        (admin, token)
    }

    /// Creates an API key for the holder of `jwt`; returns `(key, id)`.
    ///
    /// # Panics
    /// The key cannot be created.
    pub async fn api_key(&self, jwt: &str, body: Value) -> (String, String) {
        let r = self.post("/v1/me/api-keys", jwt, body).await;
        assert_eq!(r.status, 201, "create key: {}", r.text);
        (
            r.body["key"].as_str().expect("key").to_owned(),
            r.body["id"].as_str().expect("id").to_owned(),
        )
    }

    /// Sets a global flag override through the admin API.
    ///
    /// # Panics
    /// The override is refused.
    pub async fn set_flag(&self, admin: &str, key: &str, value: Value) {
        let r = self
            .call(
                Method::PUT,
                &format!("/admin/flags/{key}/override"),
                admin,
                Some(json!({"value": value, "note": "e2e"})),
            )
            .await;
        assert_eq!(r.status, 200, "set {key}: {}", r.text);
    }

    /// A non-streaming chat completion.
    pub async fn chat(&self, bearer: &str, content: &str) -> Resp {
        self.post(
            "/v1/chat/completions",
            bearer,
            json!({"model": MODEL, "messages": [{"role": "user", "content": content}]}),
        )
        .await
    }

    /// The text of `{data.dir}/mail.log` (empty when no mail was written yet).
    pub fn mail_log(&self) -> String {
        std::fs::read_to_string(self.data_dir().join("mail.log")).unwrap_or_default()
    }

    /// Waits until a mail to `to` with `marker` in a link (e.g. `#token=`) arrives (mail is sent
    /// off the request path) and returns the secret after the marker in the newest such mail.
    ///
    /// # Panics
    /// No such mail within 5 s.
    pub async fn mail_secret(&self, to: &str, marker: &str) -> String {
        self.mail_secret_except(to, marker, &[]).await
    }

    /// Like [`Server::mail_secret`], but waits for a secret not in `seen` (a newer mail).
    ///
    /// # Panics
    /// No such mail within 5 s.
    pub async fn mail_secret_except(&self, to: &str, marker: &str, seen: &[&str]) -> String {
        for _ in 0..100 {
            let log = self.mail_log();
            let found = log
                .split("--- ")
                .filter(|m| m.contains(&format!("To: {to}")))
                .filter_map(|m| {
                    let at = m.find(marker)? + marker.len();
                    let secret: String = m[at..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
                        .collect();
                    (!secret.is_empty() && !seen.contains(&secret.as_str())).then_some(secret)
                })
                .last();
            if let Some(secret) = found {
                return secret;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no mail to {to} with {marker}:\n{}", self.mail_log());
    }

    /// Waits for the pending waitlist entry of `email` (entries are stored off the request path,
    /// so the answer's timing says nothing) and returns it.
    ///
    /// # Panics
    /// No entry within 5 s.
    pub async fn waitlist_entry(&self, admin: &str, email: &str) -> Value {
        for _ in 0..100 {
            let list = self.get("/admin/waitlist?limit=200", admin).await;
            let found = list.body["data"]
                .as_array()
                .and_then(|d| d.iter().find(|e| e["email"] == email).cloned());
            if let Some(entry) = found {
                return entry;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("no waitlist entry for {email}");
    }

    /// The audit entries whose action starts with `prefix`, newest first.
    ///
    /// # Panics
    /// The audit log cannot be read.
    pub async fn audit(&self, admin: &str, prefix: &str) -> Vec<Value> {
        let r = self
            .get(&format!("/admin/audit?limit=200&action={prefix}"), admin)
            .await;
        assert_eq!(r.status, 200, "{}", r.text);
        r.body["data"].as_array().cloned().unwrap_or_default()
    }

    /// Every row of every table of the SQLite database, as text (`quote()` of each column).
    ///
    /// # Panics
    /// The database cannot be read.
    pub async fn dump_db(&self) -> String {
        use sqlx::Row as _;
        let url = format!(
            "sqlite://{}?mode=ro",
            self.data_dir().join("manthan.db").display()
        );
        let mut conn = <sqlx::SqliteConnection as sqlx::Connection>::connect(&url)
            .await
            .expect("open db");
        let tables: Vec<String> = sqlx::query(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&mut conn)
        .await
        .expect("tables")
        .iter()
        .map(|r| r.get::<String, _>(0))
        .collect();
        let mut out = String::new();
        for table in tables {
            let columns: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(format!(
                "PRAGMA table_info(\"{table}\")"
            )))
            .fetch_all(&mut conn)
            .await
            .expect("columns")
            .iter()
            .map(|r| r.get::<String, _>(1))
            .collect();
            if columns.is_empty() {
                continue;
            }
            let select = columns
                .iter()
                .map(|c| format!("quote(\"{c}\")"))
                .collect::<Vec<_>>()
                .join(" || '|' || ");
            let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT {select} FROM \"{table}\""
            )))
            .fetch_all(&mut conn)
            .await
            .expect("rows");
            for row in rows {
                out.push_str(&table);
                out.push('|');
                out.push_str(&row.get::<String, _>(0));
                out.push('\n');
            }
        }
        out
    }
}

/// Reads a response into a [`Resp`].
///
/// # Panics
/// The body cannot be read.
pub async fn read(response: reqwest::Response) -> Resp {
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let text = response.text().await.expect("body");
    Resp {
        status,
        headers,
        body: serde_json::from_str(&text).unwrap_or(Value::Null),
        text,
    }
}

/// Fills the `{param}` segments of an OpenAPI path with ids of the right shape, so the request
/// reaches the handler's authorisation check (a well-formed id that names nothing).
pub fn fill_path(path: &str) -> String {
    const NOBODY: &str = "0000000000000000000000000z";
    path.split('/')
        .map(|segment| {
            let Some(name) = segment.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
                return segment.to_owned();
            };
            match name {
                "user_id" => format!("usr_{NOBODY}"),
                "key_id" => format!("key_{NOBODY}"),
                "invite_id" => format!("inv_{NOBODY}"),
                "wl_id" => format!("wl_{NOBODY}"),
                "model_id" => format!("mdl_{NOBODY}"),
                "plan_id" => format!("pln_{NOBODY}"),
                "rule_id" => format!("rul_{NOBODY}"),
                "download_id" => format!("dl_{NOBODY}"),
                "key" => "features.tools".to_owned(),
                "alias" => "e2e-alias".to_owned(),
                "owner" => "example".to_owned(),
                "repo" => "model".to_owned(),
                other => other.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `(method, path)` of every operation in the OpenAPI document whose path starts with `prefix`.
pub fn operations(openapi: &Value, prefix: &str) -> Vec<(Method, String)> {
    let mut out = Vec::new();
    let Some(paths) = openapi["paths"].as_object() else {
        return out;
    };
    for (path, item) in paths {
        if !path.starts_with(prefix) {
            continue;
        }
        let Some(item) = item.as_object() else {
            continue;
        };
        for method in item.keys() {
            let method = match method.as_str() {
                "get" => Method::GET,
                "post" => Method::POST,
                "put" => Method::PUT,
                "patch" => Method::PATCH,
                "delete" => Method::DELETE,
                _ => continue,
            };
            out.push((method, path.clone()));
        }
    }
    out.sort_by(|a, b| (a.1.as_str(), a.0.as_str()).cmp(&(b.1.as_str(), b.0.as_str())));
    out
}
