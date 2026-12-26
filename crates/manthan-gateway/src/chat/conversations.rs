//! Conversations: list and search, create, open, rename, pin, archive, move, delete, export and
//! the artifacts of one.

use std::fmt::Write as _;

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::HeaderMap;
use manthan_db::chat::Reader;
use manthan_db::{ConversationFilter, ConversationPatch, ConversationRow};
use manthan_flags::FlagsExt as _;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{ConversationId, ConversationKind, MessageId, ProjectId};
use manthan_protocol::manthan::chat::{
    Artifact, ChatRole, Conversation, ConversationDetail, ConversationExport, ConversationsDeleted,
    CreateConversation, ExportFormat, UpdateConversation,
};
use manthan_protocol::manthan::common::ListPage;
use serde::Deserialize;

use super::access::{self, Opened};
use super::{chat_caller, require, text, views};
use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath, ApiQuery};
use crate::error::ApiError;
use crate::me::{Paging, list as page_list};

/// Longest title.
pub(crate) const TITLE_CHARS: usize = 200;

pub(crate) fn parse_id(text: &str) -> Result<uuid::Uuid, ApiError> {
    text.parse::<ConversationId>()
        .map(|id| id.uuid())
        .map_err(|_| ApiError::new(ErrorCode::NotFound))
}

/// `?limit=&after=&q=&project_id=&archived=&pinned=&scope=`.
#[derive(Debug, Default, Deserialize)]
pub struct ListQuery {
    /// 1–200, default 50.
    pub limit: Option<u32>,
    /// The `last_id` of the previous page.
    pub after: Option<String>,
    /// Words in the title or the messages (`chat.search.enabled`).
    pub q: Option<String>,
    /// Only this project's chats.
    pub project_id: Option<String>,
    /// Archived chats instead of the others.
    #[serde(default)]
    pub archived: bool,
    /// Pinned chats only.
    #[serde(default)]
    pub pinned: bool,
    /// `org`: every chat made in the org named by `X-Manthan-Org` (owners and admins).
    pub scope: Option<String>,
}

/// `GET /v1/conversations`: own chats (personal ones, or those made in the org named by
/// `X-Manthan-Org`), pinned first, then the most recently changed.
///
/// # Errors
/// 403 `feature_disabled`, `org_role_required`; 400 for bad paging.
pub async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiQuery(query): ApiQuery<ListQuery>,
) -> Result<Json<ListPage<Conversation>>, ApiError> {
    let who = chat_caller(&state, &caller)?;
    let q = match query.q.as_deref().map(str::trim) {
        Some(q) if !q.is_empty() => {
            require(state.flags.chat_search_enabled(&who), "chat.search.enabled")?;
            Some(text(q, 200, false, "q")?)
        }
        _ => None,
    };
    let project_id = match &query.project_id {
        None => None,
        Some(p) => Some(
            p.parse::<ProjectId>()
                .map_err(|_| ApiError::new(ErrorCode::NotFound).param("project_id"))?
                .uuid(),
        ),
    };
    let page = Paging {
        limit: query.limit,
        after: query.after.clone(),
    }
    .request::<ConversationKind>()?;
    let named = access::named_org(&state, &caller, &headers).await?;
    let (reader, org_id, as_admin) = match query.scope.as_deref() {
        Some("org") => {
            let Some((org, role)) = named else {
                return Err(ApiError::new(ErrorCode::InvalidBody)
                    .param("scope")
                    .message("`scope=org` needs the X-Manthan-Org header."));
            };
            if !manthan_auth::org_authz::org_allows(
                role,
                manthan_auth::org_authz::OrgAction::ReadOrgContent,
            ) {
                return Err(ApiError::new(ErrorCode::OrgRoleRequired));
            }
            (Reader::Org(org), Some(org), true)
        }
        None | Some("mine") => (
            Reader::Owner(caller.user_id().uuid()),
            named.map(|(o, _)| o),
            false,
        ),
        Some(_) => {
            return Err(ApiError::new(ErrorCode::InvalidBody)
                .param("scope")
                .message("`scope` must be `mine` or `org`."));
        }
    };
    let filter = ConversationFilter {
        q,
        project_id,
        org_id,
        archived: query.archived,
        pinned_only: query.pinned,
    };
    let rows = state.repos.chat.list(reader, filter, page).await?;
    if as_admin && let Some(org) = org_id {
        access::audit_read(
            &state,
            &caller,
            "org",
            manthan_protocol::ids::OrgId::from_uuid(org).to_string(),
            org,
            "list conversations",
        )
        .await?;
    }
    Ok(Json(page_list(
        rows,
        |r| ConversationId::from_uuid(r.id).to_string(),
        |r| views::conversation(r, as_admin),
    )))
}

/// The model of a new chat: the one asked for, the person's default, or the first model their
/// plan allows.
pub(crate) fn pick_model(
    state: &AppState,
    caller: &Caller,
    asked: Option<&str>,
    default: Option<&str>,
) -> Result<String, ApiError> {
    let who = caller.who();
    let plan = &caller.principal.user.plan;
    for name in [asked, default].into_iter().flatten() {
        match state.router.resolve_model(name, &who, plan) {
            Ok(_) => return Ok(name.to_owned()),
            Err(code) if asked == Some(name) => return Err(ApiError::new(code).param("model")),
            Err(_) => {}
        }
    }
    state
        .router
        .list_models(&who, plan)
        .data
        .into_iter()
        .find(|m| {
            m.manthan.as_ref().is_none_or(|x| {
                x.capabilities.is_empty() || x.capabilities.iter().any(|c| c == "chat")
            })
        })
        .map(|m| m.id)
        .ok_or_else(|| ApiError::new(ErrorCode::ModelNotFound).param("model"))
}

/// `POST /v1/conversations`.
///
/// # Errors
/// 403 `feature_disabled`; 404 for a project or org the caller cannot use.
pub async fn create(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiJson(body): ApiJson<CreateConversation>,
) -> Result<(http::StatusCode, Json<Conversation>), ApiError> {
    let who = chat_caller(&state, &caller)?;
    let org = access::making_in(&state, &caller, &headers, body.org_id.map(|o| o.uuid())).await?;
    let project_id = match body.project_id {
        None => None,
        Some(p) => {
            require(
                state.flags.chat_projects_enabled(&who),
                "chat.projects.enabled",
            )?;
            let project = access::own_project(&state, &caller, p.uuid()).await?;
            if project.org_id != org {
                return Err(ApiError::new(ErrorCode::NotFound).param("project_id"));
            }
            Some(project.id)
        }
    };
    let me = caller.user_id().uuid();
    let settings = state.repos.chat.settings(me, state.clock.now()).await?;
    let default = settings
        .settings
        .get("default_model")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let model = pick_model(&state, &caller, body.model.as_deref(), default.as_deref())?;
    let title = text(
        body.title.as_deref().unwrap_or(""),
        TITLE_CHARS,
        false,
        "title",
    )?;
    let now = state.clock.now();
    let row = ConversationRow {
        id: uuid::Uuid::now_v7(),
        user_id: me,
        org_id: org,
        project_id,
        title,
        model,
        instructions: String::new(),
        pinned: false,
        archived_at: None,
        current_leaf_id: None,
        created_at: now,
        updated_at: now,
    };
    let row = state.repos.chat.create_conversation(row).await?;
    Ok((
        http::StatusCode::CREATED,
        Json(views::conversation(&row, false)),
    ))
}

/// `GET /v1/conversations/{conversation_id}`: the chat with its whole message tree.
///
/// # Errors
/// 404 for anything the caller may not open.
pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<ConversationDetail>, ApiError> {
    chat_caller(&state, &caller)?;
    let (row, opened, reader) =
        access::conversation(&state, &caller, &headers, parse_id(&id)?, "open").await?;
    let messages = state.repos.chat.messages(reader, row.id).await?;
    Ok(Json(ConversationDetail {
        conversation: views::conversation(&row, opened == Opened::AsOrgAdmin),
        messages: messages.iter().map(views::message).collect(),
    }))
}

/// `PATCH /v1/conversations/{conversation_id}`: title, model, pin, archive, project, branch.
///
/// # Errors
/// 404 unless the caller made it and is still a member of its org.
pub async fn update(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<UpdateConversation>,
) -> Result<Json<Conversation>, ApiError> {
    let who = chat_caller(&state, &caller)?;
    let row = access::own_conversation(&state, &caller, parse_id(&id)?).await?;
    let now = state.clock.now();
    let title = match &body.title {
        Some(t) => Some(text(t, TITLE_CHARS, false, "title")?),
        None => None,
    };
    let model = match &body.model {
        Some(m) => Some(pick_model(&state, &caller, Some(m), None)?),
        None => None,
    };
    let project_id = match body.project_id {
        None => None,
        Some(p) => {
            require(
                state.flags.chat_projects_enabled(&who),
                "chat.projects.enabled",
            )?;
            let project = access::own_project(&state, &caller, p.uuid()).await?;
            if project.org_id != row.org_id {
                return Err(ApiError::new(ErrorCode::NotFound).param("project_id"));
            }
            Some(Some(project.id))
        }
    };
    let current_leaf_id = match body.current_leaf_id {
        None => None,
        Some(leaf) => {
            require(
                state.flags.chat_branches_enabled(&who),
                "chat.branches.enabled",
            )?;
            let messages = state
                .repos
                .chat
                .messages(Reader::Owner(row.user_id), row.id)
                .await?;
            if !messages.iter().any(|m| m.id == leaf.uuid()) {
                return Err(ApiError::new(ErrorCode::NotFound).param("current_leaf_id"));
            }
            Some(leaf.uuid())
        }
    };
    let patch = ConversationPatch {
        title,
        model,
        instructions: None,
        pinned: body.pinned,
        archived_at: body.archived.map(|a| a.then_some(now)),
        project_id,
        current_leaf_id,
    };
    let row = state
        .repos
        .chat
        .update_conversation(row.user_id, row.id, patch, now)
        .await?;
    Ok(Json(views::conversation(&row, false)))
}

/// Body of a deleted chat.
#[derive(Debug, serde::Serialize)]
#[allow(clippy::struct_field_names)] // The names are those of the API body.
pub struct Deleted {
    id: String,
    object: &'static str,
    deleted: bool,
}

/// `DELETE /v1/conversations/{conversation_id}`: with its messages, artifacts and links.
///
/// # Errors
/// 404 unless the caller made it and is still a member of its org.
pub async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Deleted>, ApiError> {
    chat_caller(&state, &caller)?;
    let row = access::own_conversation(&state, &caller, parse_id(&id)?).await?;
    crate::cluster::stop_answer(&state, row.id).await;
    state
        .repos
        .chat
        .delete_conversation(row.user_id, row.id)
        .await?;
    Ok(Json(Deleted {
        id: ConversationId::from_uuid(row.id).to_string(),
        object: "conversation.deleted",
        deleted: true,
    }))
}

/// `DELETE /v1/conversations`: every personal chat of the caller. Chats made in an
/// organisation belong to it and stay.
///
/// # Errors
/// 403 `feature_disabled`.
pub async fn delete_all(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ConversationsDeleted>, ApiError> {
    chat_caller(&state, &caller)?;
    let deleted = state
        .repos
        .chat
        .delete_personal_conversations(caller.user_id().uuid())
        .await?;
    Ok(Json(ConversationsDeleted {
        object: "conversations.deleted".to_owned(),
        deleted,
    }))
}

/// `?format=markdown|json`.
#[derive(Debug, Default, Deserialize)]
pub struct ExportQuery {
    /// Default `markdown`.
    pub format: Option<ExportFormat>,
}

fn speaker(role: ChatRole) -> &'static str {
    match role {
        ChatRole::User => "You",
        ChatRole::Assistant => "Assistant",
        ChatRole::System => "Instructions",
        ChatRole::Tool => "Tool",
    }
}

/// The current branch as Markdown.
fn markdown(row: &ConversationRow, path: &[manthan_db::MessageRow]) -> String {
    let title = if row.title.is_empty() {
        "Chat"
    } else {
        row.title.as_str()
    };
    let mut out = format!("# {title}\n\nModel: {}\n", row.model);
    for m in path {
        let text = views::plain_text(&m.content);
        if text.is_empty() {
            continue;
        }
        let _ = write!(out, "\n## {}\n\n{}\n", speaker(views::role(m.role)), text);
    }
    out
}

/// `GET /v1/conversations/{conversation_id}/export` (`chat.export.enabled`): the current
/// branch as Markdown, or the whole tree with artifacts as JSON.
///
/// # Errors
/// 403 `feature_disabled`; 404.
pub async fn export(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
    ApiQuery(query): ApiQuery<ExportQuery>,
) -> Result<Response, ApiError> {
    let who = chat_caller(&state, &caller)?;
    require(state.flags.chat_export_enabled(&who), "chat.export.enabled")?;
    let (row, opened, reader) =
        access::conversation(&state, &caller, &headers, parse_id(&id)?, "export").await?;
    let messages = state.repos.chat.messages(reader, row.id).await?;
    let name = format!("{}", ConversationId::from_uuid(row.id));
    match query.format.unwrap_or(ExportFormat::Markdown) {
        ExportFormat::Markdown => {
            let path = row
                .current_leaf_id
                .map(|leaf| views::path_to(&messages, leaf))
                .unwrap_or_default();
            let headers = [
                (
                    http::header::CONTENT_TYPE,
                    "text/markdown; charset=utf-8".to_owned(),
                ),
                (
                    http::header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{name}.md\""),
                ),
                (http::header::CACHE_CONTROL, "private, no-store".to_owned()),
            ];
            Ok((headers, markdown(&row, &path)).into_response())
        }
        ExportFormat::Json => {
            let artifacts = state.repos.chat.artifacts(reader, row.id).await?;
            let body = ConversationExport {
                object: "conversation.export".to_owned(),
                conversation: views::conversation(&row, opened == Opened::AsOrgAdmin),
                messages: messages.iter().map(views::message).collect(),
                artifacts: artifacts.iter().map(views::artifact).collect(),
            };
            let headers = [(
                http::header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}.json\""),
            )];
            Ok((headers, Json(body)).into_response())
        }
    }
}

/// `GET /v1/conversations/{conversation_id}/artifacts` (`chat.artifacts.enabled`): every
/// version, oldest first.
///
/// # Errors
/// 403 `feature_disabled`; 404.
pub async fn artifacts(
    State(state): State<AppState>,
    headers: HeaderMap,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<ListPage<Artifact>>, ApiError> {
    let who = chat_caller(&state, &caller)?;
    require(
        state.flags.chat_artifacts_enabled(&who),
        "chat.artifacts.enabled",
    )?;
    let (row, _, reader) =
        access::conversation(&state, &caller, &headers, parse_id(&id)?, "artifacts").await?;
    let rows = state.repos.chat.artifacts(reader, row.id).await?;
    let last = rows
        .last()
        .map(|a| manthan_protocol::ids::ArtifactId::from_uuid(a.id).to_string());
    Ok(Json(ListPage::new(
        rows.iter().map(views::artifact).collect(),
        false,
        last,
    )))
}

/// The message id of a path parameter.
pub(crate) fn message_id(text: &str) -> Result<uuid::Uuid, ApiError> {
    text.parse::<MessageId>()
        .map(|id| id.uuid())
        .map_err(|_| ApiError::new(ErrorCode::NotFound))
}

pub(crate) use parse_id as conversation_id;
