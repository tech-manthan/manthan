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

    async fn get(&self, state: &AppState) -> Result<(), &'static str> {
        let mut last = self.last.lock().await;
        if let Some((at, result)) = *last
            && at.elapsed() < READY_TTL
        {
            return result;
        }
        let mut result = check(state).await;
        if result.is_ok() {
            for extra in &self.extra {
                let ready = tokio::time::timeout(Duration::from_secs(1), extra.ready()).await;
                if !matches!(ready, Ok(true)) {
                    result = Err(extra.name());
                    break;
                }
            }
        }
        *last = Some((Instant::now(), result));
        result
    }
}

/// The name of the first failing check, never paths or model names.
async fn check(state: &AppState) -> Result<(), &'static str> {
    if state.shutdown.is_cancelled() {
        return Err("shutdown");
    }
    let ping = tokio::time::timeout(Duration::from_secs(1), state.repos.health.ping()).await;
    if !matches!(ping, Ok(Ok(()))) {
        if let Ok(Err(error)) = ping {
            tracing::warn!(%error, "readiness: database");
        }
        return Err("database");
    }
    if !models_ready(state).await {
        return Err("models");
    }
    Ok(())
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
