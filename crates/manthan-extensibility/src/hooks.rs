//! Hooks: what a hook gets, what it may answer, and the runner core calls.
//!
//! A command hook gets [`HookInput`] as JSON on stdin and runs in the project root with
//! `MANTHAN_PROJECT_DIR` set. Exit code 0: success; stdout is parsed as [`HookOutput`] when it
//! is a JSON object, and for `UserPromptSubmit` and `SessionStart` plain stdout is added as
//! context. Exit code 2: block; stderr is the reason (sent to the model for tool events and
//! `Stop`, shown to the user otherwise). Any other exit code: a non-blocking failure, shown to
//! the user. An HTTP hook gets the same JSON as a POST body; a 2xx answer is read like stdout,
//! anything else is a non-blocking failure. Field names follow the hook formats other coding
//! agents use, so existing hook scripts work: snake_case in, camelCase out.

use std::path::PathBuf;

use async_trait::async_trait;
use manthan_agent_protocol::{HookEventName, HookRunStatus, PermissionMode};
use serde::{Deserialize, Serialize};

/// The payload of one event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookInput {
    /// The thread id.
    pub session_id: String,
    /// The session's transcript file.
    pub transcript_path: PathBuf,
    /// Current directory.
    pub cwd: PathBuf,
    /// Permission mode in use.
    pub permission_mode: PermissionMode,
    /// The event and its own fields.
    #[serde(flatten)]
    pub event: HookEventData,
}

/// Event-specific fields; the tag is `hook_event_name`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "hook_event_name")]
#[non_exhaustive]
pub enum HookEventData {
    /// Session start.
    SessionStart {
        /// `startup`, `resume`, `clear` or `compact`.
        source: String,
    },
    /// A prompt the user sent.
    UserPromptSubmit {
        /// Its text (mentions as `@path`).
        prompt: String,
    },
    /// Before a tool call.
    PreToolUse {
        /// Tool name (`bash`, `mcp__tracker__create_issue`).
        tool_name: String,
        /// Its input.
        tool_input: serde_json::Value,
        /// The call id.
        tool_use_id: String,
    },
    /// After a tool call.
    PostToolUse {
        /// Tool name.
        tool_name: String,
        /// Its input.
        tool_input: serde_json::Value,
        /// What the model will see: `{"content": "...", "is_error": false}`.
        tool_response: serde_json::Value,
        /// The call id.
        tool_use_id: String,
    },
    /// The agent wants attention.
    Notification {
        /// What it says.
        message: String,
    },
    /// The turn is about to end.
    Stop {
        /// A `Stop` hook already blocked once in this turn (avoid loops).
        stop_hook_active: bool,
    },
    /// A subagent finished.
    SubagentStop {
        /// As for `Stop`.
        stop_hook_active: bool,
    },
    /// Before compaction.
    PreCompact {
        /// `manual` or `auto`.
        trigger: String,
        /// `/compact` instructions, if any.
        #[serde(default)]
        custom_instructions: Option<String>,
    },
    /// The session ends.
    SessionEnd {
        /// `clear`, `logout`, `exit` or `other`.
        reason: String,
    },
}

impl HookEventData {
    /// The event's name.
    #[must_use]
    pub const fn name(&self) -> HookEventName {
        match self {
            Self::SessionStart { .. } => HookEventName::SessionStart,
            Self::UserPromptSubmit { .. } => HookEventName::UserPromptSubmit,
            Self::PreToolUse { .. } => HookEventName::PreToolUse,
            Self::PostToolUse { .. } => HookEventName::PostToolUse,
            Self::Notification { .. } => HookEventName::Notification,
            Self::Stop { .. } => HookEventName::Stop,
            Self::SubagentStop { .. } => HookEventName::SubagentStop,
            Self::PreCompact { .. } => HookEventName::PreCompact,
            Self::SessionEnd { .. } => HookEventName::SessionEnd,
        }
    }

    /// The string a matcher is tested against: the tool name, the start source or the compact
    /// trigger; `None` for events without one.
    #[must_use]
    pub fn match_key(&self) -> Option<&str> {
        match self {
            Self::PreToolUse { tool_name, .. } | Self::PostToolUse { tool_name, .. } => {
                Some(tool_name)
            }
            Self::SessionStart { source } => Some(source),
            Self::PreCompact { trigger, .. } => Some(trigger),
            _ => None,
        }
    }
}

/// What a hook may print (or answer over HTTP). Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HookOutput {
    /// `false` stops the agent after this event (the turn ends); default `true`.
    #[serde(rename = "continue", skip_serializing_if = "Option::is_none")]
    pub continue_: Option<bool>,
    /// Shown to the user when `continue` is `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    /// Hide the hook's output from the transcript view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suppress_output: Option<bool>,
    /// A warning shown to the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_message: Option<String>,
    /// `"block"`: stop the action (`PostToolUse`: the reason goes to the model; `Stop`: the
    /// turn goes on with the reason as a new instruction; `UserPromptSubmit`: the prompt is
    /// dropped).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// Why, for `decision`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Event-specific answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook_specific_output: Option<HookSpecificOutput>,
}

/// `hookSpecificOutput`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HookSpecificOutput {
    /// Must name the event it answers, or the block is ignored with a warning.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hook_event_name: Option<HookEventName>,
    /// `PreToolUse`: `allow` (skip asking, but never past a deny rule or org policy), `deny`
    /// or `ask`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_decision: Option<HookPermission>,
    /// Why (sent to the model for `deny`, shown to the user for `ask`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_decision_reason: Option<String>,
    /// `PreToolUse`: replacement tool input (checked again by the permission engine).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_input: Option<serde_json::Value>,
    /// `UserPromptSubmit`, `SessionStart`, `PostToolUse`: text added to the model's context.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub additional_context: Option<String>,
}

/// A hook's permission answer for `PreToolUse`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookPermission {
    /// Run without asking (deny rules and org policy still apply).
    Allow,
    /// Do not run.
    Deny,
    /// Ask the user even if a rule allows.
    Ask,
}

/// One hook's run, as core records it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookRun {
    /// The command line or URL.
    pub name: String,
    /// How it ended.
    pub status: HookRunStatus,
    /// Parsed answer (absent for failures and plain-text output).
    pub output: Option<HookOutput>,
    /// Plain stdout (success) or stderr (block, failure), capped.
    pub text: String,
    /// Wall time.
    pub duration_ms: u64,
}

/// The combined answer of every hook that matched one event. Several hooks run in parallel;
/// any block blocks, a `deny` beats `ask` beats `allow`, contexts are joined in config order,
/// the last `updated_input` in config order wins.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HookOutcome {
    /// Every run.
    pub runs: Vec<HookRun>,
    /// Set when the action is blocked, with the reason.
    pub blocked: Option<String>,
    /// `PreToolUse` permission answer.
    pub permission: Option<(HookPermission, Option<String>)>,
    /// `PreToolUse` replacement input.
    pub updated_input: Option<serde_json::Value>,
    /// Context for the model.
    pub additional_context: Vec<String>,
    /// Warnings for the user.
    pub system_messages: Vec<String>,
    /// Set when a hook said `continue: false`, with its stop reason.
    pub stop: Option<String>,
}

/// Runs the hooks configured for an event. Implemented in this crate over the merged
/// settings; core holds it as `Arc<dyn HookRunner>`.
#[async_trait]
pub trait HookRunner: Send + Sync + 'static {
    /// `true` when any hook matches this event (core skips building payloads otherwise).
    fn wants(&self, event: HookEventName) -> bool;

    /// Runs every matching hook and combines their answers. Never fails: a broken hook is a
    /// failed run in the outcome.
    async fn run(&self, input: HookInput) -> HookOutcome;
}

pub mod combine;
pub mod exec;
pub mod matcher;
pub mod runner;

pub use exec::{CommandWrapper, HookCommand};
pub use runner::{
    ConfiguredHook, HookEnvironment, HookOrigin, HookPolicy, HookSet, PluginHooks,
    SettingsHookRunner, Skipped,
};
