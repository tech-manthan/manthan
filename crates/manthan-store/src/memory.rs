//! Memory files (ARCHITECTURE-PLAN §10.3).

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::StoreError;

/// Which layer a memory file belongs to; the context lists them in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    /// `~/.manthan/AGENTS.md`.
    User,
    /// `<project>/AGENTS.md` (and `CLAUDE.md` for compatibility).
    Project,
    /// `<project>/<dir>/AGENTS.md`, loaded when the agent first touches that directory.
    Directory,
}

/// One loaded memory file, imports already expanded inline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFile {
    /// Layer.
    pub scope: MemoryScope,
    /// The file.
    pub path: PathBuf,
    /// Content with `@path` imports expanded (cycles cut, depth-limited).
    pub content: String,
}

/// Loads memory files.
#[async_trait]
pub trait MemoryLoader: Send + Sync + 'static {
    /// User and project memory for a session, in context order.
    async fn load(&self, project_root: &Path) -> Result<Vec<MemoryFile>, StoreError>;

    /// Directory memory between `project_root` (exclusive) and `dir` (inclusive) that has not
    /// been loaded yet in this session (`already` lists loaded paths).
    async fn load_directory(
        &self,
        project_root: &Path,
        dir: &Path,
        already: &[PathBuf],
    ) -> Result<Vec<MemoryFile>, StoreError>;
}
