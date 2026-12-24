//! The Manthan Server provider against a real `manthan-server` with a small chat model.
//!
//! ```text
//! MANTHAN_TEST_TINY_MODEL=/path/to/tiny.gguf \
//! MANTHAN_TEST_SERVER_BIN=/path/to/manthan-server \
//! cargo test -p manthan-providers --test live_manthan_server -- --nocapture
//! ```
//!
//! Without the model file or the server binary the test prints why and passes.
//! `MANTHAN_TEST_SERVER_BIN` defaults to `manthan-server` under `$CARGO_TARGET_DIR` (or the
//! workspace `target/`), debug then release; `MANTHAN_TEST_LLAMA_SERVER` names llama-server
//! (default: `llama-server` in `PATH`). The test starts its own server on 127.0.0.1 with an
//! OS-chosen port, a temporary data dir and config, reads the model file in place, and stops the
//! server (and its llama-server, by PID) when done, also on failure.

// One scripted scenario per function: setup and the checks read top to bottom.
#![allow(clippy::too_many_lines)]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use futures::StreamExt;
use manthan_agent_protocol::ToolSpec;
use manthan_providers::{
    ChatRequest, ContentBlock, Credentials, Message, ModelProvider, ProviderConfig, ProviderError,
    ProviderEvent, Role, Secret, StopReason, TokenSource, ToolChoice, build,
};
use serde_json::{Value, json};

const MODEL: &str = "tiny";
const EMAIL: &str = "providers-live@example.test";
const PASSWORD: &str = "scratch-provider-horse-77";

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .expect("a free port")
}

fn server_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("MANTHAN_TEST_SERVER_BIN") {
        return Some(PathBuf::from(path));
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    ["debug", "release"]
        .iter()
        .map(|p| target.join(p).join("manthan-server"))
        .find(|p| p.is_file())
}

/// `manthan-server` refuses unknown `MANTHAN_*` variables (such as this test's own), so its
/// processes get none.
fn server_command(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("MANTHAN_") {
            command.env_remove(name);
        }
    }
    command
}

/// The scratch server; stopping happens in `Drop`.
struct Scratch {
    dir: PathBuf,
    config: PathBuf,
    binary: PathBuf,
    child: Option<Child>,
    children: Vec<u32>,
    base: String,
}

impl Scratch {
    fn cli(&self, args: &[&str], stdin: Option<&str>) -> std::process::Output {
        use std::io::Write;
        let mut child = server_command(&self.binary)
            .arg("--config")
            .arg(&self.config)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("run manthan-server");
        if let Some(input) = stdin {
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
        }
        drop(child.stdin.take());
        child.wait_with_output().unwrap()
    }

    fn track_children(&mut self) {
        let Some(child) = &self.child else { return };
        let out = Command::new("pgrep")
            .arg("-P")
            .arg(child.id().to_string())
            .output();
        if let Ok(out) = out {
            for pid in String::from_utf8_lossy(&out.stdout).split_whitespace() {
                if let Ok(pid) = pid.parse()
                    && !self.children.contains(&pid)
                {
                    self.children.push(pid);
                }
            }
        }
    }

    async fn start(model: &Path, binary: PathBuf) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "manthan-providers-live-{}-{nanos}",
            std::process::id()
        ));
        let data = dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let port = free_port();
        let metrics = free_port();
        let llama =
            std::env::var("MANTHAN_TEST_LLAMA_SERVER").unwrap_or_else(|_| "llama-server".into());
        let q = |p: &Path| serde_json::to_string(&p.display().to_string()).unwrap();
        let config = format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\nshutdown_grace = \"5s\"\n\n\
             [data]\ndir = {data}\n\n\
             [database]\nurl = {db}\n\n\
             [email]\nmailer = \"log\"\n\n\
             [backends]\nmodels_dir = {models}\nllama_server.binary = {llama}\n\n\
             [telemetry.metrics]\nbind = \"127.0.0.1:{metrics}\"\n\n\
             [[models]]\nname = \"{MODEL}\"\nbackend = \"llama_server\"\npath = {file}\n\
             capabilities = [\"chat\", \"completions\", \"tools\"]\nctx_size = 4096\nparallel = 1\n\
             load_mode = \"always\"\n",
            data = q(&data),
            db = serde_json::to_string(&format!(
                "sqlite://{}?mode=rwc",
                data.join("manthan.db").display()
            ))
            .unwrap(),
            models = q(model.parent().unwrap()),
            llama = serde_json::to_string(&llama).unwrap(),
            file = serde_json::to_string(&model.file_name().unwrap().to_string_lossy()).unwrap(),
        );
        let config_path = dir.join("manthan.toml");
        std::fs::write(&config_path, config).unwrap();
        let mut scratch = Self {
            dir,
            config: config_path,
            binary,
            child: None,
            children: Vec::new(),
            base: format!("http://127.0.0.1:{port}"),
        };
        let out = scratch.cli(&["migrate"], None);
        assert!(
            out.status.success(),
            "migrate: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let out = scratch.cli(
            &[
                "admin",
                "create-user",
                "--admin",
                "--email",
                EMAIL,
                "--password-stdin",
            ],
            Some(&format!("{PASSWORD}\n")),
        );
        assert!(
            out.status.success(),
            "create-user: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let log = std::fs::File::create(scratch.dir.join("server.log")).unwrap();
        scratch.child = Some(
            server_command(&scratch.binary)
                .arg("--config")
                .arg(&scratch.config)
                .arg("serve")
                .current_dir(&scratch.dir)
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .expect("start manthan-server"),
        );
        let client = reqwest::Client::new();
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            scratch.track_children();
            if let Some(status) = scratch.child.as_mut().unwrap().try_wait().unwrap() {
                panic!(
                    "manthan-server exited with {status}; log: {}",
                    scratch.log()
                );
            }
            let ready = client.get(format!("{}/readyz", scratch.base)).send().await;
            if ready.is_ok_and(|r| r.status().is_success()) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "not ready in 300 s; log: {}",
                scratch.log()
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        scratch
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("server.log")).unwrap_or_default()
    }

    async fn post(&self, path: &str, token: Option<&str>, body: &Value) -> (u16, Value) {
        let mut req = reqwest::Client::new()
            .post(format!("{}{path}", self.base))
            .json(body);
        if let Some(token) = token {
            req = req.bearer_auth(token);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status().as_u16();
        (status, resp.json().await.unwrap_or(Value::Null))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        self.track_children();
        if let Some(mut child) = self.child.take() {
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg(child.id().to_string())
                .status();
            let deadline = Instant::now() + Duration::from_secs(30);
            while child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        for pid in &self.children {
            // Only our own sidecar, if it outlived the server.
            let comm = Command::new("ps")
                .args(["-o", "comm=", "-p", &pid.to_string()])
                .output();
            if comm.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("llama-server")) {
                let _ = Command::new("kill")
                    .arg("-TERM")
                    .arg(pid.to_string())
                    .status();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn provider_config(base: &str) -> ProviderConfig {
    serde_json::from_value(json!({
        "kind": "manthan-server",
        "base_url": format!("{base}/v1"),
        "max_retries": 2,
        "retry_initial_backoff_ms": 200,
    }))
    .unwrap()
}

fn ask(text: &str, tools: Vec<ToolSpec>, max: u64) -> ChatRequest {
    ChatRequest {
        model: MODEL.into(),
        system: vec!["You are a terse assistant. Answer in one short sentence.".into()],
        messages: vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text { text: text.into() }],
        }],
        tools,
        tool_choice: ToolChoice::Auto,
        max_output_tokens: Some(max),
        temperature: Some(0.0),
        reasoning: None,
        cache_points: vec![],
    }
}

/// Collects a stream and checks the contract: no error, exactly one `stop`, last; tool calls
/// start, get deltas and end in order.
async fn run(
    provider: &dyn ModelProvider,
    request: ChatRequest,
) -> (Vec<ProviderEvent>, StopReason) {
    let events: Vec<ProviderEvent> = provider
        .stream_chat(request)
        .await
        .expect("stream starts")
        .map(|e| e.expect("no stream error"))
        .collect()
        .await;
    let stops: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            ProviderEvent::Stop { reason } => Some(reason.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(stops.len(), 1, "{events:?}");
    assert!(matches!(events.last(), Some(ProviderEvent::Stop { .. })));
    let mut open = std::collections::BTreeSet::new();
    for event in &events {
        match event {
            ProviderEvent::ToolCallStart { index, .. } => assert!(open.insert(*index)),
            ProviderEvent::ToolCallDelta { index, .. } => assert!(open.contains(index)),
            ProviderEvent::ToolCallEnd { index } => assert!(open.remove(index)),
            _ => {}
        }
    }
    assert!(open.is_empty(), "unclosed tool calls in {events:?}");
    (events, stops[0].clone())
}

struct LoginToken(String);

#[async_trait]
impl TokenSource for LoginToken {
    async fn token(&self) -> Result<Secret, ProviderError> {
        Ok(Secret::new(&self.0))
    }
    async fn refresh(&self) -> Result<Secret, ProviderError> {
        Err(ProviderError::Auth("log in again".into()))
    }
}

#[tokio::test]
async fn manthan_server_provider_against_the_tiny_model() {
    let Some(model) = std::env::var_os("MANTHAN_TEST_TINY_MODEL").map(PathBuf::from) else {
        eprintln!("SKIPPED: set MANTHAN_TEST_TINY_MODEL to a small chat GGUF to run this test");
        return;
    };
    if !model.is_file() {
        eprintln!(
            "SKIPPED: MANTHAN_TEST_TINY_MODEL: no file at {}",
            model.display()
        );
        return;
    }
    let Some(binary) = server_binary().filter(|b| b.is_file()) else {
        eprintln!(
            "SKIPPED: no manthan-server binary (cargo build -p manthan-server, or set \
             MANTHAN_TEST_SERVER_BIN)"
        );
        return;
    };
    let server = Scratch::start(&model, binary).await;

    let (status, login) = server
        .post(
            "/auth/login",
            None,
            &json!({"email": EMAIL, "password": PASSWORD, "token_delivery": "body"}),
        )
        .await;
    assert_eq!(status, 200, "{login}");
    let access = login["access_token"].as_str().unwrap().to_owned();
    let (status, created) = server
        .post(
            "/v1/me/api-keys",
            Some(&access),
            &json!({"name": "providers-live"}),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    let api_key = created["key"].as_str().unwrap().to_owned();

    let config = provider_config(&server.base);
    let provider = build(
        "manthan",
        &config,
        &Credentials::ApiKey(Secret::new(&api_key)),
    )
    .unwrap();

    let models = provider.list_models().await.unwrap();
    assert!(models.iter().any(|m| m.id == MODEL), "{models:?}");
    let caps = provider.capabilities(MODEL).await.unwrap();
    eprintln!("capabilities: {caps:?}");
    assert!(caps.context_window > 0 && caps.tool_calling);

    let (events, reason) = run(provider.as_ref(), ask("Say hello.", vec![], 64)).await;
    eprintln!("plain answer: stop {reason:?}, {} events", events.len());
    assert!(events.iter().any(|e| matches!(
        e,
        ProviderEvent::TextDelta { .. } | ProviderEvent::ReasoningDelta { .. }
    )));
    let usage = events.iter().rev().find_map(|e| match e {
        ProviderEvent::Usage { usage } => Some(*usage),
        _ => None,
    });
    assert!(usage.is_some_and(|u| u.input_tokens + u.cache_read_tokens > 0 && u.output_tokens > 0));

    let weather = ToolSpec {
        name: "get_weather".into(),
        description: "Current weather for a city.".into(),
        input_schema: json!({"type": "object", "properties": {"city": {"type": "string"}},
            "required": ["city"]}),
    };
    let (events, reason) = run(
        provider.as_ref(),
        ask(
            "What is the weather in Pune? Use the tool.",
            vec![weather],
            512,
        ),
    )
    .await;
    let calls = events
        .iter()
        .filter(|e| matches!(e, ProviderEvent::ToolCallStart { .. }))
        .count();
    eprintln!("tool request: stop {reason:?}, {calls} tool call(s)");
    if calls > 0 {
        assert_eq!(reason, StopReason::ToolUse);
    }

    let count = provider
        .count_tokens(&ask("Say hello.", vec![], 64))
        .await
        .unwrap();
    eprintln!("token count: {count:?}");
    assert!(count.tokens > 0);

    // The device-login bearer path: the same calls with an access token.
    let by_login = build(
        "manthan",
        &config,
        &Credentials::Token(Arc::new(LoginToken(access))),
    )
    .unwrap();
    run(by_login.as_ref(), ask("Say hi.", vec![], 16)).await;

    // A wrong key is an auth error, not retried.
    let wrong = build(
        "manthan",
        &config,
        &Credentials::ApiKey(Secret::new("mk_wrong")),
    )
    .unwrap();
    let err = wrong.stream_chat(ask("x", vec![], 8)).await.err().unwrap();
    assert!(matches!(err, ProviderError::Auth(_)), "{err:?}");
    let err = wrong.list_models().await.unwrap_err();
    assert!(matches!(err, ProviderError::Auth(_)), "{err:?}");
    drop(server);
}
