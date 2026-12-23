//! The session index (SQLite).

use std::path::PathBuf;

use async_trait::async_trait;
use manthan_agent_protocol::{
    ForkPoint, ItemId, ModelRef, PermissionMode, ThreadId, UnixMillis, Usage,
};
use serde::{Deserialize, Serialize};

use crate::StoreError;
use crate::paths::ProjectKey;

/// A session's index row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    /// Thread id.
    pub id: ThreadId,
    /// Project.
    pub project: ProjectKey,
    /// Project root.
    pub project_root: PathBuf,
    /// Start directory.
    pub cwd: PathBuf,
    /// Title.
    pub title: Option<String>,
    /// Last model used.
    pub model: ModelRef,
    /// Last mode used.
    pub mode: PermissionMode,
    /// Created.
    pub created_at: UnixMillis,
    /// Last activity.
    pub updated_at: UnixMillis,
    /// Turns so far.
    pub turn_count: u64,
    /// Usage so far.
    pub usage: Usage,
    /// Fork origin.
    pub forked_from: Option<ForkPoint>,
}

/// A new session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewSession {
    /// Id (made by the core).
    pub id: ThreadId,
    /// Project.
    pub project: ProjectKey,
    /// Project root.
    pub project_root: PathBuf,
    /// Start directory.
    pub cwd: PathBuf,
    /// Model.
    pub model: ModelRef,
    /// Mode.
    pub mode: PermissionMode,
    /// Created.
    pub created_at: UnixMillis,
}

/// Changes to a session row (`None`: unchanged).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionPatch {
    /// New title.
    pub title: Option<String>,
    /// New model.
    pub model: Option<ModelRef>,
    /// New mode.
    pub mode: Option<PermissionMode>,
    /// New last-activity time.
    pub updated_at: Option<UnixMillis>,
    /// Turns to add.
    pub add_turns: u64,
    /// Usage to add.
    pub add_usage: Option<Usage>,
}

/// Which sessions to list or search.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFilter {
    /// Only this project (`None`: all).
    pub project: Option<ProjectKey>,
    /// Only sessions updated before this time (paging).
    pub updated_before: Option<UnixMillis>,
    /// Most rows to return (0: no limit).
    pub limit: u32,
}

/// One search result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    /// Session.
    pub session: SessionMeta,
    /// Matching item.
    pub item_id: ItemId,
    /// Text around the match.
    pub snippet: String,
}

/// Sessions: create, list, update, fork, search. Newest first everywhere.
#[async_trait]
pub trait SessionStore: Send + Sync + 'static {
    /// Adds a session.
    async fn create(&self, new: NewSession) -> Result<SessionMeta, StoreError>;

    /// One session.
    async fn get(&self, id: ThreadId) -> Result<Option<SessionMeta>, StoreError>;

    /// Sessions by `updated_at` descending.
    async fn list(&self, filter: SessionFilter) -> Result<Vec<SessionMeta>, StoreError>;

    /// Applies a patch.
    async fn update(&self, id: ThreadId, patch: SessionPatch) -> Result<SessionMeta, StoreError>;

    /// Copies a session's transcript through `fork.through_item` into a new session `new_id`.
    async fn fork(
        &self,
        fork: ForkPoint,
        new_id: ThreadId,
        at: UnixMillis,
    ) -> Result<SessionMeta, StoreError>;

    /// Full-text search over user messages and assistant text (FTS5).
    async fn search(
        &self,
        query: &str,
        filter: SessionFilter,
    ) -> Result<Vec<SearchHit>, StoreError>;

    /// Indexes items for search (called after each completed item or turn).
    async fn index(
        &self,
        id: ThreadId,
        items: &[manthan_agent_protocol::Item],
    ) -> Result<(), StoreError>;
}
