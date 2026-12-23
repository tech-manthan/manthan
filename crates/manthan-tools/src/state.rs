//! What each thread last saw of each file, so `edit` and `write` can refuse to overwrite a
//! file that changed on disk since the model read it (`tools.check_file_changed`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

use manthan_agent_protocol::ThreadId;

/// Modification time and length of a file when a tool last read or wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    /// Modification time (`None` where the platform does not report it).
    pub modified: Option<SystemTime>,
    /// Length in bytes.
    pub len: u64,
}

impl FileStamp {
    /// The current stamp of `path`, `None` when it cannot be read.
    pub fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }
}

/// File stamps per thread, shared by `read`, `write` and `edit` (one per [`crate::builtin`]).
#[derive(Debug, Default)]
pub struct FileState {
    seen: Mutex<HashMap<(ThreadId, PathBuf), FileStamp>>,
}

impl FileState {
    /// Records that `thread` saw `path` as it is now.
    pub fn record(&self, thread: &ThreadId, path: &Path) {
        if let Some(stamp) = FileStamp::of(path) {
            self.seen
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert((thread.clone(), path.to_path_buf()), stamp);
        }
    }

    /// `true` when `thread` read `path` before and the file is different now. Files never
    /// read in this thread are not reported.
    pub fn changed_since_seen(&self, thread: &ThreadId, path: &Path) -> bool {
        let seen = self
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(thread.clone(), path.to_path_buf()))
            .copied();
        match seen {
            Some(before) => FileStamp::of(path) != Some(before),
            None => false,
        }
    }
}
