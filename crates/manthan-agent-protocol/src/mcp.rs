//! MCP server state as clients show it (`/mcp`, the app-server).

use serde::{Deserialize, Serialize};

/// Where a configured MCP server is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(extend("x-manthan-open" = true)))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum McpServerState {
    /// Starting or connecting.
    Starting,
    /// Connected; its tools are offered.
    Ready,
    /// It needs the user to sign in (OAuth) before it can connect.
    NeedsAuth,
    /// It failed to start or connect; see the message.
    Failed,
    /// Configured but switched off (by the user, a project not yet approved, or org policy).
    Disabled,
}

/// One MCP server's status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct McpServerStatus {
    /// Name from the MCP config.
    pub name: String,
    /// Which config file it came from: `user`, `project`, `local`, `managed` or `plugin`.
    pub scope: String,
    /// State.
    pub state: McpServerState,
    /// Tools it offers (0 until ready).
    #[serde(default)]
    pub tools: u32,
    /// Why it failed or is disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
