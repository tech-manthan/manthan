//! Rebuilding a thread from its transcript (resume, fork), and repairing a turn that never
//! ended (a crash, or a fork cut between `turn_started` and `turn_completed`).

use std::collections::HashSet;

use manthan_agent_protocol::{
    Item, ItemId, ItemKind, ModelRef, PermissionMode, Thread, TodoItem, ToolCallId, ToolOutput,
    ToolResult, TurnId, TurnStatus, UnixMillis,
};
use manthan_store::TranscriptEntry;

use crate::context::MISSING_RESULT;

/// What a transcript holds.
#[derive(Debug, Default)]
pub(crate) struct Replay {
    /// The header, if present.
    pub header: Option<Thread>,
    /// Every item, in order.
    pub items: Vec<Item>,
    /// Turns started.
    pub turns: u64,
    /// The last mode change.
    pub mode: Option<PermissionMode>,
    /// A turn without `turn_completed`.
    pub open_turn: Option<(TurnId, ModelRef)>,
    /// The plan list as the last successful `todo` call left it.
    pub todos: Vec<TodoItem>,
    /// Checkpoints that can still be rewound to, oldest first.
    pub checkpoints: Vec<manthan_store::CheckpointRecord>,
}

pub(crate) fn replay(entries: Vec<TranscriptEntry>) -> Replay {
    let mut out = Replay {
        checkpoints: crate::checkpoint::replay(&entries),
        ..Replay::default()
    };
    for entry in entries {
        match entry {
            TranscriptEntry::Thread { thread } => out.header = Some(thread),
            TranscriptEntry::TurnStarted { turn_id, model, .. } => {
                out.turns += 1;
                out.open_turn = Some((turn_id, model));
            }
            TranscriptEntry::Item { item } => out.items.push(item),
            TranscriptEntry::TurnCompleted { turn_id, .. } => {
                if out.open_turn.as_ref().is_some_and(|(t, _)| *t == turn_id) {
                    out.open_turn = None;
                }
            }
            TranscriptEntry::ModeChanged { mode, .. } => out.mode = Some(mode),
            // A rewind of the conversation drops the later items from the model's context.
            TranscriptEntry::Rewound {
                scope:
                    manthan_agent_protocol::RewindScope::Conversation
                    | manthan_agent_protocol::RewindScope::Both,
                through_item,
                ..
            } => {
                if let Some(len) = crate::checkpoint::kept_len(&out.items, through_item) {
                    out.items.truncate(len);
                }
            }
            _ => {}
        }
    }
    // The plan as the conversation left it (a `/clear` empties it).
    out.todos = todos_of(&out.items[crate::compact::since_clear(&out.items)..]);
    out
}

/// The input of the last `todo` call whose result was not an error.
pub(crate) fn todos_of(items: &[Item]) -> Vec<TodoItem> {
    let ok: HashSet<&ToolCallId> = items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::ToolResult(r) if !r.output.is_error => Some(&r.call_id),
            _ => None,
        })
        .collect();
    items
        .iter()
        .rev()
        .find_map(|i| match &i.kind {
            ItemKind::ToolCall(c) if c.tool == "todo" && ok.contains(&c.call_id) => {
                serde_json::from_value::<Vec<TodoItem>>(c.input.get("todos")?.clone()).ok()
            }
            _ => None,
        })
        .unwrap_or_default()
}

/// Tool calls of `turn` that have no result, in order.
pub(crate) fn unanswered(items: &[Item], turn: TurnId) -> Vec<ToolCallId> {
    let answered: HashSet<&ToolCallId> = items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::ToolResult(r) => Some(&r.call_id),
            _ => None,
        })
        .collect();
    items
        .iter()
        .filter(|i| i.turn_id == turn)
        .filter_map(|i| match &i.kind {
            ItemKind::ToolCall(c) if !answered.contains(&c.call_id) => Some(c.call_id.clone()),
            _ => None,
        })
        .collect()
}

/// A result for a call that never got one.
pub(crate) fn missing_result(
    turn: TurnId,
    call_id: ToolCallId,
    at: UnixMillis,
    text: &str,
) -> Item {
    Item {
        id: ItemId::new_v7(),
        turn_id: turn,
        created_at: at,
        kind: ItemKind::ToolResult(ToolResult {
            call_id,
            output: ToolOutput {
                content: text.to_owned(),
                is_error: true,
                truncation: None,
                images: Vec::new(),
            },
            duration_ms: 0,
        }),
    }
}

/// The entries that close an open turn: a result for each unanswered call, then
/// `turn_completed` as interrupted.
pub(crate) fn close_open_turn(
    items: &[Item],
    turn: TurnId,
    at: UnixMillis,
) -> (Vec<Item>, TranscriptEntry) {
    let results = unanswered(items, turn)
        .into_iter()
        .map(|call| missing_result(turn, call, at, MISSING_RESULT))
        .collect();
    let done = TranscriptEntry::TurnCompleted {
        turn_id: turn,
        status: TurnStatus::Interrupted,
        usage: manthan_agent_protocol::Usage::default(),
        error: None,
        context: None,
        at,
    };
    (results, done)
}
