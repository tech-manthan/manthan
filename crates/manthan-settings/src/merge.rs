//! Merging layers into the settings a session uses.
//!
//! Scalars come from the highest layer that sets them. Lists are merged from every layer,
//! highest first, each entry with its source; an entry already present from a higher layer is
//! not repeated. Hooks are merged per event. `env` is merged per variable. A managed file with
//! `allowManagedHooksOnly` or `allowManagedPermissionRulesOnly` drops what lower layers add.
//!
//! Trust (a project folder whose settings may only tighten) is applied by the permission
//! engine on top of this, because "tighten" depends on rule semantics.

use std::collections::BTreeMap;
use std::path::PathBuf;

use manthan_agent_protocol::{HookEventName, PermissionMode};
use serde::Serialize;

use crate::SettingsSource;
use crate::file::{MarketplaceSource, SettingsFile, StatusLineSettings};
use crate::hooks::HookMatcher;
use crate::sandbox::SandboxSettings;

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

    /// The layers, highest precedence first.
    #[must_use]
    pub fn layers(&self) -> &[(SettingsSource, SettingsFile)] {
        &self.layers
    }

    /// Merges every layer.
    #[must_use]
    pub fn merge(&self) -> EffectiveSettings {
        let managed = self
            .layers
            .iter()
            .filter(|(s, _)| *s == SettingsSource::Managed)
            .map(|(_, f)| f);
        let managed_hooks_only = managed
            .clone()
            .any(|f| f.allow_managed_hooks_only == Some(true));
        let managed_rules_only = managed
            .clone()
            .any(|f| f.allow_managed_permission_rules_only == Some(true));

        let mut out = EffectiveSettings::default();
        for (source, file) in &self.layers {
            let source = *source;
            let locked_rules = managed_rules_only && source != SettingsSource::Managed;
            if !locked_rules {
                let p = &file.permissions;
                push_all(&mut out.allow, &p.allow, source);
                push_all(&mut out.ask, &p.ask, source);
                push_all(&mut out.deny, &p.deny, source);
                push_all(
                    &mut out.additional_directories,
                    &p.additional_directories,
                    source,
                );
            }
            first(&mut out.default_mode, file.permissions.default_mode, source);
            first(
                &mut out.disable_bypass_mode,
                file.permissions.disable_bypass_mode,
                source,
            );
            first(&mut out.model, file.model.clone(), source);
            for (k, v) in &file.env {
                out.env.entry(k.clone()).or_insert_with(|| Sourced {
                    value: v.clone(),
                    source,
                });
            }
            if file.disable_all_hooks == Some(true) && out.hooks_disabled_by.is_none() {
                out.hooks_disabled_by = Some(source);
            }
            let hooks_off = out.hooks_disabled_by.is_some()
                || (managed_hooks_only && source != SettingsSource::Managed);
            if !hooks_off {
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
            merge_rest(&mut out, file, source);
        }
        out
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
    if source == SettingsSource::Managed {
        first(
            &mut out.allowed_mcp_servers,
            file.allowed_mcp_servers.clone(),
            source,
        );
        push_all(
            &mut out.denied_mcp_servers,
            &file.denied_mcp_servers,
            source,
        );
    }
    first(&mut out.output_style, file.output_style.clone(), source);
    first(&mut out.status_line, file.status_line.clone(), source);
    first(&mut out.auto_memory, file.auto_memory, source);
    first(&mut out.checkpoints, file.checkpoints, source);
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
    /// a denied domain anywhere wins).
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
    /// MCP servers users may add (managed only).
    pub allowed_mcp_servers: Option<Sourced<Vec<String>>>,
    /// MCP servers nobody may use (managed only).
    pub denied_mcp_servers: Vec<Sourced<String>>,
    /// Output style.
    pub output_style: Option<Sourced<String>>,
    /// Status line.
    pub status_line: Option<Sourced<StatusLineSettings>>,
    /// Auto-memory.
    pub auto_memory: Option<Sourced<bool>>,
    /// Checkpoints.
    pub checkpoints: Option<Sourced<bool>>,
}
