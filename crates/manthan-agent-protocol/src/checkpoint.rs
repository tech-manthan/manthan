//! Checkpoints (ARCHITECTURE-PLAN §2.2, §10.2): a snapshot taken after each turn that changed
//! files, so `/rewind` can restore the files, the conversation or both.

use std::path::PathBuf;

use manthan_protocol::time::UnixMillis;
use serde::{Deserialize, Serialize};

use crate::ids::{CheckpointId, ItemId, TurnId};

/// One snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Checkpoint {
    /// Id.
    pub id: CheckpointId,
    /// The turn it was taken after.
    pub turn_id: TurnId,
    /// When.
    pub created_at: UnixMillis,
    /// The last item of the conversation it covers (restoring the conversation drops later
    /// items from the model's context; the transcript keeps them).
    pub through_item: ItemId,
    /// Files the turn changed (relative to the project root), for the `/rewind` list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
}

/// What a rewind restores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RewindScope {
    /// The project files only; the conversation goes on.
    Files,
    /// The conversation only; files stay as they are.
    Conversation,
    /// Both.
    Both,
}
