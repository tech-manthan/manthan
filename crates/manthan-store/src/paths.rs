//! The `~/.manthan` layout. Every path the agent stores data under comes from here.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The agent's home directory (`~/.manthan`, or `MANTHAN_CLI_HOME`). Created owner-only
/// through `manthan-os`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManthanHome {
    root: PathBuf,
}

impl ManthanHome {
    /// A home at `root`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `config.toml`: providers, model, tool limits, context thresholds.
    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    /// User-level `settings.json` (permission rules).
    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// User memory `AGENTS.md`.
    pub fn user_memory_file(&self) -> PathBuf {
        self.root.join("AGENTS.md")
    }

    /// `credentials.json`: device-login tokens per server (owner-only, never logged).
    pub fn credentials_file(&self) -> PathBuf {
        self.root.join("credentials.json")
    }

    /// The session database (`sessions.db`, SQLite with FTS5).
    pub fn database_file(&self) -> PathBuf {
        self.root.join("sessions.db")
    }

    /// Per-project directory `projects/<key>/`.
    pub fn project_dir(&self, project: &ProjectKey) -> PathBuf {
        self.root.join("projects").join(&project.0)
    }

    /// JSONL transcripts of a project: `projects/<key>/sessions/`.
    pub fn sessions_dir(&self, project: &ProjectKey) -> PathBuf {
        self.project_dir(project).join("sessions")
    }

    /// Spilled tool outputs of a project: `projects/<key>/outputs/`.
    pub fn outputs_dir(&self, project: &ProjectKey) -> PathBuf {
        self.project_dir(project).join("outputs")
    }
}

/// Directory name of a project under `projects/`: a readable slug of the root's last path
/// component plus a hash of the absolute root, e.g. `manthan-apps-3f2a9c1e`. Computed by 2.D
/// (`ProjectKey::for_root`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectKey(pub String);
