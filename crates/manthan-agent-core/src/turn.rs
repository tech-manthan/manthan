//! One turn (ARCHITECTURE-PLAN §2.2): assemble context, stream the model, check and run tool
//! calls (reads in parallel, the rest in order), append, repeat until the model stops.
//!
//! Every completed item is appended to the transcript before the next step, and the turn
//! always ends with one `turn_completed` (event and transcript entry). An interrupt finishes
//! the items streamed so far, gives every tool call without a result one, and ends the turn
//! `interrupted`, so the transcript is consistent for the next turn and for resume.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use futures::StreamExt;
use manthan_agent_protocol::{
    AgentError, AgentErrorCode, ApprovalDecision, ApprovalDetail, ApprovalId, ApprovalOutcome,
    ApprovalPrompt, ApprovalRequest, ContextUsage, Event, Item, ItemDelta, ItemId, ItemKind,
    ModelRef, PathAccess, PermissionTarget, ToolCall, ToolCallId, ToolOutput, ToolResult, TurnId,
    TurnStatus, UnixMillis, Usage, UserInput,
};
use manthan_permissions::{AskPrompt, CheckContext, PermissionDecision, PermissionRequest};
use manthan_providers::{
    ChatRequest, ModelCapabilities, ModelProvider, ProviderError, ProviderEvent, StopReason,
    TokenCount,
};
use manthan_store::{SessionPatch, TranscriptEntry};
use manthan_tools::{Tool, ToolContext, ToolError};
use tokio_util::sync::CancellationToken;

use crate::context::{self, ContextInput};
use crate::thread::{Inner, ThreadState, Work, error, storage};
use crate::{compact, history, input};

/// The turn being run.
pub(crate) struct TurnCtx {
    pub id: TurnId,
    pub model: ModelRef,
    pub usage: Usage,
    /// The context fill the last `token_usage` event of this turn reported (kept in the
    /// transcript so a resumed session can show it).
    pub context: Option<ContextUsage>,
    /// Items of this turn start here in `ThreadState::items`.
    pub first_item: usize,
}

/// Runs one piece of work as a turn and ends it.
pub(crate) async fn run(
    inner: &Inner,
    state: &mut ThreadState,
    work: Work,
    cancel: &CancellationToken,
) -> Event {
    crate::hooks::before_work(inner, state).await;
    let model = inner.control().model.clone();
    let mut turn = TurnCtx {
        id: TurnId::new_v7(),
        model: model.clone(),
        usage: Usage::default(),
        context: None,
        first_item: state.items.len(),
    };
    let at = inner.deps().clock.now();
    inner.events.emit(Event::TurnStarted {
        turn_id: turn.id,
        model: model.clone(),
    });
    inner.control().turn = Some(turn.id);
    state.turns += 1;
    let started = inner
        .deps()
        .transcripts
        .append(
            inner.id,
            &[TranscriptEntry::TurnStarted {
                turn_id: turn.id,
                model,
                at,
            }],
        )
        .await
        .map_err(|e| storage(&e));
    let is_turn = matches!(work, Work::Turn(_));
    let result = match started {
        Err(e) => Err(e),
        Ok(()) => match work {
            Work::Turn(user) => body(inner, state, &mut turn, user, cancel).await,
            Work::Compact(instructions) => {
                crate::hooks::pre_compact(inner, "manual", instructions.as_deref()).await;
                let done =
                    compact::manual(inner, state, &mut turn, instructions.as_deref(), cancel).await;
                crate::hooks::restart(state, "compact");
                done
            }
            Work::Clear => {
                crate::hooks::session_end(inner, "clear").await;
                let done = compact::clear(inner, state, &turn).await;
                crate::hooks::restart(state, "clear");
                done
            }
        },
    };
    crate::skills::turn_ended(inner);
    crate::mcp::turn_ended(inner);
    inner.control().turn = None;
    crate::questions::withdraw(inner);
    let (status, err) = match result {
        Ok(status) => (status, None),
        Err(e) => {
            let item = new_item(inner, &turn, ItemKind::Error { error: e.clone() });
            // Best effort: the turn ends failed either way.
            let _ = record(inner, state, item).await;
            (TurnStatus::Failed, Some(e))
        }
    };
    if is_turn {
        crate::checkpoint::after_turn(inner, state, &turn).await;
    }
    end(inner, state, &turn, status, err).await
}

/// Records the end of the turn and returns its `TurnCompleted` event. The caller sends it once
/// the thread no longer counts the turn as running, so a client that reacts to the event at
/// once (a rewind, a compaction) is not refused.
async fn end(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    status: TurnStatus,
    err: Option<AgentError>,
) -> Event {
    let at = inner.deps().clock.now();
    if let Err(e) = inner
        .deps()
        .transcripts
        .append(
            inner.id,
            &[TranscriptEntry::TurnCompleted {
                turn_id: turn.id,
                status,
                usage: turn.usage,
                error: err.clone(),
                context: turn.context,
                at,
            }],
        )
        .await
    {
        inner.warn(format!("could not write the end of the turn: {e}"));
    }
    let items = &state.items[turn.first_item.min(state.items.len())..];
    if inner.parent.is_some() {
        // A subagent's turn is part of its parent's call, not searchable on its own.
    } else if let Err(e) = inner.deps().sessions.index(inner.id, items).await {
        inner.warn(format!("could not index the turn for search: {e}"));
    }
    inner
        .patch_session(SessionPatch {
            updated_at: Some(at),
            add_turns: 1,
            add_usage: Some(turn.usage),
            model: Some(turn.model.clone()),
            ..SessionPatch::default()
        })
        .await;
    state.thread.updated_at = at;
    Event::TurnCompleted {
        turn_id: turn.id,
        status,
        usage: turn.usage,
        error: err,
    }
}

pub(crate) fn new_item(inner: &Inner, turn: &TurnCtx, kind: ItemKind) -> Item {
    Item {
        id: ItemId::new_v7(),
        turn_id: turn.id,
        created_at: inner.deps().clock.now(),
        kind,
    }
}

/// Appends a completed item: state, event, transcript.
pub(crate) async fn record(
    inner: &Inner,
    state: &mut ThreadState,
    item: Item,
) -> Result<(), AgentError> {
    state.items.push(item.clone());
    inner
        .events
        .emit(Event::ItemCompleted { item: item.clone() });
    inner
        .deps()
        .transcripts
        .append(inner.id, &[TranscriptEntry::Item { item }])
        .await
        .map_err(|e| storage(&e))
}

async fn record_user(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    user: UserInput,
) -> Result<(), AgentError> {
    let item = new_item(
        inner,
        turn,
        ItemKind::UserMessage {
            content: user.content.clone(),
        },
    );
    let (files, resources) = crate::mcp::resource_mentions(inner, &user.content).await;
    let hook = inner
        .shared
        .media
        .as_ref()
        .map(crate::media::MediaService::hook);
    let mut images = Vec::new();
    let mut attachments = input::expand_mentions(
        &files,
        &inner.cwd,
        &inner.project_root,
        inner.deps().permissions.as_ref(),
        inner.shared.tools_config.max_output_bytes,
        hook.as_deref(),
        &mut images,
    )
    .await;
    attachments.extend(resources);
    if let Some(service) = &inner.shared.media {
        let permissions = inner.deps().permissions.as_ref();
        let (texts, more) = crate::media::user_media(
            service,
            &files,
            &inner.cwd,
            |p| input::may_read(p, &inner.project_root, permissions),
            &CancellationToken::new(),
        )
        .await;
        attachments.extend(texts);
        images.extend(more);
    }
    attachments.extend(crate::hooks::take_context(state));
    attachments.extend(crate::checkpoint::take_note(state));
    attachments.extend(crate::memory::recall(inner, state, &user.content).await);
    if !attachments.is_empty() {
        state.mentions.insert(item.id, attachments);
    }
    if !images.is_empty() {
        state.media.user_images.insert(item.id, images);
    }
    let title = input::title_of(&user.content);
    record(inner, state, item).await?;
    // The session is named after its first message unless it was named already.
    if inner.control().title.is_none()
        && let Some(title) = title
        && inner.set_title(&title, false).await.is_ok()
    {
        state.thread.title.clone_from(&inner.control().title);
    }
    Ok(())
}

pub(crate) fn provider_error(e: &ProviderError) -> AgentError {
    let code = match e {
        ProviderError::Auth(_) => AgentErrorCode::ProviderAuth,
        ProviderError::RateLimited { .. } => AgentErrorCode::ProviderRateLimited,
        ProviderError::ContextLength(_) => AgentErrorCode::ContextOverflow,
        ProviderError::InvalidRequest(_)
        | ProviderError::UnknownModel(_)
        | ProviderError::Unsupported(_) => AgentErrorCode::ProviderInvalidRequest,
        ProviderError::Config(_) => AgentErrorCode::Config,
        _ => AgentErrorCode::ProviderUnavailable,
    };
    error(code, e.to_string())
}

/// Most model ids an unknown-model error lists.
const LISTED_MODELS: usize = 10;

/// [`provider_error`], except that an unknown model names the provider and the models it
/// offers (when it can list them quickly), so the user can fix the choice.
pub(crate) async fn unknown_model_error(
    provider: &dyn ModelProvider,
    model: &ModelRef,
    e: &ProviderError,
) -> AgentError {
    if !matches!(e, ProviderError::UnknownModel(_)) {
        return provider_error(e);
    }
    let offered = match tokio::time::timeout(Duration::from_secs(5), provider.list_models()).await {
        Ok(Ok(models)) => models.into_iter().map(|m| m.id).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let mut message = format!(
        "unknown model {:?} on provider {:?}",
        model.model, model.provider
    );
    if offered.is_empty() {
        message.push_str("; check `model` in config.toml");
    } else {
        let more = if offered.len() > LISTED_MODELS {
            ", ..."
        } else {
            ""
        };
        let listed = offered
            .iter()
            .take(LISTED_MODELS)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let _ = write!(
            message,
            "; it offers: {listed}{more} (choose one as {}/<model>)",
            model.provider
        );
    }
    error(AgentErrorCode::ProviderInvalidRequest, message)
}

/// Whether a stream that failed with `e` may work when tried again: a dropped connection, a
/// stalled stream, an overload or rate-limit error sent inside it. A stream the client could
/// not read ([`ProviderError::Protocol`]) fails the same way again, so it is not retried.
fn transient(e: &ProviderError) -> bool {
    matches!(
        e,
        ProviderError::Unavailable(_) | ProviderError::RateLimited { .. }
    )
}

/// How often a broken stream of `model` is tried again: `agent.stream_retries` when set,
/// else the provider's `max_retries` (one count for both kinds of retry).
fn stream_retries(inner: &Inner, model: &ModelRef) -> u32 {
    let config = &inner.deps().config;
    config.agent.stream_retries.unwrap_or_else(|| {
        config
            .providers
            .get(&model.provider)
            .map_or(manthan_providers::config::DEFAULT_MAX_RETRIES, |p| {
                p.max_retries
            })
    })
}

pub(crate) fn provider(
    inner: &Inner,
    model: &ModelRef,
) -> Result<Arc<dyn ModelProvider>, AgentError> {
    inner
        .deps()
        .providers
        .get(&model.provider)
        .cloned()
        .ok_or_else(|| {
            error(
                AgentErrorCode::Config,
                format!("no provider named {} in config.toml", model.provider),
            )
        })
}

pub(crate) async fn capabilities(
    state: &mut ThreadState,
    provider: &dyn ModelProvider,
    model: &ModelRef,
) -> Result<ModelCapabilities, AgentError> {
    if let Some(caps) = state.caps.get(model) {
        return Ok(caps.clone());
    }
    let caps = match provider.capabilities(&model.model).await {
        Ok(caps) => caps,
        Err(e) => return Err(unknown_model_error(provider, model, &e).await),
    };
    state.caps.insert(model.clone(), caps.clone());
    Ok(caps)
}

/// The request for the next model call.
pub(crate) fn request(
    inner: &Inner,
    state: &ThreadState,
    model: &ModelRef,
    caps: &ModelCapabilities,
) -> ChatRequest {
    let cfg = &inner.deps().config.agent;
    let tools = crate::mcp::specs(inner, &inner.shared.catalog.specs);
    let system_prompt = inner.system_prompt();
    context::build(&ContextInput {
        model: &model.model,
        system_prompt: &system_prompt,
        memory: &state.memory,
        tools: &tools,
        items: &state.items,
        mentions: &state.mentions,
        images: inner
            .shared
            .media
            .as_ref()
            .map(|m| crate::media::ImagePlan {
                vision: caps.vision,
                max_images: m.max_images(),
                state: &state.media,
            }),
        micro_through: state.micro_through,
        micro_inputs: inner.deps().config.context.micro_compact_inputs,
        reasoning_last_step_only: inner.deps().config.context.reasoning_last_step_only,
        max_output_tokens: cfg.max_output_tokens.map(|m| m.min(caps.max_output_tokens)),
        reasoning: if caps.reasoning {
            inner.control().reasoning
        } else {
            None
        },
    })
}

/// The token meter: the provider's count, or an estimate if counting fails.
pub(crate) async fn count(provider: &dyn ModelProvider, request: &ChatRequest) -> TokenCount {
    match provider.count_tokens(request).await {
        Ok(count) => count,
        Err(e) => {
            tracing::debug!(error = %e, "count_tokens failed; estimating");
            context::estimate(request)
        }
    }
}

fn add(total: &mut Usage, more: Usage) {
    total.input_tokens += more.input_tokens;
    total.output_tokens += more.output_tokens;
    total.cache_read_tokens += more.cache_read_tokens;
    total.cache_write_tokens += more.cache_write_tokens;
}

fn queued(inner: &Inner) -> Option<UserInput> {
    let mut control = inner.control();
    if control.steers.is_empty() {
        None
    } else {
        Some(crate::thread::merge(control.steers.drain(..)))
    }
}

#[allow(clippy::too_many_lines)]
async fn body(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &mut TurnCtx,
    user: UserInput,
    cancel: &CancellationToken,
) -> Result<TurnStatus, AgentError> {
    crate::mcp::prepare(inner, turn.id).await;
    let user = crate::mcp::expand_prompt(inner, user).await;
    let user = match crate::skills::before_prompt(inner, state, turn, user, cancel).await? {
        crate::skills::Prompt::Send(user) => user,
        crate::skills::Prompt::Dropped => return Ok(TurnStatus::Completed),
        crate::skills::Prompt::Interrupted => return Ok(TurnStatus::Interrupted),
    };
    record_user(inner, state, turn, user).await?;
    let cfg = inner.deps().config.agent.clone();
    let provider = provider(inner, &turn.model)?;
    for _ in 0..cfg.max_steps.max(1) {
        if let Some(steer) = queued(inner) {
            record_user(inner, state, turn, steer).await?;
        }
        if cancel.is_cancelled() {
            return Ok(TurnStatus::Interrupted);
        }
        let caps = capabilities(state, provider.as_ref(), &turn.model).await?;
        if let Some(media) = &inner.shared.media
            && !caps.vision
        {
            crate::media::describe_pending(media, &state.items, &mut state.media, cancel).await;
        }
        let mut compacted = false;
        let mut attempt = 0;
        let retries = stream_retries(inner, &turn.model);
        let outcome = loop {
            let (req, tokens) =
                compact::prepare(inner, state, turn, provider.as_ref(), &caps, cancel).await?;
            if cancel.is_cancelled() {
                return Ok(TurnStatus::Interrupted);
            }
            match stream(inner, state, turn, provider.as_ref(), req, cancel).await? {
                Step::Failed {
                    error: e,
                    shown,
                    started,
                } => {
                    if !shown && matches!(e, ProviderError::ContextLength(_)) && !compacted {
                        compacted = true;
                        if compact::auto(
                            inner,
                            state,
                            turn,
                            provider.as_ref(),
                            &caps,
                            tokens,
                            cancel,
                        )
                        .await?
                        {
                            continue;
                        }
                    }
                    // The provider already retried a call that failed before its stream
                    // started; only a stream that broke later is tried again here.
                    if started && !shown && transient(&e) && attempt < retries {
                        attempt += 1;
                        let wait = Duration::from_millis(
                            cfg.retry_backoff_ms
                                .saturating_mul(1 << (attempt - 1).min(16)),
                        );
                        inner.warn(format!(
                            "model call failed ({e}); retrying in {} ms (attempt {attempt} of {retries})",
                            wait.as_millis(),
                        ));
                        tokio::select! {
                            () = tokio::time::sleep(wait) => {}
                            () = cancel.cancelled() => return Ok(TurnStatus::Interrupted),
                        }
                        continue;
                    }
                    return Err(unknown_model_error(provider.as_ref(), &turn.model, &e).await);
                }
                Step::Interrupted => return Ok(TurnStatus::Interrupted),
                Step::Done { calls, usage, stop } => {
                    add(&mut turn.usage, usage);
                    let context = ContextUsage {
                        used_tokens: tokens.tokens + usage.output_tokens,
                        limit_tokens: caps.context_window,
                        exact: tokens.exact,
                    };
                    turn.context = Some(context);
                    inner.events.emit(Event::TokenUsage {
                        turn_id: turn.id,
                        last: usage,
                        turn_total: turn.usage,
                        context,
                    });
                    break (calls, stop);
                }
            }
        };
        let (calls, stop) = outcome;
        if calls.is_empty() {
            if stop == StopReason::MaxTokens {
                inner.warn("the model hit its output limit; the answer may be cut off");
            }
            if inner.control().steers.is_empty() {
                if let Some(reason) = crate::hooks::stop(inner, state, inner.parent.is_some()).await
                {
                    record_user(inner, state, turn, crate::hooks::stop_instruction(&reason))
                        .await?;
                    continue;
                }
                return Ok(TurnStatus::Completed);
            }
            continue;
        }
        if run_calls(inner, state, turn, &calls, cancel).await? {
            return Ok(TurnStatus::Interrupted);
        }
        if let Some(reason) = crate::hooks::stopped(state) {
            inner.warn(format!("a hook stopped the turn: {reason}"));
            return Ok(TurnStatus::Completed);
        }
    }
    inner.warn(format!(
        "stopped after {} model calls in one turn (agent.max_steps)",
        cfg.max_steps
    ));
    Ok(TurnStatus::Completed)
}

enum Step {
    Done {
        calls: Vec<ToolCall>,
        usage: Usage,
        stop: StopReason,
    },
    Interrupted,
    Failed {
        error: ProviderError,
        /// Something of this response was already shown (and recorded).
        shown: bool,
        /// The stream had started (the provider answered); `false` for a call that failed
        /// before, after the provider's own retries.
        started: bool,
    },
}

struct OpenText {
    id: ItemId,
    at: UnixMillis,
    text: String,
}

struct OpenReasoning {
    id: ItemId,
    at: UnixMillis,
    text: String,
    signature: Option<String>,
}

struct OpenCall {
    id: ItemId,
    at: UnixMillis,
    call_id: ToolCallId,
    name: String,
    json: String,
}

#[derive(Default)]
struct Open {
    text: Option<OpenText>,
    reasoning: Option<OpenReasoning>,
    calls: BTreeMap<u32, OpenCall>,
    done: Vec<ToolCall>,
    /// The argument names of each tool in the request, for repairing run-on arguments.
    params: HashMap<String, Vec<String>>,
}

impl Open {
    async fn close_text(
        &mut self,
        inner: &Inner,
        state: &mut ThreadState,
        turn: &TurnId,
    ) -> Result<(), AgentError> {
        if let Some(t) = self.text.take() {
            let item = Item {
                id: t.id,
                turn_id: *turn,
                created_at: t.at,
                kind: ItemKind::AssistantText { text: t.text },
            };
            record(inner, state, item).await?;
        }
        if let Some(r) = self.reasoning.take() {
            let item = Item {
                id: r.id,
                turn_id: *turn,
                created_at: r.at,
                kind: ItemKind::Reasoning {
                    text: r.text,
                    signature: r.signature,
                },
            };
            record(inner, state, item).await?;
        }
        Ok(())
    }

    async fn close_call(
        &mut self,
        inner: &Inner,
        state: &mut ThreadState,
        turn: &TurnId,
        index: u32,
    ) -> Result<(), AgentError> {
        let Some(c) = self.calls.remove(&index) else {
            return Ok(());
        };
        let mut input = if c.json.trim().is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str(&c.json).unwrap_or(serde_json::Value::String(c.json))
        };
        if let Some(params) = self.params.get(&c.name)
            && crate::args::repair(&mut input, params)
        {
            tracing::debug!(tool = %c.name, "split run-on tool-call arguments");
        }
        let call = ToolCall {
            call_id: c.call_id,
            tool: c.name,
            input,
        };
        let item = Item {
            id: c.id,
            turn_id: *turn,
            created_at: c.at,
            kind: ItemKind::ToolCall(call.clone()),
        };
        record(inner, state, item).await?;
        self.done.push(call);
        Ok(())
    }

    /// Records what streamed so far and a result for every call of this response, after an
    /// interrupt or a failed stream.
    async fn abandon(
        mut self,
        inner: &Inner,
        state: &mut ThreadState,
        turn: &TurnId,
        why: &str,
    ) -> Result<(), AgentError> {
        self.close_text(inner, state, turn).await?;
        let open: Vec<u32> = self.calls.keys().copied().collect();
        for index in open {
            self.close_call(inner, state, turn, index).await?;
        }
        let at = inner.deps().clock.now();
        for call in self.done {
            let item = history::missing_result(*turn, call.call_id, at, why);
            record(inner, state, item).await?;
        }
        Ok(())
    }
}

/// The provider's call id, or a new one when it is empty or already used in this thread:
/// results are matched to calls by id, and providers reject a request with repeated ids.
fn unique_call_id(state: &ThreadState, open: &Open, id: ToolCallId) -> ToolCallId {
    let used = |id: &ToolCallId| {
        open.calls.values().any(|c| &c.call_id == id)
            || state
                .items
                .iter()
                .any(|i| matches!(&i.kind, ItemKind::ToolCall(c) if &c.call_id == id))
    };
    if !id.0.is_empty() && !used(&id) {
        return id;
    }
    let base = if id.0.is_empty() {
        "call"
    } else {
        id.0.as_str()
    };
    loop {
        let fresh = ToolCallId(format!("{base}_{}", ItemId::new_v7()));
        if !used(&fresh) {
            return fresh;
        }
    }
}

/// One model call, streamed into items.
#[allow(clippy::too_many_lines)] // one match over the stream events
async fn stream(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    provider: &dyn ModelProvider,
    request: ChatRequest,
    cancel: &CancellationToken,
) -> Result<Step, AgentError> {
    let params = request
        .tools
        .iter()
        .map(|t| (t.name.clone(), crate::args::params(&t.input_schema)))
        .collect();
    let started = tokio::select! {
        biased;
        () = cancel.cancelled() => return Ok(Step::Interrupted),
        s = provider.stream_chat(request) => s,
    };
    let mut events = match started {
        Ok(s) => s,
        Err(e) => {
            return Ok(Step::Failed {
                error: e,
                shown: false,
                started: false,
            });
        }
    };
    let mut open = Open {
        params,
        ..Open::default()
    };
    let mut shown = false;
    let mut usage = Usage::default();
    let mut stop = None;
    let clock = &inner.deps().clock;
    loop {
        let next = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                drop(events);
                open.abandon(inner, state, &turn.id, "Interrupted by the user before this tool call ran.").await?;
                return Ok(Step::Interrupted);
            }
            n = events.next() => n,
        };
        let event = match next {
            None => break,
            Some(Ok(event)) => event,
            Some(Err(e)) => {
                let why = format!("The response broke off ({e}); this call did not run.");
                open.abandon(inner, state, &turn.id, &why).await?;
                return Ok(Step::Failed {
                    error: e,
                    shown,
                    started: true,
                });
            }
        };
        match event {
            ProviderEvent::TextDelta { text } => {
                shown = true;
                if open.reasoning.is_some() {
                    open.close_text(inner, state, &turn.id).await?;
                }
                let t = open.text.get_or_insert_with(|| {
                    let t = OpenText {
                        id: ItemId::new_v7(),
                        at: clock.now(),
                        text: String::new(),
                    };
                    inner.events.emit(Event::ItemStarted {
                        item: Item {
                            id: t.id,
                            turn_id: turn.id,
                            created_at: t.at,
                            kind: ItemKind::AssistantText {
                                text: String::new(),
                            },
                        },
                    });
                    t
                });
                t.text.push_str(&text);
                let id = t.id;
                inner.events.emit(Event::ItemDelta {
                    item_id: id,
                    delta: ItemDelta::Text { text },
                });
            }
            ProviderEvent::ReasoningDelta { text } => {
                shown = true;
                if open.text.is_some() {
                    open.close_text(inner, state, &turn.id).await?;
                }
                let r = open.reasoning.get_or_insert_with(|| {
                    let r = OpenReasoning {
                        id: ItemId::new_v7(),
                        at: clock.now(),
                        text: String::new(),
                        signature: None,
                    };
                    inner.events.emit(Event::ItemStarted {
                        item: Item {
                            id: r.id,
                            turn_id: turn.id,
                            created_at: r.at,
                            kind: ItemKind::Reasoning {
                                text: String::new(),
                                signature: None,
                            },
                        },
                    });
                    r
                });
                r.text.push_str(&text);
                let id = r.id;
                inner.events.emit(Event::ItemDelta {
                    item_id: id,
                    delta: ItemDelta::Reasoning { text },
                });
            }
            ProviderEvent::ReasoningSignature { signature } => {
                if let Some(r) = &mut open.reasoning {
                    r.signature = Some(signature);
                }
            }
            ProviderEvent::ToolCallStart { index, id, name } => {
                shown = true;
                open.close_text(inner, state, &turn.id).await?;
                let call_id = unique_call_id(state, &open, id);
                let call = OpenCall {
                    id: ItemId::new_v7(),
                    at: clock.now(),
                    call_id,
                    name,
                    json: String::new(),
                };
                inner.events.emit(Event::ItemStarted {
                    item: Item {
                        id: call.id,
                        turn_id: turn.id,
                        created_at: call.at,
                        kind: ItemKind::ToolCall(ToolCall {
                            call_id: call.call_id.clone(),
                            tool: call.name.clone(),
                            input: serde_json::Value::Null,
                        }),
                    },
                });
                open.calls.insert(index, call);
            }
            ProviderEvent::ToolCallDelta { index, json } => {
                if let Some(call) = open.calls.get_mut(&index) {
                    call.json.push_str(&json);
                    inner.events.emit(Event::ItemDelta {
                        item_id: call.id,
                        delta: ItemDelta::ToolInput { json },
                    });
                }
            }
            ProviderEvent::ToolCallEnd { index } => {
                open.close_call(inner, state, &turn.id, index).await?;
            }
            ProviderEvent::Usage { usage: u } => usage = u,
            ProviderEvent::Stop { reason } => stop = Some(reason),
            _ => {}
        }
    }
    let Some(stop) = stop else {
        // A stream that just ends was cut off (providers end a complete one with a stop
        // event): a broken stream, not one that could not be read.
        let e = ProviderError::Unavailable(
            "the stream ended before the answer was complete".to_owned(),
        );
        open.abandon(
            inner,
            state,
            &turn.id,
            "The response broke off; this call did not run.",
        )
        .await?;
        return Ok(Step::Failed {
            error: e,
            shown,
            started: true,
        });
    };
    open.close_text(inner, state, &turn.id).await?;
    let unfinished: Vec<u32> = open.calls.keys().copied().collect();
    for index in unfinished {
        open.close_call(inner, state, &turn.id, index).await?;
    }
    Ok(Step::Done {
        calls: open.done,
        usage,
        stop,
    })
}

/// What to do with one call after the permission check.
pub(crate) enum Prepared {
    Run {
        tool: Arc<dyn Tool>,
        input: serde_json::Value,
        target: PermissionTarget,
        note: Option<String>,
    },
    Answer(ToolOutput),
    Interrupted,
}

fn model_error(text: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: text.into(),
        is_error: true,
        truncation: None,
        images: Vec::new(),
    }
}

fn tool_error(tool: &str, e: &ToolError) -> ToolOutput {
    model_error(match e {
        ToolError::InvalidInput(m) => format!("Invalid input for {tool}: {m}"),
        ToolError::Cancelled => "Interrupted by the user.".to_owned(),
        ToolError::Timeout(d) => format!("{tool} timed out after {} s.", d.as_secs()),
        ToolError::Internal(m) => format!("{tool} failed: {m}"),
        other => format!("{tool} failed: {other}"),
    })
}

pub(crate) fn context_for(
    inner: &Inner,
    state: &ThreadState,
    call_id: &ToolCallId,
    cancel: &CancellationToken,
) -> ToolContext {
    ToolContext {
        thread_id: inner.id,
        call_id: call_id.clone(),
        project_root: inner.project_root.clone(),
        cwd: inner.cwd.clone(),
        spill_dir: inner.spill_dir.clone(),
        cancel: cancel.child_token(),
        progress: None,
        todos: Arc::clone(&state.todos),
        config: Arc::clone(&inner.shared.tools_config),
        sandbox: crate::sandbox::command_sandbox(inner),
        media: inner
            .shared
            .media
            .as_ref()
            .map(crate::media::MediaService::hook),
        questions: crate::questions::hook(inner),
    }
}

fn is_read_only(inner: &Inner, call: &ToolCall) -> bool {
    find_tool(inner, &call.tool).is_some_and(|t| t.is_read_only())
}

/// A built-in tool, or one of the thread's MCP tools.
pub(crate) fn find_tool(inner: &Inner, name: &str) -> Option<Arc<dyn Tool>> {
    inner
        .shared
        .catalog
        .get(name)
        .cloned()
        .or_else(|| crate::mcp::tool(inner, name))
}

/// Runs the calls of one response. Returns `true` when interrupted.
#[allow(clippy::too_many_lines)] // one step after another of a call
async fn run_calls(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    calls: &[ToolCall],
    cancel: &CancellationToken,
) -> Result<bool, AgentError> {
    let parallel = inner.deps().config.agent.parallel_reads;
    let mut i = 0;
    while i < calls.len() {
        if cancel.is_cancelled() {
            interrupt_rest(inner, state, turn, &calls[i..]).await?;
            return Ok(true);
        }
        let mut end = i + 1;
        if parallel && is_read_only(inner, &calls[i]) {
            while end < calls.len() && is_read_only(inner, &calls[end]) {
                end += 1;
            }
        }
        let batch = &calls[i..end];
        // Targets are computed here, right before the batch runs, so earlier mutating calls of
        // this response (a symlink made by bash, say) are taken into account.
        let mut prepared = Vec::with_capacity(batch.len());
        for call in batch {
            let p = prepare(inner, state, turn, call, cancel).await?;
            if matches!(p, Prepared::Interrupted) {
                // Nothing of this batch ran yet: the calls prepared before this one get a
                // result too, so no call is left without one.
                interrupt_rest(inner, state, turn, batch).await?;
                interrupt_rest(inner, state, turn, &calls[end..]).await?;
                return Ok(true);
            }
            prepared.push(p);
        }
        for p in &prepared {
            if let Prepared::Run {
                target:
                    PermissionTarget::Paths {
                        paths,
                        access: PathAccess::Write,
                    },
                ..
            } = p
            {
                crate::checkpoint::before_write(inner, state, paths).await;
            }
        }
        let before = state
            .todos
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let runs = batch.iter().zip(prepared).map(|(call, p)| {
            let ctx = context_for(inner, state, &call.call_id, cancel);
            let result_id = ItemId::new_v7();
            async move {
                let started = Instant::now();
                let mut rerun = None;
                let (output, target) = match p {
                    Prepared::Answer(output) => (output, None),
                    Prepared::Interrupted => unreachable_interrupted(),
                    Prepared::Run {
                        tool,
                        input,
                        target,
                        note,
                    } => {
                        if ctx.sandbox.is_some() && tool.name() == "bash" {
                            rerun = Some((Arc::clone(&tool), input.clone()));
                        }
                        let mut output =
                            execute(inner, turn, &tool, input, ctx, result_id, cancel).await;
                        if let Some(note) = note {
                            output.content = format!("{note}\n\n{}", output.content);
                        }
                        (output, Some(target))
                    }
                };
                let duration = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                (call, result_id, output, target, duration, rerun)
            }
        });
        let results = futures::future::join_all(runs).await;
        for (call, result_id, mut output, target, duration_ms, rerun) in results {
            if let Some((tool, input)) = rerun
                && let Some(again) = crate::sandbox::offer_unsandboxed(
                    inner, state, turn, call, &tool, input, &output, cancel,
                )
                .await?
            {
                output = again;
            }
            crate::hooks::post_tool(inner, state, call, &mut output).await;
            if let Some(PermissionTarget::Paths { paths, .. }) = &target
                && !output.is_error
            {
                directory_memory(inner, state, paths, &mut output).await;
            }
            let item = Item {
                id: result_id,
                turn_id: turn.id,
                created_at: inner.deps().clock.now(),
                kind: ItemKind::ToolResult(ToolResult {
                    call_id: call.call_id.clone(),
                    output,
                    duration_ms,
                }),
            };
            let ok = matches!(&item.kind, ItemKind::ToolResult(r) if !r.output.is_error);
            record(inner, state, item).await?;
            let todos = state
                .todos
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            if todos != before || (call.tool == "todo" && ok) {
                inner.events.emit(Event::TodosUpdated { todos });
            }
        }
        i = end;
        if cancel.is_cancelled() && i < calls.len() {
            interrupt_rest(inner, state, turn, &calls[i..]).await?;
            return Ok(true);
        }
    }
    Ok(cancel.is_cancelled())
}

fn unreachable_interrupted() -> (ToolOutput, Option<PermissionTarget>) {
    (
        model_error("Interrupted by the user before this tool call ran."),
        None,
    )
}

async fn interrupt_rest(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    calls: &[ToolCall],
) -> Result<(), AgentError> {
    let at = inner.deps().clock.now();
    for call in calls {
        let item = history::missing_result(
            turn.id,
            call.call_id.clone(),
            at,
            "Interrupted by the user before this tool call ran.",
        );
        record(inner, state, item).await?;
    }
    Ok(())
}

/// Runs an allowed call, streaming its live output, and stops it on interrupt.
async fn execute(
    inner: &Inner,
    turn: &TurnCtx,
    tool: &Arc<dyn Tool>,
    input: serde_json::Value,
    mut ctx: ToolContext,
    result_id: ItemId,
    cancel: &CancellationToken,
) -> ToolOutput {
    inner.events.emit(Event::ItemStarted {
        item: Item {
            id: result_id,
            turn_id: turn.id,
            created_at: inner.deps().clock.now(),
            kind: ItemKind::ToolResult(ToolResult {
                call_id: ctx.call_id.clone(),
                output: ToolOutput {
                    content: String::new(),
                    is_error: false,
                    truncation: None,
                    images: Vec::new(),
                },
                duration_ms: 0,
            }),
        },
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    ctx.progress = Some(tx);
    let grace = Duration::from_millis(inner.deps().config.agent.cancel_grace_ms);
    let name = tool.name().to_owned();
    let run = async {
        let fut = tool.run(input, ctx);
        tokio::pin!(fut);
        tokio::select! {
            r = &mut fut => r,
            () = cancel.cancelled() => {
                tokio::time::timeout(grace, &mut fut).await.unwrap_or(Err(ToolError::Cancelled))
            }
        }
    };
    tokio::pin!(run);
    let emit = |text: String| {
        inner.events.emit(Event::ItemDelta {
            item_id: result_id,
            delta: ItemDelta::ToolOutput { text },
        });
    };
    let result = loop {
        tokio::select! {
            r = &mut run => break r,
            Some(text) = rx.recv() => emit(text),
        }
    };
    rx.close();
    while let Ok(text) = rx.try_recv() {
        emit(text);
    }
    match result {
        Ok(output) => output,
        Err(e) => tool_error(&name, &e),
    }
}

fn summary(tool: &str, target: &PermissionTarget) -> String {
    let list = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match target {
        PermissionTarget::Command { command, .. } => format!("Run `{command}`"),
        PermissionTarget::Paths {
            paths,
            access: PathAccess::Write,
        } => format!(
            "{} {}",
            if tool == "write" { "Write" } else { "Edit" },
            list(paths)
        ),
        PermissionTarget::Paths { paths, .. } => format!("Read {}", list(paths)),
        PermissionTarget::Url { url } => format!("Fetch {url}"),
        PermissionTarget::None => format!("Use {tool}"),
    }
}

#[allow(clippy::too_many_lines)] // one step after another of a call
pub(crate) async fn prepare(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    call: &ToolCall,
    cancel: &CancellationToken,
) -> Result<Prepared, AgentError> {
    let Some(tool) = find_tool(inner, &call.tool) else {
        return Ok(Prepared::Answer(model_error(format!(
            "There is no tool named {}. Available tools: {}.",
            call.tool,
            inner.shared.catalog.names()
        ))));
    };
    if !call.input.is_object() {
        return Ok(Prepared::Answer(model_error(format!(
            "The input of this {} call was not a JSON object, so it did not run: {}",
            call.tool, call.input
        ))));
    }
    let hook = crate::hooks::pre_tool(inner, state, call).await;
    if let Some(answer) = hook.answer {
        return Ok(Prepared::Answer(answer));
    }
    let changed;
    let call = if hook.input == call.input {
        call
    } else {
        changed = ToolCall {
            input: hook.input,
            ..call.clone()
        };
        &changed
    };
    let ctx = context_for(inner, state, &call.call_id, cancel);
    let (target, request) = match check_target(inner, &tool, &call.input, &ctx) {
        Ok(pair) => pair,
        Err(output) => return Ok(Prepared::Answer(output)),
    };
    let check = CheckContext {
        thread_id: Some(inner.id),
        call_id: Some(call.call_id.to_string()),
        hook: hook.verdict.clone(),
    };
    let decision = inner.deps().permissions.check_with(&request, &check);
    let ask = match decision {
        PermissionDecision::Allow { .. } => {
            return Ok(Prepared::Run {
                tool,
                input: call.input.clone(),
                target,
                note: hook.note,
            });
        }
        PermissionDecision::Deny(reason) => {
            return Ok(Prepared::Answer(model_error(format!(
                "Permission denied: {}",
                reason.message
            ))));
        }
        PermissionDecision::Ask(ask) => ask,
    };
    let Some(decision) =
        ask_user(inner, state, turn, call, &tool, &ctx, &target, ask, cancel).await?
    else {
        return Ok(Prepared::Interrupted);
    };
    if let Err(e) = inner
        .deps()
        .permissions
        .record_with(&request, &decision, &check)
    {
        inner.warn(format!("could not save the approval: {e}"));
    }
    Ok(match decision {
        ApprovalDecision::Deny { note } => Prepared::Answer(model_error(match note {
            Some(note) => format!("The user denied this call: {note}"),
            None => "The user denied this call.".to_owned(),
        })),
        ApprovalDecision::EditThenAllow { input } => {
            // The edited call is checked again: a deny rule still applies to it.
            let (target, request) = match check_target(inner, &tool, &input, &ctx) {
                Ok(pair) => pair,
                Err(output) => return Ok(Prepared::Answer(output)),
            };
            let recheck = CheckContext {
                hook: None,
                ..check.clone()
            };
            if let PermissionDecision::Deny(reason) =
                inner.deps().permissions.check_with(&request, &recheck)
            {
                return Ok(Prepared::Answer(model_error(format!(
                    "Permission denied for the edited call: {}",
                    reason.message
                ))));
            }
            let note = format!("Note: the user changed the input before it ran, to: {input}");
            Prepared::Run {
                tool,
                input,
                target,
                note: Some(note),
            }
        }
        _ => Prepared::Run {
            tool,
            input: call.input.clone(),
            target,
            note: hook.note,
        },
    })
}

fn check_target(
    inner: &Inner,
    tool: &Arc<dyn Tool>,
    input: &serde_json::Value,
    ctx: &ToolContext,
) -> Result<(PermissionTarget, PermissionRequest), ToolOutput> {
    let target = tool
        .permission_target(input, ctx)
        .map_err(|e| tool_error(tool.name(), &e))?;
    let request = PermissionRequest {
        tool: tool.name().to_owned(),
        kind: tool.kind(),
        target: target.clone(),
        input: input.clone(),
        project_root: inner.project_root.clone(),
    };
    Ok((target, request))
}

/// Asks through `ApprovalUi` and `Op::Approve`, whichever answers first. `None`: interrupted.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn ask_user(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    call: &ToolCall,
    tool: &Arc<dyn Tool>,
    ctx: &ToolContext,
    target: &PermissionTarget,
    ask: AskPrompt,
    cancel: &CancellationToken,
) -> Result<Option<ApprovalDecision>, AgentError> {
    let detail = match tool.preview(&call.input, ctx).await {
        Ok(Some(detail)) => detail,
        Ok(None) | Err(_) => ApprovalDetail::Input {
            input: call.input.clone(),
        },
    };
    let approval_id = ApprovalId::new_v7();
    let prompt = ApprovalPrompt {
        tool: call.tool.clone(),
        kind: tool.kind(),
        target: target.clone(),
        summary: summary(&call.tool, target),
        reason: ask.reason,
        detail,
        suggested_rules: ask.suggested_rules,
    };
    let request = ApprovalRequest {
        approval_id,
        thread_id: inner.id,
        turn_id: turn.id,
        call_id: call.call_id.clone(),
        prompt: prompt.clone(),
    };
    let item = new_item(
        inner,
        turn,
        ItemKind::ApprovalRequest {
            approval_id,
            call_id: call.call_id.clone(),
            prompt,
        },
    );
    // Waiting before the item is shown: a client may answer as soon as it sees the id.
    let (tx, rx) = tokio::sync::oneshot::channel();
    inner.control().approvals.insert(approval_id, tx);
    if let Err(e) = record(inner, state, item).await {
        inner.control().approvals.remove(&approval_id);
        return Err(e);
    }
    inner.events.emit(Event::ApprovalRequested {
        request: request.clone(),
    });
    let ui = Arc::clone(&inner.deps().approvals);
    let message = format!("Manthan needs your approval: {}", request.prompt.summary);
    let decision = crate::hooks::notifying(inner, message, async {
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            Ok(d) = rx => Some(d),
            d = ui.ask(request) => Some(d),
        }
    })
    .await;
    inner.control().approvals.remove(&approval_id);
    let Some(decision) = decision else {
        return Ok(None);
    };
    let item = new_item(
        inner,
        turn,
        ItemKind::ApprovalDecision(ApprovalOutcome {
            approval_id,
            call_id: call.call_id.clone(),
            decision: decision.clone(),
        }),
    );
    record(inner, state, item).await?;
    Ok(Some(decision))
}

/// Appends the `AGENTS.md` of directories the call touched for the first time.
async fn directory_memory(
    inner: &Inner,
    state: &mut ThreadState,
    paths: &[PathBuf],
    output: &mut ToolOutput,
) {
    if !inner.deps().config.context.directory_memory {
        return;
    }
    for path in paths {
        let dir: &Path = if path.is_dir() {
            path
        } else {
            match path.parent() {
                Some(parent) => parent,
                None => continue,
            }
        };
        if !dir.starts_with(&inner.project_root) || dir == inner.project_root {
            continue;
        }
        match inner
            .deps()
            .memory
            .load_directory(&inner.project_root, dir, &state.loaded_dirs)
            .await
        {
            Ok(files) => {
                for file in files {
                    let _ = write!(
                        output.content,
                        "\n\n<directory-instructions path=\"{}\">\n{}\n</directory-instructions>",
                        file.path.display(),
                        file.content.trim_end()
                    );
                    state.loaded_dirs.push(file.path);
                }
            }
            Err(e) => inner.warn(format!("could not load {}/AGENTS.md: {e}", dir.display())),
        }
    }
}
