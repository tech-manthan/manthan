//! Privacy requests a person makes on their own account (`docs/specs/api.md` § Own data):
//! `POST /v1/me/export` (a JSON file of their data) and `POST /v1/me/delete` (deletion and
//! erasure of the account). Each is behind its own flag, off by default.

use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, header};
use manthan_auth::{AttemptDecision, AttemptKey, AttemptPolicy, api_key_view};
use manthan_db::{
    ConversationFilter, OrgRole, PageReq, Reader, RepoError, SessionRow, UsageGroupBy, UsageQuery,
};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{IdentityId, IdpId, OrgId, PasskeyId, SessionId, UserId};
use manthan_protocol::manthan::Role;
use manthan_protocol::time::UnixMillis;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::admin::{audit, begin, entry};
use crate::authz::Caller;
use crate::body::ApiJson;
use crate::chat::views;
use crate::error::ApiError;

/// Exports one person may start per [`EXPORT_WINDOW`]: building one reads all their data.
const EXPORTS_PER_WINDOW: u32 = 5;
/// See [`EXPORTS_PER_WINDOW`].
const EXPORT_WINDOW: Duration = Duration::from_secs(3600);
/// Rows read per page while collecting.
const PAGE: u32 = 200;
/// Session families listed in an export, newest first.
const MAX_SESSIONS: u32 = 1000;

fn require(on: bool, flag: &'static str) -> Result<(), ApiError> {
    if on {
        Ok(())
    } else {
        Err(ApiError::new(ErrorCode::FeatureDisabled).param(flag))
    }
}

fn secs(at: UnixMillis) -> i64 {
    at.as_secs()
}

/// `POST /v1/me/export` (`features.account_export`): everything the server keeps about the
/// caller that is theirs alone, as one JSON file. Never secrets: no password hash, key hash,
/// passkey public key or authenticator secret. Chats, projects and files made in an
/// organisation belong to the organisation and are left out.
///
/// # Errors
/// 403 `feature_disabled`, `api_key_not_allowed`; 429 `too_many_attempts`.
pub async fn export(State(state): State<AppState>, caller: Caller) -> Result<Response, ApiError> {
    caller.jwt()?;
    require(
        state.flags.features_account_export(&EvalContext::default()),
        "features.account_export",
    )?;
    let key = AttemptKey {
        scope: "account_export_user",
        subject: caller.principal.user.id.to_string(),
    };
    let policy = AttemptPolicy::Window {
        max: EXPORTS_PER_WINDOW,
        window: EXPORT_WINDOW,
    };
    if let AttemptDecision::Blocked { retry_after } = state.attempts.check(&key, &policy) {
        return Err(ApiError::new(ErrorCode::TooManyAttempts).retry_after(Some(retry_after)));
    }
    state.attempts.record_failure(&key, &policy);

    let body = collect(&state, &caller).await?;
    let id = caller.user_id().to_string();
    audit(&state, &caller, "user.export", "user", id, json!({})).await?;
    let headers = [
        (
            header::CONTENT_DISPOSITION,
            "attachment; filename=\"account-export.json\"".to_owned(),
        ),
        (header::CACHE_CONTROL, "private, no-store".to_owned()),
    ];
    Ok((headers, Json(body)).into_response())
}

async fn collect(state: &AppState, caller: &Caller) -> Result<Value, ApiError> {
    let user = caller.principal.user.id;
    let repos = &state.repos;
    let now = state.clock.now();

    let profile = state.accounts.user_view(caller.user_id()).await?;

    let sign_in = sign_in(state, user).await?;

    let mut api_keys = Vec::new();
    let mut after = None;
    loop {
        let page = repos
            .api_keys
            .list_for_user(user, PageReq { limit: PAGE, after })
            .await?;
        api_keys.extend(page.items.iter().map(api_key_view));
        match (page.has_more, page.items.last()) {
            (true, Some(last)) => after = Some(last.id),
            _ => break,
        }
    }

    let sessions: Vec<Value> = repos
        .sessions
        .families_of(user, MAX_SESSIONS)
        .await?
        .iter()
        .map(session_view)
        .collect();

    let usage = repos
        .usage
        .aggregate(UsageQuery {
            from: UnixMillis(0),
            to: now,
            group_by: UsageGroupBy::Model,
            user_id: Some(user),
            model_name: None,
            status: None,
            org_id: None,
            team_id: None,
        })
        .await?;

    let orgs: Vec<Value> = repos
        .orgs
        .list_for_user(user)
        .await?
        .iter()
        .map(|(org, role)| {
            json!({
                "id": OrgId::from_uuid(org.id).to_string(),
                "slug": org.slug,
                "name": org.display_name,
                "role": role,
            })
        })
        .collect();

    let (conversations, projects) = chats(state, user).await?;

    let files = personal_files(state, user).await?;
    let memory: Vec<_> = repos
        .chat
        .memory(user)
        .await?
        .iter()
        .map(views::memory)
        .collect();
    let chat_settings = match repos.chat.settings(user, now).await {
        Ok(row) => json!({
            "custom_instructions": row.custom_instructions,
            "memory_enabled": row.memory_enabled,
            "settings": row.settings,
        }),
        Err(RepoError::NotFound) => Value::Null,
        Err(other) => return Err(other.into()),
    };
    let theme = repos.users.theme(user).await.unwrap_or(None);

    Ok(json!({
        "object": "account.export",
        "exported_at": secs(now),
        "user": profile,
        "preferences": {"theme": theme},
        "sign_in": sign_in,
        "api_keys": api_keys,
        "sessions": sessions,
        "usage_by_model": usage,
        "organizations": orgs,
        "conversations": conversations,
        "projects": projects,
        "files": files,
        "memory": memory,
        "chat_settings": chat_settings,
    }))
}

/// Linked provider accounts, passkeys (names and dates only) and whether an authenticator app
/// is set up.
async fn sign_in(state: &AppState, user: uuid::Uuid) -> Result<Value, ApiError> {
    let repos = &state.repos;
    let providers = repos.identity.providers(None).await.unwrap_or_default();
    let identities: Vec<Value> = repos
        .identity
        .identities_of(user)
        .await?
        .iter()
        .map(|r| {
            let provider = providers.iter().find(|p| p.id == r.provider_id);
            json!({
                "id": IdentityId::from_uuid(r.id).to_string(),
                "provider": IdpId::from_uuid(r.provider_id).to_string(),
                "provider_slug": provider.map(|p| p.slug.clone()),
                "provider_name": provider.map(|p| p.display_name.clone()),
                "email": r.email,
                "email_verified": r.email_verified,
                "groups": r.groups,
                "created_at": secs(r.created_at),
                "last_login_at": r.last_login_at.map(secs),
            })
        })
        .collect();
    let passkeys: Vec<Value> = repos
        .identity
        .passkeys_of(user)
        .await?
        .iter()
        .map(|r| {
            json!({
                "id": PasskeyId::from_uuid(r.id).to_string(),
                "name": r.name,
                "created_at": secs(r.created_at),
                "last_used_at": r.last_used_at.map(secs),
            })
        })
        .collect();
    let authenticator_app = match repos.identity.totp(user).await {
        Ok(row) => row.confirmed_at.is_some(),
        Err(RepoError::NotFound) => false,
        Err(other) => return Err(other.into()),
    };

    Ok(json!({
        "identities": identities,
        "passkeys": passkeys,
        "authenticator_app": authenticator_app,
    }))
}

/// Personal conversations (every message and artifact) and projects.
async fn chats(state: &AppState, user: uuid::Uuid) -> Result<(Vec<Value>, Vec<Value>), ApiError> {
    let repos = &state.repos;
    let reader = Reader::Owner(user);
    let mut conversations = Vec::new();
    for archived in [false, true] {
        let mut after = None;
        loop {
            let filter = ConversationFilter {
                archived,
                ..ConversationFilter::default()
            };
            let page = repos
                .chat
                .list(reader, filter, PageReq { limit: PAGE, after })
                .await?;
            for row in &page.items {
                let messages = repos.chat.messages(reader, row.id).await?;
                let artifacts = repos.chat.artifacts(reader, row.id).await?;
                conversations.push(json!({
                    "conversation": views::conversation(row, false),
                    "messages": messages.iter().map(views::message).collect::<Vec<_>>(),
                    "artifacts": artifacts.iter().map(views::artifact).collect::<Vec<_>>(),
                }));
            }
            match (page.has_more, page.items.last()) {
                (true, Some(last)) => after = Some(last.id),
                _ => break,
            }
        }
    }

    let mut projects = Vec::new();
    for archived in [false, true] {
        for row in repos.chat.projects(reader, None, archived).await? {
            let files = repos.chat.project_files(reader, row.id).await?;
            projects.push(json!(views::project(&row, &files)));
        }
    }

    Ok((conversations, projects))
}

/// Metadata of the files the person uploaded outside any organisation.
async fn personal_files(
    state: &AppState,
    user: uuid::Uuid,
) -> Result<Vec<manthan_protocol::openai::files::FileObject>, ApiError> {
    let repos = &state.repos;
    let mut files = Vec::new();
    let mut after = None;
    loop {
        let page = repos
            .files
            .list(user, None, PageReq { limit: PAGE, after })
            .await?;
        files.extend(
            page.items
                .iter()
                .filter(|r| r.org_id.is_none())
                .map(crate::files_api::view),
        );
        match (page.has_more, page.items.last()) {
            (true, Some(last)) => after = Some(last.id),
            _ => break,
        }
    }

    Ok(files)
}

fn session_view(r: &SessionRow) -> Value {
    json!({
        "id": SessionId::from_uuid(r.family_id).to_string(),
        "client_kind": r.client_kind,
        "user_agent": r.user_agent,
        "ip": r.ip,
        "created_at": secs(r.created_at),
        "expires_at": secs(r.family_expires_at),
        "revoked_at": r.revoked_at.map(secs),
    })
}

/// Body of `POST /v1/me/delete`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeleteAccountRequest {
    /// The account's email address, typed again.
    pub confirm: String,
    /// Needed unless the person signed in within `auth.session.reauth_window`.
    #[serde(default)]
    pub current_password: Option<String>,
}

/// `POST /v1/me/delete` (`features.account_delete`): the person deletes their own account.
/// After the checks (a recent sign-in or the password, the typed address, not the last owner
/// of an organisation, not the last admin), the account is soft-deleted with its sessions and
/// keys revoked (audited `user.delete`), their personal chats, projects and files are
/// deleted, and the account is erased as an admin's erasure does (audited `user.anonymise`).
/// Usage history stays, without the person's details. Clears the session cookies.
///
/// # Errors
/// 403 `feature_disabled`, `api_key_not_allowed`, `device_session_not_allowed`,
/// `reauthentication_required`; 401 `invalid_credentials`; 400 `invalid_body` (`confirm`);
/// 409 `last_owner`; 422 `invalid_state_change` for the last active admin.
pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(req): ApiJson<DeleteAccountRequest>,
) -> Result<Response, ApiError> {
    caller.jwt_not_device()?;
    require(
        state.flags.features_account_delete(&EvalContext::default()),
        "features.account_delete",
    )?;
    let user = caller.principal.user.id;
    let row = state.repos.users.get(user).await?;
    if !req.confirm.trim().eq_ignore_ascii_case(row.email.trim()) {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("confirm")
            .message("Type the account's email address to confirm."));
    }
    state
        .accounts
        .confirm_recent_login(&caller.principal, req.current_password, &caller.meta)
        .await?;

    let mut sole = Vec::new();
    for (org, role) in state.repos.orgs.list_for_user(user).await? {
        if role == OrgRole::Owner && state.repos.orgs.count_owners(org.id).await? <= 1 {
            sole.push(org.display_name);
        }
    }
    if !sole.is_empty() {
        return Err(ApiError::new(ErrorCode::LastOwner).message(format!(
            "You are the only owner of {}. Make someone else an owner, or delete the organisation, first.",
            sole.join(", ")
        )));
    }
    if row.role == Role::Admin && state.repos.users.count_active_admins().await? <= 1 {
        return Err(ApiError::new(ErrorCode::InvalidStateChange)
            .message("The last active admin cannot delete their account."));
    }

    // Revokes sessions and keys, and tells the credential caches, before anything is removed.
    state
        .accounts
        .delete_own_account(&caller.principal, &caller.meta)
        .await?;
    remove_personal_data(&state, user).await?;
    let mut work = begin(&state).await?;
    match work.anonymise_user(user, state.clock.now()).await {
        Err(RepoError::Conflict("last_admin")) => {
            return Err(ApiError::new(ErrorCode::InvalidStateChange)
                .message("The last active admin cannot delete their account."));
        }
        other => other?,
    }
    let target = UserId::from_uuid(user).to_string();
    work.audit(entry(
        &state,
        &caller,
        "user.anonymise",
        "user",
        target,
        json!({"self_service": true}),
    ))
    .await?;
    work.commit().await?;

    let mut response = StatusCode::NO_CONTENT.into_response();
    for cookie in crate::auth_routes::clear_cookies(&state) {
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
    Ok(response)
}

/// Personal chats (with their messages, artifacts and share links), projects and files with
/// their bytes. What was made in an organisation stays with the organisation.
async fn remove_personal_data(state: &AppState, user: uuid::Uuid) -> Result<(), ApiError> {
    let repos = &state.repos;
    repos.chat.delete_personal_conversations(user).await?;
    let reader = Reader::Owner(user);
    for archived in [false, true] {
        for project in repos.chat.projects(reader, None, archived).await? {
            match repos.chat.delete_project(user, project.id).await {
                Ok(()) | Err(RepoError::NotFound) => {}
                Err(other) => return Err(other.into()),
            }
        }
    }
    // Collected first, so deleting does not move the pages.
    let mut ids = Vec::new();
    let mut after = None;
    loop {
        let page = repos
            .files
            .list(user, None, PageReq { limit: PAGE, after })
            .await?;
        ids.extend(
            page.items
                .iter()
                .filter(|r| r.org_id.is_none())
                .map(|r| r.id),
        );
        match (page.has_more, page.items.last()) {
            (true, Some(last)) => after = Some(last.id),
            _ => break,
        }
    }
    for id in ids {
        delete_file(state, user, id).await?;
    }
    Ok(())
}

async fn delete_file(state: &AppState, user: uuid::Uuid, id: uuid::Uuid) -> Result<(), ApiError> {
    match state.repos.files.delete(user, id).await {
        Ok(row) => {
            if let Err(error) = state.files.delete(&row.storage_key).await {
                // The row is gone, so nobody can read it; the sweep cannot find it either.
                tracing::warn!(%error, "file bytes not deleted");
            }
            Ok(())
        }
        Err(RepoError::NotFound) => Ok(()),
        Err(other) => Err(other.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delete_body_takes_only_its_fields() {
        let ok: DeleteAccountRequest =
            serde_json::from_value(json!({"confirm": "a@b.test"})).unwrap();
        assert_eq!(ok.current_password, None);
        assert!(
            serde_json::from_value::<DeleteAccountRequest>(json!({"confirm": "x", "force": true}))
                .is_err()
        );
        assert!(serde_json::from_value::<DeleteAccountRequest>(json!({})).is_err());
    }

    #[test]
    fn a_session_shows_no_token() {
        let row = SessionRow {
            id: uuid::Uuid::now_v7(),
            family_id: uuid::Uuid::now_v7(),
            user_id: uuid::Uuid::now_v7(),
            token_hash: "secret-hash".to_owned(),
            parent_id: None,
            client_kind: manthan_db::ClientKind::Browser,
            user_agent: "ua".to_owned(),
            ip: "192.0.2.1".to_owned(),
            auth_time: UnixMillis(0),
            created_at: UnixMillis(1000),
            expires_at: UnixMillis(2000),
            family_expires_at: UnixMillis(3000),
            last_used_at: None,
            rotated_at: None,
            revoked_at: None,
            revoked_reason: None,
        };
        let view = session_view(&row);
        assert!(!view.to_string().contains("secret-hash"));
        assert_eq!(view["expires_at"], 3);
    }
}
