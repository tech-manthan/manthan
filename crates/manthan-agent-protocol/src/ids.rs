//! Ids of threads, turns, items and approvals.
//!
//! These are prefixed UUIDv7 public ids (ADR-0006), the same encoding as the server's ids:
//! `thr_`, `turn_`, `item_`, `apr_`, `ckpt_`, `inp_`, `task_` + 26 Crockford base32 characters.
//! Tool call ids are assigned by the model provider, so they are opaque strings.

use std::fmt;

use manthan_protocol::ids::{IdKind, PublicId};
use serde::{Deserialize, Serialize};

macro_rules! agent_id_kinds {
    ($( $(#[$meta:meta])* $kind:ident, $alias:ident, $prefix:literal; )+) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            pub enum $kind {}
            impl IdKind for $kind {
                const PREFIX: &'static str = $prefix;
                #[cfg(feature = "schema")]
                const SCHEMA_NAME: &'static str = stringify!($alias);
            }
            #[doc = concat!("Public id with prefix `", $prefix, "_`.")]
            pub type $alias = PublicId<$kind>;
        )+
    };
}

agent_id_kinds! {
    /// Marker: thread, i.e. one session (`thr_`).
    ThreadKind, ThreadId, "thr";
    /// Marker: turn (`turn_`).
    TurnKind, TurnId, "turn";
    /// Marker: item (`item_`).
    ItemKind, ItemId, "item";
    /// Marker: approval request (`apr_`).
    ApprovalKind, ApprovalId, "apr";
    /// Marker: checkpoint, a snapshot of the files and the conversation after a turn (`ckpt_`).
    CheckpointKind, CheckpointId, "ckpt";
    /// Marker: a question the agent asks the user, from the `ask_user` tool or an MCP server
    /// (`inp_`).
    InputRequestKind, InputRequestId, "inp";
    /// Marker: background task: a shell command, a subagent or a scheduled run (`task_`).
    TaskKind, TaskId, "task";
}

/// Id of one tool call, as the provider assigned it (`toolu_…`, `call_…`, or one the provider
/// adapter made up for models that send none). Ties a tool result to its call.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct ToolCallId(pub String);

impl fmt::Display for ToolCallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
