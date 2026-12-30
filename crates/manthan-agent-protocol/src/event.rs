//! Streaming events from the agent core to clients.
//!
//! Order within a thread is the `seq` order. For one item: `ItemStarted`, zero or more
//! `ItemDelta`, then `ItemCompleted` with the final item. Non-streamed items (tool results,
//! approval decisions) may arrive as `ItemCompleted` alone. `manthan exec --output stream-json`
//! prints one [`EventEnvelope`] per line.

use manthan_protocol::time::UnixMillis;
use serde::{Deserialize, Serialize};

use crate::checkpoint::{Checkpoint, RewindScope};
use crate::error::AgentError;
use crate::hook::{HookEventName, HookRunStatus};
use crate::ids::{CheckpointId, InputRequestId, ItemId, ThreadId, TurnId};
use crate::input::InputRequest;
use crate::item::{ApprovalRequest, Item, TodoItem};
use crate::mcp::McpServerStatus;
use crate::mode::PermissionMode;
use crate::task::{BackgroundTask, SubagentRun};
use crate::thread::{ModelRef, Thread, TurnStatus};
use crate::usage::{ContextUsage, Usage};

/// An event with its thread, sequence number and time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EventEnvelope {
    /// Thread.
    pub thread_id: ThreadId,
    /// Per-thread sequence number, from 0, without gaps.
    pub seq: u64,
    /// When the core emitted it.
    pub at: UnixMillis,
    /// The event.
    pub event: Event,
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Event {
    /// A thread started, resumed, or was forked; carries its current state.
    ThreadStarted {
        /// The thread.
        thread: Thread,
    },
    /// A turn started.
    TurnStarted {
        /// Turn.
        turn_id: TurnId,
        /// Model it uses.
        model: ModelRef,
    },
    /// An item started (streamed items start empty).
    ItemStarted {
        /// The item as far as known.
        item: Item,
    },
    /// More content for a streaming item.
    ItemDelta {
        /// Item.
        item_id: ItemId,
        /// The new piece.
        delta: ItemDelta,
    },
    /// An item is final.
    ItemCompleted {
        /// The final item.
        item: Item,
    },
    /// The agent waits for an approval; answer through `ApprovalUi` (or `Op::Approve` in
    /// protocol clients).
    ApprovalRequested {
        /// The request.
        request: ApprovalRequest,
    },
    /// The plan list changed.
    TodosUpdated {
        /// The whole list.
        todos: Vec<TodoItem>,
    },
    /// Token use and context fill after a model call.
    TokenUsage {
        /// Turn.
        turn_id: TurnId,
        /// Usage of the call that just finished.
        last: Usage,
        /// Sum over the turn so far.
        turn_total: Usage,
        /// Context-window fill.
        context: ContextUsage,
    },
    /// Older context was compacted (the summary item follows as `ItemCompleted`).
    Compacted {
        /// Tokens before.
        tokens_before: u64,
        /// Tokens after.
        tokens_after: u64,
    },
    /// The permission mode changed.
    ModeChanged {
        /// New mode.
        mode: PermissionMode,
    },
    /// The model for following turns changed.
    ModelChanged {
        /// New model.
        model: ModelRef,
    },
    /// The thinking level for following turns changed (`None`: the configured default).
    ThinkingChanged {
        /// New level.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<crate::op::ThinkingLevel>,
    },
    /// The output style for following turns changed (`default`: none).
    OutputStyleChanged {
        /// The style's name.
        name: String,
    },
    /// A non-fatal problem worth showing (retrying after 429, memory file unreadable, ...).
    Warning {
        /// Message.
        message: String,
    },
    /// A hook ran (shown in the transcript view; its output is not sent to the model unless the
    /// hook added context).
    HookCompleted {
        /// The event it was attached to.
        event: HookEventName,
        /// The hook's name: the command line or URL, shortened.
        name: String,
        /// How it ended.
        status: HookRunStatus,
        /// What it said (the reason for a block, the error), at most a few lines.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// Wall time in milliseconds.
        duration_ms: u64,
    },
    /// A checkpoint was taken after a turn that changed files.
    CheckpointCreated {
        /// The checkpoint.
        checkpoint: Checkpoint,
    },
    /// Files, the conversation or both were restored to a checkpoint (`Op::Rewind`).
    Rewound {
        /// The checkpoint restored.
        checkpoint_id: CheckpointId,
        /// What was restored.
        scope: RewindScope,
        /// `true`: restored to the state before the checkpoint's turn (`Op::RewindBefore`),
        /// so the checkpoint itself is gone too.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        before: bool,
    },
    /// The agent waits for an answer to a question (`ask_user`, MCP elicitation); answer with
    /// `Op::ProvideInput`.
    InputRequested {
        /// The question.
        request: InputRequest,
    },
    /// A question was answered or withdrawn (the turn was interrupted).
    InputResolved {
        /// The question.
        request_id: InputRequestId,
    },
    /// A subagent started; its own events carry `subagent.thread_id`.
    SubagentStarted {
        /// The subagent.
        subagent: SubagentRun,
    },
    /// A subagent finished; its summary is what the parent's model gets.
    SubagentCompleted {
        /// The child thread.
        thread_id: ThreadId,
        /// How its last turn ended.
        status: TurnStatus,
        /// The summary handed back.
        summary: String,
    },
    /// A background task started or changed status.
    TaskUpdated {
        /// The task as it is now.
        task: BackgroundTask,
    },
    /// An MCP server's state changed.
    McpServerUpdated {
        /// Its status.
        server: McpServerStatus,
    },
    /// The thread's title changed (`Op::SetTitle`, or the first message).
    TitleChanged {
        /// New title.
        title: String,
    },
    /// A turn ended.
    TurnCompleted {
        /// Turn.
        turn_id: TurnId,
        /// How it ended.
        status: TurnStatus,
        /// Total usage of the turn.
        usage: Usage,
        /// Set when `status` is `failed`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<AgentError>,
    },
}

/// A piece of streamed item content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ItemDelta {
    /// Assistant text.
    Text {
        /// Appended text.
        text: String,
    },
    /// Reasoning text.
    Reasoning {
        /// Appended text.
        text: String,
    },
    /// A fragment of a tool call's JSON input (arrives before the call is complete).
    ToolInput {
        /// Appended JSON text.
        json: String,
    },
    /// Live output of a running tool (bash), for display only; the model gets the final result.
    ToolOutput {
        /// Appended output.
        text: String,
    },
}
