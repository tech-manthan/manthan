//! Context assembly: turns a thread's items into a [`ChatRequest`] with a byte-stable prefix.
//!
//! Order (ARCHITECTURE-PLAN §10.2): system prompt, then memory files (both in
//! `ChatRequest::system`), tool specs, the latest compaction summary (with the todos pinned
//! when it was written), then the items after it. Nothing volatile goes in the prefix, and
//! building is a pure function of the items, so request N+1 starts with request N's messages
//! (only its last user message may grow, when tool results and a steer merge into it).
//! Cache points: after the tools, after the system blocks, after the summary message and
//! after the last message.

use std::collections::{HashMap, HashSet};

use manthan_agent_protocol::{ContextSummary, Item, ItemId, ItemKind, ToolCallId, ToolSpec};
use manthan_providers::{
    CachePoint, ChatRequest, ContentBlock, Message, ReasoningEffort, Role, TokenCount, ToolChoice,
};
use manthan_store::{MemoryFile, MemoryScope};

/// Text of a tool result whose call never got one (interrupt, crash, cut-off stream).
pub(crate) const MISSING_RESULT: &str =
    "This tool call did not run to completion (the turn was interrupted).";

/// Everything a request is built from.
pub(crate) struct ContextInput<'a> {
    /// Model id.
    pub model: &'a str,
    /// Rendered system prompt.
    pub system_prompt: &'a str,
    /// User and project memory, in context order.
    pub memory: &'a [MemoryFile],
    /// Tool specs, in a fixed order.
    pub tools: &'a [ToolSpec],
    /// Every item of the thread, in order.
    pub items: &'a [Item],
    /// Expanded `@path` mentions per user message.
    pub mentions: &'a HashMap<ItemId, Vec<String>>,
    /// How images go in (`None`: media input is off and images are left out).
    pub images: Option<crate::media::ImagePlan<'a>>,
    /// Tool results up to this item are replaced by a stub (micro-compaction).
    pub micro_through: Option<ItemId>,
    /// Micro-compaction also shortens long strings in the inputs of those tool calls.
    pub micro_inputs: bool,
    /// Reasoning goes in only for the latest model step (the last run of assistant items).
    pub reasoning_last_step_only: bool,
    /// Output cap.
    pub max_output_tokens: Option<u64>,
    /// Reasoning effort.
    pub reasoning: Option<ReasoningEffort>,
}

/// The latest summary and the position of the first item after the part it replaces.
pub(crate) fn summary_cut(items: &[Item]) -> (Option<&ContextSummary>, usize) {
    let Some(summary) = items.iter().rev().find_map(|item| match &item.kind {
        ItemKind::ContextSummary(s) => Some(s),
        _ => None,
    }) else {
        return (None, 0);
    };
    let start = items
        .iter()
        .position(|i| i.id == summary.replaces_through)
        .map_or(0, |p| p + 1);
    (Some(summary), start)
}

/// The items the model still sees in full (after the latest summary, summaries left out).
pub(crate) fn live_items(items: &[Item]) -> Vec<&Item> {
    let (_, start) = summary_cut(items);
    items[start..]
        .iter()
        .filter(|i| !matches!(i.kind, ItemKind::ContextSummary(_)))
        .collect()
}

fn memory_block(file: &MemoryFile) -> String {
    let scope = match file.scope {
        MemoryScope::Org => {
            return format!(
                "Instructions from your organisation (org memory):\n\n{}",
                file.content.trim_end()
            );
        }
        MemoryScope::Auto => {
            return format!(
                "Your memory index for this project ({}): facts you saved in earlier \
                 sessions. Read an entry with the memory tool before relying on it.\n\n{}",
                file.path.display(),
                file.content.trim_end()
            );
        }
        MemoryScope::User => "user memory",
        MemoryScope::Project => "project memory",
        MemoryScope::Directory => "directory memory",
    };
    format!(
        "Instructions from {} ({scope}):\n\n{}",
        file.path.display(),
        file.content.trim_end()
    )
}

/// Strings longer than this in an old tool call's input are shortened.
const INPUT_KEEP_CHARS: usize = 200;

/// A tool call's input with every long string cut to its start and a note (the content of a
/// `write`, the strings of an `edit`): the call stays readable, its bulk goes.
fn shorten_input(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(s) if s.chars().count() > INPUT_KEEP_CHARS * 2 => {
            let head: String = s.chars().take(INPUT_KEEP_CHARS).collect();
            serde_json::Value::String(format!(
                "{head}[... {} more characters dropped to save context]",
                s.chars().count() - INPUT_KEEP_CHARS
            ))
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(shorten_input).collect())
        }
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), shorten_input(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The message that stands for everything a summary replaced.
pub(crate) fn summary_message(text: &str) -> String {
    format!(
        "<conversation-summary>\nThe earlier part of this session was summarised to save \
         context:\n\n{}\n</conversation-summary>",
        text.trim_end()
    )
}

struct Builder {
    messages: Vec<Message>,
}

impl Builder {
    fn push(&mut self, role: Role, block: ContentBlock) {
        match self.messages.last_mut() {
            Some(last) if last.role == role => last.content.push(block),
            _ => self.messages.push(Message {
                role,
                content: vec![block],
            }),
        }
    }
}

fn stub(item: &Item) -> String {
    match &item.kind {
        ItemKind::ToolResult(r) => match &r.output.truncation {
            Some(t) => format!(
                "[Older tool output removed to save context; the full output can be read with \
                 handle {}.]",
                t.handle
            ),
            None => "[Older tool output removed to save context; run the tool again if you \
                     need it.]"
                .to_owned(),
        },
        _ => String::new(),
    }
}

/// Builds the request.
#[allow(clippy::too_many_lines)] // one match over the item kinds
pub(crate) fn build(input: &ContextInput<'_>) -> ChatRequest {
    let mut system = vec![input.system_prompt.to_owned()];
    system.extend(input.memory.iter().map(memory_block));

    let (summary, start) = summary_cut(input.items);
    let micro_end = input.micro_through.and_then(|id| {
        input.items[start..]
            .iter()
            .position(|i| i.id == id)
            .map(|p| start + p)
    });
    let mut b = Builder {
        messages: Vec::new(),
    };
    let mut cache_points = vec![CachePoint::Tools, CachePoint::System];
    let last_step = if input.reasoning_last_step_only {
        last_step_start(input.items)
    } else {
        0
    };
    let ranks = input.images.as_ref().map(|plan| {
        let live: Vec<&Item> = input.items[start..].iter().collect();
        crate::media::ranks(&live, plan.state)
    });
    if let Some(summary) = summary
        && !summary.text.trim().is_empty()
    {
        b.push(
            Role::User,
            ContentBlock::Text {
                text: summary_message(&summary.text),
            },
        );
        cache_points.push(CachePoint::Message { index: 0 });
    }
    for (pos, item) in input.items.iter().enumerate().skip(start) {
        match &item.kind {
            ItemKind::UserMessage { content } => {
                let mut text = crate::input::text_of(content);
                if let Some(extra) = input.mentions.get(&item.id) {
                    for e in extra {
                        text.push_str("\n\n");
                        text.push_str(e);
                    }
                }
                b.push(Role::User, ContentBlock::Text { text });
                if let (Some(plan), Some(ranks)) = (&input.images, &ranks) {
                    for block in plan.blocks(item, ranks) {
                        b.push(Role::User, block);
                    }
                }
            }
            ItemKind::AssistantText { text } if !text.is_empty() => {
                b.push(Role::Assistant, ContentBlock::Text { text: text.clone() });
            }
            ItemKind::Reasoning { .. } if pos < last_step => {}
            ItemKind::Reasoning { text, signature } => b.push(
                Role::Assistant,
                ContentBlock::Reasoning {
                    text: text.clone(),
                    signature: signature.clone(),
                },
            ),
            ItemKind::ToolCall(call) => b.push(
                Role::Assistant,
                ContentBlock::ToolUse {
                    id: call.call_id.clone(),
                    name: call.tool.clone(),
                    input: if !call.input.is_object() {
                        serde_json::json!({})
                    } else if input.micro_inputs && micro_end.is_some_and(|end| pos <= end) {
                        shorten_input(&call.input)
                    } else {
                        call.input.clone()
                    },
                },
            ),
            ItemKind::ToolResult(result) => {
                let stubbed = micro_end.is_some_and(|end| pos <= end);
                let content = if stubbed {
                    stub(item)
                } else {
                    result.output.content.clone()
                };
                b.push(
                    Role::User,
                    ContentBlock::ToolResult {
                        id: result.call_id.clone(),
                        content,
                        is_error: result.output.is_error,
                    },
                );
                if !stubbed && let (Some(plan), Some(ranks)) = (&input.images, &ranks) {
                    for block in plan.blocks(item, ranks) {
                        b.push(Role::User, block);
                    }
                }
            }
            _ => {}
        }
    }
    let mut messages = pair_tool_results(b.messages);
    if messages.first().is_some_and(|m| m.role == Role::Assistant) {
        messages.insert(
            0,
            Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "(earlier context omitted)".to_owned(),
                }],
            },
        );
    }
    if let Some(last) = messages.len().checked_sub(1) {
        cache_points.push(CachePoint::Message { index: last });
    }
    ChatRequest {
        model: input.model.to_owned(),
        system,
        messages,
        tools: input.tools.to_vec(),
        // Never `Required`: current Claude models reject forced tool use with thinking on.
        tool_choice: ToolChoice::Auto,
        max_output_tokens: input.max_output_tokens,
        temperature: None,
        reasoning: input.reasoning,
        cache_points,
    }
}

/// Where the latest model step starts: the first item of the last run of assistant items
/// (reasoning, text, tool calls), back to the tool result or user message before it.
fn last_step_start(items: &[Item]) -> usize {
    let is_assistant = |item: &Item| {
        matches!(
            item.kind,
            ItemKind::Reasoning { .. } | ItemKind::AssistantText { .. } | ItemKind::ToolCall(_)
        )
    };
    let Some(end) = items.iter().rposition(is_assistant) else {
        return 0;
    };
    // A step ends where the model's output was answered: a tool result or a user message.
    items[..end]
        .iter()
        .rposition(|item| {
            matches!(
                item.kind,
                ItemKind::ToolResult(_) | ItemKind::UserMessage { .. }
            )
        })
        .map_or(0, |p| p + 1)
}

/// Every `tool_use` gets its `tool_result` first thing in the next user message (providers
/// reject anything else): missing results are filled in, results without a call dropped,
/// and results moved before text in their message.
fn pair_tool_results(messages: Vec<Message>) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::with_capacity(messages.len());
    let mut open: Vec<ToolCallId> = Vec::new();
    for mut message in messages {
        match message.role {
            Role::Assistant => {
                if !open.is_empty() {
                    out.push(Message {
                        role: Role::User,
                        content: missing(&open),
                    });
                }
                open = message
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::ToolUse { id, .. } => Some(id.clone()),
                        _ => None,
                    })
                    .collect();
                out.push(message);
            }
            Role::User => {
                let wanted: HashSet<ToolCallId> = open.iter().cloned().collect();
                let (mut results, rest): (Vec<_>, Vec<_>) = message
                    .content
                    .drain(..)
                    .partition(|b| matches!(b, ContentBlock::ToolResult { .. }));
                results.retain(|b| match b {
                    ContentBlock::ToolResult { id, .. } => wanted.contains(id),
                    _ => false,
                });
                let answered: HashSet<ToolCallId> = results
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::ToolResult { id, .. } => Some(id.clone()),
                        _ => None,
                    })
                    .collect();
                let unanswered: Vec<ToolCallId> = open
                    .iter()
                    .filter(|id| !answered.contains(*id))
                    .cloned()
                    .collect();
                let mut content = results;
                content.extend(missing(&unanswered));
                content.extend(rest);
                open.clear();
                if !content.is_empty() {
                    out.push(Message {
                        role: Role::User,
                        content,
                    });
                }
            }
        }
    }
    if !open.is_empty() {
        out.push(Message {
            role: Role::User,
            content: missing(&open),
        });
    }
    out
}

fn missing(ids: &[ToolCallId]) -> Vec<ContentBlock> {
    ids.iter()
        .map(|id| ContentBlock::ToolResult {
            id: id.clone(),
            content: MISSING_RESULT.to_owned(),
            is_error: true,
        })
        .collect()
}

/// About four characters per token, as the providers' own fallback estimate does; used when
/// `count_tokens` fails.
pub(crate) fn estimate(request: &ChatRequest) -> TokenCount {
    // Images count by size, not by the length of their base64.
    let mut images = 0usize;
    let mut text_only = request.clone();
    for message in &mut text_only.messages {
        message.content.retain(|b| {
            let image = matches!(b, ContentBlock::Image { .. });
            images += usize::from(image);
            !image
        });
    }
    let chars = serde_json::to_string(&text_only).map_or(0, |s| s.chars().count());
    let tokens = chars.div_ceil(4) + images * manthan_providers::IMAGE_TOKENS;
    TokenCount {
        tokens: u64::try_from(tokens).unwrap_or(u64::MAX),
        exact: false,
    }
}

#[cfg(test)]
mod tests {
    use manthan_agent_protocol::{
        ToolCall, ToolOutput, ToolResult, TurnId, UnixMillis, UserContent,
    };
    use pretty_assertions::assert_eq;

    use super::*;

    fn item(turn: TurnId, kind: ItemKind) -> Item {
        Item {
            id: ItemId::new_v7(),
            turn_id: turn,
            created_at: UnixMillis(0),
            kind,
        }
    }

    fn user(turn: TurnId, text: &str) -> Item {
        item(
            turn,
            ItemKind::UserMessage {
                content: vec![UserContent::Text {
                    text: text.to_owned(),
                }],
            },
        )
    }

    fn call(turn: TurnId, id: &str) -> Item {
        item(
            turn,
            ItemKind::ToolCall(ToolCall {
                call_id: ToolCallId(id.to_owned()),
                tool: "read".to_owned(),
                input: serde_json::json!({"path": "a"}),
            }),
        )
    }

    fn result(turn: TurnId, id: &str, text: &str) -> Item {
        item(
            turn,
            ItemKind::ToolResult(ToolResult {
                call_id: ToolCallId(id.to_owned()),
                output: ToolOutput {
                    content: text.to_owned(),
                    is_error: false,
                    truncation: None,
                    images: Vec::new(),
                },
                duration_ms: 1,
            }),
        )
    }

    fn request(items: &[Item], micro: Option<ItemId>) -> ChatRequest {
        request_with(items, micro, false)
    }

    fn request_with(items: &[Item], micro: Option<ItemId>, last_reasoning: bool) -> ChatRequest {
        build(&ContextInput {
            model: "m",
            system_prompt: "sys",
            memory: &[MemoryFile {
                scope: MemoryScope::Project,
                path: "/p/AGENTS.md".into(),
                content: "be nice\n".to_owned(),
            }],
            tools: &[],
            items,
            mentions: &HashMap::new(),
            images: None,
            micro_through: micro,
            micro_inputs: false,
            reasoning_last_step_only: last_reasoning,
            max_output_tokens: None,
            reasoning: None,
        })
    }

    fn reasoning(t: TurnId, text: &str) -> Item {
        item(
            t,
            ItemKind::Reasoning {
                text: text.to_owned(),
                signature: None,
            },
        )
    }

    fn reasoning_texts(request: &ChatRequest) -> Vec<String> {
        request
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .filter_map(|b| match b {
                ContentBlock::Reasoning { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_the_latest_steps_reasoning_is_sent_when_asked() {
        let t = TurnId::new_v7();
        let items = vec![
            user(t, "fix it"),
            reasoning(t, "first thoughts"),
            call(t, "c1"),
            result(t, "c1", "file"),
            reasoning(t, "second thoughts"),
            call(t, "c2"),
            result(t, "c2", "edited"),
        ];
        assert_eq!(
            reasoning_texts(&request_with(&items, None, false)),
            ["first thoughts", "second thoughts"]
        );
        let trimmed = request_with(&items, None, true);
        assert_eq!(reasoning_texts(&trimmed), ["second thoughts"]);
        // The earlier step keeps its tool call and result.
        let calls = trimmed
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .filter(|b| matches!(b, ContentBlock::ToolUse { .. }))
            .count();
        assert_eq!(calls, 2);
        // No assistant items at all: nothing to trim.
        assert_eq!(last_step_start(&items[..1]), 0);
    }

    #[test]
    fn each_request_extends_the_previous_one() {
        let t = TurnId::new_v7();
        let mut items = vec![user(t, "hi"), call(t, "c1")];
        let first = request(&items, None);
        items.push(result(t, "c1", "contents"));
        items.push(item(
            t,
            ItemKind::AssistantText {
                text: "done".to_owned(),
            },
        ));
        let second = request(&items, None);
        assert_eq!(first.system, second.system);
        assert_eq!(
            first.system[1],
            "Instructions from /p/AGENTS.md (project memory):\n\nbe nice"
        );
        assert_eq!(first.tool_choice, ToolChoice::Auto);
        // The first request answered the open call with a placeholder; the rest is a prefix.
        assert_eq!(first.messages[..2], second.messages[..2]);
        assert_eq!(second.messages.len(), 4);
    }

    #[test]
    fn missing_results_are_filled_and_orphans_dropped() {
        let t = TurnId::new_v7();
        let items = vec![
            user(t, "hi"),
            call(t, "c1"),
            call(t, "c2"),
            result(t, "c2", "two"),
            result(t, "zz", "orphan"),
            user(t, "steer"),
        ];
        let req = request(&items, None);
        assert_eq!(req.messages.len(), 3);
        let content = &req.messages[2].content;
        assert!(matches!(&content[0], ContentBlock::ToolResult { id, .. } if id.0 == "c2"));
        assert!(
            matches!(&content[1], ContentBlock::ToolResult { id, content, is_error: true } if id.0 == "c1" && content == MISSING_RESULT)
        );
        assert!(matches!(&content[2], ContentBlock::Text { text } if text == "steer"));
    }

    #[test]
    fn summary_replaces_older_items_and_micro_stubs_results() {
        let t1 = TurnId::new_v7();
        let t2 = TurnId::new_v7();
        let old = vec![user(t1, "old"), call(t1, "c1"), result(t1, "c1", "big")];
        let mut items = old.clone();
        items.extend([user(t2, "new"), call(t2, "c2"), result(t2, "c2", "small")]);
        let micro = request(&items, Some(old[2].id));
        assert!(
            matches!(&micro.messages[2].content[0], ContentBlock::ToolResult { content, .. } if content.starts_with("[Older tool output removed"))
        );
        items.push(item(
            t2,
            ItemKind::ContextSummary(ContextSummary {
                text: "## Goal\nx".to_owned(),
                replaces_through: old[2].id,
                tokens_before: 10,
                tokens_after: 5,
            }),
        ));
        let req = request(&items, None);
        assert!(
            matches!(&req.messages[0].content[0], ContentBlock::Text { text } if text.contains("## Goal"))
        );
        // Summary and the new user message merge into one user message.
        assert!(
            matches!(&req.messages[0].content[1], ContentBlock::Text { text } if text == "new")
        );
        assert!(req.cache_points.contains(&CachePoint::Message { index: 0 }));
        assert_eq!(live_items(&items).len(), 3);
    }

    #[test]
    fn long_strings_in_old_tool_inputs_can_be_shortened() {
        let long = "y".repeat(1_000);
        let input =
            serde_json::json!({"path": "a.rs", "content": long, "edits": [{"old": long}], "n": 3});
        let short = shorten_input(&input);
        assert_eq!(short["path"], "a.rs");
        assert_eq!(short["n"], 3);
        let content = short["content"].as_str().unwrap();
        assert!(content.starts_with(&"y".repeat(INPUT_KEEP_CHARS)));
        assert!(content.ends_with("[... 800 more characters dropped to save context]"));
        assert!(short["edits"][0]["old"].as_str().unwrap().len() < 300);
        // Strings up to twice the kept length stay as they are.
        let medium = serde_json::json!({"s": "z".repeat(INPUT_KEEP_CHARS * 2)});
        assert_eq!(shorten_input(&medium), medium);
    }
}
