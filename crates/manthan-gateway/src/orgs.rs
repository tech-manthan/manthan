//! Organisations, members, teams, usage and SCIM tokens: `/v1/orgs*` and `/admin/orgs`
//! (`docs/specs/server-v1.md` § Organisations and tenancy, ADR-0020), and the organisation a model
//! request acts in ([`scope`]).
//!
//! Who may do what is `manthan_auth::org_authz`; handlers ask it and never compare roles. A caller
//! who is not a member of the org in the path gets 404, whatever the org's id, so ids cannot be
//! probed; a member whose role is too low gets 403 `org_role_required`. Server admins act inside
//! `/v1/orgs*` only with the role of their own membership; `/admin/orgs` is theirs.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use http::HeaderMap;
use manthan_auth::org_authz::{OrgAction, may_assign, org_allows};
use manthan_auth::{AuthMethod, Principal, UserAuth};
use manthan_db::{
    MembershipRow, MembershipSource as DbSource, NewMembership, NewOrganization, NewScimToken,
    NewTeam, OrgRole as DbRole, OrganizationPatch, OrganizationRow, PlanLimits, RepoError,
    ScimTokenRow, TeamMemberRow, TeamMembershipSource, TeamPatch, TeamRow, UsageGroupBy,
    UsageQuery,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{
    OrgId, OrgKind, PlanId, PublicId, ScimTokenId, ScimTokenKind, TeamId, TeamKind, UserId,
    UserKind,
};
use manthan_protocol::manthan::TokenTotals;
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::orgs::{
    AddOrgMember, AddTeamMember, CreateOrganization, CreateScimToken, CreateTeam, CreatedScimToken,
    MembershipSource, OrgMember, OrgRole, OrgUsage, Organization, ScimToken, Team, TeamMember,
    TeamUsage, UpdateOrgMember, UpdateOrganization, UpdateTeam,
};
use manthan_protocol::time::UnixMillis;
use manthan_router::{OrgBudget, QuotaSubject};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Digest as _;

use crate::AppState;
use crate::admin::{Admin, free_text};
use crate::authz::{Caller, header_text};
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;
use crate::me::Paging;

// --- conversions ---------------------------------------------------------------------------------

/// The wire role of a stored one.
#[must_use]
pub const fn wire_role(role: DbRole) -> OrgRole {
    match role {
        DbRole::Owner => OrgRole::Owner,
        DbRole::Admin => OrgRole::Admin,
        DbRole::Member => OrgRole::Member,
        DbRole::Viewer => OrgRole::Viewer,
    }
}

/// The stored role of a wire one.
#[must_use]
pub const fn db_role(role: OrgRole) -> DbRole {
    match role {
        OrgRole::Owner => DbRole::Owner,
        OrgRole::Admin => DbRole::Admin,
        OrgRole::Member => DbRole::Member,
        OrgRole::Viewer => DbRole::Viewer,
    }
}

const fn wire_source(source: DbSource) -> MembershipSource {
    match source {
        DbSource::Manual => MembershipSource::Manual,
        DbSource::Invite => MembershipSource::Invite,
        DbSource::Sso => MembershipSource::Sso,
        DbSource::Scim => MembershipSource::Scim,
    }
}

const fn team_source(source: TeamMembershipSource) -> MembershipSource {
    match source {
        TeamMembershipSource::Manual => MembershipSource::Manual,
        TeamMembershipSource::Sso => MembershipSource::Sso,
        TeamMembershipSource::Scim => MembershipSource::Scim,
    }
}

fn org_view(row: &OrganizationRow, role: Option<DbRole>, members: u64) -> Organization {
    Organization {
        id: OrgId::from_uuid(row.id),
        object: "organization".to_owned(),
        slug: row.slug.clone(),
        name: row.display_name.clone(),
        plan_id: row.plan_id.map(PlanId::from_uuid),
        require_mfa: row.require_mfa,
        budget_tokens_per_month: row.budget_tokens_per_month.unwrap_or(0),
        budget_alert_percent: row.budget_alert_percent,
        role: role.map(wire_role),
        members_count: members,
        created_at: row.created_at.as_secs(),
        updated_at: row.updated_at.as_secs(),
    }
}

async fn org_out(
    state: &AppState,
    row: &OrganizationRow,
    role: Option<DbRole>,
) -> Result<Organization, ApiError> {
    let members = state.repos.orgs.count_members(row.id).await?;
    Ok(org_view(row, role, members))
}

async fn team_out(state: &AppState, row: &TeamRow) -> Result<Team, ApiError> {
    let members = state.repos.orgs.team_members(row.org_id, row.id).await?;
    Ok(Team {
        id: TeamId::from_uuid(row.id),
        object: "team".to_owned(),
        org_id: OrgId::from_uuid(row.org_id),
        slug: row.slug.clone(),
        name: row.display_name.clone(),
        description: row.description.clone(),
        members_count: members.len() as u64,
        external_id: row.external_id.clone(),
        created_at: row.created_at.as_secs(),
    })
}

fn token_view(row: &ScimTokenRow) -> ScimToken {
    ScimToken {
        id: ScimTokenId::from_uuid(row.id),
        object: "scim_token".to_owned(),
        name: row.name.clone(),
        prefix: row.prefix.clone(),
        created_at: row.created_at.as_secs(),
        last_used_at: row.last_used_at.map(UnixMillis::as_secs),
    }
}

/// Email and display name of an account, empty for one that no longer resolves.
async fn person(state: &AppState, user_id: uuid::Uuid) -> Result<(String, String), ApiError> {
    match state.repos.users.get(user_id).await {
        Ok(u) => Ok((u.email, u.display_name)),
        Err(RepoError::NotFound) => Ok((String::new(), String::new())),
        Err(e) => Err(e.into()),
    }
}

// --- checks --------------------------------------------------------------------------------------

/// 403 `feature_disabled` unless `flag` is on for the caller.
fn on(state: &AppState, who: &EvalContext, flag: &'static str) -> Result<(), ApiError> {
    let value = state.flags.evaluate(flag, who).ok().map(|e| e.value);
    if value.and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::FeatureDisabled).param(flag))
    }
}

/// 403 `org_role_required` unless `role` allows `action`.
fn allow(role: DbRole, action: OrgAction) -> Result<(), ApiError> {
    if org_allows(role, action) {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::OrgRoleRequired))
    }
}

fn parse<K: manthan_protocol::ids::IdKind>(text: &str) -> Result<uuid::Uuid, ApiError> {
    text.parse::<PublicId<K>>()
        .map(|id| id.uuid())
        .map_err(|_| ApiError::new(ErrorCode::NotFound))
}

/// A JWT caller of the `/v1/orgs*` routes with `orgs.enabled` on.
fn org_caller(state: &AppState, caller: &Caller) -> Result<(), ApiError> {
    caller.jwt()?;
    on(state, &caller.who(), "orgs.enabled")
}

/// The live org and the caller's membership in it; 404 for anyone else.
async fn member_of(
    state: &AppState,
    caller: &Caller,
    org: &str,
) -> Result<(OrganizationRow, MembershipRow), ApiError> {
    org_caller(state, caller)?;
    let org_id = parse::<OrgKind>(org)?;
    let membership = state
        .repos
        .orgs
        .membership(org_id, caller.principal.user.id)
        .await?;
    let row = state.repos.orgs.get(org_id).await?;
    Ok((row, membership))
}

fn conflict(error: RepoError) -> ApiError {
    match error {
        RepoError::Conflict("last_owner") => ApiError::new(ErrorCode::LastOwner),
        RepoError::Conflict("not_a_member") => ApiError::new(ErrorCode::NotFound),
        RepoError::Conflict(what) => ApiError::new(ErrorCode::AlreadyExists).param(what),
        other => other.into(),
    }
}

/// `[a-z0-9-]`, `min`–`max` characters, not starting or ending with `-`.
fn slug(text: &str, min: usize, max: usize, param: &'static str) -> Result<String, ApiError> {
    let ok = (min..=max).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !text.starts_with('-')
        && !text.ends_with('-');
    if ok {
        Ok(text.to_owned())
    } else {
        Err(ApiError::new(ErrorCode::InvalidBody)
            .param(param)
            .message(format!(
                "`{param}` must be {min}–{max} lowercase letters, digits or dashes."
            )))
    }
}

fn name(text: &str, param: &'static str) -> Result<String, ApiError> {
    let value = free_text(text, 80, param)?;
    if value.is_empty() {
        return Err(ApiError::new(ErrorCode::InvalidBody).param(param));
    }
    Ok(value)
}

/// Writes one audit row of an org action. Durable: the caller waits for it.
pub(crate) async fn audit(
    state: &AppState,
    caller: &Caller,
    action: &'static str,
    kind: &'static str,
    id: String,
    details: Value,
) -> Result<(), ApiError> {
    let event = manthan_telemetry::AuditEvent {
        actor: caller.principal.actor(),
        action,
        target_kind: kind,
        target_id: id,
        outcome: manthan_db::Outcome::Success,
        ip: caller.meta.ip,
        user_agent: Some(caller.meta.user_agent.clone()),
        request_id: Some(caller.meta.request_id),
        details,
    };
    state.audit.record(event).await?;
    Ok(())
}

fn public_org(id: uuid::Uuid) -> String {
    OrgId::from_uuid(id).to_string()
}

// --- organisations -------------------------------------------------------------------------------

/// `GET /v1/orgs`: the caller's organisations with their role.
///
/// # Errors
/// 403 `feature_disabled`, `api_key_not_allowed`.
pub async fn list_mine(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ListPage<Organization>>, ApiError> {
    org_caller(&state, &caller)?;
    let mut data = Vec::new();
    for (row, role) in state
        .repos
        .orgs
        .list_for_user(caller.principal.user.id)
        .await?
    {
        data.push(org_out(&state, &row, Some(role)).await?);
    }
    Ok(Json(ListPage::new(data, false, None)))
}

/// Creates an org with `owner` as its first owner.
async fn create_org(
    state: &AppState,
    caller: &Caller,
    req: CreateOrganization,
    owner: uuid::Uuid,
) -> Result<Organization, ApiError> {
    let slug = slug(&req.slug, 2, 40, "slug")?;
    let display_name = name(&req.name, "name")?;
    let now = state.clock.now();
    let id = uuid::Uuid::now_v7();
    let new = NewOrganization {
        id,
        slug,
        display_name,
        plan_id: None,
        created_by: Some(caller.principal.user.id),
        created_at: now,
    };
    let membership = NewMembership {
        id: uuid::Uuid::now_v7(),
        org_id: id,
        user_id: owner,
        role: DbRole::Owner,
        source: DbSource::Manual,
        created_at: now,
    };
    let row = state
        .repos
        .orgs
        .create(new, membership)
        .await
        .map_err(conflict)?;
    let details = json!({"slug": row.slug, "owner": UserId::from_uuid(owner).to_string()});
    audit(state, caller, "org.create", "org", public_org(id), details).await?;
    let role = (owner == caller.principal.user.id).then_some(DbRole::Owner);
    org_out(state, &row, role).await
}

/// The account of `email`, else 404 with `param` = `param`.
async fn account(
    state: &AppState,
    email: &str,
    param: &'static str,
) -> Result<uuid::Uuid, ApiError> {
    let normalized = email.trim().to_ascii_lowercase();
    match state.repos.users.get_by_email(&normalized).await {
        Ok(u) => Ok(u.id),
        Err(RepoError::NotFound) => Err(ApiError::new(ErrorCode::NotFound)
            .param(param)
            .message("No account has this email address.")),
        Err(e) => Err(e.into()),
    }
}

/// `POST /v1/orgs`: the caller becomes the owner. Needs `orgs.self_create` unless the caller
/// is a server admin, and at most `orgs.max_owned` owned orgs.
///
/// # Errors
/// 403 `feature_disabled`; 409 `already_exists` for a taken slug; 400 `invalid_body`.
pub async fn create_mine(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<CreateOrganization>,
) -> Result<(StatusCode, Json<Organization>), ApiError> {
    org_caller(&state, &caller)?;
    let who = caller.who();
    let is_admin = caller.admin(&state).is_ok();
    if !is_admin {
        on(&state, &who, "orgs.self_create")?;
        if req.owner_email.is_some() {
            return Err(ApiError::new(ErrorCode::AdminRequired).param("owner_email"));
        }
        let owned = state
            .repos
            .orgs
            .list_for_user(caller.principal.user.id)
            .await?
            .iter()
            .filter(|(_, role)| *role == DbRole::Owner)
            .count();
        let max = state.flags.orgs_max_owned(&who);
        if owned >= usize::try_from(max).unwrap_or(usize::MAX) {
            return Err(ApiError::new(ErrorCode::FeatureDisabled)
                .param("orgs.max_owned")
                .message(format!("You may own at most {max} organisations.")));
        }
    }
    let owner = match req.owner_email.as_deref() {
        Some(email) => account(&state, email, "owner_email").await?,
        None => caller.principal.user.id,
    };
    let org = create_org(&state, &caller, req, owner).await?;
    Ok((StatusCode::CREATED, Json(org)))
}

/// `GET /v1/orgs/{org_id}`: any member.
///
/// # Errors
/// 404 unless a member.
pub async fn get_org(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
) -> Result<Json<Organization>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::Read)?;
    Ok(Json(org_out(&state, &row, Some(me.role)).await?))
}

/// `PATCH /v1/orgs/{org_id}`: org admins; `plan_id` only server admins.
///
/// # Errors
/// 404; 403 `org_role_required`, `admin_required`; 409 `already_exists`.
pub async fn update_org(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
    ApiJson(req): ApiJson<UpdateOrganization>,
) -> Result<Json<Organization>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::Manage)?;
    let mut patch = OrganizationPatch {
        slug: req
            .slug
            .as_deref()
            .map(|s| slug(s, 2, 40, "slug"))
            .transpose()?,
        display_name: req.name.as_deref().map(|n| name(n, "name")).transpose()?,
        require_mfa: req.require_mfa,
        budget_tokens_per_month: req.budget_tokens_per_month.map(|b| (b > 0).then_some(b)),
        ..OrganizationPatch::default()
    };
    if let Some(percent) = req.budget_alert_percent {
        if !(1..=100).contains(&percent) {
            return Err(ApiError::new(ErrorCode::InvalidBody).param("budget_alert_percent"));
        }
        patch.budget_alert_percent = Some(percent);
    }
    if patch.budget_tokens_per_month.is_some() || patch.budget_alert_percent.is_some() {
        // A new budget or threshold may alert again this month.
        patch.budget_alerted_at = Some(None);
    }
    if let Some(plan) = req.plan_id {
        caller.admin(&state).map_err(|e| e.param("plan_id"))?;
        state
            .repos
            .plans
            .get(plan.uuid())
            .await
            .map_err(|e| match e {
                RepoError::NotFound => ApiError::new(ErrorCode::InvalidBody).param("plan_id"),
                other => other.into(),
            })?;
        patch.plan_id = Some(Some(plan.uuid()));
    }
    let now = state.clock.now();
    let changed = state
        .repos
        .orgs
        .update(row.id, patch, now)
        .await
        .map_err(conflict)?;
    let details = json!({
        "slug": [row.slug, changed.slug],
        "name": [row.display_name, changed.display_name],
        "plan_id": [row.plan_id.map(|p| PlanId::from_uuid(p).to_string()),
                    changed.plan_id.map(|p| PlanId::from_uuid(p).to_string())],
        "require_mfa": [row.require_mfa, changed.require_mfa],
        "budget_tokens_per_month": [row.budget_tokens_per_month, changed.budget_tokens_per_month],
        "budget_alert_percent": [row.budget_alert_percent, changed.budget_alert_percent],
    });
    audit(
        &state,
        &caller,
        "org.update",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(Json(org_out(&state, &changed, Some(me.role)).await?))
}

/// `DELETE /v1/orgs/{org_id}`: owners. Soft delete; keys and SCIM tokens stop at once.
///
/// # Errors
/// 404; 403 `org_role_required`.
pub async fn delete_org(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::Delete)?;
    state
        .repos
        .orgs
        .soft_delete(row.id, state.clock.now())
        .await?;
    let details = json!({"slug": row.slug});
    audit(
        &state,
        &caller,
        "org.delete",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /admin/orgs`: every organisation.
///
/// # Errors
/// 403 `admin_required`, `feature_disabled`.
pub async fn admin_list(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Result<Json<ListPage<Organization>>, ApiError> {
    on(&state, &caller.who(), "orgs.enabled")?;
    let page = state.repos.orgs.list(paging.request::<OrgKind>()?).await?;
    let mut data = Vec::new();
    for row in &page.items {
        data.push(org_out(&state, row, None).await?);
    }
    let last_id = page.items.last().map(|r| public_org(r.id));
    Ok(Json(ListPage::new(data, page.has_more, last_id)))
}

/// `POST /admin/orgs`: an organisation for someone else; `owner_email` is required.
///
/// # Errors
/// 400 without `owner_email`; 404 for an unknown account; 409 `already_exists`.
pub async fn admin_create(
    State(state): State<AppState>,
    Admin(caller): Admin,
    ApiJson(req): ApiJson<CreateOrganization>,
) -> Result<(StatusCode, Json<Organization>), ApiError> {
    on(&state, &caller.who(), "orgs.enabled")?;
    let Some(email) = req.owner_email.clone() else {
        return Err(ApiError::new(ErrorCode::InvalidBody).param("owner_email"));
    };
    let owner = account(&state, &email, "owner_email").await?;
    let org = create_org(&state, &caller, req, owner).await?;
    Ok((StatusCode::CREATED, Json(org)))
}

// --- members -------------------------------------------------------------------------------------

async fn member_out(state: &AppState, m: &MembershipRow) -> Result<OrgMember, ApiError> {
    let (email, display_name) = person(state, m.user_id).await?;
    Ok(OrgMember {
        user_id: UserId::from_uuid(m.user_id),
        object: "org_member".to_owned(),
        email,
        display_name,
        role: wire_role(m.role),
        source: wire_source(m.source),
        joined_at: m.created_at.as_secs(),
    })
}

/// `GET /v1/orgs/{org_id}/members`: any member.
///
/// # Errors
/// 404; 400 for bad paging.
pub async fn members(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Result<Json<ListPage<OrgMember>>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::Read)?;
    let page = state
        .repos
        .orgs
        .members(row.id, paging.request::<UserKind>()?)
        .await?;
    let mut data = Vec::new();
    for m in &page.items {
        data.push(member_out(&state, m).await?);
    }
    // Members are paged by membership, newest first; the cursor is opaque to clients.
    let last_id = page
        .items
        .last()
        .map(|m| UserId::from_uuid(m.id).to_string());
    Ok(Json(ListPage::new(data, page.has_more, last_id)))
}

/// `POST /v1/orgs/{org_id}/members`: an existing account by email; admins, owners for owners.
///
/// # Errors
/// 404 for an unknown account; 403 `org_role_required`; 409 `already_exists`.
pub async fn add_member(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
    ApiJson(req): ApiJson<AddOrgMember>,
) -> Result<(StatusCode, Json<OrgMember>), ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ManageMembers)?;
    let role = db_role(req.role.unwrap_or(OrgRole::Member));
    if !may_assign(me.role, None, role) {
        return Err(ApiError::new(ErrorCode::OrgRoleRequired).param("role"));
    }
    let user_id = account(&state, &req.email, "email").await?;
    let new = NewMembership {
        id: uuid::Uuid::now_v7(),
        org_id: row.id,
        user_id,
        role,
        source: DbSource::Manual,
        created_at: state.clock.now(),
    };
    let m = state.repos.orgs.add_member(new).await.map_err(conflict)?;
    let details = json!({"user": UserId::from_uuid(user_id).to_string(), "role": role.as_str()});
    audit(
        &state,
        &caller,
        "org.member.add",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(member_out(&state, &m).await?)))
}

/// `PATCH /v1/orgs/{org_id}/members/{user_id}`.
///
/// # Errors
/// 404; 403 `org_role_required`; 409 `last_owner`.
pub async fn update_member(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, user)): ApiPath<(String, String)>,
    ApiJson(req): ApiJson<UpdateOrgMember>,
) -> Result<Json<OrgMember>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ManageMembers)?;
    let user_id = parse::<UserKind>(&user)?;
    let current = state.repos.orgs.membership(row.id, user_id).await?;
    let role = db_role(req.role);
    if !may_assign(me.role, Some(current.role), role) {
        return Err(ApiError::new(ErrorCode::OrgRoleRequired).param("role"));
    }
    let now = state.clock.now();
    let m = state
        .repos
        .orgs
        .set_role(row.id, user_id, role, now)
        .await
        .map_err(conflict)?;
    let details = json!({
        "user": UserId::from_uuid(user_id).to_string(),
        "role": [current.role.as_str(), role.as_str()],
    });
    audit(
        &state,
        &caller,
        "org.member.role",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(Json(member_out(&state, &m).await?))
}

/// `DELETE /v1/orgs/{org_id}/members/{user_id}`: admins (owners for owners), or the member
/// themself (leaving). Everything the person made in the org stays with the org; their access
/// and their keys that act in the org end at once.
///
/// # Errors
/// 404; 403 `org_role_required`; 409 `last_owner`.
pub async fn remove_member(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, user)): ApiPath<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    let user_id = parse::<UserKind>(&user)?;
    let leaving = user_id == caller.principal.user.id;
    let current = state.repos.orgs.membership(row.id, user_id).await?;
    if !leaving {
        allow(me.role, OrgAction::ManageMembers)?;
        if !may_assign(me.role, Some(current.role), current.role) {
            return Err(ApiError::new(ErrorCode::OrgRoleRequired));
        }
    }
    let now = state.clock.now();
    state
        .repos
        .orgs
        .remove_member(row.id, user_id, now)
        .await
        .map_err(conflict)?;
    let action = if leaving {
        "org.member.leave"
    } else {
        "org.member.remove"
    };
    let details = json!({"user": UserId::from_uuid(user_id).to_string()});
    audit(&state, &caller, action, "org", public_org(row.id), details).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- teams ---------------------------------------------------------------------------------------

/// `GET /v1/orgs/{org_id}/teams`: any member.
///
/// # Errors
/// 404.
pub async fn teams(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
) -> Result<Json<ListPage<Team>>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::Read)?;
    let mut data = Vec::new();
    for t in state.repos.orgs.teams(row.id).await? {
        data.push(team_out(&state, &t).await?);
    }
    Ok(Json(ListPage::new(data, false, None)))
}

/// `POST /v1/orgs/{org_id}/teams`: admins.
///
/// # Errors
/// 404; 403 `org_role_required`; 409 `already_exists`.
pub async fn create_team(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
    ApiJson(req): ApiJson<CreateTeam>,
) -> Result<(StatusCode, Json<Team>), ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ManageMembers)?;
    let new = NewTeam {
        id: uuid::Uuid::now_v7(),
        org_id: row.id,
        slug: slug(&req.slug, 1, 40, "slug")?,
        display_name: name(&req.name, "name")?,
        description: free_text(req.description.as_deref().unwrap_or(""), 500, "description")?,
        external_id: None,
        created_at: state.clock.now(),
    };
    let team = state.repos.orgs.create_team(new).await.map_err(conflict)?;
    let details = json!({"team": TeamId::from_uuid(team.id).to_string(), "slug": team.slug});
    audit(
        &state,
        &caller,
        "org.team.create",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(team_out(&state, &team).await?)))
}

/// `PATCH /v1/orgs/{org_id}/teams/{team_id}`: admins.
///
/// # Errors
/// 404; 403 `org_role_required`; 409 `already_exists`.
pub async fn update_team(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, team)): ApiPath<(String, String)>,
    ApiJson(req): ApiJson<UpdateTeam>,
) -> Result<Json<Team>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ManageMembers)?;
    let team_id = parse::<TeamKind>(&team)?;
    let patch = TeamPatch {
        slug: req
            .slug
            .as_deref()
            .map(|s| slug(s, 1, 40, "slug"))
            .transpose()?,
        display_name: req.name.as_deref().map(|n| name(n, "name")).transpose()?,
        description: req
            .description
            .as_deref()
            .map(|d| free_text(d, 500, "description"))
            .transpose()?,
        external_id: None,
    };
    let now = state.clock.now();
    let t = state
        .repos
        .orgs
        .update_team(row.id, team_id, patch, now)
        .await
        .map_err(conflict)?;
    let details = json!({"team": TeamId::from_uuid(t.id).to_string()});
    audit(
        &state,
        &caller,
        "org.team.update",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(Json(team_out(&state, &t).await?))
}

/// `DELETE /v1/orgs/{org_id}/teams/{team_id}`: admins.
///
/// # Errors
/// 404; 403 `org_role_required`.
pub async fn delete_team(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, team)): ApiPath<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ManageMembers)?;
    let team_id = parse::<TeamKind>(&team)?;
    state
        .repos
        .orgs
        .delete_team(row.id, team_id, state.clock.now())
        .await?;
    let details = json!({"team": TeamId::from_uuid(team_id).to_string()});
    audit(
        &state,
        &caller,
        "org.team.delete",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/orgs/{org_id}/teams/{team_id}/members`: any member.
///
/// # Errors
/// 404.
pub async fn team_members(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, team)): ApiPath<(String, String)>,
) -> Result<Json<ListPage<TeamMember>>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::Read)?;
    let team_id = parse::<TeamKind>(&team)?;
    let mut data = Vec::new();
    for m in state.repos.orgs.team_members(row.id, team_id).await? {
        let (email, display_name) = person(&state, m.user_id).await?;
        data.push(TeamMember {
            user_id: UserId::from_uuid(m.user_id),
            object: "team_member".to_owned(),
            email,
            display_name,
            source: team_source(m.source),
            added_at: m.created_at.as_secs(),
        });
    }
    Ok(Json(ListPage::new(data, false, None)))
}

/// `POST /v1/orgs/{org_id}/teams/{team_id}/members`: admins; the person must be in the org.
///
/// # Errors
/// 404 (also for someone outside the org); 403 `org_role_required`.
pub async fn add_team_member(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, team)): ApiPath<(String, String)>,
    ApiJson(req): ApiJson<AddTeamMember>,
) -> Result<StatusCode, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ManageMembers)?;
    let team_id = parse::<TeamKind>(&team)?;
    let member = TeamMemberRow {
        team_id,
        org_id: row.id,
        user_id: req.user_id.uuid(),
        source: TeamMembershipSource::Manual,
        created_at: state.clock.now(),
    };
    state
        .repos
        .orgs
        .add_team_member(member)
        .await
        .map_err(conflict)?;
    let details = json!({
        "team": TeamId::from_uuid(team_id).to_string(),
        "user": req.user_id.to_string(),
    });
    audit(
        &state,
        &caller,
        "org.team.member.add",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /v1/orgs/{org_id}/teams/{team_id}/members/{user_id}`: admins.
///
/// # Errors
/// 404; 403 `org_role_required`.
pub async fn remove_team_member(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, team, user)): ApiPath<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ManageMembers)?;
    let team_id = parse::<TeamKind>(&team)?;
    let user_id = parse::<UserKind>(&user)?;
    state
        .repos
        .orgs
        .remove_team_member(row.id, team_id, user_id)
        .await?;
    let details = json!({
        "team": TeamId::from_uuid(team_id).to_string(),
        "user": UserId::from_uuid(user_id).to_string(),
    });
    audit(
        &state,
        &caller,
        "org.team.member.remove",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- usage ---------------------------------------------------------------------------------------

/// `?from=&to=` in Unix seconds.
#[derive(Debug, Default, Deserialize)]
pub struct Range {
    from: Option<i64>,
    to: Option<i64>,
}

/// `GET /v1/orgs/{org_id}/usage`: admins; default this UTC month, at most 366 days.
///
/// # Errors
/// 404; 403 `org_role_required`; 400 for a bad range.
pub async fn usage(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
    ApiQuery(range): ApiQuery<Range>,
) -> Result<Json<OrgUsage>, ApiError> {
    let (row, me) = member_of(&state, &caller, &org).await?;
    allow(me.role, OrgAction::ViewUsage)?;
    let (month_from, month_to) = manthan_router::quota::month_range(state.clock.now());
    let secs = |s: i64, param: &'static str| {
        s.checked_mul(1000)
            .filter(|ms| *ms >= 0)
            .map(UnixMillis)
            .ok_or_else(|| ApiError::new(ErrorCode::InvalidBody).param(param))
    };
    let from = range.from.map_or(Ok(month_from), |s| secs(s, "from"))?;
    let to = range.to.map_or(Ok(month_to), |s| secs(s, "to"))?;
    if to.0 < from.0 || to.0 - from.0 > 366 * 86_400_000 {
        return Err(ApiError::new(ErrorCode::InvalidBody).param("from"));
    }
    let q = UsageQuery {
        from,
        to,
        group_by: UsageGroupBy::Team,
        user_id: None,
        model_name: None,
        status: None,
        org_id: Some(row.id),
        team_id: None,
    };
    let mut totals = TokenTotals::default();
    let mut requests = 0;
    let mut by_team = Vec::new();
    for b in state.repos.usage.aggregate(q).await? {
        totals.prompt_tokens += b.prompt_tokens;
        totals.completion_tokens += b.completion_tokens;
        requests += b.requests;
        by_team.push(TeamUsage {
            team_id: b.bucket.parse::<uuid::Uuid>().ok().map(TeamId::from_uuid),
            totals: TokenTotals {
                prompt_tokens: b.prompt_tokens,
                completion_tokens: b.completion_tokens,
                total_tokens: b.prompt_tokens + b.completion_tokens,
            },
            requests: b.requests,
        });
    }
    totals.total_tokens = totals.prompt_tokens + totals.completion_tokens;
    Ok(Json(OrgUsage {
        object: "org_usage".to_owned(),
        org_id: OrgId::from_uuid(row.id),
        from: from.as_secs(),
        to: to.as_secs(),
        totals,
        requests,
        budget_tokens_per_month: row.budget_tokens_per_month.unwrap_or(0),
        by_team,
    }))
}

// --- SCIM tokens ---------------------------------------------------------------------------------

/// A member of the org with `ManageSso` and `orgs.scim.enabled`.
async fn scim_admin(
    state: &AppState,
    caller: &Caller,
    org: &str,
) -> Result<OrganizationRow, ApiError> {
    let (row, me) = member_of(state, caller, org).await?;
    on(state, &caller.who(), "orgs.scim.enabled")?;
    allow(me.role, OrgAction::ManageSso)?;
    Ok(row)
}

/// `GET /v1/orgs/{org_id}/scim-tokens`: admins.
///
/// # Errors
/// 404; 403.
pub async fn scim_tokens(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
) -> Result<Json<ListPage<ScimToken>>, ApiError> {
    let row = scim_admin(&state, &caller, &org).await?;
    let tokens = state.repos.orgs.scim_tokens(row.id).await?;
    let live = tokens.iter().filter(|t| t.revoked_at.is_none());
    Ok(Json(ListPage::new(
        live.map(token_view).collect(),
        false,
        None,
    )))
}

/// A new SCIM bearer token: `mks_` + 43 base62 characters (more than 32 random bytes).
fn new_scim_token() -> String {
    use rand::RngExt as _;
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut rng = rand::rng();
    let body: String = (0..43)
        .map(|_| char::from(ALPHABET[rng.random_range(0..ALPHABET.len())]))
        .collect();
    format!("mks_{body}")
}

/// SHA-256 hex of a whole token.
#[must_use]
pub fn token_hash(token: &str) -> String {
    let digest = sha2::Sha256::digest(token.as_bytes());
    digest.iter().fold(String::with_capacity(64), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// `POST /v1/orgs/{org_id}/scim-tokens`: admins; the token is shown once.
///
/// # Errors
/// 404; 403; 400 for an empty name.
pub async fn create_scim_token(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(org): ApiPath<String>,
    ApiJson(req): ApiJson<CreateScimToken>,
) -> Result<(StatusCode, Json<CreatedScimToken>), ApiError> {
    let row = scim_admin(&state, &caller, &org).await?;
    let token_name = name(&req.name, "name")?;
    let token = new_scim_token();
    let new = NewScimToken {
        id: uuid::Uuid::now_v7(),
        org_id: row.id,
        name: token_name,
        prefix: token[..12].to_owned(),
        token_hash: token_hash(&token),
        created_by: Some(caller.principal.user.id),
        created_at: state.clock.now(),
    };
    let created = state.repos.orgs.create_scim_token(new).await?;
    let details =
        json!({"token": ScimTokenId::from_uuid(created.id).to_string(), "name": created.name});
    audit(
        &state,
        &caller,
        "org.scim_token.create",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedScimToken {
            token,
            scim_token: token_view(&created),
        }),
    ))
}

/// `DELETE /v1/orgs/{org_id}/scim-tokens/{token_id}`: admins; idempotent.
///
/// # Errors
/// 404; 403.
pub async fn revoke_scim_token(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((org, token)): ApiPath<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let row = scim_admin(&state, &caller, &org).await?;
    let token_id = parse::<ScimTokenKind>(&token)?;
    state
        .repos
        .orgs
        .revoke_scim_token(row.id, token_id, state.clock.now())
        .await?;
    let details = json!({"token": ScimTokenId::from_uuid(token_id).to_string()});
    audit(
        &state,
        &caller,
        "org.scim_token.revoke",
        "org",
        public_org(row.id),
        details,
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- model requests in an org --------------------------------------------------------------------

/// The organisation and team a model request acts in, and the caps it counts against.
#[derive(Clone, Debug)]
pub struct Scope {
    /// `None` = personal.
    pub org_id: Option<uuid::Uuid>,
    /// From `X-Manthan-Team`.
    pub team_id: Option<uuid::Uuid>,
    /// For [`manthan_router::PeriodQuotas`].
    pub subject: QuotaSubject,
    /// The org's alert threshold, when its budget applies.
    alert_percent: u8,
}

fn plan_limits(state: &AppState, row: &manthan_db::PlanRow, who: &EvalContext) -> PlanLimits {
    PlanLimits {
        plan_id: row.id,
        name: row.name.clone(),
        rpm: row.rpm,
        tokens_per_day: row.tokens_per_day,
        concurrent_streams: row.concurrent_streams,
        max_context: row.max_context,
        max_output_tokens: row
            .max_output_tokens
            .min(state.flags.limits_max_output_tokens(who)),
        allowed_models: row.allowed_models.clone(),
        priority_max: row.priority_max,
        tokens_per_month: row.tokens_per_month,
    }
}

fn header_id<K: manthan_protocol::ids::IdKind>(
    headers: &HeaderMap,
    name: &'static str,
) -> Result<Option<uuid::Uuid>, ApiError> {
    let text = header_text(headers, name).trim();
    if text.is_empty() {
        return Ok(None);
    }
    parse::<K>(text).map(Some)
}

/// Resolves the organisation a model request acts in: an API key bound to an org always acts
/// there; a JWT acts in the org named by `X-Manthan-Org` (personal without it). The caller must
/// be a member whose role may use models; otherwise 404 or 403 `org_role_required`. Returns the
/// caller with the org's plan in place of their own when the org has one.
///
/// With `orgs.enabled` off, nothing changes for personal requests, the headers are ignored, and a
/// key bound to an org is refused (403 `feature_disabled`).
///
/// # Errors
/// As above; 400 `invalid_body` for `X-Manthan-Team` without an org.
pub async fn scope(
    state: &AppState,
    caller: Caller,
    headers: &HeaderMap,
) -> Result<(Caller, Scope), ApiError> {
    let who = caller.who();
    let orgs_on = state.flags.orgs_enabled(&who);
    let key_org = match &caller.principal.via {
        AuthMethod::ApiKey(key) => key.org_id,
        AuthMethod::AccessToken { .. } => None,
    };
    if key_org.is_some() && !orgs_on {
        return Err(ApiError::new(ErrorCode::FeatureDisabled).param("orgs.enabled"));
    }
    let named = if orgs_on {
        header_id::<OrgKind>(headers, "x-manthan-org")?
    } else {
        None
    };
    let org_id = match (key_org, named) {
        (Some(key), Some(named)) if key != named => return Err(ApiError::new(ErrorCode::NotFound)),
        (key, named) => key.or(named),
    };
    let monthly = |plan: &PlanLimits, who: &EvalContext| {
        if state.flags.plans_monthly_quota_enabled(who) {
            plan.tokens_per_month
        } else {
            0
        }
    };
    let user_id = caller.principal.user.id;
    let Some(org_id) = org_id else {
        if orgs_on && !header_text(headers, "x-manthan-team").trim().is_empty() {
            return Err(ApiError::new(ErrorCode::InvalidBody).param("x-manthan-team"));
        }
        let subject = QuotaSubject {
            user_id,
            monthly_cap: monthly(&caller.principal.user.plan, &who),
            org: None,
        };
        let scope = Scope {
            org_id: None,
            team_id: None,
            subject,
            alert_percent: 100,
        };
        return Ok((caller, scope));
    };
    let membership = state.repos.orgs.membership(org_id, user_id).await?;
    allow(membership.role, OrgAction::UseModels)?;
    let org = state.repos.orgs.get(org_id).await?;
    let team_id = match header_id::<TeamKind>(headers, "x-manthan-team")? {
        None => None,
        Some(team) => {
            let mine = state.repos.orgs.teams_of(org_id, user_id).await?;
            if !mine.iter().any(|t| t.id == team) {
                return Err(ApiError::new(ErrorCode::NotFound).param("x-manthan-team"));
            }
            Some(team)
        }
    };
    let caller = match org.plan_id {
        None => caller,
        Some(plan_id) => {
            let row = state.repos.plans.get(plan_id).await?;
            let limits = plan_limits(state, &row, &who);
            let user = UserAuth {
                plan: Arc::new(limits),
                ..(*caller.principal.user).clone()
            };
            Caller {
                principal: Principal {
                    user: Arc::new(user),
                    via: caller.principal.via.clone(),
                },
                meta: caller.meta,
            }
        }
    };
    let who = caller.who();
    let budget = if state.flags.orgs_budgets_enabled(&who) {
        org.budget_tokens_per_month.unwrap_or(0)
    } else {
        0
    };
    let subject = QuotaSubject {
        user_id,
        monthly_cap: monthly(&caller.principal.user.plan, &who),
        org: Some(OrgBudget { org_id, budget }),
    };
    let scope = Scope {
        org_id: Some(org_id),
        team_id,
        subject,
        alert_percent: org.budget_alert_percent,
    };
    Ok((caller, scope))
}

impl Scope {
    /// 429 when a monthly cap or the org budget would be passed.
    ///
    /// # Errors
    /// `tokens_per_day_exceeded` with `param` naming the cap, and `Retry-After`.
    pub async fn check(&self, state: &AppState, estimated: u32) -> Result<(), ApiError> {
        state
            .quotas
            .check(&self.subject, u64::from(estimated))
            .await
            .map_err(|refused| {
                ApiError::new(refused.code())
                    .param(refused.param())
                    .retry_after(Some(refused.retry_after()))
            })
    }

    /// What to do with the tokens of a finished request: count them, and alert once a month
    /// when the org passes its alert threshold.
    pub fn on_finish(&self, state: &AppState) -> Box<dyn FnOnce(u64) + Send> {
        let state = state.clone();
        let subject = self.subject;
        let percent = self.alert_percent;
        Box::new(move |tokens: u64| {
            tokio::spawn(async move {
                let total = state.quotas.record(&subject, tokens).await;
                if let (Some(total), Some(org)) = (total, subject.org)
                    && org.budget > 0
                    && u128::from(total) * 100 >= u128::from(org.budget) * u128::from(percent)
                {
                    budget_alert(&state, org.org_id, total, org.budget).await;
                }
            });
        })
    }
}

/// Records the budget alert of this month once: an audit row (visible in the admin console), a
/// log line and, with flag `orgs.budgets.alert_email`, a mail to the org's owners and admins.
async fn budget_alert(state: &AppState, org_id: uuid::Uuid, total: u64, budget: u64) {
    let now = state.clock.now();
    let Ok(org) = state.repos.orgs.get(org_id).await else {
        return;
    };
    let (month_start, _) = manthan_router::quota::month_range(now);
    if org.budget_alerted_at.is_some_and(|at| at >= month_start) {
        return;
    }
    let patch = OrganizationPatch {
        budget_alerted_at: Some(Some(now)),
        ..OrganizationPatch::default()
    };
    if let Err(error) = state.repos.orgs.update(org_id, patch, now).await {
        tracing::warn!(%error, "budget alert not stored");
        return;
    }
    let id = public_org(org_id);
    tracing::warn!(org = %id, used = total, budget, "organisation passed its budget alert threshold");
    let event = manthan_telemetry::AuditEvent {
        actor: manthan_db::Actor::System,
        action: "org.budget.alert",
        target_kind: "org",
        target_id: id,
        outcome: manthan_db::Outcome::Success,
        ip: None,
        user_agent: None,
        request_id: None,
        details: json!({"used": total, "budget": budget, "percent": org.budget_alert_percent}),
    };
    if let Err(error) = state.audit.record(event).await {
        tracing::warn!(%error, "budget alert not audited");
    }
    if state
        .flags
        .orgs_budgets_alert_email(&EvalContext::default())
    {
        match budget_alert_recipients(state, org_id).await {
            Ok(to) if to.is_empty() => {
                tracing::warn!(org = %public_org(org_id), "no owner or admin with a verified address to tell about the budget");
            }
            Ok(to) => state
                .accounts
                .mail_budget_alert(manthan_auth::BudgetAlertMail {
                    org_name: org.display_name.clone(),
                    used: total,
                    budget,
                    percent: org.budget_alert_percent,
                    to,
                }),
            Err(error) => tracing::warn!(%error, "budget alert recipients not found"),
        }
    }
}

/// The verified addresses of the active owners and admins of an org.
async fn budget_alert_recipients(
    state: &AppState,
    org_id: uuid::Uuid,
) -> Result<Vec<String>, RepoError> {
    let mut to = Vec::new();
    let mut after = None;
    loop {
        let page = manthan_db::PageReq { limit: 100, after };
        let page = state.repos.orgs.members(org_id, page).await?;
        for m in &page.items {
            if !matches!(m.role, DbRole::Owner | DbRole::Admin) {
                continue;
            }
            let Ok(user) = state.repos.users.get(m.user_id).await else {
                continue;
            };
            let active = user.deleted_at.is_none()
                && user.status == manthan_protocol::manthan::common::UserStatus::Active;
            if active && user.email_verified_at.is_some() && !to.contains(&user.email) {
                to.push(user.email);
            }
        }
        after = page.items.last().map(|m| m.id);
        if !page.has_more {
            return Ok(to);
        }
    }
}

/// `POST /v1/me/api-keys` with `org_id`: the caller must be a member who may create keys there.
///
/// # Errors
/// 403 `feature_disabled` with `orgs.enabled` off; 404 unless a member; 403 `org_role_required`.
pub async fn check_key_org(
    state: &AppState,
    caller: &Caller,
    org_id: Option<OrgId>,
) -> Result<(), ApiError> {
    let Some(org_id) = org_id else {
        return Ok(());
    };
    on(state, &caller.who(), "orgs.enabled").map_err(|e| e.param("orgs.enabled"))?;
    let m = state
        .repos
        .orgs
        .membership(org_id.uuid(), caller.principal.user.id)
        .await
        .map_err(|e| match e {
            RepoError::NotFound => ApiError::new(ErrorCode::NotFound).param("org_id"),
            other => other.into(),
        })?;
    allow(m.role, OrgAction::CreateKeys)
}
