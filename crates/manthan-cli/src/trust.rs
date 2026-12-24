//! "Trust the settings in this folder?" (request 106, **provisional** until the user decides).
//!
//! A cloned repository can bring `.manthan/settings.json` and `.manthan/settings.local.json`
//! that loosen permissions (allow rules, `additionalDirectories`, `defaultMode`, `env`). The
//! CLI asks once per project root and stores the answer in `<home>/trusted-projects.json`;
//! until a root is trusted the permission engine loads with `trust_project_settings = false`,
//! so those files can only tighten. Projects without such files need no answer.
//! `manthan exec` never asks: it trusts a root only if the answer is stored or
//! `--trust-project` is given.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use manthan_permissions::{SettingsLayer, settings_path};
use serde::{Deserialize, Serialize};

use crate::CliError;
use crate::files::{now_ms, read_json, write_json};

/// `<home>/trusted-projects.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustFile {
    /// Answers by absolute project root.
    #[serde(default)]
    pub projects: BTreeMap<PathBuf, TrustEntry>,
}

/// One answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustEntry {
    /// The user trusts the folder's settings.
    pub trusted: bool,
    /// When they answered (Unix milliseconds).
    pub decided_at: i64,
}

/// What to do about a project's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustState {
    /// The project has no settings files of its own: nothing to trust.
    NothingToTrust,
    /// The user answered before.
    Decided(bool),
    /// The project has settings files and the user has not answered.
    Unknown,
}

impl TrustState {
    /// The value for `LoadOptions::trust_project_settings` (unknown: not trusted).
    pub fn trusted(self) -> bool {
        matches!(self, Self::NothingToTrust | Self::Decided(true))
    }
}

fn file(home: &Path) -> PathBuf {
    home.join("trusted-projects.json")
}

/// The project's settings files that exist.
pub fn project_settings_files(home: &Path, root: &Path) -> Vec<PathBuf> {
    [SettingsLayer::Project, SettingsLayer::Local]
        .into_iter()
        .map(|layer| settings_path(layer, home, root))
        .filter(|p| p.exists())
        .collect()
}

/// The trust state of `root`.
pub fn state(home: &Path, root: &Path) -> Result<TrustState, CliError> {
    let answers: TrustFile = read_json(&file(home))?;
    if let Some(entry) = answers.projects.get(root) {
        return Ok(TrustState::Decided(entry.trusted));
    }
    if project_settings_files(home, root).is_empty() {
        Ok(TrustState::NothingToTrust)
    } else {
        Ok(TrustState::Unknown)
    }
}

/// Stores the answer for `root`.
pub fn decide(home: &Path, root: &Path, trusted: bool) -> Result<(), CliError> {
    let mut answers: TrustFile = read_json(&file(home))?;
    answers.projects.insert(
        root.to_path_buf(),
        TrustEntry {
            trusted,
            decided_at: now_ms(),
        },
    );
    write_json(&file(home), &answers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_when_the_project_has_settings_and_remembers() {
        let base = std::env::temp_dir().join(format!("manthan-cli-trust-{}", now_ms()));
        let home = base.join("home");
        let root = base.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        assert_eq!(state(&home, &root).unwrap(), TrustState::NothingToTrust);
        assert!(state(&home, &root).unwrap().trusted());

        std::fs::create_dir_all(root.join(".manthan")).unwrap();
        std::fs::write(root.join(".manthan/settings.local.json"), "{}").unwrap();
        assert_eq!(state(&home, &root).unwrap(), TrustState::Unknown);
        assert!(!state(&home, &root).unwrap().trusted());

        decide(&home, &root, false).unwrap();
        assert_eq!(state(&home, &root).unwrap(), TrustState::Decided(false));
        decide(&home, &root, true).unwrap();
        assert_eq!(state(&home, &root).unwrap(), TrustState::Decided(true));
        assert!(state(&home, &root).unwrap().trusted());
        let _ = std::fs::remove_dir_all(base);
    }
}
