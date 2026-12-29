//! JSONL transcripts: one file per session, one [`TranscriptEntry`] per line, append-only.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::{
    AgentError, Checkpoint, CheckpointId, ContextUsage, Item, ItemId, ModelRef, PermissionMode,
    RewindScope, Thread, ThreadId, TurnId, TurnStatus, UnixMillis, Usage,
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
        /// How full the context window was after the turn's last model call, as the turn's
        /// last `token_usage` event said (`None`: no model call reported it, or a transcript
        /// written before this was kept). A resumed session's context meter starts from it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<ContextUsage>,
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
    /// A checkpoint was taken after a turn (`[checkpoints] enabled`).
    Checkpoint {
        /// The checkpoint.
        checkpoint: Checkpoint,
        /// The commit in the project's shadow repository holding the files as they were
        /// before the turn changed them (`None`: the turn changed no file).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
    },
    /// The thread was rewound to a checkpoint: every later checkpoint is gone, and when the
    /// scope covers the conversation, the items after `through_item` left the model's
    /// context (they stay in this file).
    Rewound {
        /// The checkpoint restored.
        checkpoint_id: CheckpointId,
        /// What was restored.
        scope: RewindScope,
        /// The checkpoint's last item.
        through_item: ItemId,
        /// When.
        at: UnixMillis,
    },
    /// The thread was renamed (`Op::SetTitle`, or named after its first message).
    TitleChanged {
        /// New title.
        title: String,
        /// When.
        at: UnixMillis,
    },
}

/// The items of a transcript as the model sees them after every rewind: a rewind that covers
/// the conversation drops the items after its checkpoint's last item (they stay in the file).
/// Clients that show a resumed session use this so it matches what the agent remembers.
pub fn visible_items(entries: &[TranscriptEntry]) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for entry in entries {
        match entry {
            TranscriptEntry::Item { item } => items.push(item.clone()),
            TranscriptEntry::Rewound {
                scope: RewindScope::Conversation | RewindScope::Both,
                through_item,
                ..
            } => {
                if *through_item == manthan_agent_protocol::checkpoint::no_item_kept() {
                    items.clear();
                } else if let Some(p) = items.iter().position(|i| i.id == *through_item) {
                    items.truncate(p + 1);
                }
            }
            _ => {}
        }
    }
    items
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
    /// The permission check ran for `path`.
    checked: bool,
}

/// Transcripts as JSONL files under `projects/<key>/sessions/<thread-id>.jsonl`.
///
/// Appends to one thread are serialised inside the process, and across processes by an
/// exclusive lock on the file; each batch is one `write`, after a torn tail (from a crash or a
/// failed write) is repaired, so lines never interleave or run into each other. Loads take a
/// shared lock. Files and the directories this creates are owner-only. Clones share their
/// state.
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

/// Bytes read at a time while looking for the start of a torn last line.
const TAIL_CHUNK: u64 = 64 * 1024;

/// Takes an advisory lock on `file` (exclusive for writers, shared for readers), held until
/// the handle is closed, so a second `manthan` process on the same session never repairs or
/// reads the tail while this one writes it. A file system without locks is used unlocked.
fn lock(file: &std::fs::File, path: &Path, exclusive: bool) -> Result<(), StoreError> {
    let locked = if exclusive {
        file.lock()
    } else {
        file.lock_shared()
    };
    match locked {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
            tracing::warn!(path = %path.display(), "file locks unsupported; transcript unlocked");
            Ok(())
        }
        Err(e) => Err(io_error(path)(e)),
    }
}

/// A crash (or a failed write) can leave the last line without its newline. Before appending
/// after it: keep it (add the newline) when it is a whole JSON object, else cut it off, so the
/// next line starts clean. Reads only the last line. Returns the length afterwards.
fn repair_tail(file: &mut std::fs::File, path: &Path) -> Result<u64, StoreError> {
    let len = file.metadata().map_err(io_error(path))?.len();
    if len == 0 {
        return Ok(0);
    }
    let mut last = [0u8];
    file.seek(SeekFrom::Start(len - 1))
        .map_err(io_error(path))?;
    file.read_exact(&mut last).map_err(io_error(path))?;
    if last[0] == b'\n' {
        return Ok(len);
    }
    let mut start = 0;
    let mut end = len;
    let mut chunk = Vec::new();
    while end > 0 {
        let from = end.saturating_sub(TAIL_CHUNK);
        chunk.clear();
        file.seek(SeekFrom::Start(from)).map_err(io_error(path))?;
        (&mut *file)
            .take(end - from)
            .read_to_end(&mut chunk)
            .map_err(io_error(path))?;
        if let Some(i) = chunk.iter().rposition(|&b| b == b'\n') {
            start = from + i as u64 + 1;
            break;
        }
        end = from;
    }
    let mut tail = Vec::new();
    file.seek(SeekFrom::Start(start)).map_err(io_error(path))?;
    file.read_to_end(&mut tail).map_err(io_error(path))?;
    // Any whole object is kept, also one this version does not know (a newer `manthan`'s).
    if serde_json::from_slice::<serde_json::Value>(&tail).is_ok_and(|v| v.is_object()) {
        file.seek(SeekFrom::End(0)).map_err(io_error(path))?;
        file.write_all(b"\n").map_err(io_error(path))?;
        Ok(len + 1)
    } else {
        tracing::warn!(
            path = %path.display(),
            bytes = tail.len(),
            "transcript ends in a torn line; cutting it off before appending"
        );
        file.set_len(start).map_err(io_error(path))?;
        Ok(start)
    }
}

/// Opens (creating owner-only) and appends `buf` in one write, under an exclusive lock, after
/// repairing a torn tail. `header`: `buf` starts with the thread header, so the file must be
/// empty; otherwise it must not be. A failed write is rolled back.
fn append_file(
    path: &Path,
    buf: &[u8],
    header: bool,
    check: bool,
    sync: bool,
) -> Result<(), StoreError> {
    if let Some(dir) = path.parent() {
        manthan_os::fs::create_private_dir_all(dir).map_err(io_error(dir))?;
    }
    if check && path.exists() && !manthan_os::fs::is_private(path).map_err(io_error(path))? {
        manthan_os::fs::restrict_file(path).map_err(io_error(path))?;
    }
    // A plain read-write handle, not an append-only one: repairing truncates, which needs
    // write access that append-only handles lack on Windows; the lock makes the seek to the
    // end safe.
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    let mut file = manthan_os::fs::open_private(&mut options, path).map_err(io_error(path))?;
    lock(&file, path, true)?;
    let len = repair_tail(&mut file, path)?;
    if header != (len == 0) {
        return Err(StoreError::Corrupt {
            what: path.display().to_string(),
            message: if header {
                "the transcript has a thread header already".into()
            } else {
                "the transcript has no thread header".into()
            },
        });
    }
    file.seek(SeekFrom::End(0)).map_err(io_error(path))?;
    if let Err(e) = file.write_all(buf) {
        // Do not leave half a batch for the next line to run into.
        let _ = file.set_len(len);
        return Err(io_error(path)(e));
    }
    if sync {
        file.sync_data().map_err(io_error(path))?;
    }
    Ok(())
}

/// Reads a whole transcript under a shared lock (never in the middle of another append).
fn read_file(path: &Path) -> Result<Vec<u8>, StoreError> {
    let mut file = std::fs::File::open(path).map_err(io_error(path))?;
    lock(&file, path, false)?;
    let mut content = Vec::new();
    file.read_to_end(&mut content).map_err(io_error(path))?;
    Ok(content)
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
        for (n, entry) in entries.iter().enumerate() {
            if let TranscriptEntry::Thread { thread: header } = entry
                && (n > 0 || header.id != thread)
            {
                return Err(StoreError::Corrupt {
                    what: "transcript entry".into(),
                    message: format!(
                        "header of {} appended to {thread} (a header comes first, once, with \
                         its own id)",
                        header.id
                    ),
                });
            }
        }
        let header = matches!(entries[0], TranscriptEntry::Thread { .. });
        let state = self.state(thread);
        let mut state = state.lock().await;
        let path = if let Some(path) = self.locate(thread, &mut state).await? {
            path
        } else {
            let TranscriptEntry::Thread { thread: header } = &entries[0] else {
                return Err(StoreError::NotFound(thread));
            };
            let home = self.home.clone();
            let root = header.project_root.clone();
            blocking(move || {
                home.ensure()?;
                Ok(home.transcript_file(&ProjectKey::for_root(&root), thread))
            })
            .await?
        };
        let buf = encode(entries)?;
        let check = !state.checked;
        let sync = self.sync;
        let file = path.clone();
        blocking(move || append_file(&file, &buf, header, check, sync)).await?;
        state.path = Some(path);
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
            let content = read_file(&path)?;
            parse(&path, &content)
        })
        .await
    }
}
