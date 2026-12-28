//! Background work: shell commands left running, subagents and scheduled runs.

use manthan_protocol::time::UnixMillis;
use serde::{Deserialize, Serialize};

use crate::ids::{TaskId, ThreadId, ToolCallId};
use crate::thread::ModelRef;

/// What kind of work a task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TaskKind {
    /// A shell command started in the background (`bash` with `run_in_background`).
    Shell,
    /// A subagent running in the background.
    Subagent,
    /// A scheduled or recurring prompt.
    Scheduled,
}

/// Where a task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    /// Running (or, for a scheduled task, waiting for its next run).
    Running,
    /// Finished on its own.
    Completed,
    /// Ended with an error or a non-zero exit code.
    Failed,
    /// Stopped by the user or the agent.
    Killed,
}

/// One background task, as clients list it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BackgroundTask {
    /// Id (the monitor tool and `Op::KillTask` use it).
    pub id: TaskId,
    /// Kind.
    pub kind: TaskKind,
    /// One line: the command, the subagent's task, the schedule.
    pub title: String,
    /// Status.
    pub status: TaskStatus,
    /// When it started.
    pub started_at: UnixMillis,
    /// When it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<UnixMillis>,
    /// Exit code of a shell task that ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// A subagent: a child thread started by the `task` tool with its own context, prompt, tools
/// and model. Its events travel on its own thread id; the parent sees this summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SubagentRun {
    /// The child thread.
    pub thread_id: ThreadId,
    /// The parent's `task` tool call that started it.
    pub parent_call_id: ToolCallId,
    /// The agent definition's name (`.manthan/agents/<name>.md`), or `general` for the built-in
    /// one.
    pub agent: String,
    /// The model it uses.
    pub model: ModelRef,
    /// It runs in the background (the parent's turn does not wait for it).
    #[serde(default)]
    pub background: bool,
    /// The background task that tracks it, when `background` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
}
