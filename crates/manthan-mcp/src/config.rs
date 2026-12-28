//! MCP config files and `[mcp]` in `config.toml`.
//!
//! Files: `~/.manthan/mcp.json` (user), `<project>/.manthan/mcp.json` (project, committed;
//! each server needs the user's approval once, recorded in settings), the managed
//! `managed-mcp.json` next to the managed settings file, and servers bundled by enabled
//! plugins. Shape: `{"mcpServers": {"<name>": {...}}}`. A server without `"type"` is `stdio`
//! when it has `"command"`, else `http`. String values may use `${VAR}` and `${VAR:-default}`;
//! secrets belong in the environment, never in the file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::McpError;
use crate::names::valid_server_name;

/// One `mcp.json` file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct McpFile {
    /// Servers by name.
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
}

impl McpFile {
    /// Parses a file and checks server names.
    pub fn parse(text: &str) -> Result<Self, McpError> {
        let file: Self = serde_json::from_str(text).map_err(|e| McpError::Config(e.to_string()))?;
        if let Some(bad) = file.mcp_servers.keys().find(|n| !valid_server_name(n)) {
            return Err(McpError::Config(format!(
                "server name {bad:?}: use letters, digits, '-' and '_' (no \"__\")"
            )));
        }
        Ok(file)
    }
}

/// How to reach one server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawServer", into = "RawServer")]
pub enum McpServerConfig {
    /// A program speaking MCP on stdin/stdout, started by the agent (in the sandbox when it is
    /// on).
    Stdio {
        /// Program.
        command: String,
        /// Arguments.
        args: Vec<String>,
        /// Extra environment.
        env: BTreeMap<String, String>,
        /// Working directory (default: the project root).
        cwd: Option<PathBuf>,
    },
    /// Streamable HTTP.
    Http {
        /// Endpoint URL.
        url: String,
        /// Extra headers (`${VAR}` allowed).
        headers: BTreeMap<String, String>,
        /// OAuth client settings; `None` = discover from the server's metadata and register
        /// dynamically when it asks for auth.
        oauth: Option<OAuthSettings>,
    },
    /// The older HTTP + SSE transport.
    Sse {
        /// SSE endpoint URL.
        url: String,
        /// Extra headers.
        headers: BTreeMap<String, String>,
    },
}

/// OAuth client settings for a server that does not support dynamic registration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct OAuthSettings {
    /// Client id registered with the server's authorization server.
    pub client_id: String,
    /// Scopes to ask for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oauth: Option<OAuthSettings>,
}

impl TryFrom<RawServer> for McpServerConfig {
    type Error = String;

    fn try_from(raw: RawServer) -> Result<Self, String> {
        let kind = raw.kind.clone().unwrap_or_else(|| {
            if raw.command.is_some() {
                "stdio".to_owned()
            } else {
                "http".to_owned()
            }
        });
        let only = |ok: bool, what: &str| {
            if ok {
                Ok(())
            } else {
                Err(format!("{what} is not valid for a {kind} server"))
            }
        };
        match kind.as_str() {
            "stdio" => {
                only(raw.url.is_none() && raw.headers.is_empty(), "url/headers")?;
                only(raw.oauth.is_none(), "oauth")?;
                Ok(Self::Stdio {
                    command: raw.command.ok_or("a stdio server needs \"command\"")?,
                    args: raw.args,
                    env: raw.env,
                    cwd: raw.cwd,
                })
            }
            "http" | "sse" => {
                only(
                    raw.command.is_none() && raw.args.is_empty() && raw.env.is_empty(),
                    "command/args/env",
                )?;
                only(raw.cwd.is_none(), "cwd")?;
                let url = raw.url.ok_or(format!("a {kind} server needs \"url\""))?;
                if kind == "sse" {
                    only(raw.oauth.is_none(), "oauth")?;
                    Ok(Self::Sse {
                        url,
                        headers: raw.headers,
                    })
                } else {
                    Ok(Self::Http {
                        url,
                        headers: raw.headers,
                        oauth: raw.oauth,
                    })
                }
            }
            other => Err(format!(
                "unknown server type {other:?} (stdio, http or sse)"
            )),
        }
    }
}

impl From<McpServerConfig> for RawServer {
    fn from(c: McpServerConfig) -> Self {
        match c {
            McpServerConfig::Stdio {
                command,
                args,
                env,
                cwd,
            } => Self {
                kind: Some("stdio".to_owned()),
                command: Some(command),
                args,
                env,
                cwd,
                ..Self::default()
            },
            McpServerConfig::Http {
                url,
                headers,
                oauth,
            } => Self {
                kind: Some("http".to_owned()),
                url: Some(url),
                headers,
                oauth,
                ..Self::default()
            },
            McpServerConfig::Sse { url, headers } => Self {
                kind: Some("sse".to_owned()),
                url: Some(url),
                headers,
                ..Self::default()
            },
        }
    }
}

/// Which file a server came from. When two scopes name the same server, the first in this
/// order wins: managed, local (a project server the user changed in
/// `.manthan/mcp.local.json`), project, user, plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpScope {
    /// `managed-mcp.json`.
    Managed,
    /// `<project>/.manthan/mcp.local.json` (git-ignored).
    Local,
    /// `<project>/.manthan/mcp.json`.
    Project,
    /// `~/.manthan/mcp.json`.
    User,
    /// Bundled by an enabled plugin.
    Plugin,
}

/// A server with its scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopedServer {
    /// Name.
    pub name: String,
    /// Scope.
    pub scope: McpScope,
    /// How to reach it.
    pub config: McpServerConfig,
}

/// `[mcp]` in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)] // independent switches, one per setting
pub struct McpConfig {
    /// Connect MCP servers at all. Off by default.
    pub enabled: bool,
    /// Seconds to wait for a server to start and answer `initialize`.
    pub startup_timeout_secs: u64,
    /// Seconds a tool call may run.
    pub tool_timeout_secs: u64,
    /// With more MCP tools than this, only their names go in the prompt and the model loads
    /// schemas with the tool-search tool.
    pub deferred_tools_threshold: u32,
    /// Largest tool result kept, in bytes, before it spills like a built-in tool's output.
    pub max_output_bytes: u64,
    /// Let servers ask for model calls (sampling), each after the user approves.
    pub sampling: bool,
    /// Let servers ask the user questions (elicitation).
    pub elicitation: bool,
    /// Offer server prompts as slash commands.
    pub prompts_as_commands: bool,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            startup_timeout_secs: 30,
            tool_timeout_secs: 600,
            deferred_tools_threshold: 40,
            max_output_bytes: 30_000,
            sampling: false,
            elicitation: true,
            prompts_as_commands: true,
        }
    }
}
