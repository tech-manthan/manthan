//! `/admin/models*` and `/admin/model-aliases*` (`docs/specs/api.md` § Admin API).
//!
//! `settings.extra_args` and `settings.api_key_env` are config-only. SSRF: no
//! `openai_compat` model and no `url` through the API. T-SIDE-05: paths are checked with
//! [`check_model_path`], and errors never show a resolved path.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use manthan_backends::check_model_path;
use manthan_config::duration::{format_duration, parse_duration};
use manthan_config::{GpuLayers, Pooling};
use manthan_db::{ModelPatch, ModelRow, ModelSettings, ModelSource, NewModel, RepoError};
use manthan_flags::{EvalContext, FlagsExt as _, ModelFlagDefaults};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ModelId, ModelKind};
use manthan_protocol::manthan::admin::{
    AdminModel, BackendKind, LoadMode, ModelAlias, ModelEffective, ModelRuntime, ModelState,
    UpdateModelRequest,
};
use manthan_protocol::manthan::common::ListPage;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::admin::{Admin, audit, begin, entry, free_text};
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;

fn bad(param: &str) -> ApiError {
    ApiError::new(ErrorCode::InvalidBody).param(param)
}

fn bad_path(param: &str) -> ApiError {
    // The message is fixed: never the resolved path (T-INFO, T-SIDE-05).
    ApiError::new(ErrorCode::InvalidModelPath)
        .param(param)
        .message("Model paths must be relative to the models directory and may not leave it.")
}

/// The API view of a model, with flag-resolved and runtime values.
pub fn view(state: &AppState, row: &ModelRow, aliases: &[manthan_db::AliasRow]) -> AdminModel {
    let ctx = EvalContext::default();
    let f = &state.flags;
    let enabled = f.model_enabled(&row.name, &ctx);
    let queue = state.router.queue_stats(&row.name);
    let runtime = state.models.state(&row.name).unwrap_or(ModelRuntime {
        state: ModelState::Unloaded,
        slots_total: row.settings.parallel,
        slots_busy: 0,
        queue_depth: 0,
        loaded_at: None,
        last_error: None,
    });
    let runtime = ModelRuntime {
        state: if enabled {
            runtime.state
        } else {
            ModelState::Disabled
        },
        queue_depth: queue.queued,
        ..runtime
    };
    AdminModel {
        id: ModelId::from_uuid(row.id),
        object: "model".to_owned(),
        name: row.name.clone(),
        display_name: row.display_name.clone(),
        source: row.source.as_str().to_owned(),
        backend: row.backend,
        capabilities: row.capabilities.clone(),
        path: row.path.clone(),
        mmproj_path: row.mmproj_path.clone(),
        url: row.url.clone(),
        ctx_size: row.ctx_size,
        parallel: row.settings.parallel,
        max_output_tokens: row.max_output_tokens,
        memory_estimate_mb: row.memory_estimate_mb,
        aliases: aliases
            .iter()
            .filter(|a| a.model_id == row.id)
            .map(|a| a.alias.clone())
            .collect(),
        owned_by: row.owned_by.clone(),
        effective: ModelEffective {
            enabled,
            allowed_plans: f.model_allowed_plans(&row.name, &ctx),
            load_mode: f.model_load_mode(&row.name, &ctx),
            idle_unload: format_duration(f.model_idle_unload(&row.name, &ctx)),
            max_context: f.model_max_context(&row.name, &ctx),
        },
        origin: row.settings.origin.clone(),
        runtime,
        created_at: row.created_at.as_secs(),
        updated_at: row.updated_at.as_secs(),
    }
}

async fn one(state: &AppState, row: &ModelRow) -> Result<AdminModel, ApiError> {
    let aliases = state.repos.models.list_aliases().await?;
    Ok(view(state, row, &aliases))
}

/// After a registry change: flags, router and sidecars see the new list.
async fn changed(state: &AppState) -> Result<(), ApiError> {
    let rows = state.repos.models.list(false).await?;
    state
        .flags
        .set_models(rows.iter().map(ModelFlagDefaults::from).collect());
    // Row 61 (b): metrics label the new list by name.
    state
        .metrics
        .set_models(rows.iter().map(|r| r.name.clone()));
    state.router.reload_models().await?;
    state.models.reload().await?;
    Ok(())
}

/// `?include_deleted=`.
#[derive(Debug, Deserialize)]
pub struct ModelsQuery {
    #[serde(default)]
    include_deleted: bool,
}

/// `GET /admin/models`.
///
/// # Errors
/// 500 on database errors.
pub async fn list(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(q): ApiQuery<ModelsQuery>,
) -> Result<Json<ListPage<AdminModel>>, ApiError> {
    let rows = state.repos.models.list(q.include_deleted).await?;
    let aliases = state.repos.models.list_aliases().await?;
    let data = rows.iter().map(|r| view(&state, r, &aliases)).collect();
    Ok(Json(ListPage::new(data, false, None)))
}

/// Static settings that the API may write (`extra_args` and `api_key_env` are config only).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsInput {
    display_name: Option<String>,
    capabilities: Option<Vec<String>>,
    path: Option<String>,
    sha256: Option<String>,
    mmproj_path: Option<String>,
    mmproj_sha256: Option<String>,
    ctx_size: Option<u32>,
    parallel: Option<u32>,
    max_output_tokens: Option<u32>,
    memory_estimate_mb: Option<u32>,
    gpu_layers: Option<GpuLayers>,
    cache_type_k: Option<String>,
    cache_type_v: Option<String>,
    jinja: Option<bool>,
    pooling: Option<Pooling>,
    owned_by: Option<String>,
    shards: Option<Vec<manthan_db::ModelShard>>,
}

/// Refuses the config-only and outbound keys before typed parsing, so the error names them.
fn settings_input(value: Option<&Value>) -> Result<SettingsInput, ApiError> {
    let Some(value) = value else {
        return Ok(SettingsInput::default());
    };
    let map: &Map<String, Value> = value.as_object().ok_or_else(|| bad("settings"))?;
    for key in ["extra_args", "api_key_env"] {
        if map.contains_key(key) {
            return Err(bad(&format!("settings.{key}"))
                .message("This setting can only be set in the configuration file."));
        }
    }
    if map.contains_key("url") || map.contains_key("backend") {
        return Err(bad("settings.url")
            .message("A model's URL and backend cannot be changed through the API."));
    }
    serde_json::from_value(value.clone()).map_err(|_| bad("settings"))
}

const CAPABILITIES: [&str; 9] = [
    "chat",
    "completions",
    "embeddings",
    "tools",
    "json_schema",
    "vision",
    "rerank",
    "transcription",
    "reasoning",
];

fn check_capabilities(caps: &[String]) -> Result<(), ApiError> {
    if caps.is_empty() || caps.iter().any(|c| !CAPABILITIES.contains(&c.as_str())) {
        return Err(bad("capabilities"));
    }
    Ok(())
}

fn check_sha(sha: Option<&String>, param: &str) -> Result<(), ApiError> {
    match sha {
        Some(s) if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) => Err(bad(param)),
        _ => Ok(()),
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b))
}

/// Body of `POST /admin/models`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateModelRequest {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    backend: BackendKind,
    capabilities: Vec<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    mmproj_path: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
    ctx_size: u32,
    #[serde(default)]
    parallel: Option<u32>,
    max_output_tokens: u32,
    #[serde(default)]
    load_mode: Option<LoadMode>,
    #[serde(default)]
    idle_unload: Option<String>,
    #[serde(default)]
    allowed_plans: Option<Vec<String>>,
    #[serde(default)]
    pooling: Option<Pooling>,
    #[serde(default)]
    settings: Option<Value>,
}

/// `POST /admin/models`.
///
/// # Errors
/// 400 `invalid_body`, `invalid_model_path`; 409 `already_exists`.
pub async fn create(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(req): ApiJson<CreateModelRequest>,
) -> Result<(StatusCode, Json<AdminModel>), ApiError> {
    let new = new_model(req, state.clock.now())?;
    let row = insert(&state, new, |row| {
        let id = ModelId::from_uuid(row.id).to_string();
        let details = json!({"name": row.name});
        entry(&state, &caller, "model.create", "model", id, details)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(one(&state, &row).await?)))
}

/// The checks of `POST /admin/models`, shared with catalog registration and the CLI.
///
/// # Errors
/// 400 `invalid_body`, `invalid_model_path`.
pub fn new_model(
    req: CreateModelRequest,
    now: manthan_protocol::time::UnixMillis,
) -> Result<NewModel, ApiError> {
    let extra = settings_input(req.settings.as_ref())?;
    match req.backend {
        BackendKind::LlamaServer | BackendKind::Mock => {}
        BackendKind::OpenaiCompat => {
            return Err(bad("backend")
                .message("openai_compat models can only be defined in the configuration file."));
        }
    }
    if req.url.is_some() {
        return Err(bad("url"));
    }
    if !valid_name(&req.name) || manthan_config::RESERVED_MODEL_NAMES.contains(&req.name.as_str()) {
        return Err(bad("name"));
    }
    check_capabilities(&req.capabilities)?;
    if req.backend == BackendKind::LlamaServer && req.path.is_none() {
        return Err(bad_path("path"));
    }
    for (param, path) in [("path", &req.path), ("mmproj_path", &req.mmproj_path)] {
        if let Some(path) = path {
            check_model_path(path).map_err(|_| bad_path(param))?;
        }
    }
    check_sha(req.sha256.as_ref(), "sha256")?;
    check_sha(extra.mmproj_sha256.as_ref(), "settings.mmproj_sha256")?;
    for shard in extra.shards.iter().flatten() {
        check_sha(Some(&shard.sha256), "settings.shards")?;
        manthan_backends::check_model_path(&shard.path).map_err(|_| bad("settings.shards"))?;
    }
    if extra.shards.as_ref().is_some_and(|s| s.len() > 64) {
        return Err(bad("settings.shards"));
    }
    if req.ctx_size == 0 || req.max_output_tokens == 0 || req.max_output_tokens > req.ctx_size {
        return Err(bad("max_output_tokens"));
    }
    let idle = match &req.idle_unload {
        Some(text) => parse_duration(text).map_err(|_| bad("idle_unload"))?,
        None => std::time::Duration::from_mins(10),
    };
    let settings = ModelSettings {
        parallel: req.parallel.or(extra.parallel).unwrap_or(1).clamp(1, 64),
        gpu_layers: extra.gpu_layers.unwrap_or_default(),
        cache_type_k: extra.cache_type_k,
        cache_type_v: extra.cache_type_v,
        jinja: extra.jinja.unwrap_or(true),
        pooling: req.pooling.or(extra.pooling),
        extra_args: Vec::new(),
        api_key_env: None,
        origin: None,
        shards: extra.shards.unwrap_or_default(),
        ..ModelSettings::default()
    };
    let display = req.display_name.as_deref().unwrap_or(&req.name);
    let new = NewModel {
        id: uuid::Uuid::now_v7(),
        name: req.name.clone(),
        display_name: free_text(display, 100, "display_name")?,
        source: ModelSource::Admin,
        backend: req.backend,
        capabilities: req.capabilities,
        path: req.path,
        sha256: req.sha256,
        mmproj_path: req.mmproj_path,
        mmproj_sha256: extra.mmproj_sha256,
        url: None,
        settings,
        ctx_size: req.ctx_size,
        max_context: req.ctx_size,
        max_output_tokens: req.max_output_tokens,
        load_mode: req.load_mode.unwrap_or(LoadMode::OnDemand),
        idle_unload_ms: u64::try_from(idle.as_millis()).unwrap_or(u64::MAX),
        memory_estimate_mb: extra.memory_estimate_mb.unwrap_or(0),
        allowed_plans: req.allowed_plans.unwrap_or_else(|| vec!["*".to_owned()]),
        enabled: true,
        owned_by: extra.owned_by.unwrap_or_else(|| "manthan".to_owned()),
        created_at: now,
    };
    Ok(new)
}

/// Inserts with the audit row that `audit` makes for it, in one unit of work, then
/// reloads the registry.
pub(crate) async fn insert(
    state: &AppState,
    new: NewModel,
    audit: impl FnOnce(&ModelRow) -> manthan_db::NewAuditRow + Send,
) -> Result<ModelRow, ApiError> {
    let mut work = begin(state).await?;
    let row = work.create_model(new).await.map_err(|e| match e {
        RepoError::Conflict(_) => ApiError::new(ErrorCode::AlreadyExists).param("name"),
        other => other.into(),
    })?;
    work.audit(audit(&row)).await?;
    work.commit().await?;
    changed(state).await?;
    Ok(row)
}

async fn row_of(state: &AppState, id: &str) -> Result<ModelRow, ApiError> {
    let id = id
        .parse::<manthan_protocol::ids::PublicId<ModelKind>>()
        .map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    let row = state.repos.models.get(id.uuid()).await?;
    if row.deleted_at.is_some() {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    Ok(row)
}

/// `GET /admin/models/{model_id}`.
///
/// # Errors
/// 404.
pub async fn get(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<AdminModel>, ApiError> {
    let row = row_of(&state, &id).await?;
    Ok(Json(one(&state, &row).await?))
}

/// `PATCH /admin/models/{model_id}`: flag fields become `models.<name>.*` overrides; static
/// fields only for `source: admin` models.
///
/// # Errors
/// 409 `read_only_resource`; 400 `invalid_body`, `invalid_model_path`, `invalid_flag_value`.
pub async fn update(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(req): ApiJson<UpdateModelRequest>,
) -> Result<Json<AdminModel>, ApiError> {
    let row = row_of(&state, &id).await?;
    let extra = settings_input(req.settings.as_ref())?;
    if req.settings.is_some() && row.source == ModelSource::Config {
        return Err(ApiError::new(ErrorCode::ReadOnlyResource).param("settings"));
    }
    // Validate every override before writing any.
    let mut overrides = Vec::new();
    let values = [
        ("enabled", req.enabled.map(Value::Bool)),
        ("allowed_plans", req.allowed_plans.map(|p| json!(p))),
        ("load_mode", req.load_mode.map(|m| json!(m))),
        ("idle_unload", req.idle_unload.map(Value::String)),
        ("max_context", req.max_context.map(|n| json!(n))),
    ];
    for (field, value) in values {
        if let Some(value) = value {
            let key = format!("models.{}.{field}", row.name);
            let value = state.flags.validate_value(&key, &value)?;
            overrides.push((key, value));
        }
    }
    // Everything is validated before the first write (L10).
    let patch = req
        .settings
        .is_some()
        .then(|| settings_patch(&row, &extra))
        .transpose()?;
    // The settings, every override and every entry are one unit: a failure
    // half-way leaves the model as it was.
    let mut work = begin(&state).await?;
    if let Some(patch) = patch {
        work.update_model(row.id, patch, state.clock.now()).await?;
    }
    let by = Some(caller.principal.user.id);
    let mut changes = Vec::new();
    for (key, value) in overrides {
        let old = work
            .set_override(&key, &value, "", by, state.clock.now())
            .await?;
        let details = json!({"key": key, "old": old, "new": value});
        let row = entry(
            &state,
            &caller,
            "flag.override.set",
            "flag",
            key.clone(),
            details,
        );
        work.audit(row).await?;
        changes.push(key);
    }
    let id = ModelId::from_uuid(row.id).to_string();
    let details = json!({"overrides": changes, "settings": req.settings.is_some()});
    work.audit(entry(&state, &caller, "model.update", "model", id, details))
        .await?;
    work.commit().await?;
    state.flags.refresh().await?;
    changed(&state).await?;
    let row = state.repos.models.get(row.id).await?;
    Ok(Json(one(&state, &row).await?))
}

/// The static fields of a `source: admin` model, checked like on create.
fn settings_patch(row: &ModelRow, extra: &SettingsInput) -> Result<ModelPatch, ApiError> {
    for (param, path) in [
        ("settings.path", &extra.path),
        ("settings.mmproj_path", &extra.mmproj_path),
    ] {
        if let Some(path) = path {
            check_model_path(path).map_err(|_| bad_path(param))?;
        }
    }
    if let Some(caps) = &extra.capabilities {
        check_capabilities(caps)?;
    }
    check_sha(extra.sha256.as_ref(), "settings.sha256")?;
    check_sha(extra.mmproj_sha256.as_ref(), "settings.mmproj_sha256")?;
    // As on create, for the values the model ends up with (L9).
    let ctx = extra.ctx_size.unwrap_or(row.ctx_size);
    let output = extra.max_output_tokens.unwrap_or(row.max_output_tokens);
    if ctx == 0 || output == 0 || output > ctx {
        let param = if extra.max_output_tokens.is_some() {
            "settings.max_output_tokens"
        } else {
            "settings.ctx_size"
        };
        return Err(bad(param));
    }
    let mut settings = row.settings.clone();
    if let Some(p) = extra.parallel {
        settings.parallel = p.clamp(1, 64);
    }
    if let Some(g) = extra.gpu_layers {
        settings.gpu_layers = g;
    }
    if extra.cache_type_k.is_some() {
        settings.cache_type_k.clone_from(&extra.cache_type_k);
    }
    if extra.cache_type_v.is_some() {
        settings.cache_type_v.clone_from(&extra.cache_type_v);
    }
    if let Some(j) = extra.jinja {
        settings.jinja = j;
    }
    if extra.pooling.is_some() {
        settings.pooling = extra.pooling;
    }
    let patch = ModelPatch {
        display_name: extra
            .display_name
            .as_deref()
            .map(|t| free_text(t, 100, "settings.display_name"))
            .transpose()?,
        capabilities: extra.capabilities.clone(),
        path: extra.path.clone().map(Some),
        sha256: extra.sha256.clone().map(Some),
        mmproj_path: extra.mmproj_path.clone().map(Some),
        mmproj_sha256: extra.mmproj_sha256.clone().map(Some),
        settings: Some(settings),
        ctx_size: extra.ctx_size,
        max_output_tokens: extra.max_output_tokens,
        memory_estimate_mb: extra.memory_estimate_mb,
        owned_by: extra.owned_by.clone(),
    };
    Ok(patch)
}

/// `DELETE /admin/models/{model_id}`: admin models only; unloads first.
///
/// # Errors
/// 409 `read_only_resource` for config models.
pub async fn delete(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let row = row_of(&state, &id).await?;
    if row.source == ModelSource::Config {
        return Err(ApiError::new(ErrorCode::ReadOnlyResource));
    }
    if let Err(error) = state.models.unload(&row.name, true).await {
        tracing::warn!(%error, model = %row.name, "unload before delete");
    }
    let mut work = begin(&state).await?;
    work.delete_model(row.id, state.clock.now()).await?;
    let id = ModelId::from_uuid(row.id).to_string();
    let details = json!({"name": row.name});
    work.audit(entry(&state, &caller, "model.delete", "model", id, details))
        .await?;
    work.commit().await?;
    changed(&state).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/models/{model_id}/load`: 202.
///
/// # Errors
/// 503 `model_unavailable` if the memory budget cannot fit it.
pub async fn load(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<(StatusCode, Json<AdminModel>), ApiError> {
    let row = row_of(&state, &id).await?;
    let id = ModelId::from_uuid(row.id).to_string();
    let models = state.models.clone();
    let name = row.name.clone();
    // Loading can take minutes: start it, answer at once.
    let result = tokio::time::timeout(
        std::time::Duration::from_millis(200),
        models.ensure_loaded(&name),
    )
    .await;
    if let Ok(Err(error)) = result {
        return Err(error.into());
    }
    if result.is_err() {
        let models = state.models.clone();
        tokio::spawn(async move {
            if let Err(error) = models.ensure_loaded(&name).await {
                tracing::warn!(%error, model = %name, "admin load");
            }
        });
    }
    audit(
        &state,
        &caller,
        "model.load",
        "model",
        id,
        json!({"name": row.name}),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(one(&state, &row).await?)))
}

/// Body of `POST /admin/models/{model_id}/unload`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnloadRequest {
    #[serde(default)]
    force: bool,
}

/// `POST /admin/models/{model_id}/unload`: 202.
///
/// # Errors
/// 404.
pub async fn unload(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    req: axum::extract::Request,
) -> Result<(StatusCode, Json<AdminModel>), ApiError> {
    let body: UnloadRequest = crate::auth_routes::optional_json(&state, req).await?;
    let row = row_of(&state, &id).await?;
    let force = body.force;
    let models = state.models.clone();
    let name = row.name.clone();
    tokio::spawn(async move {
        if let Err(error) = models.unload(&name, force).await {
            tracing::warn!(%error, model = %name, "admin unload");
        }
    });
    let id = ModelId::from_uuid(row.id).to_string();
    audit(
        &state,
        &caller,
        "model.unload",
        "model",
        id,
        json!({"name": row.name, "force": force}),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(one(&state, &row).await?)))
}

fn alias_view(alias: &manthan_db::AliasRow, models: &[ModelRow]) -> ModelAlias {
    ModelAlias {
        alias: alias.alias.clone(),
        model: models
            .iter()
            .find(|m| m.id == alias.model_id)
            .map_or_else(String::new, |m| m.name.clone()),
        source: alias.source.as_str().to_owned(),
        created_at: alias.created_at.as_secs(),
    }
}

/// `GET /admin/model-aliases`.
///
/// # Errors
/// 500 on database errors.
pub async fn aliases(
    State(state): State<AppState>,
    _: Admin,
) -> Result<Json<ListPage<ModelAlias>>, ApiError> {
    let models = state.repos.models.list(true).await?;
    let data = state
        .repos
        .models
        .list_aliases()
        .await?
        .iter()
        .map(|a| alias_view(a, &models))
        .collect();
    Ok(Json(ListPage::new(data, false, None)))
}

/// Body of `PUT /admin/model-aliases/{alias}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AliasRequest {
    model: String,
}

async fn config_alias(state: &AppState, alias: &str) -> Result<bool, ApiError> {
    Ok(state
        .repos
        .models
        .list_aliases()
        .await?
        .iter()
        .any(|a| a.alias == alias && a.source == ModelSource::Config))
}

/// `PUT /admin/model-aliases/{alias}`: creates or retargets.
///
/// # Errors
/// 400 `invalid_body`; 409 `read_only_resource`; 422 `invalid_state_change`.
pub async fn set_alias(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(alias): ApiPath<String>,
    ApiJson(req): ApiJson<AliasRequest>,
) -> Result<Json<ModelAlias>, ApiError> {
    if !valid_name(&alias) {
        return Err(
            bad("alias").message("Aliases are lowercase letters, digits, '-', '_' and '.'.")
        );
    }
    if config_alias(&state, &alias).await? {
        return Err(ApiError::new(ErrorCode::ReadOnlyResource));
    }
    let models = state.repos.models.list(false).await?;
    if models.iter().any(|m| m.name == alias) {
        return Err(ApiError::new(ErrorCode::InvalidStateChange).param("alias"));
    }
    let target = models
        .iter()
        .find(|m| m.name == req.model)
        .ok_or_else(|| bad("model").message("No such model."))?;
    let mut work = begin(&state).await?;
    let row = work
        .set_alias(&alias, target.id, state.clock.now())
        .await
        .map_err(|e| match e {
            RepoError::AliasIsModel(_) => {
                ApiError::new(ErrorCode::InvalidStateChange).param("alias")
            }
            other => other.into(),
        })?;
    let details = json!({"model": req.model});
    let audit = entry(
        &state,
        &caller,
        "model.alias.set",
        "model_alias",
        alias.clone(),
        details,
    );
    work.audit(audit).await?;
    work.commit().await?;
    changed(&state).await?;
    Ok(Json(alias_view(&row, &models)))
}

/// `DELETE /admin/model-aliases/{alias}`.
///
/// # Errors
/// 409 `read_only_resource` for config aliases; 404.
pub async fn delete_alias(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(alias): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    if config_alias(&state, &alias).await? {
        return Err(ApiError::new(ErrorCode::ReadOnlyResource));
    }
    let mut work = begin(&state).await?;
    work.delete_alias(&alias).await?;
    let audit = entry(
        &state,
        &caller,
        "model.alias.delete",
        "model_alias",
        alias,
        json!({}),
    );
    work.audit(audit).await?;
    work.commit().await?;
    changed(&state).await?;
    Ok(StatusCode::NO_CONTENT)
}
