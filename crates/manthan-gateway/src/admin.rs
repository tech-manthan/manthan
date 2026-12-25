//! `/admin/*` (`docs/specs/api.md` § Admin API): users, keys, invites, waitlist, plans, usage,
//! audit and stats. Models and flags are in [`crate::admin_models`] and [`crate::admin_flags`].

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use http::request::Parts;
use manthan_auth::{api_key_view, invite_view, waitlist_view};
use manthan_db::{
    AuditQuery, InviteFilter, NewAuditRow, NewPlan, PlanPatch, PlanRow, RepoError, UnitOfWork,
    UsageGroupBy, UsageQuery, UsageStatus, UserFilter,
};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{
    ApiKeyId, ApiKeyKind, AuditId, AuditKind, InviteId, InviteKind, OrgId, OrgKind, PlanId,
    PublicId, TeamId, TeamKind, UsageEventId, UsageKind, UserId, UserKind, WaitlistId,
    WaitlistKind,
};
use manthan_protocol::manthan::admin::{
    AdminStats, AdminUser, AuditEntry, CreateUserRequest, EmailStatus, EmailTestRequest,
    EmailTestResult, ModelCounts, ModelState, UpdateUserRequest, UsageBucket, UsageEvent,
    UserCounts, WaitlistDecisionRequest, WaitlistEntry, WaitlistStatus,
};
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::me::{ApiKey, CreateInviteRequest, CreatedInvite, Invite, Plan};
use manthan_protocol::manthan::{Priority, Role, UserStatus};
use manthan_protocol::time::UnixMillis;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;
use crate::me::{Paging, acting, list};

/// A caller that passed `require_admin`.
pub struct Admin(pub Caller);

impl FromRequestParts<AppState> for Admin {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiError> {
        let caller = Caller::from_request_parts(parts, state).await?;
        caller.admin(state)?;
        Ok(Self(caller))
    }
}

const DAY_MS: i64 = 86_400_000;

fn midnight(now: UnixMillis) -> UnixMillis {
    UnixMillis(now.0 - now.0.rem_euclid(DAY_MS))
}

fn parse_id<K: manthan_protocol::ids::IdKind>(text: &str) -> Result<uuid::Uuid, ApiError> {
    text.parse::<PublicId<K>>()
        .map(|id| id.uuid())
        .map_err(|_| ApiError::new(ErrorCode::NotFound))
}

/// `?q=&role=&status=&plan=&include_deleted=`.
#[derive(Debug, Deserialize)]
pub struct UserQuery {
    q: Option<String>,
    role: Option<Role>,
    status: Option<UserStatus>,
    plan: Option<String>,
    #[serde(default)]
    include_deleted: bool,
    limit: Option<u32>,
    after: Option<String>,
}

/// `GET /admin/users`.
///
/// # Errors
/// 400 for bad paging.
pub async fn users(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(q): ApiQuery<UserQuery>,
) -> Result<Json<ListPage<AdminUser>>, ApiError> {
    let page = Paging {
        limit: q.limit,
        after: q.after.clone(),
    }
    .request::<UserKind>()?;
    let plan_id = match &q.plan {
        Some(name) => Some(state.repos.plans.get_by_name(name).await?.id),
        None => None,
    };
    let filter = UserFilter {
        q: q.q.clone(),
        role: q.role,
        status: q.status,
        plan_id,
        include_deleted: q.include_deleted,
    };
    let rows = state.repos.users.list(filter, page).await?;
    let mut data = Vec::with_capacity(rows.items.len());
    for row in &rows.items {
        data.push(
            state
                .accounts
                .admin_user_view(UserId::from_uuid(row.id))
                .await?,
        );
    }
    let last = rows
        .items
        .last()
        .map(|r| UserId::from_uuid(r.id).to_string());
    Ok(Json(ListPage::new(data, rows.has_more, last)))
}

/// `POST /admin/users`.
///
/// # Errors
/// 409 `email_taken` and the account errors.
pub async fn create_user(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(req): ApiJson<CreateUserRequest>,
) -> Result<(StatusCode, Json<AdminUser>), ApiError> {
    let user = state
        .accounts
        .create_user(&acting(&caller), req, &caller.meta)
        .await?;
    Ok((StatusCode::CREATED, Json(user)))
}

/// `GET /admin/users/{user_id}`.
///
/// # Errors
/// 404.
pub async fn user(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<AdminUser>, ApiError> {
    let id = UserId::from_uuid(parse_id::<UserKind>(&id)?);
    Ok(Json(state.accounts.admin_user_view(id).await?))
}

/// `PATCH /admin/users/{user_id}`.
///
/// # Errors
/// 422 `invalid_state_change` for the last admin or yourself.
pub async fn update_user(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(req): ApiJson<UpdateUserRequest>,
) -> Result<Json<AdminUser>, ApiError> {
    let id = UserId::from_uuid(parse_id::<UserKind>(&id)?);
    Ok(Json(
        state
            .accounts
            .update_user(&acting(&caller), id, req, &caller.meta)
            .await?,
    ))
}

/// `DELETE /admin/users/{user_id}`.
///
/// # Errors
/// 422 for yourself or the last admin.
pub async fn delete_user(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = UserId::from_uuid(parse_id::<UserKind>(&id)?);
    state
        .accounts
        .delete_user(&acting(&caller), id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/users/{user_id}/anonymise`: erasure. An active user is soft-deleted
/// first (sessions and keys revoked, audited `user.delete`), then personal data is removed;
/// usage and redemptions stay. Audited `user.anonymise`.
///
/// # Errors
/// 404; 422 `invalid_state_change` for yourself or the last active admin.
pub async fn anonymise_user(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let uuid = parse_id::<UserKind>(&id)?;
    let refused =
        |message: &str| ApiError::new(ErrorCode::InvalidStateChange).message(message.to_owned());
    if uuid == caller.principal.user.id {
        return Err(refused("You cannot erase your own account."));
    }
    let row = state.repos.users.get(uuid).await?;
    let user_id = UserId::from_uuid(uuid);
    if row.deleted_at.is_none() {
        state
            .accounts
            .delete_user(&acting(&caller), user_id, &caller.meta)
            .await?;
    }
    // The soft delete above is the accounts service's own write with its own entry; the
    // erasure and its entry are one unit.
    let mut work = begin(&state).await?;
    match work.anonymise_user(uuid, state.clock.now()).await {
        Err(RepoError::Conflict("last_admin")) => {
            return Err(refused("The last active admin cannot be erased."));
        }
        other => other?,
    }
    let target = user_id.to_string();
    work.audit(entry(
        &state,
        &caller,
        "user.anonymise",
        "user",
        target,
        json!({}),
    ))
    .await?;
    work.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /admin/users/{user_id}/revoke-sessions`.
///
/// # Errors
/// 404.
pub async fn revoke_sessions(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Value>, ApiError> {
    let id = UserId::from_uuid(parse_id::<UserKind>(&id)?);
    let revoked = state
        .accounts
        .revoke_sessions(&acting(&caller), id, &caller.meta)
        .await?;
    Ok(Json(json!({"revoked": revoked})))
}

/// `POST /admin/users/{user_id}/password-reset`: 202.
///
/// # Errors
/// 404.
pub async fn password_reset(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let id = UserId::from_uuid(parse_id::<UserKind>(&id)?);
    state
        .accounts
        .send_password_reset(&acting(&caller), id, &caller.meta)
        .await?;
    Ok((StatusCode::ACCEPTED, Json(json!({}))))
}

/// `GET /admin/users/{user_id}/api-keys`.
///
/// # Errors
/// 404; 400 for bad paging.
pub async fn user_keys(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(id): ApiPath<String>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Result<Json<ListPage<ApiKey>>, ApiError> {
    let id = parse_id::<UserKind>(&id)?;
    let rows = state
        .repos
        .api_keys
        .list_for_user(id, paging.request::<ApiKeyKind>()?)
        .await?;
    Ok(Json(list(
        rows,
        |r| ApiKeyId::from_uuid(r.id).to_string(),
        api_key_view,
    )))
}

/// `DELETE /admin/api-keys/{key_id}`.
///
/// # Errors
/// 404.
pub async fn revoke_key(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = ApiKeyId::from_uuid(parse_id::<ApiKeyKind>(&id)?);
    state
        .accounts
        .revoke_api_key(&acting(&caller), None, id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `?status=&created_by=` and paging.
#[derive(Debug, Deserialize)]
pub struct InviteQuery {
    status: Option<manthan_protocol::manthan::me::InviteStatus>,
    created_by: Option<String>,
    limit: Option<u32>,
    after: Option<String>,
}

async fn plan_names(state: &AppState) -> Result<BTreeMap<uuid::Uuid, String>, RepoError> {
    Ok(state
        .repos
        .plans
        .list()
        .await?
        .into_iter()
        .map(|p| (p.id, p.name))
        .collect())
}

/// `GET /admin/invites`.
///
/// # Errors
/// 400 for bad paging.
pub async fn invites(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(q): ApiQuery<InviteQuery>,
) -> Result<Json<ListPage<Invite>>, ApiError> {
    let page = Paging {
        limit: q.limit,
        after: q.after.clone(),
    }
    .request::<InviteKind>()?;
    let created_by = match &q.created_by {
        Some(id) => Some(
            parse_id::<UserKind>(id)
                .map_err(|_| ApiError::new(ErrorCode::InvalidBody).param("created_by"))?,
        ),
        None => None,
    };
    let now = state.clock.now();
    let rows = state
        .repos
        .invites
        .list(
            InviteFilter {
                status: q.status,
                created_by,
                now,
            },
            page,
        )
        .await?;
    let plans = plan_names(&state).await?;
    Ok(Json(list(
        rows,
        |r| InviteId::from_uuid(r.id).to_string(),
        |r| invite_view(r, plans.get(&r.plan_id).map_or("", String::as_str), now),
    )))
}

/// `POST /admin/invites`.
///
/// # Errors
/// 400 `invalid_body` (admin invites need an email and one use), 403 `invites_disabled`.
pub async fn create_invite(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(req): ApiJson<CreateInviteRequest>,
) -> Result<(StatusCode, Json<CreatedInvite>), ApiError> {
    let created = state
        .accounts
        .create_invite(&acting(&caller), req, &caller.meta)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `GET /admin/invites/{invite_id}`: with its redemptions.
///
/// # Errors
/// 404.
pub async fn invite(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Value>, ApiError> {
    let id = parse_id::<InviteKind>(&id)?;
    let row = state.repos.invites.get(id).await?;
    let plans = plan_names(&state).await?;
    let view = invite_view(
        &row,
        plans.get(&row.plan_id).map_or("", String::as_str),
        state.clock.now(),
    );
    let redemptions: Vec<Value> = state
        .repos
        .invites
        .redemptions(id)
        .await?
        .iter()
        .map(|r| json!({"user_id": UserId::from_uuid(r.user_id), "redeemed_at": r.redeemed_at.as_secs()}))
        .collect();
    let mut value = serde_json::to_value(view).map_err(ApiError::internal)?;
    value["redemptions"] = Value::Array(redemptions);
    Ok(Json(value))
}

/// `DELETE /admin/invites/{invite_id}`.
///
/// # Errors
/// 404.
pub async fn revoke_invite(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = InviteId::from_uuid(parse_id::<InviteKind>(&id)?);
    state
        .accounts
        .revoke_invite(&acting(&caller), None, id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `?status=` (default `pending`) and paging.
#[derive(Debug, Deserialize)]
pub struct WaitlistQuery {
    status: Option<WaitlistStatus>,
    limit: Option<u32>,
    after: Option<String>,
}

/// `GET /admin/waitlist`.
///
/// # Errors
/// 400 for bad paging.
pub async fn waitlist(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(q): ApiQuery<WaitlistQuery>,
) -> Result<Json<ListPage<WaitlistEntry>>, ApiError> {
    let page = Paging {
        limit: q.limit,
        after: q.after.clone(),
    }
    .request::<WaitlistKind>()?;
    let status = Some(q.status.unwrap_or(WaitlistStatus::Pending));
    let rows = state.repos.waitlist.list(status, page).await?;
    Ok(Json(list(
        rows,
        |r| WaitlistId::from_uuid(r.id).to_string(),
        waitlist_view,
    )))
}

/// `POST /admin/waitlist/{wl_id}/approve`.
///
/// # Errors
/// 409 `already_decided`.
pub async fn approve(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(req): ApiJson<WaitlistDecisionRequest>,
) -> Result<Json<WaitlistEntry>, ApiError> {
    let id = WaitlistId::from_uuid(parse_id::<WaitlistKind>(&id)?);
    Ok(Json(
        state
            .accounts
            .approve_waitlist(&acting(&caller), id, req, &caller.meta)
            .await?,
    ))
}

/// `POST /admin/waitlist/{wl_id}/deny`.
///
/// # Errors
/// 409 `already_decided`.
pub async fn deny(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(req): ApiJson<WaitlistDecisionRequest>,
) -> Result<Json<WaitlistEntry>, ApiError> {
    let id = WaitlistId::from_uuid(parse_id::<WaitlistKind>(&id)?);
    Ok(Json(
        state
            .accounts
            .deny_waitlist(&acting(&caller), id, req, &caller.meta)
            .await?,
    ))
}

fn plan_view(row: &PlanRow, users: Option<u64>) -> Plan {
    Plan {
        id: PlanId::from_uuid(row.id),
        name: row.name.clone(),
        display_name: row.display_name.clone(),
        rpm: row.rpm,
        tokens_per_day: row.tokens_per_day,
        concurrent_streams: row.concurrent_streams,
        max_context: row.max_context,
        max_output_tokens: row.max_output_tokens,
        allowed_models: row.allowed_models.clone(),
        priority_max: row.priority_max,
        tokens_per_month: row.tokens_per_month,
        description: Some(row.description.clone()),
        builtin: Some(row.builtin),
        users_count: users,
        created_at: Some(row.created_at.as_secs()),
        updated_at: Some(row.updated_at.as_secs()),
    }
}

/// `GET /admin/plans`.
///
/// # Errors
/// 500 on database errors.
pub async fn plans(
    State(state): State<AppState>,
    _: Admin,
) -> Result<Json<ListPage<Plan>>, ApiError> {
    let mut data = Vec::new();
    for row in state.repos.plans.list().await? {
        let users = state.repos.plans.count_users(row.id).await?;
        data.push(plan_view(&row, Some(users)));
    }
    Ok(Json(ListPage::new(data, false, None)))
}

/// Body of `POST /admin/plans`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreatePlanRequest {
    name: String,
    display_name: String,
    #[serde(default)]
    description: String,
    rpm: u32,
    tokens_per_day: u64,
    concurrent_streams: u32,
    max_context: u32,
    max_output_tokens: u32,
    #[serde(default = "all_models")]
    allowed_models: Vec<String>,
    #[serde(default = "interactive")]
    priority_max: Priority,
    /// 0 = no monthly cap.
    #[serde(default)]
    tokens_per_month: u64,
}

fn all_models() -> Vec<String> {
    vec!["*".to_owned()]
}

const fn interactive() -> Priority {
    Priority::Interactive
}

/// Free text: trimmed, no control or bidi characters, at most `max` chars.
pub(crate) fn free_text(value: &str, max: usize, param: &str) -> Result<String, ApiError> {
    let value = value.trim();
    let bidi = |c: char| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    if value.chars().count() > max || value.chars().any(|c| c.is_control() || bidi(c)) {
        return Err(ApiError::new(ErrorCode::InvalidBody).param(param));
    }
    Ok(value.to_owned())
}

fn conflict(error: RepoError) -> ApiError {
    match error {
        RepoError::Conflict("in_use") => ApiError::new(ErrorCode::PlanInUse),
        RepoError::Conflict("builtin") => ApiError::new(ErrorCode::PlanBuiltin),
        RepoError::Conflict(_) => ApiError::new(ErrorCode::AlreadyExists),
        other => other.into(),
    }
}

/// The audit event of an admin action over HTTP.
fn event(
    caller: &Caller,
    action: &'static str,
    kind: &'static str,
    id: String,
    details: Value,
) -> manthan_telemetry::AuditEvent {
    manthan_telemetry::AuditEvent {
        actor: caller.principal.actor(),
        action,
        target_kind: kind,
        target_id: id,
        outcome: manthan_db::Outcome::Success,
        ip: caller.meta.ip,
        user_agent: Some(caller.meta.user_agent.clone()),
        request_id: Some(caller.meta.request_id),
        details,
    }
}

/// A unit of work for admin writes and their audit rows: validate first, then
/// begin, write, add [`entry`] and commit. A failure before the commit changes nothing.
///
/// # Errors
/// The database cannot start a transaction.
pub(crate) async fn begin(state: &AppState) -> Result<Box<dyn UnitOfWork>, ApiError> {
    Ok(state.repos.atomic.begin().await?)
}

/// The audit row of an admin action, for [`UnitOfWork::audit`].
pub(crate) fn entry(
    state: &AppState,
    caller: &Caller,
    action: &'static str,
    kind: &'static str,
    id: String,
    details: Value,
) -> NewAuditRow {
    let event = event(caller, action, kind, id, details);
    state.audit.row(event, state.clock.now())
}

/// The audit entry of an action whose effect is not a write of the repositories, so it cannot
/// share a transaction with it: model load and unload (the model manager acts),
/// and catalog downloads and their cancellation (the catalog's job runner writes the job).
/// The action comes first and the entry after it. Once the action is done, failing the
/// request would make the client repeat it: retry the entry once, then keep it in the error
/// log with everything it would have said (L10).
pub(crate) async fn audit(
    state: &AppState,
    caller: &Caller,
    action: &'static str,
    kind: &'static str,
    id: String,
    details: Value,
) -> Result<(), ApiError> {
    let event = event(caller, action, kind, id, details);
    let retry = event.clone();
    let (actor, details) = (event.actor.clone(), event.details.clone());
    if let Err(first) = state.audit.record(event).await {
        tracing::warn!(error = %first, action, "audit write failed; retrying");
        let lost = (retry.action, retry.target_kind, retry.target_id.clone());
        if let Err(error) = state.audit.record(retry).await {
            tracing::error!(
                %error,
                action = lost.0,
                target_kind = lost.1,
                target_id = %lost.2,
                actor = ?actor,
                details = %details,
                "audit entry lost"
            );
        }
    }
    Ok(())
}

/// `POST /admin/plans`.
///
/// # Errors
/// 409 `already_exists`; 400 `invalid_body`.
pub async fn create_plan(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(req): ApiJson<CreatePlanRequest>,
) -> Result<(StatusCode, Json<Plan>), ApiError> {
    if req.name.is_empty()
        || !req
            .name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(ApiError::new(ErrorCode::InvalidBody).param("name"));
    }
    let new = NewPlan {
        tokens_per_month: req.tokens_per_month,
        id: uuid::Uuid::now_v7(),
        name: req.name,
        display_name: free_text(&req.display_name, 100, "display_name")?,
        description: free_text(&req.description, 500, "description")?,
        rpm: req.rpm,
        tokens_per_day: req.tokens_per_day,
        concurrent_streams: req.concurrent_streams,
        max_context: req.max_context,
        max_output_tokens: req.max_output_tokens,
        allowed_models: req.allowed_models,
        priority_max: req.priority_max,
        created_at: state.clock.now(),
    };
    let mut work = begin(&state).await?;
    let row = work.create_plan(new).await.map_err(conflict)?;
    let id = PlanId::from_uuid(row.id).to_string();
    let details = json!({"name": row.name});
    work.audit(entry(&state, &caller, "plan.create", "plan", id, details))
        .await?;
    work.commit().await?;
    Ok((StatusCode::CREATED, Json(plan_view(&row, Some(0)))))
}

/// `GET /admin/plans/{plan_id}`.
///
/// # Errors
/// 404.
pub async fn plan(
    State(state): State<AppState>,
    _: Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Plan>, ApiError> {
    let id = parse_id::<manthan_protocol::ids::PlanKind>(&id)?;
    let row = state.repos.plans.get(id).await?;
    let users = state.repos.plans.count_users(id).await?;
    Ok(Json(plan_view(&row, Some(users))))
}

/// Body of `PATCH /admin/plans/{plan_id}`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatePlanRequest {
    display_name: Option<String>,
    description: Option<String>,
    rpm: Option<u32>,
    tokens_per_day: Option<u64>,
    concurrent_streams: Option<u32>,
    max_context: Option<u32>,
    max_output_tokens: Option<u32>,
    allowed_models: Option<Vec<String>>,
    priority_max: Option<Priority>,
    tokens_per_month: Option<u64>,
}

/// `PATCH /admin/plans/{plan_id}`.
///
/// # Errors
/// 404; 400 `invalid_body`.
pub async fn update_plan(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
    ApiJson(req): ApiJson<UpdatePlanRequest>,
) -> Result<Json<Plan>, ApiError> {
    let id = parse_id::<manthan_protocol::ids::PlanKind>(&id)?;
    let old = state.repos.plans.get(id).await?;
    let patch = PlanPatch {
        tokens_per_month: req.tokens_per_month,
        display_name: req
            .display_name
            .as_deref()
            .map(|t| free_text(t, 100, "display_name"))
            .transpose()?,
        description: req
            .description
            .as_deref()
            .map(|t| free_text(t, 500, "description"))
            .transpose()?,
        rpm: req.rpm,
        tokens_per_day: req.tokens_per_day,
        concurrent_streams: req.concurrent_streams,
        max_context: req.max_context,
        max_output_tokens: req.max_output_tokens,
        allowed_models: req.allowed_models,
        priority_max: req.priority_max,
    };
    let mut work = begin(&state).await?;
    let row = work
        .update_plan(id, patch, state.clock.now())
        .await
        .map_err(conflict)?;
    let details = json!({"old": plan_view(&old, None), "new": plan_view(&row, None)});
    let target = PlanId::from_uuid(id).to_string();
    work.audit(entry(
        &state,
        &caller,
        "plan.update",
        "plan",
        target,
        details,
    ))
    .await?;
    work.commit().await?;
    let users = state.repos.plans.count_users(id).await?;
    Ok(Json(plan_view(&row, Some(users))))
}

/// `DELETE /admin/plans/{plan_id}`.
///
/// # Errors
/// 409 `plan_in_use`, `plan_builtin`.
pub async fn delete_plan(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiPath(id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = parse_id::<manthan_protocol::ids::PlanKind>(&id)?;
    let mut work = begin(&state).await?;
    work.delete_plan(id, state.clock.now())
        .await
        .map_err(conflict)?;
    let target = PlanId::from_uuid(id).to_string();
    work.audit(entry(
        &state,
        &caller,
        "plan.delete",
        "plan",
        target,
        json!({}),
    ))
    .await?;
    work.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Query of `/admin/usage` and `/admin/usage/events`.
#[derive(Debug, Deserialize)]
pub struct UsageParams {
    from: Option<i64>,
    to: Option<i64>,
    group_by: Option<String>,
    user: Option<String>,
    model: Option<String>,
    status: Option<String>,
    org: Option<String>,
    team: Option<String>,
    limit: Option<u32>,
    after: Option<String>,
}

fn usage_query(state: &AppState, p: &UsageParams) -> Result<UsageQuery, ApiError> {
    let now = state.clock.now();
    // Seconds in, milliseconds out, never overflowing; negative times are not times (L8).
    let millis = |s: i64, param: &str| {
        s.checked_mul(1000)
            .filter(|ms| *ms >= 0)
            .map(UnixMillis)
            .ok_or_else(|| ApiError::new(ErrorCode::InvalidBody).param(param))
    };
    let to = p.to.map_or(Ok(now), |s| millis(s, "to"))?;
    let from = match p.from {
        Some(s) => millis(s, "from")?,
        None => UnixMillis(to.0.saturating_sub(7 * DAY_MS).max(0)),
    };
    let span = to.0.checked_sub(from.0);
    if span.is_none_or(|span| !(0..=366 * DAY_MS).contains(&span)) {
        return Err(ApiError::new(ErrorCode::InvalidBody).param("from"));
    }
    let group_by = match p.group_by.as_deref().unwrap_or("day") {
        "day" => UsageGroupBy::Day,
        "user" => UsageGroupBy::User,
        "model" => UsageGroupBy::Model,
        "api_key" => UsageGroupBy::ApiKey,
        "org" => UsageGroupBy::Org,
        "team" => UsageGroupBy::Team,
        _ => return Err(ApiError::new(ErrorCode::InvalidBody).param("group_by")),
    };
    let user_id = p
        .user
        .as_deref()
        .map(|u| {
            parse_id::<UserKind>(u).map_err(|_| ApiError::new(ErrorCode::InvalidBody).param("user"))
        })
        .transpose()?;
    let status = match p.status.as_deref() {
        None => None,
        Some("ok") => Some(UsageStatus::Ok),
        Some("error") => Some(UsageStatus::Error),
        Some("cancelled") => Some(UsageStatus::Cancelled),
        Some("rejected") => Some(UsageStatus::Rejected),
        Some(_) => return Err(ApiError::new(ErrorCode::InvalidBody).param("status")),
    };
    let org_id = p
        .org
        .as_deref()
        .map(|o| {
            parse_id::<OrgKind>(o).map_err(|_| ApiError::new(ErrorCode::InvalidBody).param("org"))
        })
        .transpose()?;
    let team_id = p
        .team
        .as_deref()
        .map(|t| {
            parse_id::<TeamKind>(t).map_err(|_| ApiError::new(ErrorCode::InvalidBody).param("team"))
        })
        .transpose()?;
    Ok(UsageQuery {
        org_id,
        team_id,
        from,
        to,
        group_by,
        user_id,
        model_name: p.model.clone(),
        status,
    })
}

/// `GET /admin/usage`.
///
/// # Errors
/// 400 for a bad range or grouping.
pub async fn usage(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(p): ApiQuery<UsageParams>,
) -> Result<Json<ListPage<UsageBucket>>, ApiError> {
    let q = usage_query(&state, &p)?;
    let group_by = q.group_by;
    let mut data = state.repos.usage.aggregate(q).await?;
    // Buckets of row ids become public ids.
    for bucket in &mut data {
        if let Ok(uuid) = bucket.bucket.parse::<uuid::Uuid>() {
            bucket.bucket = match group_by {
                UsageGroupBy::User => UserId::from_uuid(uuid).to_string(),
                UsageGroupBy::ApiKey => ApiKeyId::from_uuid(uuid).to_string(),
                UsageGroupBy::Org => OrgId::from_uuid(uuid).to_string(),
                UsageGroupBy::Team => TeamId::from_uuid(uuid).to_string(),
                UsageGroupBy::Day | UsageGroupBy::Model => bucket.bucket.clone(),
            };
        }
    }
    Ok(Json(ListPage::new(data, false, None)))
}

/// `GET /admin/usage/events`.
///
/// # Errors
/// 400 for bad filters or paging.
pub async fn usage_events(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(p): ApiQuery<UsageParams>,
) -> Result<Json<ListPage<UsageEvent>>, ApiError> {
    let q = usage_query(&state, &p)?;
    let page = Paging {
        limit: p.limit,
        after: p.after.clone(),
    }
    .request::<UsageKind>()?;
    let rows = state.repos.usage.events(q, page).await?;
    Ok(Json(list(
        rows,
        |r| UsageEventId::from_uuid(r.id).to_string(),
        |r| UsageEvent {
            id: UsageEventId::from_uuid(r.id),
            request_id: r.request_id.to_string(),
            user_id: UserId::from_uuid(r.user_id),
            api_key_id: r.api_key_id.map(ApiKeyId::from_uuid),
            model: r.model_name.clone(),
            requested_model: r.requested_model.clone(),
            endpoint: r.endpoint.as_str().to_owned(),
            stream: r.stream,
            priority: r.priority,
            status: r.status.as_str().to_owned(),
            error_code: r.error_code.map(|c| c.as_str().to_owned()),
            prompt_tokens: r.prompt_tokens.into(),
            completion_tokens: r.completion_tokens.into(),
            cached_tokens: r.cached_tokens.into(),
            queue_ms: r.queue_ms.into(),
            ttft_ms: r.ttft_ms.map(u64::from),
            duration_ms: r.duration_ms.into(),
            created_at: r.created_at.as_secs(),
        },
    )))
}

/// Query of `/admin/audit`.
#[derive(Debug, Deserialize)]
pub struct AuditParams {
    actor: Option<String>,
    action: Option<String>,
    target_kind: Option<String>,
    target_id: Option<String>,
    from: Option<i64>,
    to: Option<i64>,
    limit: Option<u32>,
    after: Option<String>,
}

pub(crate) fn audit_entry(r: &manthan_db::AuditRow) -> AuditEntry {
    AuditEntry {
        id: AuditId::from_uuid(r.id),
        occurred_at: r.occurred_at.as_secs(),
        actor_kind: r.actor.kind().to_owned(),
        actor_user_id: r.actor.user_id().map(UserId::from_uuid),
        actor_api_key_id: match r.actor {
            manthan_db::Actor::ApiKey { api_key_id, .. } => Some(ApiKeyId::from_uuid(api_key_id)),
            _ => None,
        },
        action: r.action.clone(),
        target_kind: r.target_kind.clone(),
        target_id: r.target_id.clone(),
        outcome: r.outcome.as_str().to_owned(),
        ip: r.ip.clone(),
        user_agent: r.user_agent.clone(),
        request_id: r.request_id.clone(),
        details: r.details.clone(),
    }
}

/// `GET /admin/audit`.
///
/// # Errors
/// 400 for bad filters or paging.
pub async fn audit_log(
    State(state): State<AppState>,
    _: Admin,
    ApiQuery(p): ApiQuery<AuditParams>,
) -> Result<Json<ListPage<AuditEntry>>, ApiError> {
    let page = Paging {
        limit: p.limit,
        after: p.after.clone(),
    }
    .request::<AuditKind>()?;
    let actor_user_id = p
        .actor
        .as_deref()
        .map(|a| {
            parse_id::<UserKind>(a)
                .map_err(|_| ApiError::new(ErrorCode::InvalidBody).param("actor"))
        })
        .transpose()?;
    let q = AuditQuery {
        actor_user_id,
        action_prefix: p.action.clone(),
        target_kind: p.target_kind.clone(),
        target_id: p.target_id.clone(),
        from: p.from.map(|s| UnixMillis(s.saturating_mul(1000))),
        to: p.to.map(|s| UnixMillis(s.saturating_mul(1000))),
    };
    let rows = state.repos.audit.list(q, page).await?;
    Ok(Json(list(
        rows,
        |r| AuditId::from_uuid(r.id).to_string(),
        audit_entry,
    )))
}

/// `GET /admin/stats`: the dashboard numbers, with per-check readiness detail.
///
/// # Errors
/// 500 on database errors.
pub async fn stats(State(state): State<AppState>, _: Admin) -> Result<Json<AdminStats>, ApiError> {
    let models = state.repos.models.list(false).await?;
    let (mut ready, mut loading, mut active, mut queued) = (0, 0, 0, 0);
    for model in &models {
        match state.models.state(&model.name).map(|r| r.state) {
            Some(ModelState::Ready) => ready += 1,
            Some(ModelState::Loading) => loading += 1,
            _ => {}
        }
        let q = state.router.queue_stats(&model.name);
        active += q.active;
        queued += q.queued;
    }
    let since = midnight(state.clock.now());
    let (requests_today, tokens_today) = state.repos.usage.totals_since(since).await?;
    let (total, active_today) = state.repos.users.counts(since).await?;
    let mut checks = BTreeMap::new();
    let db = state.repos.health.ping().await.is_ok();
    checks.insert(
        "database".to_owned(),
        if db { "ok" } else { "failing" }.to_owned(),
    );
    let models_ok = crate::health::models_ready(&state).await;
    checks.insert(
        "models".to_owned(),
        if models_ok { "ok" } else { "failing" }.to_owned(),
    );
    let uptime = (state.clock.now().0 - state.started_at.0).max(0) / 1000;
    Ok(Json(AdminStats {
        models: ModelCounts {
            ready,
            loading,
            total: u32::try_from(models.len()).unwrap_or(u32::MAX),
        },
        active_streams: active,
        queued,
        tokens_today,
        requests_today,
        users: UserCounts {
            total,
            active_today,
        },
        checks,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        uptime_s: u64::try_from(uptime).unwrap_or(0),
    }))
}

/// `GET /admin/email/status`: the mailer in use and how delivery went; never the password.
///
/// # Errors
/// Only the admin checks.
pub async fn email_status(
    State(state): State<AppState>,
    Admin(caller): Admin,
) -> Result<Json<EmailStatus>, ApiError> {
    Ok(Json(state.accounts.email_status(&acting(&caller)).await?))
}

/// `POST /admin/email/test`: one test mail now; 200 whether or not the mail server took it.
///
/// # Errors
/// 400 `invalid_email`; 429 `too_many_attempts` (flag `email.test.per_hour`).
pub async fn email_test(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(req): ApiJson<EmailTestRequest>,
) -> Result<Json<EmailTestResult>, ApiError> {
    let result = state
        .accounts
        .send_test_email(&acting(&caller), req, &caller.meta)
        .await?;
    Ok(Json(result))
}
