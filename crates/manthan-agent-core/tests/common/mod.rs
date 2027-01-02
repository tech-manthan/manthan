//! Helpers shared by the loop tests: scripted responses, test tools, event collection.

#![allow(dead_code, clippy::missing_panics_doc, clippy::unnecessary_wraps)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use manthan_agent_core::{AgentConfig, AgentDeps, ThreadOptions};
use manthan_agent_protocol::{
    Event, EventEnvelope, ModelRef, PermissionMode, PermissionTarget, ToolCallId, ToolKind,
    ToolOutput, TurnStatus, UnixMillis, Usage, UserContent, UserInput,
};
use manthan_permissions::{ApprovalUi, PermissionEngine};
use manthan_protocol::time::FakeClock;
use manthan_providers::testing::{ScriptedProvider, ScriptedResponse};
use manthan_providers::{
    ChatRequest, ContentBlock, ModelCapabilities, ModelInfo, ModelProvider, ProviderError,
    ProviderEvent, ProviderStream, StopReason, TokenCount,
};
use manthan_store::ManthanHome;
use manthan_store::testing::{MemoryStore, StaticMemoryLoader};
use manthan_tools::{Tool, ToolContext, ToolError};

pub fn model() -> ModelRef {
    ModelRef {
        provider: "fake".to_owned(),
        model: "fake-model".to_owned(),
    }
}

/// The project folder the tests pretend to work in. It need not exist, but it must be
/// absolute, and `/work/demo` is not absolute on Windows.
pub fn work_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\work\demo")
    } else {
        PathBuf::from("/work/demo")
    }
}

/// `path` resolved (links, short names), without the `\\?\` prefix Windows gives resolved
/// paths, which git on Windows does not take in every command (the checkpoint tests keep
/// their shadow repository under such a folder).
pub fn canonical(path: &Path) -> PathBuf {
    let real = std::fs::canonicalize(path).unwrap();
    match real.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if cfg!(windows) && rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => real,
    }
}

pub fn options() -> ThreadOptions {
    ThreadOptions {
        cwd: work_dir(),
        project_root: work_dir(),
        model: model(),
        mode: PermissionMode::Default,
    }
}

pub fn input(text: &str) -> UserInput {
    UserInput {
        content: vec![UserContent::Text {
            text: text.to_owned(),
        }],
    }
}

pub fn usage() -> Usage {
    Usage {
        input_tokens: 10,
        output_tokens: 5,
        ..Usage::default()
    }
}

/// A response with this text.
pub fn text(t: &str) -> ScriptedResponse {
    Ok(vec![
        Ok(ProviderEvent::TextDelta { text: t.to_owned() }),
        Ok(ProviderEvent::Usage { usage: usage() }),
        Ok(ProviderEvent::Stop {
            reason: StopReason::EndTurn,
        }),
    ])
}

/// A response calling these tools: `(call id, tool, input)`.
pub fn calls(list: &[(&str, &str, serde_json::Value)]) -> ScriptedResponse {
    let mut events = Vec::new();
    for (n, (id, name, input)) in list.iter().enumerate() {
        let index = u32::try_from(n).unwrap();
        events.push(Ok(ProviderEvent::ToolCallStart {
            index,
            id: ToolCallId((*id).to_owned()),
            name: (*name).to_owned(),
        }));
        let json = input.to_string();
        let (a, b) = json.split_at(json.len() / 2);
        for part in [a, b] {
            events.push(Ok(ProviderEvent::ToolCallDelta {
                index,
                json: part.to_owned(),
            }));
        }
        events.push(Ok(ProviderEvent::ToolCallEnd { index }));
    }
    events.push(Ok(ProviderEvent::Usage { usage: usage() }));
    events.push(Ok(ProviderEvent::Stop {
        reason: StopReason::ToolUse,
    }));
    Ok(events)
}

pub fn test_config() -> AgentConfig {
    let mut config = AgentConfig::default();
    config.agent.retry_backoff_ms = 0;
    config.agent.cancel_grace_ms = 200;
    config
}

/// Deps over fakes; returns the store too.
pub fn deps(
    provider: Arc<dyn ModelProvider>,
    tools: Vec<Arc<dyn Tool>>,
    permissions: Arc<dyn PermissionEngine>,
    approvals: Arc<dyn ApprovalUi>,
    config: AgentConfig,
) -> (AgentDeps, Arc<MemoryStore>) {
    let store = Arc::new(MemoryStore::new());
    let deps = AgentDeps {
        providers: BTreeMap::from([("fake".to_owned(), provider)]),
        tools,
        permissions,
        approvals,
        sessions: store.clone(),
        transcripts: store.clone(),
        memory: Arc::new(StaticMemoryLoader::default()),
        clock: Arc::new(FakeClock::new(UnixMillis(1_000))),
        home: ManthanHome::new("/home/test/.manthan"),
        config: Arc::new(config),
    };
    (deps, store)
}

/// Reads events until the turn ends (or 10 s pass).
pub async fn until_done(events: &mut BoxStream<'static, EventEnvelope>) -> Vec<EventEnvelope> {
    until(events, |e| matches!(e, Event::TurnCompleted { .. })).await
}

/// Reads events until one matches `stop` (included).
pub async fn until(
    events: &mut BoxStream<'static, EventEnvelope>,
    stop: impl Fn(&Event) -> bool,
) -> Vec<EventEnvelope> {
    let mut out = Vec::new();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(10), events.next())
            .await
            .expect("timed out waiting for events")
            .expect("event stream ended");
        let done = stop(&next.event);
        out.push(next);
        if done {
            return out;
        }
    }
}

pub fn status(events: &[EventEnvelope]) -> TurnStatus {
    events
        .iter()
        .find_map(|e| match &e.event {
            Event::TurnCompleted { status, .. } => Some(*status),
            _ => None,
        })
        .expect("no turn_completed")
}

/// The text of every block of a request's messages, for asserting on what the model saw.
pub fn seen(request: &ChatRequest) -> String {
    let mut out = String::new();
    for m in &request.messages {
        for b in &m.content {
            match b {
                ContentBlock::Text { text } => out.push_str(text),
                ContentBlock::ToolResult { content, .. } => out.push_str(content),
                ContentBlock::ToolUse { name, input, .. } => {
                    out.push_str(name);
                    out.push_str(&input.to_string());
                }
                _ => {}
            }
            out.push('\n');
        }
    }
    out
}

/// A tool that logs when each call starts and ends and sleeps in between; it stops early when
/// cancelled (`ToolError::Cancelled`), and sends one progress line.
pub struct SlowTool {
    pub name: String,
    pub kind: ToolKind,
    pub sleep: Duration,
    pub log: Arc<Mutex<Vec<String>>>,
}

impl SlowTool {
    pub fn new(name: &str, kind: ToolKind, sleep_ms: u64, log: &Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            name: name.to_owned(),
            kind,
            sleep: Duration::from_millis(sleep_ms),
            log: Arc::clone(log),
        }
    }
}

pub fn log_of(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    log.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

#[async_trait]
impl Tool for SlowTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &'static str {
        "test tool"
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }

    fn kind(&self) -> ToolKind {
        self.kind
    }

    fn permission_target(
        &self,
        _input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let tag = input["tag"].as_str().unwrap_or("").to_owned();
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("start {tag}"));
        if let Some(progress) = &ctx.progress {
            let _ = progress.send(format!("working on {tag}\n"));
        }
        tokio::select! {
            () = tokio::time::sleep(self.sleep) => {}
            () = ctx.cancel.cancelled() => {
                self.log.lock().unwrap_or_else(PoisonError::into_inner).push(format!("cancel {tag}"));
                return Err(ToolError::Cancelled);
            }
        }
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(format!("end {tag}"));
        Ok(ToolOutput {
            content: format!("done {tag}"),
            is_error: false,
            truncation: None,
            images: Vec::new(),
        })
    }
}

/// A provider whose responses are scripted per call, where a response may stop part-way
/// and wait forever (to interrupt mid-stream). Counts tokens as chars / 4.
pub struct HangingProvider {
    pub script: Mutex<std::collections::VecDeque<(Vec<ProviderEvent>, bool)>>,
    pub requests: Mutex<Vec<ChatRequest>>,
}

impl HangingProvider {
    /// Each entry: events, then hang (`true`) or end.
    pub fn new(script: Vec<(Vec<ProviderEvent>, bool)>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            requests: Mutex::default(),
        }
    }
}

#[async_trait]
impl ModelProvider for HangingProvider {
    fn name(&self) -> &'static str {
        "fake"
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn capabilities(&self, _model: &str) -> Result<ModelCapabilities, ProviderError> {
        Ok(ScriptedProvider::default_capabilities())
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        let (events, hang) = self
            .script
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
            .ok_or_else(|| ProviderError::Unavailable("script exhausted".to_owned()))?;
        let head = futures::stream::iter(events.into_iter().map(Ok));
        if hang {
            Ok(Box::pin(head.chain(futures::stream::pending())))
        } else {
            Ok(Box::pin(head))
        }
    }

    async fn count_tokens(&self, request: &ChatRequest) -> Result<TokenCount, ProviderError> {
        let chars = serde_json::to_string(request).map_or(0, |s| s.len());
        Ok(TokenCount {
            tokens: (chars / 4) as u64,
            exact: true,
        })
    }
}
