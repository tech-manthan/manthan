//! Agent wire types: the vocabulary every agent crate and every client shares.
//!
//! A **thread** is one conversation (a session). It holds **turns**: one user request and
//! everything the agent did to answer it. A turn is a list of **items** (user message, assistant
//! text, reasoning, tool call, tool result, approval request, approval decision, error, context
//! summary). While a turn runs, the agent core emits **events** (item started, item delta, item
//! completed, ...) and clients send **operations** ([`Op`]: start a turn, steer, interrupt, ...).
//!
//! The model follows the Codex app-server thread/turn/item protocol, so the planned JSON-RPC
//! app-server is a thin mapping (`docs/specs/agent-interfaces.md` § Codex mapping).
//!
//! This crate holds **types only**. Every type round-trips through JSON (see
//! `tests/fixtures/`). Enums are tagged with `"type"` in `snake_case`.

pub mod error;
pub mod event;
pub mod ids;
pub mod item;
pub mod mode;
pub mod op;
pub mod thread;
pub mod tool;
pub mod usage;

pub use error::{AgentError, AgentErrorCode};
pub use event::{Event, EventEnvelope, ItemDelta};
pub use ids::{ApprovalId, ItemId, ThreadId, ToolCallId, TurnId};
pub use item::{
    ApprovalDecision, ApprovalDetail, ApprovalOutcome, ApprovalPrompt, ApprovalRequest,
    ContextSummary, Item, ItemKind, TodoItem, TodoStatus, ToolCall, ToolOutput, ToolResult,
    Truncation, UserContent,
};
pub use manthan_protocol::time::{Clock, SystemClock, UnixMillis};
pub use mode::PermissionMode;
pub use op::{Op, ThinkingLevel, UserInput};
pub use thread::{ForkPoint, ModelRef, Thread, Turn, TurnStatus};
pub use tool::{PathAccess, PermissionTarget, ToolKind, ToolSpec};
pub use usage::{ContextUsage, Usage};
