//! The person's chat settings and memory.

use axum::Json;
use axum::extract::State;
use manthan_db::{ChatSettingsRow, MemoryItemRow, MemorySource};
use manthan_flags::FlagsExt as _;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::MemoryId;
use manthan_protocol::manthan::chat::{ChatSettings, CreateMemory, MemoryItem, UpdateChatSettings};
use manthan_protocol::manthan::common::ListPage;
use manthan_protocol::manthan::me::ThemeChoice;
use serde_json::Value;

use super::{chat_caller, require, text, views};
use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath};
use crate::error::ApiError;

/// Longest custom instructions.
pub const INSTRUCTIONS_CHARS: usize = 1500;
/// Longest memory.
const MEMORY_CHARS: usize = 500;
/// Memories per person.
const MEMORY_ITEMS: usize = 200;

/// The chat settings as the API shows them. `theme` is the account's choice
/// (`/v1/me/preferences`), `system` until the person chooses.
fn settings_view(
    state: &AppState,
    caller: &Caller,
    row: &ChatSettingsRow,
    theme: Option<ThemeChoice>,
    available: super::answer::Available,
) -> ChatSettings {
    let who = caller.who();
    ChatSettings {
        object: "chat_settings".to_owned(),
        memory_enabled: row.memory_enabled,
        custom_instructions: row.custom_instructions.clone(),
        default_model: row
            .settings
            .get("default_model")
            .and_then(Value::as_str)
            .map(str::to_owned),
        available_tools: available.tools,
        connectors: available.connectors,
        retention_seconds: state.flags.chat_retention(&who).as_secs(),
        theme: theme.unwrap_or(ThemeChoice::System).as_str().to_owned(),
    }
}

/// `GET /v1/me/chat-settings`.
///
/// # Errors
/// 403 `feature_disabled`.
pub async fn settings(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ChatSettings>, ApiError> {
    chat_caller(&state, &caller)?;
    let row = state
        .repos
        .chat
        .settings(caller.user_id().uuid(), state.clock.now())
        .await?;
    let theme = crate::me::saved_theme(&state, caller.user_id()).await?;
    let available = super::answer::available_tools(&state, &caller.who()).await;
    Ok(Json(settings_view(&state, &caller, &row, theme, available)))
}

/// `PATCH /v1/me/chat-settings`.
///
/// # Errors
/// 403 `feature_disabled` for custom instructions or memory while their flag is off; 400 for
/// over-long instructions or a model the plan does not allow.
pub async fn update_settings(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(body): ApiJson<UpdateChatSettings>,
) -> Result<Json<ChatSettings>, ApiError> {
    let who = chat_caller(&state, &caller)?;
    let now = state.clock.now();
    let mut row = state
        .repos
        .chat
        .settings(caller.user_id().uuid(), now)
        .await?;
    if let Some(i) = &body.custom_instructions {
        require(
            state.flags.chat_custom_instructions_enabled(&who),
            "chat.custom_instructions.enabled",
        )?;
        row.custom_instructions = text(i, INSTRUCTIONS_CHARS, true, "custom_instructions")?;
    }
    if let Some(on) = body.memory_enabled {
        require(state.flags.chat_memory_enabled(&who), "chat.memory.enabled")?;
        row.memory_enabled = on;
    }
    if let Some(model) = &body.default_model {
        let model = model.trim();
        let map = row.settings.as_object_mut();
        let mut settings = map.cloned().unwrap_or_default();
        if model.is_empty() {
            settings.remove("default_model");
        } else {
            state
                .router
                .resolve_model(model, &who, &caller.principal.user.plan)
                .map_err(|code| ApiError::new(code).param("default_model"))?;
            settings.insert("default_model".to_owned(), Value::String(model.to_owned()));
        }
        row.settings = Value::Object(settings);
    }
    // `theme` is another name for the account's choice (`PATCH /v1/me/preferences`), kept so
    // older clients still work.
    let theme = match &body.theme {
        Some(theme) => Some(ThemeChoice::parse(theme).ok_or_else(|| {
            ApiError::new(ErrorCode::InvalidBody)
                .param("theme")
                .message("theme must be light, dark or system")
        })?),
        None => None,
    };
    row.updated_at = now;
    let row = state.repos.chat.put_settings(row).await?;
    if let Some(theme) = theme {
        let user = caller.user_id().uuid();
        state.repos.users.set_theme(user, theme.as_str()).await?;
    }
    let theme = crate::me::saved_theme(&state, caller.user_id()).await?;
    let available = super::answer::available_tools(&state, &caller.who()).await;
    Ok(Json(settings_view(&state, &caller, &row, theme, available)))
}

/// `GET /v1/me/memory` (`chat.memory.enabled`): newest first.
///
/// # Errors
/// 403 `feature_disabled`.
pub async fn memory(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<ListPage<MemoryItem>>, ApiError> {
    let who = chat_caller(&state, &caller)?;
    require(state.flags.chat_memory_enabled(&who), "chat.memory.enabled")?;
    let rows = state.repos.chat.memory(caller.user_id().uuid()).await?;
    let last = rows.last().map(|m| MemoryId::from_uuid(m.id).to_string());
    Ok(Json(ListPage::new(
        rows.iter().map(views::memory).collect(),
        false,
        last,
    )))
}

/// `POST /v1/me/memory`: something the model should remember.
///
/// # Errors
/// 403 `feature_disabled`; 400 for empty or over-long text, or too many items.
pub async fn remember(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(body): ApiJson<CreateMemory>,
) -> Result<(http::StatusCode, Json<MemoryItem>), ApiError> {
    let who = chat_caller(&state, &caller)?;
    require(state.flags.chat_memory_enabled(&who), "chat.memory.enabled")?;
    let content = text(&body.content, MEMORY_CHARS, false, "content")?;
    if content.is_empty() {
        return Err(ApiError::new(ErrorCode::InvalidBody).param("content"));
    }
    let me = caller.user_id().uuid();
    if state.repos.chat.memory(me).await?.len() >= MEMORY_ITEMS {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("content")
            .message(format!(
                "At most {MEMORY_ITEMS} memories; delete some first."
            )));
    }
    let now = state.clock.now();
    let row = MemoryItemRow {
        id: uuid::Uuid::now_v7(),
        user_id: me,
        content,
        source: MemorySource::User,
        conversation_id: None,
        created_at: now,
        updated_at: now,
    };
    let row = state.repos.chat.add_memory(row).await?;
    Ok((http::StatusCode::CREATED, Json(views::memory(&row))))
}

/// Body of a deletion.
#[derive(Debug, serde::Serialize)]
pub struct Forgotten {
    object: &'static str,
    deleted: u64,
}

/// `DELETE /v1/me/memory/{memory_id}`.
///
/// # Errors
/// 404 for another person's item.
pub async fn forget(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Forgotten>, ApiError> {
    chat_caller(&state, &caller)?;
    let id: MemoryId = id.parse().map_err(|_| ApiError::new(ErrorCode::NotFound))?;
    state
        .repos
        .chat
        .delete_memory(caller.user_id().uuid(), id.uuid())
        .await?;
    Ok(Json(Forgotten {
        object: "memory.deleted",
        deleted: 1,
    }))
}

/// `DELETE /v1/me/memory`: everything. Works also with memory switched off, so a person can
/// always clear what was kept.
///
/// # Errors
/// 403 `features.web_chat_ui` off.
pub async fn forget_all(
    State(state): State<AppState>,
    caller: Caller,
) -> Result<Json<Forgotten>, ApiError> {
    chat_caller(&state, &caller)?;
    let deleted = state
        .repos
        .chat
        .clear_memory(caller.user_id().uuid())
        .await?;
    Ok(Json(Forgotten {
        object: "memory.deleted",
        deleted,
    }))
}
