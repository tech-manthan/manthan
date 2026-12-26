//! Sending a message and writing the answer.
//!
//! The request is checked and admitted like any model request (the person's plan, the org's
//! plan and budget, rate limits, the queue). Then the person's message and an empty answer are
//! stored, and a task writes the answer: it streams `conversation` events to the client while
//! one is listening, keeps going when the client leaves (the answer is stored either way), and
//! ends when the model is done, when `stop` is called, at the request time limit, or at
//! shutdown. The server's own tools (`web_search`, `fetch_page`) run inside that task, at most
//! [`TOOL_ROUNDS`] rounds per answer.

use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures::StreamExt as _;
use http::{HeaderMap, HeaderValue};
use manthan_backends::{Backend, BackendRequestCtx};
use manthan_db::UsageEndpoint;
use manthan_db::chat::Reader;
use manthan_db::{
    ArtifactRow, ConversationPatch, ConversationRow, MessageFinish, MessageRole, MessageRow,
    MessageStatus,
};
use manthan_flags::{EvalContext, FlagsExt as _, WebSearchKind};
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::{FileId, MessageId, OrgId};
use manthan_protocol::manthan::chat::{
    ConversationDetail, ConversationEvent, ConversationEventKind, RegenerateMessage, SendMessage,
};
use manthan_protocol::manthan::connectors::{
    ChatConnector, ToolApproval, ToolApprovalResult, ToolDecision,
};
use manthan_protocol::openai::{ChatCompletionRequest, FinishReason, Tool, Usage};
use manthan_router::QueueTicket;
use manthan_telemetry::DisconnectPhase;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::conversations::{conversation_id, message_id, pick_model};
use super::{Running, access, chat_caller, files, mcp, require, run_code, tools, views};
use crate::AppState;
use crate::authz::Caller;
use crate::body::{ApiJson, ApiPath};
use crate::error::ApiError;
use crate::usage::Recorder;
use crate::v1::{self, Ask};

/// Model calls with tools offered, per answer; the next call is made without tools.
pub const TOOL_ROUNDS: usize = 3;
/// Longest message text.
const MESSAGE_CHARS: usize = 60_000;
/// Files per message.
const MAX_FILES: usize = 10;
/// Share of the context the history may fill; the rest is left for the answer.
const HISTORY_SHARE: u32 = 3;

// --- the person's message ------------------------------------------------------------------------

/// The text of a message body: a string, or parts of which only `text` parts are kept.
fn message_text(content: &Value) -> Result<String, ApiError> {
    let bad = || {
        ApiError::new(ErrorCode::InvalidBody)
            .param("content")
            .message("`content` must be text or a list of text parts.")
    };
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let mut out = Vec::new();
            for part in parts {
                match (part.get("type").and_then(Value::as_str), part.get("text")) {
                    (Some("text"), Some(Value::String(t))) => out.push(t.clone()),
                    _ => return Err(bad()),
                }
            }
            out.join("\n")
        }
        _ => return Err(bad()),
    };
    let text = super::text(&text, MESSAGE_CHARS, true, "content")?;
    if text.is_empty() {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("content")
            .message("The message is empty."));
    }
    Ok(text)
}

/// What the person can turn on now.
pub(crate) struct Available {
    /// Tool names for `tools` (`web_search`, `fetch_page`, `run_code`, `mcp:<name>`).
    pub(crate) tools: Vec<String>,
    /// The connectors among them.
    pub(crate) connectors: Vec<ChatConnector>,
}

/// The connectors this person may use now: `chat.tools.mcp.enabled` is on, the connector is
/// enabled, allows their plan and role, and listed tools at its last test.
pub(crate) async fn usable_connectors(
    state: &AppState,
    who: &EvalContext,
) -> Vec<manthan_db::ConnectorRow> {
    if !state.flags.chat_tools_mcp_enabled(who) {
        return Vec::new();
    }
    match state.repos.connectors.list().await {
        Ok(rows) => rows
            .into_iter()
            .filter(|r| {
                r.enabled
                    && mcp::ConnectorSettings::of(r).allows(who)
                    && !mcp::tools_of(r).is_empty()
            })
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "connectors not read");
            Vec::new()
        }
    }
}

/// The tools the person can turn on, each allowed by its flag and set up on this server.
pub(crate) async fn available_tools(state: &AppState, who: &EvalContext) -> Available {
    let mut tools = Vec::new();
    if state.flags.chat_tools_web_search_enabled(who)
        && state.flags.web_search_provider(who) != WebSearchKind::Off
        && state.chat.search.is_some()
    {
        tools.push(tools::WEB_SEARCH.to_owned());
    }
    if state.flags.chat_tools_fetch_page_enabled(who) {
        tools.push(tools::FETCH_PAGE.to_owned());
    }
    if state.flags.chat_tools_run_code_enabled(who) && state.chat.code.is_some() {
        tools.push(run_code::RUN_CODE.to_owned());
    }
    let mut connectors = Vec::new();
    for row in usable_connectors(state, who).await {
        tools.push(format!("mcp:{}", row.name));
        connectors.push(ChatConnector {
            tools: u32::try_from(mcp::tools_of(&row).len()).unwrap_or(u32::MAX),
            name: row.name,
            title: row.title,
        });
    }
    Available { tools, connectors }
}

async fn chosen_tools(
    state: &AppState,
    who: &EvalContext,
    asked: &[String],
) -> Result<Vec<String>, ApiError> {
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let available = available_tools(state, who).await.tools;
    let mut out: Vec<String> = Vec::new();
    for name in asked {
        if !available.contains(name) {
            let flag = match name.as_str() {
                tools::WEB_SEARCH => "chat.tools.web_search.enabled",
                tools::FETCH_PAGE => "chat.tools.fetch_page.enabled",
                run_code::RUN_CODE => "chat.tools.run_code.enabled",
                "mcp" => "chat.tools.mcp.enabled",
                n if n.starts_with("mcp:") && !state.flags.chat_tools_mcp_enabled(who) => {
                    "chat.tools.mcp.enabled"
                }
                _ => {
                    return Err(ApiError::new(ErrorCode::InvalidBody)
                        .param("tools")
                        .message(format!("There is no tool `{name}`.")));
                }
            };
            return Err(ApiError::new(ErrorCode::FeatureDisabled).param(flag));
        }
        if !out.contains(name) {
            out.push(name.clone());
        }
    }
    Ok(out)
}

/// `POST /v1/conversations/{conversation_id}/messages`: adds the person's message and writes
/// the answer, streamed as `conversation` events unless `stream` is `false`.
///
/// # Errors
/// 404 unless the caller made the chat and is still a member of its org; 403
/// `feature_disabled` for a switched-off feature; the model request errors of api.md.
pub async fn send(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
    ApiJson(body): ApiJson<SendMessage>,
) -> Result<Response, ApiError> {
    let who = chat_caller(&state, &caller)?;
    let conv = access::own_conversation(&state, &caller, conversation_id(&id)?).await?;
    let all = state
        .repos
        .chat
        .messages(Reader::Owner(conv.user_id), conv.id)
        .await?;
    let parent = match body.parent_id {
        None => conv.current_leaf_id,
        Some(None) => {
            // A new first message: an edit of the first one, unless the chat is still empty.
            if conv.current_leaf_id.is_some() {
                require(
                    state.flags.chat_branches_enabled(&who),
                    "chat.branches.enabled",
                )?;
            }
            None
        }
        Some(Some(p)) => {
            let p = p.uuid();
            if !all.iter().any(|m| m.id == p) {
                return Err(ApiError::new(ErrorCode::NotFound).param("parent_id"));
            }
            if Some(p) != conv.current_leaf_id {
                require(
                    state.flags.chat_branches_enabled(&who),
                    "chat.branches.enabled",
                )?;
            }
            Some(p)
        }
    };
    let text = message_text(&body.content)?;
    let mut parts = vec![json!({"type": "text", "text": text})];
    if !body.file_ids.is_empty() {
        require(
            state.flags.chat_uploads_enabled(&who),
            "chat.uploads.enabled",
        )?;
        if body.file_ids.len() > MAX_FILES {
            return Err(ApiError::new(ErrorCode::InvalidBody)
                .param("file_ids")
                .message(format!("At most {MAX_FILES} files per message.")));
        }
        for file in &body.file_ids {
            let row = access::org_file(&state, &caller, &HeaderMap::new(), file.uuid(), true)
                .await
                .map_err(|e| e.param("file_ids"))?;
            if row.org_id != conv.org_id {
                return Err(ApiError::new(ErrorCode::NotFound).param("file_ids"));
            }
            parts.push(files::part(&row));
        }
    }
    let tools = chosen_tools(&state, &who, &body.tools).await?;
    let model = pick_model(&state, &caller, body.model.as_deref(), Some(&conv.model))?;
    let now = state.clock.now();
    let user = MessageRow {
        id: uuid::Uuid::now_v7(),
        conversation_id: conv.id,
        parent_id: parent,
        role: MessageRole::User,
        content: Value::Array(parts),
        model: None,
        status: MessageStatus::Complete,
        error_code: None,
        prompt_tokens: 0,
        completion_tokens: 0,
        finish_reason: None,
        created_at: now,
    };
    let mut history = parent.map(|p| views::path_to(&all, p)).unwrap_or_default();
    history.push(user.clone());
    let title = conv
        .title
        .is_empty()
        .then(|| text.chars().take(60).collect::<String>().trim().to_owned());
    let effort = effort(&state, &who, body.reasoning_effort.as_deref())?;
    let start = Start {
        conv,
        effort,
        history,
        new_user: Some(user),
        model,
        tools,
        stream: body.stream.unwrap_or(true),
        title,
    };
    answer(state, caller, who, start).await
}

/// `POST /v1/conversations/{conversation_id}/messages/{message_id}/regenerate`
/// (`chat.branches.enabled`): a new answer next to an earlier one.
///
/// # Errors
/// As for sending; 404 for a message that is not an answer of this chat.
pub async fn regenerate(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((id, message)): ApiPath<(String, String)>,
    ApiJson(body): ApiJson<RegenerateMessage>,
) -> Result<Response, ApiError> {
    let who = chat_caller(&state, &caller)?;
    require(
        state.flags.chat_branches_enabled(&who),
        "chat.branches.enabled",
    )?;
    let conv = access::own_conversation(&state, &caller, conversation_id(&id)?).await?;
    let all = state
        .repos
        .chat
        .messages(Reader::Owner(conv.user_id), conv.id)
        .await?;
    let target = message_id(&message)?;
    let old = all
        .iter()
        .find(|m| m.id == target && m.role == MessageRole::Assistant)
        .ok_or_else(|| ApiError::new(ErrorCode::NotFound))?;
    let Some(parent) = old.parent_id else {
        return Err(ApiError::new(ErrorCode::NotFound));
    };
    let model = pick_model(
        &state,
        &caller,
        body.model.as_deref(),
        old.model.as_deref().or(Some(&conv.model)),
    )?;
    let history = views::path_to(&all, parent);
    let effort = effort(&state, &who, body.reasoning_effort.as_deref())?;
    let start = Start {
        conv,
        effort,
        history,
        new_user: None,
        model,
        tools: Vec::new(),
        stream: body.stream.unwrap_or(true),
        title: None,
    };
    answer(state, caller, who, start).await
}

/// Body of `stop`.
#[derive(Debug, serde::Serialize)]
pub struct Stopped {
    object: &'static str,
    stopped: bool,
}

/// `POST /v1/conversations/{conversation_id}/stop`: ends the answer being written. What was
/// written so far is kept, with state `stopped`.
///
/// # Errors
/// 404 unless the caller made the chat and is still a member of its org.
pub async fn stop(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath(id): ApiPath<String>,
) -> Result<Json<Stopped>, ApiError> {
    chat_caller(&state, &caller)?;
    let conv = access::own_conversation(&state, &caller, conversation_id(&id)?).await?;
    Ok(Json(Stopped {
        object: "conversation.stop",
        stopped: crate::cluster::stop_answer(&state, conv.id).await,
    }))
}

/// `POST /v1/conversations/{conversation_id}/tool-calls/{call_id}/approval`: the person allows
/// or denies a tool call that waits in the answer being written.
///
/// # Errors
/// 404 unless the caller made the chat and is still a member of its org.
pub async fn approve(
    State(state): State<AppState>,
    caller: Caller,
    ApiPath((id, call)): ApiPath<(String, String)>,
    ApiJson(body): ApiJson<ToolApproval>,
) -> Result<Json<ToolApprovalResult>, ApiError> {
    chat_caller(&state, &caller)?;
    let conv = access::own_conversation(&state, &caller, conversation_id(&id)?).await?;
    let allow = body.decision == ToolDecision::Allow;
    Ok(Json(ToolApprovalResult {
        object: "tool_call.approval".to_owned(),
        accepted: state.chat.approve(conv.id, &call, allow),
    }))
}

// --- admission -----------------------------------------------------------------------------------

struct Start {
    conv: ConversationRow,
    /// `reasoning_effort` for the model, when the caller sees thinking.
    effort: Option<String>,
    /// Oldest first, ending with the message being answered.
    history: Vec<MessageRow>,
    /// The person's message, stored once the request is admitted.
    new_user: Option<MessageRow>,
    model: String,
    tools: Vec<String>,
    stream: bool,
    title: Option<String>,
}

/// The thinking level asked for: `low`, `medium` or `high`, used only while the caller sees
/// thinking (`features.reasoning_content`); otherwise left out.
fn effort(
    state: &AppState,
    who: &EvalContext,
    asked: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let Some(asked) = asked else {
        return Ok(None);
    };
    if !matches!(asked, "low" | "medium" | "high") {
        return Err(ApiError::new(ErrorCode::InvalidBody)
            .param("reasoning_effort")
            .message("reasoning_effort must be low, medium or high"));
    }
    Ok(state
        .flags
        .features_reasoning_content(who)
        .then(|| asked.to_owned()))
}

fn estimate(text: &str) -> u32 {
    u32::try_from(text.len().div_ceil(4))
        .unwrap_or(u32::MAX)
        .saturating_add(4)
}

/// Instructions for the model: the person's own, the project's, memory, artifacts.
async fn instructions(
    state: &AppState,
    who: &EvalContext,
    conv: &ConversationRow,
) -> Result<String, ApiError> {
    let mut out: Vec<String> = Vec::new();
    let settings = state
        .repos
        .chat
        .settings(conv.user_id, state.clock.now())
        .await?;
    if state.flags.chat_custom_instructions_enabled(who) && !settings.custom_instructions.is_empty()
    {
        out.push(format!(
            "The person you help wrote these instructions for you:\n{}",
            settings.custom_instructions
        ));
    }
    if state.flags.chat_projects_enabled(who)
        && let Some(project) = conv.project_id
    {
        let reader = Reader::Owner(conv.user_id);
        if let Ok(p) = state.repos.chat.project(reader, project).await {
            if !p.instructions.is_empty() {
                out.push(format!(
                    "Instructions of the project `{}`:\n{}",
                    p.name, p.instructions
                ));
            }
            for file in state.repos.chat.project_files(reader, project).await? {
                if let Ok(row) = state.repos.files.get(conv.user_id, file).await {
                    let part = files::for_model(state, &row, false).await;
                    if let Some(t) = part.get("text").and_then(Value::as_str) {
                        out.push(t.to_owned());
                    }
                }
            }
        }
    }
    if state.flags.chat_memory_enabled(who) && settings.memory_enabled {
        let items = state.repos.chat.memory(conv.user_id).await?;
        if !items.is_empty() {
            let list: Vec<String> = items.iter().map(|m| format!("- {}", m.content)).collect();
            out.push(format!(
                "Things the person asked you to remember:\n{}",
                list.join("\n")
            ));
        }
    }
    if state.flags.chat_artifacts_enabled(who) {
        out.push(
            "When you write a whole file, page, document, SVG image or Mermaid diagram, put it in \
             a fenced code block with its language, so it opens in the side panel."
                .to_owned(),
        );
    }
    Ok(out.join("\n\n"))
}

/// The model's messages: instructions, then the history (files read again), the oldest
/// dropped first when it does not fit `budget` tokens.
async fn model_messages(
    state: &AppState,
    conv: &ConversationRow,
    system: &str,
    history: &[MessageRow],
    vision: bool,
    budget: u32,
) -> (Vec<Value>, String) {
    let mut turns: Vec<(Value, String)> = Vec::new();
    for m in history {
        let (role, parts, text) = match m.role {
            MessageRole::User => {
                let mut parts = Vec::new();
                let mut text = String::new();
                for part in m.content.as_array().into_iter().flatten() {
                    match part.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            let t = part.get("text").and_then(Value::as_str).unwrap_or_default();
                            text.push_str(t);
                            text.push('\n');
                            parts.push(json!({"type": "text", "text": t}));
                        }
                        Some("file") => {
                            let id = part
                                .get("file_id")
                                .and_then(Value::as_str)
                                .and_then(|s| s.parse::<FileId>().ok());
                            let row = match id {
                                Some(id) => {
                                    state.repos.files.get(conv.user_id, id.uuid()).await.ok()
                                }
                                None => None,
                            };
                            let for_model = match row {
                                Some(row) => files::for_model(state, &row, vision).await,
                                None => {
                                    json!({"type": "text", "text": "[An attached file is no longer available]"})
                                }
                            };
                            if let Some(t) = for_model.get("text").and_then(Value::as_str) {
                                text.push_str(t);
                                text.push('\n');
                            }
                            parts.push(for_model);
                        }
                        _ => {}
                    }
                }
                ("user", Value::Array(parts), text)
            }
            MessageRole::Assistant => {
                let t = views::plain_text(&m.content);
                if t.is_empty() {
                    continue;
                }
                ("assistant", Value::String(t.clone()), t)
            }
            MessageRole::System | MessageRole::Tool => continue,
        };
        turns.push((json!({"role": role, "content": parts}), text));
    }
    let mut used = estimate(system);
    let mut keep = turns.len();
    for (i, (_, text)) in turns.iter().enumerate().rev() {
        let cost = estimate(text);
        // The newest message always goes, so an over-long one gets the context error.
        if i + 1 < turns.len() && used.saturating_add(cost) > budget {
            break;
        }
        used = used.saturating_add(cost);
        keep = i;
    }
    let mut messages = Vec::new();
    let mut all_text = String::new();
    if !system.is_empty() {
        messages.push(json!({"role": "system", "content": system}));
        all_text.push_str(system);
        all_text.push('\n');
    }
    for (message, text) in turns.into_iter().skip(keep) {
        all_text.push_str(&text);
        messages.push(message);
    }
    (messages, all_text)
}

#[allow(clippy::too_many_lines)] // One pipeline: admit, store, start the writer, answer.
async fn answer(
    state: AppState,
    caller: Caller,
    who: EvalContext,
    start: Start,
) -> Result<Response, ApiError> {
    let conv = &start.conv;
    // The request acts in the chat's org, with its plan and budget.
    let mut scope_headers = HeaderMap::new();
    if let Some(org) = conv.org_id
        && let Ok(value) = HeaderValue::from_str(&OrgId::from_uuid(org).to_string())
    {
        scope_headers.insert("x-manthan-org", value);
    }
    let (caller, scope) = crate::orgs::scope(&state, caller, &scope_headers).await?;
    let who = {
        let _ = who;
        v1::admit_caller(&state, &caller)?
    };
    let resolved = state
        .router
        .resolve_model(&start.model, &who, &caller.principal.user.plan)
        .map_err(|code| ApiError::new(code).param("model"))?;
    let vision = resolved.capabilities.iter().any(|c| c == "vision");
    let tool_names: Vec<String> = if resolved.capabilities.iter().any(|c| c == "tools") {
        start.tools.clone()
    } else {
        Vec::new()
    };
    let mut connector_tools = std::collections::HashMap::new();
    if tool_names.iter().any(|t| t.starts_with("mcp:")) {
        let rows: Vec<_> = usable_connectors(&state, &who)
            .await
            .into_iter()
            .filter(|r| tool_names.contains(&format!("mcp:{}", r.name)))
            .collect();
        let max = state.chat.mcp.max_tools as usize;
        for offered in mcp::offer(&rows, max) {
            if let Some(f) = &offered.definition.function {
                connector_tools.insert(f.name.clone(), offered);
            }
        }
    }
    let system = instructions(&state, &who, conv).await?;
    let budget = resolved.max_context / HISTORY_SHARE * 2;
    let (messages, prompt) =
        model_messages(&state, conv, &system, &start.history, vision, budget).await;
    let ask = Ask {
        model: &start.model,
        capability: "chat",
        max_tokens: None,
        default_tokens: None,
        prompt: &prompt,
        overhead: 0,
    };
    let headers = HeaderMap::new();
    let mut prep = v1::prepare(&state, &caller, &headers, &who, &ask)?;
    let log = caller.principal.user.prompt_logging;
    manthan_telemetry::log_prompt(log, &caller.meta.request_id, &prompt);
    let event = v1::event(&caller, &prep, &scope, UsageEndpoint::WebChat, start.stream);
    let mut recorder = Recorder::new(&state, event, prep.prompt_tokens, log);
    let ticket = match v1::admit(&state, &caller, &scope, &mut prep, &mut recorder).await {
        Ok(ticket) => ticket,
        Err(response) => return Ok(response),
    };
    let newest = crate::moderation::newest_turn_of(&messages);
    if let Err(response) =
        crate::moderation::screen_response(&state, &caller, &newest, &mut recorder, &prep.headers)
            .await
    {
        return Ok(response);
    }
    if let Err(response) = v1::measure(&state, &mut prep, &ask, &mut recorder).await {
        return Ok(response);
    }
    let mut req: ChatCompletionRequest = serde_json::from_value(json!({
        "model": prep.resolved.name,
        "messages": messages,
        "max_tokens": prep.max_tokens,
        "stream": true,
        "stream_options": {"include_usage": true},
    }))
    .map_err(ApiError::internal)?;
    req.reasoning_effort.clone_from(&start.effort);

    // Admitted: store the person's message and the answer being written.
    let me = conv.user_id;
    let (tx, rx) = mpsc::unbounded_channel();
    let parent = match start.new_user {
        Some(user) => {
            let user = state.repos.chat.append_message(me, user).await?;
            let _ = tx.send(event_of(ConversationEventKind::Message, &user));
            Some(user.id)
        }
        None => start.history.last().map(|m| m.id),
    };
    let assistant = MessageRow {
        id: uuid::Uuid::now_v7(),
        conversation_id: conv.id,
        parent_id: parent,
        role: MessageRole::Assistant,
        content: json!([]),
        model: Some(prep.resolved.name.clone()),
        status: MessageStatus::Streaming,
        error_code: None,
        prompt_tokens: 0,
        completion_tokens: 0,
        finish_reason: None,
        created_at: state.clock.now(),
    };
    let assistant = state.repos.chat.append_message(me, assistant).await?;
    let _ = tx.send(event_of(ConversationEventKind::Message, &assistant));
    if let Some(title) = start.title.filter(|t| !t.is_empty()) {
        let patch = ConversationPatch {
            title: Some(title),
            ..ConversationPatch::default()
        };
        state
            .repos
            .chat
            .update_conversation(me, conv.id, patch, state.clock.now())
            .await?;
    }
    let running = state.chat.start(conv.id);
    let limit = state.flags.limits_request_timeout(&who);
    crate::cluster::answer_started(&state, conv.id, limit + Duration::from_secs(60));
    let job = Job {
        caller: caller.clone(),
        connector_tools,
        state: state.clone(),
        conv: conv.clone(),
        assistant: assistant.id,
        req,
        tools: tool_names,
        deadline: tokio::time::Instant::now() + state.flags.limits_request_timeout(&who),
        request_id: caller.meta.request_id,
        artifacts: state.flags.chat_artifacts_enabled(&who),
        safe: u8::try_from(state.flags.web_search_safe_search(&who).min(2)).unwrap_or(1),
        max_results: u8::try_from(state.flags.web_search_max_results(&who).clamp(1, 20))
            .unwrap_or(5),
        reasoning: state.flags.features_reasoning_content(&who),
        thought: Thought::default(),
        finish: None,
        tx,
    };
    let task = tokio::spawn(job.run(ticket, recorder, running));
    if start.stream {
        let keepalive = state.flags.streaming_keepalive_interval(&who);
        return Ok(v1::with_headers(sse(rx, keepalive), prep.headers));
    }
    drop(rx);
    let _ = task.await;
    let row = state
        .repos
        .chat
        .conversation(Reader::Owner(me), conv.id)
        .await?;
    let messages = state
        .repos
        .chat
        .messages(Reader::Owner(me), conv.id)
        .await?;
    Ok(v1::with_headers(
        Json(ConversationDetail {
            conversation: views::conversation(&row, false),
            messages: messages.iter().map(views::message).collect(),
        })
        .into_response(),
        prep.headers,
    ))
}

fn event_of(kind: ConversationEventKind, row: &MessageRow) -> ConversationEvent {
    ConversationEvent {
        kind,
        message_id: MessageId::from_uuid(row.id),
        message: Some(views::message(row)),
        delta: None,
        tool: None,
        artifact: None,
        error: None,
    }
}

/// `event: conversation` frames, with keep-alive comments while the model thinks.
fn sse(rx: mpsc::UnboundedReceiver<ConversationEvent>, keepalive: Duration) -> Response {
    let every = keepalive.max(Duration::from_secs(1));
    let ticker = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    let stream = futures::stream::unfold((rx, ticker), |(mut rx, mut ticker)| async move {
        let frame = tokio::select! {
            event = rx.recv() => {
                let event = event?;
                let json = serde_json::to_string(&event).unwrap_or_default();
                format!("event: conversation\ndata: {json}\n\n")
            }
            _ = ticker.tick() => ": keep-alive\n\n".to_owned(),
        };
        Some((Ok::<_, Infallible>(Bytes::from(frame)), (rx, ticker)))
    });
    let mut response = Body::from_stream(stream).into_response();
    let h = response.headers_mut();
    h.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    h.insert(
        http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

// --- writing the answer --------------------------------------------------------------------------

struct Job {
    /// Who asked, for the audit rows of tool runs.
    caller: Caller,
    /// The connector tools offered, by the model's name.
    connector_tools: std::collections::HashMap<String, mcp::Offered>,
    state: AppState,
    conv: ConversationRow,
    assistant: uuid::Uuid,
    req: ChatCompletionRequest,
    tools: Vec<String>,
    deadline: tokio::time::Instant,
    request_id: manthan_protocol::ids::RequestId,
    artifacts: bool,
    safe: u8,
    max_results: u8,
    /// Whether the person sees the model's thinking (`features.reasoning_content`).
    reasoning: bool,
    thought: Thought,
    /// Why the model stopped, from the last round.
    finish: Option<FinishReason>,
    tx: mpsc::UnboundedSender<ConversationEvent>,
}

/// The model's thinking, and when its first and last pieces came.
#[derive(Default)]
struct Thought {
    text: String,
    first: Option<std::time::Instant>,
    last: Option<std::time::Instant>,
}

impl Thought {
    fn add(&mut self, piece: &str) {
        let now = std::time::Instant::now();
        self.first.get_or_insert(now);
        self.last = Some(now);
        self.text.push_str(piece);
    }

    /// Seconds from the first to the last piece, at least 1 once there was thinking.
    fn seconds(&self) -> u64 {
        match (self.first, self.last) {
            (Some(a), Some(b)) => b.duration_since(a).as_secs().max(1),
            _ => 0,
        }
    }
}

/// How the answer ended.
enum End {
    Done,
    Stopped,
    Failed(ErrorCode),
}

/// What one tool call gave.
struct ToolDone {
    ok: bool,
    /// For the model.
    text: String,
    /// For the person.
    summary: String,
    /// A status other than `done`/`error` (`denied`).
    status: Option<&'static str>,
    /// More fields of the stored tool part.
    extra: Option<Value>,
}

impl ToolDone {
    fn ok(text: String, summary: String) -> Self {
        Self {
            ok: true,
            text,
            summary,
            status: None,
            extra: None,
        }
    }

    fn failed(text: &str, summary: &str) -> Self {
        Self {
            ok: false,
            text: text.to_owned(),
            summary: summary.to_owned(),
            status: None,
            extra: None,
        }
    }
}

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}

impl Job {
    fn emit(&self, event: ConversationEvent) {
        let _ = self.tx.send(event);
    }

    fn bare(&self, kind: ConversationEventKind) -> ConversationEvent {
        ConversationEvent {
            kind,
            message_id: MessageId::from_uuid(self.assistant),
            message: None,
            delta: None,
            tool: None,
            artifact: None,
            error: None,
        }
    }

    async fn run(mut self, ticket: QueueTicket, mut recorder: Recorder, running: Running) {
        let mut text = String::new();
        let mut tool_parts: Vec<Value> = Vec::new();
        let mut usage = (0_u64, 0_u64);
        let end = self
            .write(
                ticket,
                &mut recorder,
                &running,
                &mut text,
                &mut tool_parts,
                &mut usage,
            )
            .await;
        if self.state.chat.done(&running) {
            crate::cluster::answer_finished(&self.state, self.conv.id);
        }
        if usage != (0, 0) {
            let used: Result<Usage, _> = serde_json::from_value(json!({
                "prompt_tokens": usage.0,
                "completion_tokens": usage.1,
                "total_tokens": usage.0 + usage.1,
            }));
            if let Ok(used) = used {
                recorder.usage(&used);
            }
        }
        let (status, code) = match &end {
            End::Done => {
                recorder.succeeded();
                (MessageStatus::Complete, None)
            }
            End::Stopped => {
                recorder.disconnected(DisconnectPhase::Running);
                (MessageStatus::Stopped, None)
            }
            End::Failed(code) => {
                recorder.failed(*code);
                (MessageStatus::Error, Some(code.as_str().to_owned()))
            }
        };
        let mut content = Vec::new();
        if !self.thought.text.is_empty() {
            // Shown to the person, never sent back to the model (only `text` parts are).
            content.push(json!({
                "type": "reasoning",
                "text": self.thought.text,
                "seconds": self.thought.seconds(),
            }));
        }
        if !text.is_empty() {
            content.push(json!({"type": "text", "text": text}));
        }
        content.extend(tool_parts);
        let finish = MessageFinish {
            content: Value::Array(content),
            status,
            error_code: code.clone(),
            prompt_tokens: u32::try_from(usage.0).unwrap_or(u32::MAX),
            completion_tokens: u32::try_from(usage.1).unwrap_or(u32::MAX),
            finish_reason: match &end {
                End::Done => self.finish.as_ref().map(|f| f.as_str().to_owned()),
                End::Stopped | End::Failed(_) => None,
            },
        };
        let user = self.conv.user_id;
        let row = match self
            .state
            .repos
            .chat
            .finish_message(user, self.assistant, finish)
            .await
        {
            Ok(row) => row,
            Err(error) => {
                tracing::warn!(%error, "chat answer not stored");
                let mut e = self.bare(ConversationEventKind::Error);
                e.error = Some(ErrorCode::InternalError.as_str().to_owned());
                self.emit(e);
                return;
            }
        };
        if self.artifacts && matches!(end, End::Done | End::Stopped) {
            self.store_artifacts(&text).await;
        }
        if let Some(code) = code {
            let mut e = self.bare(ConversationEventKind::Error);
            e.error = Some(code);
            self.emit(e);
        }
        self.emit(event_of(ConversationEventKind::Done, &row));
    }

    #[allow(clippy::too_many_lines)]
    async fn write(
        &mut self,
        ticket: QueueTicket,
        recorder: &mut Recorder,
        running: &Running,
        text: &mut String,
        tool_parts: &mut Vec<Value>,
        usage: &mut (u64, u64),
    ) -> End {
        let token = running.token.clone();
        let lease = tokio::select! {
            () = token.cancelled() => return End::Stopped,
            lease = ticket.ready() => match lease {
                Ok(lease) => lease,
                Err(error) => return End::Failed(ApiError::from(error).code),
            },
        };
        recorder.dequeued();
        let backend: std::sync::Arc<dyn Backend> = lease.backend.clone();
        recorder.lease(lease);
        let shutdown = self.state.shutdown.clone();
        for round in 0..=TOOL_ROUNDS {
            let offer = round < TOOL_ROUNDS && !self.tools.is_empty();
            self.req.tools = offer.then(|| self.definitions());
            let ctx = BackendRequestCtx {
                request_id: self.request_id,
                cancel: token.child_token(),
                deadline: self.deadline,
            };
            let mut stream = tokio::select! {
                () = token.cancelled() => return End::Stopped,
                s = backend.chat_stream(self.req.clone(), ctx) => match s {
                    Ok(s) => s,
                    Err(_) if token.is_cancelled() => return End::Stopped,
                    Err(error) => return End::Failed(ApiError::from(error).code),
                },
            };
            let mut calls: Vec<Call> = Vec::new();
            let mut said = String::new();
            loop {
                let chunk = tokio::select! {
                    () = token.cancelled() => return End::Stopped,
                    () = shutdown.cancelled() => return End::Failed(ErrorCode::ShuttingDown),
                    () = tokio::time::sleep_until(self.deadline) => return End::Failed(ErrorCode::BackendTimeout),
                    chunk = stream.next() => chunk,
                };
                let chunk = match chunk {
                    None => break,
                    Some(Ok(chunk)) => chunk,
                    // The backend saw the stop first (its request is cancelled with the answer).
                    Some(Err(_)) if token.is_cancelled() => return End::Stopped,
                    Some(Err(error)) => return End::Failed(ApiError::from(error).code),
                };
                if let Some(Some(u)) = &chunk.usage {
                    usage.0 += u.prompt_tokens;
                    usage.1 += u.completion_tokens;
                }
                for choice in &chunk.choices {
                    if let Some(reason) = &choice.finish_reason {
                        self.finish = Some(reason.clone());
                    }
                    if self.reasoning
                        && let Some(piece) = choice
                            .delta
                            .reasoning_content
                            .as_deref()
                            .filter(|d| !d.is_empty())
                    {
                        self.thought.add(piece);
                        let mut e = self.bare(ConversationEventKind::Reasoning);
                        e.delta = Some(piece.to_owned());
                        self.emit(e);
                    }
                    if let Some(delta) = choice.delta.content.as_deref().filter(|d| !d.is_empty()) {
                        recorder.produced(delta);
                        text.push_str(delta);
                        said.push_str(delta);
                        let mut e = self.bare(ConversationEventKind::Delta);
                        e.delta = Some(delta.to_owned());
                        self.emit(e);
                    }
                    for call in choice.delta.tool_calls.iter().flatten() {
                        let i = usize::try_from(call.index).unwrap_or(usize::MAX).min(16);
                        while calls.len() <= i {
                            calls.push(Call::default());
                        }
                        let slot = &mut calls[i];
                        if let Some(id) = &call.id {
                            slot.id.clone_from(id);
                        }
                        if let Some(f) = &call.function {
                            if let Some(n) = &f.name {
                                slot.name.push_str(n);
                            }
                            if let Some(a) = &f.arguments {
                                slot.arguments.push_str(a);
                            }
                        }
                    }
                }
            }
            calls.retain(|c| !c.name.is_empty());
            if calls.is_empty() || !offer {
                return End::Done;
            }
            let mut tool_calls = Vec::new();
            let mut results = Vec::new();
            for (n, call) in calls.iter().enumerate() {
                let id = if call.id.is_empty() {
                    format!("call_{round}_{n}")
                } else {
                    call.id.clone()
                };
                let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                let mut e = self.bare(ConversationEventKind::Tool);
                e.tool = Some(
                    json!({"id": id, "name": call.name, "arguments": args, "status": "running"}),
                );
                self.emit(e);
                let done = tokio::select! {
                    () = token.cancelled() => {
                        self.state.chat.forget_approval(self.conv.id, &id);
                        return End::Stopped;
                    }
                    r = self.run_tool(&id, &call.name, &args, &token) => r,
                };
                let status = done
                    .status
                    .unwrap_or(if done.ok { "done" } else { "error" });
                let mut record = json!({
                    "type": "tool", "id": id, "name": call.name, "arguments": args,
                    "status": status, "summary": done.summary,
                });
                if let (Some(Value::Object(extra)), Some(map)) =
                    (done.extra, record.as_object_mut())
                {
                    map.extend(extra);
                }
                let result = done.text;
                let mut e = self.bare(ConversationEventKind::Tool);
                e.tool = Some(record.clone());
                self.emit(e);
                tool_parts.push(record);
                tool_calls.push(json!({
                    "id": id, "type": "function",
                    "function": {"name": call.name, "arguments": call.arguments},
                }));
                results.push(json!({"role": "tool", "tool_call_id": id, "content": result}));
            }
            let turn = json!({
                "role": "assistant",
                "content": if said.is_empty() { Value::Null } else { Value::String(said) },
                "tool_calls": tool_calls,
            });
            for message in std::iter::once(turn).chain(results) {
                match serde_json::from_value(message) {
                    Ok(m) => self.req.messages.push(m),
                    Err(_) => return End::Failed(ErrorCode::InternalError),
                }
            }
        }
        End::Done
    }

    /// The tool definitions offered: the server's own tools, then the connector tools.
    fn definitions(&self) -> Vec<Tool> {
        let mut defs: Vec<Tool> = self
            .tools
            .iter()
            .filter_map(|n| tools::definition(n))
            .collect();
        let mut connector: Vec<&mcp::Offered> = self.connector_tools.values().collect();
        connector.sort_by(|a, b| {
            (a.connector.as_str(), a.tool.as_str()).cmp(&(b.connector.as_str(), b.tool.as_str()))
        });
        defs.extend(connector.into_iter().map(|o| o.definition.clone()));
        defs
    }

    /// Runs one tool: whether it worked, the text for the model, a short summary for the
    /// person, and more fields for the stored tool part.
    async fn run_tool(
        &self,
        id: &str,
        name: &str,
        args: &Value,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> ToolDone {
        let arg = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match name {
            tools::WEB_SEARCH if self.tools.iter().any(|t| t == tools::WEB_SEARCH) => {
                let Some(search) = self.state.chat.search.clone() else {
                    return ToolDone::failed("Web search is not set up.", "not set up");
                };
                let query = manthan_tools::web_search::SearchQuery {
                    q: arg("query"),
                    limit: self.max_results,
                    language: None,
                    safe: self.safe,
                };
                match search.search(&query, cancel).await {
                    Ok(results) => {
                        let summary = format!("{} results for “{}”", results.len(), query.q.trim());
                        ToolDone::ok(tools::results_text(&results), summary)
                    }
                    Err(error) => {
                        tracing::info!(%error, "web search failed");
                        ToolDone::failed("The search failed.", "search failed")
                    }
                }
            }
            tools::FETCH_PAGE if self.tools.iter().any(|t| t == tools::FETCH_PAGE) => {
                let url = arg("url");
                match tools::fetch_page(&self.state.chat.fetch, &url).await {
                    Ok(page) => ToolDone::ok(page, format!("Read {url}")),
                    Err(message) => ToolDone::failed(&message, &message),
                }
            }
            run_code::RUN_CODE if self.tools.iter().any(|t| t == run_code::RUN_CODE) => {
                self.run_code(args, cancel).await
            }
            n if self.connector_tools.contains_key(n) => {
                self.call_connector(id, n, args, cancel).await
            }
            _ => ToolDone::failed(&format!("There is no tool `{name}`."), "unknown tool"),
        }
    }

    /// `run_code`: one run in the sandbox, audited and counted.
    #[allow(clippy::too_many_lines)] // Check, run, count, audit: one flow.
    async fn run_code(
        &self,
        args: &Value,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> ToolDone {
        let Some(runs) = self.state.chat.code.as_ref() else {
            return ToolDone::failed("Running code is not set up.", "not set up");
        };
        let request = match run_code::parse_args(args) {
            Ok(r) => r,
            Err(message) => {
                metrics::counter!("manthan_chat_code_runs_total", "result" => "invalid")
                    .increment(1);
                return ToolDone::failed(&message, "invalid request");
            }
        };
        let language = request.language;
        let slot = match runs.try_start(self.conv.user_id) {
            Ok(slot) => slot,
            Err(busy) => {
                metrics::counter!("manthan_chat_code_runs_total", "result" => "busy").increment(1);
                let text = match busy {
                    run_code::Busy::You => {
                        "You already have code running. Wait for it to finish, then try again."
                    }
                    run_code::Busy::Server => {
                        "The code runner is busy with other people's code. Try again in a minute."
                    }
                };
                return ToolDone::failed(text, "busy");
            }
        };
        let runner = runs.runner();
        let started = std::time::Instant::now();
        let outcome = runner.run(&request, cancel).await;
        drop(slot);
        let elapsed = started.elapsed();
        let (label, exit_code, done) = match outcome {
            Ok(out) => {
                let label = run_code::result_label(&out);
                let summary = if out.timed_out {
                    "stopped at the time limit".to_owned()
                } else {
                    match out.exit_code {
                        Some(0) => format!(
                            "ran {} in {:.1} s",
                            language.as_str(),
                            out.duration.as_secs_f64()
                        ),
                        Some(c) => format!("exited with code {c}"),
                        None => "killed".to_owned(),
                    }
                };
                self.store_file_artifacts(&out).await;
                let done = ToolDone {
                    ok: label == "ok",
                    text: run_code::model_text(&out),
                    summary,
                    status: None,
                    extra: Some(run_code::record(language, &out)),
                };
                (label, out.exit_code, done)
            }
            Err(manthan_tools::code_runner::RunError::Invalid(message)) => (
                "invalid",
                None,
                ToolDone::failed(&message, "invalid request"),
            ),
            Err(manthan_tools::code_runner::RunError::Cancelled) => (
                "cancelled",
                None,
                ToolDone::failed("The run was stopped.", "stopped"),
            ),
            Err(manthan_tools::code_runner::RunError::Unavailable(why)) => {
                tracing::warn!(reason = %why, "code runner unavailable");
                (
                    "unavailable",
                    None,
                    ToolDone::failed(
                        "The code sandbox is not available on this server right now.",
                        "sandbox unavailable",
                    ),
                )
            }
        };
        metrics::counter!("manthan_chat_code_runs_total", "result" => label).increment(1);
        metrics::histogram!("manthan_chat_code_run_seconds").record(elapsed.as_secs_f64());
        let details = json!({
            "language": language.as_str(),
            "result": label,
            "exit_code": exit_code,
            "duration_ms": u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            "code_bytes": request.code.len(),
            "files": request.files.len(),
        });
        let _ = crate::admin::audit(
            &self.state,
            &self.caller,
            "chat.run_code",
            "conversation",
            manthan_protocol::ids::ConversationId::from_uuid(self.conv.id).to_string(),
            details,
        )
        .await;
        done
    }

    /// A connector tool: asks the person first unless the admin marked it read-only, then
    /// calls it, audited and counted.
    #[allow(clippy::too_many_lines)] // Ask, call, audit: one flow.
    async fn call_connector(
        &self,
        id: &str,
        name: &str,
        args: &Value,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> ToolDone {
        let Some(offered) = self.connector_tools.get(name) else {
            return ToolDone::failed("There is no such tool.", "unknown tool");
        };
        let mut done = if offered.read_only {
            None
        } else {
            let answer = self.state.chat.wait_for_approval(self.conv.id, id);
            let mut e = self.bare(ConversationEventKind::Tool);
            e.tool = Some(json!({
                "id": id, "name": name, "arguments": args, "status": "waiting",
                "connector": offered.connector, "connector_title": offered.title,
                "tool": offered.tool,
            }));
            self.emit(e);
            let wait = self.state.chat.mcp.approval_timeout;
            let allowed = tokio::select! {
                () = cancel.cancelled() => false,
                r = tokio::time::timeout(wait, answer) => matches!(r, Ok(Ok(true))),
            };
            self.state.chat.forget_approval(self.conv.id, id);
            (!allowed).then(|| ToolDone {
                ok: false,
                text:
                    "The person did not allow this tool call. Do not try it again unless they ask."
                        .to_owned(),
                summary: "not allowed".to_owned(),
                status: Some("denied"),
                extra: None,
            })
        };
        let label = if done.is_some() { "denied" } else { "pending" };
        let mut label = label;
        if done.is_none() {
            let row = self.state.repos.connectors.get(offered.connector_id).await;
            let result = match row {
                Ok(row) if row.enabled => match self.state.chat.mcp_endpoint(&row).await {
                    Ok(endpoint) => {
                        let limits = self.state.chat.mcp_limits();
                        let max = self.state.chat.mcp.max_result_chars as usize;
                        tokio::select! {
                            () = cancel.cancelled() => Err("The call was stopped.".to_owned()),
                            r = mcp::call_tool(&endpoint, &limits, &offered.tool, args, max) => r,
                        }
                    }
                    Err(message) => Err(message),
                },
                Ok(_) | Err(manthan_db::RepoError::NotFound) => {
                    Err("The connector was turned off.".to_owned())
                }
                Err(_) => Err("The connector could not be read.".to_owned()),
            };
            done = Some(match result {
                Ok((true, text)) => {
                    label = "ok";
                    let summary = format!("{} · {}", offered.title, offered.tool);
                    ToolDone::ok(text, summary)
                }
                Ok((false, text)) => {
                    label = "tool_error";
                    ToolDone {
                        ok: false,
                        text,
                        summary: format!("{} · {} failed", offered.title, offered.tool),
                        status: None,
                        extra: None,
                    }
                }
                Err(message) => {
                    label = "error";
                    ToolDone::failed(&message, &message)
                }
            });
        }
        let mut done = done.unwrap_or_else(|| ToolDone::failed("Nothing ran.", "nothing ran"));
        done.extra = Some(json!({
            "connector": offered.connector,
            "connector_title": offered.title,
            "tool": offered.tool,
        }));
        metrics::counter!("manthan_chat_mcp_calls_total", "result" => label).increment(1);
        let mut details = json!({
            "connector": offered.connector,
            "tool": offered.tool,
            "result": label,
        });
        let log_args = match self.state.repos.connectors.get(offered.connector_id).await {
            Ok(row) => mcp::ConnectorSettings::of(&row).log_arguments,
            Err(_) => false,
        };
        let text = args.to_string();
        if log_args && text.len() <= 1024 {
            details["arguments"] = args.clone();
        }
        let _ = crate::admin::audit(
            &self.state,
            &self.caller,
            "chat.mcp.call",
            "connector",
            manthan_protocol::ids::ConnectorId::from_uuid(offered.connector_id).to_string(),
            details,
        )
        .await;
        done
    }

    /// Text files a run wrote become artifacts of the answer (while artifacts are on).
    async fn store_file_artifacts(&self, out: &manthan_tools::code_runner::RunOutput) {
        if !self.artifacts {
            return;
        }
        let user = self.conv.user_id;
        for f in &out.files {
            let Some(text) = f
                .bytes
                .as_ref()
                .filter(|b| b.len() <= 64 * 1024)
                .and_then(|b| String::from_utf8(b.clone()).ok())
            else {
                continue;
            };
            let ext = f
                .name
                .rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            let kind = match ext.as_str() {
                "html" | "htm" => manthan_db::ArtifactKind::Html,
                "svg" => manthan_db::ArtifactKind::Svg,
                "md" | "txt" | "csv" => manthan_db::ArtifactKind::Document,
                _ => manthan_db::ArtifactKind::Code,
            };
            let key = format!("file:{}", f.name);
            let version = match self
                .state
                .repos
                .chat
                .artifacts(Reader::Owner(user), self.conv.id)
                .await
            {
                Ok(all) => {
                    all.iter()
                        .filter(|a| a.artifact_key == key)
                        .map(|a| a.version)
                        .max()
                        .unwrap_or(0)
                        + 1
                }
                Err(_) => continue,
            };
            let row = ArtifactRow {
                id: uuid::Uuid::now_v7(),
                conversation_id: self.conv.id,
                message_id: self.assistant,
                artifact_key: key,
                version,
                kind,
                title: f.name.clone(),
                language: ext,
                content: text,
                created_at: self.state.clock.now(),
            };
            match self.state.repos.chat.add_artifact(user, row).await {
                Ok(row) => {
                    let mut e = self.bare(ConversationEventKind::Artifact);
                    e.artifact = Some(views::artifact(&row));
                    self.emit(e);
                }
                Err(error) => tracing::warn!(%error, "artifact not stored"),
            }
        }
    }

    async fn store_artifacts(&self, text: &str) {
        let found = super::views::artifacts_in(text);
        if found.is_empty() {
            return;
        }
        let user = self.conv.user_id;
        let Ok(existing) = self
            .state
            .repos
            .chat
            .artifacts(Reader::Owner(user), self.conv.id)
            .await
        else {
            return;
        };
        let mut latest: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        for a in &existing {
            let v = latest.entry(a.artifact_key.clone()).or_default();
            *v = (*v).max(a.version);
        }
        for f in found {
            let version = latest.get(&f.key).copied().unwrap_or(0) + 1;
            latest.insert(f.key.clone(), version);
            let row = ArtifactRow {
                id: uuid::Uuid::now_v7(),
                conversation_id: self.conv.id,
                message_id: self.assistant,
                artifact_key: f.key,
                version,
                kind: f.kind,
                title: f.title,
                language: f.language,
                content: f.content,
                created_at: self.state.clock.now(),
            };
            match self.state.repos.chat.add_artifact(user, row).await {
                Ok(row) => {
                    let mut e = self.bare(ConversationEventKind::Artifact);
                    e.artifact = Some(views::artifact(&row));
                    self.emit(e);
                }
                Err(error) => tracing::warn!(%error, "artifact not stored"),
            }
        }
    }
}
