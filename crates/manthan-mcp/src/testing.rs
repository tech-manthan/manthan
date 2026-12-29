//! Fakes: a scripted MCP client and a connector that hands out fakes by server name; a
//! scripted rmcp server and the recorded GitHub server ([`server`]); a local HTTP and SSE
//! server with a fake OAuth authorization server ([`http`]).

pub mod http;
pub mod server;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use manthan_agent_protocol::McpServerState;
use tokio_util::sync::CancellationToken;

use crate::{
    ClientHandlers, McpCallResult, McpClient, McpConnector, McpContent, McpError, McpPrompt,
    McpResource, McpTool, ScopedServer,
};

/// A server with fixed tools; each call returns the arguments as text and is recorded.
#[derive(Debug, Default)]
pub struct FakeMcpClient {
    /// Server name.
    pub name: String,
    /// Tools listed.
    pub tools: Vec<McpTool>,
    /// Resources and their text.
    pub resources: Vec<(McpResource, String)>,
    /// Prompts and the text they render to.
    pub prompts: Vec<(McpPrompt, String)>,
    calls: Mutex<Vec<(String, serde_json::Value)>>,
}

impl FakeMcpClient {
    /// A server named `name` with tools named `tools` (empty schemas).
    #[must_use]
    pub fn with_tools(name: &str, tools: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            tools: tools
                .iter()
                .map(|t| McpTool {
                    server: name.to_owned(),
                    name: (*t).to_owned(),
                    description: format!("fake tool {t}"),
                    input_schema: serde_json::json!({"type": "object"}),
                    annotations: crate::ToolAnnotations::default(),
                })
                .collect(),
            ..Self::default()
        }
    }

    /// Calls so far as `(tool, arguments)`.
    #[must_use]
    pub fn calls(&self) -> Vec<(String, serde_json::Value)> {
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[async_trait]
impl McpClient for FakeMcpClient {
    fn server(&self) -> &str {
        &self.name
    }

    fn state(&self) -> McpServerState {
        McpServerState::Ready
    }

    async fn list_tools(&self) -> Result<Vec<McpTool>, McpError> {
        Ok(self.tools.clone())
    }

    async fn call_tool(
        &self,
        tool: &str,
        arguments: serde_json::Value,
        cancel: CancellationToken,
    ) -> Result<McpCallResult, McpError> {
        if cancel.is_cancelled() {
            return Err(McpError::Cancelled);
        }
        if !self.tools.iter().any(|t| t.name == tool) {
            return Err(McpError::Protocol {
                server: self.name.clone(),
                message: format!("unknown tool {tool}"),
            });
        }
        self.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((tool.to_owned(), arguments.clone()));
        Ok(McpCallResult {
            content: vec![McpContent::Text {
                text: arguments.to_string(),
            }],
            structured: None,
            is_error: false,
        })
    }

    async fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        Ok(self.resources.iter().map(|(r, _)| r.clone()).collect())
    }

    async fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        self.resources
            .iter()
            .find(|(r, _)| r.uri == uri)
            .map(|(_, t)| t.clone())
            .ok_or_else(|| McpError::Protocol {
                server: self.name.clone(),
                message: format!("no resource {uri}"),
            })
    }

    async fn list_prompts(&self) -> Result<Vec<McpPrompt>, McpError> {
        Ok(self.prompts.iter().map(|(p, _)| p.clone()).collect())
    }

    async fn get_prompt(
        &self,
        name: &str,
        _arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<String, McpError> {
        self.prompts
            .iter()
            .find(|(p, _)| p.name == name)
            .map(|(_, t)| t.clone())
            .ok_or_else(|| McpError::Protocol {
                server: self.name.clone(),
                message: format!("no prompt {name}"),
            })
    }

    async fn close(&self) {}
}

/// Hands out a prepared client per server name; unknown names fail to connect.
#[derive(Default)]
pub struct FakeConnector {
    clients: Mutex<BTreeMap<String, Arc<dyn McpClient>>>,
}

impl FakeConnector {
    /// Adds a client.
    pub fn insert(&self, client: Arc<dyn McpClient>) {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(client.server().to_owned(), client);
    }
}

#[async_trait]
impl McpConnector for FakeConnector {
    async fn connect(
        &self,
        server: &ScopedServer,
        _handlers: Arc<dyn ClientHandlers>,
    ) -> Result<Arc<dyn McpClient>, McpError> {
        self.clients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&server.name)
            .cloned()
            .ok_or_else(|| McpError::Connect {
                server: server.name.clone(),
                message: "no fake for this server".to_owned(),
            })
    }
}
