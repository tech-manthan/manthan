//! `/healthz`, `/readyz` (cached) and `/metrics` on the main listener.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, header};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::HealthStatus;
use manthan_protocol::manthan::admin::ModelState;
use manthan_protocol::manthan::admin::{BackendKind, LoadMode};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::AppState;
use crate::authz::Caller;
use crate::error::ApiError;

/// How often the readiness checks run for the metrics when nobody asks `/readyz`.
pub const READY_REFRESH: Duration = Duration::from_secs(15);

/// How long a `/readyz` answer is reused.
pub const READY_TTL: Duration = Duration::from_secs(2);

/// A service besides the database that the server needs to be ready (Valkey in cluster mode).
#[async_trait::async_trait]
pub trait ReadyCheck: Send + Sync + 'static {
    /// The name `/readyz` reports when it fails.
    fn name(&self) -> &'static str;
    /// Whether it answers now.
    async fn ready(&self) -> bool;
}

/// The last readiness result. The lock is held while checking, so concurrent calls share one
/// check and a flood of `/readyz` costs at most one DB query per [`READY_TTL`].
#[derive(Default)]
pub struct ReadyCache {
    last: Mutex<Option<(Instant, Result<(), &'static str>)>>,
    extra: Vec<std::sync::Arc<dyn ReadyCheck>>,
}

impl ReadyCache {
    /// A cache that also asks `extra`, after the database.
    #[must_use]
    pub fn with_checks(extra: Vec<std::sync::Arc<dyn ReadyCheck>>) -> Self {
        Self {
            last: Mutex::default(),
            extra,
        }
    }

    /// The readiness result: `Err` names the first failing check. Reused for [`READY_TTL`].
    pub(crate) async fn get(&self, state: &AppState) -> Result<(), &'static str> {
        let mut last = self.last.lock().await;
        if let Some((at, result)) = *last
            && at.elapsed() < READY_TTL
        {
            return result;
        }
        let result = self.check_all(state).await;
        *last = Some((Instant::now(), result));
        result
    }

    /// Runs every check, sets `manthan_ready{check}` for each, and returns the first that
    /// failed. All run, so that the gauge shows each one also while an earlier one fails.
    async fn check_all(&self, state: &AppState) -> Result<(), &'static str> {
        // Stopping is no check of its own in the metrics: the process is about to go.
        let mut first = if state.shutdown.is_cancelled() {
            Err("shutdown")
        } else {
            Ok(())
        };
        let mut note = |name: &'static str, ready: bool| {
            state.metrics.set_ready(name, ready);
            if !ready && first.is_ok() {
                first = Err(name);
            }
        };
        let database = database_ready(state).await;
        note("database", database);
        note("models", database && models_ready(state).await);
        for extra in &self.extra {
            let ready = tokio::time::timeout(Duration::from_secs(1), extra.ready()).await;
            note(extra.name(), matches!(ready, Ok(true)));
        }
        first
    }

    /// Runs the checks every `interval` for as long as the server runs, so that the metrics
    /// show readiness also when nobody calls `/readyz` (for example behind a Unix socket).
    pub fn spawn_refresh(state: &AppState, interval: Duration) {
        let state = state.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    () = state.shutdown.cancelled() => return,
                    _ = tick.tick() => {}
                }
                let ready = state.ready.clone();
                let _ = ready.get(&state).await;
            }
        });
    }
}

/// The database answers a ping within a second.
async fn database_ready(state: &AppState) -> bool {
    let ping = tokio::time::timeout(Duration::from_secs(1), state.repos.health.ping()).await;
    if let Ok(Err(error)) = &ping {
        tracing::warn!(%error, "readiness: database");
    }
    matches!(ping, Ok(Ok(())))
}

/// Every enabled model is ready (`always`) or loadable (`on_demand`), and there is at least one.
///
/// Models served only by registered workers (`openai_compat` with neither `url` nor `path`) are
/// left out of the check: workers come and go, and one being away must not take the whole server
/// out of a load balancer. They still count as "at least one model".
pub async fn models_ready(state: &AppState) -> bool {
    let Ok(models) = state.repos.models.list(false).await else {
        return false;
    };
    let enabled: Vec<_> = models.into_iter().filter(|m| m.enabled).collect();
    !enabled.is_empty()
        && enabled
            .iter()
            .filter(|model| !worker_served(model))
            .all(|model| match model.load_mode {
                LoadMode::Always => state
                    .models
                    .state(&model.name)
                    .is_some_and(|r| r.state == ModelState::Ready),
                LoadMode::OnDemand => loadable(state, model),
            })
}

/// An `openai_compat` model with no `url` and no `path`: only registered workers serve it.
fn worker_served(model: &manthan_db::ModelRow) -> bool {
    model.backend == BackendKind::OpenaiCompat
        && model.url.as_deref().is_none_or(str::is_empty)
        && model.path.as_deref().is_none_or(str::is_empty)
}

fn loadable(state: &AppState, model: &manthan_db::ModelRow) -> bool {
    match model.backend {
        BackendKind::Mock => true,
        BackendKind::OpenaiCompat => model.url.as_deref().is_some_and(|u| !u.is_empty()),
        BackendKind::LlamaServer => model
            .path
            .as_deref()
            .is_some_and(|p| state.config.backends.models_dir.join(p).is_file()),
    }
}

/// `GET /healthz`: always 200 while the server runs.
pub async fn healthz() -> Json<HealthStatus> {
    Json(HealthStatus {
        status: "ok".to_owned(),
    })
}

/// `GET /readyz`.
///
/// # Errors
/// 503 `not_ready` naming only the failing check.
pub async fn readyz(State(state): State<AppState>) -> Result<Json<HealthStatus>, ApiError> {
    let ready = state.ready.clone();
    match ready.get(&state).await {
        Ok(()) => Ok(Json(HealthStatus {
            status: "ready".to_owned(),
        })),
        Err(what) => Err(ApiError::new(ErrorCode::NotReady).message(what)),
    }
}

/// `GET /metrics` on the main listener: admins only.
///
/// # Errors
/// 401/403 for anyone else; 404 while `ops.metrics.enabled` is off.
pub async fn metrics(State(state): State<AppState>, caller: Caller) -> Result<Response, ApiError> {
    caller.admin(&state)?;
    if !state.flags.ops_metrics_enabled(&EvalContext::default()) {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    let mut response = state.metrics.render().into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(manthan_telemetry::METRICS_CONTENT_TYPE),
    );
    Ok(response)
}
