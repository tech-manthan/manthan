//! Server mode (`manthan mcp serve`): the agent's tools offered over MCP. What a tool may do
//! is decided by the [`ServeBackend`] (the CLI's, under its permission engine and sandbox).

use std::sync::Arc;

use async_trait::async_trait;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt as _};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::McpError;

/// One tool offered.
#[derive(Debug, Clone, PartialEq)]
pub struct ServedTool {
    /// Name.
    pub name: String,
    /// Description.
    pub description: String,
    /// JSON Schema of the arguments.
    pub input_schema: Value,
    /// It changes nothing (`readOnlyHint`).
    pub read_only: bool,
}

/// What a call returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedResult {
    /// Text for the caller.
    pub text: String,
    /// The call failed (the text says why).
    pub is_error: bool,
}

/// Runs the tools.
#[async_trait]
pub trait ServeBackend: Send + Sync + 'static {
    /// The tools to list.
    fn tools(&self) -> Vec<ServedTool>;

    /// Runs one; `cancel` fires when the caller cancels the request.
    async fn call(&self, name: &str, arguments: Value, cancel: CancellationToken) -> ServedResult;
}

struct Handler {
    backend: Arc<dyn ServeBackend>,
}

#[allow(clippy::unused_async_trait_impl)] // the SDK's trait methods return futures
impl ServerHandler for Handler {
    fn get_info(&self) -> ServerConfig {
        let base = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        let Ok(mut v) = serde_json::to_value(&base) else {
            return base;
        };
        v["serverInfo"] = json!({"name": "manthan", "version": env!("CARGO_PKG_VERSION")});
        v["instructions"] = json!("Manthan's coding tools; run_agent runs a whole agent turn.");
        serde_json::from_value(v).unwrap_or(base)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools: Vec<Value> = self
            .backend
            .tools()
            .into_iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": t.input_schema,
                    "annotations": {"readOnlyHint": t.read_only},
                })
            })
            .collect();
        serde_json::from_value(json!({ "tools": tools }))
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let v = serde_json::to_value(&request).unwrap_or(Value::Null);
        let name = v["name"].as_str().unwrap_or_default().to_owned();
        if !self.backend.tools().iter().any(|t| t.name == name) {
            return Err(ErrorData::invalid_params(
                format!("no tool named {name}"),
                None,
            ));
        }
        let arguments = v
            .get("arguments")
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let result = self
            .backend
            .call(&name, arguments, context.ct.clone())
            .await;
        let result: CallToolResult = serde_json::from_value(json!({
            "content": [{"type": "text", "text": result.text}],
            "isError": result.is_error,
        }))
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(CallToolResponse::Complete(result))
    }
}

/// Serves `backend` over `transport` until the client goes away.
pub async fn serve<T, E, A>(backend: Arc<dyn ServeBackend>, transport: T) -> Result<(), McpError>
where
    T: rmcp::transport::IntoTransport<RoleServer, E, A> + Send + 'static,
    E: std::error::Error + Send + Sync + 'static,
{
    let running = Handler { backend }
        .serve(transport)
        .await
        .map_err(|e| McpError::Connect {
            server: "client".to_owned(),
            message: e.to_string(),
        })?;
    running.waiting().await.map_err(|e| McpError::Connect {
        server: "client".to_owned(),
        message: e.to_string(),
    })?;
    Ok(())
}

/// Serves `backend` on this process's stdin and stdout.
pub async fn serve_stdio(backend: Arc<dyn ServeBackend>) -> Result<(), McpError> {
    serve(backend, (tokio::io::stdin(), tokio::io::stdout())).await
}
