//! Agent persistence (workstream 2.D): sessions in SQLite with FTS5 search, one JSONL
//! transcript per session, memory files (`AGENTS.md`, `CLAUDE.md`, `@path` imports), and the
//! `~/.manthan` directory layout.
//!
//! Contract: `docs/specs/agent-interfaces.md` § Store.

pub mod memory;
pub mod paths;
pub mod session;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
pub mod transcript;

pub use memory::{MemoryFile, MemoryLoader, MemoryScope};
pub use paths::{ManthanHome, ProjectKey};
pub use session::{NewSession, SearchHit, SessionFilter, SessionMeta, SessionPatch, SessionStore};
pub use transcript::{TranscriptEntry, TranscriptStore};

/// Store failures.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// No session with this id.
    #[error("no session {0}")]
    NotFound(manthan_agent_protocol::ThreadId),
    /// A transcript line or database row does not parse.
    #[error("corrupt {what}: {message}")]
    Corrupt {
        /// Which file or table.
        what: String,
        /// What is wrong.
        message: String,
    },
    /// The database failed.
    #[error("database: {0}")]
    Database(String),
    /// A file could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: std::path::PathBuf,
        /// Cause.
        source: std::io::Error,
    },
    /// An `@path` import cycle or an import outside the allowed roots.
    #[error("memory import {0}")]
    Import(String),
}

/// Pre-approved dependencies this crate's workstream will use
/// (`docs/specs/agent-interfaces.md` § Dependencies). Referenced so `Cargo.lock` already holds
/// them; delete a line once the crate uses that dependency for real.
mod reserved_deps {
    use sqlx as _;
}
