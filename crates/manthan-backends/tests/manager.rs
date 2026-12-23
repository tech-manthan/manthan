//! [`SidecarManager`] with a fake llama-server: this test binary started again through a script, so
//! the processes, pipes and ports are real. Unix only: the fake is a `/bin/sh` script and the
//! checks use `ps`; on Windows, `manthan-os` tests the Job Object that stops sidecars.
#![cfg(unix)]

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use futures::StreamExt;
use futures::stream::{self, BoxStream};
use manthan_backends::{
    Backend, BackendError, BackendRequestCtx, ManagerError, ModelManager, SidecarManager,
};
use manthan_config::{BackendsConfig, VerifyChecksums};
use manthan_db::testing::MemoryDb;
use manthan_db::{ModelRepo, ModelSettings, ModelShard, ModelSource, NewModel};
use manthan_flags::testing::StaticFlags;
use manthan_protocol::ids::RequestId;
use manthan_protocol::manthan::admin::{BackendKind, LoadMode, ModelState};
use manthan_protocol::openai::{ChatCompletionChunk, ChatCompletionRequest};
use manthan_protocol::time::{SystemClock, UnixMillis};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

// ---- The fake llama-server ----

/// Does nothing in a normal test run; with `FAKE_ARGS` set it is the server.
#[tokio::test]
async fn fake_llama_server() {
    let Ok(args) = std::env::var("FAKE_ARGS") else {
        return;
    };
    let args: Vec<&str> = args.split(' ').collect();
    let value = |flag: &str| args[args.iter().position(|a| *a == flag).unwrap() + 1];
    let dir = PathBuf::from(std::env::var("FAKE_DIR").unwrap());
    let (model, port) = (value("--alias"), value("--port"));
    let mode = std::fs::read_to_string(dir.join(format!("{model}.mode"))).unwrap_or_default();
    let mut spawns = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join("spawns"))
        .unwrap();
    writeln!(spawns, "{model} {}", std::process::id()).unwrap();
    println!("loading; key {}", std::env::var("LLAMA_API_KEY").unwrap());
    if mode == "exit" {
        std::process::exit(3);
    }
    let fake = Arc::new(Fake {
        key: format!("Bearer {}", std::env::var("LLAMA_API_KEY").unwrap()),
        ready_at: Instant::now() + Duration::from_millis(if mode == "slow" { 400 } else { 0 }),
        busy: AtomicU32::new(0),
        dir,
        mode,
    });
    let listener = tokio::net::TcpListener::bind(format!("{}:{port}", value("--host"))).await;
    let app = axum::Router::new().fallback(fake_reply).with_state(fake);
    axum::serve(listener.unwrap(), app).await.unwrap();
}

struct Fake {
    key: String,
    ready_at: Instant,
    busy: AtomicU32,
    dir: PathBuf,
    mode: String,
}

struct Busy(Arc<Fake>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn fake_reply(State(fake): State<Arc<Fake>>, request: Request) -> Response {
    let reply = |status: u16, body: Value| {
        let body = Body::from(body.to_string());
        Response::builder().status(status).body(body).unwrap()
    };
    let path = request.uri().path();
    if path == "/health" {
        if fake.dir.join("hang").exists() {
            std::future::pending::<()>().await;
        }
        let ready = fake.mode != "never_ready" && Instant::now() >= fake.ready_at;
        return reply(if ready { 200 } else { 503 }, json!({}));
    }
    let auth = request.headers().get("authorization");
    let allowed = auth.is_some_and(|a| a.to_str().unwrap() == fake.key);
    if !allowed && fake.mode != "no_key" {
        return reply(
            401,
            json!({"error": {"message": "Invalid API Key", "code": 401}}),
        );
    }
    match path {
        "/slots" => {
            let busy = fake.busy.load(Ordering::SeqCst);
            let slots: Vec<_> = (0..4).map(|i| json!({"is_processing": i < busy})).collect();
            reply(200, json!(slots))
        }
        // Streams until the client goes away.
        "/v1/chat/completions" => {
            fake.busy.fetch_add(1, Ordering::SeqCst);
            let busy = Busy(fake);
            let chunk = json!({
                "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "x",
                "choices": [{"index": 0, "delta": {"content": "x"}, "finish_reason": null}],
            });
            let body = stream::unfold(busy, move |busy| {
                let frame = format!("data: {chunk}\n\n");
                async move {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    Some((Ok::<_, std::io::Error>(frame), busy))
                }
            });
            Response::new(Body::from_stream(body))
        }
        _ => reply(200, json!({})),
    }
}

// ---- The test bench ----

struct Bench {
    tmp: tempfile::TempDir,
    db: Arc<MemoryDb>,
    flags: Arc<StaticFlags>,
    config: BackendsConfig,
}

impl Bench {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("llama-server");
        let exe = std::env::current_exe().unwrap();
        let text = format!(
            "#!/bin/sh\nexport FAKE_ARGS=\"$*\" FAKE_DIR='{}'\n\
             exec '{}' fake_llama_server --exact --nocapture\n",
            tmp.path().display(),
            exe.display(),
        );
        std::fs::write(&script, text).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let models = tmp.path().join("models");
        std::fs::create_dir(&models).unwrap();
        std::fs::write(models.join("m.gguf"), "abc").unwrap();

        let mut config = BackendsConfig {
            models_dir: models,
            ..BackendsConfig::default()
        };
        config.llama_server.binary = script;
        config.llama_server.startup_timeout = Duration::from_secs(60);
        config.llama_server.health_interval = Duration::from_millis(100);
        config.llama_server.restart_backoff_max = Duration::from_millis(200);
        let flags = StaticFlags::with([("models.min_resident", json!("0s"))]);
        let db = Arc::new(MemoryDb::new());
        Self {
            tmp,
            db,
            flags,
            config,
        }
    }

    fn mode(&self, model: &str, mode: &str) {
        std::fs::write(self.tmp.path().join(format!("{model}.mode")), mode).unwrap();
    }

    async fn start(&self, models: Vec<NewModel>) -> SidecarManager {
        self.sync(models).await;
        let data = self.tmp.path().join("data");
        let (db, flags) = (self.db.clone(), self.flags.clone());
        let clock = Arc::new(SystemClock);
        SidecarManager::start(self.config.clone(), &data, db, flags, clock)
            .await
            .unwrap()
    }

    async fn sync(&self, models: Vec<NewModel>) {
        self.db
            .sync_config(models, vec![], UnixMillis(1))
            .await
            .unwrap();
    }

    /// The pids started for `model` so far.
    fn spawns(&self, model: &str) -> Vec<u32> {
        let text = std::fs::read_to_string(self.tmp.path().join("spawns")).unwrap_or_default();
        let lines = text.lines().filter_map(|l| l.split_once(' '));
        lines
            .filter(|(m, _)| *m == model)
            .map(|(_, pid)| pid.parse().unwrap())
            .collect()
    }

    fn log(&self, model: &str) -> PathBuf {
        self.tmp.path().join(format!("data/sidecars/{model}.log"))
    }
}

fn model(name: &str) -> NewModel {
    NewModel {
        id: uuid::Uuid::now_v7(),
        name: name.into(),
        display_name: name.into(),
        source: ModelSource::Config,
        backend: BackendKind::LlamaServer,
        capabilities: vec!["chat".into()],
        path: Some("m.gguf".into()),
        sha256: None,
        mmproj_path: None,
        mmproj_sha256: None,
        url: None,
        settings: ModelSettings::default(),
        ctx_size: 8192,
        max_context: 4096,
        max_output_tokens: 1024,
        load_mode: LoadMode::OnDemand,
        idle_unload_ms: 0,
        memory_estimate_mb: 100,
        allowed_plans: vec!["*".into()],
        enabled: true,
        owned_by: "manthan".into(),
        created_at: UnixMillis(1),
    }
}

fn with(name: &str, change: impl FnOnce(&mut NewModel)) -> NewModel {
    let mut model = model(name);
    change(&mut model);
    model
}

fn alive(pid: u32) -> bool {
    let ps = Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output();
    let stat = String::from_utf8(ps.unwrap().stdout).unwrap();
    !stat.trim().is_empty() && !stat.starts_with('Z')
}

fn state(manager: &SidecarManager, model: &str) -> ModelState {
    manager.state(model).unwrap().state
}

async fn until(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "timed out: {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

type Chunks = BoxStream<'static, Result<ChatCompletionChunk, BackendError>>;

/// A running request, after its first chunk.
async fn open_stream(backend: &Arc<dyn Backend>) -> Chunks {
    let ctx = BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    let req = json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]});
    let req: ChatCompletionRequest = serde_json::from_value(req).unwrap();
    let mut stream = backend.chat_stream(req, ctx).await.unwrap();
    stream.next().await.unwrap().unwrap();
    stream
}

fn error(result: Result<Arc<dyn Backend>, BackendError>) -> String {
    match result {
        Ok(_) => panic!("the load must fail"),
        Err(error) => {
            assert!(matches!(error, BackendError::Unavailable { .. }), "{error}");
            error.to_string()
        }
    }
}

/// Counts counter increments and histogram samples by `name{label=value,...}`.
#[derive(Default)]
struct Recorded(Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>);

struct Count(
    Arc<std::sync::Mutex<std::collections::HashMap<String, u64>>>,
    String,
);

impl metrics::CounterFn for Count {
    fn increment(&self, value: u64) {
        *self.0.lock().unwrap().entry(self.1.clone()).or_default() += value;
    }
    fn absolute(&self, _value: u64) {}
}

impl metrics::HistogramFn for Count {
    fn record(&self, _value: f64) {
        *self.0.lock().unwrap().entry(self.1.clone()).or_default() += 1;
    }
}

impl Recorded {
    fn count(&self, series: &str) -> u64 {
        self.0.lock().unwrap().get(series).copied().unwrap_or(0)
    }
    fn series(&self, key: &metrics::Key) -> Arc<Count> {
        let labels: Vec<String> = key
            .labels()
            .map(|l| format!("{}={}", l.key(), l.value()))
            .collect();
        let name = format!("{}{{{}}}", key.name(), labels.join(","));
        Arc::new(Count(self.0.clone(), name))
    }
}

impl metrics::Recorder for Recorded {
    fn describe_counter(
        &self,
        _: metrics::KeyName,
        _: Option<metrics::Unit>,
        _: metrics::SharedString,
    ) {
    }
    fn describe_gauge(
        &self,
        _: metrics::KeyName,
        _: Option<metrics::Unit>,
        _: metrics::SharedString,
    ) {
    }
    fn describe_histogram(
        &self,
        _: metrics::KeyName,
        _: Option<metrics::Unit>,
        _: metrics::SharedString,
    ) {
    }
    fn register_counter(&self, key: &metrics::Key, _: &metrics::Metadata<'_>) -> metrics::Counter {
        metrics::Counter::from_arc(self.series(key))
    }
    fn register_gauge(&self, _: &metrics::Key, _: &metrics::Metadata<'_>) -> metrics::Gauge {
        metrics::Gauge::noop()
    }
    fn register_histogram(
        &self,
        key: &metrics::Key,
        _: &metrics::Metadata<'_>,
    ) -> metrics::Histogram {
        metrics::Histogram::from_arc(self.series(key))
    }
}

// ---- Tests ----

#[tokio::test]
async fn concurrent_callers_share_one_private_sidecar() {
    let bench = Bench::new();
    bench.mode("m", "slow");
    let manager = bench.start(vec![model("m")]).await;
    assert_eq!(state(&manager, "m"), ModelState::Unloaded);
    assert_eq!(manager.state("x"), None);
    assert!(error(manager.ensure_loaded("x").await).contains("unknown model"));

    let calls = (0..10).map(|_| manager.ensure_loaded("m"));
    let backends = futures::future::join_all(calls).await;
    let pids = bench.spawns("m");
    assert_eq!(pids.len(), 1);
    let backend = backends.into_iter().next().unwrap().unwrap();
    drop(open_stream(&backend).await);
    let runtime = manager.state("m").unwrap();
    assert_eq!((runtime.state, runtime.slots_total), (ModelState::Ready, 2));
    assert!(runtime.loaded_at.is_some());

    // The fake printed its key, and the log must not hold it.
    let log = std::fs::read_to_string(bench.log("m")).unwrap();
    assert!(log.contains("loading; key <redacted>"), "{log}");
    let mode = std::fs::metadata(bench.log("m"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    let dir = std::fs::metadata(bench.log("m").parent().unwrap()).unwrap();
    assert_eq!(dir.permissions().mode() & 0o777, 0o700);

    manager.shutdown().await;
    assert!(!alive(pids[0]), "shutdown returns when the process is gone");
    assert!(!bench.log("m").with_extension("pid").exists());
    assert!(error(manager.ensure_loaded("m").await).contains("shutting down"));
}

#[tokio::test]
async fn model_load_fails_on_checksum_mismatch() {
    for when in [VerifyChecksums::Load, VerifyChecksums::Startup] {
        let mut bench = Bench::new();
        bench.config.verify_checksums = when;
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let good = with("good", |m| m.sha256 = Some(abc.into()));
        let bad = with("bad", |m| m.sha256 = Some("00".repeat(32)));
        let proj = with("proj", |m| {
            m.mmproj_path = Some("m.gguf".into());
            m.mmproj_sha256 = Some("00".repeat(32));
        });
        let manager = bench.start(vec![good, bad, proj]).await;
        for name in ["bad", "proj"] {
            assert!(error(manager.ensure_loaded(name).await).contains("checksum"));
            assert_eq!(state(&manager, name), ModelState::Error);
            assert_eq!(bench.spawns(name), [0; 0], "never spawned");
        }
        assert!(manager.ensure_loaded("good").await.is_ok());
        manager.shutdown().await;
    }
}

/// Request 85: every file of a split model is verified, not only the first shard.
#[tokio::test]
async fn model_load_checks_every_shard() {
    for when in [VerifyChecksums::Load, VerifyChecksums::Startup] {
        let mut bench = Bench::new();
        bench.config.verify_checksums = when;
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        std::fs::write(bench.config.models_dir.join("m-2.gguf"), "abc").unwrap();
        let shard = |path: &str, sha256: &str| ModelShard {
            path: path.into(),
            sha256: sha256.into(),
        };
        let split = |name, second: &str| {
            with(name, |m| {
                m.sha256 = Some(abc.into());
                m.settings.shards = vec![shard("m.gguf", abc), shard("m-2.gguf", second)];
            })
        };
        let zeros = "00".repeat(32);
        let missing = with("missing", |m| {
            m.sha256 = Some(abc.into());
            m.settings.shards = vec![shard("m.gguf", abc), shard("m-3.gguf", abc)];
        });
        let rows = vec![split("good", abc), split("bad", &zeros), missing];
        let manager = bench.start(rows).await;
        assert!(error(manager.ensure_loaded("bad").await).contains("checksum"));
        assert_eq!(state(&manager, "bad"), ModelState::Error);
        assert_eq!(bench.spawns("bad"), [0; 0], "never spawned");
        assert!(manager.ensure_loaded("missing").await.is_err());
        assert_eq!(bench.spawns("missing"), [0; 0], "never spawned");
        assert!(manager.ensure_loaded("good").await.is_ok());
        manager.shutdown().await;
    }
}

#[tokio::test]
async fn model_load_rechecks_canonical_path() {
    let bench = Bench::new();
    let secret = bench.tmp.path().join("secret.gguf");
    std::fs::write(&secret, "abc").unwrap();
    symlink(&secret, bench.config.models_dir.join("link.gguf")).unwrap();
    let models = [
        ("link", "link.gguf"),
        ("dots", "../secret.gguf"),
        ("none", "none.gguf"),
    ];
    let rows = models.map(|(name, path)| with(name, |m| m.path = Some(path.into())));
    let manager = bench.start(rows.to_vec()).await;
    for (name, _) in models {
        let error = error(manager.ensure_loaded(name).await);
        assert!(
            !error.contains(bench.tmp.path().to_str().unwrap()),
            "{error}"
        );
        assert_eq!(bench.spawns(name), [0; 0], "never spawned");
    }
    manager.shutdown().await;
}

#[tokio::test]
async fn failed_starts_leave_no_process() {
    for (mode, expected) in [
        ("no_key", "API key"),
        ("exit", "exited"),
        ("never_ready", "startup timeout"),
    ] {
        let mut bench = Bench::new();
        bench.mode("m", mode);
        if mode == "never_ready" {
            bench.config.llama_server.startup_timeout = Duration::from_secs(3);
        }
        let manager = bench.start(vec![model("m")]).await;
        let error = error(manager.ensure_loaded("m").await);
        assert!(error.contains(expected), "{mode}: {error}");
        let runtime = manager.state("m").unwrap();
        assert_eq!(runtime.state, ModelState::Error);
        assert!(runtime.last_error.unwrap().contains(expected));
        tokio::time::sleep(Duration::from_millis(400)).await;
        let pids = bench.spawns("m");
        // A busy machine may not even have run the script when the short timeout hits.
        assert!(
            pids.len() == 1 || mode == "never_ready" && pids.is_empty(),
            "no retry: {pids:?}"
        );
        assert!(!pids.into_iter().any(alive), "{mode}");
        manager.shutdown().await;
    }
}

#[tokio::test]
async fn a_crashed_sidecar_is_restarted() {
    let recorder = Recorded::default();
    let _local = metrics::set_default_local_recorder(&recorder);
    let bench = Bench::new();
    let manager = bench.start(vec![model("m")]).await;
    let backend = manager.ensure_loaded("m").await.unwrap();
    let mut stream = open_stream(&backend).await;
    let first = bench.spawns("m")[0];
    Command::new("/bin/kill")
        .args(["-KILL", &first.to_string()])
        .status()
        .unwrap();
    let last = async {
        loop {
            if let Err(error) = stream.next().await.expect("a crash is no clean end") {
                break error;
            }
        }
    };
    let last = last.await;
    assert!(matches!(last, BackendError::Upstream { .. }), "{last}");
    until("restart", || bench.spawns("m").len() == 2).await;
    let backend = manager.ensure_loaded("m").await.unwrap();
    drop(open_stream(&backend).await);
    // Row 63: the restart and both loads are measured.
    assert_eq!(recorder.count("manthan_backend_restarts_total{model=m}"), 1);
    assert_eq!(recorder.count("manthan_model_load_seconds{model=m}"), 2);

    // A sidecar that runs but does not answer is replaced too.
    let hang = bench.tmp.path().join("hang");
    let second = bench.spawns("m")[1];
    std::fs::write(&hang, "").unwrap();
    until("hung sidecar killed", || !alive(second)).await;
    std::fs::remove_file(hang).unwrap();
    until("second restart", || {
        state(&manager, "m") == ModelState::Ready
    })
    .await;
    manager.shutdown().await;
    assert!(bench.spawns("m").into_iter().all(|pid| !alive(pid)));
}

#[tokio::test]
async fn always_models_stay_and_idle_on_demand_models_go() {
    let bench = Bench::new();
    let idle = |m: &mut NewModel| m.idle_unload_ms = 300;
    let always = with("always", |m| {
        idle(m);
        m.load_mode = LoadMode::Always;
    });
    let off = with("off", |m| {
        m.load_mode = LoadMode::Always;
        m.enabled = false;
    });
    let rows = vec![always, off, with("lazy", idle)];
    bench.flags_for(&rows);
    let manager = bench.start(rows).await;
    until("always", || state(&manager, "always") == ModelState::Ready).await;
    assert_eq!(state(&manager, "off"), ModelState::Disabled);
    assert_eq!(bench.spawns("lazy"), [0; 0]);

    let backend = manager.ensure_loaded("lazy").await.unwrap();
    let stream = open_stream(&backend).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(
        state(&manager, "lazy"),
        ModelState::Ready,
        "in use is not idle"
    );
    drop(stream);
    until("idle unload", || {
        state(&manager, "lazy") == ModelState::Unloaded
    })
    .await;
    assert!(!alive(bench.spawns("lazy")[0]));
    assert_eq!(state(&manager, "always"), ModelState::Ready);

    // Unloaded by hand, it stays down until someone asks.
    manager.unload("always", false).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(state(&manager, "always"), ModelState::Unloaded);
    manager.ensure_loaded("always").await.unwrap();
    manager.shutdown().await;
}

impl Bench {
    /// Registers the rows with the flags, as the server does.
    fn flags_for(&self, rows: &[NewModel]) {
        use manthan_flags::{FlagAdmin, ModelFlagDefaults};
        let defaults = rows.iter().map(|m| ModelFlagDefaults {
            name: m.name.clone(),
            enabled: m.enabled,
            allowed_plans: m.allowed_plans.clone(),
            load_mode: m.load_mode,
            idle_unload: Duration::from_millis(m.idle_unload_ms),
            max_context: m.max_context,
        });
        self.flags.set_models(defaults.collect());
    }
}

#[tokio::test]
async fn least_recently_used_models_make_room() {
    let bench = Bench::new();
    bench.flags.set("models.memory_budget_mb", json!(300));
    let names = ["a", "b", "c", "d"];
    let mut rows: Vec<_> = names.map(model).into();
    rows.push(with("huge", |m| m.memory_estimate_mb = 301));
    rows.push(with("wide", |m| m.memory_estimate_mb = 250));
    let manager = bench.start(rows).await;
    assert!(error(manager.ensure_loaded("huge").await).contains("larger than the memory budget"));
    for name in ["a", "b", "c", "a"] {
        drop(manager.ensure_loaded(name).await.unwrap());
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // `b` is the oldest now.
    drop(manager.ensure_loaded("d").await.unwrap());
    let states = || -> HashMap<&str, ModelState> {
        names.iter().map(|n| (*n, state(&manager, n))).collect()
    };
    let ready = |s: &HashMap<&str, ModelState>| {
        let mut ready: Vec<&str> = s
            .iter()
            .filter(|(_, s)| **s == ModelState::Ready)
            .map(|(n, _)| *n)
            .collect();
        ready.sort_unstable();
        ready.concat()
    };
    assert_eq!(ready(&states()), "acd");
    assert!(
        !alive(bench.spawns("b")[0]),
        "gone before the new one starts"
    );

    // A model with a request in flight stays, and so does one just handed out.
    let a = manager.ensure_loaded("a").await.unwrap();
    let stream = open_stream(&a).await;
    let pinned = manager.ensure_loaded("c").await.unwrap();
    assert!(error(manager.ensure_loaded("wide").await).contains("in use"));
    assert_eq!(ready(&states()), "acd", "nothing is evicted in vain");
    drop(manager.ensure_loaded("b").await.unwrap());
    assert_eq!(ready(&states()), "abc");
    drop((stream, pinned));
    until("slots free", || manager.state("a").unwrap().slots_busy == 0).await;
    manager.ensure_loaded("wide").await.unwrap();
    assert_eq!(ready(&states()), "");
    manager.shutdown().await;
}

#[tokio::test]
async fn on_demand_model_not_evicted_before_min_residency() {
    let bench = Bench::new();
    bench.flags.set("models.memory_budget_mb", json!(256));
    bench.flags.set("models.min_resident", json!("60s"));
    let big = |name| with(name, |m| m.memory_estimate_mb = 200);
    let manager = bench.start(vec![big("a"), big("b")]).await;
    drop(manager.ensure_loaded("a").await.unwrap());
    let refusal = manager.ensure_loaded("b").await.err().expect("no room yet");
    assert!(
        refusal.to_string().contains("not enough memory"),
        "{refusal}"
    );
    // Row 51: the client is told when `a` may make room.
    let BackendError::Unavailable { retry_after, .. } = refusal else {
        panic!("{refusal}")
    };
    let retry_after = retry_after.expect("the rest of models.min_resident");
    assert!(retry_after > Duration::from_secs(50) && retry_after <= Duration::from_secs(60));
    assert_eq!(state(&manager, "a"), ModelState::Ready);
    assert_eq!(bench.spawns("b"), [0; 0]);
    bench.flags.set("models.min_resident", json!("0s"));
    drop(manager.ensure_loaded("b").await.unwrap());
    assert_eq!(state(&manager, "a"), ModelState::Unloaded);
    manager.shutdown().await;
}

#[tokio::test]
async fn unload_waits_for_requests_unless_forced() {
    let bench = Bench::new();
    bench.mode("slow", "never_ready");
    let manager = Arc::new(bench.start(vec![model("m"), model("slow")]).await);
    let backend = manager.ensure_loaded("m").await.unwrap();
    let mut stream = open_stream(&backend).await;
    let polite = tokio::spawn({
        let manager = manager.clone();
        async move { manager.unload("m", false).await }
    });
    until("draining", || state(&manager, "m") == ModelState::Unloading).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!polite.is_finished());
    assert!(stream.next().await.unwrap().is_ok(), "the request goes on");
    drop(stream);
    polite.await.unwrap().unwrap();
    assert!(!alive(bench.spawns("m")[0]));

    let backend = manager.ensure_loaded("m").await.unwrap();
    let stream = open_stream(&backend).await;
    manager.unload("m", true).await.unwrap();
    assert!(!alive(bench.spawns("m")[1]));
    let chunks: Vec<_> = stream.collect().await;
    assert!(chunks.last().unwrap().is_err());

    // A load can be stopped as well.
    let waiter = tokio::spawn({
        let manager = manager.clone();
        async move { manager.ensure_loaded("slow").await.err() }
    });
    until("spawned", || bench.spawns("slow").len() == 1).await;
    manager.unload("slow", true).await.unwrap();
    assert!(waiter.await.unwrap().is_some());
    assert!(!alive(bench.spawns("slow")[0]));
    assert_eq!(state(&manager, "slow"), ModelState::Unloaded);
    manager.shutdown().await;
}

#[tokio::test]
async fn reload_follows_the_model_rows() {
    let bench = Bench::new();
    let (keep, change) = (model("keep"), model("change"));
    let manager = bench
        .start(vec![keep.clone(), change.clone(), model("gone")])
        .await;
    for name in ["keep", "change", "gone"] {
        drop(manager.ensure_loaded(name).await.unwrap());
    }
    let mut changed = change;
    changed.ctx_size = 1024;
    let mut renamed = keep;
    renamed.display_name = "Other".into();
    let mock = with("mock", |m| m.backend = BackendKind::Mock);
    bench.sync(vec![renamed, changed, mock]).await;
    let updates = manager.subscribe();
    manager.reload().await.unwrap();
    assert!(updates.has_changed().unwrap());
    assert_eq!(manager.state("gone"), None);
    until("stopped", || {
        !alive(bench.spawns("gone")[0]) && !alive(bench.spawns("change")[0])
    })
    .await;
    assert_eq!(state(&manager, "keep"), ModelState::Ready);
    assert_eq!(bench.spawns("keep").len(), 1);
    drop(manager.ensure_loaded("change").await.unwrap());
    assert_eq!(
        manager.ensure_loaded("mock").await.unwrap().model_name(),
        "mock"
    );
    manager.shutdown().await;
}

#[tokio::test]
async fn dropping_the_manager_stops_the_sidecars() {
    let bench = Bench::new();
    bench.mode("loading", "never_ready");
    let manager = bench.start(vec![model("m"), model("loading")]).await;
    drop(manager.ensure_loaded("m").await.unwrap());
    let load = tokio::time::timeout(Duration::from_secs(2), manager.ensure_loaded("loading"));
    assert!(
        load.await.is_err(),
        "still loading: the load outlives its caller"
    );
    let pids = [bench.spawns("m")[0], bench.spawns("loading")[0]];
    assert!(pids.iter().all(|pid| alive(*pid)));
    drop(manager);
    until("stopped", || !pids.iter().any(|pid| alive(*pid))).await;
}

type Change = fn(&mut BackendsConfig);

#[tokio::test]
async fn bad_configuration_is_refused_at_start() {
    let data = |b: &Bench| b.tmp.path().join("data");
    let cases: [(&str, Change); 4] = [
        ("host", |c| c.llama_server.host = "0.0.0.0".parse().unwrap()),
        ("port_range", |c| c.llama_server.port_range = "9-1".into()),
        ("extra_args", |c| {
            c.llama_server.extra_args = vec!["--host=0.0.0.0".into()];
        }),
        ("env_passthrough", |c| {
            c.llama_server.env_passthrough = vec!["LLAMA_ARG_HOST".into()];
        }),
    ];
    for (expected, change) in cases {
        let mut bench = Bench::new();
        change(&mut bench.config);
        let dir: &Path = &data(&bench);
        let (db, flags, clock) = (bench.db.clone(), bench.flags.clone(), Arc::new(SystemClock));
        let result = SidecarManager::start(bench.config.clone(), dir, db, flags, clock).await;
        let Err(ManagerError::Config { key, .. }) = result else {
            panic!("{expected} must be refused");
        };
        assert!(key.ends_with(expected));
    }
}
