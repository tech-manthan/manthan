//! Fakes: an in-memory session + transcript store and a fixed memory loader.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::{ForkPoint, Item, ItemKind, ThreadId, UnixMillis};

use crate::{
    MemoryFile, MemoryLoader, NewSession, SearchHit, SessionFilter, SessionMeta, SessionPatch,
    SessionStore, StoreError, TranscriptEntry, TranscriptStore,
};

#[derive(Default)]
struct State {
    sessions: BTreeMap<ThreadId, SessionMeta>,
    transcripts: BTreeMap<ThreadId, Vec<TranscriptEntry>>,
    indexed: Vec<(ThreadId, Item)>,
}

/// Sessions and transcripts in memory. Search is a case-insensitive substring match.
#[derive(Default)]
pub struct MemoryStore {
    state: Mutex<State>,
}

impl MemoryStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn text_of(item: &Item) -> Option<String> {
    match &item.kind {
        ItemKind::AssistantText { text } => Some(text.clone()),
        ItemKind::UserMessage { content } => Some(
            content
                .iter()
                .filter_map(|c| match c {
                    manthan_agent_protocol::UserContent::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" "),
        ),
        _ => None,
    }
}

fn matches(meta: &SessionMeta, filter: &SessionFilter) -> bool {
    filter.project.as_ref().is_none_or(|p| *p == meta.project)
        && filter.updated_before.is_none_or(|t| meta.updated_at < t)
}

#[async_trait]
impl SessionStore for MemoryStore {
    async fn create(&self, new: NewSession) -> Result<SessionMeta, StoreError> {
        let meta = SessionMeta {
            id: new.id,
            project: new.project,
            project_root: new.project_root,
            cwd: new.cwd,
            title: None,
            model: new.model,
            mode: new.mode,
            created_at: new.created_at,
            updated_at: new.created_at,
            turn_count: 0,
            usage: manthan_agent_protocol::Usage::default(),
            forked_from: None,
        };
        self.state().sessions.insert(meta.id, meta.clone());
        Ok(meta)
    }

    async fn get(&self, id: ThreadId) -> Result<Option<SessionMeta>, StoreError> {
        Ok(self.state().sessions.get(&id).cloned())
    }

    async fn list(&self, filter: SessionFilter) -> Result<Vec<SessionMeta>, StoreError> {
        let mut rows: Vec<_> = self
            .state()
            .sessions
            .values()
            .filter(|m| matches(m, &filter))
            .cloned()
            .collect();
        rows.sort_by_key(|m| std::cmp::Reverse(m.updated_at));
        if filter.limit > 0 {
            rows.truncate(filter.limit as usize);
        }
        Ok(rows)
    }

    async fn update(&self, id: ThreadId, patch: SessionPatch) -> Result<SessionMeta, StoreError> {
        let mut state = self.state();
        let meta = state
            .sessions
            .get_mut(&id)
            .ok_or(StoreError::NotFound(id))?;
        if let Some(title) = patch.title {
            meta.title = Some(title);
        }
        if let Some(model) = patch.model {
            meta.model = model;
        }
        if let Some(mode) = patch.mode {
            meta.mode = mode;
        }
        if let Some(t) = patch.updated_at {
            meta.updated_at = t;
        }
        meta.turn_count += patch.add_turns;
        if let Some(u) = patch.add_usage {
            meta.usage.input_tokens += u.input_tokens;
            meta.usage.output_tokens += u.output_tokens;
            meta.usage.cache_read_tokens += u.cache_read_tokens;
            meta.usage.cache_write_tokens += u.cache_write_tokens;
        }
        Ok(meta.clone())
    }

    async fn fork(
        &self,
        fork: ForkPoint,
        new_id: ThreadId,
        at: UnixMillis,
    ) -> Result<SessionMeta, StoreError> {
        let mut state = self.state();
        let mut meta = state
            .sessions
            .get(&fork.thread_id)
            .cloned()
            .ok_or(StoreError::NotFound(fork.thread_id))?;
        let mut copied = Vec::new();
        for entry in state.transcripts.get(&fork.thread_id).into_iter().flatten() {
            copied.push(entry.clone());
            if let (TranscriptEntry::Item { item }, Some(last)) = (entry, fork.through_item)
                && item.id == last
            {
                break;
            }
        }
        meta.id = new_id;
        meta.created_at = at;
        meta.updated_at = at;
        meta.forked_from = Some(fork);
        state.transcripts.insert(new_id, copied);
        state.sessions.insert(new_id, meta.clone());
        Ok(meta)
    }

    async fn search(
        &self,
        query: &str,
        filter: SessionFilter,
    ) -> Result<Vec<SearchHit>, StoreError> {
        let needle = query.to_lowercase();
        let state = self.state();
        let hits = state
            .indexed
            .iter()
            .filter_map(|(id, item)| {
                let text = text_of(item)?;
                let session = state.sessions.get(id)?;
                (matches(session, &filter) && text.to_lowercase().contains(&needle)).then(|| {
                    SearchHit {
                        session: session.clone(),
                        item_id: item.id,
                        snippet: text,
                    }
                })
            })
            .take(if filter.limit == 0 {
                usize::MAX
            } else {
                filter.limit as usize
            })
            .collect();
        Ok(hits)
    }

    async fn index(&self, id: ThreadId, items: &[Item]) -> Result<(), StoreError> {
        self.state()
            .indexed
            .extend(items.iter().map(|i| (id, i.clone())));
        Ok(())
    }
}

#[async_trait]
impl TranscriptStore for MemoryStore {
    async fn append(
        &self,
        thread: ThreadId,
        entries: &[TranscriptEntry],
    ) -> Result<(), StoreError> {
        self.state()
            .transcripts
            .entry(thread)
            .or_default()
            .extend_from_slice(entries);
        Ok(())
    }

    async fn load(&self, thread: ThreadId) -> Result<Vec<TranscriptEntry>, StoreError> {
        Ok(self
            .state()
            .transcripts
            .get(&thread)
            .cloned()
            .unwrap_or_default())
    }
}

/// Returns fixed memory files; directory memory is looked up by exact directory path.
#[derive(Default)]
pub struct StaticMemoryLoader {
    /// Returned by `load`.
    pub files: Vec<MemoryFile>,
    /// Returned by `load_directory` for each directory.
    pub directories: BTreeMap<PathBuf, Vec<MemoryFile>>,
}

#[async_trait]
impl MemoryLoader for StaticMemoryLoader {
    async fn load(&self, _project_root: &Path) -> Result<Vec<MemoryFile>, StoreError> {
        Ok(self.files.clone())
    }

    async fn load_directory(
        &self,
        _project_root: &Path,
        dir: &Path,
        already: &[PathBuf],
    ) -> Result<Vec<MemoryFile>, StoreError> {
        Ok(self
            .directories
            .get(dir)
            .into_iter()
            .flatten()
            .filter(|f| !already.contains(&f.path))
            .cloned()
            .collect())
    }
}
