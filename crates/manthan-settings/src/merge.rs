//! Merging layers into the settings a session uses.
//!
//! Scalars come from the highest layer that sets them. Lists are merged from every layer,
//! highest first, each entry with its source; an entry already present from a higher layer is
//! not repeated. Hooks are merged per event. `env` is merged per variable.
//!
//! Before merging, each layer is filtered:
//! - **Policy-only keys** (`allowManagedHooksOnly`, `allowManagedPermissionRulesOnly`,
//!   `allowedMcpServers`, `deniedMcpServers`) count only in the policy layers, the managed file
//!   and the org policy. `permissions.disableBypassMode` counts in those and the user file.
//! - **Plugin** layers contribute hooks only.
//! - **Untrusted project folders** ([`MergeOptions::project_trusted`] false): the `local` and
//!   `project` layers may only tighten: deny and ask rules, `defaultMode` `plan` or `default`,
//!   `sandbox.enabled: true`, `sandbox.allowUnsandboxedCommands: false`, denied domains and
//!   refused project MCP servers. Everything else from them is ignored.
//!
//! What a filter drops is listed in [`EffectiveSettings::ignored`], so `/status` can say so.
//! Then the locks apply: `allowManagedPermissionRulesOnly` keeps only the policy layers' rules,
//! `allowManagedHooksOnly` (or the `agent.hooks.managed_only` flag) only their hooks.

use std::collections::BTreeMap;
use std::path::PathBuf;

use manthan_agent_protocol::{HookEventName, PermissionMode};
use serde::Serialize;

use crate::SettingsSource;
use crate::file::{MarketplaceSource, SettingsFile, StatusLineSettings};
use crate::hooks::HookMatcher;
use crate::org::OrgFlags;
use crate::sandbox::{SandboxNetworkSettings, SandboxSettings};

/// A value with the layer it came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Sourced<T> {
    /// The value.
    pub value: T,
    /// Its layer.
    pub source: SettingsSource,
}

/// The settings files of one session, each with its source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layers {
    layers: Vec<(SettingsSource, SettingsFile)>,
    org_flags: OrgFlags,
}

/// How to merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeOptions {
    /// The project folder's own settings (`local`, `project`) may loosen. Default `true`.
    pub project_trusted: bool,
}

impl Default for MergeOptions {
    fn default() -> Self {
        Self {
            project_trusted: true,
        }
    }
}

/// Something a layer set that was not applied, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ignored {
    /// The layer.
    pub source: SettingsSource,
    /// The key, as written (`permissions.allow`, `hooks`, `sandbox.writableRoots`).
    pub key: String,
    /// Why it was not applied.
    pub reason: IgnoredReason,
}

/// Why a key was not applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IgnoredReason {
    /// Only the managed file and the org policy may set it.
    PolicyOnly,
    /// Only the managed file, the org policy and the user file may set it.
    NotFromThisLayer,
    /// Plugins contribute hooks only.
    PluginLayer,
    /// The project folder is not trusted, and the key would loosen permissions.
    UntrustedProject,
    /// A policy lock (`allowManagedPermissionRulesOnly`, `allowManagedHooksOnly`) drops it.
    Locked,
}

impl IgnoredReason {
    /// A short explanation for the user.
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::PolicyOnly => "only managed settings or the server policy may set this",
            Self::NotFromThisLayer => {
                "only managed settings, the server policy or ~/.manthan/settings.json may set this"
            }
            Self::PluginLayer => "plugins may only add hooks",
            Self::UntrustedProject => "this folder is not trusted, so its settings only tighten",
            Self::Locked => "the managed settings allow only their own entries here",
        }
    }
}

impl Layers {
    /// No layers.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a layer. Order of calls does not matter: layers are merged by precedence. A second
    /// file for the same source is merged after the first (as if it were lower).
    pub fn push(&mut self, source: SettingsSource, file: SettingsFile) -> &mut Self {
        self.layers.push((source, file));
        self.layers.sort_by_key(|(s, _)| *s);
        self
    }

    /// Sets the `agent.*` server flags, carried into [`EffectiveSettings::org_flags`].
    pub fn set_org_flags(&mut self, flags: OrgFlags) -> &mut Self {
        self.org_flags = flags;
        self
    }

    /// The layers, highest precedence first.
    #[must_use]
    pub fn layers(&self) -> &[(SettingsSource, SettingsFile)] {
        &self.layers
    }

    /// Merges every layer, the project folder trusted.
    #[must_use]
    pub fn merge(&self) -> EffectiveSettings {
        self.merge_with(MergeOptions::default())
    }

    /// Merges every layer.
    #[must_use]
    pub fn merge_with(&self, options: MergeOptions) -> EffectiveSettings {
        let mut out = EffectiveSettings {
            org_flags: self.org_flags.clone(),
            ..EffectiveSettings::default()
        };
        let filtered: Vec<(SettingsSource, SettingsFile)> = self
            .layers
            .iter()
            .map(|(source, file)| (*source, filter(*source, file, options, &mut out.ignored)))
            .collect();
        let policy = filtered.iter().filter(|(s, _)| is_policy(*s));
        let rules_locked = policy
            .clone()
            .any(|(_, f)| f.allow_managed_permission_rules_only == Some(true));
        let hooks_locked = policy
            .clone()
            .any(|(_, f)| f.allow_managed_hooks_only == Some(true));
        out.rules_locked = rules_locked;
        out.hooks_locked = hooks_locked;

        for (source, file) in &filtered {
            let source = *source;
            let p = &file.permissions;
            if rules_locked && !is_policy(source) {
                for (key, list) in [
                    ("permissions.allow", &p.allow),
                    ("permissions.ask", &p.ask),
                    ("permissions.deny", &p.deny),
                ] {
                    if !list.is_empty() {
                        out.ignore(source, key, IgnoredReason::Locked);
                    }
                }
            } else {
                push_all(&mut out.allow, &p.allow, source);
                push_all(&mut out.ask, &p.ask, source);
                push_all(&mut out.deny, &p.deny, source);
            }
            push_all(
                &mut out.additional_directories,
                &p.additional_directories,
                source,
            );
            first(&mut out.default_mode, p.default_mode, source);
            first(&mut out.disable_bypass_mode, p.disable_bypass_mode, source);
            first(&mut out.model, file.model.clone(), source);
            for (k, v) in &file.env {
                out.env.entry(k.clone()).or_insert_with(|| Sourced {
                    value: v.clone(),
                    source,
                });
            }
            merge_hooks(&mut out, file, source, hooks_locked);
            merge_rest(&mut out, file, source);
        }
        out
    }
}

/// The managed file and the org policy: the layers an administrator controls.
#[must_use]
pub const fn is_policy(source: SettingsSource) -> bool {
    matches!(source, SettingsSource::Managed | SettingsSource::Org)
}

fn merge_hooks(
    out: &mut EffectiveSettings,
    file: &SettingsFile,
    source: SettingsSource,
    hooks_locked: bool,
) {
    if file.disable_all_hooks == Some(true) && out.hooks_disabled_by.is_none() {
        out.hooks_disabled_by = Some(source);
    }
    if file.hooks.is_empty() {
        return;
    }
    if hooks_locked && !is_policy(source) {
        out.ignore(source, "hooks", IgnoredReason::Locked);
        return;
    }
    if out.hooks_disabled_by.is_some() {
        return;
    }
    for (event, matchers) in &file.hooks {
        let list = out.hooks.entry(*event).or_default();
        for m in matchers {
            list.push(Sourced {
                value: m.clone(),
                source,
            });
        }
    }
}

/// Sandbox, plugins, MCP approvals and the remaining scalars of one layer.
fn merge_rest(out: &mut EffectiveSettings, file: &SettingsFile, source: SettingsSource) {
    if let Some(s) = &file.sandbox {
        out.sandbox.push(Sourced {
            value: s.clone(),
            source,
        });
    }
    for (k, v) in &file.enabled_plugins {
        out.enabled_plugins
            .entry(k.clone())
            .or_insert(Sourced { value: *v, source });
    }
    for (k, v) in &file.extra_known_marketplaces {
        out.extra_known_marketplaces
            .entry(k.clone())
            .or_insert_with(|| Sourced {
                value: v.clone(),
                source,
            });
    }
    push_all(
        &mut out.enabled_mcpjson_servers,
        &file.enabled_mcpjson_servers,
        source,
    );
    push_all(
        &mut out.disabled_mcpjson_servers,
        &file.disabled_mcpjson_servers,
        source,
    );
    first(
        &mut out.enable_all_project_mcp_servers,
        file.enable_all_project_mcp_servers,
        source,
    );
    if let Some(list) = &file.allowed_mcp_servers {
        // Several policy layers narrow each other: a name must be in every list.
        match &mut out.allowed_mcp_servers {
            None => {
                out.allowed_mcp_servers = Some(Sourced {
                    value: list.clone(),
                    source,
                });
            }
            Some(existing) => existing.value.retain(|n| list.contains(n)),
        }
    }
    push_all(
        &mut out.denied_mcp_servers,
        &file.denied_mcp_servers,
        source,
    );
    first(&mut out.output_style, file.output_style.clone(), source);
    first(&mut out.status_line, file.status_line.clone(), source);
    first(&mut out.auto_memory, file.auto_memory, source);
    first(&mut out.checkpoints, file.checkpoints, source);
}

/// What of `file` the layer `source` may contribute.
fn filter(
    source: SettingsSource,
    file: &SettingsFile,
    options: MergeOptions,
    ignored: &mut Vec<Ignored>,
) -> SettingsFile {
    let mut note = |key: &str, reason| {
        ignored.push(Ignored {
            source,
            key: key.to_owned(),
            reason,
        });
    };
    if source == SettingsSource::Plugin {
        let kept = SettingsFile {
            hooks: file.hooks.clone(),
            ..SettingsFile::default()
        };
        let rest = SettingsFile {
            hooks: BTreeMap::new(),
            ..file.clone()
        };
        for key in set_keys(&rest) {
            note(&key, IgnoredReason::PluginLayer);
        }
        return kept;
    }
    let mut f = file.clone();
    if !is_policy(source) {
        if f.allow_managed_hooks_only.take().is_some() {
            note("allowManagedHooksOnly", IgnoredReason::PolicyOnly);
        }
        if f.allow_managed_permission_rules_only.take().is_some() {
            note("allowManagedPermissionRulesOnly", IgnoredReason::PolicyOnly);
        }
        if f.allowed_mcp_servers.take().is_some() {
            note("allowedMcpServers", IgnoredReason::PolicyOnly);
        }
        if !std::mem::take(&mut f.denied_mcp_servers).is_empty() {
            note("deniedMcpServers", IgnoredReason::PolicyOnly);
        }
        if source != SettingsSource::User && f.permissions.disable_bypass_mode.take().is_some() {
            note(
                "permissions.disableBypassMode",
                IgnoredReason::NotFromThisLayer,
            );
        }
    }
    if source.is_project() && !options.project_trusted {
        f = tighten_only(f, &mut note);
    }
    f
}

/// The parts of an untrusted project layer that only tighten.
fn tighten_only(f: SettingsFile, note: &mut impl FnMut(&str, IgnoredReason)) -> SettingsFile {
    let mut kept = SettingsFile::default();
    kept.permissions.deny.clone_from(&f.permissions.deny);
    kept.permissions.ask.clone_from(&f.permissions.ask);
    if let Some(m) = f.permissions.default_mode {
        if matches!(m, PermissionMode::Plan | PermissionMode::Default) {
            kept.permissions.default_mode = Some(m);
        } else {
            note("permissions.defaultMode", IgnoredReason::UntrustedProject);
        }
    }
    kept.disabled_mcpjson_servers
        .clone_from(&f.disabled_mcpjson_servers);
    if let Some(s) = &f.sandbox {
        let network = s.network.as_ref();
        let denied = network
            .map(|n| n.denied_domains.clone())
            .unwrap_or_default();
        let sandbox = SandboxSettings {
            enabled: s.enabled.filter(|on| *on),
            allow_unsandboxed_commands: s.allow_unsandboxed_commands.filter(|on| !*on),
            network: (!denied.is_empty()).then(|| SandboxNetworkSettings {
                denied_domains: denied,
                ..SandboxNetworkSettings::default()
            }),
            ..SandboxSettings::default()
        };
        let sandbox = (sandbox != SandboxSettings::default()).then_some(sandbox);
        if sandbox.as_ref() != Some(s) {
            let only_empty = sandbox.is_none() && *s == SandboxSettings::default();
            if !only_empty {
                note("sandbox", IgnoredReason::UntrustedProject);
            }
        }
        kept.sandbox = sandbox;
    }
    let rest = SettingsFile {
        permissions: crate::file::PermissionsSection {
            allow: f.permissions.allow,
            additional_directories: f.permissions.additional_directories,
            ..crate::file::PermissionsSection::default()
        },
        sandbox: None,
        disabled_mcpjson_servers: Vec::new(),
        ..f
    };
    for key in set_keys(&rest) {
        note(&key, IgnoredReason::UntrustedProject);
    }
    kept
}

/// The top-level keys (and `permissions.*` keys) set in `file`, as written.
fn set_keys(file: &SettingsFile) -> Vec<String> {
    let Ok(serde_json::Value::Object(map)) = serde_json::to_value(file) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (k, v) in map {
        match (k.as_str(), v) {
            ("permissions", serde_json::Value::Object(p)) => {
                out.extend(p.keys().map(|pk| format!("permissions.{pk}")));
            }
            _ => out.push(k),
        }
    }
    out
}

fn first<T>(slot: &mut Option<Sourced<T>>, value: Option<T>, source: SettingsSource) {
    if slot.is_none()
        && let Some(value) = value
    {
        *slot = Some(Sourced { value, source });
    }
}

fn push_all<T: Clone + PartialEq>(
    list: &mut Vec<Sourced<T>>,
    values: &[T],
    source: SettingsSource,
) {
    for v in values {
        if !list.iter().any(|e| e.value == *v) {
            list.push(Sourced {
                value: v.clone(),
                source,
            });
        }
    }
}

/// The merged settings of one session. Lists are highest precedence first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EffectiveSettings {
    /// Allow rules.
    pub allow: Vec<Sourced<String>>,
    /// Ask rules.
    pub ask: Vec<Sourced<String>>,
    /// Deny rules.
    pub deny: Vec<Sourced<String>>,
    /// Extra directories.
    pub additional_directories: Vec<Sourced<PathBuf>>,
    /// Starting mode.
    pub default_mode: Option<Sourced<PermissionMode>>,
    /// `bypass` cannot be chosen.
    pub disable_bypass_mode: Option<Sourced<bool>>,
    /// Model, as `<provider>/<model>`.
    pub model: Option<Sourced<String>>,
    /// Tool environment.
    pub env: BTreeMap<String, Sourced<String>>,
    /// Hooks per event, highest layer first.
    pub hooks: BTreeMap<HookEventName, Vec<Sourced<HookMatcher>>>,
    /// The layer whose `disableAllHooks` turned hooks off for itself and every lower layer.
    pub hooks_disabled_by: Option<SettingsSource>,
    /// Sandbox sections, highest layer first (scalars: first set wins; domain lists: merged;
    /// a denied domain anywhere wins). [`EffectiveSettings::effective_sandbox`] merges them.
    pub sandbox: Vec<Sourced<SandboxSettings>>,
    /// Plugins switched on or off.
    pub enabled_plugins: BTreeMap<String, Sourced<bool>>,
    /// Extra marketplaces.
    pub extra_known_marketplaces: BTreeMap<String, Sourced<MarketplaceSource>>,
    /// Approved project MCP servers.
    pub enabled_mcpjson_servers: Vec<Sourced<String>>,
    /// Refused project MCP servers.
    pub disabled_mcpjson_servers: Vec<Sourced<String>>,
    /// Approve every project MCP server.
    pub enable_all_project_mcp_servers: Option<Sourced<bool>>,
    /// MCP servers users may add (policy layers only; several lists narrow each other).
    pub allowed_mcp_servers: Option<Sourced<Vec<String>>>,
    /// MCP servers nobody may use (policy layers only).
    pub denied_mcp_servers: Vec<Sourced<String>>,
    /// Output style.
    pub output_style: Option<Sourced<String>>,
    /// Status line.
    pub status_line: Option<Sourced<StatusLineSettings>>,
    /// Auto-memory.
    pub auto_memory: Option<Sourced<bool>>,
    /// Checkpoints.
    pub checkpoints: Option<Sourced<bool>>,
    /// `allowManagedPermissionRulesOnly` is on: only policy rules apply, and approvals last
    /// for one call only.
    pub rules_locked: bool,
    /// `allowManagedHooksOnly` (or `agent.hooks.managed_only`) is on.
    pub hooks_locked: bool,
    /// The `agent.*` server flags.
    pub org_flags: OrgFlags,
    /// What layers set that was not applied.
    pub ignored: Vec<Ignored>,
}

/// The sandbox sections merged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EffectiveSandbox {
    /// `sandbox.enabled`.
    pub enabled: Option<Sourced<bool>>,
    /// `sandbox.autoAllowBashIfSandboxed`.
    pub auto_allow_bash_if_sandboxed: Option<Sourced<bool>>,
    /// `sandbox.allowUnsandboxedCommands`.
    pub allow_unsandboxed_commands: Option<Sourced<bool>>,
    /// `sandbox.network.allowLocalBinding`.
    pub allow_local_binding: Option<Sourced<bool>>,
    /// `sandbox.excludedCommands` from every layer.
    pub excluded_commands: Vec<Sourced<String>>,
    /// `sandbox.writableRoots` from every layer.
    pub writable_roots: Vec<Sourced<PathBuf>>,
    /// Allowed hosts from every layer, without those any layer denies.
    pub allowed_domains: Vec<Sourced<String>>,
    /// Denied hosts from every layer.
    pub denied_domains: Vec<Sourced<String>>,
}

impl EffectiveSandbox {
    /// `sandbox.enabled` is true.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.as_ref().is_some_and(|s| s.value)
    }
}

fn host_key(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

impl EffectiveSettings {
    fn ignore(&mut self, source: SettingsSource, key: &str, reason: IgnoredReason) {
        self.ignored.push(Ignored {
            source,
            key: key.to_owned(),
            reason,
        });
    }

    /// The sandbox sections merged: scalars from the highest layer that sets them, lists from
    /// every layer, and a denied host removed from the allowed list whatever layer allowed it.
    #[must_use]
    pub fn effective_sandbox(&self) -> EffectiveSandbox {
        let mut out = EffectiveSandbox::default();
        for Sourced { value: s, source } in &self.sandbox {
            let source = *source;
            first(&mut out.enabled, s.enabled, source);
            first(
                &mut out.auto_allow_bash_if_sandboxed,
                s.auto_allow_bash_if_sandboxed,
                source,
            );
            first(
                &mut out.allow_unsandboxed_commands,
                s.allow_unsandboxed_commands,
                source,
            );
            push_all(&mut out.excluded_commands, &s.excluded_commands, source);
            push_all(&mut out.writable_roots, &s.writable_roots, source);
            if let Some(n) = &s.network {
                first(&mut out.allow_local_binding, n.allow_local_binding, source);
                push_all(&mut out.allowed_domains, &n.allowed_domains, source);
                push_all(&mut out.denied_domains, &n.denied_domains, source);
            }
        }
        let denied: Vec<String> = out
            .denied_domains
            .iter()
            .map(|d| host_key(&d.value))
            .collect();
        out.allowed_domains
            .retain(|a| !denied.contains(&host_key(&a.value)));
        out
    }

    /// `bypass` mode is disabled, and by which layer.
    #[must_use]
    pub fn bypass_disabled_by(&self) -> Option<SettingsSource> {
        self.disable_bypass_mode
            .as_ref()
            .filter(|s| s.value)
            .map(|s| s.source)
    }

    /// `Err(reason)` when no layer may use an MCP server of this name (policy lists and the
    /// `agent.mcp.*` flags).
    pub fn mcp_server_allowed(&self, name: &str) -> Result<(), String> {
        if let Some(d) = self.denied_mcp_servers.iter().find(|d| d.value == name) {
            return Err(format!(
                "the MCP server {name} is denied by {}",
                d.source.label()
            ));
        }
        if let Some(allowed) = &self.allowed_mcp_servers
            && !allowed.value.iter().any(|a| a == name)
        {
            return Err(format!(
                "the MCP server {name} is not in the allowed list of {}",
                allowed.source.label()
            ));
        }
        if !self.org_flags.mcp_server_allowed(name) {
            return Err(format!(
                "the server policy does not allow the MCP server {name}"
            ));
        }
        Ok(())
    }

    /// Whether a server from the project's `.manthan/mcp.json` is approved: `Some(false)` when
    /// refused, `Some(true)` when approved by name or by `enableAllProjectMcpServers`, `None`
    /// when the user has not answered yet.
    #[must_use]
    pub fn project_mcp_server_approved(&self, name: &str) -> Option<bool> {
        if self
            .disabled_mcpjson_servers
            .iter()
            .any(|s| s.value == name)
        {
            return Some(false);
        }
        if self.enabled_mcpjson_servers.iter().any(|s| s.value == name)
            || self
                .enable_all_project_mcp_servers
                .as_ref()
                .is_some_and(|s| s.value)
        {
            return Some(true);
        }
        None
    }
}
