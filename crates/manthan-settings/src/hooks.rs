//! `"hooks"` in a settings file: which commands or URLs run at which event
//! (`docs/specs/agent-extensions.md` § Hooks). The runner is in `manthan-extensibility`.

use std::collections::BTreeMap;

use manthan_agent_protocol::HookEventName;
use serde::{Deserialize, Serialize};

/// Hooks by event, e.g. `{"PreToolUse": [{"matcher": "Bash", "hooks": [...]}]}`.
pub type HooksSettings = BTreeMap<HookEventName, Vec<HookMatcher>>;

/// A group of hooks for the calls a matcher selects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HookMatcher {
    /// For tool events: a tool name, `A|B`, a regular expression, or `*` / absent for every
    /// tool (`mcp__tracker__.*` selects one MCP server). For `SessionStart`: `startup`,
    /// `resume`, `clear` or `compact`; for `PreCompact`: `manual` or `auto`. Ignored for the
    /// other events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    /// What runs, in order of the list (all of them run, in parallel).
    pub hooks: Vec<HookHandler>,
}

/// One hook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum HookHandler {
    /// A shell command; the event payload is its stdin as JSON.
    Command {
        /// Command line, run with the user's shell in the project root.
        command: String,
        /// Seconds before it is killed (default `hooks.default_timeout_secs`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
    },
    /// An HTTP endpoint; the payload is POSTed as JSON and the answer read like a command's
    /// stdout.
    Http {
        /// `https` URL (`http` only for loopback addresses).
        url: String,
        /// Extra headers. Values may name environment variables as `${VAR}`; secrets are never
        /// written in the file itself.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
        /// Seconds before the request is abandoned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<u64>,
    },
}
