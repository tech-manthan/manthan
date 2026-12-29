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

pub mod audit;
mod auto;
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
    ApprovalDecision, ApprovalRequest, PermissionMode, PermissionTarget, ThreadId, ToolKind,
};
use serde::{Deserialize, Serialize};

pub use audit::{AuditLog, Audited};
pub use engine::{
    ALLOW_BYPASS_ENV, ALWAYS_ALLOW_LAYER, CliRules, EnginePolicy, HOME_ENV, LoadOptions, OrgPolicy,
    RuleEngine, default_manthan_home, load, read_settings, settings_path,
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
    /// The managed settings file an administrator installed on this machine.
    Managed,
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

impl RuleSource {
    /// Where the rule lives, for messages and `/permissions`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Builtin => "the built-in sensitive-path rules",
            Self::Managed => "managed settings",
            Self::Org => "server policy",
            Self::User => "~/.manthan/settings.json",
            Self::Project => ".manthan/settings.json",
            Self::Local => ".manthan/settings.local.json",
            Self::CliFlag => "a command-line flag",
            Self::Session => "this session",
        }
    }

    /// `true` when the user may remove such a rule (`/permissions`): rules of their own files
    /// (`~/.manthan/settings.json`, `.manthan/settings.local.json`), the command line and this
    /// session. Built-in, managed and server rules stay, and so do the rules of the shared
    /// project file, which the team edits in the repository.
    #[must_use]
    pub const fn removable(self) -> bool {
        matches!(
            self,
            Self::User | Self::Local | Self::CliFlag | Self::Session
        )
    }
}

impl From<manthan_settings::SettingsSource> for RuleSource {
    fn from(source: manthan_settings::SettingsSource) -> Self {
        use manthan_settings::SettingsSource as S;
        match source {
            S::Managed => Self::Managed,
            S::Org => Self::Org,
            S::CliFlag => Self::CliFlag,
            S::Local => Self::Local,
            S::Project => Self::Project,
            // Plugins add no rules (the merge drops them); counted with the user's own.
            S::User | S::Plugin => Self::User,
        }
    }
}

/// A `PreToolUse` hook's permission answer (the hook runner's combined outcome, mapped by the
/// agent core).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookPermission {
    /// Skip what the mode would ask; deny and ask rules and org policy still apply.
    Allow,
    /// Ask the user even if a rule or the mode allows.
    Ask,
    /// Do not run.
    Deny,
}

/// What the `PreToolUse` hooks of one call answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookVerdict {
    /// The combined answer (`deny` beats `ask` beats `allow`).
    pub permission: HookPermission,
    /// `permissionDecisionReason`: sent to the model for `deny`, shown to the user for `ask`.
    pub reason: Option<String>,
    /// The hooks that answered (command lines or URLs), for messages and the audit log.
    pub hooks: Vec<String>,
}

/// What core knows about a call besides the request: the thread and call it belongs to, and
/// the `PreToolUse` hooks' answer. The engine places the hook answer in the check order; the
/// audit log records the rest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckContext {
    /// The thread.
    pub thread_id: Option<ThreadId>,
    /// The tool call.
    pub call_id: Option<String>,
    /// The `PreToolUse` hooks' answer, when any hook gave one.
    pub hook: Option<HookVerdict>,
}

/// Places a hook's answer on top of a decision without knowing why the engine decided: `deny`
/// denies, `ask` asks unless the engine denies, `allow` changes nothing (only an engine that
/// knows which asks are the mode's may skip them). The default of
/// [`PermissionEngine::check_with`].
#[must_use]
pub fn apply_hook(decision: PermissionDecision, hook: Option<&HookVerdict>) -> PermissionDecision {
    let Some(h) = hook else { return decision };
    let names = if h.hooks.is_empty() {
        "a PreToolUse hook".to_owned()
    } else {
        format!("the PreToolUse hook {}", h.hooks.join(", "))
    };
    match (h.permission, decision) {
        (HookPermission::Deny, _) => PermissionDecision::Deny(DenyReason {
            message: match &h.reason {
                Some(r) => format!("Denied by {names}: {r}"),
                None => format!("Denied by {names}"),
            },
            rule: None,
        }),
        (HookPermission::Ask, PermissionDecision::Deny(d)) => PermissionDecision::Deny(d),
        (HookPermission::Ask, d) => {
            let asks = match &h.reason {
                Some(r) => format!("{names} asks: {r}"),
                None => format!("{names} asks for approval"),
            };
            PermissionDecision::Ask(match d {
                PermissionDecision::Ask(mut a) => {
                    a.reason = format!("{asks}; {}", a.reason);
                    a
                }
                _ => AskPrompt {
                    reason: asks,
                    suggested_rules: Vec::new(),
                },
            })
        }
        (HookPermission::Allow, d) => d,
    }
}

/// `[permissions]` in `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PermissionsConfig {
    /// Append every permission decision to `<home>/projects/<key>/audit.jsonl` (owner-only).
    /// On by default: it changes nothing the user sees.
    pub audit: bool,
    /// Auto mode may be chosen (it also needs the OS sandbox). Off by default.
    pub auto_mode: bool,
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            audit: true,
            auto_mode: false,
        }
    }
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

impl From<manthan_settings::SettingsError> for PermissionError {
    fn from(e: manthan_settings::SettingsError) -> Self {
        match e {
            manthan_settings::SettingsError::Invalid { path, message } => {
                Self::Settings { path, message }
            }
            manthan_settings::SettingsError::Io { path, source } => Self::Io { path, source },
            other => Self::Settings {
                path: PathBuf::new(),
                message: other.to_string(),
            },
        }
    }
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

    /// Checks one call with what core knows about it (thread, call, the `PreToolUse` hooks'
    /// answer). The order (`docs/specs/agent-settings.md` § Permissions v1): a hook `deny`
    /// denies; deny and ask rules of every layer (policy first) apply whatever the hook said; a
    /// hook `ask` asks; a hook `allow` skips what the mode would ask. The default places the
    /// hook answer with [`apply_hook`].
    fn check_with(&self, request: &PermissionRequest, ctx: &CheckContext) -> PermissionDecision {
        apply_hook(self.check(request), ctx.hook.as_ref())
    }

    /// [`PermissionEngine::record`] with the call's context (for the audit log).
    fn record_with(
        &self,
        request: &PermissionRequest,
        decision: &ApprovalDecision,
        ctx: &CheckContext,
    ) -> Result<(), PermissionError> {
        let _ = ctx;
        self.record(request, decision)
    }

    /// The modes that may be chosen now, in Shift+Tab order (`default`, `accept-edits`,
    /// `plan`, then `auto` and `bypass` when allowed).
    fn available_modes(&self) -> Vec<PermissionMode> {
        vec![
            PermissionMode::Default,
            PermissionMode::AcceptEdits,
            PermissionMode::Plan,
        ]
    }

    /// Why `mode` cannot be chosen now, for the user (`None`: it can, or the engine does not
    /// say).
    fn mode_refusal(&self, mode: PermissionMode) -> Option<String> {
        let _ = mode;
        None
    }

    /// `true` when managed settings lock the rules (`allowManagedPermissionRulesOnly`): no
    /// approval is remembered beyond the call, and none should be written to a file.
    fn rules_locked(&self) -> bool {
        false
    }

    /// Tells the engine whether the OS sandbox can run commands now (the sandbox calls it when
    /// it starts and when it stops working). Auto mode and `sandbox.autoAllowBashIfSandboxed`
    /// allow commands only while it can. The default ignores it.
    fn set_sandbox_available(&self, available: bool) {
        let _ = available;
    }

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
