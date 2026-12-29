//! Test helpers: a JSON-RPC client over an in-memory connection, and an app-server over the
//! real agent core with a scripted model, in-memory stores and a fake tool.

#![allow(dead_code, clippy::missing_panics_doc, clippy::unnecessary_wraps)]

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use manthan_agent_core::{AgentConfig, AgentDeps, CoreAgent};
use manthan_agent_protocol::{
    Event, EventEnvelope, ModelRef, PermissionMode, ToolCallId, ToolKind, UnixMillis, Usage,
};
use manthan_app_server::jsonrpc::{ErrorObject, Message, RequestId};
use manthan_app_server::methods::{PeerInfo, names};
use manthan_app_server::testing::{MemoryConnection, bounded_pair, pair};
use manthan_app_server::{
    AppServer, AppServerDeps, ClientApprovals, Connection, Limits, ThreadDefaults,
};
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

/// A permission engine that asks before every call of `tool`.
pub fn asking(tool: &str) -> StaticPermissionEngine {
    StaticPermissionEngine::allow_all().with(
        tool,
        PermissionDecision::Ask(AskPrompt {
            reason: "tests ask".to_owned(),
            suggested_rules: vec![],
        }),
    )
}

/// The real core over fakes, behind an app-server.
pub struct Harness {
    pub server: AppServer,
    pub agent: Arc<CoreAgent>,
    pub provider: Arc<ScriptedProvider>,
    pub store: Arc<MemoryStore>,
    pub tool: Arc<FakeTool>,
    pub dir: tempfile::TempDir,
}

pub struct Options {
    pub script: Vec<ScriptedResponse>,
    pub permissions: StaticPermissionEngine,
    pub limits: Limits,
    pub default_model: Option<ModelRef>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            script: Vec::new(),
            permissions: StaticPermissionEngine::allow_all(),
            limits: Limits::default(),
            default_model: Some(model()),
        }
    }
}

impl Harness {
    pub fn new(options: Options) -> Self {
        let provider = Arc::new(ScriptedProvider::new("fake", options.script));
        let tool = Arc::new(FakeTool::new("probe", ToolKind::Execute, "probe ran"));
        let store = Arc::new(MemoryStore::new());
        let mut config = AgentConfig::default();
        config.agent.retry_backoff_ms = 0;
        config.agent.cancel_grace_ms = 200;
        let clock = Arc::new(FakeClock::new(UnixMillis(1_000)));
        let deps = AgentDeps {
            providers: BTreeMap::from([(
                "fake".to_owned(),
                provider.clone() as Arc<dyn manthan_providers::ModelProvider>,
            )]),
            tools: vec![tool.clone()],
            permissions: Arc::new(options.permissions),
            approvals: Arc::new(ClientApprovals),
            sessions: store.clone(),
            transcripts: store.clone(),
            memory: Arc::new(StaticMemoryLoader::default()),
            clock: clock.clone(),
            home: ManthanHome::new("/home/test/.manthan"),
            config: Arc::new(config),
        };
        let agent = Arc::new(CoreAgent::new(deps));
        let server = AppServer::new(AppServerDeps {
            agent: agent.clone(),
            sessions: store.clone(),
            transcripts: store.clone(),
            clock,
            defaults: ThreadDefaults {
                model: options.default_model,
                mode: PermissionMode::Default,
            },
            home: PathBuf::from("/home/test/.manthan"),
            server_info: PeerInfo {
                name: "manthan".to_owned(),
                version: "test".to_owned(),
            },
            limits: options.limits,
        });
        Self {
            server,
            agent,
            provider,
            store,
            tool,
            dir: tempfile::tempdir().expect("temp dir"),
        }
    }

    /// The core the server runs on.
    pub fn agent(&self) -> Arc<CoreAgent> {
        self.agent.clone()
    }

    pub fn cwd(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// A client connected to the server (not initialized yet).
    pub fn connect(&self) -> Client {
        let (server_end, client_end) = pair();
        let server = self.server.clone();
        let task = tokio::spawn(async move { server.serve_connection(server_end).await });
        Client::new(client_end, task)
    }

    /// A client whose end holds at most `capacity` unread messages.
    pub fn connect_slow(&self, capacity: usize) -> Client {
        let (server_end, client_end) = bounded_pair(capacity);
        let server = self.server.clone();
        let task = tokio::spawn(async move { server.serve_connection(server_end).await });
        Client::new(client_end, task)
    }
}

/// A test client: sends requests, waits for answers and keeps everything else in order.
pub struct Client {
    pub conn: MemoryConnection,
    buffer: VecDeque<Message>,
    next_id: i64,
    pub task: tokio::task::JoinHandle<()>,
}

impl Client {
    pub fn new(conn: MemoryConnection, task: tokio::task::JoinHandle<()>) -> Self {
        Self {
            conn,
            buffer: VecDeque::new(),
            next_id: 0,
            task,
        }
    }

    pub async fn send(&mut self, message: Message) {
        self.conn.send(&message).await.expect("send");
    }

    pub async fn notify(&mut self, method: &str, params: Value) {
        self.send(Message::notification(method, params)).await;
    }

    pub async fn request(&mut self, method: &str, params: Value) -> RequestId {
        self.next_id += 1;
        let id = RequestId::Number(self.next_id);
        self.send(Message::request(id.clone(), method, params))
            .await;
        id
    }

    async fn read(&mut self) -> Option<Message> {
        tokio::time::timeout(WAIT, self.conn.recv())
            .await
            .expect("timed out waiting for the server")
            .ok()
    }

    /// The next message; `None` when the server closed the connection.
    pub async fn next(&mut self) -> Option<Message> {
        if let Some(m) = self.buffer.pop_front() {
            return Some(m);
        }
        self.read().await
    }

    /// The answer to `id`; other messages stay queued in order.
    pub async fn answer(&mut self, id: &RequestId) -> Result<Value, ErrorObject> {
        if let Some(pos) = self.buffer.iter().position(|m| answers(m, id)) {
            return into_answer(self.buffer.remove(pos).expect("buffered"));
        }
        loop {
            let m = self
                .read()
                .await
                .expect("connection closed before the answer");
            if answers(&m, id) {
                return into_answer(m);
            }
            self.buffer.push_back(m);
        }
    }

    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, ErrorObject> {
        let id = self.request(method, params).await;
        self.answer(&id).await
    }

    /// `initialize` + `initialized` with these capabilities.
    pub async fn initialize(&mut self, capabilities: Value) -> Value {
        let result = self
            .call(
                names::INITIALIZE,
                json!({
                    "client_info": {"name": "test-client", "version": "0"},
                    "protocol_version": manthan_app_server::PROTOCOL_VERSION,
                    "capabilities": capabilities,
                }),
            )
            .await
            .expect("initialize");
        self.notify(names::INITIALIZED, json!({})).await;
        result
    }

    /// Starts a thread in `cwd`; returns its id.
    pub async fn start(&mut self, cwd: &std::path::Path) -> String {
        let opened = self
            .call(names::THREAD_START, json!({"cwd": cwd}))
            .await
            .expect("thread/start");
        opened["thread"]["id"]
            .as_str()
            .expect("thread id")
            .to_owned()
    }

    /// Messages until one matches `stop` (included).
    pub async fn until(&mut self, stop: impl Fn(&Message) -> bool) -> Vec<Message> {
        let mut out = Vec::new();
        loop {
            let m = self.next().await.expect("connection closed");
            let done = stop(&m);
            out.push(m);
            if done {
                return out;
            }
        }
    }

    /// Messages until the thread's `turn_completed` event.
    pub async fn until_turn_completed(&mut self) -> Vec<Message> {
        self.until(|m| event_type(m) == Some("turn_completed"))
            .await
    }
}

fn answers(m: &Message, id: &RequestId) -> bool {
    matches!(m, Message::Response { id: i, .. } | Message::Error { id: Some(i), .. } if i == id)
}

fn into_answer(m: Message) -> Result<Value, ErrorObject> {
    match m {
        Message::Response { result, .. } => Ok(result),
        Message::Error { error, .. } => Err(error),
        other => panic!("not an answer: {other:?}"),
    }
}

/// The `type` of a `thread/event` notification's event.
pub fn event_type(m: &Message) -> Option<&str> {
    match m {
        Message::Notification {
            method,
            params: Some(p),
            ..
        } if method == names::THREAD_EVENT => p["event"]["type"].as_str(),
        _ => None,
    }
}

/// Every event envelope among `messages`.
pub fn envelopes(messages: &[Message]) -> Vec<EventEnvelope> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::Notification {
                method,
                params: Some(p),
                ..
            } if method == names::THREAD_EVENT => {
                Some(serde_json::from_value(p.clone()).expect("an event envelope"))
            }
            _ => None,
        })
        .collect()
}

/// The server requests among `messages`: `(id, method, params)`.
pub fn server_requests(messages: &[Message]) -> Vec<(RequestId, String, Value)> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::Request {
                id, method, params, ..
            } => Some((
                id.clone(),
                method.clone(),
                params.clone().unwrap_or(Value::Null),
            )),
            _ => None,
        })
        .collect()
}

pub fn is_event(e: &EventEnvelope, f: impl Fn(&Event) -> bool) -> bool {
    f(&e.event)
}
