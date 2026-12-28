//! Where the settings files are.

use std::path::{Path, PathBuf};

/// The managed settings file for this OS: `/Library/Application Support/Manthan/` on macOS,
/// `/etc/manthan/` on Linux, `%ProgramData%\Manthan\` on Windows, file
/// `managed-settings.json`. Only an administrator can write there. `MANTHAN_CLI_MANAGED_SETTINGS`
/// replaces it (tests, and machines with another layout).
#[must_use]
pub fn managed_settings_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(MANAGED_SETTINGS_ENV) {
        return Some(PathBuf::from(path));
    }
    managed_dir().map(|dir| dir.join("managed-settings.json"))
}

/// Environment variable that replaces the managed settings path.
pub const MANAGED_SETTINGS_ENV: &str = "MANTHAN_CLI_MANAGED_SETTINGS";

#[cfg(target_os = "macos")]
#[allow(clippy::unnecessary_wraps)] // one signature on every OS
fn managed_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/Library/Application Support/Manthan"))
}

#[cfg(all(unix, not(target_os = "macos")))]
#[allow(clippy::unnecessary_wraps)] // one signature on every OS
fn managed_dir() -> Option<PathBuf> {
    Some(PathBuf::from("/etc/manthan"))
}

#[cfg(windows)]
fn managed_dir() -> Option<PathBuf> {
    std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Manthan"))
}

#[cfg(not(any(unix, windows)))]
fn managed_dir() -> Option<PathBuf> {
    None
}

/// The files of one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsPaths {
    /// Managed file (`None` on platforms without one).
    pub managed: Option<PathBuf>,
    /// `~/.manthan/settings.json` (under `MANTHAN_CLI_HOME` when set).
    pub user: PathBuf,
    /// `<project>/.manthan/settings.json`.
    pub project: PathBuf,
    /// `<project>/.manthan/settings.local.json`.
    pub local: PathBuf,
}

impl SettingsPaths {
    /// The usual layout for a Manthan home and a project root.
    #[must_use]
    pub fn new(manthan_home: &Path, project_root: &Path) -> Self {
        let dot = project_root.join(".manthan");
        Self {
            managed: managed_settings_path(),
            user: manthan_home.join("settings.json"),
            project: dot.join("settings.json"),
            local: dot.join("settings.local.json"),
        }
    }
}
