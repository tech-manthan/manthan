//! `settings.json` files (ARCHITECTURE-PLAN §11.5). The file format and the hierarchy live in
//! `manthan-settings`; this module keeps the names the engine has always exported.

use serde::{Deserialize, Serialize};

pub use manthan_settings::{PermissionsSection as PermissionSettings, SettingsFile};

/// One of the three settings files the user edits. Later layers win for scalar keys; rule
/// lists are merged.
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

impl SettingsLayer {
    /// The source of this layer in the settings hierarchy.
    #[must_use]
    pub const fn source(self) -> manthan_settings::SettingsSource {
        match self {
            Self::User => manthan_settings::SettingsSource::User,
            Self::Project => manthan_settings::SettingsSource::Project,
            Self::Local => manthan_settings::SettingsSource::Local,
        }
    }
}
