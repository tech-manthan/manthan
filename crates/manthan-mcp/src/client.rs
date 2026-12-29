//! The client on rmcp: what the server asks of us goes to [`ClientHandlers`], and every
//! result comes back as this crate's plain types (converted through their JSON form, so the
//! SDK's types never leave this module).
//!
//! The newest MCP revision deprecates sampling, roots and logging in favour of requests from
//! inside a tool call; the revision we negotiate still has them, so the SDK's deprecation
//! warnings are silenced here.
#![allow(deprecated)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use manthan_agent_protocol::{InputResponse, McpServerState};
use rmcp::model::{
    CallToolRequestParams, ClientConfig, CreateMessageRequestParams, CreateMessageResult,
    ElicitRequestParams, ElicitResult, GetPromptRequestParams, ListRootsResult,
    LoggingMessageNotificationParam, ProgressNotificationParam, ReadResourceRequestParams,
    SamplingMessage,
};
use rmcp::service::{NotificationContext, RequestContext, RunningService};
use rmcp::{ClientHandler, ErrorData, Peer, RoleClient, ServiceError, ServiceExt as _};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::stdio::ServerProcess;
use crate::{
    ClientHandlers, McpCallResult, McpClient, McpContent, McpError, McpNotification, McpPrompt,
    McpPromptArgument, McpResource, McpTool, SamplingRequest, ToolAnnotations,
};

/// What the client offers the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // independent switches, one per capability
pub struct Offers {
    /// Answer `sampling/createMessage` (each call still needs the user's approval).
    pub sampling: bool,
    /// Answer `elicitation/create`.
    pub elicitation: bool,
}

/// The rmcp side of [`ClientHandlers`].
pub(crate) struct Bridge {
    server: String,
    handlers: Arc<dyn ClientHandlers>,
    offers: Offers,
    tools_stale: Arc<AtomicBool>,
}

fn rpc_error(message: impl Into<String>) -> ErrorData {
    ErrorData::new(rmcp::model::ErrorCode::INTERNAL_ERROR, message.into(), None)
}

#[allow(clippy::unused_async_trait_impl)] // the SDK's trait methods return futures
impl ClientHandler for Bridge {
    async fn create_message(
        &self,
        params: CreateMessageRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<CreateMessageResult, ErrorData> {
        if !self.offers.sampling {
            return Err(rpc_error("this client does not allow sampling"));
        }
        let v = serde_json::to_value(&params).unwrap_or(Value::Null);
        let messages = v["messages"]
            .as_array()
            .map(|m| {
                m.iter()
                    .map(|m| {
                        let role = m["role"].as_str().unwrap_or("user").to_owned();
                        (role, content_text(&m["content"]))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let request = SamplingRequest {
            server: self.server.clone(),
            system: v["systemPrompt"].as_str().map(str::to_owned),
            messages,
            max_tokens: u32::try_from(v["maxTokens"].as_u64().unwrap_or(1024)).unwrap_or(u32::MAX),
        };
        match self.handlers.sample(request).await {
            Ok(text) => Ok(CreateMessageResult::new(
                SamplingMessage::assistant_text(text),
                "manthan".to_owned(),
            )
            .with_stop_reason(CreateMessageResult::STOP_REASON_END_TURN)),
            Err(e) => Err(rpc_error(e)),
        }
    }

    async fn list_roots(
        &self,
        _context: RequestContext<RoleClient>,
    ) -> Result<ListRootsResult, ErrorData> {
        let roots: Vec<Value> = self
            .handlers
            .roots()
            .iter()
            .map(|p| json!({"uri": file_uri(p), "name": p.file_name().map(|n| n.to_string_lossy().into_owned())}))
            .collect();
        serde_json::from_value(json!({ "roots": roots })).map_err(|e| rpc_error(e.to_string()))
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        let v = serde_json::to_value(&request).unwrap_or(Value::Null);
        let answer = if self.offers.elicitation {
            let message = v["message"].as_str().unwrap_or_default().to_owned();
            let schema = v
                .get("requestedSchema")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object"}));
            self.handlers.elicit(&self.server, message, schema).await
        } else {
            InputResponse::Decline
        };
        let result = match answer {
            InputResponse::Accept { content } => json!({"action": "accept", "content": content}),
            InputResponse::Decline => json!({"action": "decline"}),
            InputResponse::Cancel => json!({"action": "cancel"}),
        };
        serde_json::from_value(result).map_err(|e| rpc_error(e.to_string()))
    }

    async fn on_progress(
        &self,
        params: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        self.handlers.notify(
            &self.server,
            McpNotification::Progress {
                progress: params.progress,
                total: params.total,
                message: serde_json::to_value(&params)
                    .ok()
                    .and_then(|v| v["message"].as_str().map(str::to_owned)),
            },
        );
    }

    async fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) {
        let v = serde_json::to_value(&params).unwrap_or(Value::Null);
        let message = match &v["data"] {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        self.handlers.notify(
            &self.server,
            McpNotification::Log {
                level: v["level"].as_str().unwrap_or("info").to_owned(),
                message,
            },
        );
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.tools_stale.store(true, Ordering::SeqCst);
        self.handlers
            .notify(&self.server, McpNotification::ToolsChanged);
    }

    async fn on_resource_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.handlers
            .notify(&self.server, McpNotification::ResourcesChanged);
    }

    async fn on_prompt_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.handlers
            .notify(&self.server, McpNotification::PromptsChanged);
    }

    fn get_info(&self) -> ClientConfig {
        client_info(self.offers)
    }
}

/// The `initialize` parameters: our name and version and the capabilities we offer.
fn client_info(offers: Offers) -> ClientConfig {
    let default = ClientConfig::default();
    let Ok(mut v) = serde_json::to_value(&default) else {
        return default;
    };
    let mut caps = json!({"roots": {"listChanged": false}});
    if offers.sampling {
        caps["sampling"] = json!({});
    }
    if offers.elicitation {
        caps["elicitation"] = json!({"form": {}});
    }
    v["capabilities"] = caps;
    // The newest version that still has `initialize` and requests from the server
    // (elicitation, sampling, roots); older servers negotiate down.
    v["protocolVersion"] = json!(rmcp::model::ProtocolVersion::LATEST_WITH_INITIALIZE);
    v["clientInfo"] = json!({"name": "manthan", "version": env!("CARGO_PKG_VERSION")});
    serde_json::from_value(v).unwrap_or(default)
}

/// `file://` URI of a path.
pub(crate) fn file_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !text.starts_with('/') {
        out.push('/');
    }
    for c in text.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            '%' => out.push_str("%25"),
            c => out.push(c),
        }
    }
    out
}

/// The text of a content value (one block or a list of blocks).
fn content_text(v: &Value) -> String {
    match v {
        Value::Array(parts) => parts
            .iter()
            .map(content_text)
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(_) => match v["type"].as_str() {
            Some("text") => v["text"].as_str().unwrap_or_default().to_owned(),
            Some(other) => format!("[{other} content]"),
            None => String::new(),
        },
        _ => String::new(),
    }
}

/// Stops what a failed start left running.
async fn stop(process: Option<ServerProcess>, tasks: &[tokio::task::AbortHandle]) {
    for t in tasks {
        t.abort();
    }
    if let Some(p) = process {
        p.kill().await;
    }
}

/// One server connected through rmcp.
pub struct RmcpClient {
    name: String,
    service: tokio::sync::Mutex<Option<RunningService<RoleClient, Bridge>>>,
    peer: Peer<RoleClient>,
    tools: Mutex<Option<Vec<McpTool>>>,
    tools_stale: Arc<AtomicBool>,
    process: Option<ServerProcess>,
    tasks: Vec<tokio::task::AbortHandle>,
    request_timeout: Duration,
    closed: AtomicBool,
}

impl std::fmt::Debug for RmcpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RmcpClient")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// How to start a client.
pub struct ClientOptions {
    /// Server name.
    pub server: String,
    /// What core does for it.
    pub handlers: Arc<dyn ClientHandlers>,
    /// What we offer.
    pub offers: Offers,
    /// Time for `initialize`.
    pub startup_timeout: Duration,
    /// Time for each request (tool calls included).
    pub request_timeout: Duration,
}

impl RmcpClient {
    /// Runs `initialize` over `transport` and returns the client. `process` (a stdio server)
    /// is killed and `tasks` (transport bridges) are stopped on close.
    pub(crate) async fn start<T, E, A>(
        options: ClientOptions,
        transport: T,
        process: Option<ServerProcess>,
        tasks: Vec<tokio::task::AbortHandle>,
    ) -> Result<Self, (McpError, Option<String>)>
    where
        T: rmcp::transport::IntoTransport<RoleClient, E, A> + Send + 'static,
        E: std::error::Error + Send + Sync + 'static,
    {
        let tools_stale = Arc::new(AtomicBool::new(false));
        let bridge = Bridge {
            server: options.server.clone(),
            handlers: options.handlers,
            offers: options.offers,
            tools_stale: Arc::clone(&tools_stale),
        };
        let service =
            match tokio::time::timeout(options.startup_timeout, bridge.serve(transport)).await {
                Ok(Ok(service)) => service,
                Ok(Err(e)) => {
                    let challenge = e.auth_challenge().map(str::to_owned);
                    let auth = challenge.is_some() || e.is_authorization_required();
                    stop(process, &tasks).await;
                    let err = if auth {
                        McpError::NeedsAuth(options.server.clone())
                    } else {
                        McpError::Connect {
                            server: options.server.clone(),
                            message: format!("initialize failed: {e}"),
                        }
                    };
                    return Err((err, challenge));
                }
                Err(_) => {
                    stop(process, &tasks).await;
                    return Err((
                        McpError::Connect {
                            server: options.server.clone(),
                            message: format!(
                                "no answer to initialize within {} s",
                                options.startup_timeout.as_secs()
                            ),
                        },
                        None,
                    ));
                }
            };
        let peer = service.peer().clone();
        Ok(Self {
            name: options.server,
            service: tokio::sync::Mutex::new(Some(service)),
            peer,
            tools: Mutex::new(None),
            tools_stale,
            process,
            tasks,
            request_timeout: options.request_timeout,
            closed: AtomicBool::new(false),
        })
    }

    fn protocol(&self, e: &ServiceError) -> McpError {
        if let ServiceError::McpError(data) = e {
            return McpError::Protocol {
                server: self.name.clone(),
                message: data.message.to_string(),
            };
        }
        if self.peer.is_transport_closed() {
            return McpError::Connect {
                server: self.name.clone(),
                message: "the connection to the server is closed".to_owned(),
            };
        }
        McpError::Protocol {
            server: self.name.clone(),
            message: e.to_string(),
        }
    }

    async fn timed<F, R>(&self, fut: F) -> Result<R, McpError>
    where
        F: std::future::Future<Output = Result<R, ServiceError>>,
    {
        match tokio::time::timeout(self.request_timeout, fut).await {
            Ok(Ok(r)) => Ok(r),
            Ok(Err(e)) => Err(self.protocol(&e)),
            Err(_) => Err(McpError::Timeout),
        }
    }

    /// Parses rmcp's JSON form of a value into ours.
    fn json<T: serde::Serialize>(&self, value: &T) -> Result<Value, McpError> {
        serde_json::to_value(value).map_err(|e| McpError::Protocol {
            server: self.name.clone(),
            message: e.to_string(),
        })
    }
}

/// A tool as JSON → ours.
pub(crate) fn tool_from_json(server: &str, v: &Value) -> Option<McpTool> {
    let name = v["name"].as_str()?.to_owned();
    let a = &v["annotations"];
    let flag = |k: &str| a[k].as_bool().unwrap_or(false);
    Some(McpTool {
        server: server.to_owned(),
        description: v["description"].as_str().unwrap_or_default().to_owned(),
        input_schema: v
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object"})),
        annotations: ToolAnnotations {
            title: a["title"]
                .as_str()
                .or_else(|| v["title"].as_str())
                .map(str::to_owned),
            read_only: flag("readOnlyHint"),
            destructive: flag("destructiveHint"),
            idempotent: flag("idempotentHint"),
            open_world: flag("openWorldHint"),
        },
        name,
    })
}

/// A tool result as JSON → ours.
pub(crate) fn result_from_json(v: &Value) -> McpCallResult {
    let mut content = Vec::new();
    for part in v["content"].as_array().into_iter().flatten() {
        let text = |k: &str| part[k].as_str().unwrap_or_default().to_owned();
        match part["type"].as_str() {
            Some("text") => content.push(McpContent::Text { text: text("text") }),
            Some("image") => content.push(McpContent::Image {
                mime_type: text("mimeType"),
                data: text("data"),
            }),
            Some("resource") => {
                let r = &part["resource"];
                content.push(McpContent::Resource {
                    uri: r["uri"].as_str().unwrap_or_default().to_owned(),
                    text: r["text"].as_str().map(str::to_owned),
                });
            }
            Some("resource_link") => content.push(McpContent::Resource {
                uri: text("uri"),
                text: None,
            }),
            Some(other) => content.push(McpContent::Text {
                text: format!("[{other} content left out]"),
            }),
            None => {}
        }
    }
    McpCallResult {
        content,
        structured: v.get("structuredContent").filter(|s| !s.is_null()).cloned(),
        is_error: v["isError"].as_bool().unwrap_or(false),
    }
}

/// The contents of `resources/read` as text: text parts joined, binary parts described.
pub(crate) fn resource_text(v: &Value) -> String {
    v["contents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            if let Some(text) = c["text"].as_str() {
                text.to_owned()
            } else {
                let blob = c["blob"].as_str().unwrap_or_default();
                format!(
                    "[binary resource {} ({}), {} bytes]",
                    c["uri"].as_str().unwrap_or_default(),
                    c["mimeType"].as_str().unwrap_or("application/octet-stream"),
                    blob.len() / 4 * 3
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[async_trait]
impl McpClient for RmcpClient {
    fn server(&self) -> &str {
        &self.name
    }

    fn state(&self) -> McpServerState {
        if self.closed.load(Ordering::SeqCst) || self.peer.is_transport_closed() {
            McpServerState::Failed
        } else {
            McpServerState::Ready
        }
    }

    async fn list_tools(&self) -> Result<Vec<McpTool>, McpError> {
        if !self.tools_stale.swap(false, Ordering::SeqCst)
            && let Some(tools) = self
                .tools
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        {
            return Ok(tools);
        }
        let list = self.timed(self.peer.list_all_tools()).await?;
        let tools: Vec<McpTool> = list
            .iter()
            .filter_map(|t| tool_from_json(&self.name, &self.json(t).ok()?))
            .collect();
        *self.tools.lock().unwrap_or_else(PoisonError::into_inner) = Some(tools.clone());
        Ok(tools)
    }

    async fn call_tool(
        &self,
        tool: &str,
        arguments: Value,
        cancel: CancellationToken,
    ) -> Result<McpCallResult, McpError> {
        let params: CallToolRequestParams = serde_json::from_value(json!({
            "name": tool,
            "arguments": if arguments.is_object() { arguments } else { json!({}) },
        }))
        .map_err(|e| McpError::Protocol {
            server: self.name.clone(),
            message: e.to_string(),
        })?;
        // Dropping the request future sends `notifications/cancelled` to the server.
        let call = self.timed(self.peer.call_tool(params));
        let result = tokio::select! {
            r = call => r?,
            () = cancel.cancelled() => return Err(McpError::Cancelled),
        };
        Ok(result_from_json(&self.json(&result)?))
    }

    async fn list_resources(&self) -> Result<Vec<McpResource>, McpError> {
        let list = self.timed(self.peer.list_all_resources()).await?;
        Ok(list
            .iter()
            .filter_map(|r| {
                let v = self.json(r).ok()?;
                Some(McpResource {
                    server: self.name.clone(),
                    uri: v["uri"].as_str()?.to_owned(),
                    name: v["name"].as_str().unwrap_or_default().to_owned(),
                    description: v["description"].as_str().map(str::to_owned),
                    mime_type: v["mimeType"].as_str().map(str::to_owned),
                })
            })
            .collect())
    }

    async fn read_resource(&self, uri: &str) -> Result<String, McpError> {
        let params: ReadResourceRequestParams = serde_json::from_value(json!({"uri": uri}))
            .map_err(|e| McpError::Protocol {
                server: self.name.clone(),
                message: e.to_string(),
            })?;
        let result = self.timed(self.peer.read_resource(params)).await?;
        Ok(resource_text(&self.json(&result)?))
    }

    async fn list_prompts(&self) -> Result<Vec<McpPrompt>, McpError> {
        let list = self.timed(self.peer.list_all_prompts()).await?;
        Ok(list
            .iter()
            .filter_map(|p| {
                let v = self.json(p).ok()?;
                Some(McpPrompt {
                    server: self.name.clone(),
                    name: v["name"].as_str()?.to_owned(),
                    description: v["description"].as_str().map(str::to_owned),
                    arguments: v["arguments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|a| {
                            Some(McpPromptArgument {
                                name: a["name"].as_str()?.to_owned(),
                                description: a["description"].as_str().map(str::to_owned),
                                required: a["required"].as_bool().unwrap_or(false),
                            })
                        })
                        .collect(),
                })
            })
            .collect())
    }

    async fn get_prompt(
        &self,
        name: &str,
        arguments: serde_json::Map<String, Value>,
    ) -> Result<String, McpError> {
        let arguments: serde_json::Map<String, Value> = arguments
            .into_iter()
            .map(|(k, v)| {
                let v = match v {
                    Value::String(s) => Value::String(s),
                    other => Value::String(other.to_string()),
                };
                (k, v)
            })
            .collect();
        let params: GetPromptRequestParams =
            serde_json::from_value(json!({"name": name, "arguments": arguments})).map_err(|e| {
                McpError::Protocol {
                    server: self.name.clone(),
                    message: e.to_string(),
                }
            })?;
        let result = self.timed(self.peer.get_prompt(params)).await?;
        let v = self.json(&result)?;
        Ok(v["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| content_text(&m["content"]))
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    async fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(mut service) = self.service.lock().await.take() {
            let _ = service.close_with_timeout(Duration::from_secs(2)).await;
        }
        for task in &self.tasks {
            task.abort();
        }
        if let Some(p) = &self.process {
            p.kill().await;
        }
    }
}

impl Drop for RmcpClient {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly
mod tests {
    use super::*;

    #[test]
    fn results_convert_every_part() {
        let r = result_from_json(&json!({
            "content": [
                {"type": "text", "text": "hi"},
                {"type": "image", "data": "aGk=", "mimeType": "image/png"},
                {"type": "resource", "resource": {"uri": "file:///a", "text": "body"}},
                {"type": "resource_link", "uri": "file:///b", "name": "b"},
                {"type": "audio", "data": "x", "mimeType": "audio/wav"}
            ],
            "structuredContent": {"n": 1},
            "isError": true
        }));
        assert_eq!(r.content.len(), 5);
        assert_eq!(
            r.content[1],
            McpContent::Image {
                mime_type: "image/png".into(),
                data: "aGk=".into()
            }
        );
        assert_eq!(
            r.content[3],
            McpContent::Resource {
                uri: "file:///b".into(),
                text: None
            }
        );
        assert_eq!(
            r.content[4],
            McpContent::Text {
                text: "[audio content left out]".into()
            }
        );
        assert_eq!(r.structured, Some(json!({"n": 1})));
        assert!(r.is_error);
        let empty = result_from_json(&json!({}));
        assert!(empty.content.is_empty() && !empty.is_error && empty.structured.is_none());
    }

    #[test]
    fn tools_and_resources_convert() {
        let t = tool_from_json(
            "gh",
            &json!({
                "name": "get_me", "description": "who am I", "title": "Me",
                "inputSchema": {"type": "object", "properties": {}},
                "annotations": {"readOnlyHint": true, "openWorldHint": true}
            }),
        )
        .unwrap();
        assert_eq!(t.annotations.title.as_deref(), Some("Me"));
        assert!(t.annotations.read_only && t.annotations.open_world && !t.annotations.destructive);
        assert!(tool_from_json("gh", &json!({"description": "no name"})).is_none());
        let text = resource_text(&json!({"contents": [
            {"uri": "a", "text": "one"},
            {"uri": "b", "blob": "AAAA", "mimeType": "image/png"}
        ]}));
        assert_eq!(text, "one\n[binary resource b (image/png), 3 bytes]");
    }

    #[test]
    fn uris_and_info() {
        assert_eq!(file_uri(Path::new("/a b/c#d")), "file:///a%20b/c%23d");
        assert_eq!(file_uri(Path::new("C:\\x")), "file:///C:/x");
        let info = serde_json::to_value(client_info(Offers {
            sampling: true,
            elicitation: false,
        }))
        .unwrap();
        assert_eq!(info["clientInfo"]["name"], "manthan");
        assert!(info["capabilities"].get("sampling").is_some());
        assert!(info["capabilities"].get("elicitation").is_none());
        assert_eq!(
            content_text(&json!([{"type": "text", "text": "a"}, {"type": "image"}])),
            "a\n[image content]"
        );
    }
}
