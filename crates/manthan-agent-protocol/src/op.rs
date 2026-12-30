//! Operations a client submits to a running thread.

use serde::{Deserialize, Serialize};

use crate::checkpoint::RewindScope;
use crate::ids::{ApprovalId, CheckpointId, InputRequestId, TaskId};
use crate::input::InputResponse;
use crate::item::{ApprovalDecision, UserContent};
use crate::mode::PermissionMode;
use crate::thread::ModelRef;

/// A user message to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct UserInput {
    /// Text and mentions, in order.
    pub content: Vec<UserContent>,
}

/// How much a model that can think does so before it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevel {
    /// Brief.
    Low,
    /// The usual amount.
    Medium,
    /// Thorough.
    High,
}

/// Something the client asks the thread to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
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
    /// Change how much the model thinks in following turns (`None`: back to the configured
    /// default). Models that cannot think ignore it.
    SetThinking {
        /// New level.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<ThinkingLevel>,
    },
    /// Change the output style for following turns (`/output-style`): one of the styles the
    /// session knows, `default` for none.
    SetOutputStyle {
        /// The style's name.
        name: String,
    },
    /// Compact the context now (`/compact`), optionally with instructions for the summary.
    Compact {
        /// Extra instructions for the summary.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
    },
    /// Forget the conversation for the model (`/clear`); a new thread continues.
    Clear,
    /// Restore files, the conversation or both to a checkpoint (`/rewind`, Esc Esc). Refused
    /// while a turn runs.
    Rewind {
        /// The checkpoint.
        checkpoint_id: CheckpointId,
        /// What to restore.
        scope: RewindScope,
    },
    /// Restore files, the conversation or both to the state *before* the checkpoint's turn
    /// (`Rewind` restores the state after it). On the oldest checkpoint this undoes the first
    /// turn it covers, e.g. the session's first turn. Refused while a turn runs.
    RewindBefore {
        /// The checkpoint whose turn (and every later one) is undone.
        checkpoint_id: CheckpointId,
        /// What to restore.
        scope: RewindScope,
    },
    /// Answer a question from `Event::InputRequested`.
    ProvideInput {
        /// The question.
        request_id: InputRequestId,
        /// The answer.
        response: InputResponse,
    },
    /// Rename the thread (`/rename`), also before the first message.
    SetTitle {
        /// New title.
        title: String,
    },
    /// Stop a background task.
    KillTask {
        /// The task.
        task_id: TaskId,
    },
}
