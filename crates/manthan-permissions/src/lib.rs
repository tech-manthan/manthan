//! Permissions: every tool call is checked here before it runs
//! (ARCHITECTURE-PLAN §11).
//!
//! Order: org policy (server flags) → deny rules → ask rules → allow rules and session
//! approvals → mode default. Deny always beats allow. Shell commands are parsed and each sub-command of
//! `a && b | c` is checked on its own. When the answer is [`PermissionDecision::Ask`], the
//! agent core asks the user through [`ApprovalUi`] and reports the answer back with
//! [`PermissionEngine::record`].
//!
//! Contract: `docs/specs/agent-interfaces.md` § Permissions.

mod commands;
mod engine;
mod paths;
mod rule;
mod sensitive;
pub mod settings;
mod shell;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use std::path::PathBuf;

use async_trait::async_trait;
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalRequest, PermissionMode, PermissionTarget, ToolKind,
};
use serde::{Deserialize, Serialize};

pub use engine::{
    ALLOW_BYPASS_ENV, ALWAYS_ALLOW_LAYER, CliRules, HOME_ENV, LoadOptions, OrgPolicy, RuleEngine,
    default_manthan_home, load, read_settings, settings_path,
};
pub use settings::{PermissionSettings, SettingsFile, SettingsLayer};

/// The built-in sensitive-path deny rules (`Read(...)` patterns) for this user home and
/// Manthan home, e.g. for tools that walk directories and want to skip them.
pub fn builtin_sensitive_rules(
    user_home: Option<&std::path::Path>,
    manthan_home: &std::path::Path,
) -> Vec<String> {
    sensitive::patterns(user_home, manthan_home)
}

/// One tool call to check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// Tool name.
    pub tool: String,
    /// Tool kind.
    pub kind: ToolKind,
    /// What it touches.
    pub target: PermissionTarget,
    /// Raw input (for MCP-style rules later; today's rules match on `target`).
    pub input: serde_json::Value,
    /// Project root (absolute).
    pub project_root: PathBuf,
}

/// The engine's verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PermissionDecision {
    /// Run without asking.
    Allow {
        /// The rule that allowed it, or `None` for the mode default.
        rule: Option<Rule>,
    },
    /// Ask the user first.
    Ask(AskPrompt),
    /// Do not run; the reason goes back to the model.
    Deny(DenyReason),
}

/// Why the engine asks, and which rules an "always" answer would write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskPrompt {
    /// Why it asks, for the prompt ("edits need approval in default mode").
    pub reason: String,
    /// Rules "allow for session" / "always allow" would add, e.g. `Bash(npm test:*)`. One per
    /// sub-command that needed approval.
    pub suggested_rules: Vec<String>,
}

/// Why a call was denied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DenyReason {
    /// Message for the model, e.g. "Denied by rule Bash(git push:*) in .manthan/settings.json".
    pub message: String,
    /// The rule that denied it (`None`: mode, e.g. edits in plan mode).
    pub rule: Option<Rule>,
}

/// A rule's effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleEffect {
    /// Run without asking.
    Allow,
    /// Always ask, even if an allow rule or the mode would allow.
    Ask,
    /// Never run.
    Deny,
}

/// Where a rule came from (shown by `/permissions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleSource {
    /// Built in (sensitive-path denies, read-only commands).
    Builtin,
    /// Org policy pushed by Manthan Server (client-visible flags).
    Org,
    /// `~/.manthan/settings.json`.
    User,
    /// `<project>/.manthan/settings.json`.
    Project,
    /// `<project>/.manthan/settings.local.json`.
    Local,
    /// `--allow` / `--deny` on the command line.
    CliFlag,
    /// Approved "for this session"; gone when the session ends.
    Session,
}

/// One rule, e.g. `Bash(npm test:*)` → allow, from the project file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rule {
    /// Pattern text (`docs/specs/agent-interfaces.md` § Rule syntax).
    pub pattern: String,
    /// Effect.
    pub effect: RuleEffect,
    /// Origin.
    pub source: RuleSource,
}

/// Errors of the engine.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PermissionError {
    /// A rule pattern does not parse.
    #[error("invalid rule {pattern:?}: {message}")]
    InvalidRule {
        /// The pattern.
        pattern: String,
        /// What is wrong.
        message: String,
    },
    /// A settings file is invalid JSON or has unknown keys.
    #[error("{path}: {message}")]
    Settings {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// The mode is not allowed (bypass without `MANTHAN_CLI_ALLOW_BYPASS=1`, or disabled by
    /// the server flag `agent.bypass_mode_allowed`).
    #[error("mode {0:?} is not allowed here")]
    ModeNotAllowed(PermissionMode),
    /// Writing a settings file failed.
    #[error("writing {path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Cause.
        source: std::io::Error,
    },
}

/// The permission engine. Synchronous: `check` reads file metadata and directory listings (never
/// file contents) to resolve symlinks and globs; `record` and `remove_rule` may write a settings
/// file (small, done inline).
pub trait PermissionEngine: Send + Sync + 'static {
    /// Checks one call against policy, rules, session approvals and the mode.
    fn check(&self, request: &PermissionRequest) -> PermissionDecision;

    /// Applies the user's answer to an `Ask`: remembers session rules, writes "always" rules
    /// to the project settings file. `AllowOnce`, `EditThenAllow` and `Deny` change nothing.
    fn record(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
    ) -> Result<(), PermissionError>;

    /// The current mode.
    fn mode(&self) -> PermissionMode;

    /// Switches mode.
    fn set_mode(&self, mode: PermissionMode) -> Result<(), PermissionError>;

    /// Every active rule with its source, deny rules first (for `/permissions`).
    fn rules(&self) -> Vec<Rule>;

    /// Removes a rule (from memory, and from its file for user/project/local rules).
    /// Builtin and org rules cannot be removed.
    fn remove_rule(&self, rule: &Rule) -> Result<(), PermissionError>;
}

/// Asks the user. The CLI implements it with its approval prompt; editor clients will do it over
/// the app-server protocol. Dropping the future (interrupt) abandons the question.
#[async_trait]
pub trait ApprovalUi: Send + Sync + 'static {
    /// Shows the request and waits for the answer.
    async fn ask(&self, request: ApprovalRequest) -> ApprovalDecision;
}
