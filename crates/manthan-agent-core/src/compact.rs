//! Compaction (ARCHITECTURE-PLAN §10.2, basic version).
//!
//! Before each model call the token meter counts the request against the model's context
//! window minus `context.reserve_output_tokens`. Above `context.micro_compact_percent` the
//! outputs of tool calls older than the last `context.keep_recent_turns` turns are replaced by
//! a stub (their handles kept). Above `context.compact_percent` the older turns are
//! summarised by the model into a structured summary (goal, decisions, files changed, state,
//! next steps), with the files changed and the open todos added from the items themselves.
//! The summary becomes a `context_summary` item; the transcript keeps everything.
//!
//! Some sections of the summary are written by the agent, not the model, so they survive any
//! number of compactions word for word: the first request since the last `/clear`, every file
//! an edit tool touched since then, and the plan list. The thresholds can be set per model in
//! `[context.models."<provider>/<model>"]`.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::PoisonError;

use futures::StreamExt;
use manthan_agent_protocol::{
    AgentError, ContextSummary, Event, Item, ItemKind, ModelRef, ToolKind, TurnId, TurnStatus,
};
use manthan_providers::{
    ChatRequest, ContentBlock, Message, ModelCapabilities, ModelProvider, ProviderError,
    ProviderEvent, Role, TokenCount, ToolChoice,
};
use tokio_util::sync::CancellationToken;

use crate::context::{self, live_items, summary_cut};
use crate::thread::{Inner, ThreadState};
use crate::turn::{self, TurnCtx, count, new_item, record};
use crate::{ContextConfig, input, prompts};

/// Characters of one tool result kept in the text the summariser reads.
const RESULT_CHARS: usize = 1_500;
/// Characters of the first request kept in the pinned section.
const REQUEST_CHARS: usize = 2_000;
/// Most files listed in the pinned section.
const MAX_PINNED_FILES: usize = 200;
/// Headings of the sections the agent writes into every summary.
const PINNED_REQUEST: &str = "## Original request (pinned)";
const PINNED_FILES: &str = "## Files touched by edit tools";
const PINNED_PLAN: &str = "## Plan (pinned)";

/// The `[context]` settings for one model: `[context.models."<provider>/<model>"]`, else
/// `[context.models."<model>"]`, over the `[context]` values.
pub(crate) fn settings(cfg: &ContextConfig, model: &ModelRef) -> ContextConfig {
    let mut out = cfg.clone();
    let key = format!("{}/{}", model.provider, model.model);
    if let Some(o) = cfg
        .models
        .get(&key)
        .or_else(|| cfg.models.get(&model.model))
    {
        if let Some(v) = o.micro_compact_percent {
            out.micro_compact_percent = v;
        }
        if let Some(v) = o.compact_percent {
            out.compact_percent = v;
        }
        if let Some(v) = o.reserve_output_tokens {
            out.reserve_output_tokens = v;
        }
        if let Some(v) = o.keep_recent_turns {
            out.keep_recent_turns = v;
        }
        if let Some(v) = o.summary_max_tokens {
            out.summary_max_tokens = v;
        }
    }
    out
}

/// Tokens the request may fill: the window minus what is kept free for the answer.
pub(crate) fn budget(caps: &ModelCapabilities, cfg: &ContextConfig) -> u64 {
    caps.context_window
        .saturating_sub(cfg.reserve_output_tokens.min(caps.context_window / 2))
}

/// The summary call's output cap. A reasoning model spends part of it thinking before it
/// writes, so it gets the same again for that, within the model's own output cap.
fn summary_cap(caps: &ModelCapabilities, cfg: &ContextConfig) -> u64 {
    let cap = if caps.reasoning {
        cfg.summary_max_tokens.saturating_mul(2)
    } else {
        cfg.summary_max_tokens
    };
    cap.min(caps.max_output_tokens)
}

/// Characters of conversation the summariser reads at most (about three per token).
fn room(caps: &ModelCapabilities, cfg: &ContextConfig) -> usize {
    let room = budget(caps, cfg)
        .saturating_sub(summary_cap(caps, cfg))
        .saturating_mul(3);
    usize::try_from(room).unwrap_or(usize::MAX).max(4_000)
}

fn over(used: u64, budget: u64, percent: u8) -> bool {
    used.saturating_mul(100) > budget.saturating_mul(u64::from(percent))
}

/// The request for the next call, compacted first if the meter says so.
pub(crate) async fn prepare(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    provider: &dyn ModelProvider,
    caps: &ModelCapabilities,
    cancel: &CancellationToken,
) -> Result<(ChatRequest, TokenCount), AgentError> {
    let mut req = turn::request(inner, state, &turn.model, caps);
    let mut tokens = count(provider, &req).await;
    let cfg = &settings(&inner.deps().config.context, &turn.model);
    let budget = budget(caps, cfg);
    let changed = if over(tokens.tokens, budget, cfg.compact_percent)
        && inner.deps().config.agent.auto_compact
    {
        auto(inner, state, turn, provider, caps, tokens, cancel).await?
    } else if over(tokens.tokens, budget, cfg.micro_compact_percent) {
        micro(state, cfg.keep_recent_turns)
    } else {
        false
    };
    if changed {
        req = turn::request(inner, state, &turn.model, caps);
        tokens = count(provider, &req).await;
    }
    Ok((req, tokens))
}

/// Turns of the live items, in order.
fn turn_order(live: &[&Item]) -> Vec<TurnId> {
    let mut turns: Vec<TurnId> = Vec::new();
    for item in live {
        if turns.last() != Some(&item.turn_id) {
            turns.push(item.turn_id);
        }
    }
    turns
}

/// Index (in `live`) of the last item to summarise, keeping the last `keep` turns; with fewer
/// turns than that, the current turn is cut after its next-to-last group of tool results.
/// `keep = 0` summarises everything.
fn cut(live: &[&Item], keep: u32) -> Option<usize> {
    if live.is_empty() {
        return None;
    }
    if keep == 0 {
        return Some(live.len() - 1);
    }
    let turns = turn_order(live);
    let keep = usize::try_from(keep).unwrap_or(usize::MAX);
    if turns.len() > keep {
        let last_old = turns[turns.len() - keep - 1];
        return live.iter().rposition(|i| i.turn_id == last_old);
    }
    let current = *turns.last()?;
    // A boundary ends a step: every call made so far has its result, so no call is summarised
    // while its result stays behind (approval items can sit between the results of one step).
    let mut open: std::collections::HashSet<&manthan_agent_protocol::ToolCallId> =
        std::collections::HashSet::new();
    let mut boundaries: Vec<usize> = Vec::new();
    for (p, item) in live.iter().enumerate() {
        match &item.kind {
            ItemKind::ToolCall(c) => {
                open.insert(&c.call_id);
            }
            ItemKind::ToolResult(r) => {
                open.remove(&r.call_id);
            }
            _ => {}
        }
        if item.turn_id == current
            && matches!(item.kind, ItemKind::ToolResult(_))
            && open.is_empty()
            && live
                .get(p + 1)
                .is_none_or(|next| !matches!(next.kind, ItemKind::ToolResult(_)))
        {
            boundaries.push(p);
        }
    }
    (boundaries.len() >= 2).then(|| boundaries[boundaries.len() - 2])
}

/// Stubs the tool outputs of turns older than the last `keep`. `true` when that changed.
fn micro(state: &mut ThreadState, keep: u32) -> bool {
    let live = live_items(&state.items);
    let turns = turn_order(&live);
    let keep = usize::try_from(keep.max(1)).unwrap_or(usize::MAX);
    if turns.len() <= keep {
        return false;
    }
    let last_old = turns[turns.len() - keep - 1];
    let Some(target) = live
        .iter()
        .rev()
        .find(|i| i.turn_id == last_old)
        .map(|i| i.id)
    else {
        return false;
    };
    if state.micro_through == Some(target) {
        return false;
    }
    state.micro_through = Some(target);
    true
}

enum Outcome {
    Done,
    Nothing,
    Failed(ProviderError),
    Interrupted,
}

/// Automatic compaction. `true` when the context changed.
pub(crate) async fn auto(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    provider: &dyn ModelProvider,
    caps: &ModelCapabilities,
    tokens: TokenCount,
    cancel: &CancellationToken,
) -> Result<bool, AgentError> {
    crate::hooks::pre_compact(inner, "auto", None).await;
    let keep = settings(&inner.deps().config.context, &turn.model).keep_recent_turns;
    match summarize(
        inner,
        state,
        turn,
        provider,
        caps,
        keep,
        None,
        tokens.tokens,
        cancel,
    )
    .await?
    {
        Outcome::Done => {
            crate::hooks::restart(state, "compact");
            Ok(true)
        }
        Outcome::Nothing => Ok(micro(state, keep)),
        Outcome::Interrupted => Ok(false),
        Outcome::Failed(e) => {
            inner.warn(format!("could not compact the context: {e}"));
            Ok(false)
        }
    }
}

/// `/compact`: summarise everything so far.
pub(crate) async fn manual(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &mut TurnCtx,
    instructions: Option<&str>,
    cancel: &CancellationToken,
) -> Result<TurnStatus, AgentError> {
    let provider = turn::provider(inner, &turn.model)?;
    let caps = turn::capabilities(state, provider.as_ref(), &turn.model).await?;
    let req = turn::request(inner, state, &turn.model, &caps);
    let before = count(provider.as_ref(), &req).await.tokens;
    match summarize(
        inner,
        state,
        turn,
        provider.as_ref(),
        &caps,
        0,
        instructions,
        before,
        cancel,
    )
    .await?
    {
        Outcome::Done => Ok(TurnStatus::Completed),
        Outcome::Nothing => {
            inner.warn("nothing to compact yet");
            Ok(TurnStatus::Completed)
        }
        Outcome::Interrupted => Ok(TurnStatus::Interrupted),
        Outcome::Failed(e) => Err(turn::provider_error(&e)),
    }
}

/// `/clear`: the model forgets everything so far (the transcript keeps it).
pub(crate) async fn clear(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
) -> Result<TurnStatus, AgentError> {
    let Some(last) = state.items.last().map(|i| i.id) else {
        return Ok(TurnStatus::Completed);
    };
    let before = {
        let caps = turn::provider(inner, &turn.model)
            .ok()
            .and_then(|_| state.caps.get(&turn.model).cloned());
        caps.map_or(0, |caps| {
            context::estimate(&turn::request(inner, state, &turn.model, &caps)).tokens
        })
    };
    state
        .todos
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    state.mentions.clear();
    state.micro_through = None;
    inner.events.emit(Event::TodosUpdated { todos: Vec::new() });
    inner.events.emit(Event::Compacted {
        tokens_before: before,
        tokens_after: 0,
    });
    let item = new_item(
        inner,
        turn,
        ItemKind::ContextSummary(ContextSummary {
            text: String::new(),
            replaces_through: last,
            tokens_before: before,
            tokens_after: 0,
        }),
    );
    record(inner, state, item).await?;
    Ok(TurnStatus::Completed)
}

fn cut_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head} [...]")
}

/// The part to summarise as plain text.
fn render(items: &[&Item]) -> String {
    let mut out = String::new();
    for item in items {
        match &item.kind {
            ItemKind::UserMessage { content } => {
                let _ = writeln!(out, "User: {}\n", input::text_of(content));
            }
            ItemKind::AssistantText { text } => {
                let _ = writeln!(out, "Assistant: {text}\n");
            }
            ItemKind::ToolCall(call) => {
                let _ = writeln!(
                    out,
                    "Tool call {}: {}\n",
                    call.tool,
                    cut_chars(&call.input.to_string(), RESULT_CHARS)
                );
            }
            ItemKind::ToolResult(result) => {
                let label = if result.output.is_error {
                    "error"
                } else {
                    "result"
                };
                let _ = writeln!(
                    out,
                    "Tool {label}: {}\n",
                    cut_chars(&result.output.content, RESULT_CHARS)
                );
            }
            ItemKind::ApprovalDecision(outcome) => {
                let _ = writeln!(out, "User approval: {:?}\n", outcome.decision);
            }
            ItemKind::Error { error } => {
                let _ = writeln!(out, "Error: {}\n", error.message);
            }
            _ => {}
        }
    }
    out
}

/// Position of the first item after the last `/clear` (an empty summary).
pub(crate) fn since_clear(items: &[Item]) -> usize {
    items
        .iter()
        .rposition(|i| matches!(&i.kind, ItemKind::ContextSummary(s) if s.text.is_empty()))
        .map_or(0, |p| p + 1)
}

/// The sections the agent writes into a summary covering `items` (everything since the last
/// `/clear` up to the cut, summaries included): the first request, the files edit tools
/// touched, the plan.
fn pinned(inner: &Inner, state: &ThreadState, items: &[Item]) -> String {
    let mut out = String::new();
    let first = items.iter().find_map(|i| match &i.kind {
        ItemKind::UserMessage { content } => Some(input::text_of(content)),
        _ => None,
    });
    if let Some(first) = first.filter(|t| !t.trim().is_empty()) {
        let _ = write!(
            out,
            "\n\n{PINNED_REQUEST}\n{}",
            cut_chars(first.trim(), REQUEST_CHARS)
        );
    }
    let mut files = BTreeSet::new();
    for item in items {
        if let ItemKind::ToolCall(call) = &item.kind {
            let edits = inner
                .shared
                .catalog
                .get(&call.tool)
                .is_some_and(|t| t.kind() == ToolKind::Edit);
            if edits && let Some(path) = call.input.get("path").and_then(|p| p.as_str()) {
                files.insert(path.to_owned());
            }
        }
    }
    if !files.is_empty() {
        let _ = write!(out, "\n\n{PINNED_FILES}\n");
        for f in files.iter().take(MAX_PINNED_FILES) {
            let _ = writeln!(out, "- {f}");
        }
        if files.len() > MAX_PINNED_FILES {
            let _ = writeln!(out, "- ... and {} more", files.len() - MAX_PINNED_FILES);
        }
        out.truncate(out.trim_end().len());
    }
    let todos = state
        .todos
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if !todos.is_empty() {
        let _ = write!(
            out,
            "\n\n{PINNED_PLAN}\n{}",
            manthan_tools::todo::render(&todos).trim_end()
        );
    }
    out
}

/// A summary without the sections the agent wrote (they are written again, up to date).
fn without_pinned(text: &str) -> String {
    let mut out = String::new();
    let mut skipping = false;
    for line in text.lines() {
        if line.starts_with("## ") {
            skipping = [PINNED_REQUEST, PINNED_FILES, PINNED_PLAN].contains(&line.trim_end());
        }
        if !skipping {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim_end().to_owned()
}

/// Added to the summary request when the first answer was all reasoning and no text.
const RETRY_NOTE: &str = "\n\nYour last answer was only reasoning, with no summary. Write the \
                          summary now, at once, without thinking first.";

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
async fn summarize(
    inner: &Inner,
    state: &mut ThreadState,
    turn: &TurnCtx,
    provider: &dyn ModelProvider,
    caps: &ModelCapabilities,
    keep: u32,
    instructions: Option<&str>,
    tokens_before: u64,
    cancel: &CancellationToken,
) -> Result<Outcome, AgentError> {
    let cfg = &settings(&inner.deps().config.context, &turn.model);
    let (previous, _) = summary_cut(&state.items);
    let previous = previous
        .map(|s| without_pinned(&s.text))
        .filter(|t| !t.trim().is_empty());
    let live = live_items(&state.items);
    let Some(end) = cut(&live, keep) else {
        return Ok(Outcome::Nothing);
    };
    let old = &live[..=end];
    let through = old[end].id;
    let mut text = render(old);
    // Keep what the summariser reads inside its window: the newest part wins.
    let room = room(caps, cfg);
    if text.chars().count() > room {
        let skip = text.chars().count() - room;
        text = format!(
            "[earlier part omitted]\n{}",
            text.chars().skip(skip).collect::<String>()
        );
    }
    let mut prompt = String::new();
    if let Some(previous) = &previous {
        let _ = write!(
            prompt,
            "<previous-summary>\n{previous}\n</previous-summary>\n\n"
        );
    }
    let _ = write!(
        prompt,
        "<conversation>\n{text}</conversation>\n\nWrite the summary."
    );
    if let Some(extra) = instructions.filter(|s| !s.trim().is_empty()) {
        let _ = write!(prompt, "\n\nAlso: {extra}");
    }
    let mut summary = String::new();
    // A reasoning model can spend the whole cap thinking and write nothing: then it is asked
    // once more, told to write the summary at once.
    for attempt in 0..2 {
        if attempt == 1 {
            prompt.push_str(RETRY_NOTE);
        }
        let request = ChatRequest {
            model: turn.model.model.clone(),
            system: vec![prompts::compact().to_owned()],
            messages: vec![Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: prompt.clone(),
                }],
            }],
            tools: Vec::new(),
            tool_choice: ToolChoice::Auto,
            max_output_tokens: Some(summary_cap(caps, cfg)),
            temperature: None,
            reasoning: None,
            cache_points: Vec::new(),
        };
        let stream = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(Outcome::Interrupted),
            s = provider.stream_chat(request) => s,
        };
        let mut stream = match stream {
            Ok(s) => s,
            Err(e) => return Ok(Outcome::Failed(e)),
        };
        let mut reasoned = false;
        summary.clear();
        loop {
            let next = tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(Outcome::Interrupted),
                n = stream.next() => n,
            };
            match next {
                None => break,
                Some(Ok(ProviderEvent::TextDelta { text })) => summary.push_str(&text),
                Some(Ok(ProviderEvent::ReasoningDelta { .. })) => reasoned = true,
                Some(Ok(_)) => {}
                Some(Err(e)) => return Ok(Outcome::Failed(e)),
            }
        }
        if !summary.trim().is_empty() || !reasoned {
            break;
        }
    }
    if summary.trim().is_empty() {
        return Ok(Outcome::Failed(ProviderError::Protocol(
            "the summary came back empty".to_owned(),
        )));
    }
    // The model may have copied the pinned sections; the agent's own copy is the one kept.
    let mut text = without_pinned(summary.trim_end());
    let from = since_clear(&state.items);
    let upto = state
        .items
        .iter()
        .position(|i| i.id == through)
        .map_or(state.items.len(), |p| p + 1);
    text.push_str(&pinned(inner, state, &state.items[from..upto.max(from)]));
    let mut item = new_item(
        inner,
        turn,
        ItemKind::ContextSummary(ContextSummary {
            text,
            replaces_through: through,
            tokens_before,
            tokens_after: 0,
        }),
    );
    let old_micro = state.micro_through.take();
    state.items.push(item.clone());
    let after = count(provider, &turn::request(inner, state, &turn.model, caps))
        .await
        .tokens;
    state.items.pop();
    // Automatic compaction that does not shrink the context is pointless; `/compact` is
    // what the user asked for.
    if keep > 0 && after >= tokens_before {
        state.micro_through = old_micro;
        return Ok(Outcome::Nothing);
    }
    if let ItemKind::ContextSummary(s) = &mut item.kind {
        s.tokens_after = after;
    }
    inner.events.emit(Event::Compacted {
        tokens_before,
        tokens_after: after,
    });
    record(inner, state, item).await?;
    Ok(Outcome::Done)
}

#[cfg(test)]
mod tests {
    use manthan_agent_protocol::{ItemId, ToolCallId, ToolOutput, ToolResult, UnixMillis};

    use super::*;

    fn item(turn: TurnId, kind: ItemKind) -> Item {
        Item {
            id: ItemId::new_v7(),
            turn_id: turn,
            created_at: UnixMillis(0),
            kind,
        }
    }

    fn result(turn: TurnId) -> Item {
        item(
            turn,
            ItemKind::ToolResult(ToolResult {
                call_id: ToolCallId("c".to_owned()),
                output: ToolOutput {
                    content: String::new(),
                    is_error: false,
                    truncation: None,
                    images: Vec::new(),
                },
                duration_ms: 0,
            }),
        )
    }

    fn text(turn: TurnId) -> Item {
        item(
            turn,
            ItemKind::AssistantText {
                text: "x".to_owned(),
            },
        )
    }

    #[test]
    fn cut_keeps_recent_turns_or_the_last_step() {
        let (a, b, c) = (TurnId::new_v7(), TurnId::new_v7(), TurnId::new_v7());
        let items = [
            text(a),
            result(a),
            text(b),
            text(c),
            result(c),
            text(c),
            result(c),
        ];
        let live: Vec<&Item> = items.iter().collect();
        assert_eq!(cut(&live, 2), Some(1));
        assert_eq!(cut(&live, 0), Some(6));
        // One turn only: cut after its next-to-last group of results.
        let single: Vec<&Item> = live[3..].to_vec();
        assert_eq!(cut(&single, 2), Some(1));
        assert_eq!(cut(&single[..2], 2), None);
        assert!(over(86, 100, 85) && !over(85, 100, 85));
    }

    fn call(turn: TurnId, id: &str) -> Item {
        item(
            turn,
            ItemKind::ToolCall(manthan_agent_protocol::ToolCall {
                call_id: ToolCallId(id.to_owned()),
                tool: "t".to_owned(),
                input: serde_json::json!({}),
            }),
        )
    }

    fn result_for(turn: TurnId, id: &str) -> Item {
        let mut r = result(turn);
        if let ItemKind::ToolResult(res) = &mut r.kind {
            res.call_id = ToolCallId(id.to_owned());
        }
        r
    }

    #[test]
    fn cut_never_splits_the_calls_of_one_response_from_their_results() {
        // One response with three calls; the second asked for approval, so its result (and
        // the third's) come after the approval items, not right after the first result.
        let t = TurnId::new_v7();
        let approval = item(
            t,
            ItemKind::Error {
                error: AgentError {
                    code: manthan_agent_protocol::AgentErrorCode::Internal,
                    message: "stands for an approval item".to_owned(),
                },
            },
        );
        let items = [
            text(t),
            call(t, "a"),
            call(t, "b"),
            call(t, "c"),
            result_for(t, "a"),
            approval,
            result_for(t, "b"),
            result_for(t, "c"),
            text(t),
            call(t, "d"),
            result_for(t, "d"),
        ];
        let live: Vec<&Item> = items.iter().collect();
        // The only safe cut before the last step is after the results of a, b and c.
        assert_eq!(cut(&live, 2), Some(7));
        // Before step d there is no safe cut: cutting after a's result would summarise the
        // calls b and c and leave their results behind without them.
        assert_eq!(cut(&live[..8], 2), None);
    }

    #[test]
    fn per_model_settings_override_the_context_table() {
        let mut cfg = ContextConfig::default();
        cfg.models.insert(
            "small".to_owned(),
            crate::ContextOverrides {
                compact_percent: Some(70),
                keep_recent_turns: Some(1),
                ..Default::default()
            },
        );
        cfg.models.insert(
            "local/small".to_owned(),
            crate::ContextOverrides {
                compact_percent: Some(60),
                ..Default::default()
            },
        );
        let model = |provider: &str, model: &str| ModelRef {
            provider: provider.to_owned(),
            model: model.to_owned(),
        };
        // `<provider>/<model>` wins over `<model>`; keys it leaves out keep `[context]`.
        let local = settings(&cfg, &model("local", "small"));
        assert_eq!(local.compact_percent, 60);
        assert_eq!(local.keep_recent_turns, 2);
        let other = settings(&cfg, &model("remote", "small"));
        assert_eq!((other.compact_percent, other.keep_recent_turns), (70, 1));
        assert_eq!(settings(&cfg, &model("remote", "big")).compact_percent, 85);
    }

    #[test]
    fn pinned_sections_are_taken_out_of_a_summary() {
        let summary = format!(
            "## Goal\nShip it\n\n{PINNED_REQUEST}\nold request\n\n{PINNED_FILES}\n- a.rs\n\n\
             ## Next steps\n- test\n\n{PINNED_PLAN}\n- [ ] x"
        );
        assert_eq!(
            without_pinned(&summary),
            "## Goal\nShip it\n\n## Next steps\n- test"
        );
        assert_eq!(without_pinned("plain text"), "plain text");
    }

    #[test]
    fn summariser_room_does_not_overflow_on_a_huge_window() {
        let caps = ModelCapabilities {
            context_window: u64::MAX,
            ..manthan_providers::testing::ScriptedProvider::default_capabilities()
        };
        assert!(room(&caps, &ContextConfig::default()) >= 4_000);
    }
}
