//! Prometheus metrics (ADR-0016, `docs/specs/streaming.md` § Client disconnect).
//!
//! Labels come only from code, config and the model table. A route or model that was not announced
//! is counted as `other`, so a client can neither grow the number of series nor write into them
//! (T-EXPO-01).
//!
//! Every [`Metrics`] has its own registry. Other crates emit some metrics themselves through the
//! `metrics` macros, with resolved model names: `manthan-router` the queue depth and wait,
//! `manthan-backends` the cancel time. They are described here and reach this registry after
//! [`Metrics::install`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use ::metrics::{Counter, Gauge, Histogram, Key, Label, Level, Metadata, Recorder};
use manthan_db::{NewUsageEvent, UsageStatus};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::admin::ModelState;
use metrics_exporter_prometheus::{
    Matcher, PrometheusBuilder, PrometheusHandle, PrometheusRecorder,
};

/// Content type of [`Metrics::render`].
pub const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4";

/// The label of routes and models nobody announced.
const OTHER: &str = "other";
/// More models than this share the label `other`.
const MAX_MODELS: usize = 256;
/// Histogram samples are kept one by one until they are sorted into buckets.
const UPKEEP_SECS: u64 = 5;

const METADATA: Metadata<'static> = Metadata::new(module_path!(), Level::INFO, None);

/// From a cached answer to a long generation.
const SECONDS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0,
];
/// Up to the maximum of the flag `ops.queue.max_wait`, one hour.
const WAIT_SECONDS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0,
    1800.0, 3600.0,
];
const TOKEN_SECONDS: &[f64] = &[
    0.001, 0.0025, 0.005, 0.01, 0.02, 0.03, 0.05, 0.075, 0.1, 0.15, 0.25, 0.5, 1.0, 2.5,
];

const HISTOGRAMS: [(&str, &[f64], &str); 7] = [
    (
        "manthan_http_request_duration_seconds",
        SECONDS,
        "Time until the response ended, by route.",
    ),
    (
        "manthan_ttft_seconds",
        SECONDS,
        "Time from the request to its first token.",
    ),
    (
        "manthan_inter_token_seconds",
        TOKEN_SECONDS,
        "Time between two chunks of a stream.",
    ),
    (
        "manthan_request_duration_seconds",
        SECONDS,
        "Time a model request took, with queueing.",
    ),
    (
        "manthan_queue_wait_seconds",
        WAIT_SECONDS,
        "Time a request waited for a slot.",
    ),
    (
        "manthan_cancel_seconds",
        SECONDS,
        "Time from a disconnect until the slot was free.",
    ),
    (
        "manthan_model_load_seconds",
        SECONDS,
        "Time a model took to load.",
    ),
];
const COUNTERS: [(&str, &str); 16] = [
    (
        "manthan_http_requests_total",
        "HTTP requests by route and status.",
    ),
    ("manthan_requests_total", "Model requests by outcome."),
    ("manthan_tokens_in_total", "Prompt tokens."),
    ("manthan_tokens_out_total", "Generated tokens."),
    (
        "manthan_rate_limited_total",
        "Answers with status 429, by error code.",
    ),
    (
        "manthan_auth_failures_total",
        "Refused credentials, by error code.",
    ),
    (
        "manthan_stream_disconnects_total",
        "Clients that left before their request ended.",
    ),
    (
        "manthan_backend_restarts_total",
        "Sidecars started again after a crash.",
    ),
    (
        "manthan_usage_events_dropped_total",
        "Usage events that were not stored.",
    ),
    (
        "manthan_audit_failures_total",
        "Audit entries that were not stored.",
    ),
    ("manthan_mail_sent_total", "Mails the mail server accepted."),
    (
        "manthan_mail_failed_total",
        "Mails given up on, by reason (connect, timeout, tls, auth, temporary, rejected, invalid).",
    ),
    (
        "manthan_login_failures_total",
        "Refused sign-ins, by method (password, totp, passkey, email_code, magic_link, ldap, sso) and reason.",
    ),
    (
        "manthan_signups_total",
        "Accounts created, by method (open, invite, waitlist, sso, scim, admin, cli).",
    ),
    (
        "manthan_captcha_checks_total",
        "CAPTCHA checks, by result (passed, failed, missing, unavailable).",
    ),
    (
        "manthan_worker_auth_failures_total",
        "Refused calls to the worker routes, by reason (missing, invalid, network, locked).",
    ),
];
const GAUGES: [(&str, &str); 7] = [
    ("manthan_active_streams", "Streams open now."),
    ("manthan_queue_depth", "Requests waiting for a slot."),
    ("manthan_backend_up", "1 if the model is ready."),
    ("manthan_backend_state", "1 for the state the model is in."),
    (
        "manthan_ready",
        "1 if the readiness check passed at its last run, by check (database, models, valkey).",
    ),
    (
        "manthan_build_info",
        "Always 1; the label version is the server's version.",
    ),
    (
        "manthan_process_start_time_seconds",
        "When the process started, in Unix seconds.",
    ),
];

/// The version in `manthan_build_info`: every crate of the workspace has the same.
const VERSION: &str = env!("CARGO_PKG_VERSION");

const STATES: [(ModelState, &str); 6] = [
    (ModelState::Unloaded, "unloaded"),
    (ModelState::Loading, "loading"),
    (ModelState::Ready, "ready"),
    (ModelState::Unloading, "unloading"),
    (ModelState::Error, "error"),
    (ModelState::Disabled, "disabled"),
];

type Collector = Box<dyn Fn(&Metrics) + Send + Sync>;

/// All metrics of the server. Share it in an `Arc`.
pub struct Metrics {
    registry: Registry,
    handle: PrometheusHandle,
    routes: BTreeSet<&'static str>,
    models: RwLock<BTreeMap<String, ModelMetrics>>,
    other: ModelMetrics,
    collectors: Mutex<Vec<Arc<Collector>>>,
    started: Instant,
    /// Seconds after `started`.
    last_upkeep: AtomicU64,
}

impl Metrics {
    /// `routes` are the templates of the served routes, e.g. `/admin/users/{user_id}`.
    ///
    /// # Panics
    /// Never: the bucket lists are constants and not empty.
    pub fn new(routes: impl IntoIterator<Item = &'static str>) -> Self {
        let mut builder = PrometheusBuilder::new();
        for (name, buckets, _) in HISTOGRAMS {
            builder = builder
                .set_buckets_for_metric(Matcher::Full(name.to_owned()), buckets)
                .expect("the bucket lists are not empty");
        }
        let recorder = builder.build_recorder();
        for (name, _, help) in HISTOGRAMS {
            recorder.describe_histogram(name.into(), None, help.into());
        }
        for (name, help) in COUNTERS {
            recorder.describe_counter(name.into(), None, help.into());
        }
        for (name, help) in GAUGES {
            recorder.describe_gauge(name.into(), None, help.into());
        }
        let handle = recorder.handle();
        let registry = Registry(Arc::new(recorder));
        registry
            .gauge("manthan_build_info", &[("version", VERSION)])
            .set(1);
        let start = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        registry
            .gauge("manthan_process_start_time_seconds", &[])
            .set(start.as_secs_f64());
        Self {
            other: ModelMetrics::new(&registry, OTHER),
            registry,
            handle,
            routes: routes.into_iter().collect(),
            models: RwLock::default(),
            collectors: Mutex::default(),
            started: Instant::now(),
            last_upkeep: AtomicU64::new(0),
        }
    }

    /// Makes this the target of the `metrics` macros for the whole process. Returns `false` if there
    /// is one already. Call once, before the router and the backends start.
    pub fn install(&self) -> bool {
        ::metrics::set_global_recorder(self.registry.0.clone()).is_ok()
    }

    /// Announces the models that exist now: at startup and after admin changes. Others are counted
    /// as `other`.
    pub fn set_models<N: Into<String>>(&self, names: impl IntoIterator<Item = N>) {
        let mut models = self.models.write().unwrap_or_else(PoisonError::into_inner);
        let mut old = std::mem::take(&mut *models);
        for name in names.into_iter().take(MAX_MODELS) {
            let name = name.into();
            let model = old
                .remove(&name)
                .unwrap_or_else(|| ModelMetrics::new(&self.registry, &name));
            models.insert(name, model);
        }
        for gone in old.values() {
            gone.set_state(ModelState::Unloaded);
        }
    }

    /// The metrics of one model, by its resolved name.
    pub fn model(&self, name: &str) -> ModelMetrics {
        let models = self.models.read().unwrap_or_else(PoisonError::into_inner);
        models.get(name).unwrap_or(&self.other).clone()
    }

    /// One HTTP response has ended. `route` is the matched template, not the path.
    pub fn http_request(&self, method: &str, route: &str, status: u16, took: Duration) {
        const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
        let method = METHODS.iter().find(|m| **m == method).unwrap_or(&OTHER);
        let route = self.routes.get(route).unwrap_or(&OTHER);
        let status = if (100..600).contains(&status) {
            status
        } else {
            0
        };
        let labels = [("method", *method), ("route", *route)];
        self.registry
            .histogram("manthan_http_request_duration_seconds", &labels)
            .record(took);
        let status = status.to_string();
        let labels = [labels[0], labels[1], ("status", &status)];
        self.registry
            .counter("manthan_http_requests_total", &labels)
            .increment(1);
        self.upkeep();
    }

    /// A 429 that is not a model request, e.g. `too_many_attempts` on login. Rejected model
    /// requests are counted through their usage event.
    pub fn rate_limited(&self, code: ErrorCode) {
        self.count_429("none", code);
    }

    /// A request with missing, wrong or expired credentials.
    pub fn auth_failure(&self, code: ErrorCode) {
        self.registry
            .counter("manthan_auth_failures_total", &[("code", code.as_str())])
            .increment(1);
    }

    /// Counts a finished model request: outcome, tokens, time to first token,
    /// duration, and the 429 if it was rejected. [`crate::DbUsageSink`] calls this.
    pub(crate) fn usage(&self, event: &NewUsageEvent) {
        let model = self.model(&event.model_name);
        let labels = [
            ("model", model.name()),
            ("endpoint", event.endpoint.as_str()),
            ("status", event.status.as_str()),
        ];
        self.registry
            .counter("manthan_requests_total", &labels)
            .increment(1);
        if let Some(code) = event.error_code.filter(|code| code.status() == 429) {
            self.count_429(model.name(), code);
        }
        let m = &model.0;
        m.tokens_in.increment(event.prompt_tokens.into());
        m.tokens_out.increment(event.completion_tokens.into());
        if event.status != UsageStatus::Rejected {
            m.duration.record(millis(event.duration_ms));
        }
        if let Some(ttft) = event.ttft_ms {
            m.ttft.record(millis(ttft));
        }
        self.upkeep();
    }

    /// The result of one readiness check. `check` is a name from code (`database`, `models`,
    /// `valkey`), never from a request.
    pub fn set_ready(&self, check: &'static str, ready: bool) {
        self.registry
            .gauge("manthan_ready", &[("check", check)])
            .set(u32::from(ready));
    }

    /// A call to the worker routes was refused. `reason` is a name from code: `missing`,
    /// `invalid`, `network` or `locked`. The address goes to the log, never into a label.
    pub fn worker_auth_failure(&self, reason: &'static str) {
        self.registry
            .counter("manthan_worker_auth_failures_total", &[("reason", reason)])
            .increment(1);
    }

    pub(crate) fn audit_failure(&self) {
        self.registry
            .counter("manthan_audit_failures_total", &[])
            .increment(1);
    }

    pub(crate) fn set_usage_dropped(&self, total: u64) {
        self.registry
            .counter("manthan_usage_events_dropped_total", &[])
            .absolute(total);
    }

    /// Runs `collect` before every [`Self::render`], to read values that live elsewhere, such
    /// as model states. It must not block.
    pub fn on_render(&self, collect: impl Fn(&Metrics) + Send + Sync + 'static) {
        let mut collectors = self
            .collectors
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        collectors.push(Arc::new(Box::new(collect)));
    }

    /// The Prometheus text format, with content type [`METRICS_CONTENT_TYPE`].
    pub fn render(&self) -> String {
        // Not held while they run: a collector may call back.
        let collectors = self
            .collectors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        for collect in &collectors {
            collect(self);
        }
        self.handle.run_upkeep();
        self.handle.render()
    }

    fn count_429(&self, model: &str, code: ErrorCode) {
        self.registry
            .counter(
                "manthan_rate_limited_total",
                &[("model", model), ("code", code.as_str())],
            )
            .increment(1);
    }

    /// Without this, memory would grow for as long as nobody scrapes.
    fn upkeep(&self) {
        let now = self.started.elapsed().as_secs();
        let last = self.last_upkeep.load(Ordering::Relaxed);
        let due = now >= last + UPKEEP_SECS
            && self
                .last_upkeep
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok();
        if due {
            self.handle.run_upkeep();
        }
    }
}

impl fmt::Debug for Metrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Metrics").finish_non_exhaustive()
    }
}

/// The metrics of one model. Cheap to clone; keep it for the length of a request.
#[derive(Clone)]
pub struct ModelMetrics(Arc<PerModel>);

struct PerModel {
    name: String,
    registry: Registry,
    tokens_in: Counter,
    tokens_out: Counter,
    ttft: Histogram,
    inter_token: Histogram,
    duration: Histogram,
    active: Gauge,
}

/// Where a request was when its client left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisconnectPhase {
    /// Waiting for a slot.
    Queued,
    /// Generating.
    Running,
}

impl ModelMetrics {
    fn new(registry: &Registry, name: &str) -> Self {
        let model = &[("model", name)];
        Self(Arc::new(PerModel {
            name: name.to_owned(),
            tokens_in: registry.counter("manthan_tokens_in_total", model),
            tokens_out: registry.counter("manthan_tokens_out_total", model),
            ttft: registry.histogram("manthan_ttft_seconds", model),
            inter_token: registry.histogram("manthan_inter_token_seconds", model),
            duration: registry.histogram("manthan_request_duration_seconds", model),
            active: registry.gauge("manthan_active_streams", model),
            registry: registry.clone(),
        }))
    }

    fn name(&self) -> &str {
        &self.0.name
    }

    /// A stream has started. It counts as active until the guard is dropped.
    pub fn stream(&self) -> StreamGuard {
        self.0.active.increment(1);
        StreamGuard {
            model: self.clone(),
            last: None,
        }
    }

    /// The client left before the request ended.
    pub fn disconnected(&self, phase: DisconnectPhase) {
        let phase = match phase {
            DisconnectPhase::Queued => "queued",
            DisconnectPhase::Running => "running",
        };
        self.counter("manthan_stream_disconnects_total", ("phase", phase))
            .increment(1);
    }

    /// The state of the model's backend.
    pub fn set_state(&self, state: ModelState) {
        self.gauge("manthan_backend_up", None)
            .set(u32::from(state == ModelState::Ready));
        for (each, name) in STATES {
            self.gauge("manthan_backend_state", Some(("state", name)))
                .set(u32::from(each == state));
        }
    }

    /// The sidecar was started again after a crash.
    pub fn restarted(&self) {
        self.0
            .registry
            .counter("manthan_backend_restarts_total", &[("model", self.name())])
            .increment(1);
    }

    /// The model is ready after loading for this long.
    pub fn loaded_after(&self, took: Duration) {
        self.histogram("manthan_model_load_seconds").record(took);
    }

    fn counter(&self, name: &'static str, label: (&'static str, &str)) -> Counter {
        self.0
            .registry
            .counter(name, &[("model", self.name()), label])
    }

    fn histogram(&self, name: &'static str) -> Histogram {
        self.0.registry.histogram(name, &[("model", self.name())])
    }

    fn gauge(&self, name: &'static str, label: Option<(&'static str, &str)>) -> Gauge {
        let mut labels = vec![("model", self.name())];
        labels.extend(label);
        self.0.registry.gauge(name, &labels)
    }
}

impl fmt::Debug for ModelMetrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ModelMetrics").field(&self.0.name).finish()
    }
}

/// One open stream.
#[derive(Debug)]
pub struct StreamGuard {
    model: ModelMetrics,
    last: Option<Instant>,
}

impl StreamGuard {
    /// A content chunk was sent. Records the time since the one before; the first is the time to
    /// first token, which comes from the usage event.
    pub fn chunk(&mut self) {
        self.chunk_at(Instant::now());
    }

    fn chunk_at(&mut self, now: Instant) {
        if let Some(last) = self.last.replace(now) {
            self.model.0.inter_token.record(now.duration_since(last));
        }
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.model.0.active.decrement(1);
    }
}

/// Creates handles in one Prometheus registry.
#[derive(Clone)]
struct Registry(Arc<PrometheusRecorder>);

impl Registry {
    fn counter(&self, name: &'static str, labels: &[(&'static str, &str)]) -> Counter {
        self.0.register_counter(&key(name, labels), &METADATA)
    }
    fn gauge(&self, name: &'static str, labels: &[(&'static str, &str)]) -> Gauge {
        self.0.register_gauge(&key(name, labels), &METADATA)
    }
    fn histogram(&self, name: &'static str, labels: &[(&'static str, &str)]) -> Histogram {
        self.0.register_histogram(&key(name, labels), &METADATA)
    }
}

fn key(name: &'static str, labels: &[(&'static str, &str)]) -> Key {
    let labels = labels.iter().map(|(k, v)| Label::new(*k, (*v).to_owned()));
    Key::from_parts(name, labels.collect::<Vec<_>>())
}

fn millis(ms: u32) -> Duration {
    Duration::from_millis(ms.into())
}

#[cfg(test)]
#[path = "tests/metrics.rs"]
pub(crate) mod tests;
