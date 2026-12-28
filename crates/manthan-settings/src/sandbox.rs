//! `"sandbox"` in a settings file (`docs/specs/agent-settings.md` § Sandbox). Turned into a
//! [`manthan_agent_protocol::SandboxPolicy`] per command by the agent core.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The sandbox section.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SandboxSettings {
    /// Run `bash` (and commands started by hooks and stdio MCP servers) in the OS sandbox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// In `default` and `accept-edits` modes, run sandboxed commands without asking when no
    /// rule asks or denies (auto mode does this always).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_allow_bash_if_sandboxed: Option<bool>,
    /// Let the agent ask to rerun a command the sandbox blocked outside it. `false`: a blocked
    /// command just fails.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_unsandboxed_commands: Option<bool>,
    /// Commands (rule specifiers, e.g. `docker:*`) that always run outside the sandbox, after
    /// the normal approval.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_commands: Vec<String>,
    /// Extra writable directories (absolute or `~/`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub writable_roots: Vec<PathBuf>,
    /// Network rules.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<SandboxNetworkSettings>,
}

/// `"sandbox.network"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SandboxNetworkSettings {
    /// Hosts reachable through the egress proxy: `example.org`, `*.example.org`. Merged from
    /// every layer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allowed_domains: Vec<String>,
    /// Hosts never reachable, even if allowed elsewhere.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub denied_domains: Vec<String>,
    /// Let sandboxed commands listen on loopback ports (dev servers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_local_binding: Option<bool>,
}
