//! The org policy from Manthan Server: the client-visible `agent.*` flags (`GET /v1/flags`)
//! and the optional policy body (`GET /v1/agent/policy`, a [`SettingsFile`]).
//!
//! [`OrgFlags::from_flags`] reads the flags a client fetched; [`org_layer`] folds the flags
//! that are settings (default mode, bypass, network allow list, MCP server lists, hooks lock)
//! into the policy body, which then becomes the `org` layer. The other flags (subagent cap,
//! vision model, org memory, ...) stay in [`OrgFlags`] for the parts of the agent that read
//! them, through [`crate::EffectiveSettings::org_flags`].
//!
//! Flags are policy: they only tighten what local settings allow, except
//! `agent.media.vision_model` and `agent.memory.org_memory`, which supply defaults.

use std::collections::BTreeMap;

use manthan_agent_protocol::PermissionMode;
use serde::{Deserialize, Serialize};

use crate::file::SettingsFile;
use crate::sandbox::{SandboxNetworkSettings, SandboxSettings};

/// `agent.default_permission_mode` (enum of the mode names, or `unset`).
pub const DEFAULT_PERMISSION_MODE: &str = "agent.default_permission_mode";
/// `agent.bypass_mode_allowed` (bool, default true).
pub const BYPASS_MODE_ALLOWED: &str = "agent.bypass_mode_allowed";
/// `agent.compaction.threshold` (int percent; 0 = unset).
pub const COMPACTION_THRESHOLD: &str = "agent.compaction.threshold";
/// `agent.auto_mode_allowed` (bool, default true).
pub const AUTO_MODE_ALLOWED: &str = "agent.auto_mode_allowed";
/// `agent.sandbox.required` (bool, default false).
pub const SANDBOX_REQUIRED: &str = "agent.sandbox.required";
/// `agent.sandbox.network_allowlist` (list of hosts).
pub const SANDBOX_NETWORK_ALLOWLIST: &str = "agent.sandbox.network_allowlist";
/// `agent.mcp.allowed_servers` (list of names; empty = no limit).
pub const MCP_ALLOWED_SERVERS: &str = "agent.mcp.allowed_servers";
/// `agent.mcp.denied_servers` (list of names).
pub const MCP_DENIED_SERVERS: &str = "agent.mcp.denied_servers";
/// `agent.hooks.managed_only` (bool, default false).
pub const HOOKS_MANAGED_ONLY: &str = "agent.hooks.managed_only";
/// `agent.plugins.allowed_marketplaces` (list; empty = no limit).
pub const PLUGINS_ALLOWED_MARKETPLACES: &str = "agent.plugins.allowed_marketplaces";
/// `agent.subagents.max_parallel` (int).
pub const SUBAGENTS_MAX_PARALLEL: &str = "agent.subagents.max_parallel";
/// `agent.media.vision_model` (string `<provider>/<model>`, empty = none).
pub const MEDIA_VISION_MODEL: &str = "agent.media.vision_model";
/// `agent.memory.org_memory` (string, empty = none).
pub const MEMORY_ORG_MEMORY: &str = "agent.memory.org_memory";

/// Every client-visible `agent.*` flag the agent reads.
pub const AGENT_FLAGS: [&str; 13] = [
    DEFAULT_PERMISSION_MODE,
    BYPASS_MODE_ALLOWED,
    COMPACTION_THRESHOLD,
    AUTO_MODE_ALLOWED,
    SANDBOX_REQUIRED,
    SANDBOX_NETWORK_ALLOWLIST,
    MCP_ALLOWED_SERVERS,
    MCP_DENIED_SERVERS,
    HOOKS_MANAGED_ONLY,
    PLUGINS_ALLOWED_MARKETPLACES,
    SUBAGENTS_MAX_PARALLEL,
    MEDIA_VISION_MODEL,
    MEMORY_ORG_MEMORY,
];

/// The `agent.*` flags, typed. `None` / empty: the server did not say (or the flag does not
/// exist on that server), so local settings apply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrgFlags {
    /// Mode a session starts in unless settings or `--mode` say otherwise.
    pub default_permission_mode: Option<PermissionMode>,
    /// `false`: `bypass` cannot be chosen.
    pub bypass_mode_allowed: Option<bool>,
    /// Auto-compaction threshold, percent of the context window (1–100).
    pub compaction_threshold: Option<u8>,
    /// `false`: `auto` cannot be chosen.
    pub auto_mode_allowed: Option<bool>,
    /// `true`: `bash` is refused unless the OS sandbox is available.
    pub sandbox_required: Option<bool>,
    /// Hosts sandboxed commands may reach, added to `sandbox.network.allowedDomains`.
    pub sandbox_network_allowlist: Vec<String>,
    /// MCP server names users may add; empty = no limit.
    pub mcp_allowed_servers: Vec<String>,
    /// MCP server names nobody may use.
    pub mcp_denied_servers: Vec<String>,
    /// `true`: only managed and org hooks run.
    pub hooks_managed_only: Option<bool>,
    /// Marketplace names or URLs plugins may come from; empty = no limit.
    pub plugins_allowed_marketplaces: Vec<String>,
    /// Cap on subagents running at once.
    pub subagents_max_parallel: Option<u32>,
    /// Default vision fallback model, `<provider>/<model>`.
    pub media_vision_model: Option<String>,
    /// Org memory text added to every session.
    pub memory_org_memory: Option<String>,
}

impl OrgFlags {
    /// Reads the `agent.*` flags out of a `GET /v1/flags` map. Flags of the wrong type are
    /// skipped and named in the returned warnings; unknown flags are ignored (newer servers).
    #[must_use]
    pub fn from_flags(flags: &BTreeMap<String, serde_json::Value>) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let get = |key: &str| flags.get(key);
        let mut out = Self::default();
        let mut wrong = |key: &str, want: &str| {
            warnings.push(format!("server flag {key} is not {want}; ignored"));
        };
        if let Some(v) = get(DEFAULT_PERMISSION_MODE) {
            match v.as_str() {
                // The server's default: no opinion, the local settings decide.
                Some("unset") => {}
                _ => match serde_json::from_value::<PermissionMode>(v.clone()) {
                    Ok(m) => out.default_permission_mode = Some(m),
                    Err(_) => wrong(DEFAULT_PERMISSION_MODE, "a permission mode"),
                },
            }
        }
        for (key, slot) in [
            (BYPASS_MODE_ALLOWED, &mut out.bypass_mode_allowed),
            (AUTO_MODE_ALLOWED, &mut out.auto_mode_allowed),
            (SANDBOX_REQUIRED, &mut out.sandbox_required),
            (HOOKS_MANAGED_ONLY, &mut out.hooks_managed_only),
        ] {
            if let Some(v) = get(key) {
                match v.as_bool() {
                    Some(b) => *slot = Some(b),
                    None => wrong(key, "true or false"),
                }
            }
        }
        if let Some(v) = get(COMPACTION_THRESHOLD).filter(|v| v.as_u64() != Some(0)) {
            // 0 is the server's default: the local setting decides.
            match v
                .as_u64()
                .and_then(|p| u8::try_from(p).ok())
                .filter(|p| (1..=100).contains(p))
            {
                Some(p) => out.compaction_threshold = Some(p),
                None => wrong(COMPACTION_THRESHOLD, "a percentage from 1 to 100"),
            }
        }
        if let Some(v) = get(SUBAGENTS_MAX_PARALLEL) {
            match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
                Some(n) => out.subagents_max_parallel = Some(n),
                None => wrong(SUBAGENTS_MAX_PARALLEL, "a whole number"),
            }
        }
        for (key, slot) in [
            (
                SANDBOX_NETWORK_ALLOWLIST,
                &mut out.sandbox_network_allowlist,
            ),
            (MCP_ALLOWED_SERVERS, &mut out.mcp_allowed_servers),
            (MCP_DENIED_SERVERS, &mut out.mcp_denied_servers),
            (
                PLUGINS_ALLOWED_MARKETPLACES,
                &mut out.plugins_allowed_marketplaces,
            ),
        ] {
            if let Some(v) = get(key) {
                match string_list(v) {
                    Some(list) => *slot = list,
                    None => wrong(key, "a list of strings"),
                }
            }
        }
        for (key, slot) in [
            (MEDIA_VISION_MODEL, &mut out.media_vision_model),
            (MEMORY_ORG_MEMORY, &mut out.memory_org_memory),
        ] {
            if let Some(v) = get(key) {
                match v.as_str() {
                    Some("") => {}
                    Some(s) => *slot = Some(s.to_owned()),
                    None => wrong(key, "text"),
                }
            }
        }
        (out, warnings)
    }

    /// `true` when `name` may be used as an MCP server name under these flags.
    #[must_use]
    pub fn mcp_server_allowed(&self, name: &str) -> bool {
        !self.mcp_denied_servers.iter().any(|d| d == name)
            && (self.mcp_allowed_servers.is_empty()
                || self.mcp_allowed_servers.iter().any(|a| a == name))
    }
}

fn string_list(v: &serde_json::Value) -> Option<Vec<String>> {
    v.as_array()?
        .iter()
        .map(|e| e.as_str().map(str::to_owned))
        .collect()
}

/// The `org` layer: the policy body from `GET /v1/agent/policy` (if the server offers one) with
/// the setting-like flags folded in. Flags only tighten: a `false` bypass flag disables bypass
/// even if the body says otherwise, the flag's MCP allow list narrows the body's, and deny
/// lists add up.
#[must_use]
pub fn org_layer(flags: &OrgFlags, policy: Option<&SettingsFile>) -> SettingsFile {
    let mut out = policy.cloned().unwrap_or_default();
    if out.permissions.default_mode.is_none() {
        out.permissions.default_mode = flags.default_permission_mode;
    }
    if flags.bypass_mode_allowed == Some(false) {
        out.permissions.disable_bypass_mode = Some(true);
    }
    if !flags.sandbox_network_allowlist.is_empty() {
        let sandbox = out.sandbox.get_or_insert_with(SandboxSettings::default);
        let network = sandbox
            .network
            .get_or_insert_with(SandboxNetworkSettings::default);
        for host in &flags.sandbox_network_allowlist {
            if !network.allowed_domains.contains(host) {
                network.allowed_domains.push(host.clone());
            }
        }
    }
    if !flags.mcp_allowed_servers.is_empty() {
        out.allowed_mcp_servers = Some(match out.allowed_mcp_servers.take() {
            Some(body) => body
                .into_iter()
                .filter(|n| flags.mcp_allowed_servers.contains(n))
                .collect(),
            None => flags.mcp_allowed_servers.clone(),
        });
    }
    for name in &flags.mcp_denied_servers {
        if !out.denied_mcp_servers.contains(name) {
            out.denied_mcp_servers.push(name.clone());
        }
    }
    if flags.hooks_managed_only == Some(true) {
        out.allow_managed_hooks_only = Some(true);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flags(v: serde_json::Value) -> BTreeMap<String, serde_json::Value> {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn reads_every_agent_flag() {
        let (f, warnings) = OrgFlags::from_flags(&flags(json!({
            "agent.default_permission_mode": "plan",
            "agent.bypass_mode_allowed": false,
            "agent.compaction.threshold": 70,
            "agent.auto_mode_allowed": false,
            "agent.sandbox.required": true,
            "agent.sandbox.network_allowlist": ["crates.io", "*.crates.io"],
            "agent.mcp.allowed_servers": ["tracker"],
            "agent.mcp.denied_servers": ["evil"],
            "agent.hooks.managed_only": true,
            "agent.plugins.allowed_marketplaces": ["acme"],
            "agent.subagents.max_parallel": 2,
            "agent.media.vision_model": "manthan/vision",
            "agent.memory.org_memory": "Use the staging cluster.",
            "auth.signup.mode": "open"
        })));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(f.default_permission_mode, Some(PermissionMode::Plan));
        assert_eq!(f.bypass_mode_allowed, Some(false));
        assert_eq!(f.compaction_threshold, Some(70));
        assert_eq!(f.auto_mode_allowed, Some(false));
        assert_eq!(f.sandbox_required, Some(true));
        assert_eq!(f.sandbox_network_allowlist, ["crates.io", "*.crates.io"]);
        assert_eq!(f.mcp_allowed_servers, ["tracker"]);
        assert_eq!(f.mcp_denied_servers, ["evil"]);
        assert_eq!(f.hooks_managed_only, Some(true));
        assert_eq!(f.plugins_allowed_marketplaces, ["acme"]);
        assert_eq!(f.subagents_max_parallel, Some(2));
        assert_eq!(f.media_vision_model.as_deref(), Some("manthan/vision"));
        assert_eq!(
            f.memory_org_memory.as_deref(),
            Some("Use the staging cluster.")
        );
        assert!(f.mcp_server_allowed("tracker"));
        assert!(!f.mcp_server_allowed("evil"));
        assert!(!f.mcp_server_allowed("other"));
    }

    #[test]
    fn wrong_types_are_skipped_with_a_warning_and_empty_strings_are_none() {
        let (f, warnings) = OrgFlags::from_flags(&flags(json!({
            "agent.default_permission_mode": "yolo",
            "agent.bypass_mode_allowed": "no",
            "agent.compaction.threshold": 400,
            "agent.subagents.max_parallel": -1,
            "agent.mcp.denied_servers": ["a", 3],
            "agent.media.vision_model": "",
            "agent.memory.org_memory": 5
        })));
        assert_eq!(f, OrgFlags::default());
        assert_eq!(warnings.len(), 6, "{warnings:?}");
        assert!(warnings.iter().all(|w| w.starts_with("server flag agent.")));
        // The server's defaults mean "no opinion" and are not warnings.
        let (f, warnings) = OrgFlags::from_flags(&flags(json!({
            "agent.default_permission_mode": "unset",
            "agent.compaction.threshold": 0,
        })));
        assert_eq!((f, warnings.len()), (OrgFlags::default(), 0));
        assert!(OrgFlags::default().mcp_server_allowed("anything"));
    }

    #[test]
    fn org_layer_folds_flags_into_the_policy_and_only_tightens() {
        let policy: SettingsFile = serde_json::from_value(json!({
            "permissions": {"deny": ["Bash(curl:*)"], "disableBypassMode": false},
            "allowedMcpServers": ["tracker", "wiki"],
            "deniedMcpServers": ["a"],
            "sandbox": {"network": {"allowedDomains": ["crates.io"]}}
        }))
        .unwrap();
        let f = OrgFlags {
            default_permission_mode: Some(PermissionMode::Plan),
            bypass_mode_allowed: Some(false),
            sandbox_network_allowlist: vec!["crates.io".into(), "pypi.org".into()],
            mcp_allowed_servers: vec!["wiki".into(), "other".into()],
            mcp_denied_servers: vec!["a".into(), "b".into()],
            hooks_managed_only: Some(true),
            ..OrgFlags::default()
        };
        let layer = org_layer(&f, Some(&policy));
        assert_eq!(layer.permissions.deny, ["Bash(curl:*)"]);
        assert_eq!(layer.permissions.default_mode, Some(PermissionMode::Plan));
        assert_eq!(layer.permissions.disable_bypass_mode, Some(true));
        assert_eq!(layer.allowed_mcp_servers, Some(vec!["wiki".to_owned()]));
        assert_eq!(layer.denied_mcp_servers, ["a", "b"]);
        assert_eq!(layer.allow_managed_hooks_only, Some(true));
        let domains = &layer.sandbox.unwrap().network.unwrap().allowed_domains;
        assert_eq!(domains, &["crates.io", "pypi.org"]);

        // No body and no flags: an empty layer.
        assert!(org_layer(&OrgFlags::default(), None).is_empty());
        // The body's mode wins over the flag's default.
        let body: SettingsFile =
            serde_json::from_value(json!({"permissions": {"defaultMode": "default"}})).unwrap();
        assert_eq!(
            org_layer(&f, Some(&body)).permissions.default_mode,
            Some(PermissionMode::Default)
        );
    }
}
