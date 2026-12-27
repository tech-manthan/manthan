//! Inference workers: `POST /internal/workers/register` and `/heartbeat` with a worker token
//! (config `cluster.workers.tokens`), and the admin view `GET /admin/workers`,
//! `DELETE /admin/workers/{worker_id}` (`docs/specs/server-v1.md` § Engines and workers).

use std::net::IpAddr;
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use http::{HeaderMap, StatusCode, header};
use ipnet::IpNet;
use manthan_auth::{AttemptDecision, AttemptKey, AttemptPolicy, RequestMeta, ip_key};
use manthan_backends::{WorkerReport, WorkerView};
use manthan_config::BaseUrlPattern;
use manthan_db::{RepoError, WorkerRow, WorkerStatus};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{WorkerId, WorkerKind};
use manthan_protocol::manthan::ListPage;
use manthan_protocol::manthan::cluster::{
    RegisterWorker, RegisteredWorker, Worker, WorkerEngine, WorkerHeartbeat, WorkerState,
};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::AppState;
use crate::admin::{Admin, audit};
use crate::authz::Meta;
use crate::body::{ApiJson, ApiPath};
use crate::error::ApiError;

/// Longest worker name and number of models a worker may announce.
const MAX_NAME: usize = 64;
const MAX_MODELS: usize = 64;

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// 403 `feature_disabled` while `ops.workers.registration` is off.
fn enabled(state: &AppState) -> Result<(), ApiError> {
    if state
        .flags
        .ops_workers_registration(&EvalContext::default())
    {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::FeatureDisabled).param("ops.workers.registration"))
    }
}

/// How long wrong worker tokens from one address are remembered, and how long the lockout of
/// flag `ops.workers.token_failures_per_ip` lasts.
const TOKEN_FAILURE_WINDOW: Duration = Duration::from_mins(15);
/// Limiter scope of wrong worker tokens.
const TOKEN_FAILURE_SCOPE: &str = "worker_token_ip";

/// Checks the caller of a worker route: its network (`cluster.workers.allowed_networks`), the
/// lockout after wrong tokens, then the token. Returns the SHA-256 of the token.
///
/// A refusal is counted in `manthan_worker_auth_failures_total` by reason and logged with the
/// client IP; the address never becomes a metric label.
fn caller(state: &AppState, meta: &RequestMeta, headers: &HeaderMap) -> Result<String, ApiError> {
    let refused = |reason: &'static str, error: ApiError| {
        state.metrics.worker_auth_failure(reason);
        tracing::warn!(ip = ?meta.ip, reason, "refused a call to the worker routes");
        error
    };
    if !network_allowed(&state.config.cluster.workers.allowed_networks, meta.ip) {
        // As if the route did not exist: outside the allowed networks there is nothing to find.
        return Err(refused("network", ApiError::new(ErrorCode::NotFound)));
    }
    let max = state
        .flags
        .ops_workers_token_failures_per_ip(&EvalContext::default());
    let limit = (max > 0).then(|| {
        let key = AttemptKey {
            scope: TOKEN_FAILURE_SCOPE,
            subject: meta.ip.map_or_else(|| "unknown".to_owned(), ip_key),
        };
        let policy = AttemptPolicy::Window {
            max,
            window: TOKEN_FAILURE_WINDOW,
        };
        (key, policy)
    });
    if let Some((key, policy)) = &limit
        && let AttemptDecision::Blocked { retry_after } = state.attempts.check(key, policy)
    {
        let error = ApiError::new(ErrorCode::TooManyAttempts).retry_after(Some(retry_after));
        return Err(refused("locked", error));
    }
    match token(state, headers) {
        Ok(hash) => Ok(hash),
        Err(error) => {
            let reason = if error.code == ErrorCode::MissingCredentials {
                "missing"
            } else {
                "invalid"
            };
            if let Some((key, policy)) = &limit {
                state.attempts.record_failure(key, policy);
            }
            Err(refused(reason, error))
        }
    }
}

/// Whether `ip` is in one of `networks`; an empty list allows every caller, a list allows no
/// caller whose address is unknown.
fn network_allowed(networks: &[IpNet], ip: Option<IpAddr>) -> bool {
    if networks.is_empty() {
        return true;
    }
    let Some(ip) = ip.map(|ip| ip.to_canonical()) else {
        return false;
    };
    networks.iter().any(|net| net.contains(&ip))
}

/// The SHA-256 of the bearer, when it is one of the configured worker tokens.
fn token(state: &AppState, headers: &HeaderMap) -> Result<String, ApiError> {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| ApiError::new(ErrorCode::MissingCredentials))?;
    let presented = hash(bearer);
    let known = state.config.cluster.workers.token_list();
    // Hashes of equal length compared in full, so the time says nothing about the token.
    let found = known.iter().fold(false, |found, t| {
        let h = hash(t);
        let same = h
            .bytes()
            .zip(presented.bytes())
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0;
        found | same
    });
    if found {
        Ok(presented)
    } else {
        Err(ApiError::new(ErrorCode::InvalidCredentials))
    }
}

fn engine_of(e: WorkerEngine) -> manthan_db::WorkerEngine {
    match e {
        WorkerEngine::LlamaServer => manthan_db::WorkerEngine::LlamaServer,
        WorkerEngine::Vllm => manthan_db::WorkerEngine::Vllm,
        WorkerEngine::Sglang => manthan_db::WorkerEngine::Sglang,
    }
}

fn status_of(s: WorkerState) -> WorkerStatus {
    match s {
        WorkerState::Ready => WorkerStatus::Ready,
        WorkerState::Draining => WorkerStatus::Draining,
        WorkerState::Down => WorkerStatus::Down,
    }
}

fn invalid(param: &'static str, message: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody)
        .param(param)
        .message(message)
}

/// The announced base URL, when the allow-list has it.
fn allowed_url(state: &AppState, base_url: &str) -> Result<Url, ApiError> {
    let url: Url = base_url
        .parse()
        .map_err(|_| invalid("base_url", "`base_url` is not a URL."))?;
    let allowed = state
        .config
        .cluster
        .workers
        .allowed_base_urls
        .iter()
        .filter_map(|p| BaseUrlPattern::parse(p))
        .any(|p| p.matches(&url));
    if !allowed || url.username() != "" || url.password().is_some() {
        return Err(invalid(
            "base_url",
            "`base_url` is not in cluster.workers.allowed_base_urls.",
        ));
    }
    Ok(url)
}

fn check_names(name: &str, models: &[String]) -> Result<(), ApiError> {
    let plain = |s: &str| {
        !s.is_empty()
            && s.len() <= MAX_NAME * 4
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.:/@".contains(c))
    };
    if name.len() > MAX_NAME || !plain(name) {
        return Err(invalid(
            "name",
            "`name` must be 1–64 letters, digits or -_.:/@.",
        ));
    }
    if models.len() > MAX_MODELS || !models.iter().all(|m| plain(m)) {
        return Err(invalid("models", "`models` must be up to 64 model names."));
    }
    Ok(())
}

/// Heartbeats are asked for at a third of the timeout, so one lost beat does not drop a worker.
fn interval(state: &AppState) -> u32 {
    let timeout = state
        .flags
        .ops_workers_heartbeat_timeout(&EvalContext::default());
    u32::try_from((timeout / 3).as_secs().max(1)).unwrap_or(10)
}

/// `POST /internal/workers/register`.
///
/// # Errors
/// 404 `not_found` from outside `cluster.workers.allowed_networks`, 429 `too_many_attempts`
/// during a lockout (flag `ops.workers.token_failures_per_ip`),
/// 403 `feature_disabled`, 401 for a missing or unknown token, 400 `invalid_body` for a name or
/// base URL that is not allowed, 409 `already_exists` when another worker holds the token.
pub async fn register(
    State(state): State<AppState>,
    Meta(meta): Meta,
    headers: HeaderMap,
    ApiJson(body): ApiJson<RegisterWorker>,
) -> Result<Json<RegisteredWorker>, ApiError> {
    enabled(&state)?;
    let token_hash = caller(&state, &meta, &headers)?;
    check_names(&body.name, &body.models)?;
    let url = allowed_url(&state, &body.base_url)?;
    let now = state.clock.now();
    let report = WorkerReport {
        max_concurrency: body.max_concurrency,
        version: body.version.clone(),
        ..WorkerReport::default()
    };
    let row = WorkerRow {
        id: uuid::Uuid::now_v7(),
        name: body.name,
        engine: engine_of(body.engine),
        base_url: url.to_string(),
        models: body.models,
        status: WorkerStatus::Ready,
        capacity: serde_json::to_value(&report).unwrap_or_default(),
        token_hash,
        registered_at: now,
        last_heartbeat_at: now,
    };
    let row = match state.repos.workers.register(row).await {
        Ok(row) => row,
        Err(RepoError::Conflict(_)) => {
            return Err(ApiError::new(ErrorCode::AlreadyExists)
                .param("authorization")
                .message("Another worker registered with this token."));
        }
        Err(error) => return Err(error.into()),
    };
    state.workers.upsert(&row);
    tracing::info!(worker = %row.name, base_url = %row.base_url, "worker registered");
    Ok(Json(RegisteredWorker {
        worker_id: WorkerId::from_uuid(row.id),
        heartbeat_interval_secs: interval(&state),
    }))
}

/// `POST /internal/workers/heartbeat`: 204.
///
/// # Errors
/// As [`register`]; 404 `not_found` when the token belongs to no worker or to another one.
pub async fn heartbeat(
    State(state): State<AppState>,
    Meta(meta): Meta,
    headers: HeaderMap,
    ApiJson(beat): ApiJson<WorkerHeartbeat>,
) -> Result<StatusCode, ApiError> {
    enabled(&state)?;
    let token_hash = caller(&state, &meta, &headers)?;
    let row = state.repos.workers.by_token(&token_hash).await?;
    if row.id != beat.worker_id.uuid() {
        return Err(ApiError::new(ErrorCode::NotFound).param("worker_id"));
    }
    check_names(&row.name, &beat.models)?;
    let old: WorkerReport = serde_json::from_value(row.capacity.clone()).unwrap_or_default();
    let report = WorkerReport {
        max_concurrency: beat.max_concurrency.or(old.max_concurrency),
        running: beat.active,
        waiting: beat.queued,
        kv_cache_usage: beat
            .kv_cache_usage
            .filter(|u| u.is_finite())
            .map(|u| u.clamp(0.0, 1.0)),
        kv_blocks_total: beat.kv_blocks_total,
        kv_blocks_free: beat.kv_blocks_free,
        kv_block_size: beat.kv_block_size.filter(|s| *s > 0),
        loras: beat.loras.into_iter().take(MAX_MODELS).collect(),
        version: old.version,
    };
    let capacity = serde_json::to_value(&report).unwrap_or_default();
    let now = state.clock.now();
    let status = status_of(beat.status);
    let row = state
        .repos
        .workers
        .heartbeat(row.id, status, beat.models, capacity, now)
        .await?;
    state.workers.upsert(&row);
    state.workers.publish_metrics();
    Ok(StatusCode::NO_CONTENT)
}

fn view(v: &WorkerView) -> Worker {
    let engine = match v.row.engine {
        manthan_db::WorkerEngine::LlamaServer => WorkerEngine::LlamaServer,
        manthan_db::WorkerEngine::Vllm => WorkerEngine::Vllm,
        manthan_db::WorkerEngine::Sglang => WorkerEngine::Sglang,
    };
    let status = match v.row.status {
        WorkerStatus::Ready if !v.routable => WorkerState::Down,
        WorkerStatus::Ready => WorkerState::Ready,
        WorkerStatus::Draining => WorkerState::Draining,
        WorkerStatus::Down => WorkerState::Down,
    };
    Worker {
        id: WorkerId::from_uuid(v.row.id),
        object: "worker".to_owned(),
        name: v.row.name.clone(),
        engine,
        base_url: v.row.base_url.clone(),
        status,
        models: v.row.models.clone(),
        active: v.report.running,
        queued: v.report.waiting,
        kv_cache_usage: v.report.kv_cache_usage,
        loras: v.report.loras.clone(),
        routable: v.routable,
        version: v.report.version.clone(),
        registered_at: v.row.registered_at.as_secs(),
        last_seen_at: Some(v.row.last_heartbeat_at.as_secs()),
    }
}

/// `GET /admin/workers`: every registered worker, by name. A worker silent past
/// `ops.workers.heartbeat_timeout` shows as `down`.
///
/// # Errors
/// 403 for non-admins; database errors.
pub async fn list(
    State(state): State<AppState>,
    Admin(_caller): Admin,
) -> Result<Json<ListPage<Worker>>, ApiError> {
    let rows = state.repos.workers.list().await?;
    state.workers.replace_all(&rows);
    let mut views: Vec<Worker> = state.workers.list().iter().map(view).collect();
    views.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Json(ListPage::new(views, false, None)))
}

/// `DELETE /admin/workers/{worker_id}`: 204. The worker must register again to get requests.
///
/// # Errors
/// 403 for non-admins, 404 for an unknown worker.
pub async fn remove(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = id
        .parse::<manthan_protocol::ids::PublicId<WorkerKind>>()
        .map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    state.repos.workers.remove(id.uuid()).await?;
    state.workers.remove(id.uuid());
    audit(
        &state,
        &caller,
        "worker.remove",
        "worker",
        id.to_string(),
        json!({}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Keeps this replica's directory in step with the `workers` table, and marks workers silent
/// past `ops.workers.heartbeat_timeout` as `down`, until shutdown. Each replica runs it; the
/// update is idempotent.
pub fn spawn_sync(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            let timeout = state
                .flags
                .ops_workers_heartbeat_timeout(&EvalContext::default());
            let every = (timeout / 3).max(Duration::from_secs(1));
            tokio::select! {
                () = state.shutdown.cancelled() => return,
                () = tokio::time::sleep(every) => {}
            }
            sync_once(&state, timeout).await;
        }
    });
}

/// One round of [`spawn_sync`].
pub async fn sync_once(state: &AppState, timeout: Duration) {
    let millis = i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX);
    let before = manthan_protocol::time::UnixMillis(state.clock.now().0.saturating_sub(millis));
    if let Err(error) = state.repos.workers.mark_silent_down(before).await {
        tracing::warn!(%error, "worker sweep");
    }
    match state.repos.workers.list().await {
        Ok(rows) => state.workers.replace_all(&rows),
        Err(error) => tracing::warn!(%error, "worker list"),
    }
}
