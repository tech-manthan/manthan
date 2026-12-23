//! Operations a client submits to a running thread.

use serde::{Deserialize, Serialize};

use crate::ids::ApprovalId;
use crate::item::{ApprovalDecision, UserContent};
use crate::mode::PermissionMode;
use crate::thread::ModelRef;

/// A user message to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInput {
    /// Text and mentions, in order.
    pub content: Vec<UserContent>,
}

/// Something the client asks the thread to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Op {
    /// Start a turn with this message. If a turn is running it is queued as a steer.
    StartTurn {
        /// The message.
        input: UserInput,
    },
    /// Add a message to the running turn; the model sees it at its next step.
    Steer {
        /// The message.
        input: UserInput,
    },
    /// Cancel the running stream and tool, end the turn as `interrupted`.
    Interrupt,
    /// Answer an approval request (protocol clients; the CLI answers through `ApprovalUi`).
    Approve {
        /// Request.
        approval_id: ApprovalId,
        /// Answer.
        decision: ApprovalDecision,
    },
    /// Change the permission mode.
    SetMode {
        /// New mode.
        mode: PermissionMode,
    },
    /// Change the model for following turns.
    SetModel {
        /// New model.
        model: ModelRef,
    },
    /// Compact the context now (`/compact`), optionally with instructions for the summary.
    Compact {
        /// Extra instructions for the summary.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
    },
    /// Forget the conversation for the model (`/clear`); a new thread continues.
    Clear,
}
