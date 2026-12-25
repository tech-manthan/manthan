//! `/admin/flags*` (`docs/specs/api.md` § Admin API): views, overrides, rules, explain, history.
//! Every write validates first, writes through `FlagRepo`, then refreshes the evaluator.

use axum::Json;
use axum::extract::State;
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
use crate::admin::{Admin, audit_entry, begin, entry, free_text};
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;
use crate::me::{Paging, list as page_list};

/// What the flag views and writes need: the HTTP API and the CLI (`manthan-server flags`) share it.
pub struct FlagStore<'a> {
    /// Evaluation and validation.
    pub flags: &'a dyn manthan_flags::FlagAdmin,
    /// Overrides, rules, plans and users.
    pub repos: &'a manthan_db::Repos,
}

fn store(state: &AppState) -> FlagStore<'_> {
    FlagStore {
        flags: state.flags.as_ref(),
        repos: &state.repos,
    }
}

fn definition(store: &FlagStore<'_>, key: &str) -> Result<FlagDef, ApiError> {
    store
        .flags
        .definitions()
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, d)| d)
        .ok_or_else(|| ApiError::new(ErrorCode::FlagNotFound))
}

/// Row 35 (b): plan-valued flags must name an existing plan; `FlagAdmin` cannot see plans.
async fn check_plan(store: &FlagStore<'_>, key: &str, value: &Value) -> Result<(), ApiError> {
    if !matches!(key, "plans.open_signup" | "plans.invited") {
        return Ok(());
    }
    let name = value.as_str().unwrap_or_default();
    match store.repos.plans.get_by_name(name).await {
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
    store: &FlagStore<'_>,
    keys: &[(String, FlagDef)],
    with_rules: bool,
) -> Result<Vec<FlagView>, ApiError> {
    let overrides = store.repos.flags.overrides().await?.rows;
    let rules = if with_rules {
        store.repos.flags.rules().await?.rows
    } else {
        Vec::new()
    };
    let global = EvalContext::default();
    let mut out = Vec::with_capacity(keys.len());
    for (key, def) in keys {
        let eval = store.flags.evaluate(key, &global)?;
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
            let mut all = store.flags.file_rules(key);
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
            pending_restart: store.flags.pending_restart(key),
            description: def.description.to_owned(),
            rules,
        });
    }
    Ok(out)
}

async fn view_of(store: &FlagStore<'_>, key: &str, with_rules: bool) -> Result<FlagView, ApiError> {
    let def = definition(store, key)?;
    let mut all = views(store, &[(key.to_owned(), def)], with_rules).await?;
    all.pop()
        .ok_or_else(|| ApiError::new(ErrorCode::FlagNotFound))
}

impl FlagStore<'_> {
    /// Every flag whose key starts with `prefix`, evaluated globally.
    ///
    /// # Errors
    /// Database errors.
    pub async fn list(&self, prefix: &str) -> Result<Vec<FlagView>, ApiError> {
        let keys: Vec<_> = self
            .flags
            .definitions()
            .into_iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .collect();
        views(self, &keys, false).await
    }

    /// One flag with its rules.
    ///
    /// # Errors
    /// `flag_not_found`.
    pub async fn view(&self, key: &str) -> Result<FlagView, ApiError> {
        view_of(self, key, true).await
    }

    /// Checks an override before it is written: the flag exists, the value fits it, a plan it
    /// names exists, and the note. Returns the value and note to write. Runs before the unit of
    /// work, which on SQLite holds the write lock.
    ///
    /// # Errors
    /// `flag_not_found`, `invalid_flag_value`, `invalid_body` (note).
    pub async fn check_override(
        &self,
        key: &str,
        value: &Value,
        note: &str,
    ) -> Result<(Value, String), ApiError> {
        definition(self, key)?;
        let value = self.flags.validate_value(key, value)?;
        check_plan(self, key, &value).await?;
        Ok((value, free_text(note, 500, "note")?))
    }

    /// Checks that the flag exists, before its override is cleared.
    ///
    /// # Errors
    /// `flag_not_found`.
    pub fn check_flag(&self, key: &str) -> Result<(), ApiError> {
        definition(self, key).map(drop)
    }

    /// Writes an override checked by [`Self::check_override`] in `work`, and returns the old
    /// value, for the audit entry in the same unit.
    ///
    /// # Errors
    /// Database errors.
    pub async fn set_override(
        work: &mut dyn manthan_db::UnitOfWork,
        key: &str,
        (value, note): &(Value, String),
        by: Option<uuid::Uuid>,
        now: manthan_protocol::time::UnixMillis,
    ) -> Result<Option<Value>, ApiError> {
        Ok(work.set_override(key, value, note, by, now).await?)
    }

    /// Makes committed changes live in the evaluator before the call returns.
    ///
    /// # Errors
    /// The flags cannot be read back.
    pub async fn refresh(&self) -> Result<(), ApiError> {
        Ok(self.flags.refresh().await?)
    }

    /// How a flag resolves, globally or for one user (`usr_…` or email).
    ///
    /// # Errors
    /// `flag_not_found`, or `not_found` for an unknown user.
    pub async fn explain(
        &self,
        key: &str,
        user: Option<&str>,
    ) -> Result<FlagExplanation, ApiError> {
        definition(self, key)?;
        let ctx = match user {
            None => EvalContext::default(),
            Some(who) => {
                let row = if let Ok(id) = who.parse::<UserId>() {
                    self.repos.users.get(id.uuid()).await?
                } else {
                    self.repos
                        .users
                        .get_by_email(&who.trim().to_lowercase())
                        .await?
                };
                let plan = self.repos.plans.get(row.plan_id).await?;
                EvalContext {
                    user_id: Some(UserId::from_uuid(row.id)),
                    role: Some(row.role),
                    plan: Some(plan.name),
                }
            }
        };
        Ok(self.flags.explain(key, &ctx)?)
    }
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
    ApiQuery(q): ApiQuery<FlagsQuery>,
) -> Result<Json<ListPage<FlagView>>, ApiError> {
    let prefix = q.prefix.unwrap_or_default();
    let data = store(&state).list(&prefix).await?;
    Ok(Json(ListPage::new(data, false, None)))
}

/// `GET /admin/flags/{key}`: with its rules.
///
/// # Errors
/// 404 `flag_not_found`.
pub async fn get(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<FlagView>, ApiError> {
    Ok(Json(view_of(&store(&state), &key, true).await?))
}

/// `PUT /admin/flags/{key}/override`.
///
/// # Errors
/// 404 `flag_not_found`; 400 `invalid_flag_value`.
pub async fn set_override(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(key): ApiPath<String>,
    ApiJson(req): ApiJson<SetOverrideRequest>,
) -> Result<Json<FlagView>, ApiError> {
    let note = req.note.as_deref().unwrap_or("");
    let by = Some(caller.principal.user.id);
    let checked = store(&state).check_override(&key, &req.value, note).await?;
    let mut work = begin(&state).await?;
    let old = FlagStore::set_override(&mut *work, &key, &checked, by, state.clock.now()).await?;
    let details = json!({"key": key, "old": old, "new": checked.0});
    let row = entry(
        &state,
        &caller,
        "flag.override.set",
        "flag",
        key.clone(),
        details,
    );
    work.audit(row).await?;
    work.commit().await?;
    store(&state).refresh().await?;
    Ok(Json(view_of(&store(&state), &key, false).await?))
}

/// `DELETE /admin/flags/{key}/override`.
///
/// # Errors
/// 404 `flag_not_found`.
pub async fn clear_override(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(key): ApiPath<String>,
) -> Result<Json<FlagView>, ApiError> {
    store(&state).check_flag(&key)?;
    let mut work = begin(&state).await?;
    let old = work.clear_override(&key).await?;
    let details = json!({"key": key, "old": old});
    let row = entry(
        &state,
        &caller,
        "flag.override.clear",
        "flag",
        key.clone(),
        details,
    );
    work.audit(row).await?;
    work.commit().await?;
    store(&state).refresh().await?;
    Ok(Json(view_of(&store(&state), &key, false).await?))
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
    ApiPath(key): ApiPath<String>,
    ApiQuery(q): ApiQuery<ExplainQuery>,
) -> Result<Json<FlagExplanation>, ApiError> {
    Ok(Json(store(&state).explain(&key, q.user.as_deref()).await?))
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
    ApiPath(key): ApiPath<String>,
    ApiJson(req): ApiJson<CreateRuleRequest>,
) -> Result<(StatusCode, Json<FlagRule>), ApiError> {
    definition(&store(&state), &key)?;
    let value = state
        .flags
        .validate_rule(&key, &req.condition, &req.value)?;
    check_plan(&store(&state), &key, &value).await?;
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
    let mut work = begin(&state).await?;
    let row = work.create_rule(new).await?;
    let view = rule_view(&row);
    let details = json!({"rule": view});
    let audit = entry(
        &state,
        &caller,
        "flag.rule.create",
        "flag",
        key.clone(),
        details,
    );
    work.audit(audit).await?;
    work.commit().await?;
    state.flags.refresh().await?;
    Ok((StatusCode::CREATED, Json(view)))
}

/// A DB rule of `key`: file rules are read-only, malformed ids are 404.
async fn db_rule(state: &AppState, key: &str, rule_id: &str) -> Result<FlagRuleRow, ApiError> {
    definition(&store(state), key)?;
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
    ApiPath((key, rule_id)): ApiPath<(String, String)>,
    ApiJson(req): ApiJson<RuleRequest>,
) -> Result<Json<FlagRule>, ApiError> {
    let old = db_rule(&state, &key, &rule_id).await?;
    let condition = req
        .condition
        .clone()
        .unwrap_or_else(|| old.condition.clone());
    let value = req.value.clone().unwrap_or_else(|| old.value.clone());
    let value = state.flags.validate_rule(&key, &condition, &value)?;
    check_plan(&store(&state), &key, &value).await?;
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
    let mut work = begin(&state).await?;
    let (before, after) = work
        .update_rule(old.id, patch, state.clock.now())
        .await
        .map_err(|e| match e {
            RepoError::NotFound => ApiError::new(ErrorCode::NotFound),
            other => other.into(),
        })?;
    let view = rule_view(&after);
    let details = json!({"rule_id": view.id, "old": rule_view(&before), "new": view});
    let audit = entry(
        &state,
        &caller,
        "flag.rule.update",
        "flag",
        key.clone(),
        details,
    );
    work.audit(audit).await?;
    work.commit().await?;
    state.flags.refresh().await?;
    Ok(Json(view))
}

/// `DELETE /admin/flags/{key}/rules/{rule_id}`.
///
/// # Errors
/// 409 `read_only_resource` for file rules; 404.
pub async fn delete_rule(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath((key, rule_id)): ApiPath<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let rule = db_rule(&state, &key, &rule_id).await?;
    let mut work = begin(&state).await?;
    let row = work.delete_rule(rule.id).await?;
    let details = json!({"rule": rule_view(&row)});
    let audit = entry(
        &state,
        &caller,
        "flag.rule.delete",
        "flag",
        key.clone(),
        details,
    );
    work.audit(audit).await?;
    work.commit().await?;
    state.flags.refresh().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /admin/flags/{key}/history`: audit entries for this flag.
///
/// # Errors
/// 404 `flag_not_found`; 400 for bad paging.
pub async fn history(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(key): ApiPath<String>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Result<Json<ListPage<AuditEntry>>, ApiError> {
    definition(&store(&state), &key)?;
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
