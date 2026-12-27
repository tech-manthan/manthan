//! SCIM 2.0 provisioning (RFC 7643, RFC 7644) at `/scim/v2/*` (`docs/specs/server-v1.md` § SCIM).
//!
//! The bearer is an organisation's SCIM token (`mks_…`); it alone decides the org, so nothing in
//! the path can reach another org. Users are memberships of that org: provisioning finds the
//! account by email or creates one without a password, and deprovisioning (`active: false` or
//! `DELETE`) removes the membership, its team memberships and the person's keys that act in the
//! org, never the account. Groups are teams of the org. Every answer, errors included, is
//! `application/scim+json` with SCIM's own error body.

use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use http::request::Parts;
use http::{HeaderValue, header};
use manthan_db::{
    MembershipRow, MembershipSource, NewMembership, NewTeam, NewUser, OrgRole, RepoError,
    TeamMemberRow, TeamMembershipSource, TeamPatch, TeamRow,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::ids::{OrgId, PublicId, TeamId, TeamKind, UserId, UserKind};
use manthan_protocol::manthan::scim::{
    ERROR_SCHEMA, GROUP_SCHEMA, LIST_SCHEMA, ScimEmail, ScimError, ScimGroup, ScimListResponse,
    ScimMemberRef, ScimMeta, ScimName, ScimPatchOperation, ScimPatchRequest, ScimUser, USER_SCHEMA,
};
use manthan_protocol::manthan::{Role, SignupSource};
use manthan_protocol::time::UnixMillis;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::AppState;
use crate::authz::header_text;

// --- answers -------------------------------------------------------------------------------------

/// A SCIM answer: a status and a JSON body, as `application/scim+json`.
pub struct Scim(StatusCode, Value);

impl IntoResponse for Scim {
    fn into_response(self) -> Response {
        let mut response = (self.0, axum::Json(self.1)).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/scim+json"),
        );
        response
    }
}

/// A SCIM error.
#[derive(Debug)]
pub struct ScimFailure {
    status: StatusCode,
    scim_type: Option<&'static str>,
    detail: String,
}

impl ScimFailure {
    fn new(status: StatusCode, scim_type: Option<&'static str>, detail: impl Into<String>) -> Self {
        Self {
            status,
            scim_type,
            detail: detail.into(),
        }
    }

    fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, None, "Resource not found.")
    }

    fn bad(scim_type: &'static str, detail: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, Some(scim_type), detail)
    }
}

impl From<RepoError> for ScimFailure {
    fn from(error: RepoError) -> Self {
        match error {
            RepoError::NotFound => Self::not_found(),
            RepoError::Conflict("last_owner") => Self::new(
                StatusCode::CONFLICT,
                Some("mutability"),
                "The last owner of the organisation cannot be removed.",
            ),
            RepoError::Conflict(_) => Self::new(
                StatusCode::CONFLICT,
                Some("uniqueness"),
                "A resource with these values already exists.",
            ),
            other => {
                tracing::error!(error = %other, "scim: database error");
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, None, "Internal error.")
            }
        }
    }
}

impl IntoResponse for ScimFailure {
    fn into_response(self) -> Response {
        let body = ScimError {
            schemas: vec![ERROR_SCHEMA.to_owned()],
            status: self.status.as_u16().to_string(),
            scim_type: self.scim_type.map(str::to_owned),
            detail: self.detail,
        };
        let value = serde_json::to_value(body).unwrap_or(Value::Null);
        Scim(self.status, value).into_response()
    }
}

type Result<T> = std::result::Result<T, ScimFailure>;

// --- the caller ----------------------------------------------------------------------------------

/// A request with a valid SCIM token of a live org, while `orgs.scim.enabled` is on.
pub struct ScimCaller {
    /// The org the token belongs to.
    pub org_id: Uuid,
    /// The token, for the audit log.
    pub token_id: Uuid,
}

impl FromRequestParts<AppState> for ScimCaller {
    type Rejection = ScimFailure;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self> {
        let global = EvalContext::default();
        if !state.flags.orgs_scim_enabled(&global) || !state.flags.orgs_enabled(&global) {
            return Err(ScimFailure::new(
                StatusCode::FORBIDDEN,
                None,
                "SCIM provisioning is turned off on this server.",
            ));
        }
        let value = header_text(&parts.headers, header::AUTHORIZATION.as_str());
        let token = value
            .get(..7)
            .filter(|s| s.eq_ignore_ascii_case("bearer "))
            .map(|_| value[7..].trim())
            .unwrap_or_default();
        let unauthorised = || {
            ScimFailure::new(
                StatusCode::UNAUTHORIZED,
                None,
                "A valid SCIM token is required.",
            )
        };
        if !token.starts_with("mks_") || token.len() < 16 || !token.is_ascii() {
            return Err(unauthorised());
        }
        let row = match state.repos.orgs.scim_token_by_prefix(&token[..12]).await {
            Ok(row) => row,
            Err(RepoError::NotFound) => return Err(unauthorised()),
            Err(other) => return Err(other.into()),
        };
        if !manthan_auth::ct_eq(&crate::orgs::token_hash(token), &row.token_hash) {
            return Err(unauthorised());
        }
        let now = state.clock.now();
        // Recorded at most once a minute.
        if row.last_used_at.is_none_or(|at| now.0 - at.0 >= 60_000) {
            state.repos.orgs.scim_token_used(row.id, now).await?;
        }
        Ok(Self {
            org_id: row.org_id,
            token_id: row.id,
        })
    }
}

/// A JSON body, refused in SCIM's error format.
pub struct ScimJson<T>(T);

impl<T: DeserializeOwned + Send> axum::extract::FromRequest<AppState> for ScimJson<T> {
    type Rejection = ScimFailure;

    async fn from_request(req: axum::extract::Request, _state: &AppState) -> Result<Self> {
        let bytes = axum::body::to_bytes(req.into_body(), 1 << 20)
            .await
            .map_err(|_| ScimFailure::bad("invalidSyntax", "The body is too large."))?;
        serde_json::from_slice(&bytes)
            .map(Self)
            .map_err(|e| ScimFailure::bad("invalidSyntax", format!("Invalid body: {e}")))
    }
}

async fn audit(state: &AppState, who: &ScimCaller, action: &'static str, details: Value) {
    let event = manthan_telemetry::AuditEvent {
        actor: manthan_db::Actor::System,
        action,
        target_kind: "org",
        target_id: OrgId::from_uuid(who.org_id).to_string(),
        outcome: manthan_db::Outcome::Success,
        ip: None,
        user_agent: None,
        request_id: None,
        details: json!({
            "via": "scim",
            "scim_token": manthan_protocol::ids::ScimTokenId::from_uuid(who.token_id).to_string(),
            "change": details,
        }),
    };
    if let Err(error) = state.audit.record(event).await {
        tracing::warn!(%error, "scim change not audited");
    }
}

// --- discovery -----------------------------------------------------------------------------------

/// `GET /scim/v2/ServiceProviderConfig`.
pub async fn service_provider_config(_: ScimCaller) -> Scim {
    Scim(
        StatusCode::OK,
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
            "patch": {"supported": true},
            "bulk": {"supported": false, "maxOperations": 0, "maxPayloadSize": 0},
            "filter": {"supported": true, "maxResults": 200},
            "changePassword": {"supported": false},
            "sort": {"supported": false},
            "etag": {"supported": false},
            "authenticationSchemes": [{
                "type": "oauthbearertoken",
                "name": "Bearer token",
                "description": "The organisation's SCIM token (mks_…)",
                "primary": true
            }],
            "meta": {"resourceType": "ServiceProviderConfig"}
        }),
    )
}

/// `GET /scim/v2/ResourceTypes`.
pub async fn resource_types(_: ScimCaller) -> Scim {
    let types = json!([
        {"schemas": ["urn:ietf:params:scim:schemas:core:2.0:ResourceType"], "id": "User",
         "name": "User", "endpoint": "/Users", "schema": USER_SCHEMA,
         "meta": {"resourceType": "ResourceType"}},
        {"schemas": ["urn:ietf:params:scim:schemas:core:2.0:ResourceType"], "id": "Group",
         "name": "Group", "endpoint": "/Groups", "schema": GROUP_SCHEMA,
         "meta": {"resourceType": "ResourceType"}}
    ]);
    Scim(
        StatusCode::OK,
        list_body(types.as_array().cloned().unwrap_or_default(), 2, 1),
    )
}

/// `GET /scim/v2/Schemas`: the attributes Manthan reads.
pub async fn schemas(_: ScimCaller) -> Scim {
    let attr = |name: &str, kind: &str, required: bool| {
        json!({"name": name, "type": kind, "multiValued": false, "required": required,
               "mutability": "readWrite", "returned": "default", "uniqueness": "none"})
    };
    let user = json!({
        "id": USER_SCHEMA, "name": "User", "description": "A member of the organisation",
        "attributes": [attr("userName", "string", true), attr("displayName", "string", false),
                       attr("active", "boolean", false), attr("externalId", "string", false),
                       {"name": "emails", "type": "complex", "multiValued": true,
                        "required": false, "mutability": "readWrite", "returned": "default"},
                       {"name": "name", "type": "complex", "multiValued": false,
                        "required": false, "mutability": "readWrite", "returned": "default"}],
        "meta": {"resourceType": "Schema"}
    });
    let group = json!({
        "id": GROUP_SCHEMA, "name": "Group", "description": "A team of the organisation",
        "attributes": [attr("displayName", "string", true), attr("externalId", "string", false),
                       {"name": "members", "type": "complex", "multiValued": true,
                        "required": false, "mutability": "readWrite", "returned": "default"}],
        "meta": {"resourceType": "Schema"}
    });
    Scim(StatusCode::OK, list_body(vec![user, group], 2, 1))
}

// --- lists and filters ---------------------------------------------------------------------------

/// `?filter=&startIndex=&count=`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListParams {
    filter: Option<String>,
    start_index: Option<u64>,
    count: Option<u64>,
}

/// One `attribute eq "value"` filter.
struct Filter {
    attribute: String,
    value: String,
}

/// Parses the one filter form Manthan supports, `<attribute> eq "<value>"`, for `allowed`
/// attributes (case-insensitive, as RFC 7644 says for attribute names).
fn filter(text: Option<&str>, allowed: &[&str]) -> Result<Option<Filter>> {
    let Some(text) = text.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    let invalid = || {
        ScimFailure::bad(
            "invalidFilter",
            "Only `<attribute> eq \"<value>\"` filters on userName, externalId or displayName are supported.",
        )
    };
    let mut parts = text.splitn(3, ' ');
    let (Some(attribute), Some(op), Some(value)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(invalid());
    };
    let value = value.trim();
    let quoted = value.len() >= 2 && value.starts_with('"') && value.ends_with('"');
    let known = allowed.iter().find(|a| a.eq_ignore_ascii_case(attribute));
    match (known, op.eq_ignore_ascii_case("eq"), quoted) {
        (Some(attribute), true, true) => {
            let value: String = serde_json::from_str(value).map_err(|_| invalid())?;
            Ok(Some(Filter {
                attribute: (*attribute).to_owned(),
                value,
            }))
        }
        _ => Err(invalid()),
    }
}

fn list_body(resources: Vec<Value>, total: u64, start: u64) -> Value {
    let body = ScimListResponse {
        schemas: vec![LIST_SCHEMA.to_owned()],
        total_results: total,
        start_index: start,
        items_per_page: resources.len() as u64,
        resources,
    };
    serde_json::to_value(body).unwrap_or(Value::Null)
}

/// One page of `all` by `startIndex` (1-based) and `count` (default and maximum 200).
fn paged(all: Vec<Value>, p: &ListParams) -> Value {
    let start = p.start_index.unwrap_or(1).max(1);
    let count = p.count.unwrap_or(200).min(200);
    let total = all.len() as u64;
    let skip = usize::try_from(start - 1).unwrap_or(usize::MAX);
    let take = usize::try_from(count).unwrap_or(200);
    let page = all.into_iter().skip(skip).take(take).collect();
    list_body(page, total, start)
}

// --- users ---------------------------------------------------------------------------------------

/// RFC 3339 in UTC, whole seconds.
fn rfc3339(at: UnixMillis) -> String {
    let secs = at.0.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month) = manthan_router::quota::utc_month(at);
    let first = manthan_router::quota::month_start(year, month)
        .0
        .div_euclid(86_400_000);
    let day = days - first + 1;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

fn meta(kind: &str, path: String, created: UnixMillis, modified: UnixMillis) -> ScimMeta {
    ScimMeta {
        resource_type: kind.to_owned(),
        created: Some(rfc3339(created)),
        last_modified: Some(rfc3339(modified)),
        location: Some(path),
    }
}

async fn user_value(state: &AppState, m: &MembershipRow) -> Result<Value> {
    let user = state.repos.users.get(m.user_id).await?;
    let id = UserId::from_uuid(user.id).to_string();
    let display = (!user.display_name.is_empty()).then(|| user.display_name.clone());
    let out = ScimUser {
        schemas: vec![USER_SCHEMA.to_owned()],
        id: Some(id.clone()),
        external_id: m.external_id.clone(),
        user_name: user.email.clone(),
        name: display.clone().map(|d| ScimName {
            formatted: Some(d),
            ..ScimName::default()
        }),
        display_name: display,
        emails: vec![ScimEmail {
            value: user.email,
            primary: true,
            kind: Some("work".to_owned()),
        }],
        active: true,
        meta: Some(meta(
            "User",
            format!("/scim/v2/Users/{id}"),
            m.created_at,
            m.updated_at,
        )),
    };
    Ok(serde_json::to_value(out).unwrap_or(Value::Null))
}

/// Every membership of the org (SCIM lists are small and filtered in memory).
async fn all_members(state: &AppState, org_id: Uuid) -> Result<Vec<MembershipRow>> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let page = state
            .repos
            .orgs
            .members(org_id, manthan_db::PageReq { limit: 500, after })
            .await?;
        after = page.items.last().map(|m| m.id);
        out.extend(page.items);
        if !page.has_more {
            return Ok(out);
        }
    }
}

/// `GET /scim/v2/Users`.
///
/// # Errors
/// 400 `invalidFilter`; 401.
pub async fn list_users(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Query(p): axum::extract::Query<ListParams>,
) -> Result<Scim> {
    let f = filter(
        p.filter.as_deref(),
        &["userName", "externalId", "displayName"],
    )?;
    let mut out = Vec::new();
    for m in all_members(&state, who.org_id).await? {
        let value = user_value(&state, &m).await?;
        let keep = match &f {
            None => true,
            Some(f) => match f.attribute.as_str() {
                "userName" => value["userName"]
                    .as_str()
                    .is_some_and(|u| u.eq_ignore_ascii_case(&f.value)),
                "externalId" => m.external_id.as_deref() == Some(f.value.as_str()),
                _ => value["displayName"].as_str() == Some(f.value.as_str()),
            },
        };
        if keep {
            out.push(value);
        }
    }
    Ok(Scim(StatusCode::OK, paged(out, &p)))
}

fn user_uuid(id: &str) -> Result<Uuid> {
    id.parse::<PublicId<UserKind>>()
        .map(|i| i.uuid())
        .map_err(|_| ScimFailure::not_found())
}

/// `GET /scim/v2/Users/{scim_id}`.
///
/// # Errors
/// 404 for anyone who is not a member of the token's org.
pub async fn get_user(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Scim> {
    let m = state
        .repos
        .orgs
        .membership(who.org_id, user_uuid(&id)?)
        .await?;
    Ok(Scim(StatusCode::OK, user_value(&state, &m).await?))
}

/// The address to provision: the primary email, else any email, else `userName`.
fn email_of(user: &ScimUser) -> Result<String> {
    let chosen = user
        .emails
        .iter()
        .find(|e| e.primary)
        .or_else(|| user.emails.first())
        .map_or(user.user_name.as_str(), |e| e.value.as_str())
        .trim()
        .to_ascii_lowercase();
    let valid = chosen.len() <= 254
        && chosen.is_ascii()
        && !chosen.chars().any(char::is_whitespace)
        && chosen
            .rsplit_once('@')
            .is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.starts_with('.'));
    if valid {
        Ok(chosen)
    } else {
        Err(ScimFailure::bad(
            "invalidValue",
            "userName or emails must hold an email address.",
        ))
    }
}

fn display_of(user: &ScimUser) -> String {
    let from_name = user.name.as_ref().and_then(|n| {
        n.formatted.clone().or_else(|| {
            let parts: Vec<&str> = [n.given_name.as_deref(), n.family_name.as_deref()]
                .into_iter()
                .flatten()
                .collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        })
    });
    let text = user.display_name.clone().or(from_name).unwrap_or_default();
    text.chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The account of `email`, created without a password when there is none.
async fn find_or_create(state: &AppState, email: &str, display: &str) -> Result<Uuid> {
    match state.repos.users.get_by_email(email).await {
        Ok(u) => return Ok(u.id),
        Err(RepoError::NotFound) => {}
        Err(e) => return Err(e.into()),
    }
    let plan_name = state.flags.plans_invited(&EvalContext::default());
    let plan = state.repos.plans.get_by_name(&plan_name).await?;
    let new = NewUser {
        id: Uuid::now_v7(),
        email: email.to_owned(),
        email_normalized: email.to_owned(),
        display_name: display.to_owned(),
        role: Role::Member,
        plan_id: plan.id,
        signup_source: SignupSource::Admin,
        invited_by: None,
        email_verified_at: None,
        created_at: state.clock.now(),
    };
    match state.repos.users.create(new, None, None).await {
        Ok(u) => {
            metrics::counter!("manthan_signups_total", "method" => "scim").increment(1);
            Ok(u.id)
        }
        // Created by someone else meanwhile.
        Err(RepoError::Conflict("email")) => Ok(state.repos.users.get_by_email(email).await?.id),
        Err(e) => Err(e.into()),
    }
}

/// Makes `user_id` an SCIM-provisioned member with `external_id`.
async fn join(
    state: &AppState,
    org_id: Uuid,
    user_id: Uuid,
    external_id: Option<String>,
) -> Result<MembershipRow> {
    let now = state.clock.now();
    let new = NewMembership {
        id: Uuid::now_v7(),
        org_id,
        user_id,
        role: OrgRole::Member,
        source: MembershipSource::Scim,
        created_at: now,
    };
    state.repos.orgs.add_member(new).await?;
    Ok(state
        .repos
        .orgs
        .set_member_external_id(org_id, user_id, external_id, now)
        .await?)
}

/// `POST /scim/v2/Users`: finds the account by email or creates it, and adds it to the org.
///
/// # Errors
/// 409 `uniqueness` if already a member; 400 `invalidValue` without an email address.
pub async fn create_user(
    State(state): State<AppState>,
    who: ScimCaller,
    ScimJson(user): ScimJson<ScimUser>,
) -> Result<Scim> {
    let email = email_of(&user)?;
    let user_id = find_or_create(&state, &email, &display_of(&user)).await?;
    if !user.active {
        // Nothing to provision yet: answer the resource as it would look.
        let mut out = serde_json::to_value(&user).unwrap_or(Value::Null);
        out["id"] = json!(UserId::from_uuid(user_id).to_string());
        return Ok(Scim(StatusCode::CREATED, out));
    }
    let m = join(&state, who.org_id, user_id, user.external_id.clone()).await?;
    audit(
        &state,
        &who,
        "org.scim.user.create",
        json!({"user": UserId::from_uuid(user_id).to_string()}),
    )
    .await;
    Ok(Scim(StatusCode::CREATED, user_value(&state, &m).await?))
}

/// Removes the membership (and with it the team memberships and org keys).
async fn deprovision(state: &AppState, who: &ScimCaller, user_id: Uuid) -> Result<()> {
    state
        .repos
        .orgs
        .remove_member(who.org_id, user_id, state.clock.now())
        .await?;
    audit(
        state,
        who,
        "org.scim.user.deactivate",
        json!({"user": UserId::from_uuid(user_id).to_string()}),
    )
    .await;
    Ok(())
}

/// Applies `active` and `externalId` (`Some(None)` clears it) to a user; re-adds a person who was
/// deprovisioned.
#[allow(
    clippy::option_option,
    reason = "unchanged, cleared or set, as in the stored patches"
)]
async fn apply_user(
    state: &AppState,
    who: &ScimCaller,
    user_id: Uuid,
    active: Option<bool>,
    external_id: Option<Option<String>>,
) -> Result<Scim> {
    let current = match state.repos.orgs.membership(who.org_id, user_id).await {
        Ok(m) => Some(m),
        Err(RepoError::NotFound) => None,
        Err(e) => return Err(e.into()),
    };
    match (current, active) {
        (Some(_), Some(false)) => {
            deprovision(state, who, user_id).await?;
            let user = state.repos.users.get(user_id).await?;
            let mut out = json!({
                "schemas": [USER_SCHEMA],
                "id": UserId::from_uuid(user_id).to_string(),
                "userName": user.email,
                "active": false,
            });
            if let Some(Some(ext)) = external_id {
                out["externalId"] = json!(ext);
            }
            Ok(Scim(StatusCode::OK, out))
        }
        (Some(m), _) => {
            let m = match external_id {
                Some(ext) => {
                    state
                        .repos
                        .orgs
                        .set_member_external_id(who.org_id, user_id, ext, state.clock.now())
                        .await?
                }
                None => m,
            };
            Ok(Scim(StatusCode::OK, user_value(state, &m).await?))
        }
        // Reactivation of someone the directory deprovisioned earlier: the account must exist.
        (None, Some(true)) => {
            state.repos.users.get(user_id).await?;
            let m = join(state, who.org_id, user_id, external_id.flatten()).await?;
            audit(
                state,
                who,
                "org.scim.user.reactivate",
                json!({"user": UserId::from_uuid(user_id).to_string()}),
            )
            .await;
            Ok(Scim(StatusCode::OK, user_value(state, &m).await?))
        }
        (None, _) => Err(ScimFailure::not_found()),
    }
}

/// `PUT /scim/v2/Users/{scim_id}`: `active` and `externalId` are applied; the account's own
/// name and email are not changed by an organisation's directory.
///
/// # Errors
/// 404.
pub async fn replace_user(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Path(id): axum::extract::Path<String>,
    ScimJson(user): ScimJson<ScimUser>,
) -> Result<Scim> {
    let user_id = user_uuid(&id)?;
    apply_user(
        &state,
        &who,
        user_id,
        Some(user.active),
        Some(user.external_id),
    )
    .await
}

fn op_kind(op: &ScimPatchOperation) -> Result<String> {
    let kind = op.op.to_ascii_lowercase();
    if matches!(kind.as_str(), "add" | "remove" | "replace") {
        Ok(kind)
    } else {
        Err(ScimFailure::bad(
            "invalidSyntax",
            "op must be add, remove or replace.",
        ))
    }
}

/// `true`, `false`, or Entra's `"True"` / `"False"`.
fn as_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Some(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

/// `PATCH /scim/v2/Users/{scim_id}`: `active` (Okta and Entra deactivate this way) and
/// `externalId`; other attributes are accepted and ignored.
///
/// # Errors
/// 404; 400 `invalidSyntax`.
pub async fn patch_user(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Path(id): axum::extract::Path<String>,
    ScimJson(req): ScimJson<ScimPatchRequest>,
) -> Result<Scim> {
    let user_id = user_uuid(&id)?;
    let mut active = None;
    let mut external_id = None;
    for op in &req.operations {
        let verb = op_kind(op)?;
        let value = op.value.clone().unwrap_or(Value::Null);
        let mut set = |path: &str, value: &Value| {
            if path.eq_ignore_ascii_case("active") {
                active = as_bool(value).or(active);
            } else if path.eq_ignore_ascii_case("externalId") {
                external_id = Some(value.as_str().map(str::to_owned));
            }
        };
        match (op.path.as_deref(), verb.as_str()) {
            (Some(path), "remove") if path.eq_ignore_ascii_case("externalId") => {
                external_id = Some(None);
            }
            (Some(path), _) => set(path, &value),
            (None, _) => {
                if let Value::Object(fields) = &value {
                    for (k, v) in fields {
                        set(k, v);
                    }
                }
            }
        }
    }
    apply_user(&state, &who, user_id, active, external_id).await
}

/// `DELETE /scim/v2/Users/{scim_id}`: removes the membership, keeps the account.
///
/// # Errors
/// 404; 409 `mutability` for the last owner.
pub async fn delete_user(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode> {
    let user_id = user_uuid(&id)?;
    deprovision(&state, &who, user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- groups --------------------------------------------------------------------------------------

async fn group_value(state: &AppState, t: &TeamRow) -> Result<Value> {
    let mut members = Vec::new();
    for m in state.repos.orgs.team_members(t.org_id, t.id).await? {
        let display = state.repos.users.get(m.user_id).await.ok().map(|u| u.email);
        members.push(ScimMemberRef {
            value: UserId::from_uuid(m.user_id).to_string(),
            display,
        });
    }
    let id = TeamId::from_uuid(t.id).to_string();
    let out = ScimGroup {
        schemas: vec![GROUP_SCHEMA.to_owned()],
        id: Some(id.clone()),
        external_id: t.external_id.clone(),
        display_name: t.display_name.clone(),
        members,
        meta: Some(meta(
            "Group",
            format!("/scim/v2/Groups/{id}"),
            t.created_at,
            t.updated_at,
        )),
    };
    Ok(serde_json::to_value(out).unwrap_or(Value::Null))
}

/// `GET /scim/v2/Groups`.
///
/// # Errors
/// 400 `invalidFilter`.
pub async fn list_groups(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Query(p): axum::extract::Query<ListParams>,
) -> Result<Scim> {
    let f = filter(p.filter.as_deref(), &["displayName", "externalId"])?;
    let mut out = Vec::new();
    for t in state.repos.orgs.teams(who.org_id).await? {
        let keep = match &f {
            None => true,
            Some(f) if f.attribute == "externalId" => {
                t.external_id.as_deref() == Some(f.value.as_str())
            }
            Some(f) => t.display_name == f.value,
        };
        if keep {
            out.push(group_value(&state, &t).await?);
        }
    }
    Ok(Scim(StatusCode::OK, paged(out, &p)))
}

fn team_uuid(id: &str) -> Result<Uuid> {
    id.parse::<PublicId<TeamKind>>()
        .map(|i| i.uuid())
        .map_err(|_| ScimFailure::not_found())
}

/// A slug for a directory group's name: lowercase letters, digits and dashes.
fn slug_of(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_end_matches('-').chars().take(32).collect();
    if slug.is_empty() {
        "group".to_owned()
    } else {
        slug
    }
}

/// Adds the members named by `refs` (user ids) that are members of the org; others are skipped.
async fn add_members(state: &AppState, t: &TeamRow, refs: &[Value]) -> Result<()> {
    for r in refs {
        let Some(id) = r.get("value").and_then(Value::as_str) else {
            continue;
        };
        let Ok(user) = id.parse::<PublicId<UserKind>>() else {
            continue;
        };
        let member = TeamMemberRow {
            team_id: t.id,
            org_id: t.org_id,
            user_id: user.uuid(),
            source: TeamMembershipSource::Scim,
            created_at: state.clock.now(),
        };
        match state.repos.orgs.add_team_member(member).await {
            Ok(()) | Err(RepoError::Conflict("not_a_member")) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

async fn remove_members(state: &AppState, t: &TeamRow, users: &[Uuid]) -> Result<()> {
    for user in users {
        match state
            .repos
            .orgs
            .remove_team_member(t.org_id, t.id, *user)
            .await
        {
            Ok(()) | Err(RepoError::NotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// `POST /scim/v2/Groups`: a new team.
///
/// # Errors
/// 409 `uniqueness` when a team has the same name; 400 without `displayName`.
pub async fn create_group(
    State(state): State<AppState>,
    who: ScimCaller,
    ScimJson(group): ScimJson<ScimGroup>,
) -> Result<Scim> {
    let name: String = group
        .display_name
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err(ScimFailure::bad("invalidValue", "displayName is required."));
    }
    let existing = state.repos.orgs.teams(who.org_id).await?;
    if existing.iter().any(|t| t.display_name == name) {
        return Err(RepoError::Conflict("name").into());
    }
    let base = slug_of(&name);
    let mut slug = base.clone();
    let mut n = 2;
    while existing.iter().any(|t| t.slug == slug) {
        slug = format!("{base}-{n}");
        n += 1;
    }
    let new = NewTeam {
        id: Uuid::now_v7(),
        org_id: who.org_id,
        slug,
        display_name: name,
        description: String::new(),
        external_id: group.external_id.clone(),
        created_at: state.clock.now(),
    };
    let team = state.repos.orgs.create_team(new).await?;
    let refs: Vec<Value> = group
        .members
        .iter()
        .map(|m| json!({"value": m.value}))
        .collect();
    add_members(&state, &team, &refs).await?;
    audit(
        &state,
        &who,
        "org.scim.group.create",
        json!({"team": TeamId::from_uuid(team.id).to_string()}),
    )
    .await;
    Ok(Scim(StatusCode::CREATED, group_value(&state, &team).await?))
}

/// `GET /scim/v2/Groups/{scim_id}`.
///
/// # Errors
/// 404.
pub async fn get_group(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Scim> {
    let team = state
        .repos
        .orgs
        .get_team(who.org_id, team_uuid(&id)?)
        .await?;
    Ok(Scim(StatusCode::OK, group_value(&state, &team).await?))
}

/// The user ids of `members[value eq "…"]`, or of a value list.
fn member_ids(path: Option<&str>, value: Option<&Value>) -> Vec<Uuid> {
    let mut ids = Vec::new();
    if let Some(path) = path
        && let Some(start) = path.find('"')
        && let Some(end) = path.rfind('"')
        && end > start
        && let Ok(user) = path[start + 1..end].parse::<PublicId<UserKind>>()
    {
        ids.push(user.uuid());
    }
    if let Some(Value::Array(refs)) = value {
        for r in refs {
            if let Some(Ok(user)) = r
                .get("value")
                .and_then(Value::as_str)
                .map(str::parse::<PublicId<UserKind>>)
            {
                ids.push(user.uuid());
            }
        }
    }
    ids
}

/// `PATCH /scim/v2/Groups/{scim_id}`: `members` add, remove and replace (Okta and Entra forms),
/// `displayName` and `externalId` replace.
///
/// # Errors
/// 404; 400 `invalidSyntax`.
pub async fn patch_group(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Path(id): axum::extract::Path<String>,
    ScimJson(req): ScimJson<ScimPatchRequest>,
) -> Result<StatusCode> {
    let team = state
        .repos
        .orgs
        .get_team(who.org_id, team_uuid(&id)?)
        .await?;
    let mut changes = TeamPatch::default();
    for op in &req.operations {
        let operation = op_kind(op)?;
        let path = op.path.as_deref().unwrap_or("");
        let on_members = path.len() >= 7 && path[..7].eq_ignore_ascii_case("members");
        match (operation.as_str(), on_members) {
            ("add", true) => {
                let refs = op.value.as_ref().and_then(Value::as_array).cloned();
                add_members(&state, &team, &refs.unwrap_or_default()).await?;
            }
            ("remove", true) => {
                let ids = member_ids(op.path.as_deref(), op.value.as_ref());
                if ids.is_empty() && path.eq_ignore_ascii_case("members") {
                    // Remove all.
                    let all = state.repos.orgs.team_members(team.org_id, team.id).await?;
                    let users: Vec<Uuid> = all.iter().map(|m| m.user_id).collect();
                    remove_members(&state, &team, &users).await?;
                } else {
                    remove_members(&state, &team, &ids).await?;
                }
            }
            ("replace", true) => {
                let all = state.repos.orgs.team_members(team.org_id, team.id).await?;
                let users: Vec<Uuid> = all.iter().map(|m| m.user_id).collect();
                remove_members(&state, &team, &users).await?;
                let refs = op.value.as_ref().and_then(Value::as_array).cloned();
                add_members(&state, &team, &refs.unwrap_or_default()).await?;
            }
            (_, false) => {
                let mut fields = serde_json::Map::new();
                match (&op.value, path) {
                    (Some(Value::Object(map)), "") => fields.clone_from(map),
                    (Some(v), p) if !p.is_empty() => {
                        fields.insert(p.to_owned(), v.clone());
                    }
                    _ => {}
                }
                for (k, v) in fields {
                    if k.eq_ignore_ascii_case("displayName")
                        && let Some(name) = v.as_str()
                    {
                        changes.display_name = Some(name.trim().chars().take(80).collect());
                    } else if k.eq_ignore_ascii_case("externalId") {
                        changes.external_id = Some(v.as_str().map(str::to_owned));
                    } else if k.eq_ignore_ascii_case("members")
                        && let Some(refs) = v.as_array()
                    {
                        add_members(&state, &team, refs).await?;
                    }
                }
            }
            _ => {}
        }
    }
    if changes != TeamPatch::default() {
        state
            .repos
            .orgs
            .update_team(team.org_id, team.id, changes, state.clock.now())
            .await?;
    }
    audit(
        &state,
        &who,
        "org.scim.group.update",
        json!({"team": TeamId::from_uuid(team.id).to_string()}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /scim/v2/Groups/{scim_id}`: deletes the team.
///
/// # Errors
/// 404.
pub async fn delete_group(
    State(state): State<AppState>,
    who: ScimCaller,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode> {
    let team_id = team_uuid(&id)?;
    state
        .repos
        .orgs
        .delete_team(who.org_id, team_id, state.clock.now())
        .await?;
    audit(
        &state,
        &who,
        "org.scim.group.delete",
        json!({"team": TeamId::from_uuid(team_id).to_string()}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_slugs() {
        let f = filter(Some("userName eq \"a@x.io\""), &["userName"])
            .unwrap()
            .unwrap();
        assert_eq!(
            (f.attribute.as_str(), f.value.as_str()),
            ("userName", "a@x.io")
        );
        let f = filter(Some("USERNAME Eq \"a\\\"b\""), &["userName"])
            .unwrap()
            .unwrap();
        assert_eq!(f.value, "a\"b");
        assert!(filter(Some("emails co \"x\""), &["userName"]).is_err());
        assert!(filter(Some("userName eq x"), &["userName"]).is_err());
        assert!(filter(Some("title eq \"x\""), &["userName"]).is_err());
        assert!(filter(None, &["userName"]).unwrap().is_none());
        assert_eq!(slug_of("Platform Engineering!"), "platform-engineering");
        assert_eq!(slug_of("***"), "group");
        assert_eq!(rfc3339(UnixMillis(0)), "1970-01-01T00:00:00Z");
        assert_eq!(
            rfc3339(UnixMillis(1_800_000_000_000)),
            "2027-01-15T08:00:00Z"
        );
    }
}
