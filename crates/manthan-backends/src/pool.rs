//! Registered inference workers ([`WorkerDirectory`]) and the backend that spreads one model over
//! them ([`WorkerPool`]).
//!
//! A model with `backend = "openai_compat"`, an `engine` and no `url` or `path` is served by the
//! workers that announce its name. The directory is filled from the `workers` table (every
//! replica reads it) and updated at once by the registration and heartbeat routes of this
//! replica. A worker silent for `ops.workers.heartbeat_timeout` gets no requests, whatever its
//! row says.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_config::Secret;
use manthan_db::{ModelRow, WorkerEngine, WorkerRow, WorkerStatus};
use manthan_flags::{EvalContext, Flags, FlagsExt as _};
use manthan_protocol::openai::rerank::{RerankRequest, RerankResponse};
use manthan_protocol::openai::{
    ChatCompletion, ChatCompletionChunk, ChatCompletionRequest, ChatMessage, CompletionRequest,
    EmbeddingRequest, EmbeddingResponse, TextCompletion,
};
use manthan_protocol::time::{Clock, UnixMillis};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;
use url::Url;
use uuid::Uuid;

use crate::routing::{self, Candidate, NoRoute, Policy};
use crate::{
    Backend, BackendError, BackendHealth, BackendRequestCtx, Capacity, OpenAiCompatBackend,
};

/// Bytes of the leading prompt that decide prefix affinity.
pub const AFFINITY_PREFIX_BYTES: usize = 4096;
/// How long to wait before trying again when no worker serves the model.
const NO_WORKER_RETRY: Duration = Duration::from_secs(5);
/// How long to wait before trying again when every worker's KV cache is full.
const NO_ROOM_RETRY: Duration = Duration::from_secs(1);

/// What a worker reports with each heartbeat, kept as `workers.capacity`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkerReport {
    /// Requests it runs at once.
    pub max_concurrency: Option<u32>,
    /// Requests running.
    pub running: u32,
    /// Requests waiting inside the engine.
    pub waiting: u32,
    /// KV cache in use, 0–1.
    pub kv_cache_usage: Option<f64>,
    /// KV cache blocks, in total and free.
    pub kv_blocks_total: Option<u64>,
    /// Free KV cache blocks.
    pub kv_blocks_free: Option<u64>,
    /// Tokens per KV block.
    pub kv_block_size: Option<u32>,
    /// LoRA adapters loaded.
    pub loras: Vec<String>,
    /// Engine version.
    pub version: Option<String>,
}

impl WorkerReport {
    /// Free KV cache in tokens, when the worker reports blocks.
    #[must_use]
    pub fn kv_free_tokens(&self) -> Option<u64> {
        let free = self.kv_blocks_free?;
        Some(free.saturating_mul(u64::from(self.kv_block_size.unwrap_or(16))))
    }
}

/// One worker as routing sees it.
struct Entry {
    row: WorkerRow,
    report: WorkerReport,
    /// Shares its in-flight count with every clone, so this replica's own load is known.
    backend: OpenAiCompatBackend,
}

/// The workers known to this replica.
pub struct WorkerDirectory {
    entries: RwLock<BTreeMap<Uuid, Entry>>,
    http: reqwest::Client,
    /// `cluster.workers.engine_key`: sent to every worker engine as its bearer.
    engine_key: Option<Secret<String>>,
    flags: Arc<dyn Flags>,
    clock: Arc<dyn Clock>,
}

/// A worker for the admin view.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerView {
    /// The row.
    pub row: WorkerRow,
    /// Its last report.
    pub report: WorkerReport,
    /// Requests this replica runs on it now.
    pub in_flight: u32,
    /// Fresh and ready: gets requests.
    pub routable: bool,
}

impl WorkerDirectory {
    /// An empty directory.
    pub fn new(
        http: reqwest::Client,
        engine_key: Option<Secret<String>>,
        flags: Arc<dyn Flags>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            entries: RwLock::default(),
            http,
            engine_key,
            flags,
            clock,
        }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<Uuid, Entry>> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, BTreeMap<Uuid, Entry>> {
        self.entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Adds or updates a worker from its row (registration, heartbeat or a database read). A row
    /// whose `base_url` is not an http(s) URL is ignored.
    pub fn upsert(&self, row: &WorkerRow) {
        let report: WorkerReport = serde_json::from_value(row.capacity.clone()).unwrap_or_default();
        let mut entries = self.write();
        let same_url = entries
            .get(&row.id)
            .is_some_and(|e| e.row.base_url == row.base_url);
        if same_url {
            if let Some(entry) = entries.get_mut(&row.id) {
                entry.row = row.clone();
                entry.report = report;
            }
            return;
        }
        let Some(url) = row
            .base_url
            .parse::<Url>()
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
        else {
            tracing::warn!(worker = row.name, "a worker row has an unusable base_url");
            return;
        };
        let backend = OpenAiCompatBackend::new(url, self.engine_key.clone(), self.http.clone())
            .with_flags(self.flags.clone());
        entries.insert(
            row.id,
            Entry {
                row: row.clone(),
                report,
                backend,
            },
        );
    }

    /// Replaces everything with these rows (the periodic database read). Workers that are gone
    /// from the table are forgotten; requests running on them finish.
    pub fn replace_all(&self, rows: &[WorkerRow]) {
        let keep: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
        self.write().retain(|id, _| keep.contains(id));
        for row in rows {
            self.upsert(row);
        }
        self.publish_metrics();
    }

    /// Forgets a worker.
    pub fn remove(&self, id: Uuid) {
        self.write().remove(&id);
    }

    fn fresh(&self, row: &WorkerRow, now: UnixMillis) -> bool {
        let timeout = self
            .flags
            .ops_workers_heartbeat_timeout(&EvalContext::default());
        row.status == WorkerStatus::Ready && now.0 - row.last_heartbeat_at.0 <= ms(timeout)
    }

    /// Every worker, for the admin view.
    pub fn list(&self) -> Vec<WorkerView> {
        let now = self.clock.now();
        self.read()
            .values()
            .map(|e| WorkerView {
                row: e.row.clone(),
                report: e.report.clone(),
                in_flight: e.backend.capacity().slots_busy,
                routable: self.fresh(&e.row, now),
            })
            .collect()
    }

    /// `manthan_worker_up` and `manthan_worker_kv_usage`, per worker.
    pub fn publish_metrics(&self) {
        let now = self.clock.now();
        for entry in self.read().values() {
            let name = entry.row.name.clone();
            let up = if self.fresh(&entry.row, now) {
                1.0
            } else {
                0.0
            };
            metrics::gauge!("manthan_worker_up", "worker" => name.clone()).set(up);
            if let Some(usage) = entry.report.kv_cache_usage {
                metrics::gauge!("manthan_worker_kv_usage", "worker" => name).set(usage);
            }
        }
    }

    /// The routable workers of `model` (or of the adapter `lora`), with what routing needs.
    fn serving(
        &self,
        model: &str,
        lora: Option<&str>,
        slots: u32,
    ) -> Vec<(Candidate, OpenAiCompatBackend, WorkerEngine)> {
        let now = self.clock.now();
        self.read()
            .values()
            .filter(|e| self.fresh(&e.row, now))
            .filter(|e| e.row.models.iter().any(|m| m == model))
            .filter(|e| lora.is_none_or(|l| e.report.loras.iter().any(|x| x == l)))
            .map(|e| {
                let max = e.report.max_concurrency.unwrap_or(slots).max(1);
                let candidate = Candidate {
                    name: e.row.name.clone(),
                    in_flight: e.backend.capacity().slots_busy,
                    running: e.report.running,
                    waiting: e.report.waiting,
                    max,
                    kv_free_tokens: e.report.kv_free_tokens(),
                    kv_usage: e.report.kv_cache_usage,
                };
                (candidate, e.backend.clone(), e.row.engine)
            })
            .collect()
    }
}

fn ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// One model served by the workers of a [`WorkerDirectory`].
pub struct WorkerPool {
    model: ModelRow,
    directory: Arc<WorkerDirectory>,
    flags: Arc<dyn Flags>,
}

impl WorkerPool {
    /// Serves `model` (its name, `parallel` as the default concurrency per worker, its
    /// `lora_adapters` and `max_output_tokens`).
    pub fn new(model: ModelRow, directory: Arc<WorkerDirectory>, flags: Arc<dyn Flags>) -> Self {
        Self {
            model,
            directory,
            flags,
        }
    }

    fn policy(&self) -> Policy {
        let global = EvalContext::default();
        Policy {
            affinity: self.flags.routing_prefix_affinity(&global),
            kv_admission: self.flags.routing_kv_admission(&global),
        }
    }

    /// The adapter a request names, when adapters are on and it is one of this model's.
    fn adapter<'a>(&self, requested: &'a str) -> Option<&'a str> {
        let on = self.flags.routing_lora_adapters(&EvalContext::default());
        (on && requested != self.model.name
            && self
                .model
                .settings
                .lora_adapters
                .iter()
                .any(|a| a == requested))
        .then_some(requested)
    }

    /// The workers to try, best first, each set up for the model name it is sent.
    fn route(
        &self,
        requested: &str,
        prefix: Option<&[u8]>,
        prompt_tokens: u32,
    ) -> Result<Vec<(String, OpenAiCompatBackend)>, BackendError> {
        let lora = self.adapter(requested);
        let slots = self.model.settings.parallel.max(1);
        let serving = self.directory.serving(&self.model.name, lora, slots);
        let candidates: Vec<Candidate> = serving.iter().map(|s| s.0.clone()).collect();
        let key = prefix.map(|p| routing::prefix_key(p, AFFINITY_PREFIX_BYTES));
        let policy = self.policy();
        let route = routing::choose(&candidates, key.as_ref(), prompt_tokens, policy);
        let model = self.model.name.clone();
        let route = match route {
            Ok(route) => route,
            Err(refusal) => {
                let (reason, retry, message) = match refusal {
                    NoRoute::NoWorker => (
                        "no_worker",
                        NO_WORKER_RETRY,
                        "no worker serves this model now",
                    ),
                    NoRoute::NoRoom => (
                        "no_kv_room",
                        NO_ROOM_RETRY,
                        "every worker's KV cache is full",
                    ),
                };
                metrics::counter!("manthan_route_decisions_total", "model" => model, "reason" => reason)
                    .increment(1);
                return Err(BackendError::Unavailable {
                    message: message.to_owned(),
                    retry_after: Some(retry),
                });
            }
        };
        let first = &serving[route.order[0]].0.name;
        tracing::debug!(
            model = %self.model.name,
            worker = %first,
            route_reason = route.reason.as_str(),
            lora = lora.unwrap_or(""),
            "routed"
        );
        metrics::counter!(
            "manthan_route_decisions_total",
            "model" => model,
            "reason" => route.reason.as_str()
        )
        .increment(1);
        let sent_as = lora.unwrap_or(&self.model.name);
        Ok(route
            .order
            .into_iter()
            .map(|i| {
                let (candidate, backend, _) = &serving[i];
                let backend = backend
                    .clone()
                    .with_model(sent_as, candidate.max)
                    .with_max_output_tokens(self.model.max_output_tokens);
                (candidate.name.clone(), backend)
            })
            .collect())
    }

    /// Tries the workers in order. A failure that another worker may not have (5xx, timeout,
    /// overload, unreachable) moves on to the next one while `routing.fallbacks.enabled` is on and
    /// time is left; streams move on only before their first chunk.
    async fn attempt<T, F, Fut>(
        &self,
        requested: &str,
        prefix: Option<Vec<u8>>,
        prompt_tokens: u32,
        ctx: &BackendRequestCtx,
        call: F,
    ) -> Result<T, BackendError>
    where
        F: Fn(OpenAiCompatBackend) -> Fut,
        Fut: Future<Output = Result<T, BackendError>>,
    {
        let order = self.route(requested, prefix.as_deref(), prompt_tokens)?;
        let fallbacks = self
            .flags
            .routing_fallbacks_enabled(&EvalContext::default());
        let mut last = None;
        for (tried, (name, backend)) in order.into_iter().enumerate() {
            if tried > 0 {
                tracing::info!(model = %self.model.name, worker = %name, "trying the next worker");
                metrics::counter!(
                    "manthan_fallbacks_total",
                    "model" => self.model.name.clone(),
                    "kind" => "worker"
                )
                .increment(1);
            }
            match call(backend).await {
                Ok(answer) => return Ok(answer),
                Err(error) if fallbacks && retryable(&error) && Instant::now() < ctx.deadline => {
                    tracing::warn!(model = %self.model.name, worker = %name, %error, "worker failed");
                    last = Some(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(last.unwrap_or_else(|| BackendError::unavailable("no worker answered")))
    }

    fn any_backend(&self) -> Option<OpenAiCompatBackend> {
        let slots = self.model.settings.parallel.max(1);
        let serving = self.directory.serving(&self.model.name, None, slots);
        serving
            .into_iter()
            .next()
            .map(|(c, b, _)| b.with_model(&self.model.name, c.max))
    }
}

/// Errors another worker or model may not have.
#[must_use]
pub fn retryable(error: &BackendError) -> bool {
    match error {
        BackendError::Upstream { status, .. } => *status >= 500,
        BackendError::Timeout | BackendError::Unavailable { .. } => true,
        BackendError::Cancelled | BackendError::BadRequest { .. } => false,
    }
}

/// The leading messages of a chat, as bytes: system and developer messages, then the first user
/// message. Agents resend these unchanged every turn, so they pick the worker that caches them.
#[must_use]
pub fn chat_prefix(req: &ChatCompletionRequest) -> Vec<u8> {
    let mut prefix = Vec::new();
    for message in &req.messages {
        let stop = matches!(message, ChatMessage::User(_));
        if let Ok(json) = serde_json::to_vec(message) {
            prefix.extend_from_slice(&json);
        }
        if stop || prefix.len() >= AFFINITY_PREFIX_BYTES {
            break;
        }
    }
    if let Some(tools) = &req.tools
        && prefix.len() < AFFINITY_PREFIX_BYTES
        && let Ok(json) = serde_json::to_vec(tools)
    {
        prefix.extend_from_slice(&json);
    }
    prefix
}

fn estimate(bytes: usize) -> u32 {
    u32::try_from(bytes.div_ceil(4)).unwrap_or(u32::MAX)
}

fn chat_tokens(req: &ChatCompletionRequest) -> u32 {
    let text = serde_json::to_vec(&req.messages).map_or(0, |v| v.len());
    estimate(text).saturating_add(req.effective_max_tokens().unwrap_or(0))
}

#[async_trait]
impl Backend for WorkerPool {
    fn model_name(&self) -> &str {
        &self.model.name
    }

    async fn chat(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<ChatCompletion, BackendError> {
        let (prefix, tokens) = (chat_prefix(&req), chat_tokens(&req));
        let requested = req.model.clone();
        self.attempt(&requested, Some(prefix), tokens, &ctx, |b| {
            let (req, ctx) = (req.clone(), ctx.clone());
            async move { b.chat(req, ctx).await }
        })
        .await
    }

    async fn chat_stream(
        &self,
        req: ChatCompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<ChatCompletionChunk, BackendError>>, BackendError> {
        let (prefix, tokens) = (chat_prefix(&req), chat_tokens(&req));
        let requested = req.model.clone();
        self.attempt(&requested, Some(prefix), tokens, &ctx, |b| {
            let (req, ctx) = (req.clone(), ctx.clone());
            async move { b.chat_stream(req, ctx).await }
        })
        .await
    }

    async fn completion(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<TextCompletion, BackendError> {
        let prefix = serde_json::to_vec(&req.prompt).unwrap_or_default();
        let tokens = estimate(prefix.len()).saturating_add(req.max_tokens.unwrap_or(0));
        let requested = req.model.clone();
        self.attempt(&requested, Some(prefix), tokens, &ctx, |b| {
            let (req, ctx) = (req.clone(), ctx.clone());
            async move { b.completion(req, ctx).await }
        })
        .await
    }

    async fn completion_stream(
        &self,
        req: CompletionRequest,
        ctx: BackendRequestCtx,
    ) -> Result<BoxStream<'static, Result<TextCompletion, BackendError>>, BackendError> {
        let prefix = serde_json::to_vec(&req.prompt).unwrap_or_default();
        let tokens = estimate(prefix.len()).saturating_add(req.max_tokens.unwrap_or(0));
        let requested = req.model.clone();
        self.attempt(&requested, Some(prefix), tokens, &ctx, |b| {
            let (req, ctx) = (req.clone(), ctx.clone());
            async move { b.completion_stream(req, ctx).await }
        })
        .await
    }

    async fn embed(
        &self,
        req: EmbeddingRequest,
        ctx: BackendRequestCtx,
    ) -> Result<EmbeddingResponse, BackendError> {
        let requested = self.model.name.clone();
        self.attempt(&requested, None, 0, &ctx, |b| {
            let (req, ctx) = (req.clone(), ctx.clone());
            async move { b.embed(req, ctx).await }
        })
        .await
    }

    async fn rerank(
        &self,
        req: RerankRequest,
        ctx: BackendRequestCtx,
    ) -> Result<RerankResponse, BackendError> {
        let requested = self.model.name.clone();
        self.attempt(&requested, None, 0, &ctx, |b| {
            let (req, ctx) = (req.clone(), ctx.clone());
            async move { b.rerank(req, ctx).await }
        })
        .await
    }

    async fn count_tokens(&self, text: &str) -> Result<u32, BackendError> {
        match self.any_backend() {
            Some(backend) => backend.count_tokens(text).await,
            None => Ok(estimate(text.len())),
        }
    }

    async fn health(&self) -> BackendHealth {
        if self.any_backend().is_some() {
            BackendHealth::Ready
        } else {
            BackendHealth::Unhealthy("no worker serves this model now".to_owned())
        }
    }

    /// The sum over the routable workers. With `routing.kv_admission`, a worker whose KV cache
    /// is full counts as busy, so the queue holds requests until one has room.
    fn capacity(&self) -> Capacity {
        let slots = self.model.settings.parallel.max(1);
        let serving = self.directory.serving(&self.model.name, None, slots);
        let kv = self.policy().kv_admission;
        serving.iter().fold(
            Capacity {
                slots_total: 0,
                slots_busy: 0,
            },
            |total, (c, _, _)| {
                let busy = if kv && !c.kv_room(1) {
                    c.max
                } else {
                    c.in_flight.min(c.max)
                };
                Capacity {
                    slots_total: total.slots_total.saturating_add(c.max),
                    slots_busy: total.slots_busy.saturating_add(busy),
                }
            },
        )
    }
}
