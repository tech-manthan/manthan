//! Test helpers: an ACP client over an in-process pipe (real line framing), and the adapter over
//! the real agent core with a scripted model, in-memory stores, the real `write` tool and a
//! fake `probe` tool.

#![allow(dead_code, clippy::missing_panics_doc, clippy::unnecessary_wraps)]

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use manthan_acp::wire::names;
use manthan_acp::{AcpDeps, AcpServer, Engine, EngineRequest, Engines, SlashCommand};
use manthan_agent_core::{AgentConfig, AgentDeps, CoreAgent};
use manthan_agent_protocol::{ModelRef, PermissionMode, ToolCallId, ToolKind, UnixMillis, Usage};
use manthan_app_server::ClientApprovals;
use manthan_app_server::jsonrpc::{ErrorObject, Message, RequestId};
use manthan_app_server::transport::{Connection, LineConnection};
use manthan_permissions::testing::StaticPermissionEngine;
use manthan_permissions::{AskPrompt, PermissionDecision};
use manthan_protocol::time::FakeClock;
use manthan_providers::testing::{ScriptedProvider, ScriptedResponse};
use manthan_providers::{ProviderEvent, StopReason};
use manthan_store::ManthanHome;
use manthan_store::testing::{MemoryStore, StaticMemoryLoader};
use manthan_tools::testing::FakeTool;
use serde_json::{Value, json};

pub const WAIT: Duration = Duration::from_secs(10);

pub fn model() -> ModelRef {
    ModelRef {
        provider: "fake".to_owned(),
        model: "fake-model".to_owned(),
    }
}

pub fn other_model() -> ModelRef {
    ModelRef {
        provider: "fake".to_owned(),
        model: "other-model".to_owned(),
    }
}

fn usage() -> Usage {
    Usage {
        input_tokens: 10,
        output_tokens: 5,
        ..Usage::default()
    }
}

/// A model answer with this text, streamed in words.
pub fn text(t: &str) -> ScriptedResponse {
    let mut events: Vec<_> = t
        .split_inclusive(' ')
        .map(|w| Ok(ProviderEvent::TextDelta { text: w.to_owned() }))
        .collect();
    events.push(Ok(ProviderEvent::Usage { usage: usage() }));
    events.push(Ok(ProviderEvent::Stop {
        reason: StopReason::EndTurn,
    }));
    Ok(events)
}

/// A model answer that thinks first, then says `t`.
pub fn thinking_then(thought: &str, t: &str) -> ScriptedResponse {
    Ok(vec![
        Ok(ProviderEvent::ReasoningDelta {
            text: thought.to_owned(),
        }),
        Ok(ProviderEvent::TextDelta { text: t.to_owned() }),
        Ok(ProviderEvent::Usage { usage: usage() }),
        Ok(ProviderEvent::Stop {
            reason: StopReason::EndTurn,
        }),
    ])
}

/// A model answer calling `tool` once.
pub fn call(id: &str, tool: &str, input: &Value) -> ScriptedResponse {
    Ok(vec![
        Ok(ProviderEvent::ToolCallStart {
            index: 0,
            id: ToolCallId(id.to_owned()),
            name: tool.to_owned(),
        }),
        Ok(ProviderEvent::ToolCallDelta {
            index: 0,
            json: input.to_string(),
        }),
        Ok(ProviderEvent::ToolCallEnd { index: 0 }),
        Ok(ProviderEvent::Usage { usage: usage() }),
        Ok(ProviderEvent::Stop {
            reason: StopReason::ToolUse,
        }),
    ])
}

/// A permission engine that asks before every call of each of `tools`.
pub fn asking(tools: &[&str]) -> StaticPermissionEngine {
    tools
        .iter()
        .fold(StaticPermissionEngine::allow_all(), |e, tool| {
            e.with(
                tool,
                PermissionDecision::Ask(AskPrompt {
                    reason: "tests ask".to_owned(),
                    suggested_rules: vec![format!("{tool}(*)")],
                }),
            )
        })
}

/// Hands out the same agent for every session and records what was asked.
pub struct FakeEngines {
    pub agent: Arc<CoreAgent>,
    pub requests: Mutex<Vec<EngineRequest>>,
    pub commands: Vec<SlashCommand>,
    pub warnings: Vec<String>,
}

#[async_trait]
impl Engines for FakeEngines {
    async fn engine(&self, request: EngineRequest) -> Result<Engine, String> {
        self.requests.lock().unwrap().push(request);
        Ok(Engine {
            agent: self.agent.clone(),
            model: Some(model()),
            models: vec![model(), other_model()],
            mode: PermissionMode::Default,
            modes: vec![
                PermissionMode::Default,
                PermissionMode::AcceptEdits,
                PermissionMode::Plan,
            ],
            commands: self.commands.clone(),
            warnings: self.warnings.clone(),
        })
    }
}

pub struct Options {
    pub script: Vec<ScriptedResponse>,
    pub permissions: StaticPermissionEngine,
    pub warnings: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            script: Vec::new(),
            permissions: StaticPermissionEngine::allow_all(),
            warnings: Vec::new(),
        }
    }
}

/// The real core over fakes, behind the adapter.
pub struct Harness {
    pub server: AcpServer,
    pub engines: Arc<FakeEngines>,
    pub provider: Arc<ScriptedProvider>,
    pub permissions: Arc<StaticPermissionEngine>,
    pub store: Arc<MemoryStore>,
    pub tool: Arc<FakeTool>,
    pub dir: tempfile::TempDir,
}

impl Harness {
    pub fn new(options: Options) -> Self {
        let provider = Arc::new(ScriptedProvider::new("fake", options.script));
        let tool = Arc::new(FakeTool::new("probe", ToolKind::Execute, "probe ran"));
        let store = Arc::new(MemoryStore::new());
        let permissions = Arc::new(options.permissions);
        let mut config = AgentConfig::default();
        config.agent.retry_backoff_ms = 0;
        config.agent.cancel_grace_ms = 200;
        let write = manthan_agent_core::builtin_tools(&config)
            .tools
            .into_iter()
            .filter(|t| t.name() == "write")
            .collect::<Vec<_>>();
        let mut tools: Vec<Arc<dyn manthan_tools::Tool>> = vec![tool.clone()];
        tools.extend(write);
        let clock = Arc::new(FakeClock::new(UnixMillis(1_798_891_200_000)));
        let deps = AgentDeps {
            providers: BTreeMap::from([(
                "fake".to_owned(),
                provider.clone() as Arc<dyn manthan_providers::ModelProvider>,
            )]),
            tools,
            permissions: permissions.clone(),
            approvals: Arc::new(ClientApprovals),
            sessions: store.clone(),
            transcripts: store.clone(),
            memory: Arc::new(StaticMemoryLoader::default()),
            clock,
            home: ManthanHome::new("/home/test/.manthan"),
            config: Arc::new(config),
        };
        let agent = Arc::new(CoreAgent::new(deps));
        let engines = Arc::new(FakeEngines {
            agent,
            requests: Mutex::new(Vec::new()),
            commands: vec![SlashCommand {
                name: "review".to_owned(),
                description: "Review the diff".to_owned(),
                hint: Some("files".to_owned()),
            }],
            warnings: options.warnings,
        });
        let server = AcpServer::new(AcpDeps {
            engines: engines.clone(),
            sessions: store.clone(),
            transcripts: store.clone(),
            agent_info: manthan_acp::wire::Implementation {
                name: "manthan".to_owned(),
                title: Some("Manthan".to_owned()),
                version: "test".to_owned(),
            },
        });
        Self {
            server,
            engines,
            provider,
            permissions,
            store,
            tool,
            dir: tempfile::tempdir().expect("temp dir"),
        }
    }

    pub fn cwd(&self) -> PathBuf {
        self.dir.path().canonicalize().expect("cwd")
    }

    /// A raw byte pipe to the adapter: what is written goes in as is; lines come back.
    pub fn connect_raw(
        &self,
    ) -> (
        tokio::io::WriteHalf<tokio::io::DuplexStream>,
        tokio::io::Lines<tokio::io::BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>>,
    ) {
        use tokio::io::AsyncBufReadExt as _;
        let (client_io, server_io) = tokio::io::duplex(1 << 20);
        let (sr, sw) = tokio::io::split(server_io);
        let (cr, cw) = tokio::io::split(client_io);
        let server = self.server.clone();
        tokio::spawn(async move { server.serve(LineConnection::new(sr, sw)).await });
        (cw, tokio::io::BufReader::new(cr).lines())
    }

    /// A client connected through an in-process pipe (not initialized yet).
    pub fn connect(&self) -> Client {
        let (client_io, server_io) = tokio::io::duplex(1 << 20);
        let (sr, sw) = tokio::io::split(server_io);
        let (cr, cw) = tokio::io::split(client_io);
        let server = self.server.clone();
        let task = tokio::spawn(async move { server.serve(LineConnection::new(sr, sw)).await });
        Client {
            conn: LineConnection::new(cr, cw),
            buffer: VecDeque::new(),
            next_id: 0,
            task: Some(task),
        }
    }
}

/// A test client: sends requests, waits for answers, keeps everything else in order.
pub struct Client {
    pub conn: LineConnection,
    buffer: VecDeque<Message>,
    next_id: i64,
    pub task: Option<tokio::task::JoinHandle<()>>,
}

impl Client {
    async fn recv(&mut self) -> Message {
        tokio::time::timeout(WAIT, self.conn.recv())
            .await
            .expect("timed out waiting for the agent")
            .expect("connection closed")
    }

    pub async fn send(&mut self, message: Message) {
        self.conn.send(&message).await.expect("send");
    }

    pub async fn request(&mut self, method: &str, params: Value) -> RequestId {
        self.next_id += 1;
        let id = RequestId::Number(self.next_id);
        self.send(Message::request(id.clone(), method, params))
            .await;
        id
    }

    pub async fn notify(&mut self, method: &str, params: Value) {
        self.send(Message::notification(method, params)).await;
    }

    /// The answer to `id`; everything before it stays buffered.
    pub async fn answer(&mut self, id: &RequestId) -> Result<Value, ErrorObject> {
        if let Some(pos) = self.buffer.iter().position(|m| answers(m, id)) {
            return into_result(self.buffer.remove(pos).unwrap());
        }
        loop {
            let m = self.recv().await;
            if answers(&m, id) {
                return into_result(m);
            }
            self.buffer.push_back(m);
        }
    }

    /// The answer to `id` and the updates that arrived before it (taken from the buffer).
    pub async fn answer_with_updates(
        &mut self,
        id: &RequestId,
    ) -> (Result<Value, ErrorObject>, Vec<Value>) {
        let mut updates = Vec::new();
        loop {
            let m = match self.buffer.pop_front() {
                Some(m) => m,
                None => self.recv().await,
            };
            if answers(&m, id) {
                return (into_result(m), updates);
            }
            match m {
                Message::Notification { method, params, .. } if method == names::SESSION_UPDATE => {
                    updates.push(params.unwrap_or_default()["update"].clone());
                }
                _ => {}
            }
        }
    }

    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, ErrorObject> {
        let id = self.request(method, params).await;
        self.answer(&id).await
    }

    pub async fn initialize(&mut self) -> Value {
        self.initialize_with(json!({})).await
    }

    pub async fn initialize_with(&mut self, capabilities: Value) -> Value {
        self.call(
            names::INITIALIZE,
            json!({
                "protocolVersion": 1,
                "clientCapabilities": capabilities,
                "clientInfo": {"name": "test-client", "version": "1"}
            }),
        )
        .await
        .expect("initialize")
    }

    pub async fn new_session(&mut self, cwd: &std::path::Path) -> (String, Value) {
        let result = self
            .call(names::SESSION_NEW, json!({"cwd": cwd, "mcpServers": []}))
            .await
            .expect("session/new");
        let id = result["sessionId"].as_str().expect("sessionId").to_owned();
        (id, result)
    }

    /// The next message that is not an answer to one of our requests.
    pub async fn next_event(&mut self) -> Message {
        if let Some(pos) = self
            .buffer
            .iter()
            .position(|m| matches!(m, Message::Notification { .. } | Message::Request { .. }))
        {
            return self.buffer.remove(pos).unwrap();
        }
        loop {
            let m = self.recv().await;
            if matches!(m, Message::Notification { .. } | Message::Request { .. }) {
                return m;
            }
            self.buffer.push_back(m);
        }
    }

    /// Updates (their `update` objects) until one matches `pred`, which is returned last.
    pub async fn updates_until(&mut self, pred: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            if let Message::Notification { method, params, .. } = self.next_event().await
                && method == names::SESSION_UPDATE
            {
                let update = params.unwrap_or_default()["update"].clone();
                let done = pred(&update);
                seen.push(update);
                if done {
                    return seen;
                }
            }
        }
    }

    /// The next permission request from the agent: its id and params.
    pub async fn permission_request(&mut self) -> (RequestId, Value, Vec<Value>) {
        let mut updates = Vec::new();
        loop {
            match self.next_event().await {
                Message::Request {
                    id, method, params, ..
                } if method == names::SESSION_REQUEST_PERMISSION => {
                    return (id, params.unwrap_or_default(), updates);
                }
                Message::Notification { method, params, .. } if method == names::SESSION_UPDATE => {
                    updates.push(params.unwrap_or_default()["update"].clone());
                }
                _ => {}
            }
        }
    }

    pub async fn choose(&mut self, id: RequestId, option: &str) {
        self.send(Message::response(
            id,
            json!({"outcome": {"outcome": "selected", "optionId": option}}),
        ))
        .await;
    }

    /// Everything the agent sends, drained until it has been quiet for `quiet`.
    pub async fn drain(&mut self, quiet: Duration) -> Vec<Message> {
        let mut out: Vec<Message> = self.buffer.drain(..).collect();
        while let Ok(Ok(m)) = tokio::time::timeout(quiet, self.conn.recv()).await {
            out.push(m);
        }
        out
    }
}

fn answers(m: &Message, id: &RequestId) -> bool {
    match m {
        Message::Response { id: got, .. } | Message::Error { id: Some(got), .. } => got == id,
        _ => false,
    }
}

fn into_result(m: Message) -> Result<Value, ErrorObject> {
    match m {
        Message::Response { result, .. } => Ok(result),
        Message::Error { error, .. } => Err(error),
        other => panic!("not an answer: {other:?}"),
    }
}

/// The `sessionUpdate` tag of an update.
pub fn kind(update: &Value) -> &str {
    update["sessionUpdate"].as_str().unwrap_or_default()
}
