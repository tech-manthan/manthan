//! The agent's settings hierarchy: every `settings.json` layer, merged, with sources.
//!
//! [`SettingsFile`] is one file as written. [`Layers`] holds the files that apply to a session,
//! each with its [`SettingsSource`]. [`Layers::merge`] gives the [`EffectiveSettings`]: scalars
//! from the highest layer that sets them, lists merged from every layer with each entry's
//! source.
//!
//! Contract: `docs/specs/agent-settings.md`.

pub mod file;
pub mod hooks;
pub mod load;
pub mod merge;
pub mod org;
pub mod paths;
pub mod sandbox;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use file::{
    MarketplaceSource, PermissionsSection, SettingsFile, StatusLineSettings, parse_settings,
    read_settings_file, update_settings_file, write_settings_file,
};
pub use hooks::{HookHandler, HookMatcher, HooksSettings};
pub use load::{CliSettings, LoadSpec, PluginSettings, load_layers};
pub use merge::{
    EffectiveSandbox, EffectiveSettings, Ignored, IgnoredReason, Layers, MergeOptions, Sourced,
    is_policy,
};
pub use org::{OrgFlags, org_layer};
pub use paths::{SettingsPaths, managed_settings_path};
pub use sandbox::{SandboxNetworkSettings, SandboxSettings};

/// Where a setting came from, highest precedence first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsSource {
    /// The managed settings file an administrator installed on this machine
    /// ([`managed_settings_path`]).
    Managed,
    /// The org policy pulled from Manthan Server (`GET /v1/agent/policy` and the client-visible
    /// `agent.*` flags).
    Org,
    /// Command-line options (`--allow`, `--deny`, `--settings`, `--model`, ...).
    CliFlag,
    /// `<project>/.manthan/settings.local.json` (git-ignored).
    Local,
    /// `<project>/.manthan/settings.json` (committed, shared with the team).
    Project,
    /// `~/.manthan/settings.json`.
    User,
    /// A plugin's own settings (its hooks, for example), below every file.
    Plugin,
}

impl SettingsSource {
    /// Every source, highest precedence first.
    pub const ALL: [Self; 7] = [
        Self::Managed,
        Self::Org,
        Self::CliFlag,
        Self::Local,
        Self::Project,
        Self::User,
        Self::Plugin,
    ];

    /// `true` for layers that come from the project folder, which may only tighten rules while
    /// the folder is not trusted.
    #[must_use]
    pub const fn is_project(self) -> bool {
        matches!(self, Self::Local | Self::Project)
    }

    /// Where this layer lives, for messages and `/permissions`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Managed => "managed settings",
            Self::Org => "server policy",
            Self::CliFlag => "the command line",
            Self::Local => ".manthan/settings.local.json",
            Self::Project => ".manthan/settings.json",
            Self::User => "~/.manthan/settings.json",
            Self::Plugin => "a plugin",
        }
    }
}

/// Errors reading settings.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// A file is not valid JSON or has unknown keys.
    #[error("{path}: {message}")]
    Invalid {
        /// The file.
        path: PathBuf,
        /// What is wrong (serde's message, with line and column).
        message: String,
    },
    /// A file could not be read.
    #[error("reading {path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Cause.
        source: std::io::Error,
    },
}
