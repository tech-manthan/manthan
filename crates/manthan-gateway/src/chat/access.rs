//! Who may open what: live membership for rows made in an organisation, and the reads of org
//! owners and admins, each written to the audit log.

use http::HeaderMap;
use manthan_auth::org_authz::{OrgAction, org_allows};
use manthan_db::chat::Reader;
use manthan_db::{ConversationRow, FileRow, OrgRole, ProjectRow, RepoError};
use manthan_flags::FlagsExt as _;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{OrgId, OrgKind, PublicId};
use serde_json::json;
use uuid::Uuid;

use crate::AppState;
use crate::authz::{Caller, header_text};
use crate::error::ApiError;

/// The organisation named by `X-Manthan-Org` and the caller's live role in it. `None` without
/// the header or while `orgs.enabled` is off.
///
/// # Errors
/// 404 for a bad id, an org that is gone, or one the caller is not a member of.
pub(crate) async fn named_org(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
) -> Result<Option<(Uuid, OrgRole)>, ApiError> {
    if !state.flags.orgs_enabled(&caller.who()) {
        return Ok(None);
    }
    let text = header_text(headers, "x-manthan-org").trim();
    if text.is_empty() {
        return Ok(None);
    }
    let org = text
        .parse::<PublicId<OrgKind>>()
        .map_err(|_| ApiError::new(ErrorCode::NotFound))?
        .uuid();
    let role = role_in(state, org, caller.user_id().uuid())
        .await?
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound))?;
    Ok(Some((org, role)))
}

/// The live role of `user` in `org`, `None` when they are not (or no longer) a member.
pub(crate) async fn role_in(
    state: &AppState,
    org: Uuid,
    user: Uuid,
) -> Result<Option<OrgRole>, ApiError> {
    match state.repos.orgs.membership(org, user).await {
        Ok(m) => Ok(Some(m.role)),
        Err(RepoError::NotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The org whose content the caller may read as owner or admin, from `X-Manthan-Org`.
pub(crate) async fn reading_org(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
) -> Result<Option<Uuid>, ApiError> {
    Ok(named_org(state, caller, headers)
        .await?
        .filter(|(_, role)| org_allows(*role, OrgAction::ReadOrgContent))
        .map(|(org, _)| org))
}

/// A row of the caller's own is usable only while they are still a member of the org it was
/// made in.
async fn still_member(
    state: &AppState,
    caller: &Caller,
    org: Option<Uuid>,
) -> Result<(), ApiError> {
    match org {
        None => Ok(()),
        Some(org) => role_in(state, org, caller.user_id().uuid())
            .await?
            .map(|_| ())
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound)),
    }
}

/// How a row was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Opened {
    /// The caller made it (and is still a member of its org).
    Own,
    /// An owner or admin of its org reads it.
    AsOrgAdmin,
}

/// Writes `org.content.read` for a read of another person's row.
pub(crate) async fn audit_read(
    state: &AppState,
    caller: &Caller,
    kind: &'static str,
    id: String,
    org: Uuid,
    what: &'static str,
) -> Result<(), ApiError> {
    crate::orgs::audit(
        state,
        caller,
        "org.content.read",
        kind,
        id,
        json!({"org_id": OrgId::from_uuid(org).to_string(), "read": what}),
    )
    .await
}

fn not_found(e: RepoError) -> ApiError {
    match e {
        RepoError::NotFound => ApiError::new(ErrorCode::NotFound),
        other => other.into(),
    }
}

/// Opens a conversation for reading. `what` names the read in the audit row (`open`,
/// `export`, ...).
pub(crate) async fn conversation(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    id: Uuid,
    what: &'static str,
) -> Result<(ConversationRow, Opened, Reader), ApiError> {
    let me = caller.user_id().uuid();
    match state.repos.chat.conversation(Reader::Owner(me), id).await {
        Ok(row) => {
            still_member(state, caller, row.org_id).await?;
            return Ok((row, Opened::Own, Reader::Owner(me)));
        }
        Err(RepoError::NotFound) => {}
        Err(e) => return Err(e.into()),
    }
    let Some(org) = reading_org(state, caller, headers).await? else {
        return Err(ApiError::new(ErrorCode::NotFound));
    };
    let row = state
        .repos
        .chat
        .conversation(Reader::Org(org), id)
        .await
        .map_err(not_found)?;
    let public = manthan_protocol::ids::ConversationId::from_uuid(id).to_string();
    audit_read(state, caller, "conversation", public, org, what).await?;
    Ok((row, Opened::AsOrgAdmin, Reader::Org(org)))
}

/// Opens one of the caller's own conversations for a change (send, rename, share, delete).
pub(crate) async fn own_conversation(
    state: &AppState,
    caller: &Caller,
    id: Uuid,
) -> Result<ConversationRow, ApiError> {
    let row = state
        .repos
        .chat
        .conversation(Reader::Owner(caller.user_id().uuid()), id)
        .await
        .map_err(not_found)?;
    still_member(state, caller, row.org_id).await?;
    Ok(row)
}

/// Opens a project for reading.
pub(crate) async fn project(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    id: Uuid,
) -> Result<(ProjectRow, Opened, Reader), ApiError> {
    let me = caller.user_id().uuid();
    match state.repos.chat.project(Reader::Owner(me), id).await {
        Ok(row) => {
            still_member(state, caller, row.org_id).await?;
            return Ok((row, Opened::Own, Reader::Owner(me)));
        }
        Err(RepoError::NotFound) => {}
        Err(e) => return Err(e.into()),
    }
    let Some(org) = reading_org(state, caller, headers).await? else {
        return Err(ApiError::new(ErrorCode::NotFound));
    };
    let row = state
        .repos
        .chat
        .project(Reader::Org(org), id)
        .await
        .map_err(not_found)?;
    let public = manthan_protocol::ids::ProjectId::from_uuid(id).to_string();
    audit_read(state, caller, "project", public, org, "open").await?;
    Ok((row, Opened::AsOrgAdmin, Reader::Org(org)))
}

/// Opens one of the caller's own projects for a change.
pub(crate) async fn own_project(
    state: &AppState,
    caller: &Caller,
    id: Uuid,
) -> Result<ProjectRow, ApiError> {
    let row = state
        .repos
        .chat
        .project(Reader::Owner(caller.user_id().uuid()), id)
        .await
        .map_err(not_found)?;
    still_member(state, caller, row.org_id).await?;
    Ok(row)
}

/// A file through the Files API: the caller's own (while still a member of the org it was
/// uploaded in), or, for an owner or admin naming its org in `X-Manthan-Org`, any file of that
/// org (audited). `writing` refuses the second case.
///
/// # Errors
/// 404 for anything else.
pub(crate) async fn org_file(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    id: Uuid,
    writing: bool,
) -> Result<FileRow, ApiError> {
    match state.repos.files.get(caller.user_id().uuid(), id).await {
        Ok(row) => {
            still_member(state, caller, row.org_id).await?;
            return Ok(row);
        }
        Err(RepoError::NotFound) => {}
        Err(e) => return Err(e.into()),
    }
    if writing {
        return Err(ApiError::new(ErrorCode::NotFound));
    }
    let Some(org) = reading_org(state, caller, headers).await? else {
        return Err(ApiError::new(ErrorCode::NotFound));
    };
    let row = state
        .repos
        .files
        .org_get(org, id)
        .await
        .map_err(not_found)?;
    let public = manthan_protocol::ids::FileId::from_uuid(id).to_string();
    audit_read(state, caller, "file", public, org, "open").await?;
    Ok(row)
}

/// The org a new row is made in: the one named by `X-Manthan-Org` (or the body's `org_id`,
/// which must match it), where the caller may use models.
pub(crate) async fn making_in(
    state: &AppState,
    caller: &Caller,
    headers: &HeaderMap,
    body_org: Option<Uuid>,
) -> Result<Option<Uuid>, ApiError> {
    let named = named_org(state, caller, headers).await?;
    let org = match (named, body_org) {
        (Some((h, _)), Some(b)) if h != b => return Err(ApiError::new(ErrorCode::NotFound)),
        (Some((h, role)), _) => Some((h, role)),
        (None, Some(b)) => {
            if !state.flags.orgs_enabled(&caller.who()) {
                return Err(ApiError::new(ErrorCode::FeatureDisabled).param("orgs.enabled"));
            }
            let role = role_in(state, b, caller.user_id().uuid())
                .await?
                .ok_or_else(|| ApiError::new(ErrorCode::NotFound))?;
            Some((b, role))
        }
        (None, None) => None,
    };
    match org {
        None => Ok(None),
        Some((org, role)) if org_allows(role, OrgAction::UseModels) => Ok(Some(org)),
        Some(_) => Err(ApiError::new(ErrorCode::OrgRoleRequired)),
    }
}
