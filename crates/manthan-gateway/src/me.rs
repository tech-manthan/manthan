//! `/v1/me*` and `/v1/flags` (`docs/specs/api.md` § Me, § Flags), and list paging.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderValue, header};
use manthan_auth::{Caller as Acting, api_key_view, invite_view};
use manthan_db::{InviteFilter, Page, PageReq};
use manthan_flags::{FlagsExt as _, WhoCanInvite};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ApiKeyId, IdKind, InviteId, PublicId};
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::flags::ClientFlags;
use manthan_protocol::manthan::me::{
    ApiKey, CreateApiKeyRequest, CreateInviteRequest, CreatedApiKey, CreatedInvite, Invite,
    Preferences, ThemeChoice, UpdatePreferences, User,
};
use manthan_protocol::manthan::{ApiKeyScope, Role};
use serde::Deserialize;
use sha2::Digest as _;

use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;

/// `?limit=&after=` of every paginated list.
#[derive(Debug, Default, Deserialize)]
pub struct Paging {
    /// 1–200, default 50.
    pub limit: Option<u32>,
    /// The `last_id` of the previous page.
    pub after: Option<String>,
}

impl Paging {
    /// The repository request; `after` must be an id of kind `K`.
    ///
    /// # Errors
    /// `invalid_body` for a bad limit, `invalid_cursor` for a bad `after`.
    pub fn request<K: IdKind>(&self) -> Result<PageReq, ApiError> {
        let limit = self.limit.unwrap_or(50);
        if !(1..=200).contains(&limit) {
            return Err(ApiError::new(ErrorCode::InvalidBody)
                .param("limit")
                .message("`limit` must be between 1 and 200."));
        }
        let after = match &self.after {
            None => None,
            Some(text) => Some(
                text.parse::<PublicId<K>>()
                    .map_err(|_| ApiError::new(ErrorCode::InvalidCursor).param("after"))?
                    .uuid(),
            ),
        };
        Ok(PageReq { limit, after })
    }
}

/// A repository page as an API list; `id` gives each row's public id.
#[allow(clippy::needless_pass_by_value)] // A page is built to be turned into a list here.
pub fn list<R, T>(page: Page<R>, id: impl Fn(&R) -> String, view: impl Fn(&R) -> T) -> ListPage<T> {
    let last_id = page.items.last().map(&id);
    ListPage::new(
        page.items.iter().map(view).collect(),
        page.has_more,
        last_id,
    )
}

/// The account side of a caller, for [`manthan_auth::Accounts`].
pub fn acting(caller: &Caller) -> Acting {
    Acting::User(caller.principal.clone())
}

/// `GET /v1/me`.
///
/// # Errors
/// 401; 403 `insufficient_scope`.
pub async fn me(State(state): State<AppState>, caller: Caller) -> Result<Json<User>, ApiError> {
    caller.key_or_jwt(ApiKeyScope::MeRead)?;
    Ok(Json(state.accounts.user_view(caller.user_id()).await?))
}

/// The person's saved light, dark or system choice, or `None` when they never chose. A stored
/// value that is not a choice reads as none.
///
/// # Errors
/// As the repository (`NotFound` for a deleted account).
pub async fn saved_theme(
    state: &AppState,
    user: manthan_protocol::ids::UserId,
) -> Result<Option<ThemeChoice>, ApiError> {
    let theme = state.repos.users.theme(user.uuid()).await?;
    Ok(theme.as_deref().and_then(ThemeChoice::parse))
}

/// `GET /v1/me/preferences`: the person's own choices, kept with the account.
///
/// # Errors
/// 403 `api_key_not_allowed`.
pub async fn preferences(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<Preferences>, ApiError> {
    caller.jwt()?;
    let theme = saved_theme(&state, caller.user_id()).await?;
    Ok(Json(preferences_view(theme)))
}

/// `PATCH /v1/me/preferences`: changes the fields it names.
///
/// # Errors
/// 403 `api_key_not_allowed`; 400 `invalid_body` for a theme that is not `light`, `dark` or
/// `system`.
pub async fn update_preferences(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(body): ApiJson<UpdatePreferences>,
) -> Result<Json<Preferences>, ApiError> {
    caller.jwt()?;
    if let Some(theme) = body.theme {
        state
            .repos
            .users
            .set_theme(caller.user_id().uuid(), theme.as_str())
            .await?;
    }
    let theme = saved_theme(&state, caller.user_id()).await?;
    Ok(Json(preferences_view(theme)))
}

fn preferences_view(theme: Option<ThemeChoice>) -> Preferences {
    Preferences {
        object: "preferences".to_owned(),
        theme,
    }
}

/// `GET /v1/me/api-keys`.
///
/// # Errors
/// 403 `api_key_not_allowed`; 400 for bad paging.
pub async fn list_keys(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Result<Json<ListPage<ApiKey>>, ApiError> {
    caller.jwt()?;
    let page = paging.request::<manthan_protocol::ids::ApiKeyKind>()?;
    let rows = state
        .repos
        .api_keys
        .list_for_user(caller.principal.user.id, page)
        .await?;
    Ok(Json(list(
        rows,
        |r| ApiKeyId::from_uuid(r.id).to_string(),
        api_key_view,
    )))
}

/// `POST /v1/me/api-keys`: the key is shown once.
///
/// # Errors
/// As in api.md.
pub async fn create_key(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<CreateApiKeyRequest>,
) -> Result<(StatusCode, Json<CreatedApiKey>), ApiError> {
    caller.jwt_not_device()?;
    crate::orgs::check_key_org(&state, &caller, req.org_id).await?;
    let created = state
        .accounts
        .create_api_key(&acting(&caller), caller.user_id(), req, &caller.meta)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `DELETE /v1/me/api-keys/{key_id}`: idempotent.
///
/// # Errors
/// 404 `not_found` for unknown or foreign keys.
pub async fn revoke_key(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(key_id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    caller.jwt()?;
    let id: ApiKeyId = key_id
        .parse()
        .map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    state
        .accounts
        .revoke_api_key(&acting(&caller), Some(caller.user_id()), id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Members only when invites are on and `who_can_invite = members`; admins always. Verified
/// email always.
fn may_invite(state: &AppState, caller: &Caller) -> Result<(), ApiError> {
    caller.jwt()?;
    let who = caller.who();
    if caller.principal.user.role != Role::Admin {
        let on = state.flags.auth_invites_enabled(&who);
        if !on || state.flags.auth_invites_who_can_invite(&who) != WhoCanInvite::Members {
            return Err(ApiError::new(ErrorCode::InvitesDisabled));
        }
    }
    if !caller.principal.user.email_verified {
        return Err(ApiError::new(ErrorCode::EmailNotVerified));
    }
    Ok(())
}

/// `GET /v1/me/invites`.
///
/// # Errors
/// 403 `invites_disabled`, `email_not_verified`.
pub async fn list_invites(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(paging): ApiQuery<Paging>,
) -> Result<Json<ListPage<Invite>>, ApiError> {
    may_invite(&state, &caller)?;
    let page = paging.request::<manthan_protocol::ids::InviteKind>()?;
    let now = state.clock.now();
    let filter = InviteFilter {
        status: None,
        created_by: Some(caller.principal.user.id),
        now,
    };
    let rows = state.repos.invites.list(filter, page).await?;
    let plans = state.repos.plans.list().await?;
    let plan_name = |id| {
        plans
            .iter()
            .find(|p| p.id == id)
            .map_or_else(String::new, |p| p.name.clone())
    };
    Ok(Json(list(
        rows,
        |r| InviteId::from_uuid(r.id).to_string(),
        |r| invite_view(r, &plan_name(r.plan_id), now),
    )))
}

/// `POST /v1/me/invites`: the code and URL are shown once.
///
/// # Errors
/// As in api.md.
pub async fn create_invite(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<CreateInviteRequest>,
) -> Result<(StatusCode, Json<CreatedInvite>), ApiError> {
    may_invite(&state, &caller)?;
    caller.jwt_not_device()?;
    let created = state
        .accounts
        .create_invite(&acting(&caller), req, &caller.meta)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// `DELETE /v1/me/invites/{invite_id}`.
///
/// # Errors
/// 404 for unknown or foreign invites.
pub async fn revoke_invite(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(invite_id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    may_invite(&state, &caller)?;
    let id: InviteId = invite_id
        .parse()
        .map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    state
        .accounts
        .revoke_invite(&acting(&caller), Some(caller.user_id()), id, &caller.meta)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /v1/flags`: client-visible flags for the caller. The ETag hashes the body, so it covers
/// the caller's context and not only the flags version.
///
/// # Errors
/// 401; 403 `insufficient_scope`.
pub async fn flags(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
) -> Result<Response, ApiError> {
    caller.key_or_jwt(ApiKeyScope::FlagsRead)?;
    let (values, version) = state.flags.client_flags(&caller.who());
    let canonical = serde_json::to_vec(&values).unwrap_or_default();
    let digest = sha2::Sha256::digest(&canonical);
    let short: String = digest.iter().take(8).fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}");
        s
    });
    let etag = format!("\"f-{version}-{short}\"");
    let matches = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let mut response = if matches {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        Json(ClientFlags {
            object: "flags".to_owned(),
            etag: etag.clone(),
            flags: values,
        })
        .into_response()
    };
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    Ok(response)
}
