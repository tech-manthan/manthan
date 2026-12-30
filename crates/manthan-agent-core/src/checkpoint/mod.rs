//! Checkpoints and rewind (`[checkpoints]`, off by default).
//!
//! After every turn the thread takes a checkpoint: the turn's id, the last item of the
//! conversation it covers, and the project files the turn changed through file tools. Right
//! before a file tool first writes a file in a turn, the file's content as it was then is
//! stored in the project's shadow repository ([`shadow`]); at the end of the turn those
//! contents become one commit, so a checkpoint holds the state *before* its turn for exactly
//! the files the turn touched.
//!
//! Rewinding to checkpoint C puts every file touched by a later turn back to the content it had
//! before the first later turn that touched it (deleting files those turns created), and/or
//! drops the conversation after C's last item from the model's context. Checkpoints after C are
//! then gone: history stays linear. Changes made by shell commands are not tracked.
//!
//! Rewinding *before* C (`Op::RewindBefore`) does the same for C and every later checkpoint,
//! so it also undoes C's own turn: on the oldest checkpoint, the session's first turn. C is
//! then gone too.
//!
//! The transcript records each checkpoint and rewind (the source of truth on resume); the
//! session index keeps a copy for clients that list checkpoints. A rewind entry names its
//! checkpoint and the last item the conversation keeps: the checkpoint's own last item for a
//! rewind to it, anything else for a rewind before it, and [`no_item`] when nothing is kept.

pub(crate) mod shadow;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};
use std::sync::PoisonError;

use manthan_agent_protocol::{
    AgentError, AgentErrorCode, Checkpoint, CheckpointId, Event, ItemId, ItemKind, RewindScope,
};
use manthan_store::{CheckpointRecord, ProjectKey, TranscriptEntry};
use serde::{Deserialize, Serialize};

use self::shadow::Shadow;
use crate::thread::{Inner, ThreadState, error, storage};
use crate::turn::TurnCtx;

/// The manifest file in every checkpoint commit.
const MANIFEST: &str = "manifest.json";
/// Manifest format version.
const MANIFEST_VERSION: u32 = 1;

/// What one checkpoint commit says about its files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    files: Vec<Entry>,
}

/// One file of a checkpoint and its content before the turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    /// Relative to the project root, `/`-separated.
    path: String,
    #[serde(flatten)]
    before: Before,
}

/// A file as it was before a turn changed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Before {
    /// It existed with this content (a blob of the shadow repository).
    Present {
        blob: String,
        #[serde(default)]
        executable: bool,
    },
    /// It did not exist (the turn created it).
    Absent,
    /// Not saved, so it cannot be restored.
    Skipped { reason: String },
}

/// A thread's checkpoints.
#[derive(Default)]
pub(crate) struct ThreadCheckpoints {
    /// Checkpoints that can be rewound to, oldest first.
    list: Vec<CheckpointRecord>,
    /// Files the running turn changed, with their content before it.
    turn: BTreeMap<String, Before>,
    /// The shadow repository, once opened.
    shadow: Option<Shadow>,
    /// Why checkpoints are off for this thread (git missing, the home not writable).
    off: Option<String>,
    /// Told to the model with the next user message (what a rewind did to the files).
    note: Option<String>,
}

impl ThreadCheckpoints {
    /// The checkpoints rebuilt from a transcript, the newest `keep` of them.
    pub(crate) fn new(mut list: Vec<CheckpointRecord>, keep: u32) -> Self {
        let keep = usize::try_from(keep.max(1)).unwrap_or(usize::MAX);
        if list.len() > keep {
            list.drain(..list.len() - keep);
        }
        Self {
            list,
            ..Self::default()
        }
    }
}

/// The checkpoints a transcript holds after its rewinds (oldest first).
pub(crate) fn replay(entries: &[TranscriptEntry]) -> Vec<CheckpointRecord> {
    let mut list: Vec<CheckpointRecord> = Vec::new();
    for entry in entries {
        match entry {
            TranscriptEntry::Checkpoint { checkpoint, commit } => list.push(CheckpointRecord {
                checkpoint: checkpoint.clone(),
                commit: commit.clone(),
            }),
            TranscriptEntry::Rewound {
                checkpoint_id,
                through_item,
                ..
            } => {
                if let Some(p) = list.iter().position(|r| r.checkpoint.id == *checkpoint_id) {
                    // A rewind to the checkpoint keeps it; one before it does not.
                    let to_it = list[p].checkpoint.through_item == *through_item;
                    list.truncate(if to_it { p + 1 } else { p });
                }
            }
            _ => {}
        }
    }
    list
}

/// The item id a rewind entry names when the conversation keeps no item (a rewind before the
/// first turn): the UUIDv7 of time zero with no random bits, which no real item has.
pub(crate) fn no_item() -> ItemId {
    manthan_agent_protocol::checkpoint::no_item_kept()
}

/// How many items of `items` a conversation rewind that keeps `through` leaves.
pub(crate) fn kept_len(items: &[manthan_agent_protocol::Item], through: ItemId) -> Option<usize> {
    if through == no_item() {
        return Some(0);
    }
    items.iter().position(|i| i.id == through).map(|p| p + 1)
}

fn enabled(inner: &Inner) -> bool {
    inner.deps().config.checkpoints.enabled
}

fn ref_name(inner: &Inner, id: CheckpointId) -> String {
    format!("refs/manthan/{}/{id}", inner.id)
}

/// The note for the model about a rewind, taken once.
pub(crate) fn take_note(state: &mut ThreadState) -> Option<String> {
    state.checkpoints.note.take()
}

/// `path` relative to the project root as plain names joined by `/`; `None` outside it or for
/// a name that is not UTF-8.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let rel = path
        .strip_prefix(root)
        .ok()
        .map(Path::to_owned)
        .or_else(|| {
            let root = std::fs::canonicalize(root).ok()?;
            path.strip_prefix(&root).ok().map(Path::to_owned)
        })?;
    let mut parts = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(name) => parts.push(name.to_str()?.to_owned()),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The project file a relative path stands for; `None` for anything but plain names.
fn absolute(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = root.to_owned();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." || part.contains(['\\', '\0']) {
            return None;
        }
        let piece = Path::new(part);
        if !matches!(piece.components().next(), Some(Component::Normal(_)))
            || piece.components().count() != 1
        {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

async fn shadow(inner: &Inner, state: &mut ThreadState) -> Option<Shadow> {
    if state.checkpoints.off.is_some() {
        return None;
    }
    if let Some(shadow) = &state.checkpoints.shadow {
        return Some(shadow.clone());
    }
    let home = &inner.deps().home;
    let dir = home.checkpoints_dir(&ProjectKey::for_root(&inner.project_root));
    let opened = match dir.parent().map(|parent| home.ensure_private_dir(parent)) {
        Some(Err(e)) => Err(e.to_string()),
        _ => Shadow::open(&dir).await.map_err(|e| e.to_string()),
    };
    match opened {
        Ok(shadow) => {
            state.checkpoints.shadow = Some(shadow.clone());
            Some(shadow)
        }
        Err(e) => {
            inner.warn(format!(
                "checkpoints are off for this session (files cannot be rewound): {e}"
            ));
            state.checkpoints.off = Some(e);
            None
        }
    }
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_meta: &std::fs::Metadata) -> bool {
    false
}

/// Before a file tool writes `paths` (its permission target): saves the content each file has
/// now, once per turn. The last path is where the content really is (a symlink resolved).
pub(crate) async fn before_write(inner: &Inner, state: &mut ThreadState, paths: &[PathBuf]) {
    if !enabled(inner) {
        return;
    }
    let Some(path) = paths.last() else { return };
    let Some(rel) = relative(&inner.project_root, path) else {
        return;
    };
    if state.checkpoints.turn.contains_key(&rel) {
        return;
    }
    let before = match tokio::fs::metadata(path).await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Before::Absent,
        Err(e) => Before::Skipped {
            reason: e.to_string(),
        },
        Ok(meta) if meta.is_dir() => return,
        Ok(meta) if meta.len() > inner.deps().config.checkpoints.max_file_bytes => {
            Before::Skipped {
                reason: format!(
                    "larger than checkpoints.max_file_bytes ({} bytes)",
                    inner.deps().config.checkpoints.max_file_bytes
                ),
            }
        }
        Ok(meta) => {
            let Some(shadow) = shadow(inner, state).await else {
                return;
            };
            match tokio::fs::read(path).await {
                Ok(bytes) => match shadow.store(&bytes).await {
                    Ok(blob) => Before::Present {
                        blob,
                        executable: is_executable(&meta),
                    },
                    Err(e) => Before::Skipped {
                        reason: e.to_string(),
                    },
                },
                Err(e) => Before::Skipped {
                    reason: e.to_string(),
                },
            }
        }
    };
    state.checkpoints.turn.insert(rel, before);
}

/// After a turn: its checkpoint (when the turn left at least one item).
pub(crate) async fn after_turn(inner: &Inner, state: &mut ThreadState, turn: &TurnCtx) {
    if !enabled(inner) {
        return;
    }
    let touched = std::mem::take(&mut state.checkpoints.turn);
    let Some(last) = state
        .items
        .last()
        .filter(|i| i.turn_id == turn.id)
        .map(|i| i.id)
    else {
        return;
    };
    let id = CheckpointId::new_v7();
    let commit = if touched.is_empty() {
        None
    } else {
        save(inner, state, id, &touched).await
    };
    let record = CheckpointRecord {
        checkpoint: Checkpoint {
            id,
            turn_id: turn.id,
            created_at: inner.deps().clock.now(),
            through_item: last,
            files: touched.keys().map(PathBuf::from).collect(),
        },
        commit,
    };
    if let Err(e) = inner
        .deps()
        .transcripts
        .append(
            inner.id,
            &[TranscriptEntry::Checkpoint {
                checkpoint: record.checkpoint.clone(),
                commit: record.commit.clone(),
            }],
        )
        .await
    {
        inner.warn(format!("could not record the checkpoint: {e}"));
        return;
    }
    if let Err(e) = inner
        .deps()
        .sessions
        .record_checkpoint(inner.id, &record)
        .await
    {
        inner.warn(format!("could not index the checkpoint: {e}"));
    }
    inner.events.emit(Event::CheckpointCreated {
        checkpoint: record.checkpoint.clone(),
    });
    state.checkpoints.list.push(record);
    let keep = usize::try_from(inner.deps().config.checkpoints.keep.max(1)).unwrap_or(usize::MAX);
    if state.checkpoints.list.len() > keep {
        let dropped: Vec<CheckpointRecord> = state
            .checkpoints
            .list
            .drain(..state.checkpoints.list.len() - keep)
            .collect();
        forget(inner, state, &dropped).await;
    }
}

/// Saves the content before the turn of the files it touched; the commit, or `None` (with a
/// warning) when that failed.
async fn save(
    inner: &Inner,
    state: &mut ThreadState,
    id: CheckpointId,
    touched: &BTreeMap<String, Before>,
) -> Option<String> {
    let shadow = shadow(inner, state).await?;
    let manifest = Manifest {
        version: MANIFEST_VERSION,
        files: touched
            .iter()
            .map(|(path, before)| Entry {
                path: path.clone(),
                before: before.clone(),
            })
            .collect(),
    };
    let result = async {
        let text = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
        let manifest_blob = shadow.store(&text).await.map_err(|e| e.to_string())?;
        let mut entries = vec![(MANIFEST.to_owned(), manifest_blob)];
        let blobs: BTreeSet<&String> = touched
            .values()
            .filter_map(|b| match b {
                Before::Present { blob, .. } => Some(blob),
                _ => None,
            })
            .collect();
        entries.extend(blobs.into_iter().map(|b| (format!("blobs/{b}"), b.clone())));
        let parent = state
            .checkpoints
            .list
            .iter()
            .rev()
            .find_map(|r| r.commit.clone());
        let message = format!("checkpoint {id} of {}", inner.id);
        let commit = shadow
            .commit(&entries, parent.as_deref(), &message)
            .await
            .map_err(|e| e.to_string())?;
        shadow
            .set_ref(&ref_name(inner, id), &commit)
            .await
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(commit)
    }
    .await;
    match result {
        Ok(commit) => Some(commit),
        Err(e) => {
            inner.warn(format!(
                "could not save the files of this turn's checkpoint (rewinding past it will \
                 not restore them): {e}"
            ));
            None
        }
    }
}

/// Removes checkpoints from the shadow repository and the session index.
async fn forget(inner: &Inner, state: &mut ThreadState, dropped: &[CheckpointRecord]) {
    if dropped.is_empty() {
        return;
    }
    let ids: Vec<CheckpointId> = dropped.iter().map(|r| r.checkpoint.id).collect();
    if let Err(e) = inner.deps().sessions.drop_checkpoints(inner.id, &ids).await {
        inner.warn(format!("could not update the checkpoint index: {e}"));
    }
    let refs: Vec<String> = dropped
        .iter()
        .filter(|r| r.commit.is_some())
        .map(|r| ref_name(inner, r.checkpoint.id))
        .collect();
    if refs.is_empty() {
        return;
    }
    if let Some(shadow) = shadow(inner, state).await {
        let done = async {
            shadow.delete_refs(&refs).await?;
            shadow.prune().await
        };
        if let Err(e) = done.await {
            tracing::debug!(error = %e, "could not drop old checkpoints from the shadow repository");
        }
    }
}

/// What a file is put back to.
enum Restore {
    Write { bytes: Vec<u8>, executable: bool },
    Delete,
}

/// `Op::Rewind` (to the state after the checkpoint's turn) and, with `before`,
/// `Op::RewindBefore` (to the state before it). The caller holds the thread (no work runs).
pub(crate) async fn rewind(
    inner: &Inner,
    state: &mut ThreadState,
    id: CheckpointId,
    scope: RewindScope,
    before: bool,
) -> Result<(), AgentError> {
    let Some(index) = state
        .checkpoints
        .list
        .iter()
        .position(|r| r.checkpoint.id == id)
    else {
        return Err(error(
            AgentErrorCode::Config,
            format!(
                "no checkpoint {id} in this session (it may have been dropped by \
                 checkpoints.keep or by an earlier rewind)"
            ),
        ));
    };
    let target = state.checkpoints.list[index].checkpoint.clone();
    let kept = if before { index } else { index + 1 };
    let later: Vec<CheckpointRecord> = state.checkpoints.list[kept..].to_vec();
    let files = matches!(scope, RewindScope::Files | RewindScope::Both);
    let conversation = matches!(scope, RewindScope::Conversation | RewindScope::Both);
    // The last item the conversation keeps.
    let through = if before {
        state
            .items
            .iter()
            .position(|i| i.turn_id == target.turn_id)
            .map(|first| {
                first
                    .checked_sub(1)
                    .map_or_else(no_item, |p| state.items[p].id)
            })
    } else {
        state
            .items
            .iter()
            .any(|i| i.id == target.through_item)
            .then_some(target.through_item)
    };
    let through = match through {
        Some(through) => through,
        None if conversation => {
            return Err(error(
                AgentErrorCode::Internal,
                format!("the conversation of checkpoint {id} is not in this session"),
            ));
        }
        // Files only: the entry still has to tell a rewind before the checkpoint from one to it.
        None if before => no_item(),
        None => target.through_item,
    };
    let mut restored = Vec::new();
    let mut warnings = Vec::new();
    if files {
        let plan = plan_restore(inner, state, &later, &mut warnings).await?;
        restored = apply(&inner.project_root, plan, &mut warnings).await;
    }
    if conversation {
        truncate_conversation(inner, state, through);
    }
    let changed_later: BTreeSet<PathBuf> = later
        .iter()
        .flat_map(|r| r.checkpoint.files.clone())
        .collect();
    state.checkpoints.list.truncate(kept);
    state.checkpoints.turn.clear();
    forget(inner, state, &later).await;
    state.checkpoints.note = note(scope, &restored, &changed_later);
    inner
        .deps()
        .transcripts
        .append(
            inner.id,
            &[TranscriptEntry::Rewound {
                checkpoint_id: id,
                scope,
                through_item: through,
                at: inner.deps().clock.now(),
            }],
        )
        .await
        .map_err(|e| storage(&e))?;
    for warning in warnings {
        inner.warn(warning);
    }
    inner.events.emit(Event::Rewound {
        checkpoint_id: id,
        scope,
        before,
    });
    Ok(())
}

/// What the model is told after a rewind: the files that changed under it, or that the files
/// kept changes the conversation no longer shows.
fn note(
    scope: RewindScope,
    restored: &[String],
    changed_later: &BTreeSet<PathBuf>,
) -> Option<String> {
    let list = |paths: Vec<String>| {
        paths
            .iter()
            .map(|p| format!("- {p}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let text = match scope {
        RewindScope::Files if !restored.is_empty() => format!(
            "The user rewound these files to an earlier checkpoint; they no longer have the \
             changes made since (read them again before editing):\n{}",
            list(restored.to_vec())
        ),
        RewindScope::Conversation if !changed_later.is_empty() => format!(
            "The user rewound the conversation to an earlier point but kept the files: these \
             files may have changes this conversation does not show (read them again before \
             editing):\n{}",
            list(
                changed_later
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect()
            )
        ),
        _ => return None,
    };
    Some(format!("<rewind-note>\n{text}\n</rewind-note>"))
}

/// For every file a later checkpoint touched, its content before the first of them that
/// touched it. Reads everything first, so a failure restores nothing.
async fn plan_restore(
    inner: &Inner,
    state: &mut ThreadState,
    later: &[CheckpointRecord],
    warnings: &mut Vec<String>,
) -> Result<BTreeMap<String, Restore>, AgentError> {
    let mut decided: BTreeMap<String, Option<Before>> = BTreeMap::new();
    let mut shadow_repo = None;
    for record in later {
        if record.checkpoint.files.is_empty() {
            continue;
        }
        let Some(commit) = &record.commit else {
            for file in &record.checkpoint.files {
                let key = file.to_string_lossy().replace('\\', "/");
                if decided.insert(key.clone(), None).is_none() {
                    warnings.push(format!(
                        "{key} was not restored: its checkpoint's files were not saved"
                    ));
                }
            }
            continue;
        };
        if shadow_repo.is_none() {
            shadow_repo = shadow(inner, state).await;
        }
        let Some(shadow) = &shadow_repo else {
            return Err(error(
                AgentErrorCode::Internal,
                "the checkpoint repository cannot be opened; nothing was restored",
            ));
        };
        let manifest = read_manifest(shadow, commit).await?;
        for entry in manifest.files {
            decided.entry(entry.path).or_insert(Some(entry.before));
        }
    }
    let mut plan = BTreeMap::new();
    for (path, before) in decided {
        match before {
            None => {}
            Some(Before::Absent) => {
                plan.insert(path, Restore::Delete);
            }
            Some(Before::Skipped { reason }) => {
                warnings.push(format!(
                    "{path} was not restored: it was not saved ({reason})"
                ));
            }
            Some(Before::Present { blob, executable }) => {
                let Some(shadow) = &shadow_repo else { continue };
                let bytes = shadow.blob(&blob).await.map_err(|e| {
                    error(
                        AgentErrorCode::Internal,
                        format!("could not read the saved {path}; nothing was restored: {e}"),
                    )
                })?;
                plan.insert(path, Restore::Write { bytes, executable });
            }
        }
    }
    Ok(plan)
}

async fn read_manifest(shadow: &Shadow, commit: &str) -> Result<Manifest, AgentError> {
    let bytes = shadow.file_of(commit, MANIFEST).await.map_err(|e| {
        error(
            AgentErrorCode::Internal,
            format!("could not read checkpoint {commit}; nothing was restored: {e}"),
        )
    })?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| {
        error(
            AgentErrorCode::Internal,
            format!("checkpoint {commit} is unreadable; nothing was restored: {e}"),
        )
    })?;
    if manifest.version != MANIFEST_VERSION {
        return Err(error(
            AgentErrorCode::Internal,
            format!(
                "checkpoint {commit} has format {}; this version reads {MANIFEST_VERSION}",
                manifest.version
            ),
        ));
    }
    Ok(manifest)
}

/// Writes the plan; the paths restored. A file that cannot be written is a warning.
async fn apply(
    root: &Path,
    plan: BTreeMap<String, Restore>,
    warnings: &mut Vec<String>,
) -> Vec<String> {
    let mut done = Vec::new();
    for (rel, restore) in plan {
        let Some(path) = absolute(root, &rel) else {
            warnings.push(format!(
                "{rel} was not restored: not a path inside the project"
            ));
            continue;
        };
        let result = match restore {
            Restore::Delete => match tokio::fs::symlink_metadata(&path).await {
                Ok(meta) if meta.is_dir() => Ok(false),
                Ok(_) => tokio::fs::remove_file(&path).await.map(|()| true),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e),
            },
            Restore::Write { bytes, executable } => write_file(&path, &bytes, executable).await,
        };
        match result {
            Ok(true) => done.push(rel),
            Ok(false) => {}
            Err(e) => warnings.push(format!("{rel} was not restored: {e}")),
        }
    }
    done
}

async fn write_file(path: &Path, bytes: &[u8], executable: bool) -> std::io::Result<bool> {
    if tokio::fs::read(path).await.is_ok_and(|now| now == bytes) {
        return Ok(false);
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(path, bytes).await?;
    set_executable(path, executable).await?;
    Ok(true)
}

#[cfg(unix)]
async fn set_executable(path: &Path, executable: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let meta = tokio::fs::metadata(path).await?;
    let mode = meta.permissions().mode();
    let want = if executable {
        mode | ((mode & 0o444) >> 2)
    } else {
        mode & !0o111
    };
    if want != mode {
        tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(want)).await?;
    }
    Ok(())
}

#[cfg(not(unix))]
#[allow(clippy::unused_async)] // same signature as the Unix version, which awaits
async fn set_executable(_path: &Path, _executable: bool) -> std::io::Result<()> {
    Ok(())
}

/// Drops the items after `through` ([`no_item`]: all of them) from the model's context, and
/// what hangs on them: the plan list, `@path` attachments, the micro-compaction mark, loaded
/// directory memory.
fn truncate_conversation(inner: &Inner, state: &mut ThreadState, through: ItemId) {
    let Some(len) = kept_len(&state.items, through) else {
        return;
    };
    state.items.truncate(len);
    let kept: BTreeSet<ItemId> = state.items.iter().map(|i| i.id).collect();
    state.mentions.retain(|id, _| kept.contains(id));
    if state.micro_through.is_some_and(|id| !kept.contains(&id)) {
        state.micro_through = None;
    }
    let results: Vec<&str> = state
        .items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::ToolResult(r) => Some(r.output.content.as_str()),
            _ => None,
        })
        .collect();
    state.loaded_dirs.retain(|dir| {
        let mut marker = String::new();
        let _ = write!(
            marker,
            "<directory-instructions path=\"{}\">",
            dir.display()
        );
        results.iter().any(|r| r.contains(&marker))
    });
    // The plan as the kept conversation left it (a `/clear` empties it).
    let todos = crate::history::todos_of(&state.items[crate::compact::since_clear(&state.items)..]);
    let changed = {
        let mut current = state.todos.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = *current != todos;
        current.clone_from(&todos);
        changed
    };
    if changed {
        inner.events.emit(Event::TodosUpdated { todos });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_are_plain_names_inside_the_root() {
        let root = Path::new("/work/p");
        assert_eq!(
            relative(root, Path::new("/work/p/src/a.rs")).as_deref(),
            Some("src/a.rs")
        );
        assert_eq!(relative(root, Path::new("/work/p")), None);
        assert_eq!(relative(root, Path::new("/work/other/a.rs")), None);
        assert_eq!(
            absolute(root, "src/a.rs"),
            Some(PathBuf::from("/work/p/src/a.rs"))
        );
        for bad in [
            "",
            "../x",
            "a/../../x",
            "a//b",
            "/etc/passwd",
            "a/./b",
            "a\\b",
        ] {
            assert_eq!(absolute(root, bad), None, "{bad}");
        }
    }

    #[test]
    fn manifests_round_trip_and_replay_follows_rewinds() {
        let manifest = Manifest {
            version: MANIFEST_VERSION,
            files: vec![
                Entry {
                    path: "a.txt".into(),
                    before: Before::Present {
                        blob: "a".repeat(40),
                        executable: true,
                    },
                },
                Entry {
                    path: "new.txt".into(),
                    before: Before::Absent,
                },
                Entry {
                    path: "big.bin".into(),
                    before: Before::Skipped {
                        reason: "too big".into(),
                    },
                },
            ],
        };
        let text = serde_json::to_string(&manifest).unwrap();
        assert!(text.contains(r#""state":"absent""#), "{text}");
        assert_eq!(serde_json::from_str::<Manifest>(&text).unwrap(), manifest);

        let record = |n: i64| CheckpointRecord {
            checkpoint: Checkpoint {
                id: CheckpointId::new_v7(),
                turn_id: manthan_agent_protocol::TurnId::new_v7(),
                created_at: manthan_agent_protocol::UnixMillis(n),
                through_item: ItemId::new_v7(),
                files: Vec::new(),
            },
            commit: None,
        };
        let (a, b, c) = (record(1), record(2), record(3));
        let entry = |r: &CheckpointRecord| TranscriptEntry::Checkpoint {
            checkpoint: r.checkpoint.clone(),
            commit: None,
        };
        let entries = vec![
            entry(&a),
            entry(&b),
            TranscriptEntry::Rewound {
                checkpoint_id: a.checkpoint.id,
                scope: RewindScope::Files,
                through_item: a.checkpoint.through_item,
                at: manthan_agent_protocol::UnixMillis(4),
            },
            entry(&c),
        ];
        assert_eq!(replay(&entries), vec![a.clone(), c.clone()]);
        let kept = ThreadCheckpoints::new(vec![a, b, c.clone()], 1);
        assert_eq!(kept.list, vec![c]);
    }

    #[test]
    fn the_empty_conversation_marker_round_trips_and_keeps_nothing() {
        let id = no_item();
        let text = serde_json::to_string(&id).unwrap();
        assert_eq!(text, "\"item_0000000000e008000000000000\"");
        assert_eq!(serde_json::from_str::<ItemId>(&text).unwrap(), id);
        assert_ne!(ItemId::new_v7(), id);
        assert_eq!(kept_len(&[], id), Some(0));
        assert_eq!(kept_len(&[], ItemId::new_v7()), None);
    }

    #[test]
    fn replay_tells_a_rewind_before_a_checkpoint_from_one_to_it() {
        let record = || CheckpointRecord {
            checkpoint: Checkpoint {
                id: CheckpointId::new_v7(),
                turn_id: manthan_agent_protocol::TurnId::new_v7(),
                created_at: manthan_agent_protocol::UnixMillis(1),
                through_item: ItemId::new_v7(),
                files: Vec::new(),
            },
            commit: None,
        };
        let (a, b) = (record(), record());
        let entry = |r: &CheckpointRecord| TranscriptEntry::Checkpoint {
            checkpoint: r.checkpoint.clone(),
            commit: None,
        };
        let rewound = |r: &CheckpointRecord, through: ItemId| TranscriptEntry::Rewound {
            checkpoint_id: r.checkpoint.id,
            scope: RewindScope::Both,
            through_item: through,
            at: manthan_agent_protocol::UnixMillis(2),
        };
        // Before `b`: `a` stays; before `a` (nothing kept): none stays.
        let before_b = vec![entry(&a), entry(&b), rewound(&b, a.checkpoint.through_item)];
        assert_eq!(replay(&before_b), vec![a.clone()]);
        let before_a = vec![entry(&a), entry(&b), rewound(&a, no_item())];
        assert_eq!(replay(&before_a), Vec::new());
        let to_a = vec![entry(&a), entry(&b), rewound(&a, a.checkpoint.through_item)];
        assert_eq!(replay(&to_a), vec![a]);
    }

    #[test]
    fn notes_tell_the_model_what_changed() {
        assert_eq!(
            note(RewindScope::Both, &["a".into()], &BTreeSet::new()),
            None
        );
        assert_eq!(note(RewindScope::Files, &[], &BTreeSet::new()), None);
        let files = note(RewindScope::Files, &["src/a.rs".into()], &BTreeSet::new()).unwrap();
        assert!(files.contains("- src/a.rs") && files.starts_with("<rewind-note>"));
        let later = BTreeSet::from([PathBuf::from("b.rs")]);
        let conv = note(RewindScope::Conversation, &[], &later).unwrap();
        assert!(conv.contains("kept the files") && conv.contains("- b.rs"));
    }
}
