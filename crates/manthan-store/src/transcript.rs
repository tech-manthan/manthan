//! JSONL transcripts: one file per session, one [`TranscriptEntry`] per line, append-only.

use async_trait::async_trait;
use manthan_agent_protocol::{
    AgentError, Item, ModelRef, PermissionMode, Thread, ThreadId, TurnId, TurnStatus, UnixMillis,
    Usage,
};
use serde::{Deserialize, Serialize};

use crate::StoreError;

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
