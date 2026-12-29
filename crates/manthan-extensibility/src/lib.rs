//! Hooks, skills, slash commands, custom agents and plugins.
//!
//! Each kind has its file format here, a loader that reads it from a [`Source`] directory, and
//! (for hooks) the runner core calls at each [`HookEventName`].
//!
//! Contract: `docs/specs/agent-extensions.md`.

pub mod agents;
pub mod commands;
pub mod config;
pub mod frontmatter;
pub mod hooks;
pub mod net;
pub mod plugins;
pub mod skills;
pub mod styles;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use std::path::{Path, PathBuf};

pub use manthan_agent_protocol::{HookEventName, HookRunStatus};
use serde::{Deserialize, Serialize};

pub use config::{CommandsConfig, HooksConfig, PluginsConfig, SkillsConfig};

/// Where an extension was found. Project entries win over user entries of the same name;
/// plugin entries are namespaced `<plugin>:<name>` and never shadow either.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    /// `<project>/.manthan/...`.
    Project,
    /// `~/.manthan/...`.
    User,
    /// An installed plugin.
    Plugin {
        /// `<plugin>@<marketplace>`.
        id: String,
    },
    /// Built into the agent.
    Builtin,
}

/// Errors loading extensions. A broken file never stops the session: loaders return it next
/// to what did load, and core shows it as a warning.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ExtensionError {
    /// A file does not parse.
    #[error("{path}: {message}")]
    Invalid {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// Reading failed.
    #[error("{path}: {message}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Cause.
        message: String,
    },
    /// A plugin's signature is missing or does not verify against a trusted key.
    #[error("plugin {plugin}: {message}")]
    Signature {
        /// Plugin id.
        plugin: String,
        /// What failed.
        message: String,
    },
}

/// What a loader found: the items that loaded, and an error for each file that did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded<T> {
    /// What loaded, in precedence order.
    pub items: Vec<T>,
    /// Files that did not load (shown as warnings; the rest still works).
    pub errors: Vec<ExtensionError>,
}

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            errors: Vec::new(),
        }
    }
}

/// A plugin's folder for loading what it bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDir {
    /// `<plugin>@<marketplace>`.
    pub id: String,
    /// Install folder.
    pub root: PathBuf,
    /// Its manifest.
    pub manifest: plugins::PluginManifest,
}

impl PluginDir {
    /// The plugin's name (the part before `@`).
    #[must_use]
    pub fn name(&self) -> &str {
        self.id.split('@').next().unwrap_or(&self.id)
    }

    /// The folders of one kind: the default (`commands`, `skills`, ...) and the manifest's
    /// extra paths, which must stay inside the plugin.
    fn dirs(&self, default: &str, extra: &[PathBuf]) -> Vec<PathBuf> {
        let mut out = vec![self.root.join(default)];
        for p in extra {
            if let Some(inside) = inside(&self.root, p) {
                out.push(inside);
            }
        }
        out
    }
}

/// `rel` joined to `root`, or `None` when it is absolute or climbs out of `root`.
pub(crate) fn inside(root: &Path, rel: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = root.to_path_buf();
    for c in rel.components() {
        match c {
            Component::CurDir => {}
            Component::Normal(part) => out.push(part),
            _ => return None,
        }
    }
    Some(out)
}

/// Where extensions are looked for: `<project>/.manthan`, `~/.manthan`, and enabled plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    /// `<project>/.manthan` (`None`: no project files, e.g. an untrusted folder).
    pub project: Option<PathBuf>,
    /// `~/.manthan`.
    pub user: Option<PathBuf>,
    /// Enabled plugins, in load order.
    pub plugins: Vec<PluginDir>,
}

impl Places {
    /// The project and user folders named `kind`, with their sources, project first.
    pub(crate) fn own(&self, kind: &str) -> Vec<(PathBuf, Source)> {
        let mut out = Vec::new();
        if let Some(p) = &self.project {
            out.push((p.join(kind), Source::Project));
        }
        if let Some(u) = &self.user {
            out.push((u.join(kind), Source::User));
        }
        out
    }
}

pub(crate) fn io_error(path: &Path, e: &std::io::Error) -> ExtensionError {
    ExtensionError::Io {
        path: path.to_owned(),
        message: e.to_string(),
    }
}

/// The entries of `dir` sorted by name; a missing folder is empty.
pub(crate) fn sorted_entries(dir: &Path, errors: &mut Vec<ExtensionError>) -> Vec<PathBuf> {
    match std::fs::read_dir(dir) {
        Ok(entries) => {
            let mut paths: Vec<PathBuf> =
                entries.filter_map(Result::ok).map(|e| e.path()).collect();
            paths.sort();
            paths
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => Vec::new(),
        Err(e) => {
            errors.push(io_error(dir, &e));
            Vec::new()
        }
    }
}

/// Most bytes of one extension file read.
pub(crate) const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Reads a text file of at most [`MAX_FILE_BYTES`].
pub(crate) fn read_text(path: &Path) -> Result<String, ExtensionError> {
    let meta = std::fs::metadata(path).map_err(|e| io_error(path, &e))?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(ExtensionError::Invalid {
            path: path.to_owned(),
            message: format!("larger than {MAX_FILE_BYTES} bytes"),
        });
    }
    std::fs::read_to_string(path).map_err(|e| io_error(path, &e))
}
