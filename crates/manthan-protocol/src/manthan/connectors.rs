//! MCP connectors of the web chat (`docs/specs/server-v1.md` § Web chat tools): the admin's
//! registry under `/admin/connectors`, and the answer to a tool call that waits for the person.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::ConnectorId;
use crate::manthan::Role;

wire_enum! {
    /// How the server signs in to the connector.
    pub enum ConnectorAuthKind {
        /// No credentials.
        None,
        /// A static token sent as `Authorization: Bearer`.
        Bearer,
        /// OAuth 2.0 client credentials: the server gets a token from `oauth.token_url`.
        OauthClientCredentials,
    }
}

/// The OAuth client of `oauth_client_credentials` (the secret is write-only, in `secret`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectorOauth {
    /// Token endpoint (http or https; checked like the connector URL).
    pub token_url: String,
    /// Client id.
    pub client_id: String,
    /// Space-separated scopes; empty = none asked.
    #[serde(default)]
    pub scope: String,
}

/// A tool a connector offers, as its server listed it at the last test.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectorTool {
    /// The tool's own name.
    pub name: String,
    /// What it does, from the server.
    #[serde(default)]
    pub description: String,
    /// JSON Schema of its arguments.
    #[serde(default)]
    pub input_schema: Value,
    /// The server says it only reads (a hint, not trusted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    /// The server says it may destroy things (a hint, not trusted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
}

/// A connector, as admins see it. Secrets are never returned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Connector {
    /// `con_…`.
    pub id: ConnectorId,
    /// Always `connector`.
    pub object: String,
    /// Lowercase name, 1–32 of `a-z 0-9 _ -`; the model sees tools as `<name>__<tool>`.
    pub name: String,
    /// Shown in the chat's tools menu.
    pub title: String,
    /// The MCP endpoint (Streamable HTTP).
    pub url: String,
    /// Offered in the chat.
    pub enabled: bool,
    /// How the server signs in.
    pub auth: ConnectorAuthKind,
    /// A token or client secret is stored (sealed).
    pub has_secret: bool,
    /// The OAuth client, for `oauth_client_credentials`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth: Option<ConnectorOauth>,
    /// Plans whose people may use it; empty = every plan.
    pub allowed_plans: Vec<String>,
    /// Roles that may use it; empty = every role.
    pub allowed_roles: Vec<Role>,
    /// Tools that run without asking the person. Every other tool asks first.
    pub read_only_tools: Vec<String>,
    /// Write small arguments (up to 1 KB) of each call to the audit log.
    pub log_arguments: bool,
    /// The tools listed at the last test.
    pub tools: Vec<ConnectorTool>,
    /// When the tools were last listed.
    #[serde(default)]
    pub tools_checked_at: Option<i64>,
    /// Created.
    pub created_at: i64,
    /// Last changed.
    pub updated_at: i64,
}

/// `POST /admin/connectors`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateConnector {
    /// Lowercase name, 1–32 of `a-z 0-9 _ -`, unique.
    pub name: String,
    /// 1–80 characters; default = the name.
    #[serde(default)]
    pub title: Option<String>,
    /// http or https URL of the MCP endpoint.
    pub url: String,
    /// Default `false`: test it first.
    #[serde(default)]
    pub enabled: bool,
    /// Default `none`.
    #[serde(default)]
    pub auth: Option<ConnectorAuthKind>,
    /// The bearer token, or the OAuth client secret. Write-only; sealed.
    #[serde(default)]
    pub secret: Option<String>,
    /// For `oauth_client_credentials`.
    #[serde(default)]
    pub oauth: Option<ConnectorOauth>,
    /// Empty = every plan.
    #[serde(default)]
    pub allowed_plans: Vec<String>,
    /// Empty = every role.
    #[serde(default)]
    pub allowed_roles: Vec<Role>,
    /// Tools that run without asking.
    #[serde(default)]
    pub read_only_tools: Vec<String>,
    /// Default `false`.
    #[serde(default)]
    pub log_arguments: bool,
}

/// `PATCH /admin/connectors/{connector_id}`: only the fields given change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateConnector {
    /// New name.
    #[serde(default)]
    pub name: Option<String>,
    /// New title.
    #[serde(default)]
    pub title: Option<String>,
    /// New URL.
    #[serde(default)]
    pub url: Option<String>,
    /// On or off.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// New sign-in kind; `none` removes the stored secret.
    #[serde(default)]
    pub auth: Option<ConnectorAuthKind>,
    /// A new token or client secret (write-only).
    #[serde(default)]
    pub secret: Option<String>,
    /// The OAuth client.
    #[serde(default)]
    pub oauth: Option<ConnectorOauth>,
    /// Plans allowed.
    #[serde(default)]
    pub allowed_plans: Option<Vec<String>>,
    /// Roles allowed.
    #[serde(default)]
    pub allowed_roles: Option<Vec<Role>>,
    /// Tools that run without asking.
    #[serde(default)]
    pub read_only_tools: Option<Vec<String>>,
    /// Argument logging.
    #[serde(default)]
    pub log_arguments: Option<bool>,
}

/// `POST /admin/connectors/{connector_id}/test`: the server was reached and listed its tools,
/// or why not. The tools are stored on the connector either way only when `ok`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ConnectorTest {
    /// Always `connector.test`.
    pub object: String,
    /// It answered `initialize` and `tools/list`.
    pub ok: bool,
    /// Why not, for the admin (no secrets, no answer bodies).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The server's own name from `initialize`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    /// The connector after the test.
    pub connector: Connector,
}

wire_enum! {
    /// The person's answer to a tool call that waits.
    pub enum ToolDecision {
        /// Run this call once.
        Allow,
        /// Do not run it; the model is told so.
        Deny,
    }
}

/// `POST /v1/conversations/{conversation_id}/tool-calls/{call_id}/approval`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ToolApproval {
    /// Allow once or deny.
    pub decision: ToolDecision,
}

/// The answer to a [`ToolApproval`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ToolApprovalResult {
    /// Always `tool_call.approval`.
    pub object: String,
    /// `false` when no call of that id waits (answered, timed out, or written on another
    /// replica).
    pub accepted: bool,
}

/// A connector the person may use, in `GET /v1/me/chat-settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ChatConnector {
    /// Name; the tool to ask for in `tools` is `mcp:<name>`.
    pub name: String,
    /// Title.
    pub title: String,
    /// Tools it offers.
    pub tools: u32,
}
