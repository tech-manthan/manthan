//! Projects (`chat.projects.enabled`): chats with shared instructions and files.

use axum::Json;
use axum::extract::State;
use http::HeaderMap;
use manthan_db::chat::Reader;
use manthan_db::{ProjectPatch, ProjectRow};
use manthan_flags::{EvalContext, FlagsExt as _};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{FileId, ProjectId};
use manthan_protocol::manthan::chat::{AddProjectFile, CreateProject, Project, UpdateProject};
use manthan_protocol::manthan::common::ListPage;
use serde::Deserialize;

use super::{access, chat_caller, require, text, views};
use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;

const NAME_CHARS: usize = 100;
const INSTRUCTIONS_CHARS: usize = 8000;
const FILES: usize = 50;

fn enabled(state: &AppState, caller: &Caller) -> Result<EvalContext, ApiError> {
    let who = chat_caller(state, caller)?;
    require(
        state.flags.chat_projects_enabled(&who),
        "chat.projects.enabled",
    )?;
    Ok(who)
}

fn parse_id(text: &str) -> Result<uuid::Uuid, ApiError> {
    text.parse::<ProjectId>()
        .map(|id| id.uuid())
        .map_err(|_| ApiError::new(ErrorCode::NotFound))
}

async fn view(state: &AppState, row: &ProjectRow, reader: Reader) -> Result<Project, ApiError> {
    let files = state.repos.chat.project_files(reader, row.id).await?;
    Ok(views::project(row, &files))
}

/// `?archived=&scope=`.
#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    /// Archived projects instead.
    #[serde(default)]
    pub archived: bool,
    /// `org`: every project of the org named by `X-Manthan-Org` (owners and admins).
    pub scope: Option<String>,
}

/// `GET /v1/projects`: own projects, personal or of the org named by `X-Manthan-Org`.
///
/// # Errors
/// 403 `feature_disabled`, `org_role_required`.
pub async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiQuery(query): ApiQuery<ListQuery>,
) -> Result<Json<ListPage<Project>>, ApiError> {
    enabled(&state, &caller)?;
    let named = access::named_org(&state, &caller, &headers).await?;
    let reader = match query.scope.as_deref() {
        Some("org") => {
            let org = access::reading_org(&state, &caller, &headers)
                .await?
                .ok_or_else(|| ApiError::new(ErrorCode::OrgRoleRequired))?;
            access::audit_read(
                &state,
                &caller,
                "org",
                manthan_protocol::ids::OrgId::from_uuid(org).to_string(),
                org,
                "list projects",
            )
            .await?;
            Reader::Org(org)
        }
        _ => Reader::Owner(caller.user_id().uuid()),
    };
    let rows = state
        .repos
        .chat
        .projects(reader, named.map(|(o, _)| o), query.archived)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(view(&state, row, reader).await?);
    }
    let last = rows.last().map(|p| ProjectId::from_uuid(p.id).to_string());
    Ok(Json(ListPage::new(out, false, last)))
}

/// `POST /v1/projects`.
///
/// # Errors
/// 403 `feature_disabled`; 400 for a bad name.
pub async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(body): ApiJson<CreateProject>,
) -> Result<(http::StatusCode, Json<Project>), ApiError> {
    enabled(&state, &caller)?;
    let org = access::making_in(&state, &caller, &headers, body.org_id.map(|o| o.uuid())).await?;
    let name = text(&body.name, NAME_CHARS, false, "name")?;
    if name.is_empty() {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("name")
            .message("A project needs a name."));
    }
    let instructions = text(
        body.instructions.as_deref().unwrap_or(""),
        INSTRUCTIONS_CHARS,
        true,
        "instructions",
    )?;
    let now = state.clock.now();
    let row = ProjectRow {
        id: uuid::Uuid::now_v7(),
        user_id: caller.user_id().uuid(),
        org_id: org,
        name,
        instructions,
        archived_at: None,
        created_at: now,
        updated_at: now,
    };
    let row = state.repos.chat.create_project(row).await?;
    Ok((http::StatusCode::CREATED, Json(views::project(&row, &[]))))
}

/// `GET /v1/projects/{project_id}`.
///
/// # Errors
/// 404 for anything the caller may not open.
pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Project>, ApiError> {
    enabled(&state, &caller)?;
    let (row, _, reader) = access::project(&state, &caller, &headers, parse_id(&id)?).await?;
    Ok(Json(view(&state, &row, reader).await?))
}

/// `PATCH /v1/projects/{project_id}`.
///
/// # Errors
/// 404 unless the caller made it and is still a member of its org.
pub async fn update(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<UpdateProject>,
) -> Result<Json<Project>, ApiError> {
    enabled(&state, &caller)?;
    let row = access::own_project(&state, &caller, parse_id(&id)?).await?;
    let name = match &body.name {
        Some(n) => {
            let n = text(n, NAME_CHARS, false, "name")?;
            if n.is_empty() {
                return Err(ApiError::new(ErrorCode::InvalidBody).param("name"));
            }
            Some(n)
        }
        None => None,
    };
    let instructions = match &body.instructions {
        Some(i) => Some(text(i, INSTRUCTIONS_CHARS, true, "instructions")?),
        None => None,
    };
    let patch = ProjectPatch {
        name,
        instructions,
        archived_at: None,
    };
    let row = state
        .repos
        .chat
        .update_project(row.user_id, row.id, patch, state.clock.now())
        .await?;
    Ok(Json(view(&state, &row, Reader::Owner(row.user_id)).await?))
}

/// Body of a deleted project.
#[derive(Debug, serde::Serialize)]
#[allow(clippy::struct_field_names)] // The names are those of the API body.
pub struct Deleted {
    id: String,
    object: &'static str,
    deleted: bool,
}

/// `DELETE /v1/projects/{project_id}`: its chats stay, outside any project.
///
/// # Errors
/// 404 unless the caller made it and is still a member of its org.
pub async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Deleted>, ApiError> {
    enabled(&state, &caller)?;
    let row = access::own_project(&state, &caller, parse_id(&id)?).await?;
    state.repos.chat.delete_project(row.user_id, row.id).await?;
    Ok(Json(Deleted {
        id: ProjectId::from_uuid(row.id).to_string(),
        object: "project.deleted",
        deleted: true,
    }))
}

/// `POST /v1/projects/{project_id}/files`: one of the caller's uploads (Files API).
///
/// # Errors
/// 404 for a project or file the caller may not change.
pub async fn add_file(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<AddProjectFile>,
) -> Result<Json<Project>, ApiError> {
    let who = enabled(&state, &caller)?;
    require(
        state.flags.chat_uploads_enabled(&who),
        "chat.uploads.enabled",
    )?;
    let row = access::own_project(&state, &caller, parse_id(&id)?).await?;
    let file = access::org_file(
        &state,
        &caller,
        &HeaderMap::new(),
        body.file_id.uuid(),
        true,
    )
    .await
    .map_err(|e| e.param("file_id"))?;
    if file.org_id != row.org_id {
        return Err(ApiError::new(ErrorCode::NotFound).param("file_id"));
    }
    let reader = Reader::Owner(row.user_id);
    if state.repos.chat.project_files(reader, row.id).await?.len() >= FILES {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("file_id")
            .message(format!("A project holds at most {FILES} files.")));
    }
    state
        .repos
        .chat
        .add_project_file(row.user_id, row.id, file.id, state.clock.now())
        .await?;
    Ok(Json(view(&state, &row, reader).await?))
}

/// `DELETE /v1/projects/{project_id}/files/{file_id}`: the file stays in the Files API.
///
/// # Errors
/// 404 unless the caller made the project and is still a member of its org.
pub async fn remove_file(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((id, file)): ApiPath<(String, String)>,
) -> Result<Json<Project>, ApiError> {
    enabled(&state, &caller)?;
    let row = access::own_project(&state, &caller, parse_id(&id)?).await?;
    let file: FileId = file
        .parse()
        .map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    state
        .repos
        .chat
        .remove_project_file(row.user_id, row.id, file.uuid())
        .await?;
    Ok(Json(view(&state, &row, Reader::Owner(row.user_id)).await?))
}
