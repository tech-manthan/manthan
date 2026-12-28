//! One `settings.json` file as written. Keys are camelCase; unknown keys are an error, so a
//! typo never passes silently.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use manthan_agent_protocol::PermissionMode;
use serde::{Deserialize, Serialize};

use crate::SettingsError;
use crate::hooks::HooksSettings;
use crate::sandbox::SandboxSettings;

/// One settings file. Every key is optional; an empty object is a valid file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SettingsFile {
    /// Permission rules and mode.
    #[serde(skip_serializing_if = "PermissionsSection::is_empty")]
    pub permissions: PermissionsSection,
    /// Model for this scope, as `<provider>/<model>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Environment variables for tools (`bash`, hooks, MCP servers started by the agent).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Hooks by event.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub hooks: HooksSettings,
    /// Hooks are turned off for this scope and every lower one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_all_hooks: Option<bool>,
    /// The OS sandbox.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxSettings>,
    /// Plugins switched on or off, keyed `<plugin>@<marketplace>`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub enabled_plugins: BTreeMap<String, bool>,
    /// Marketplaces known besides the ones added with `/plugin marketplace add`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_known_marketplaces: BTreeMap<String, MarketplaceSource>,
    /// Project MCP servers (from `.manthan/mcp.json`) the user approved by name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub enabled_mcpjson_servers: Vec<String>,
    /// Project MCP servers the user refused by name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disabled_mcpjson_servers: Vec<String>,
    /// Approve every server in the project's `.manthan/mcp.json` without asking.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_all_project_mcp_servers: Option<bool>,
    /// Managed files only: the MCP servers users may add (names); `None` = no limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_mcp_servers: Option<Vec<String>>,
    /// Managed files only: MCP servers nobody may use (names).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub denied_mcp_servers: Vec<String>,
    /// Managed files only: lower layers may not add hooks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_managed_hooks_only: Option<bool>,
    /// Managed files only: lower layers may not add permission rules.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_managed_permission_rules_only: Option<bool>,
    /// Output style name (`default`, `concise`, `explanatory`, or one from a plugin or
    /// `.manthan/output-styles/`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_style: Option<String>,
    /// The terminal status line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_line: Option<StatusLineSettings>,
    /// Write auto-memory files (`~/.manthan/projects/<key>/memory/`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_memory: Option<bool>,
    /// Take a checkpoint after each turn that changed files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<bool>,
}

/// `"permissions"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PermissionsSection {
    /// Allow rules, e.g. `"Bash(npm test:*)"`, `"mcp__tracker__list_issues"`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Ask rules (always ask).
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
    /// Managed or user files: `bypass` mode cannot be chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disable_bypass_mode: Option<bool>,
}

impl SettingsFile {
    /// `true` when nothing is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl PermissionsSection {
    /// `true` when nothing is set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Where a marketplace lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
#[non_exhaustive]
pub enum MarketplaceSource {
    /// A git repository holding `.manthan-plugin/marketplace.json`.
    Git {
        /// Clone URL (`https` or `ssh`).
        url: String,
        /// Branch, tag or commit; `None` = the default branch.
        #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
        git_ref: Option<String>,
    },
    /// An `https` URL of a `marketplace.json`.
    Url {
        /// The URL.
        url: String,
    },
    /// A local directory holding `.manthan-plugin/marketplace.json`.
    Directory {
        /// Absolute path, or relative to the settings file's project.
        path: PathBuf,
    },
}

/// `"statusLine"`: a command whose first output line is the status line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StatusLineSettings {
    /// Shell command; it gets the session state as JSON on stdin.
    pub command: String,
    /// Refresh at most this often, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_ms: Option<u64>,
}

/// Parses settings JSON. `origin` names where it came from in the error (a file, `--settings`,
/// the org policy). Blank text is an empty file.
pub fn parse_settings(text: &str, origin: &Path) -> Result<SettingsFile, SettingsError> {
    if text.trim().is_empty() {
        return Ok(SettingsFile::default());
    }
    serde_json::from_str(text).map_err(|e| SettingsError::Invalid {
        path: origin.to_owned(),
        message: e.to_string(),
    })
}

/// Writes a settings file: pretty JSON, owner-only (0600 on Unix), through a fresh temporary
/// file created exclusively next to it (never through a link a repository planted) and renamed
/// over it, so a reader never sees half a file.
pub fn write_settings_file(path: &Path, file: &SettingsFile) -> Result<(), SettingsError> {
    let io = |source| SettingsError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let mut text = serde_json::to_string_pretty(file).map_err(|e| SettingsError::Invalid {
        path: path.to_owned(),
        message: e.to_string(),
    })?;
    text.push('\n');
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let tmp = path.with_extension(format!("json.tmp-{}-{nanos}", std::process::id()));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let written = open.open(&tmp).and_then(|mut f| {
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        f.sync_all()
    });
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    Ok(())
}

/// Reads `path` (missing = empty), lets `change` edit it, and writes it back when `change`
/// returns `true`. Returns whether the file was written.
pub fn update_settings_file(
    path: &Path,
    change: impl FnOnce(&mut SettingsFile) -> bool,
) -> Result<bool, SettingsError> {
    let mut file = read_settings_file(path)?.unwrap_or_default();
    if !change(&mut file) {
        return Ok(false);
    }
    write_settings_file(path, &file)?;
    Ok(true)
}

/// Reads one settings file. A missing file is `Ok(None)`; an empty file is an empty
/// [`SettingsFile`].
pub fn read_settings_file(path: &Path) -> Result<Option<SettingsFile>, SettingsError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(SettingsError::Io {
                path: path.to_owned(),
                source,
            });
        }
    };
    parse_settings(&text, path).map(Some)
}
