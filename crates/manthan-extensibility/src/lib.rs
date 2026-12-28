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
pub mod plugins;
pub mod skills;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use std::path::PathBuf;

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

/// Dependencies the hook runner and plugin installer will use (ADR-0026), held until then.
mod reserved_deps {
    use ed25519_dalek as _;
    use reqwest as _;
    use sha2 as _;
    use tokio as _;
    use tokio_util as _;
    use tracing as _;
}
