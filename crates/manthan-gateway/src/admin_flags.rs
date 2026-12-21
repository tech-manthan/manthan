//! `/admin/flags*` (`docs/specs/api.md` rows 66–74): views, overrides, rules, explain, history.
//! Every write validates first, writes through `FlagRepo`, then refreshes the evaluator.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use manthan_db::{AuditQuery, FlagRulePatch, FlagRuleRow, NewFlagRule, RepoError};
use manthan_flags::{EvalContext, FlagDef};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{AuditId, AuditKind, RuleId, UserId};
use manthan_protocol::manthan::admin::AuditEntry;
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::flags::{
    FlagExplanation, FlagOverride, FlagRule, FlagView, RuleMatch, RuleRef, RuleRequest,
    SetOverrideRequest,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin::{Admin, audit, audit_entry, free_text};
use crate::body::ApiJson;
use crate::error::ApiError;
use crate::me::{Paging, list as page_list};

fn definition(state: &AppState, key: &str) -> Result<FlagDef, ApiError> {
    state
        .flags
        .definitions()
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, d)| d)
        .ok_or_else(|| ApiError::new(ErrorCode::FlagNotFound))
}

/// Row 35 (b): plan-valued flags must name an existing plan; `FlagAdmin` cannot see plans.
async fn check_plan(state: &AppState, key: &str, value: &Value) -> Result<(), ApiError> {
    if !matches!(key, "plans.open_signup" | "plans.invited") {
        return Ok(());
    }
    let name = value.as_str().unwrap_or_default();
    match state.repos.plans.get_by_name(name).await {
        Ok(plan) if plan.deleted_at.is_none() => Ok(()),
        Ok(_) | Err(RepoError::NotFound) => Err(ApiError::new(ErrorCode::InvalidFlagValue)
            .param("value")
            .message(format!("No plan named {name:?}."))),
        Err(other) => Err(other.into()),
    }
}

fn rule_view(row: &FlagRuleRow) -> FlagRule {
    FlagRule {
        id: RuleId::from_uuid(row.id).to_string(),
        flag: row.flag_key.clone(),
        priority: row.priority,
        condition: row.condition.clone(),
        value: row.value.clone(),
        enabled: row.enabled,
        description: row.description.clone(),
        source: "db".to_owned(),
        created_by: row.created_by.map(UserId::from_uuid),
        created_at: row.created_at.as_secs(),
        updated_at: row.updated_at.as_secs(),
    }
}

async fn views(
    state: &AppState,
    keys: &[(String, FlagDef)],
    with_rules: bool,
) -> Result<Vec<FlagView>, ApiError> {
    let overrides = state.repos.flags.overrides().await?.rows;
    let rules = if with_rules {
        state.repos.flags.rules().await?.rows
    } else {
        Vec::new()
    };
    let global = EvalContext::default();
    let mut out = Vec::with_capacity(keys.len());
    for (key, def) in keys {
        let eval = state.flags.evaluate(key, &global)?;
        let over = overrides
            .iter()
            .find(|o| &o.flag_key == key)
            .map(|o| FlagOverride {
                value: o.value.clone(),
                note: o.note.clone(),
                updated_by: o.updated_by.map(UserId::from_uuid),
                updated_at: o.updated_at.as_secs(),
            });
        let rules = with_rules.then(|| {
            let mut all = state.flags.file_rules(key);
            all.extend(rules.iter().filter(|r| &r.flag_key == key).map(rule_view));
            all
        });
        out.push(FlagView {
            key: key.clone(),
            flag_type: def.flag_type,
            allowed: (!def.allowed.is_empty())
                .then(|| def.allowed.iter().map(|s| (*s).to_owned()).collect()),
            default: serde_json::from_str(def.default_json).unwrap_or(Value::Null),
            value: eval.value,
            source: eval.source,
            r#override: over,
            scopes: def.scopes.to_vec(),
            client_visible: def.client_visible,
            restart_required: def.restart_required,
            pending_restart: state.flags.pending_restart(key),
            description: def.description.to_owned(),
            rules,
        });
    }
    Ok(out)
}

async fn view_of(state: &AppState, key: &str, with_rules: bool) -> Result<FlagView, ApiError> {
    let def = definition(state, key)?;
    let mut all = views(state, &[(key.to_owned(), def)], with_rules).await?;
    all.pop()
        .ok_or_else(|| ApiError::new(ErrorCode::FlagNotFound))
}

/// `?prefix=`.
#[derive(Debug, Deserialize)]
pub struct FlagsQuery {
    prefix: Option<String>,
}

/// `GET /admin/flags`.
///
/// # Errors
/// 500 on database errors.
pub async fn list(
    State(state): State<AppState>,
    _: Admin,
    Query(q): Query<FlagsQuery>,
) -> Result<Json<ListPage<FlagView>>, ApiError> {
    let prefix = q.prefix.unwrap_or_default();
    let keys: Vec<_> = state
        .flags
        .definitions()
        .into_iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .collect();
    Ok(Json(ListPage::new(
        views(&state, &keys, false).await?,
        false,
        None,
    )))
}

/// `GET /admin/flags/{key}`: with its rules.
///
/// # Errors
/// 404 `flag_not_found`.
pub async fn get(
    State(state): State<AppState>,
    _: Admin,
    Path(key): Path<String>,
) -> Result<Json<FlagView>, ApiError> {
    Ok(Json(view_of(&state, &key, true).await?))
}

/// `PUT /admin/flags/{key}/override`.
///
/// # Errors
/// 404 `flag_not_found`; 400 `invalid_flag_value`.
pub async fn set_override(
    State(state): State<AppState>,
    Admin(caller): Admin,
    Path(key): Path<String>,
    ApiJson(req): ApiJson<SetOverrideRequest>,
) -> Result<Json<FlagView>, ApiError> {
    definition(&state, &key)?;
    let value = state.flags.validate_value(&key, &req.value)?;
    check_plan(&state, &key, &value).await?;
    let note = free_text(req.note.as_deref().unwrap_or(""), 500, "note")?;
    let by = Some(caller.principal.user.id);
    let old = state
        .repos
        .flags
        .set_override(&key, &value, &note, by, state.clock.now())
        .await?;
    state.flags.refresh().await?;
    let details = json!({"key": key, "old": old, "new": value});
    audit(
        &state,
        &caller,
        "flag.override.set",
        "flag",
        key.clone(),
        details,
    )
    .await?;
    Ok(Json(view_of(&state, &key, false).await?))
}

/// `DELETE /admin/flags/{key}/override`.
///
/// # Errors
/// 404 `flag_not_found`.
pub async fn clear_override(
    State(state): State<AppState>,
    Admin(caller): Admin,
    Path(key): Path<String>,
) -> Result<Json<FlagView>, ApiError> {
    definition(&state, &key)?;
    let old = state.repos.flags.clear_override(&key).await?;
    state.flags.refresh().await?;
    audit(
        &state,
        &caller,
        "flag.override.clear",
        "flag",
        key.clone(),
        json!({"key": key, "old": old}),
    )
    .await?;
    Ok(Json(view_of(&state, &key, false).await?))
}

/// `?user=` (`usr_…` or email).
#[derive(Debug, Deserialize)]
pub struct ExplainQuery {
    user: Option<String>,
}

/// `GET /admin/flags/{key}/explain`.
///
/// # Errors
/// 404 `flag_not_found`, or `not_found` for an unknown user.
pub async fn explain(
    State(state): State<AppState>,
    _: Admin,
    Path(key): Path<String>,
    Query(q): Query<ExplainQuery>,
) -> Result<Json<FlagExplanation>, ApiError> {
    definition(&state, &key)?;
    let ctx = match q.user.as_deref() {
        None => EvalContext::default(),
        Some(who) => {
            let row = if let Ok(id) = who.parse::<UserId>() {
                state.repos.users.get(id.uuid()).await?
            } else {
                state
                    .repos
                    .users
                    .get_by_email(&who.trim().to_lowercase())
                    .await?
            };
            let plan = state.repos.plans.get(row.plan_id).await?;
            EvalContext {
                user_id: Some(UserId::from_uuid(row.id)),
                role: Some(row.role),
                plan: Some(plan.name),
            }
        }
    };
    Ok(Json(state.flags.explain(&key, &ctx)?))
}

/// Body of `POST /admin/flags/{key}/rules`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRuleRequest {
    #[serde(rename = "match")]
    condition: RuleMatch,
    value: Value,
    #[serde(default = "default_priority")]
    priority: i32,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    description: String,
}

const fn default_priority() -> i32 {
    100
}

const fn yes() -> bool {
    true
}

/// `POST /admin/flags/{key}/rules`: 201.
///
/// # Errors
/// 400 `invalid_flag_value` (also for disallowed scopes).
pub async fn create_rule(
    State(state): State<AppState>,
    Admin(caller): Admin,
    Path(key): Path<String>,
    ApiJson(req): ApiJson<CreateRuleRequest>,
) -> Result<(StatusCode, Json<FlagRule>), ApiError> {
    definition(&state, &key)?;
    let value = state
        .flags
        .validate_rule(&key, &req.condition, &req.value)?;
    check_plan(&state, &key, &value).await?;
    let new = NewFlagRule {
        id: uuid::Uuid::now_v7(),
        flag_key: key.clone(),
        priority: req.priority,
        condition: req.condition,
        value,
        enabled: req.enabled,
        description: free_text(&req.description, 500, "description")?,
        created_by: Some(caller.principal.user.id),
        created_at: state.clock.now(),
    };
    let row = state.repos.flags.create_rule(new).await?;
    state.flags.refresh().await?;
    let view = rule_view(&row);
    audit(
        &state,
        &caller,
        "flag.rule.create",
        "flag",
        key.clone(),
        json!({"rule": view}),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(view)))
}

/// A DB rule of `key`: file rules are read-only, malformed ids are 404.
async fn db_rule(state: &AppState, key: &str, rule_id: &str) -> Result<FlagRuleRow, ApiError> {
    definition(state, key)?;
    match rule_id.parse::<RuleRef>() {
        Ok(RuleRef::File(_)) => Err(ApiError::new(ErrorCode::ReadOnlyResource)),
        Err(_) => Err(ApiError::new(ErrorCode::NotFound)),
        Ok(RuleRef::Db(id)) => state
            .repos
            .flags
            .rules()
            .await?
            .rows
            .into_iter()
            .find(|r| r.id == id.uuid() && r.flag_key == key)
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound)),
    }
}

/// `PATCH /admin/flags/{key}/rules/{rule_id}`.
///
/// # Errors
/// 409 `read_only_resource` for file rules; 404; 400 `invalid_flag_value`.
pub async fn update_rule(
    State(state): State<AppState>,
    Admin(caller): Admin,
    Path((key, rule_id)): Path<(String, String)>,
    ApiJson(req): ApiJson<RuleRequest>,
) -> Result<Json<FlagRule>, ApiError> {
    let old = db_rule(&state, &key, &rule_id).await?;
    let condition = req
        .condition
        .clone()
        .unwrap_or_else(|| old.condition.clone());
    let value = req.value.clone().unwrap_or_else(|| old.value.clone());
    let value = state.flags.validate_rule(&key, &condition, &value)?;
    check_plan(&state, &key, &value).await?;
    let patch = FlagRulePatch {
        priority: req.priority,
        condition: req.condition,
        value: Some(value),
        enabled: req.enabled,
        description: req
            .description
            .as_deref()
            .map(|d| free_text(d, 500, "description"))
            .transpose()?,
    };
    let (before, after) = state
        .repos
        .flags
        .update_rule(old.id, patch, state.clock.now())
        .await
        .map_err(|e| match e {
            RepoError::NotFound => ApiError::new(ErrorCode::NotFound),
            other => other.into(),
        })?;
    state.flags.refresh().await?;
    let view = rule_view(&after);
    let details = json!({"rule_id": view.id, "old": rule_view(&before), "new": view});
    audit(
        &state,
        &caller,
        "flag.rule.update",
        "flag",
        key.clone(),
        details,
    )
    .await?;
    Ok(Json(view))
}

/// `DELETE /admin/flags/{key}/rules/{rule_id}`.
///
/// # Errors
/// 409 `read_only_resource` for file rules; 404.
pub async fn delete_rule(
    State(state): State<AppState>,
    Admin(caller): Admin,
    Path((key, rule_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let rule = db_rule(&state, &key, &rule_id).await?;
    let row = state.repos.flags.delete_rule(rule.id).await?;
    state.flags.refresh().await?;
    let view = rule_view(&row);
    audit(
        &state,
        &caller,
        "flag.rule.delete",
        "flag",
        key.clone(),
        json!({"rule": view}),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /admin/flags/{key}/history`: audit entries for this flag.
///
/// # Errors
/// 404 `flag_not_found`; 400 for bad paging.
pub async fn history(
    State(state): State<AppState>,
    _: Admin,
    Path(key): Path<String>,
    Query(paging): Query<Paging>,
) -> Result<Json<ListPage<AuditEntry>>, ApiError> {
    definition(&state, &key)?;
    let q = AuditQuery {
        action_prefix: Some("flag.".to_owned()),
        target_kind: Some("flag".to_owned()),
        target_id: Some(key),
        ..AuditQuery::default()
    };
    let rows = state
        .repos
        .audit
        .list(q, paging.request::<AuditKind>()?)
        .await?;
    Ok(Json(page_list(
        rows,
        |r| AuditId::from_uuid(r.id).to_string(),
        audit_entry,
    )))
}
