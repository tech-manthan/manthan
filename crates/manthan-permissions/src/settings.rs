//! `settings.json` files (ARCHITECTURE-PLAN §11.5): user, project and local layers.

use std::collections::BTreeMap;
use std::path::PathBuf;

use manthan_agent_protocol::PermissionMode;
use serde::{Deserialize, Serialize};

/// Which file a layer came from. Later layers win for scalar keys; rule lists are merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsLayer {
    /// `~/.manthan/settings.json`.
    User,
    /// `<project>/.manthan/settings.json` (shared via git).
    Project,
    /// `<project>/.manthan/settings.local.json` (not committed).
    Local,
}

/// One settings file. Unknown keys are an error, so typos never pass silently.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SettingsFile {
    /// Permission rules and mode.
    pub permissions: PermissionSettings,
    /// Model for this scope, as `<provider>/<model>` (`None`: inherit).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Environment variables set for tools (`bash`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

/// `"permissions"` in a settings file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PermissionSettings {
    /// Allow rules, e.g. `"Bash(npm test:*)"`, `"Edit(src/**)"`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Ask rules (always ask, even when allowed).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ask: Vec<String>,
    /// Deny rules; beat every allow.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
    /// Mode a session starts in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<PermissionMode>,
    /// Directories outside the project treated like the project for reads and edits.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub additional_directories: Vec<PathBuf>,
}
