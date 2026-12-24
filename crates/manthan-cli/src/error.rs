//! The CLI's error type: one message for the user and an exit code.

use std::path::PathBuf;

/// What went wrong. Messages never contain tokens or API keys.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CliError {
    /// `config.toml`, `settings.json` or a flag is wrong.
    #[error("{0}")]
    Config(String),
    /// Login, logout, refresh or the server answered something unexpected.
    #[error("{0}")]
    Server(String),
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Cause.
        source: std::io::Error,
    },
    /// The agent engine refused.
    #[error("{0}")]
    Agent(String),
    /// The terminal failed.
    #[error("terminal: {0}")]
    Terminal(std::io::Error),
}

impl CliError {
    /// The process exit code for this error (`2` for configuration and usage problems).
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Config(_) => 2,
            _ => 1,
        }
    }

    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}

impl From<manthan_agent_protocol::AgentError> for CliError {
    fn from(e: manthan_agent_protocol::AgentError) -> Self {
        Self::Agent(e.message)
    }
}

impl From<manthan_permissions::PermissionError> for CliError {
    fn from(e: manthan_permissions::PermissionError) -> Self {
        Self::Config(e.to_string())
    }
}

impl From<manthan_store::StoreError> for CliError {
    fn from(e: manthan_store::StoreError) -> Self {
        Self::Agent(e.to_string())
    }
}

impl From<manthan_providers::ProviderError> for CliError {
    fn from(e: manthan_providers::ProviderError) -> Self {
        Self::Config(e.to_string())
    }
}
