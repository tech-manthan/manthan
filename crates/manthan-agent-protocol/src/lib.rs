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
//! Beyond the loop itself the crate names what clients see of the sandbox policy, hooks,
//! checkpoints, questions to the user, background tasks, subagents and MCP servers.
//!
//! This crate holds **types only**. Every type round-trips through JSON (see
//! `tests/fixtures/`). Enums are tagged with `"type"` in `snake_case`.

pub mod checkpoint;
pub mod error;
pub mod event;
pub mod hook;
pub mod ids;
pub mod input;
pub mod item;
pub mod mcp;
pub mod mode;
pub mod op;
pub mod sandbox;
pub mod task;
pub mod thread;
pub mod tool;
pub mod usage;

pub use checkpoint::{Checkpoint, RewindScope};
pub use error::{AgentError, AgentErrorCode};
pub use event::{Event, EventEnvelope, ItemDelta};
pub use hook::{HookEventName, HookRunStatus};
pub use ids::{
    ApprovalId, CheckpointId, InputRequestId, ItemId, TaskId, ThreadId, ToolCallId, TurnId,
};
pub use input::{InputRequest, InputResponse, InputSource};
pub use item::{
    ApprovalDecision, ApprovalDetail, ApprovalOutcome, ApprovalPrompt, ApprovalRequest,
    ContextSummary, ImagePart, ImageSource, Item, ItemKind, TodoItem, TodoStatus, ToolCall,
    ToolOutput, ToolResult, Truncation, UserContent,
};
pub use manthan_protocol::time::{Clock, SystemClock, UnixMillis};
pub use mcp::{McpServerState, McpServerStatus};
pub use mode::PermissionMode;
pub use op::{Op, ThinkingLevel, UserInput};
pub use sandbox::{NetworkAccess, SandboxMode, SandboxPolicy, SandboxStatus};
pub use task::{BackgroundTask, SubagentRun, TaskKind, TaskStatus};
pub use thread::{ForkPoint, ModelRef, Thread, Turn, TurnStatus};
pub use tool::{PathAccess, PermissionTarget, ToolKind, ToolSpec};
pub use usage::{ContextUsage, Usage};
