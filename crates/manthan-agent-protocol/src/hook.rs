//! Hook events (ARCHITECTURE-PLAN §7.1): the points in a session where user-configured
//! commands or HTTP endpoints run. The runner and the payload types live in
//! `manthan-extensibility`; the names are here because clients show hook runs.

use serde::{Deserialize, Serialize};

/// The events a hook can be attached to. Spelled in PascalCase in JSON (`"PreToolUse"`), as
/// in settings files, unlike the other enums of this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[non_exhaustive]
pub enum HookEventName {
    /// A session started, resumed, was cleared or compacted.
    SessionStart,
    /// The user sent a message, before the model sees it.
    UserPromptSubmit,
    /// Before a tool call runs, before the permission check.
    PreToolUse,
    /// After a tool call returned.
    PostToolUse,
    /// The agent wants the user's attention (an approval or a question is waiting, or it has
    /// been idle).
    Notification,
    /// The model finished its answer and the turn is about to end.
    Stop,
    /// A subagent finished.
    SubagentStop,
    /// Before compaction, manual or automatic.
    PreCompact,
    /// The session ends.
    SessionEnd,
}

impl HookEventName {
    /// Every event, in the order above.
    pub const ALL: [Self; 9] = [
        Self::SessionStart,
        Self::UserPromptSubmit,
        Self::PreToolUse,
        Self::PostToolUse,
        Self::Notification,
        Self::Stop,
        Self::SubagentStop,
        Self::PreCompact,
        Self::SessionEnd,
    ];
}

/// How one hook run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum HookRunStatus {
    /// It ran and let the action go on (possibly with added context or changed input).
    Succeeded,
    /// It stopped the action (a tool call, a prompt, the end of a turn).
    Blocked,
    /// It failed (non-blocking error); the action went on.
    Failed,
    /// It ran past its timeout and was killed; the action went on.
    TimedOut,
}
