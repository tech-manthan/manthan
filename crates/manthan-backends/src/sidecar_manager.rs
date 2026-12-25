//! [`SidecarManager`]: which models are loaded, within the memory budget.
//!
//! Each model is an [`Entry`] with one [`Phase`]. All decisions happen under one short lock;
//! loading, draining and supervising run in tasks. A phase leaves `Ready` or `Unloading` only when
//! the supervisor has reaped the process, so a model never has two processes.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_config::{BackendsConfig, Secret, VerifyChecksums};
use manthan_db::{ModelRepo, ModelRow, ModelShard, RepoError};
use manthan_flags::{EvalContext, Flags, FlagsExt};
use manthan_protocol::manthan::admin::{BackendKind, LoadMode, ModelRuntime, ModelState};
use manthan_protocol::openai::audio::Transcription;
use manthan_protocol::openai::rerank::{RerankRequest, RerankResponse};
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, CompletionRequest,
    EmbeddingRequest, EmbeddingResponse, TextCompletion,
};
use manthan_protocol::time::Clock;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::files::verify_sha256;
use crate::process::{
    self, Sidecar, StartError, create_private_dir, free_port, parse_port_range, reap_orphans,
    resolve_binary,
};
use crate::{
    Backend, BackendError, BackendHealth, BackendRequestCtx, Capacity, Engine, MockBackend,
    ModelFileError, ModelManager, OpenAiCompatBackend, SidecarLaunch, SidecarSpec,
    SidecarSpecError, TranscriptionJob, WorkerDirectory, WorkerPool, backend_http_client,
    resolve_model_path, validate_env_passthrough, validate_extra_args,
};

/// How long a backend given out by `ensure_loaded` protects its model before the first request.
const PIN_TIME: Duration = Duration::from_secs(10);
/// A request waits for a restart that is this close; for a later one it fails at once.
const SHORT_WAIT: Duration = Duration::from_secs(5);
/// Failed health checks in a row before a sidecar counts as hung.
const MAX_FAILED_CHECKS: u32 = 3;
const DRAIN_POLL: Duration = Duration::from_millis(50);

/// The manager cannot start with this configuration.
#[derive(thiserror::Error, Debug)]
pub enum ManagerError {
    /// A bad key in `[backends]`.
    #[error("{key}: {problem}")]
    Config {
        /// The key.
        key: &'static str,
        /// What is wrong.
        problem: String,
    },
    /// `{data.dir}/sidecars` cannot be created.
    #[error("cannot create the sidecar directory: {0}")]
    Directory(std::io::Error),
    /// The HTTP client cannot be built.
    #[error("cannot build the backend HTTP client")]
    Http(#[from] reqwest::Error),
    /// The model rows cannot be read.
    #[error(transparent)]
    Repo(#[from] RepoError),
}

/// The real [`ModelManager`]. Call [`ModelManager::shutdown`] before exit; dropping it stops the
/// sidecars too, but does not wait.
pub struct SidecarManager {
    inner: Arc<Inner>,
}

struct Inner {
    config: BackendsConfig,
    ports: Option<(u16, u16)>,
    dir: PathBuf,
    http: reqwest::Client,
    repo: Arc<dyn ModelRepo>,
    flags: Arc<dyn Flags>,
    clock: Arc<dyn Clock>,
    /// Registered workers, for models served by them.
    workers: Arc<WorkerDirectory>,
    state: Mutex<State>,
    /// Files that passed, for `verify_checksums = "startup"`.
    verified: Mutex<HashSet<(PathBuf, String)>>,
    version: watch::Sender<u64>,
    root: CancellationToken,
    tasks: TaskTracker,
}

#[derive(Default)]
struct State {
    entries: BTreeMap<String, Entry>,
    closing: bool,
}

type Done = watch::Receiver<Option<Result<(), BackendError>>>;
type Gone = watch::Receiver<bool>;

enum Phase {
    Idle,
    Loading {
        done: Done,
        cancel: CancellationToken,
        port: Option<u16>,
    },
    Ready(Running),
    Unloading(Running),
}

#[derive(Clone)]
struct Running {
    backend: Arc<dyn Backend>,
    since: Instant,
    loaded_at: i64,
    stop: CancellationToken,
    gone: Gone,
}

struct Entry {
    row: ModelRow,
    phase: Phase,
    last_used: Instant,
    last_error: Option<String>,
    /// Failures in a row, for the backoff.
    failures: u32,
    retry_at: Option<Instant>,
    /// Crashed: load again without waiting for a request.
    restart: bool,
    /// Unloaded by an admin: stay down until a request comes.
    held: bool,
    /// The row is gone; the entry goes when its process is.
    removed: bool,
    pins: Vec<Weak<Pin>>,
}

impl Entry {
    fn new(row: ModelRow) -> Self {
        Self {
            row,
            phase: Phase::Idle,
            last_used: Instant::now(),
            last_error: None,
            failures: 0,
            retry_at: None,
            restart: false,
            held: false,
            removed: false,
            pins: Vec::new(),
        }
    }

    fn memory_mb(&self) -> u64 {
        match self.row.backend {
            BackendKind::OpenaiCompat => 0,
            BackendKind::LlamaServer | BackendKind::Mock => self.row.memory_estimate_mb.into(),
        }
    }

    /// Requests are running, or a caller holds a backend it has not used yet.
    fn in_use(&mut self) -> bool {
        self.pins
            .retain(|pin| pin.upgrade().is_some_and(|p| p.active()));
        let busy = match &self.phase {
            Phase::Ready(run) | Phase::Unloading(run) => run.backend.capacity().slots_busy > 0,
            Phase::Idle | Phase::Loading { .. } => false,
        };
        busy || !self.pins.is_empty()
    }

    fn fail(&mut self, error: String, max_backoff: Duration) {
        self.failures = self.failures.saturating_add(1);
        self.retry_at = Some(Instant::now() + backoff(self.failures, max_backoff));
        self.last_error = Some(error);
    }
}

/// 1 s, 2 s, 4 s, ... up to `max`.
fn backoff(failures: u32, max: Duration) -> Duration {
    let seconds = 1_u64 << failures.saturating_sub(1).min(30);
    Duration::from_secs(seconds).min(max)
}

fn unavailable(message: impl Into<String>) -> BackendError {
    BackendError::unavailable(message)
}

/// `model_unavailable` that may succeed after `retry_after`.
fn unavailable_for(message: impl Into<String>, retry_after: Option<Duration>) -> BackendError {
    BackendError::Unavailable {
        message: message.into(),
        retry_after,
    }
}

impl SidecarManager {
    /// Checks the configuration, stops sidecars left behind by a killed server, reads the models
    /// and starts loading the `always` ones. It returns before they are ready.
    ///
    /// `data_dir` is `data.dir`; logs go to `{data_dir}/sidecars`.
    pub async fn start(
        config: BackendsConfig,
        data_dir: &Path,
        repo: Arc<dyn ModelRepo>,
        flags: Arc<dyn Flags>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, ManagerError> {
        let workers = Arc::new(WorkerDirectory::new(
            backend_http_client()?,
            None,
            flags.clone(),
            clock.clone(),
        ));
        Self::start_with_workers(config, data_dir, repo, flags, clock, workers).await
    }

    /// [`Self::start`], with the directory of registered workers that serves models without a
    /// `url` or `path`.
    ///
    /// # Errors
    /// As [`Self::start`].
    pub async fn start_with_workers(
        config: BackendsConfig,
        data_dir: &Path,
        repo: Arc<dyn ModelRepo>,
        flags: Arc<dyn Flags>,
        clock: Arc<dyn Clock>,
        workers: Arc<WorkerDirectory>,
    ) -> Result<Self, ManagerError> {
        let ports = check_config(&config)?;
        let dir = data_dir.join("sidecars");
        create_private_dir(&dir).map_err(ManagerError::Directory)?;
        reap_orphans(&dir).await;
        let inner = Arc::new(Inner {
            ports,
            dir,
            http: backend_http_client()?,
            config,
            repo,
            flags,
            clock,
            workers,
            state: Mutex::default(),
            verified: Mutex::default(),
            version: watch::Sender::new(0),
            root: CancellationToken::new(),
            tasks: TaskTracker::new(),
        });
        let manager = Self { inner };
        manager.reload().await?;
        if manager.inner.config.verify_checksums == VerifyChecksums::Startup {
            manager.inner.verify_all().await;
        }
        let inner = manager.inner.clone();
        let every = inner.config.llama_server.health_interval;
        let every = every.clamp(Duration::from_millis(50), Duration::from_secs(1));
        manager.inner.tasks.spawn(async move {
            while inner
                .root
                .run_until_cancelled(async {
                    inner.tick();
                    tokio::time::sleep(every).await;
                })
                .await
                .is_some()
            {}
        });
        Ok(manager)
    }
}

impl Drop for SidecarManager {
    fn drop(&mut self) {
        self.inner.lock().closing = true;
        self.inner.root.cancel();
    }
}

/// The shards of a split model other than the one in `path`/`sha256`, which is checked
/// on its own. `settings.shards` lists every file, first shard first.
fn other_shards(row: &ModelRow) -> impl Iterator<Item = &ModelShard> {
    row.settings.shards.iter().filter(move |shard| {
        !(Some(shard.path.as_str()) == row.path.as_deref()
            && Some(shard.sha256.as_str()) == row.sha256.as_deref())
    })
}

fn check_config(config: &BackendsConfig) -> Result<Option<(u16, u16)>, ManagerError> {
    let server = &config.llama_server;
    let error = |key, problem: String| Err(ManagerError::Config { key, problem });
    if server.host != std::net::Ipv4Addr::LOCALHOST {
        return error("backends.llama_server.host", "must be 127.0.0.1".to_owned());
    }
    if let Err(args) = validate_extra_args(&server.extra_args) {
        let problem = format!("reserved flags: {}", args.join(", "));
        return error("backends.llama_server.extra_args", problem);
    }
    if let Err(names) = validate_env_passthrough(&server.env_passthrough) {
        let problem = format!("reserved names: {}", names.join(", "));
        return error("backends.llama_server.env_passthrough", problem);
    }
    for (key, env_key, gpu) in [
        (
            "backends.vllm.extra_args",
            "backends.vllm.env_passthrough",
            &config.vllm,
        ),
        (
            "backends.sglang.extra_args",
            "backends.sglang.env_passthrough",
            &config.sglang,
        ),
    ] {
        if let Err(args) = crate::args::validate_gpu_args(&gpu.extra_args) {
            return error(key, format!("reserved flags: {}", args.join(", ")));
        }
        if let Err(names) = validate_env_passthrough(&gpu.env_passthrough) {
            return error(env_key, format!("reserved names: {}", names.join(", ")));
        }
    }
    let Ok(ports) = parse_port_range(&server.port_range) else {
        let problem = "must be empty or \"low-high\"".to_owned();
        return error("backends.llama_server.port_range", problem);
    };
    Ok(ports)
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.version.send_modify(|v| *v += 1);
    }

    fn max_backoff(&self) -> Duration {
        self.config.llama_server.restart_backoff_max
    }

    /// The flags fall back to the row, so a model the flags do not know yet still works.
    fn enabled(&self, row: &ModelRow) -> bool {
        let key = format!("models.{}.enabled", row.name);
        let value = self.flags.evaluate(&key, &EvalContext::default());
        value
            .ok()
            .and_then(|e| e.value.as_bool())
            .unwrap_or(row.enabled)
    }

    /// Loaded at start and kept. A disabled model is not.
    fn always(&self, row: &ModelRow) -> bool {
        let key = format!("models.{}.load_mode", row.name);
        let value = self.flags.evaluate(&key, &EvalContext::default());
        let mode = value
            .ok()
            .and_then(|e| serde_json::from_value(e.value).ok());
        mode.unwrap_or(row.load_mode) == LoadMode::Always && self.enabled(row)
    }

    /// Zero = never.
    fn idle_unload(&self, row: &ModelRow) -> Duration {
        let key = format!("models.{}.idle_unload", row.name);
        let value = self.flags.evaluate(&key, &EvalContext::default()).ok();
        let value =
            value.and_then(|e| manthan_config::duration::parse_duration(e.value.as_str()?).ok());
        value.unwrap_or(Duration::from_millis(row.idle_unload_ms))
    }

    /// Periodic work: keep `always` models up, restart crashed ones, unload idle ones.
    fn tick(self: &Arc<Self>) {
        let mut state = self.lock();
        if state.closing {
            return;
        }
        let now = Instant::now();
        let names: Vec<String> = state.entries.keys().cloned().collect();
        for name in names {
            let Some(entry) = state.entries.get_mut(&name) else {
                continue;
            };
            if entry.in_use() {
                entry.last_used = now;
            }
            let always = self.always(&entry.row);
            match &entry.phase {
                Phase::Idle => {
                    let due = entry.retry_at.is_none_or(|at| at <= now);
                    let wanted = (always || entry.restart) && !entry.held && !entry.removed;
                    if !(due && wanted) {
                        continue;
                    }
                    if let Err(error) = self.begin_load(&mut state, &name) {
                        tracing::warn!(model = name, %error, "cannot load the model now");
                        if let Some(entry) = state.entries.get_mut(&name) {
                            entry.restart = false;
                            entry.last_error = Some(error.to_string());
                            entry.retry_at = Some(now + backoff(4, self.max_backoff()));
                        }
                        self.changed();
                    }
                }
                Phase::Ready(_) if !always => {
                    let idle = self.idle_unload(&entry.row);
                    if !idle.is_zero() && now.duration_since(entry.last_used) >= idle {
                        tracing::info!(model = name, "unloading the idle model");
                        self.begin_unload(entry, true);
                    }
                }
                _ => {}
            }
        }
    }

    /// Reserves memory, starts evictions and the load. Call with the entry idle.
    fn begin_load(self: &Arc<Self>, state: &mut State, name: &str) -> Result<Done, BackendError> {
        let (victims, must_wait) = self.make_room(state, name)?;
        for victim in &victims {
            if let Some(entry) = state.entries.get_mut(victim) {
                tracing::info!(model = victim, for_model = name, "evicting the model");
                self.begin_unload(entry, true);
            }
        }
        let waits: Vec<Gone> = state
            .entries
            .values()
            .filter_map(|e| match &e.phase {
                Phase::Unloading(run) if must_wait => Some(run.gone.clone()),
                _ => None,
            })
            .collect();
        let entry = state.entries.get_mut(name);
        let entry = entry.ok_or_else(|| unavailable("unknown model"))?;
        let (done_tx, done) = watch::channel(None);
        let cancel = self.root.child_token();
        entry.phase = Phase::Loading {
            done: done.clone(),
            cancel: cancel.clone(),
            port: None,
        };
        entry.held = false;
        if entry.restart {
            // Row 63: a start after a crash.
            metrics::counter!("manthan_backend_restarts_total", "model" => name.to_owned())
                .increment(1);
        }
        let (inner, row) = (self.clone(), entry.row.clone());
        self.tasks.spawn(async move {
            for mut gone in waits {
                let _ = cancel.run_until_cancelled(gone.wait_for(|g| *g)).await;
            }
            let started = Instant::now();
            let result = inner.load(&row, &cancel).await;
            let result = inner.finish_load(&row.name, result, &cancel).await;
            if result.is_ok() {
                metrics::histogram!("manthan_model_load_seconds", "model" => row.name.clone())
                    .record(started.elapsed());
            }
            done_tx.send_replace(Some(result));
        });
        self.changed();
        Ok(done)
    }

    /// The models to evict so that `name` fits, least recently used first, and whether processes
    /// that are stopping must be gone before the load.
    fn make_room(
        &self,
        state: &mut State,
        name: &str,
    ) -> Result<(Vec<String>, bool), BackendError> {
        let budget = self
            .flags
            .models_memory_budget_mb(&EvalContext::default())
            .into();
        let min_resident = self.flags.models_min_resident(&EvalContext::default());
        let need = state.entries.get(name).map_or(0, Entry::memory_mb);
        if need == 0 {
            return Ok((Vec::new(), false));
        }
        if need > budget {
            return Err(unavailable("the model is larger than the memory budget"));
        }
        let (mut used, mut stopping) = (need, 0);
        let mut candidates = Vec::new();
        // The soonest moment a model that is only protected by `models.min_resident` may go.
        let mut settles_in: Option<Duration> = None;
        for (other, entry) in &mut state.entries {
            let in_use = entry.in_use();
            match &entry.phase {
                Phase::Idle => {}
                Phase::Unloading(_) => stopping += entry.memory_mb(),
                Phase::Loading { .. } => used += entry.memory_mb(),
                Phase::Ready(run) => {
                    used += entry.memory_mb();
                    let age = run.since.elapsed();
                    let settled = age >= min_resident;
                    let evictable = entry.memory_mb() > 0 && !in_use && !self.always(&entry.row);
                    if evictable && settled {
                        candidates.push((entry.last_used, other.clone(), entry.memory_mb()));
                    } else if evictable {
                        let left = min_resident.saturating_sub(age);
                        settles_in = Some(settles_in.map_or(left, |s| s.min(left)));
                    }
                }
            }
        }
        if used + stopping <= budget {
            return Ok((Vec::new(), false));
        }
        candidates.sort();
        let mut victims = Vec::new();
        for (_, other, memory) in candidates {
            if used <= budget {
                break;
            }
            used -= memory;
            victims.push(other);
        }
        if used > budget {
            return Err(unavailable_for(
                "not enough memory while other models are in use",
                settles_in,
            ));
        }
        Ok((victims, true))
    }

    async fn load(
        &self,
        row: &ModelRow,
        cancel: &CancellationToken,
    ) -> Result<(Arc<dyn Backend>, Option<Sidecar>), LoadError> {
        match row.backend {
            BackendKind::Mock => Ok((Arc::new(MockBackend::new(row.name.as_str())), None)),
            BackendKind::OpenaiCompat if row.url.is_some() => {
                Ok((Arc::new(self.remote(row)?), None))
            }
            BackendKind::OpenaiCompat if !(Engine::of(row).is_gpu() && row.path.is_some()) => {
                let pool = WorkerPool::new(row.clone(), self.workers.clone(), self.flags.clone());
                Ok((Arc::new(pool), None))
            }
            BackendKind::OpenaiCompat | BackendKind::LlamaServer => {
                let sidecar = self.spawn(row, cancel).await?;
                Ok((sidecar.backend.clone(), Some(sidecar)))
            }
        }
    }

    fn remote(&self, row: &ModelRow) -> Result<OpenAiCompatBackend, LoadError> {
        let url = row.url.as_deref().and_then(|u| u.parse::<url::Url>().ok());
        let url = url.filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host());
        let url = url.ok_or(LoadError::Model("url is missing or not an http(s) URL"))?;
        let key = match &row.settings.api_key_env {
            None => None,
            Some(name) => {
                let key = std::env::var(name).ok().filter(|k| !k.is_empty());
                let missing = LoadError::Model("the variable named by api_key_env is not set");
                Some(Secret::new(key.ok_or(missing)?))
            }
        };
        Ok(OpenAiCompatBackend::new(url, key, self.http.clone())
            .with_model(&row.name, row.settings.parallel.max(1))
            .with_max_output_tokens(row.max_output_tokens)
            .with_flags(self.flags.clone()))
    }

    async fn spawn(
        &self,
        row: &ModelRow,
        cancel: &CancellationToken,
    ) -> Result<Sidecar, LoadError> {
        // The name becomes a file name and an argument.
        let name_ok = row.name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && row.name.len() <= 64
            && row
                .name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
        if !name_ok {
            return Err(LoadError::Model("invalid model name"));
        }
        let path = row
            .path
            .as_deref()
            .ok_or(LoadError::Model("path is missing"))?;
        if Engine::of(row).is_gpu() {
            return self.spawn_gpu(row, path, cancel).await;
        }
        let always_check = self.config.verify_checksums == VerifyChecksums::Load;
        let model_file = self
            .check_file(path, row.sha256.as_deref(), always_check, cancel)
            .await?;
        // A split model is loaded through its first shard; llama-server opens the rest
        // itself, so each of them is checked here too.
        for shard in other_shards(row) {
            self.check_file(&shard.path, Some(&shard.sha256), always_check, cancel)
                .await?;
        }
        let mmproj_file = match &row.mmproj_path {
            Some(path) => {
                let sum = row.mmproj_sha256.as_deref();
                Some(self.check_file(path, sum, always_check, cancel).await?)
            }
            None => None,
        };
        let server = &self.config.llama_server;
        let whisper = &self.config.whisper;
        let path = std::env::var_os("PATH");
        let engine = Engine::of(row);
        let (binary, extra_args, timeout, missing) = match engine {
            Engine::LlamaServer => (
                &server.binary,
                server.extra_args.clone(),
                server.startup_timeout,
                "llama-server is not installed",
            ),
            Engine::Whisper => (
                &whisper.binary,
                whisper.extra_args.clone(),
                whisper.startup_timeout,
                "whisper-server is not installed",
            ),
            Engine::Vllm | Engine::Sglang => return Err(LoadError::Model("not a GPU engine path")),
        };
        let binary = resolve_binary(binary, path.as_deref()).ok_or(LoadError::Model(missing))?;
        let ffmpeg = match (engine, whisper.convert) {
            (Engine::Whisper, true) => Some(
                resolve_binary(&whisper.ffmpeg, path.as_deref())
                    .ok_or(LoadError::Model("ffmpeg is not installed"))?,
            ),
            _ => None,
        };
        let work_dir = self.dir.join(format!("{}.work", row.name));
        if engine == Engine::Whisper {
            for sub in ["public", "tmp"] {
                create_private_dir(&work_dir.join(sub))
                    .map_err(|_| LoadError::Model("cannot create the sidecar work directory"))?;
            }
        }
        let launch = SidecarLaunch {
            binary,
            port: self.reserve_port(&row.name)?,
            model_file,
            mmproj_file,
            extra_args,
            env_passthrough: server.env_passthrough.clone(),
            work_dir,
            threads: whisper.threads,
            ffmpeg,
            launcher_args: Vec::new(),
        };
        let spec = SidecarSpec::build(row, launch, |name| std::env::var(name).ok())?;
        let flags = self.flags.clone();
        let started = process::start(&spec, &self.dir, &self.http, flags, timeout, cancel).await;
        Ok(started?)
    }

    /// vLLM or SGLang on this machine. `path` is a directory under `models_dir` when one exists
    /// there, else a Hugging Face repository id that the engine downloads itself.
    async fn spawn_gpu(
        &self,
        row: &ModelRow,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Sidecar, LoadError> {
        let engine = Engine::of(row);
        let gpu = match engine {
            Engine::Sglang => &self.config.sglang,
            _ => &self.config.vllm,
        };
        let model_file = match resolve_model_path(&self.config.models_dir, path) {
            Ok(local) if local.exists() => local,
            _ => PathBuf::from(path),
        };
        let binary = resolve_binary(&gpu.binary, std::env::var_os("PATH").as_deref())
            .ok_or(LoadError::Model("the GPU engine is not installed"))?;
        let work_dir = self.dir.join(format!("{}.work", row.name));
        create_private_dir(&work_dir)
            .map_err(|_| LoadError::Model("cannot create the sidecar work directory"))?;
        let launch = SidecarLaunch {
            binary,
            port: self.reserve_port(&row.name)?,
            model_file,
            mmproj_file: None,
            extra_args: gpu.extra_args.clone(),
            env_passthrough: gpu.env_passthrough.clone(),
            work_dir,
            threads: 0,
            ffmpeg: None,
            launcher_args: gpu.launcher_args.clone(),
        };
        let spec = SidecarSpec::build(row, launch, |name| std::env::var(name).ok())?;
        let flags = self.flags.clone();
        let timeout = gpu.startup_timeout;
        let started = process::start(&spec, &self.dir, &self.http, flags, timeout, cancel).await;
        Ok(started?)
    }

    /// Two loads at once must not pick the same port of a range.
    fn reserve_port(&self, name: &str) -> Result<u16, StartError> {
        let mut state = self.lock();
        let reserved = state.entries.values().filter_map(|e| match e.phase {
            Phase::Loading { port, .. } => port,
            _ => None,
        });
        let chosen = free_port(self.ports, &reserved.collect::<Vec<_>>())?;
        if let Some(Entry {
            phase: Phase::Loading { port, .. },
            ..
        }) = state.entries.get_mut(name)
        {
            *port = Some(chosen);
        }
        Ok(chosen)
    }

    /// Resolves the path and, unless checksums are off, compares the hash.
    async fn check_file(
        &self,
        path: &str,
        sha256: Option<&str>,
        always_check: bool,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, ModelFileError> {
        let file = resolve_model_path(&self.config.models_dir, path)?;
        if self.config.verify_checksums == VerifyChecksums::Off {
            return Ok(file);
        }
        let Some(sha256) = sha256 else {
            tracing::warn!(path, "the model file has no sha256, so it is not verified");
            return Ok(file);
        };
        let known = (file.clone(), sha256.to_owned());
        let seen = |set: &Mutex<HashSet<_>>| {
            set.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(&known)
        };
        if !always_check && seen(&self.verified) {
            return Ok(file);
        }
        let (target, sum, token) = (file.clone(), sha256.to_owned(), cancel.clone());
        let check = tokio::task::spawn_blocking(move || verify_sha256(&target, &sum, &token));
        check.await.map_err(|_| ModelFileError::Unreadable)??;
        self.verified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(known);
        Ok(file)
    }

    async fn verify_all(&self) {
        let rows: Vec<ModelRow> = self
            .lock()
            .entries
            .values()
            .map(|e| e.row.clone())
            .collect();
        for row in rows
            .iter()
            .filter(|r| r.backend == BackendKind::LlamaServer)
        {
            let shards =
                other_shards(row).map(|s| (Some(s.path.as_str()), Some(s.sha256.as_str())));
            let files = [
                (row.path.as_deref(), row.sha256.as_deref()),
                (row.mmproj_path.as_deref(), row.mmproj_sha256.as_deref()),
            ];
            for (path, sum) in files.into_iter().chain(shards) {
                let Some(path) = path else { continue };
                let result = self.check_file(path, sum, true, &self.root).await;
                if let Err(error) = result {
                    tracing::error!(model = row.name, %error, "model file check failed");
                    if let Some(entry) = self.lock().entries.get_mut(&row.name) {
                        entry.last_error = Some(error.to_string());
                    }
                }
            }
        }
    }

    /// Publishes the loaded model and starts its supervisor, or records the failure.
    async fn finish_load(
        self: &Arc<Self>,
        name: &str,
        result: Result<(Arc<dyn Backend>, Option<Sidecar>), LoadError>,
        cancel: &CancellationToken,
    ) -> Result<(), BackendError> {
        let (error, unwanted) = {
            let mut state = self.lock();
            let Some(entry) = state.entries.get_mut(name) else {
                return Err(unavailable("unknown model"));
            };
            match result {
                Ok((backend, sidecar)) if !cancel.is_cancelled() => {
                    let (gone_tx, gone) = watch::channel(false);
                    let run = Running {
                        backend,
                        since: Instant::now(),
                        loaded_at: self.clock.now().as_secs(),
                        stop: self.root.child_token(),
                        gone,
                    };
                    let (inner, name, stop) = (self.clone(), name.to_owned(), run.stop.clone());
                    entry.phase = Phase::Ready(run);
                    entry.last_used = Instant::now();
                    entry.last_error = None;
                    entry.retry_at = None;
                    entry.restart = false;
                    self.tasks.spawn(async move {
                        let crash = inner.supervise(sidecar, &stop).await;
                        inner.exited(&name, crash);
                        gone_tx.send_replace(true);
                    });
                    (None, None)
                }
                Ok((_, sidecar)) => (Some(StartError::Cancelled.into()), sidecar),
                Err(error) => (Some(error), None),
            }
        };
        if let Some(mut sidecar) = unwanted {
            sidecar.stop().await;
        }
        let Some(error) = error else {
            self.changed();
            return Ok(());
        };
        let mut state = self.lock();
        if let Some(entry) = state.entries.get_mut(name) {
            entry.phase = Phase::Idle;
            entry.restart = false;
            if !cancel.is_cancelled() {
                tracing::error!(model = name, %error, "the model failed to load");
                entry.fail(error.to_string(), self.max_backoff());
            }
            if entry.removed {
                state.entries.remove(name);
            }
        }
        drop(state);
        self.changed();
        Err(unavailable(error.to_string()))
    }

    /// Waits for the end of a running model. Returns why it crashed, or `None` if it was stopped.
    async fn supervise(
        &self,
        sidecar: Option<Sidecar>,
        stop: &CancellationToken,
    ) -> Option<&'static str> {
        let Some(mut sidecar) = sidecar else {
            stop.cancelled().await;
            return None;
        };
        let every = self
            .config
            .llama_server
            .health_interval
            .max(Duration::from_millis(10));
        let answer_within = every.max(Duration::from_secs(1));
        let backend = sidecar.backend.clone();
        let hung = async {
            let mut failed = 0;
            while failed < MAX_FAILED_CHECKS {
                tokio::time::sleep(every).await;
                let check = tokio::time::timeout(answer_within, backend.health());
                let healthy = check.await == Ok(BackendHealth::Ready);
                failed = if healthy { 0 } else { failed + 1 };
            }
        };
        let crash = tokio::select! {
            biased;
            () = stop.cancelled() => None,
            _ = sidecar.child.wait() => Some("the sidecar exited unexpectedly"),
            () = hung => Some("the sidecar stopped answering"),
        };
        sidecar.stop().await;
        crash
    }

    /// The process is gone.
    fn exited(&self, name: &str, crash: Option<&'static str>) {
        let mut state = self.lock();
        if let Some(entry) = state.entries.get_mut(name) {
            let phase = std::mem::replace(&mut entry.phase, Phase::Idle);
            entry.pins.clear();
            if let (Some(reason), Phase::Ready(run)) = (crash, phase) {
                tracing::error!(model = name, reason, "the model crashed");
                if run.since.elapsed() >= self.max_backoff() {
                    entry.failures = 0;
                }
                entry.fail(reason.to_owned(), self.max_backoff());
                entry.restart = true;
            }
            if entry.removed {
                state.entries.remove(name);
            }
        }
        drop(state);
        self.changed();
    }

    /// Stops a ready model: now, or when its requests are done. New callers wait for the end and
    /// load it again.
    fn begin_unload(self: &Arc<Self>, entry: &mut Entry, now: bool) {
        let Phase::Ready(run) = &entry.phase else {
            return;
        };
        let run = run.clone();
        entry.phase = Phase::Unloading(run.clone());
        self.changed();
        if now {
            run.stop.cancel();
            return;
        }
        let (inner, name) = (self.clone(), entry.row.name.clone());
        self.tasks.spawn(async move {
            let drained = async {
                let busy = || {
                    inner
                        .lock()
                        .entries
                        .get_mut(&name)
                        .is_some_and(Entry::in_use)
                };
                while busy() {
                    tokio::time::sleep(DRAIN_POLL).await;
                }
            };
            let _ = run.stop.run_until_cancelled(drained).await;
            run.stop.cancel();
        });
    }

    /// What `ensure_loaded` must do next.
    fn next_step(self: &Arc<Self>, model: &str) -> Result<Step, BackendError> {
        let mut state = self.lock();
        if state.closing {
            return Err(unavailable("the server is shutting down"));
        }
        let entry = state.entries.get_mut(model).filter(|e| !e.removed);
        let entry = entry.ok_or_else(|| unavailable("unknown model"))?;
        Ok(match &entry.phase {
            Phase::Ready(run) => {
                let pin = Arc::new(Pin {
                    at: Instant::now(),
                    used: AtomicBool::new(false),
                });
                entry.pins.push(Arc::downgrade(&pin));
                entry.last_used = pin.at;
                let backend = run.backend.clone();
                Step::Ready(Arc::new(PinnedBackend { backend, pin }))
            }
            Phase::Loading { done, .. } => Step::Load(done.clone()),
            Phase::Unloading(run) => Step::Gone(run.gone.clone()),
            Phase::Idle => match entry.retry_at {
                Some(at) if at > Instant::now() => {
                    let left = at - Instant::now();
                    if left > SHORT_WAIT {
                        return Err(unavailable_for(
                            "the model failed and will be retried later",
                            Some(left),
                        ));
                    }
                    Step::Retry(at)
                }
                _ => Step::Load(self.begin_load(&mut state, model)?),
            },
        })
    }
}

enum Step {
    Ready(Arc<dyn Backend>),
    Load(Done),
    Gone(Gone),
    Retry(Instant),
}

/// Why a load failed. The texts are safe for admins and logs: no absolute path, no address.
#[derive(thiserror::Error, Debug)]
enum LoadError {
    #[error(transparent)]
    File(#[from] ModelFileError),
    #[error(transparent)]
    Spec(#[from] SidecarSpecError),
    #[error(transparent)]
    Start(#[from] StartError),
    #[error("{0}")]
    Model(&'static str),
}

/// The fields that only take effect with a new process.
fn needs_restart(old: &ModelRow, new: &ModelRow) -> bool {
    let key = |r: &ModelRow| {
        (
            (r.id, r.backend, r.capabilities.clone(), r.url.clone()),
            (
                r.path.clone(),
                r.sha256.clone(),
                r.mmproj_path.clone(),
                r.mmproj_sha256.clone(),
            ),
            (r.ctx_size, r.max_output_tokens, r.memory_estimate_mb),
        )
    };
    key(old) != key(new) || old.settings != new.settings
}

#[async_trait]
impl ModelManager for SidecarManager {
    async fn ensure_loaded(&self, model: &str) -> Result<Arc<dyn Backend>, BackendError> {
        loop {
            match self.inner.next_step(model)? {
                Step::Ready(backend) => return Ok(backend),
                Step::Load(mut done) => {
                    let result = done.wait_for(Option::is_some).await;
                    let result = result.map(|r| r.clone());
                    result
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| Err(unavailable("load failed")))?;
                }
                Step::Gone(mut gone) => {
                    let _ = gone.wait_for(|g| *g).await;
                }
                Step::Retry(at) => tokio::time::sleep_until(at).await,
            }
        }
    }

    async fn unload(&self, model: &str, force: bool) -> Result<(), BackendError> {
        loop {
            let step = {
                let mut state = self.inner.lock();
                let entry = state.entries.get_mut(model).filter(|e| !e.removed);
                let entry = entry.ok_or_else(|| unavailable("unknown model"))?;
                entry.held = true;
                entry.restart = false;
                self.inner.begin_unload(entry, force);
                match &entry.phase {
                    Phase::Loading { done, cancel, .. } => {
                        if force {
                            cancel.cancel();
                        }
                        Step::Load(done.clone())
                    }
                    Phase::Ready(run) | Phase::Unloading(run) => {
                        if force {
                            run.stop.cancel();
                        }
                        Step::Gone(run.gone.clone())
                    }
                    Phase::Idle => return Ok(()),
                }
            };
            match step {
                Step::Gone(mut gone) => {
                    let _ = gone.wait_for(|g| *g).await;
                    return Ok(());
                }
                Step::Load(mut done) => {
                    let _ = done.wait_for(Option::is_some).await;
                }
                Step::Ready(_) | Step::Retry(_) => {}
            }
        }
    }

    fn state(&self, model: &str) -> Option<ModelRuntime> {
        let state = self.inner.lock();
        let entry = state.entries.get(model).filter(|e| !e.removed)?;
        let (phase, run) = match &entry.phase {
            Phase::Loading { .. } => (ModelState::Loading, None),
            Phase::Ready(run) => (ModelState::Ready, Some(run)),
            Phase::Unloading(run) => (ModelState::Unloading, Some(run)),
            Phase::Idle if !self.inner.enabled(&entry.row) => (ModelState::Disabled, None),
            Phase::Idle if entry.last_error.is_some() => (ModelState::Error, None),
            Phase::Idle => (ModelState::Unloaded, None),
        };
        let capacity = run.map_or(
            Capacity {
                slots_total: entry.row.settings.parallel,
                slots_busy: 0,
            },
            |run| run.backend.capacity(),
        );
        Some(ModelRuntime {
            state: phase,
            slots_total: capacity.slots_total,
            slots_busy: capacity.slots_busy,
            queue_depth: 0,
            loaded_at: run.map(|r| r.loaded_at),
            last_error: entry.last_error.clone(),
        })
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        self.inner.version.subscribe()
    }

    /// Running requests of removed or changed models finish in the background.
    async fn reload(&self) -> Result<(), RepoError> {
        let rows = self.inner.repo.list(false).await?;
        let mut state = self.inner.lock();
        let names: HashSet<String> = rows.iter().map(|r| r.name.clone()).collect();
        let stop = |entry: &mut Entry| {
            if let Phase::Loading { cancel, .. } = &entry.phase {
                cancel.cancel();
            }
            self.inner.begin_unload(entry, false);
        };
        state.entries.retain(|name, entry| {
            if names.contains(name) {
                return true;
            }
            entry.removed = true;
            stop(entry);
            !matches!(entry.phase, Phase::Idle)
        });
        for row in rows {
            let Some(entry) = state.entries.get_mut(&row.name) else {
                state.entries.insert(row.name.clone(), Entry::new(row));
                continue;
            };
            entry.removed = false;
            if needs_restart(&entry.row, &row) {
                stop(entry);
                entry.failures = 0;
                entry.retry_at = None;
                entry.last_error = None;
            }
            entry.row = row;
        }
        drop(state);
        self.inner.changed();
        Ok(())
    }

    async fn shutdown(&self) {
        self.inner.lock().closing = true;
        self.inner.root.cancel();
        self.inner.tasks.close();
        self.inner.tasks.wait().await;
    }
}

/// Keeps a model loaded between `ensure_loaded` and the caller's first request.
struct Pin {
    at: Instant,
    used: AtomicBool,
}

impl Pin {
    fn active(&self) -> bool {
        !self.used.load(Ordering::Acquire) && self.at.elapsed() < PIN_TIME
    }
}

/// What `ensure_loaded` gives out. Once a request has run, its own slot protects the model, so a
/// caller may keep this without blocking an unload.
struct PinnedBackend {
    backend: Arc<dyn Backend>,
    pin: Arc<Pin>,
}

impl PinnedBackend {
    async fn using<T>(&self, work: impl Future<Output = T>) -> T {
        let result = work.await;
        self.pin.used.store(true, Ordering::Release);
        result
    }
}

#[async_trait]
impl Backend for PinnedBackend {
    fn model_name(&self) -> &str {
        self.backend.model_name()
    }

    async fn chat(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<ChatCompletion, BackendError> {
        self.using(self.backend.chat(req, ctx)).await
    }

    async fn chat_stream(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError> {
        self.using(self.backend.chat_stream(req, ctx)).await
    }

    async fn completion(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<TextCompletion, BackendError> {
        self.using(self.backend.completion(req, ctx)).await
    }

    async fn completion_stream(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError> {
        self.using(self.backend.completion_stream(req, ctx)).await
    }

    async fn embed(
        &self,
        req: EmbeddingRequest,
        ctx: BackendRequestCtx,
    ) -> Result<EmbeddingResponse, BackendError> {
        self.using(self.backend.embed(req, ctx)).await
    }

    async fn rerank(
        &self,
        req: RerankRequest,
        ctx: BackendRequestCtx,
    ) -> Result<RerankResponse, BackendError> {
        self.using(self.backend.rerank(req, ctx)).await
    }

    async fn transcribe(
        &self,
        req: TranscriptionJob,
        ctx: BackendRequestCtx,
    ) -> Result<Transcription, BackendError> {
        self.using(self.backend.transcribe(req, ctx)).await
    }

    async fn count_tokens(&self, text: &str) -> Result<u32, BackendError> {
        self.backend.count_tokens(text).await
    }

    async fn health(&self) -> BackendHealth {
        self.backend.health().await
    }

    fn capacity(&self) -> Capacity {
        self.backend.capacity()
    }
}
