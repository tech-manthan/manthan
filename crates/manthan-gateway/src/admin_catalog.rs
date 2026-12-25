//! `/admin/catalog/*` (api.md § Model catalog) and the [`Registrar`] that turns a
//! finished catalog job into a model through the `POST /admin/models` checks.

use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use manthan_catalog::{
    CatalogError, CatalogRepo, CuratedModel, DownloadRequest, DownloadView, OllamaImportRequest,
    OllamaListing, RegisterModel, Registrar,
};
use manthan_db::{Actor, DownloadRow, DownloadStatus, Outcome};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{DownloadId, DownloadKind, ModelId, PublicId};
use manthan_protocol::manthan::common::ListPage;
use serde::Deserialize;
use serde_json::json;

use crate::AppState;
use crate::admin::{Admin, audit};
use crate::admin_models::{CreateModelRequest, insert, new_model};
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;
use crate::me::Paging;

#[allow(clippy::needless_pass_by_value)] // Used as `map_err(api)`.
fn api(error: CatalogError) -> ApiError {
    let mut out = ApiError::new(error.code());
    if let CatalogError::Internal(detail) = &error {
        tracing::error!(error = %detail, "model catalog");
    } else {
        out = out.message(error.to_string());
    }
    match error.param() {
        Some(param) => out.param(param),
        None => out,
    }
}

/// Checks the flag of a write route as an extractor, so it runs before the body is read
/// (a malformed body with the flag off still answers 403 `feature_disabled`).
fn gate(state: &AppState, flag: &'static str) -> Result<(), ApiError> {
    let ctx = EvalContext::default();
    let on = if flag == manthan_catalog::FLAG_CATALOG {
        state.flags.models_catalog_enabled(&ctx)
    } else {
        state.flags.models_ollama_import_enabled(&ctx)
    };
    if on {
        Ok(())
    } else {
        Err(api(CatalogError::Disabled(flag)))
    }
}

/// `models.catalog.enabled` is on. Put it before the body extractor.
pub struct CatalogOn;

impl FromRequestParts<AppState> for CatalogOn {
    type Rejection = ApiError;

    #[allow(clippy::unused_async_trait_impl)]
    async fn from_request_parts(_: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        gate(state, manthan_catalog::FLAG_CATALOG).map(|()| Self)
    }
}

/// `models.ollama.import_enabled` is on. Put it before the body extractor.
pub struct OllamaOn;

impl FromRequestParts<AppState> for OllamaOn {
    type Rejection = ApiError;

    #[allow(clippy::unused_async_trait_impl)]
    async fn from_request_parts(_: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        gate(state, manthan_catalog::FLAG_OLLAMA).map(|()| Self)
    }
}

/// Rows 84–86 serve jobs of either kind, so either flag opens them. An extractor, like
/// [`CatalogOn`], so it runs before the path and query are parsed.
pub struct JobsOn;

impl FromRequestParts<AppState> for JobsOn {
    type Rejection = ApiError;

    #[allow(clippy::unused_async_trait_impl)]
    async fn from_request_parts(_: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        jobs_gate(state).map(|()| Self)
    }
}

fn jobs_gate(state: &AppState) -> Result<(), ApiError> {
    let ctx = EvalContext::default();
    if state.flags.models_catalog_enabled(&ctx) || state.flags.models_ollama_import_enabled(&ctx) {
        Ok(())
    } else {
        Err(api(CatalogError::Disabled(manthan_catalog::FLAG_CATALOG)))
    }
}

/// `GET /admin/catalog/curated`.
///
/// # Errors
/// 403 `feature_disabled`.
pub async fn curated(
    State(state): State<AppState>,
    _: Admin,
    _: CatalogOn,
) -> Result<Json<ListPage<CuratedModel>>, ApiError> {
    let data = state.catalog.curated().map_err(api)?;
    Ok(Json(ListPage::new(data, false, None)))
}

/// `?q=&limit=`.
#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    q: Option<String>,
    limit: Option<u32>,
}

/// `GET /admin/catalog/search`.
///
/// # Errors
/// 403 `feature_disabled`; 400 `invalid_body`; 502 `upstream_error`; 504 `backend_timeout`.
pub async fn search(
    State(state): State<AppState>,
    _: Admin,
    _: CatalogOn,
    ApiQuery(q): ApiQuery<SearchQuery>,
) -> Result<Json<ListPage<manthan_catalog::CatalogModel>>, ApiError> {
    let text = q.q.unwrap_or_default();
    let data = state.catalog.search(&text, q.limit).await.map_err(api)?;
    Ok(Json(ListPage::new(data, false, None)))
}

/// `?revision=&ctx_size=`.
#[derive(Debug, Deserialize)]
pub struct FilesQuery {
    revision: Option<String>,
    ctx_size: Option<u32>,
}

/// `GET /admin/catalog/repos/{owner}/{repo}/files`.
///
/// # Errors
/// As `search`, plus 404 for an unknown repo.
pub async fn files(
    State(state): State<AppState>,
    _: Admin,
    _: CatalogOn,
    ApiPath((owner, repo)): ApiPath<(String, String)>,
    ApiQuery(q): ApiQuery<FilesQuery>,
) -> Result<Json<CatalogRepo>, ApiError> {
    let repo = format!("{owner}/{repo}");
    let out = state
        .catalog
        .repo_files(&repo, q.revision.as_deref(), q.ctx_size)
        .await
        .map_err(api)?;
    Ok(Json(out))
}

/// `POST /admin/catalog/downloads`: 202.
///
/// # Errors
/// As api.md for `POST /admin/catalog/downloads`.
pub async fn start(
    State(state): State<AppState>,
    Admin(caller): Admin,
    _: CatalogOn,
    ApiJson(req): ApiJson<DownloadRequest>,
) -> Result<(StatusCode, Json<DownloadView>), ApiError> {
    let by = Some(caller.principal.user.id);
    let row = state.catalog.prepare_download(req, by).await.map_err(api)?;
    let details = json!({
        "repo": row.repo, "sha": row.revision, "name": row.model_name, "license": row.license,
        "license_accepted": true, "files": row.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
    });
    let id = DownloadId::from_uuid(row.id).to_string();
    audited_start(
        &state,
        &caller,
        "catalog.download.start",
        row.id,
        id,
        details,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(state.catalog.view(&row))))
}

/// Writes the audit entry of a prepared job, then runs it, so the entry always comes before
/// any download (review L9). `audit` retries and logs a failed write without failing the
/// request, so the job is never left prepared but not run.
async fn audited_start(
    state: &AppState,
    caller: &crate::authz::Caller,
    action: &'static str,
    job: uuid::Uuid,
    id: String,
    details: serde_json::Value,
) -> Result<(), ApiError> {
    audit(state, caller, action, "model_download", id, details).await?;
    state.catalog.start(job);
    Ok(())
}

/// `?status=&limit=&after=`.
#[derive(Debug, Deserialize)]
pub struct DownloadsQuery {
    status: Option<DownloadStatus>,
    limit: Option<u32>,
    after: Option<String>,
}

/// `GET /admin/catalog/downloads`.
///
/// # Errors
/// 403 `feature_disabled` when both catalog flags are off.
pub async fn list(
    State(state): State<AppState>,
    _: Admin,
    _: JobsOn,
    ApiQuery(q): ApiQuery<DownloadsQuery>,
) -> Result<Json<ListPage<DownloadView>>, ApiError> {
    let page = Paging {
        limit: q.limit,
        after: q.after,
    }
    .request::<DownloadKind>()?;
    let rows = state.repos.downloads.list(q.status, page).await?;
    let last = rows
        .items
        .last()
        .map(|r| DownloadId::from_uuid(r.id).to_string());
    let data = rows.items.iter().map(|r| state.catalog.view(r)).collect();
    Ok(Json(ListPage::new(data, rows.has_more, last)))
}

fn job_id(text: &str) -> Result<uuid::Uuid, ApiError> {
    text.parse::<PublicId<DownloadKind>>()
        .map(|id| id.uuid())
        .map_err(|_| ApiError::new(ErrorCode::NotFound))
}

/// `GET /admin/catalog/downloads/{download_id}`.
///
/// # Errors
/// 404.
pub async fn get(
    State(state): State<AppState>,
    _: Admin,
    _: JobsOn,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<DownloadView>, ApiError> {
    let row = state.catalog.get(job_id(&id)?).await.map_err(api)?;
    Ok(Json(state.catalog.view(&row)))
}

/// `DELETE /admin/catalog/downloads/{download_id}`: cancels.
///
/// # Errors
/// 404; 409 `download_finished`.
pub async fn cancel(
    State(state): State<AppState>,
    Admin(caller): Admin,
    _: JobsOn,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<DownloadView>, ApiError> {
    let row = state.catalog.cancel(job_id(&id)?).await.map_err(api)?;
    let details = json!({"repo": row.repo, "name": row.model_name});
    audit(
        &state,
        &caller,
        "catalog.download.cancel",
        "model_download",
        id,
        details,
    )
    .await?;
    Ok(Json(state.catalog.view(&row)))
}

/// `GET /admin/catalog/ollama`.
///
/// # Errors
/// 403 `feature_disabled`.
pub async fn ollama(
    State(state): State<AppState>,
    _: Admin,
) -> Result<Json<OllamaListing>, ApiError> {
    Ok(Json(state.catalog.ollama_list().map_err(api)?))
}

/// `POST /admin/catalog/ollama/import`: 202.
///
/// # Errors
/// As api.md for `POST /admin/catalog/ollama/import`.
pub async fn ollama_import(
    State(state): State<AppState>,
    Admin(caller): Admin,
    _: OllamaOn,
    ApiJson(req): ApiJson<OllamaImportRequest>,
) -> Result<(StatusCode, Json<DownloadView>), ApiError> {
    let by = Some(caller.principal.user.id);
    let row = state
        .catalog
        .prepare_ollama_import(req, by)
        .await
        .map_err(api)?;
    let details = json!({
        "ollama": row.repo, "digest": row.revision, "name": row.model_name,
        "license": row.license, "license_accepted": true,
    });
    let id = DownloadId::from_uuid(row.id).to_string();
    audited_start(
        &state,
        &caller,
        "catalog.ollama.import",
        row.id,
        id,
        details,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(state.catalog.view(&row))))
}

/// Registers finished catalog jobs as `source: admin` models, audited `model.create` with the
/// job's creator as actor (CLI jobs: `system`). Bound to the state after it is built.
#[derive(Default)]
pub struct GatewayRegistrar {
    state: OnceLock<AppState>,
}

impl GatewayRegistrar {
    /// A registrar to bind later.
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Gives it the state it registers into. Later calls are ignored.
    pub fn bind(&self, state: AppState) {
        let _ = self.state.set(state);
    }
}

/// An API error as one line.
pub fn text(e: ApiError) -> String {
    let param = e.param.map(|p| format!(" ({p})")).unwrap_or_default();
    format!("{}{param}: {}", e.code.as_str(), e.message)
}

/// Validates and inserts the model of a finished job; shared with the CLI registrar.
///
/// # Errors
/// The `POST /admin/models` errors, as text.
pub async fn register_model(
    state: &AppState,
    job: &DownloadRow,
    model: &RegisterModel,
) -> Result<manthan_db::ModelRow, String> {
    let req: CreateModelRequest =
        serde_json::from_value(model.body.clone()).map_err(|e| format!("model body: {e}"))?;
    let mut new = new_model(req, state.clock.now()).map_err(text)?;
    new.settings.origin = Some(model.origin.clone());
    // The model and its entry are one unit.
    let row = insert(state, new, |row| {
        let event = manthan_telemetry::AuditEvent {
            actor: job.created_by.map_or(Actor::System, Actor::User),
            action: "model.create",
            target_kind: "model",
            target_id: ModelId::from_uuid(row.id).to_string(),
            outcome: Outcome::Success,
            ip: None,
            user_agent: None,
            request_id: None,
            details: json!({"name": row.name, "origin": model.origin}),
        };
        state.audit.row(event, state.clock.now())
    })
    .await
    .map_err(text)?;
    Ok(row)
}

#[async_trait]
impl Registrar for GatewayRegistrar {
    async fn register(
        &self,
        job: &DownloadRow,
        model: RegisterModel,
    ) -> Result<uuid::Uuid, String> {
        let state = self.state.get().ok_or("the registry is not ready")?;
        let row = register_model(state, job, &model).await?;
        if model.load {
            let models = state.models.clone();
            let name = row.name.clone();
            tokio::spawn(async move {
                if let Err(error) = models.ensure_loaded(&name).await {
                    tracing::warn!(%error, model = %name, "load after catalog install");
                }
            });
        }
        Ok(row.id)
    }
}
