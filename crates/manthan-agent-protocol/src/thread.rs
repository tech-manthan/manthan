//! Threads (sessions) and turns.

use std::path::PathBuf;

use manthan_protocol::time::UnixMillis;
use serde::{Deserialize, Serialize};

use crate::error::AgentError;
use crate::ids::{ItemId, ThreadId, TurnId};
use crate::item::Item;
use crate::mode::PermissionMode;
use crate::usage::Usage;

/// Which model answers: a provider name from `config.toml` `[providers.<name>]` and a model id
/// that provider knows. Neither has a built-in default.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ModelRef {
    /// Provider name (config key), e.g. `manthan`.
    pub provider: String,
    /// Model id as the provider names it.
    pub model: String,
}

/// Where a forked thread branched off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ForkPoint {
    /// The thread it was forked from.
    pub thread_id: ThreadId,
    /// The last item copied into the fork (`None`: the whole thread).
    pub through_item: Option<ItemId>,
}

/// One conversation with the agent in one working directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Thread {
    /// Id.
    pub id: ThreadId,
    /// When it started.
    pub created_at: UnixMillis,
    /// When an item was last added.
    pub updated_at: UnixMillis,
    /// Project root (the git work tree containing `cwd`, else `cwd`).
    pub project_root: PathBuf,
    /// Working directory the session started in.
    pub cwd: PathBuf,
    /// Short title (first user message, or set by the user).
    pub title: Option<String>,
    /// Model in use (can change during the thread; each turn records its own).
    pub model: ModelRef,
    /// Permission mode in use.
    pub mode: PermissionMode,
    /// Set when the thread is a fork.
    pub forked_from: Option<ForkPoint>,
}

/// How a turn ended (or that it is still running).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    /// Still running.
    InProgress,
    /// The model stopped on its own.
    Completed,
    /// The user interrupted it (Esc / `Op::Interrupt`).
    Interrupted,
    /// An error ended it (see `Turn::error`).
    Failed,
}

/// One user request and everything the agent did to answer it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Turn {
    /// Id.
    pub id: TurnId,
    /// Thread it belongs to.
    pub thread_id: ThreadId,
    /// When it started.
    pub started_at: UnixMillis,
    /// When it ended (`None` while in progress).
    pub completed_at: Option<UnixMillis>,
    /// Status.
    pub status: TurnStatus,
    /// Model used for this turn.
    pub model: ModelRef,
    /// Items in order.
    pub items: Vec<Item>,
    /// Summed token usage of every model call in the turn.
    pub usage: Usage,
    /// Set when `status` is `failed`.
    pub error: Option<AgentError>,
}
