//! The ACP v1 messages the adapter reads and writes.
//!
//! Written from the stable part of the `agent-client-protocol-schema` crate (the version is in
//! [`crate::SCHEMA_VERSION`]): camelCase fields, unknown fields ignored, optional fields left
//! out when empty. Only what the adapter uses is here; `docs/specs/acp.md` lists the rest.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Method and notification names.
pub mod names {
    /// Client to agent: the handshake.
    pub const INITIALIZE: &str = "initialize";
    /// Client to agent: sign in with one of `authMethods`.
    pub const AUTHENTICATE: &str = "authenticate";
    /// Client to agent: a new session.
    pub const SESSION_NEW: &str = "session/new";
    /// Client to agent: an earlier session, with its history replayed.
    pub const SESSION_LOAD: &str = "session/load";
    /// Client to agent: an earlier session, without replay.
    pub const SESSION_RESUME: &str = "session/resume";
    /// Client to agent: stored sessions.
    pub const SESSION_LIST: &str = "session/list";
    /// Client to agent: close a session.
    pub const SESSION_CLOSE: &str = "session/close";
    /// Client to agent: a user message; the answer ends the turn.
    pub const SESSION_PROMPT: &str = "session/prompt";
    /// Client to agent (notification): stop the running turn.
    pub const SESSION_CANCEL: &str = "session/cancel";
    /// Client to agent: the older way to change mode.
    pub const SESSION_SET_MODE: &str = "session/set_mode";
    /// Client to agent: change a config option.
    pub const SESSION_SET_CONFIG_OPTION: &str = "session/set_config_option";
    /// Either way (notification): cancel a request.
    pub const CANCEL_REQUEST: &str = "$/cancel_request";
    /// Agent to client (notification): progress of a session.
    pub const SESSION_UPDATE: &str = "session/update";
    /// Agent to client: ask the user for permission.
    pub const SESSION_REQUEST_PERMISSION: &str = "session/request_permission";
}

/// Error codes.
pub mod codes {
    /// Not JSON.
    pub const PARSE_ERROR: i64 = -32700;
    /// Not a valid request here.
    pub const INVALID_REQUEST: i64 = -32600;
    /// Unknown method.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Params that do not match.
    pub const INVALID_PARAMS: i64 = -32602;
    /// The agent failed.
    pub const INTERNAL_ERROR: i64 = -32603;
    /// Authentication is needed first.
    pub const AUTH_REQUIRED: i64 = -32000;
    /// No such session (or other resource).
    pub const RESOURCE_NOT_FOUND: i64 = -32002;
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's `skip_serializing_if` passes a reference
fn is_false(b: &bool) -> bool {
    !*b
}

/// A name and version (`clientInfo`, `agentInfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Implementation {
    /// Program name.
    pub name: String,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Version.
    #[serde(default)]
    pub version: String,
}

/// `initialize` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    /// The newest version the client speaks.
    pub protocol_version: u16,
    /// What the client can do.
    #[serde(default)]
    pub client_capabilities: ClientCapabilities,
    /// The client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_info: Option<Implementation>,
}

/// What the client can do (only the parts the adapter looks at).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilities {
    /// File access through the client (not used; see the spec).
    #[serde(default)]
    pub fs: FileSystemCapabilities,
    /// Terminals through the client (not used; see the spec).
    #[serde(default, skip_serializing_if = "is_false")]
    pub terminal: bool,
    /// Session extensions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<ClientSessionCapabilities>,
}

/// `clientCapabilities.fs`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSystemCapabilities {
    /// `fs/read_text_file`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_text_file: bool,
    /// `fs/write_text_file`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub write_text_file: bool,
}

/// `clientCapabilities.session`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientSessionCapabilities {
    /// Present: the client shows `notice` updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notices: Option<Value>,
}

/// `initialize` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    /// The version both sides speak.
    pub protocol_version: u16,
    /// What the agent can do.
    pub agent_capabilities: AgentCapabilities,
    /// Ways to sign in (none: the CLI's own login is used).
    pub auth_methods: Vec<Value>,
    /// The agent.
    pub agent_info: Implementation,
}

/// What the agent can do.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    /// `session/load`.
    #[serde(default)]
    pub load_session: bool,
    /// Prompt content beyond text and links.
    #[serde(default)]
    pub prompt_capabilities: PromptCapabilities,
    /// MCP transports beyond stdio.
    #[serde(default)]
    pub mcp_capabilities: McpCapabilities,
    /// Optional session methods.
    #[serde(default)]
    pub session_capabilities: SessionCapabilities,
}

/// `promptCapabilities`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptCapabilities {
    /// `image` blocks.
    #[serde(default)]
    pub image: bool,
    /// `audio` blocks.
    #[serde(default)]
    pub audio: bool,
    /// `resource` blocks.
    #[serde(default)]
    pub embedded_context: bool,
}

/// `mcpCapabilities`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCapabilities {
    /// Streamable HTTP servers.
    #[serde(default)]
    pub http: bool,
    /// HTTP + SSE servers.
    #[serde(default)]
    pub sse: bool,
}

/// `sessionCapabilities`: each present object switches a method on.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCapabilities {
    /// `session/list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<Value>,
    /// `session/close`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<Value>,
    /// `session/resume`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Value>,
}

/// An environment variable for a stdio MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVariable {
    /// Name.
    pub name: String,
    /// Value.
    pub value: String,
}

/// An HTTP header for an HTTP MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpHeader {
    /// Name.
    pub name: String,
    /// Value.
    pub value: String,
}

/// An MCP server the client wants the session to use. Stdio servers carry no `type`; HTTP and
/// SSE servers say `"type": "http"` / `"sse"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    /// Transport: absent or `stdio`, `http`, `sse` (`acp` is refused).
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Name (the tools become `mcp__<name>__<tool>`).
    pub name: String,
    /// Program (stdio).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<PathBuf>,
    /// Arguments (stdio).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    /// Environment (stdio).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<EnvVariable>,
    /// Endpoint (http, sse).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Headers (http, sse).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<HttpHeader>,
}

/// `session/new` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSessionRequest {
    /// Working directory (absolute).
    pub cwd: PathBuf,
    /// MCP servers to connect.
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
}

/// `session/load` and `session/resume` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadSessionRequest {
    /// The session.
    pub session_id: String,
    /// Working directory (absolute).
    pub cwd: PathBuf,
    /// MCP servers to connect.
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
}

/// `session/new`, `session/load` and `session/resume` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOpened {
    /// The session (`session/new` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Permission modes.
    pub modes: SessionModeState,
    /// Mode, model and thinking level.
    pub config_options: Vec<SessionConfigOption>,
}

/// The modes and the current one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModeState {
    /// Current mode id.
    pub current_mode_id: String,
    /// Every mode that may be chosen.
    pub available_modes: Vec<SessionMode>,
}

/// One mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMode {
    /// Id (`default`, `accept-edits`, ...).
    pub id: String,
    /// Display name.
    pub name: String,
    /// What it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A selectable session setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionConfigOption {
    /// Id (`mode`, `model`, `thought_level`).
    pub id: String,
    /// Display name.
    pub name: String,
    /// What it sets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `mode`, `model`, `thought_level`, ...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Always `select` here.
    #[serde(rename = "type")]
    pub kind: String,
    /// The chosen value.
    pub current_value: String,
    /// The values.
    pub options: Vec<SessionConfigSelectOption>,
}

/// One value of a select option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionConfigSelectOption {
    /// Value id.
    pub value: String,
    /// Display name.
    pub name: String,
    /// What it means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// `session/set_config_option` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetConfigOptionRequest {
    /// The session.
    pub session_id: String,
    /// The option.
    pub config_id: String,
    /// `boolean` for boolean options; absent for select values.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The new value: a value id (select) or a boolean.
    pub value: Value,
}

/// `session/set_config_option` result and `config_option_update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOptions {
    /// Every option with its current value.
    pub config_options: Vec<SessionConfigOption>,
}

/// `session/set_mode` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModeRequest {
    /// The session.
    pub session_id: String,
    /// The mode.
    pub mode_id: String,
}

/// Params that name only a session (`session/close`, `session/cancel`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionIdParams {
    /// The session.
    pub session_id: String,
}

/// `session/list` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsRequest {
    /// Only sessions in this directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// From the previous page's `nextCursor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// `session/list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListSessionsResponse {
    /// Sessions, newest first.
    pub sessions: Vec<SessionInfo>,
    /// Pass to get the next page; absent on the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// One stored session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Id.
    pub session_id: String,
    /// Working directory.
    pub cwd: PathBuf,
    /// Title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Last activity, RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// `session/prompt` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    /// The session.
    pub session_id: String,
    /// The message.
    pub prompt: Vec<ContentBlock>,
}

/// Why a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// The model finished.
    EndTurn,
    /// The model hit its output limit.
    MaxTokens,
    /// The agent's step limit stopped the turn.
    MaxTurnRequests,
    /// The model refused.
    Refusal,
    /// The client cancelled.
    Cancelled,
}

/// `session/prompt` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResponse {
    /// Why the turn ended.
    pub stop_reason: StopReason,
}

/// A piece of a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Text (markdown).
    Text {
        /// The text.
        text: String,
    },
    /// An image.
    #[serde(rename_all = "camelCase")]
    Image {
        /// Base64 data.
        data: String,
        /// MIME type.
        mime_type: String,
        /// Where it came from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
    },
    /// Audio.
    #[serde(rename_all = "camelCase")]
    Audio {
        /// Base64 data.
        data: String,
        /// MIME type.
        mime_type: String,
    },
    /// A link to a file or other resource.
    #[serde(rename_all = "camelCase")]
    ResourceLink {
        /// URI.
        uri: String,
        /// Name.
        name: String,
        /// MIME type.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        /// Display title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// A resource's contents, inline.
    Resource {
        /// The contents.
        resource: EmbeddedResource,
    },
}

impl ContentBlock {
    /// A text block.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }
}

/// An embedded resource: text or binary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EmbeddedResource {
    /// Text contents.
    #[serde(rename_all = "camelCase")]
    Text {
        /// URI.
        uri: String,
        /// The text.
        text: String,
        /// MIME type.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
    /// Binary contents.
    #[serde(rename_all = "camelCase")]
    Blob {
        /// URI.
        uri: String,
        /// Base64 data.
        blob: String,
        /// MIME type.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
}

/// `session/update` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNotification {
    /// The session.
    pub session_id: String,
    /// What changed.
    pub update: SessionUpdate,
}

/// What changed in a session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
pub enum SessionUpdate {
    /// Part of a user message (replay).
    UserMessageChunk(ContentChunk),
    /// Part of the agent's answer.
    AgentMessageChunk(ContentChunk),
    /// Part of the agent's reasoning.
    AgentThoughtChunk(ContentChunk),
    /// A new tool call.
    ToolCall(ToolCall),
    /// A change to a tool call.
    ToolCallUpdate(ToolCallUpdate),
    /// The whole plan.
    Plan(Plan),
    /// The slash commands.
    #[serde(rename_all = "camelCase")]
    AvailableCommandsUpdate {
        /// Every command.
        available_commands: Vec<AvailableCommand>,
    },
    /// The mode changed.
    #[serde(rename_all = "camelCase")]
    CurrentModeUpdate {
        /// The new mode.
        current_mode_id: String,
    },
    /// Config options changed.
    #[serde(rename_all = "camelCase")]
    ConfigOptionUpdate {
        /// Every option.
        config_options: Vec<SessionConfigOption>,
    },
    /// Title or time changed.
    #[serde(rename_all = "camelCase")]
    SessionInfoUpdate {
        /// New title.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// Last activity, RFC 3339.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_at: Option<String>,
    },
    /// Context-window fill.
    UsageUpdate {
        /// Tokens in use.
        used: u64,
        /// The window.
        size: u64,
    },
    /// Something to show the user.
    Notice {
        /// `info`, `warning`, `error`.
        severity: String,
        /// One line.
        title: String,
    },
}

/// A piece of a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentChunk {
    /// The piece.
    pub content: ContentBlock,
    /// Which message it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

/// What a tool does, for the client's icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Reads.
    Read,
    /// Edits.
    Edit,
    /// Deletes.
    Delete,
    /// Moves.
    Move,
    /// Searches.
    Search,
    /// Runs a command.
    Execute,
    /// Thinks or plans.
    Think,
    /// Fetches from the network.
    Fetch,
    /// Switches mode.
    SwitchMode,
    /// Anything else.
    #[default]
    #[serde(other)]
    Other,
}

/// Where a tool call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    /// Not started (input streaming, or waiting for approval).
    #[default]
    Pending,
    /// Running.
    InProgress,
    /// Done.
    Completed,
    /// Failed or denied.
    Failed,
}

/// What a tool call shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolCallContent {
    /// Ordinary content.
    Content {
        /// The content.
        content: ContentBlock,
    },
    /// A file change.
    #[serde(rename_all = "camelCase")]
    Diff {
        /// File (absolute).
        path: PathBuf,
        /// Before (`None`: a new file).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_text: Option<String>,
        /// After.
        new_text: String,
    },
}

/// A file a tool call touches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallLocation {
    /// Absolute path.
    pub path: PathBuf,
    /// Line (1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

/// A new tool call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    /// Id.
    pub tool_call_id: String,
    /// Short description.
    pub title: String,
    /// Kind.
    #[serde(default)]
    pub kind: ToolKind,
    /// Status.
    #[serde(default)]
    pub status: ToolCallStatus,
    /// What it shows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content: Vec<ToolCallContent>,
    /// Files it touches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<ToolCallLocation>,
    /// Input as the model sent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    /// Output as the model got it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
}

/// A change to a tool call: only the fields that changed (`content` and `locations` replace).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallUpdate {
    /// Id.
    pub tool_call_id: String,
    /// New title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// New kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ToolKind>,
    /// New status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ToolCallStatus>,
    /// New content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Vec<ToolCallContent>>,
    /// New locations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<Vec<ToolCallLocation>>,
    /// Input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<Value>,
    /// Output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<Value>,
}

/// The plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    /// Every entry.
    pub entries: Vec<PlanEntry>,
}

/// One plan entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanEntry {
    /// What to do.
    pub content: String,
    /// `high`, `medium`, `low`.
    pub priority: String,
    /// `pending`, `in_progress`, `completed`.
    pub status: String,
}

/// A slash command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableCommand {
    /// Name without the slash.
    pub name: String,
    /// What it does.
    pub description: String,
    /// What to type after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<CommandInput>,
}

/// A command's argument hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInput {
    /// Shown while the user types the argument.
    pub hint: String,
}

/// `session/request_permission` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPermissionRequest {
    /// The session.
    pub session_id: String,
    /// The tool call waiting.
    pub tool_call: ToolCallUpdate,
    /// The choices.
    pub options: Vec<PermissionOption>,
}

/// One choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    /// Id the answer names.
    pub option_id: String,
    /// Label.
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once`, `reject_always`.
    pub kind: String,
}

/// `session/request_permission` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestPermissionResponse {
    /// The answer.
    pub outcome: PermissionOutcome,
}

/// The user's answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PermissionOutcome {
    /// The prompt was dismissed (or the turn cancelled).
    Cancelled,
    /// A choice.
    #[serde(rename_all = "camelCase")]
    Selected {
        /// Its id.
        option_id: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stdio_servers_need_no_type() {
        let s: McpServer = serde_json::from_value(json!({
            "name": "fs", "command": "/bin/fs", "args": ["-v"], "env": [{"name": "A", "value": "1"}]
        }))
        .unwrap();
        assert_eq!(s.kind, None);
        assert_eq!(s.args, ["-v"]);
    }

    #[test]
    fn updates_are_tagged_and_camel_case() {
        let u = SessionNotification {
            session_id: "s".into(),
            update: SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                tool_call_id: "c".into(),
                status: Some(ToolCallStatus::InProgress),
                ..ToolCallUpdate::default()
            }),
        };
        assert_eq!(
            serde_json::to_value(&u).unwrap(),
            json!({"sessionId": "s", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "in_progress"}})
        );
        let chunk = SessionUpdate::AgentMessageChunk(ContentChunk {
            content: ContentBlock::text("hi"),
            message_id: None,
        });
        assert_eq!(
            serde_json::to_value(&chunk).unwrap(),
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}})
        );
    }

    #[test]
    fn embedded_resources_are_text_or_blob() {
        let b: ContentBlock = serde_json::from_value(json!({
            "type": "resource", "resource": {"uri": "file:///a", "text": "x", "mimeType": "text/plain"}
        }))
        .unwrap();
        assert!(matches!(
            b,
            ContentBlock::Resource {
                resource: EmbeddedResource::Text { .. }
            }
        ));
        let b: ContentBlock = serde_json::from_value(json!({
            "type": "resource", "resource": {"uri": "file:///a.png", "blob": "AAAA"}
        }))
        .unwrap();
        assert!(matches!(
            b,
            ContentBlock::Resource {
                resource: EmbeddedResource::Blob { .. }
            }
        ));
    }

    #[test]
    fn permission_outcomes_read_both_forms() {
        let r: RequestPermissionResponse =
            serde_json::from_value(json!({"outcome": {"outcome": "cancelled"}})).unwrap();
        assert_eq!(r.outcome, PermissionOutcome::Cancelled);
        let r: RequestPermissionResponse = serde_json::from_value(
            json!({"outcome": {"outcome": "selected", "optionId": "allow_once"}}),
        )
        .unwrap();
        assert_eq!(
            r.outcome,
            PermissionOutcome::Selected {
                option_id: "allow_once".into()
            }
        );
    }

    #[test]
    fn unknown_tool_kinds_read_as_other() {
        let k: ToolKind = serde_json::from_value(json!("teleport")).unwrap();
        assert_eq!(k, ToolKind::Other);
    }
}
