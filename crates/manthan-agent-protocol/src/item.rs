//! Items: the units a turn is made of.

use std::path::PathBuf;

use manthan_protocol::time::UnixMillis;
use serde::{Deserialize, Serialize};

use crate::error::AgentError;
use crate::ids::{ApprovalId, ItemId, ThreadId, ToolCallId, TurnId};
use crate::tool::{PermissionTarget, ToolKind};

/// One entry of a turn. The common fields sit next to the kind's own fields in JSON:
/// `{"id": "item_…", "turn_id": "turn_…", "created_at": 0, "type": "assistant_text", "text": "…"}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Item {
    /// Id.
    pub id: ItemId,
    /// Turn it belongs to.
    pub turn_id: TurnId,
    /// When it was created (for streamed items: when streaming started).
    pub created_at: UnixMillis,
    /// What it is.
    #[serde(flatten)]
    pub kind: ItemKind,
}

/// The kinds of item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ItemKind {
    /// What the user typed (or a queued steering message).
    UserMessage {
        /// Text and mentions, in order.
        content: Vec<UserContent>,
    },
    /// Text the model wrote for the user (markdown).
    AssistantText {
        /// Full text (deltas arrive as [`crate::ItemDelta::Text`]).
        text: String,
    },
    /// The model's visible reasoning ("thinking").
    Reasoning {
        /// Reasoning text (may be a provider summary).
        text: String,
        /// Opaque provider signature that must be sent back unchanged (Anthropic thinking).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    /// The model asked to run a tool.
    ToolCall(ToolCall),
    /// The result handed back to the model.
    ToolResult(ToolResult),
    /// The agent asked the user for permission (thread and turn are the item's own; the
    /// standalone [`ApprovalRequest`] carries them for `ApprovalUi` and events).
    ApprovalRequest {
        /// Id the answer refers to.
        approval_id: ApprovalId,
        /// The tool call waiting for it.
        call_id: ToolCallId,
        /// What was shown.
        prompt: ApprovalPrompt,
    },
    /// The user's (or a rule's) answer to an approval request.
    ApprovalDecision(ApprovalOutcome),
    /// Something failed; shown to the user, and for tool-level errors also sent to the model.
    Error {
        /// The error.
        error: AgentError,
    },
    /// Compaction replaced older items with this summary in the model's context (the full
    /// transcript stays in the store).
    ContextSummary(ContextSummary),
}

/// A piece of a user message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum UserContent {
    /// Plain text.
    Text {
        /// The text.
        text: String,
    },
    /// An `@path` mention; core attaches the file (or a directory listing).
    Mention {
        /// Path as typed, resolved against the thread's `cwd`.
        path: PathBuf,
    },
    /// An image (pasted, dragged in, or named by path). Sent as an image part to a model with
    /// vision; otherwise described as text first.
    Image {
        /// Where the image is.
        source: ImageSource,
    },
}

/// Where an image comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ImageSource {
    /// A file, resolved against the thread's `cwd` (read after a `read` permission check).
    Path {
        /// The path.
        path: PathBuf,
    },
    /// Bytes in the message (a pasted image), base64 encoded.
    Base64 {
        /// MIME type: `image/png`, `image/jpeg`, `image/webp` or `image/gif`.
        media_type: String,
        /// Standard base64 with padding.
        data: String,
    },
    /// An `https` URL (fetched through the `web_fetch` rules).
    Url {
        /// The URL.
        url: String,
    },
}

/// A tool call from the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolCall {
    /// Provider-assigned call id.
    pub call_id: ToolCallId,
    /// Tool name.
    pub tool: String,
    /// Input as the model sent it (an object; invalid JSON is kept as a string value).
    pub input: serde_json::Value,
}

/// A tool's result for one call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolResult {
    /// The call it answers.
    pub call_id: ToolCallId,
    /// What the model sees.
    pub output: ToolOutput,
    /// Wall time the tool ran, in milliseconds.
    pub duration_ms: u64,
}

/// Output of a tool run, as the model sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ToolOutput {
    /// Text for the model (already truncated: head + tail + "N lines omitted …").
    pub content: String,
    /// `true` when the tool failed; `content` then says why, in words the model can act on.
    #[serde(default)]
    pub is_error: bool,
    /// Set when `content` is a truncated view of a larger output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncation: Option<Truncation>,
    /// Images for the model, in order after `content` (a `read` of a picture or a PDF page,
    /// an MCP image result). `content` names each one as `[Image: <label>]`. A model without
    /// vision gets a text description or a note instead.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImagePart>,
}

/// An image ready to send to a model: already resized to the media limits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ImagePart {
    /// `image/png` or `image/jpeg` (also `image/gif`, `image/webp` from other sources).
    pub media_type: String,
    /// Standard base64 with padding.
    pub data: String,
    /// What it shows, for people and for text-only models ("page 3", "frame at 00:42").
    pub label: String,
}

/// Where the full output of a truncated result lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Truncation {
    /// Handle the `read` tool accepts to page through the full output.
    pub handle: String,
    /// Lines in the full output.
    pub total_lines: u64,
    /// Lines left out of `content`.
    pub omitted_lines: u64,
    /// Bytes in the full output.
    pub total_bytes: u64,
}

/// An approval the agent waits for (ARCHITECTURE-PLAN §11.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ApprovalRequest {
    /// Id the answer refers to.
    pub approval_id: ApprovalId,
    /// Thread.
    pub thread_id: ThreadId,
    /// Turn.
    pub turn_id: TurnId,
    /// The tool call waiting for it.
    pub call_id: ToolCallId,
    /// What to show.
    pub prompt: ApprovalPrompt,
}

/// What the approval prompt shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ApprovalPrompt {
    /// Tool name.
    pub tool: String,
    /// Tool kind.
    pub kind: ToolKind,
    /// What the call touches.
    pub target: PermissionTarget,
    /// One line, e.g. "Run `npm test`" or "Edit src/main.rs".
    pub summary: String,
    /// Why it asks (mode default, sensitive path, outside the project, ...).
    pub reason: String,
    /// The exact effect: command, diff, URL, or raw input.
    pub detail: ApprovalDetail,
    /// Rules "Always allow in this project" would write, e.g. `Bash(npm test:*)`.
    #[serde(default)]
    pub suggested_rules: Vec<String>,
}

/// The exact effect shown in an approval prompt.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ApprovalDetail {
    /// A shell command.
    Command {
        /// Command line.
        command: String,
        /// Directory it runs in.
        cwd: PathBuf,
    },
    /// A file change as a unified diff (new files: diff against empty).
    FileChange {
        /// File.
        path: PathBuf,
        /// Unified diff.
        diff: String,
    },
    /// A URL to fetch.
    Fetch {
        /// URL.
        url: String,
    },
    /// Anything else: the raw input.
    Input {
        /// Input as the model sent it.
        input: serde_json::Value,
    },
}

/// An answer to an approval request (§11.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ApprovalDecision {
    /// Run this call only.
    AllowOnce,
    /// Run it, and allow the same tool + pattern for the rest of the session.
    AllowSession {
        /// Rule kept in memory, e.g. `Bash(npm test:*)`.
        rule: String,
    },
    /// Run it, and write an allow rule to the project settings file.
    AllowAlways {
        /// Rule written, e.g. `Bash(npm test:*)`.
        rule: String,
    },
    /// Run a changed version instead (edited command, edited content).
    EditThenAllow {
        /// The replacement tool input.
        input: serde_json::Value,
    },
    /// Do not run it. The note goes back to the model ("use pnpm instead").
    Deny {
        /// Optional note for the model.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}

/// The recorded outcome of an approval request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ApprovalOutcome {
    /// The request.
    pub approval_id: ApprovalId,
    /// The call.
    pub call_id: ToolCallId,
    /// The answer.
    pub decision: ApprovalDecision,
}

/// A compaction summary (ARCHITECTURE-PLAN §10.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ContextSummary {
    /// Structured summary text (goal, decisions, files changed, open todos, errors seen).
    pub text: String,
    /// The last item the summary replaces in the model's context.
    pub replaces_through: ItemId,
    /// Tokens before and after.
    pub tokens_before: u64,
    /// Tokens after compaction.
    pub tokens_after: u64,
}

/// One entry of the plan list the `todo` tool keeps (pinned after compaction).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TodoItem {
    /// What to do.
    pub content: String,
    /// Status.
    pub status: TodoStatus,
}

/// Status of a todo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    /// Not started.
    Pending,
    /// Being worked on (at most one).
    InProgress,
    /// Done.
    Completed,
}
