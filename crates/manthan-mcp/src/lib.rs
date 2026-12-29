//! Model Context Protocol for the agent: config files, the client traits, tool naming.
//!
//! Core asks an [`McpConnector`] to connect each enabled server from the merged config and gets
//! an [`McpClient`]; each [`McpTool`] it lists is offered to the model as an agent tool. What
//! the server asks of the client (elicitation, sampling, roots) goes through
//! [`ClientHandlers`], which core implements over its events and providers.
//!
//! Contract: `docs/specs/agent-extensions.md` § MCP.

pub mod client;
pub mod config;
pub mod connector;
pub mod expand;
pub mod load;
pub mod names;
pub mod oauth;
pub mod serve;
pub mod sse;
pub mod stdio;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use manthan_agent_protocol::{InputResponse, McpServerState};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

pub use config::{McpConfig, McpFile, McpScope, McpServerConfig, OAuthSettings, ScopedServer};
pub use connector::RmcpConnector;
pub use load::{
    LoadedServers, McpSources, PluginServers, ServerPolicy, SkipReason, SkippedServer, scope_name,
};
pub use names::{parse_tool_name, tool_name};
pub use stdio::{ProcessSpec, ProcessWrapper};

/// What a tool says about itself (MCP tool annotations). Hints only: a server can lie, so the
/// permission engine never trusts them to allow anything; they only pick the display and
/// whether a call may run in parallel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent switches, one per setting
pub struct ToolAnnotations {
    /// Human title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// It changes nothing.
    #[serde(default)]
    pub read_only: bool,
    /// It may destroy data.
    #[serde(default)]
    pub destructive: bool,
    /// Calling it twice is the same as once.
    #[serde(default)]
    pub idempotent: bool,
    /// It reaches outside the server (the web, other systems).
    #[serde(default)]
    pub open_world: bool,
}

/// One tool a server offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpTool {
    /// The server's name from the config.
    pub server: String,
    /// The tool's own name.
    pub name: String,
    /// Description (sent to the model, after a length cap).
    pub description: String,
    /// JSON Schema of the arguments.
    pub input_schema: serde_json::Value,
    /// Hints.
    #[serde(default)]
    pub annotations: ToolAnnotations,
}

/// One piece of a tool result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpContent {
    /// Text.
    Text {
        /// The text.
        text: String,
    },
    /// An image, base64.
    Image {
        /// MIME type.
        mime_type: String,
        /// Base64 data.
        data: String,
    },
    /// A resource the result points at or embeds.
    Resource {
        /// Its URI.
        uri: String,
        /// Embedded text, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

/// The result of a tool call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpCallResult {
    /// Content parts.
    pub content: Vec<McpContent>,
    /// Structured result, when the tool declares an output schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<serde_json::Value>,
    /// The tool reported an error (shown to the model like any failed tool).
    #[serde(default)]
    pub is_error: bool,
}

/// A resource a server lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpResource {
    /// Server name.
    pub server: String,
    /// URI.
    pub uri: String,
    /// Name.
    pub name: String,
    /// Description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// MIME type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

/// A prompt a server lists; it becomes the slash command `/mcp__<server>__<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPrompt {
    /// Server name.
    pub server: String,
    /// Prompt name.
    pub name: String,
    /// Description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Arguments, in order.
    #[serde(default)]
    pub arguments: Vec<McpPromptArgument>,
}

/// One prompt argument.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpPromptArgument {
    /// Name.
    pub name: String,
    /// Description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Required.
    #[serde(default)]
    pub required: bool,
}

/// What a server can send without being asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpNotification {
    /// Its tool list changed; list again.
    ToolsChanged,
    /// Its resource list changed.
    ResourcesChanged,
    /// Its prompt list changed.
    PromptsChanged,
    /// Progress of a running call.
    Progress {
        /// Done so far.
        progress: f64,
        /// Total, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        total: Option<f64>,
        /// Message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// A log line from the server.
    Log {
        /// Level as the server sent it.
        level: String,
        /// Text.
        message: String,
    },
}

/// A server's `sampling/createMessage` request, simplified: core runs it with the session's
/// model after the user approves (sampling is off unless `mcp.sampling` is on).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamplingRequest {
    /// Server name.
    pub server: String,
    /// System prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Messages as `(role, text)`, role `user` or `assistant`.
    pub messages: Vec<(String, String)>,
    /// Token cap.
    pub max_tokens: u32,
}

/// What core does for a server.
#[async_trait]
pub trait ClientHandlers: Send + Sync + 'static {
    /// Ask the user (elicitation); waits for `Op::ProvideInput`.
    async fn elicit(
        &self,
        server: &str,
        message: String,
        schema: serde_json::Value,
    ) -> InputResponse;

    /// Run a model call for the server, after approval. `Err` with a message the server sees.
    async fn sample(&self, request: SamplingRequest) -> Result<String, String>;

    /// The roots the server may see: the project root and `additionalDirectories`.
    fn roots(&self) -> Vec<PathBuf>;

    /// A notification arrived.
    fn notify(&self, server: &str, notification: McpNotification);
}

/// Errors of the client.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum McpError {
    /// The config is invalid (unknown type, missing command or URL).
    #[error("MCP config: {0}")]
    Config(String),
    /// The server could not be started or reached.
    #[error("MCP server {server}: {message}")]
    Connect {
        /// Server name.
        server: String,
        /// What happened.
        message: String,
    },
    /// The server needs the user to sign in (OAuth) first.
    #[error("MCP server {0} needs you to sign in")]
    NeedsAuth(String),
    /// The server answered with a JSON-RPC error.
    #[error("MCP server {server}: {message}")]
    Protocol {
        /// Server name.
        server: String,
        /// Its message.
        message: String,
    },
    /// The call ran past its timeout.
    #[error("MCP call timed out")]
    Timeout,
    /// The call was cancelled.
    #[error("MCP call cancelled")]
    Cancelled,
}

/// One connected server.
#[async_trait]
pub trait McpClient: Send + Sync + 'static {
    /// Its config name.
    fn server(&self) -> &str;

    /// Its state now.
    fn state(&self) -> McpServerState;

    /// Its tools (paged by the client; cached until `ToolsChanged`).
    async fn list_tools(&self) -> Result<Vec<McpTool>, McpError>;

    /// Calls a tool. `cancel` sends `notifications/cancelled`.
    async fn call_tool(
        &self,
        tool: &str,
        arguments: serde_json::Value,
        cancel: CancellationToken,
    ) -> Result<McpCallResult, McpError>;

    /// Its resources.
    async fn list_resources(&self) -> Result<Vec<McpResource>, McpError>;

    /// Reads a resource as text (binary resources are described, not inlined).
    async fn read_resource(&self, uri: &str) -> Result<String, McpError>;

    /// Its prompts.
    async fn list_prompts(&self) -> Result<Vec<McpPrompt>, McpError>;

    /// Renders a prompt to the text of a user message.
    async fn get_prompt(
        &self,
        name: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<String, McpError>;

    /// Disconnects (stdio: ends the process tree).
    async fn close(&self);
}

/// Connects servers from config.
#[async_trait]
pub trait McpConnector: Send + Sync + 'static {
    /// Starts or connects one server.
    async fn connect(
        &self,
        server: &ScopedServer,
        handlers: Arc<dyn ClientHandlers>,
    ) -> Result<Arc<dyn McpClient>, McpError>;
}
