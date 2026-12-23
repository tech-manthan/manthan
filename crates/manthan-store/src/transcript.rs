//! JSONL transcripts: one file per session, one [`TranscriptEntry`] per line, append-only.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::{
    AgentError, Item, ModelRef, PermissionMode, Thread, ThreadId, TurnId, TurnStatus, UnixMillis,
    Usage,
};
use serde::{Deserialize, Serialize};

use crate::StoreError;
use crate::paths::{ManthanHome, ProjectKey};

/// One line of a transcript file. The first line is always `thread`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptEntry {
    /// Header: the thread as created.
    Thread {
        /// The thread.
        thread: Thread,
    },
    /// A turn started.
    TurnStarted {
        /// Turn.
        turn_id: TurnId,
        /// Model.
        model: ModelRef,
        /// When.
        at: UnixMillis,
    },
    /// A completed item.
    Item {
        /// The item.
        item: Item,
    },
    /// A turn ended.
    TurnCompleted {
        /// Turn.
        turn_id: TurnId,
        /// Status.
        status: TurnStatus,
        /// Usage.
        usage: Usage,
        /// Error, when failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<AgentError>,
        /// When.
        at: UnixMillis,
    },
    /// The mode changed.
    ModeChanged {
        /// New mode.
        mode: PermissionMode,
        /// When.
        at: UnixMillis,
    },
}

/// Append-only transcripts. A crash may leave a partial last line; `load` skips it with a
/// warning rather than failing.
#[async_trait]
pub trait TranscriptStore: Send + Sync + 'static {
    /// Appends entries (flushed before returning).
    async fn append(&self, thread: ThreadId, entries: &[TranscriptEntry])
    -> Result<(), StoreError>;

    /// Every entry of a thread, in order.
    async fn load(&self, thread: ThreadId) -> Result<Vec<TranscriptEntry>, StoreError>;
}

/// What one process knows about one transcript file.
#[derive(Default)]
struct FileState {
    /// Where the file is, once found or created.
    path: Option<PathBuf>,
    /// The torn-tail repair and the permission check ran for `path`.
    checked: bool,
}

/// Transcripts as JSONL files under `projects/<key>/sessions/<thread-id>.jsonl`.
///
/// Appends to one thread are serialised inside the process, and each batch is one `write` in
/// append mode, so concurrent appends never interleave lines. Files and the directories this
/// creates are owner-only. Clones share their state.
#[derive(Clone)]
pub struct JsonlTranscriptStore {
    home: ManthanHome,
    sync: bool,
    files: Arc<Mutex<HashMap<ThreadId, Arc<tokio::sync::Mutex<FileState>>>>>,
}

impl JsonlTranscriptStore {
    /// A store under `home`. Each append is synced to disk (`fsync`) before it returns.
    pub fn new(home: ManthanHome) -> Self {
        Self {
            home,
            sync: true,
            files: Arc::default(),
        }
    }

    /// Whether appends are synced to disk (default `true`). Without it an append is handed to
    /// the OS before it returns, which survives a crash of the process but not of the machine.
    #[must_use]
    pub fn with_sync(mut self, sync: bool) -> Self {
        self.sync = sync;
        self
    }

    /// The home directory.
    pub fn home(&self) -> &ManthanHome {
        &self.home
    }

    /// The transcript file of `thread`, if it exists.
    pub async fn path_of(&self, thread: ThreadId) -> Result<Option<PathBuf>, StoreError> {
        let state = self.state(thread);
        let mut state = state.lock().await;
        self.locate(thread, &mut state).await
    }

    fn state(&self, thread: ThreadId) -> Arc<tokio::sync::Mutex<FileState>> {
        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(thread)
            .or_default()
            .clone()
    }

    async fn locate(
        &self,
        thread: ThreadId,
        state: &mut FileState,
    ) -> Result<Option<PathBuf>, StoreError> {
        if let Some(path) = &state.path {
            return Ok(Some(path.clone()));
        }
        let projects = self.home.projects_dir();
        let found = blocking(move || find_transcript(&projects, thread)).await?;
        state.path.clone_from(&found);
        Ok(found)
    }
}

/// Runs file work off the async runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StoreError::Database(format!("blocking task failed: {e}")))?
}

fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> StoreError + '_ {
    move |source| StoreError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Looks for `<thread>.jsonl` in every project's `sessions/`.
fn find_transcript(projects: &Path, thread: ThreadId) -> Result<Option<PathBuf>, StoreError> {
    let entries = match std::fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_error(projects)(e)),
    };
    let name = format!("{thread}.jsonl");
    for entry in entries {
        let entry = entry.map_err(io_error(projects))?;
        let candidate = entry.path().join("sessions").join(&name);
        if candidate.is_file() {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// One JSON object and a newline per entry, as one buffer.
fn encode(entries: &[TranscriptEntry]) -> Result<Vec<u8>, StoreError> {
    let mut buf = Vec::new();
    for entry in entries {
        serde_json::to_writer(&mut buf, entry).map_err(|e| StoreError::Corrupt {
            what: "transcript entry".into(),
            message: e.to_string(),
        })?;
        buf.push(b'\n');
    }
    Ok(buf)
}

/// A crash can leave the last line without its newline. Before appending after it: keep it
/// (add the newline) when it is a whole entry, else cut it off, so the next line starts clean.
fn repair_tail(file: &mut std::fs::File, path: &Path) -> Result<(), StoreError> {
    let len = file.metadata().map_err(io_error(path))?.len();
    if len == 0 {
        return Ok(());
    }
    let mut content = Vec::new();
    file.seek(SeekFrom::Start(0)).map_err(io_error(path))?;
    file.read_to_end(&mut content).map_err(io_error(path))?;
    if content.last() == Some(&b'\n') {
        return Ok(());
    }
    let start = content
        .iter()
        .rposition(|&b| b == b'\n')
        .map_or(0, |i| i + 1);
    let tail = &content[start..];
    if serde_json::from_slice::<TranscriptEntry>(tail).is_ok() {
        file.seek(SeekFrom::End(0)).map_err(io_error(path))?;
        file.write_all(b"\n").map_err(io_error(path))?;
    } else {
        tracing::warn!(
            path = %path.display(),
            bytes = tail.len(),
            "transcript ends in a torn line; cutting it off before appending"
        );
        file.set_len(start as u64).map_err(io_error(path))?;
    }
    Ok(())
}

/// Opens (creating owner-only) and appends `buf` in one write.
fn append_file(path: &Path, buf: &[u8], check: bool, sync: bool) -> Result<(), StoreError> {
    if let Some(dir) = path.parent() {
        manthan_os::fs::create_private_dir_all(dir).map_err(io_error(dir))?;
    }
    if check && path.exists() {
        if !manthan_os::fs::is_private(path).map_err(io_error(path))? {
            manthan_os::fs::restrict_file(path).map_err(io_error(path))?;
        }
        // A plain read-write handle: truncating needs write access, which append-only
        // handles lack on Windows.
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(io_error(path))?;
        repair_tail(&mut file, path)?;
    }
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    let mut file = manthan_os::fs::open_private(&mut options, path).map_err(io_error(path))?;
    file.write_all(buf).map_err(io_error(path))?;
    if sync {
        file.sync_data().map_err(io_error(path))?;
    }
    Ok(())
}

/// Parses a transcript. A last line that does not parse (a torn write) is skipped with a
/// warning; any other bad line is an error.
pub(crate) fn parse(path: &Path, content: &[u8]) -> Result<Vec<TranscriptEntry>, StoreError> {
    let lines: Vec<(usize, &[u8])> = content
        .split(|&b| b == b'\n')
        .enumerate()
        .filter(|(_, l)| !l.iter().all(u8::is_ascii_whitespace))
        .collect();
    let mut entries = Vec::with_capacity(lines.len());
    for (n, (index, line)) in lines.iter().enumerate() {
        match serde_json::from_slice::<TranscriptEntry>(line) {
            Ok(entry) => entries.push(entry),
            Err(e) if n + 1 == lines.len() => {
                tracing::warn!(
                    path = %path.display(),
                    line = index + 1,
                    error = %e,
                    "skipping a torn last transcript line"
                );
            }
            Err(e) => {
                return Err(StoreError::Corrupt {
                    what: format!("{} line {}", path.display(), index + 1),
                    message: e.to_string(),
                });
            }
        }
    }
    if let Some(first) = entries.first()
        && !matches!(first, TranscriptEntry::Thread { .. })
    {
        return Err(StoreError::Corrupt {
            what: path.display().to_string(),
            message: "the first line is not the thread header".into(),
        });
    }
    Ok(entries)
}

#[async_trait]
impl TranscriptStore for JsonlTranscriptStore {
    async fn append(
        &self,
        thread: ThreadId,
        entries: &[TranscriptEntry],
    ) -> Result<(), StoreError> {
        if entries.is_empty() {
            return Ok(());
        }
        for entry in entries {
            if let TranscriptEntry::Thread { thread: header } = entry
                && header.id != thread
            {
                return Err(StoreError::Corrupt {
                    what: "transcript entry".into(),
                    message: format!("header of {} appended to {thread}", header.id),
                });
            }
        }
        let state = self.state(thread);
        let mut state = state.lock().await;
        let path = if let Some(path) = self.locate(thread, &mut state).await? {
            path
        } else {
            let TranscriptEntry::Thread { thread: header } = &entries[0] else {
                return Err(StoreError::NotFound(thread));
            };
            let key = ProjectKey::for_root(&header.project_root);
            self.home.ensure()?;
            let path = self.home.transcript_file(&key, thread);
            state.path = Some(path.clone());
            path
        };
        let buf = encode(entries)?;
        let check = !state.checked;
        let sync = self.sync;
        let file = path.clone();
        blocking(move || append_file(&file, &buf, check, sync)).await?;
        state.checked = true;
        Ok(())
    }

    async fn load(&self, thread: ThreadId) -> Result<Vec<TranscriptEntry>, StoreError> {
        let state = self.state(thread);
        let mut state = state.lock().await;
        let path = self
            .locate(thread, &mut state)
            .await?
            .ok_or(StoreError::NotFound(thread))?;
        blocking(move || {
            let content = std::fs::read(&path).map_err(io_error(&path))?;
            parse(&path, &content)
        })
        .await
    }
}
