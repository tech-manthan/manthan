//! The web chat's own API: conversations with a message tree, projects, artifacts, share links,
//! memory and chat settings (`docs/specs/server-v1.md` § Web chat). A route acts on the caller's
//! own data, or on data of an organisation they are a current member of; the org's owners and
//! admins may also read every member's. Anything else is 404 `not_found`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::common::TokenTotals;
use crate::ids::{
    ArtifactId, ConversationId, FileId, MemoryId, MessageId, OrgId, ProjectId, ShareId,
};

wire_enum! {
    /// Who wrote a message.
    pub enum ChatRole {
        /// Instructions.
        System,
        /// The person.
        User,
        /// The model.
        Assistant,
        /// A tool result.
        Tool,
    }
}

wire_enum! {
    /// Where a message is.
    pub enum MessageState {
        /// Done.
        Complete,
        /// Still being written.
        Streaming,
        /// Stopped by the person.
        Stopped,
        /// Failed; `error` says why.
        Error,
        /// Cut at the length limit (`finish_reason` `length`): it can be continued.
        Truncated,
        /// Stopped by the model's content filter (`finish_reason` `content_filter`).
        Filtered,
    }
}

wire_enum! {
    /// What an artifact holds.
    pub enum ArtifactKind {
        /// Source code.
        Code,
        /// Markdown document.
        Document,
        /// An HTML page, shown in a sandboxed frame.
        Html,
        /// An SVG image.
        Svg,
        /// A Mermaid diagram.
        Diagram,
    }
}

wire_enum! {
    /// Who can open a share link.
    pub enum ShareVisibility {
        /// Signed-in members of the organisation.
        Org,
        /// Anyone with the link.
        Public,
    }
}

wire_enum! {
    /// Who made a memory.
    pub enum MemorySource {
        /// The person wrote it.
        User,
        /// The model suggested it and the person kept it.
        Assistant,
    }
}

wire_enum! {
    /// `GET /v1/conversations/{conversation_id}/export?format=`.
    pub enum ExportFormat {
        /// `text/markdown`.
        Markdown,
        /// [`ConversationExport`].
        Json,
    }
}

/// A project: chats with shared files and instructions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Project {
    /// `prj_…`.
    pub id: ProjectId,
    /// Always `project`.
    pub object: String,
    /// Name.
    pub name: String,
    /// Instructions added to every chat in it.
    pub instructions: String,
    /// The org it acts in, if any.
    #[serde(default)]
    pub org_id: Option<OrgId>,
    /// Files attached.
    pub file_ids: Vec<FileId>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// `POST /v1/projects`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateProject {
    /// 1–120 characters.
    pub name: String,
    /// Instructions.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Act in this org (must be a member).
    #[serde(default)]
    pub org_id: Option<OrgId>,
}

/// `PATCH /v1/projects/{project_id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateProject {
    /// Name.
    #[serde(default)]
    pub name: Option<String>,
    /// Instructions.
    #[serde(default)]
    pub instructions: Option<String>,
}

/// `POST /v1/projects/{project_id}/files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct AddProjectFile {
    /// An uploaded file of the caller.
    pub file_id: FileId,
}

/// A conversation, without its messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Conversation {
    /// `cnv_…`.
    pub id: ConversationId,
    /// Who made it. Shown to org owners and admins reading the org's chats.
    #[serde(default)]
    pub user_id: Option<crate::ids::UserId>,
    /// Always `conversation`.
    pub object: String,
    /// Title.
    pub title: String,
    /// Model of the next answer.
    pub model: String,
    /// Project.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Org it acts in.
    #[serde(default)]
    pub org_id: Option<OrgId>,
    /// Pinned to the top.
    pub pinned: bool,
    /// Archived.
    pub archived: bool,
    /// The branch on screen ends here.
    #[serde(default)]
    pub current_leaf_id: Option<MessageId>,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    pub updated_at: i64,
}

/// `POST /v1/conversations`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateConversation {
    /// Default: made from the first message.
    #[serde(default)]
    pub title: Option<String>,
    /// Default: flag `ui.chat.default_model` or the first allowed model.
    #[serde(default)]
    pub model: Option<String>,
    /// Project.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Act in this org.
    #[serde(default)]
    pub org_id: Option<OrgId>,
}

/// `PATCH /v1/conversations/{conversation_id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateConversation {
    /// Title.
    #[serde(default)]
    pub title: Option<String>,
    /// Model.
    #[serde(default)]
    pub model: Option<String>,
    /// Pin.
    #[serde(default)]
    pub pinned: Option<bool>,
    /// Archive.
    #[serde(default)]
    pub archived: Option<bool>,
    /// Move into a project.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
    /// Show another branch.
    #[serde(default)]
    pub current_leaf_id: Option<MessageId>,
}

/// One stored message. Messages form a tree through `parent_id`; editing or regenerating adds a
/// sibling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct StoredMessage {
    /// `msg_…`.
    pub id: MessageId,
    /// Always `conversation.message`.
    pub object: String,
    /// Parent; `null` for the first message.
    #[serde(default)]
    pub parent_id: Option<MessageId>,
    /// Author.
    pub role: ChatRole,
    /// Content parts, in the chat completions shape (`text`, `image_url`, `file`, tool calls and
    /// results).
    pub content: Vec<Value>,
    /// Model, for assistant messages.
    #[serde(default)]
    pub model: Option<String>,
    /// State.
    pub status: MessageState,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// Why the model stopped (`stop`, `length`, `content_filter`, `tool_calls`), for answers.
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// Tokens, for assistant messages.
    #[serde(default)]
    pub usage: Option<TokenTotals>,
    /// Unix seconds.
    pub created_at: i64,
}

/// `GET /v1/conversations/{conversation_id}`: the conversation and its whole tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConversationDetail {
    /// The conversation.
    pub conversation: Conversation,
    /// Every message, oldest first.
    pub messages: Vec<StoredMessage>,
}

/// `POST /v1/conversations/{conversation_id}/messages`: add a message and answer it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SendMessage {
    /// A string or content parts.
    pub content: Value,
    /// Parent. Left out: the current leaf (the chat goes on). Another message, or `null` for a
    /// new first message, edits: a new branch.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::openai::common::double_option"
    )]
    pub parent_id: Option<Option<MessageId>>,
    /// Model for this answer.
    #[serde(default)]
    pub model: Option<String>,
    /// Uploaded files to attach.
    #[serde(default)]
    pub file_ids: Vec<FileId>,
    /// Chat tools to offer (`web_search`, `fetch_page`, `run_code`, MCP tool names); each needs its
    /// flag.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Stream the answer as [`ConversationEvent`]s (default `true`).
    #[serde(default)]
    pub stream: Option<bool>,
    /// How hard a thinking model thinks: `low`, `medium` or `high`. Left out: the model's
    /// default. Used only while `features.reasoning_content` is on for the caller.
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

/// `POST /v1/conversations/{conversation_id}/messages/{message_id}/regenerate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct RegenerateMessage {
    /// Another model.
    #[serde(default)]
    pub model: Option<String>,
    /// Stream (default `true`).
    #[serde(default)]
    pub stream: Option<bool>,
    /// As in [`SendMessage::reasoning_effort`].
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

wire_enum! {
    /// Kind of a [`ConversationEvent`].
    pub enum ConversationEventKind {
        /// A message was stored (`message`).
        Message,
        /// Text of the streaming message (`delta`).
        Delta,
        /// Thinking of the streaming message (`delta`), while `features.reasoning_content` is on.
        Reasoning,
        /// A tool call started or finished (`tool`).
        Tool,
        /// An artifact version was made (`artifact`).
        Artifact,
        /// The answer is complete (`message` has the final state).
        Done,
        /// The answer failed (`error`).
        Error,
    }
}

/// A server-sent event of a chat answer (`event: conversation`, then this JSON).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConversationEvent {
    /// Kind.
    #[serde(rename = "type")]
    pub kind: ConversationEventKind,
    /// The message concerned.
    pub message_id: MessageId,
    /// For `message` and `done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<StoredMessage>,
    /// For `delta`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<String>,
    /// For `tool`: name, arguments, status, result summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<Value>,
    /// For `artifact`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Artifact>,
    /// For `error`: a code of errors.md.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// An artifact version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Artifact {
    /// `art_…`.
    pub id: ArtifactId,
    /// Always `artifact`.
    pub object: String,
    /// Conversation.
    pub conversation_id: ConversationId,
    /// Message that made it.
    pub message_id: MessageId,
    /// Stable within the conversation across versions.
    pub key: String,
    /// 1, 2, ...
    pub version: u32,
    /// Kind.
    pub kind: ArtifactKind,
    /// Title.
    pub title: String,
    /// Language for `code`.
    #[serde(default)]
    pub language: Option<String>,
    /// Content.
    pub content: String,
    /// Unix seconds.
    pub created_at: i64,
}

/// `POST /v1/conversations/{conversation_id}/shares`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateShare {
    /// Org or public; each has its flag.
    pub visibility: ShareVisibility,
    /// Share up to this message (default: the current leaf). Later messages are never shown.
    #[serde(default)]
    pub upto_message_id: Option<MessageId>,
    /// Show the sharer's display name on the shared page (default `false`).
    #[serde(default)]
    pub show_name: Option<bool>,
}

/// A share link (the token is shown once, at creation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Share {
    /// `shr_…`.
    pub id: ShareId,
    /// Always `share`.
    pub object: String,
    /// Conversation.
    pub conversation_id: ConversationId,
    /// Who can open it.
    pub visibility: ShareVisibility,
    /// For `org`.
    #[serde(default)]
    pub org_id: Option<OrgId>,
    /// Last message shown.
    pub upto_message_id: MessageId,
    /// The shared page shows the sharer's name.
    #[serde(default)]
    pub show_name: bool,
    /// Unix seconds.
    pub created_at: i64,
    /// Unix seconds.
    #[serde(default)]
    pub revoked_at: Option<i64>,
}

/// 201 from `POST /v1/conversations/{conversation_id}/shares`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreatedShare {
    /// Secret part of the link, shown only now.
    pub token: String,
    /// Path to open, relative to `public_url` (the page of the web UI).
    pub path: String,
    /// The record.
    pub share: Share,
}
redacted_debug!(CreatedShare { share } secret { token, path });

/// `GET /public/shares/{token}`: a read-only copy. No ids of the owner, no files, no memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SharedConversation {
    /// Always `shared_conversation`.
    pub object: String,
    /// The link's id (`shr_…`), so a signed-in reader can report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_id: Option<ShareId>,
    /// Title.
    pub title: String,
    /// Owner's display name, or empty when the sharer chose to hide it.
    pub shared_by: String,
    /// Model of the last answer shown.
    #[serde(default)]
    pub model: Option<String>,
    /// Who can open it.
    pub visibility: ShareVisibility,
    /// The path from the first message to `upto_message_id`, without system and tool messages.
    pub messages: Vec<StoredMessage>,
    /// Unix seconds.
    pub shared_at: i64,
}

/// `GET /v1/conversations/{conversation_id}/export?format=json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConversationExport {
    /// Always `conversation_export`.
    pub object: String,
    /// The conversation.
    pub conversation: Conversation,
    /// Every message.
    pub messages: Vec<StoredMessage>,
    /// Every artifact version.
    pub artifacts: Vec<Artifact>,
}

/// A memory item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct MemoryItem {
    /// `mem_…`.
    pub id: MemoryId,
    /// Always `memory`.
    pub object: String,
    /// What is remembered, one fact.
    pub content: String,
    /// Who made it.
    pub source: MemorySource,
    /// Unix seconds.
    pub created_at: i64,
}

/// `POST /v1/me/memory`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateMemory {
    /// 1–500 characters.
    pub content: String,
}

/// `GET /v1/me/chat-settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChatSettings {
    /// Always `chat_settings`.
    pub object: String,
    /// The person's own memory switch (also needs `chat.memory.enabled`). Default `false`.
    pub memory_enabled: bool,
    /// Added to every chat.
    pub custom_instructions: String,
    /// Model for new chats.
    #[serde(default)]
    pub default_model: Option<String>,
    /// Chat tools this person can turn on now (`web_search`, `fetch_page`, `run_code`, and
    /// `mcp:<name>` per connector): their flag is on and the server is set up for them.
    #[serde(default)]
    pub available_tools: Vec<String>,
    /// The MCP connectors in `available_tools`, with their titles.
    #[serde(default)]
    pub connectors: Vec<crate::manthan::connectors::ChatConnector>,
    /// Chats not changed for this many seconds are deleted (`chat.retention`); 0 = kept until
    /// deleted.
    #[serde(default)]
    pub retention_seconds: u64,
    /// Deprecated: the account's light, dark or system choice, as `GET /v1/me/preferences`
    /// shows it (`system` until the person chooses).
    #[serde(default = "system_theme")]
    pub theme: String,
}

fn system_theme() -> String {
    "system".to_owned()
}

/// `DELETE /v1/conversations`: how many personal chats were deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConversationsDeleted {
    /// Always `conversations.deleted`.
    pub object: String,
    /// Personal chats deleted (chats made in an organisation belong to it and stay).
    pub deleted: u64,
}

/// `PATCH /v1/me/chat-settings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateChatSettings {
    /// Memory on or off.
    #[serde(default)]
    pub memory_enabled: Option<bool>,
    /// Custom instructions, at most 4000 characters.
    #[serde(default)]
    pub custom_instructions: Option<String>,
    /// Default model.
    #[serde(default)]
    pub default_model: Option<String>,
    /// Deprecated: sets the account's choice, as `PATCH /v1/me/preferences` does. `light`,
    /// `dark` or `system`.
    #[serde(default)]
    pub theme: Option<String>,
}
