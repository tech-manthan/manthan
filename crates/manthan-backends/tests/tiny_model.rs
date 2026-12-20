//! The real llama-server. The tests that load a model need a small chat GGUF:
//!
//! `MANTHAN_TEST_TINY_MODEL=/path/to/tiny.gguf cargo test -p manthan-backends --test tiny_model`
//!
//! Without it, or without llama-server, they print why and pass. `MANTHAN_TEST_LLAMA_SERVER` names
//! the binary (default: `llama-server` in `PATH`). One sidecar runs at a time.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use manthan_backends::{
    Backend, BackendError, BackendHealth, BackendRequestCtx, ModelManager, SidecarManager,
    validate_extra_args,
};
use manthan_config::BackendsConfig;
use manthan_db::testing::MemoryDb;
use manthan_db::{ModelRepo, ModelSettings, ModelSource, NewModel};
use manthan_flags::testing::StaticFlags;
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::admin::{BackendKind, LoadMode, ModelState};
use manthan_protocol::openai::ChatCompletionRequest;
use manthan_protocol::time::{SystemClock, UnixMillis};
use serde_json::{Value, json};
use tokio::sync::{Mutex, MutexGuard};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());
const SENTINEL: &str = "SENTINEL-PROMPT-7731";

fn binary() -> PathBuf {
    std::env::var_os("MANTHAN_TEST_LLAMA_SERVER").map_or("llama-server".into(), PathBuf::from)
}

struct Live {
    manager: SidecarManager,
    backend: Arc<dyn Backend>,
    data: tempfile::TempDir,
    pid: u32,
    _guard: MutexGuard<'static, ()>,
}

impl Live {
    /// `None` = skipped, with the reason on stderr.
    async fn start() -> Option<Self> {
        let Some(path) = std::env::var_os("MANTHAN_TEST_TINY_MODEL").map(PathBuf::from) else {
            eprintln!("SKIPPED: set MANTHAN_TEST_TINY_MODEL to a small chat GGUF to run this test");
            return None;
        };
        if !path.is_file() {
            eprintln!(
                "SKIPPED: MANTHAN_TEST_TINY_MODEL: no file at {}",
                path.display()
            );
            return None;
        }
        if Command::new(binary()).arg("--version").output().is_err() {
            eprintln!("SKIPPED: llama-server is not installed (scripts/setup-mac.sh)");
            return None;
        }
        let guard = ONE_AT_A_TIME.lock().await;
        let mut config = BackendsConfig {
            models_dir: path.parent()?.to_owned(),
            ..BackendsConfig::default()
        };
        config.llama_server.binary = binary();
        let row = NewModel {
            id: uuid::Uuid::now_v7(),
            name: "tiny".into(),
            display_name: "tiny".into(),
            source: ModelSource::Config,
            backend: BackendKind::LlamaServer,
            capabilities: vec!["chat".into(), "completions".into(), "tools".into()],
            path: Some(path.file_name()?.to_str()?.into()),
            sha256: None,
            mmproj_path: None,
            mmproj_sha256: None,
            url: None,
            settings: ModelSettings::default(),
            ctx_size: 8192,
            max_context: 4096,
            max_output_tokens: 4096,
            load_mode: LoadMode::OnDemand,
            idle_unload_ms: 0,
            memory_estimate_mb: 1024,
            allowed_plans: vec!["*".into()],
            enabled: true,
            owned_by: "manthan".into(),
            created_at: UnixMillis(0),
        };
        let db = Arc::new(MemoryDb::new());
        db.sync_config(vec![row], vec![], UnixMillis(1))
            .await
            .unwrap();
        let data = tempfile::tempdir().unwrap();
        let (flags, clock) = (StaticFlags::with([]), Arc::new(SystemClock));
        let manager = SidecarManager::start(config, data.path(), db, flags, clock)
            .await
            .unwrap();
        let start = Instant::now();
        let backend = manager.ensure_loaded("tiny").await.unwrap();
        let record = std::fs::read_to_string(data.path().join("sidecars/tiny.pid")).unwrap();
        let pid = record.split(' ').next().unwrap().parse().unwrap();
        eprintln!("llama-server pid {pid} ready after {:?}", start.elapsed());
        Some(Self {
            manager,
            backend,
            data,
            pid,
            _guard: guard,
        })
    }

    async fn stop(self) {
        self.manager.shutdown().await;
        assert_eq!(ps(self.pid, "pid="), "", "the sidecar is gone");
        eprintln!("llama-server pid {} stopped", self.pid);
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.data.path().join("sidecars/tiny.log")).unwrap()
    }
}

fn ps(pid: u32, format: &str) -> String {
    let output = Command::new("/bin/ps")
        .args(["-ww", "-o", format, "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn ctx(seconds: u64) -> BackendRequestCtx {
    BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_secs(seconds),
    }
}

fn chat(prompt: &str, extra: &Value) -> ChatCompletionRequest {
    let mut body = json!({
        "model": "tiny", "temperature": 0, "messages": [{"role": "user", "content": prompt}],
    });
    let fields = extra.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(fields);
    serde_json::from_value(body).unwrap()
}

/// Generates until the limit or the client stops it.
fn endless() -> ChatCompletionRequest {
    chat("Count from 1 to 100000, one number per line.", &json!({}))
}

#[tokio::test]
async fn tiny_model_chats_streams_and_tokenizes() {
    let Some(live) = Live::start().await else {
        return;
    };
    let backend = &live.backend;
    assert_eq!(backend.health().await, BackendHealth::Ready);
    let tokens = backend.count_tokens("Hello, Manthan!").await.unwrap();
    assert!((2..=8).contains(&tokens), "{tokens}");

    let answer = backend
        .chat(chat("Say hello.", &json!({"max_tokens": 16})), ctx(60))
        .await;
    let answer = answer.unwrap();
    assert_eq!((&*answer.model, answer.system_fingerprint), ("tiny", None));
    let usage = answer.usage.unwrap();
    assert!((1..=16).contains(&usage.completion_tokens), "{usage:?}");

    let extra = json!({"max_tokens": 16, "stream_options": {"include_usage": true}});
    let stream = backend
        .chat_stream(chat("Say hello.", &extra), ctx(60))
        .await
        .unwrap();
    let chunks: Vec<_> = stream.map(Result::unwrap).collect().await;
    assert!(
        chunks
            .iter()
            .all(|c| c.model == "tiny" && c.extra.is_empty())
    );
    assert!(
        chunks
            .iter()
            .flat_map(|c| &c.choices)
            .any(|c| c.finish_reason.is_some())
    );
    let usage = chunks.last().unwrap().usage.clone().flatten().unwrap();
    eprintln!("streamed {} chunks, {usage:?}", chunks.len());

    let prompt = json!({"model": "tiny", "prompt": "1 2 3", "max_tokens": 4});
    let prompt = serde_json::from_value(prompt).unwrap();
    let completion = backend.completion(prompt, ctx(60)).await.unwrap();
    assert_eq!(completion.choices.len(), 1);

    let long = "word ".repeat(6000);
    let error = backend
        .chat(chat(&long, &json!({})), ctx(60))
        .await
        .unwrap_err();
    eprintln!("too long: {error}");
    let code = manthan_protocol::error::ErrorCode::ContextLengthExceeded;
    assert!(
        matches!(error, BackendError::BadRequest { code: c, .. } if c == code),
        "{error:?}"
    );
    live.stop().await;
}

#[tokio::test]
async fn sidecar_rejects_request_without_api_key() {
    let Some(live) = Live::start().await else {
        return;
    };
    let args = ps(live.pid, "command=");
    let words: Vec<&str> = args.split(' ').collect();
    let port = words[words.iter().position(|w| *w == "--port").unwrap() + 1];
    // The same user can read the environment, so the test can get the key (config.md, R5-6).
    let with_env = Command::new("/bin/ps")
        .args(["eww", "-p", &live.pid.to_string()])
        .output();
    let with_env = String::from_utf8(with_env.unwrap().stdout).unwrap();
    let key = with_env
        .split("LLAMA_API_KEY=")
        .nth(1)
        .expect("key in the environment");
    let key = key.split_whitespace().next().unwrap();
    assert_eq!(key.len(), 43);
    assert!(!args.contains(key), "not in argv");
    assert!(!live.log().contains(key), "not in the log");

    let http = reqwest::Client::new();
    for (path, post) in [
        ("v1/chat/completions", true),
        ("slots", false),
        ("props", false),
    ] {
        let url = format!("http://127.0.0.1:{port}/{path}");
        let request = || {
            let body = json!({"messages": [{"role": "user", "content": "x"}], "max_tokens": 1});
            if post {
                http.post(&url).json(&body)
            } else {
                http.get(&url)
            }
        };
        let status = |r: reqwest::Response| r.status().as_u16();
        assert_eq!(status(request().send().await.unwrap()), 401, "{path}");
        assert_eq!(
            status(request().bearer_auth("wrong").send().await.unwrap()),
            401,
            "{path}"
        );
        assert_eq!(
            status(request().bearer_auth(key).send().await.unwrap()),
            200,
            "{path}"
        );
    }
    // Only loopback listens.
    let pid = live.pid.to_string();
    let args = ["-nP", "-a", "-iTCP", "-sTCP:LISTEN", "-p", &pid];
    if let Ok(output) = Command::new("/usr/sbin/lsof").args(args).output() {
        let text = String::from_utf8(output.stdout).unwrap();
        let listens: Vec<&str> = text.lines().skip(1).collect();
        assert_eq!(listens.len(), 1, "{text}");
        assert!(listens[0].contains(&format!("127.0.0.1:{port} ")), "{text}");
    }
    live.stop().await;
}

#[tokio::test]
async fn sidecar_log_capture_contains_no_prompt() {
    let Some(live) = Live::start().await else {
        return;
    };
    let prompt = format!("{SENTINEL}\nRepeat {SENTINEL}.");
    let extra = json!({"max_tokens": 32});
    live.backend
        .chat(chat(&prompt, &extra), ctx(60))
        .await
        .unwrap();
    let stream = live
        .backend
        .chat_stream(chat(&prompt, &extra), ctx(60))
        .await
        .unwrap();
    stream.collect::<Vec<_>>().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let log = live.log();
    assert!(log.lines().count() > 5, "the log works");
    assert!(!log.contains("SENTINEL"), "{log}");
    live.stop().await;
}

#[tokio::test]
async fn client_disconnect_frees_slot_within_1s() {
    let Some(live) = Live::start().await else {
        return;
    };
    for _ in 0..3 {
        let mut stream = live.backend.chat_stream(endless(), ctx(60)).await.unwrap();
        for _ in 0..5 {
            stream.next().await.unwrap().unwrap();
        }
        assert_eq!(live.backend.capacity().slots_busy, 1);
        let start = Instant::now();
        drop(stream);
        // `slots_busy` falls when `/slots` says the slot is idle.
        while live.backend.capacity().slots_busy > 0 {
            assert!(start.elapsed() < Duration::from_secs(1));
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        eprintln!("slot free after {:?}", start.elapsed());
    }
    live.stop().await;
}

/// R5-1: two clients tried to hold both slots until the context was full.
#[tokio::test]
async fn runaway_generation_stops_at_wall_clock() {
    let Some(live) = Live::start().await else {
        return;
    };
    let attack = json!({"n_predict": -1, "ignore_eos": true, "id_slot": 0, "n_keep": 1 << 30});
    let start = Instant::now();
    let request = || chat("Count from 1 to 100000, one number per line.", &attack);
    let (a, b) = tokio::join!(
        live.backend.chat(request(), ctx(3)),
        live.backend.chat(request(), ctx(3)),
    );
    let stopped = start.elapsed();
    for result in [a, b] {
        // llama-server may notice `t_max_predict_ms` first and end the answer itself.
        assert!(
            matches!(result, Ok(_) | Err(BackendError::Timeout)),
            "{result:?}"
        );
    }
    assert!(stopped < Duration::from_secs(4), "{stopped:?}");
    let third = live
        .backend
        .chat(chat("Hi", &json!({"max_tokens": 4})), ctx(20))
        .await;
    assert!(third.is_ok(), "{third:?}");
    eprintln!(
        "stopped after {stopped:?}; third request served by {:?}",
        start.elapsed()
    );
    assert_eq!(live.manager.state("tiny").unwrap().state, ModelState::Ready);
    live.stop().await;
}

/// The deny-list must know every flag of the installed build that names a file, URL or command.
#[test]
fn deny_list_covers_the_installed_llama_server() {
    let Ok(output) = Command::new(binary()).arg("--help").output() else {
        eprintln!("SKIPPED: llama-server is not installed (scripts/setup-mac.sh)");
        return;
    };
    let help = String::from_utf8_lossy(&output.stdout).into_owned();
    let risky = [
        "FNAME", "FILE", "PATH", "DIR", "URL", "TOKEN", "<user>", "<repo>", "KEY ", "MCP",
        "download",
    ];
    // Harmless: they match a word above but name no file.
    let harmless = ["--override-kv", "-l", "--offline", "--reasoning-budget"];
    let mut checked = 0;
    let mut missing = Vec::new();
    let mut entries: Vec<String> = Vec::new();
    for line in help.lines() {
        if line.starts_with('-') && !line.starts_with("-----") {
            entries.push(line.to_owned());
        } else if let Some(entry) = entries.last_mut() {
            entry.push(' ');
            entry.push_str(line.trim());
        }
    }
    for entry in &entries {
        let flags: Vec<String> = entry
            .split([' ', ','])
            .take_while(|w| w.is_empty() || w.starts_with('-'))
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect();
        let usage = entry.split("  ").take(3).collect::<Vec<_>>().join(" ");
        let names_file = risky.iter().any(|r| usage.contains(r)) || entry.contains("download");
        if !names_file || flags.iter().any(|f| harmless.contains(&f.as_str())) {
            continue;
        }
        for flag in flags {
            checked += 1;
            if validate_extra_args(std::slice::from_ref(&flag)).is_ok() {
                missing.push(flag);
            }
        }
    }
    assert!(checked > 30, "the help format changed: {checked}");
    assert_eq!(missing, Vec::<String>::new());
}
