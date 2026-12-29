//! A scripted MCP server on rmcp, and the recorded GitHub server, for tests: run in-process
//! over a pipe ([`connect_in_process`]) or as the `manthan-mcp-fake` program on stdio.
#![allow(deprecated)] // sampling, roots and logging: see the client module

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CreateMessageRequestParams,
    ElicitRequestParams, GetPromptRequestParams, GetPromptResponse, GetPromptResult,
    ListPromptsResult, ListResourcesResult, ListToolsResult, PaginatedRequestParams,
    ProgressNotificationParam, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt as _};
use serde_json::{Value, json};

use crate::client::{ClientOptions, Offers, RmcpClient};
use crate::{ClientHandlers, McpError};

/// The recording of GitHub's MCP server the tests replay.
pub const GITHUB_RECORDING: &str = include_str!("../../tests/fixtures/github-mcp.json");

/// A 1×1 PNG, base64.
pub const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// Which server to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeKind {
    /// Tools that exercise every client feature (see [`FakeServer`]).
    Scripted,
    /// The recorded GitHub server.
    GitHub,
}

/// What the scripted server saw.
#[derive(Debug, Default)]
pub struct FakeServerLog {
    /// A `slow` call was cancelled by the client.
    pub cancelled: AtomicBool,
    /// Tool calls answered.
    pub calls: AtomicU32,
}

/// The scripted server. Tools: `echo {text}`, `add {a, b}` (structured result), `image`,
/// `slow {ms}` (notes a cancellation), `progress` (two progress notifications), `ask`
/// (elicitation), `sample` (sampling), `roots`, `change` (adds the tool `extra` and sends
/// list-changed), `fail` (an error result), `big {bytes}`. Resource `note://readme`; prompt
/// `review {file}`.
#[derive(Debug, Clone)]
pub struct FakeServer {
    kind: FakeKind,
    extra: Arc<AtomicBool>,
    /// What it saw.
    pub log: Arc<FakeServerLog>,
}

impl FakeServer {
    /// A new server.
    #[must_use]
    pub fn new(kind: FakeKind) -> Self {
        Self {
            kind,
            extra: Arc::default(),
            log: Arc::default(),
        }
    }

    fn recording() -> Value {
        serde_json::from_str(GITHUB_RECORDING).unwrap_or(Value::Null)
    }

    fn tools(&self) -> Vec<Value> {
        if self.kind == FakeKind::GitHub {
            return Self::recording()["tools"]
                .as_array()
                .cloned()
                .unwrap_or_default();
        }
        let obj = |props: Value, required: &[&str]| json!({"type": "object", "properties": props, "required": required});
        let mut tools = vec![
            json!({"name": "echo", "description": "Echoes text back", "inputSchema": obj(json!({"text": {"type": "string"}}), &["text"]), "annotations": {"readOnlyHint": true}}),
            json!({"name": "add", "description": "Adds two numbers", "inputSchema": obj(json!({"a": {"type": "number"}, "b": {"type": "number"}}), &["a", "b"])}),
            json!({"name": "image", "description": "Returns a picture", "inputSchema": obj(json!({}), &[])}),
            json!({"name": "slow", "description": "Waits", "inputSchema": obj(json!({"ms": {"type": "number"}}), &[])}),
            json!({"name": "progress", "description": "Reports progress", "inputSchema": obj(json!({}), &[])}),
            json!({"name": "ask", "description": "Asks the user", "inputSchema": obj(json!({}), &[])}),
            json!({"name": "sample", "description": "Asks the model", "inputSchema": obj(json!({}), &[])}),
            json!({"name": "roots", "description": "Lists the roots", "inputSchema": obj(json!({}), &[])}),
            json!({"name": "change", "description": "Adds a tool", "inputSchema": obj(json!({}), &[])}),
            json!({"name": "fail", "description": "Always fails", "inputSchema": obj(json!({}), &[])}),
            json!({"name": "big", "description": "A long answer", "inputSchema": obj(json!({"bytes": {"type": "number"}}), &[])}),
        ];
        if self.extra.load(Ordering::SeqCst) {
            tools.push(json!({"name": "extra", "description": "Added later", "inputSchema": obj(json!({}), &[])}));
        }
        tools
    }

    #[allow(clippy::too_many_lines)] // one arm per scripted tool
    async fn run(
        &self,
        name: &str,
        args: &Value,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<Value, String> {
        let text = |t: String| json!({"content": [{"type": "text", "text": t}]});
        if self.kind == FakeKind::GitHub {
            let rec = Self::recording();
            let found = rec["calls"].as_array().into_iter().flatten().find(|c| {
                c["tool"] == name
                    && c["arguments"].as_object().is_some_and(|want| {
                        want.iter().all(|(k, v)| args.get(k) == Some(v))
                            && args
                                .as_object()
                                .is_none_or(|got| got.keys().all(|k| want.contains_key(k)))
                    })
            });
            return Ok(match found {
                Some(c) => c["result"].clone(),
                None => {
                    json!({"content": [{"type": "text", "text": format!("no recorded answer for {name} {args}")}], "isError": true})
                }
            });
        }
        let peer = &ctx.peer;
        Ok(match name {
            "echo" => text(args["text"].as_str().unwrap_or_default().to_owned()),
            "add" => {
                let sum = args["a"].as_f64().unwrap_or(0.0) + args["b"].as_f64().unwrap_or(0.0);
                json!({"content": [{"type": "text", "text": sum.to_string()}], "structuredContent": {"sum": sum}})
            }
            "image" => {
                json!({"content": [{"type": "text", "text": "a dot"}, {"type": "image", "data": PNG_1X1, "mimeType": "image/png"}]})
            }
            "slow" => {
                let ms = args["ms"].as_u64().unwrap_or(10_000);
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(ms)) => text("done".to_owned()),
                    () = ctx.ct.cancelled() => {
                        self.log.cancelled.store(true, Ordering::SeqCst);
                        text("cancelled".to_owned())
                    }
                }
            }
            "progress" => {
                let meta = serde_json::to_value(&ctx.meta).unwrap_or(Value::Null);
                if let Some(token) = meta.get("progressToken") {
                    for (n, message) in [(1, "half"), (2, "all")] {
                        if let Ok(p) = serde_json::from_value::<ProgressNotificationParam>(
                            json!({"progressToken": token, "progress": n, "total": 2, "message": message}),
                        ) {
                            let _ = peer.notify_progress(p).await;
                        }
                    }
                    text("progress sent".to_owned())
                } else {
                    text("no progress token".to_owned())
                }
            }
            "ask" => {
                let params: ElicitRequestParams = serde_json::from_value(json!({
                    "message": "Which colour?",
                    "requestedSchema": {"type": "object", "properties": {"colour": {"type": "string"}}, "required": ["colour"]}
                })).map_err(|e| e.to_string())?;
                let r = peer
                    .create_elicitation(params)
                    .await
                    .map_err(|e| e.to_string())?;
                text(
                    serde_json::to_value(&r)
                        .map_err(|e| e.to_string())?
                        .to_string(),
                )
            }
            "sample" => {
                let params: CreateMessageRequestParams = serde_json::from_value(json!({
                    "messages": [{"role": "user", "content": {"type": "text", "text": "Say hi"}}],
                    "systemPrompt": "Be brief",
                    "maxTokens": 50
                }))
                .map_err(|e| e.to_string())?;
                match peer.create_message(params).await {
                    Ok(r) => {
                        let v = serde_json::to_value(&r).map_err(|e| e.to_string())?;
                        text(format!(
                            "model said: {}",
                            v["content"]["text"].as_str().unwrap_or_default()
                        ))
                    }
                    Err(e) => {
                        json!({"content": [{"type": "text", "text": format!("sampling failed: {e}")}], "isError": true})
                    }
                }
            }
            "roots" => {
                let r = peer.list_roots().await.map_err(|e| e.to_string())?;
                let v = serde_json::to_value(&r).map_err(|e| e.to_string())?;
                let uris: Vec<String> = v["roots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["uri"].as_str().map(str::to_owned))
                    .collect();
                text(uris.join(" "))
            }
            "change" => {
                self.extra.store(true, Ordering::SeqCst);
                let _ = peer.notify_tool_list_changed().await;
                text("added extra".to_owned())
            }
            "extra" => text("extra ran".to_owned()),
            "fail" => json!({"content": [{"type": "text", "text": "it broke"}], "isError": true}),
            "big" => text("x".repeat(
                usize::try_from(args["bytes"].as_u64().unwrap_or(100_000)).unwrap_or(100_000),
            )),
            other => return Err(format!("no tool named {other}")),
        })
    }
}

#[allow(clippy::needless_pass_by_value)] // used as `map_err(internal)`
fn internal(e: impl ToString) -> ErrorData {
    ErrorData::internal_error(e.to_string(), None)
}

#[allow(clippy::unused_async_trait_impl)] // the SDK's trait methods return futures
impl ServerHandler for FakeServer {
    fn get_info(&self) -> ServerConfig {
        let base = ServerConfig::default();
        let Ok(mut v) = serde_json::to_value(&base) else {
            return base;
        };
        v["capabilities"] =
            json!({"tools": {"listChanged": true}, "resources": {}, "prompts": {}, "logging": {}});
        v["serverInfo"] = match self.kind {
            FakeKind::Scripted => json!({"name": "manthan-fake", "version": "1"}),
            FakeKind::GitHub => Self::recording()["serverInfo"].clone(),
        };
        serde_json::from_value(v).unwrap_or(base)
    }

    async fn list_tools(
        &self,
        _r: Option<PaginatedRequestParams>,
        _c: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        serde_json::from_value(json!({"tools": self.tools()})).map_err(internal)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let v = serde_json::to_value(&request).map_err(internal)?;
        let name = v["name"].as_str().unwrap_or_default().to_owned();
        let args = v.get("arguments").cloned().unwrap_or_else(|| json!({}));
        self.log.calls.fetch_add(1, Ordering::SeqCst);
        let result = self
            .run(&name, &args, &context)
            .await
            .map_err(|e| ErrorData::invalid_params(e, None))?;
        let result: CallToolResult = serde_json::from_value(result).map_err(internal)?;
        Ok(CallToolResponse::Complete(result))
    }

    async fn list_resources(
        &self,
        _r: Option<PaginatedRequestParams>,
        _c: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        serde_json::from_value(json!({"resources": [
            {"uri": "note://readme", "name": "readme", "description": "A note", "mimeType": "text/plain"},
            {"uri": "note://logo", "name": "logo", "mimeType": "image/png"}
        ]}))
        .map_err(internal)
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _c: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let v = serde_json::to_value(&request).map_err(internal)?;
        let contents = match v["uri"].as_str() {
            Some("note://readme") => {
                json!([{"uri": "note://readme", "mimeType": "text/plain", "text": "hello from a resource"}])
            }
            Some("note://logo") => {
                json!([{"uri": "note://logo", "mimeType": "image/png", "blob": PNG_1X1}])
            }
            other => {
                return Err(ErrorData::resource_not_found(
                    format!("no resource {}", other.unwrap_or_default()),
                    None,
                ));
            }
        };
        let r: ReadResourceResult =
            serde_json::from_value(json!({"contents": contents})).map_err(internal)?;
        Ok(ReadResourceResponse::Complete(r))
    }

    async fn list_prompts(
        &self,
        _r: Option<PaginatedRequestParams>,
        _c: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        serde_json::from_value(json!({"prompts": [
            {"name": "review", "description": "Review a file", "arguments": [{"name": "file", "description": "The file", "required": true}, {"name": "focus", "required": false}]}
        ]}))
        .map_err(internal)
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _c: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        let v = serde_json::to_value(&request).map_err(internal)?;
        if v["name"] != "review" {
            return Err(ErrorData::invalid_params("no such prompt", None));
        }
        let file = v["arguments"]["file"]
            .as_str()
            .ok_or_else(|| ErrorData::invalid_params("file is required", None))?;
        let focus = v["arguments"]["focus"]
            .as_str()
            .map(|f| format!(" Focus on {f}."))
            .unwrap_or_default();
        let r: GetPromptResult = serde_json::from_value(json!({
            "description": "Review a file",
            "messages": [{"role": "user", "content": {"type": "text", "text": format!("Review the file {file}.{focus}")}}]
        }))
        .map_err(internal)?;
        Ok(GetPromptResponse::Complete(r))
    }
}

/// Runs `server` in-process and connects a real client to it over a pipe.
pub async fn connect_in_process(
    server: FakeServer,
    name: &str,
    handlers: Arc<dyn ClientHandlers>,
    offers: Offers,
) -> Result<RmcpClient, McpError> {
    let (client_end, server_end) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        if let Ok(running) = server.serve(server_end).await {
            let _ = running.waiting().await;
        }
    });
    RmcpClient::start(
        ClientOptions {
            server: name.to_owned(),
            handlers,
            offers,
            startup_timeout: Duration::from_secs(10),
            request_timeout: Duration::from_secs(10),
        },
        client_end,
        None,
        Vec::new(),
    )
    .await
    .map_err(|(e, _)| e)
}

/// Serves `kind` on stdin and stdout (the `manthan-mcp-fake` program).
pub async fn serve_stdio(kind: FakeKind) -> Result<(), String> {
    let running = FakeServer::new(kind)
        .serve((tokio::io::stdin(), tokio::io::stdout()))
        .await
        .map_err(|e| e.to_string())?;
    running.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}
