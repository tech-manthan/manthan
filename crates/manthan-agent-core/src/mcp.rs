//! MCP servers in a thread (`docs/specs/agent-extensions.md` § MCP).
//!
//! - The servers given with [`CoreAgent::with_mcp`] connect before the thread's first turn
//!   (each state change is a `mcp_server_updated` event); one that needs sign-in is tried
//!   again before each turn, so signing in from `/mcp` takes effect on the next message.
//! - Their tools are offered as `mcp__<server>__<tool>` and run under the permission rules
//!   like any tool. With more than `mcp.deferred_tools_threshold` of them, only their names go
//!   in the prompt and the `tool_search` tool loads schemas for the rest of the session.
//! - Results: text joined, structured content as JSON, resources inlined, images saved next
//!   to spilled output (and available as image blocks through [`image_block`]); capped by
//!   `mcp.max_output_bytes` and spilled like built-in output.
//! - `elicitation/create` becomes `input_requested` (answered with `Op::ProvideInput`);
//!   `sampling/createMessage` needs `mcp.sampling` and the user's approval for each call.
//! - `@server:uri` mentions attach a resource; the `mcp_resource` tool lists and reads them;
//!   `/mcp__<server>__<prompt> args` renders a server prompt as the message.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use async_trait::async_trait;
use base64::Engine as _;
use futures::StreamExt as _;
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalDetail, ApprovalId, ApprovalPrompt, ApprovalRequest, Event,
    ImagePart, ImageSource, InputRequest, InputRequestId, InputResponse, InputSource,
    McpServerState, McpServerStatus, PermissionTarget, ToolCallId, ToolKind, ToolOutput, ToolSpec,
    TurnId, UserContent, UserInput,
};
use manthan_mcp::{
    ClientHandlers, McpCallResult, McpClient, McpConnector, McpContent, McpError, McpNotification,
    McpTool, SamplingRequest, ScopedServer, SkippedServer, scope_name, tool_name,
};
use manthan_providers::{ChatRequest, ContentBlock, Message, ProviderEvent, Role, ToolChoice};
use manthan_tools::{Tool, ToolContext, ToolError};

use crate::CoreAgent;
use crate::thread::{Inner, Shared};

/// The longest tool description sent to the model.
const MAX_DESCRIPTION: usize = 2048;
/// Names listed in the `tool_search` description at most.
const MAX_LISTED: usize = 300;
/// Matches `tool_search` returns for a query.
const MAX_MATCHES: usize = 8;
/// The tool that loads deferred MCP tools.
pub const TOOL_SEARCH: &str = "tool_search";
/// The tool that lists and reads MCP resources.
pub const RESOURCE_TOOL: &str = "mcp_resource";

/// The servers of a session and how to reach them.
pub struct McpSetup {
    /// Connects servers.
    pub connector: Arc<dyn McpConnector>,
    /// The servers to connect, in scope order.
    pub servers: Vec<ScopedServer>,
    /// Servers that do not start, shown as `disabled` with the reason.
    pub skipped: Vec<SkippedServer>,
    /// Folders servers may see besides the project root (`additionalDirectories`).
    pub roots: Vec<PathBuf>,
}

impl CoreAgent {
    /// Threads connect these MCP servers (when `[mcp] enabled` is on).
    #[must_use]
    pub fn with_mcp(self, setup: McpSetup) -> Self {
        let mut shared = Shared::clone(&self.shared);
        shared.mcp = Some(Arc::new(setup));
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// An image a server returned, as a content block for a model with vision.
#[must_use]
pub fn image_block(mime_type: &str, data: &str) -> UserContent {
    UserContent::Image {
        source: ImageSource::Base64 {
            media_type: mime_type.to_owned(),
            data: data.to_owned(),
        },
    }
}

struct Slot {
    server: ScopedServer,
    state: McpServerState,
    client: Option<Arc<dyn McpClient>>,
    tools: Vec<McpTool>,
    message: Option<String>,
}

impl Slot {
    fn status(&self) -> McpServerStatus {
        McpServerStatus {
            name: self.server.name.clone(),
            scope: scope_name(self.server.scope).to_owned(),
            state: self.state,
            tools: u32::try_from(self.tools.len()).unwrap_or(u32::MAX),
            message: self.message.clone(),
        }
    }
}

/// A tool call running on a server (progress and requests from the server are tied to it).
#[derive(Clone)]
struct Running {
    call_id: ToolCallId,
    progress: Option<tokio::sync::mpsc::UnboundedSender<String>>,
}

/// What runs alongside the thread (shared with the tool adapters).
#[derive(Default)]
struct Live {
    turn: Mutex<Option<TurnId>>,
    running: Mutex<HashMap<String, Running>>,
    stale: AtomicBool,
}

/// An agent tool name with its client and tool.
type Indexed = (String, Arc<dyn McpClient>, McpTool);

/// A thread's MCP state.
pub(crate) struct ThreadMcp {
    inner: Weak<Inner>,
    slots: tokio::sync::Mutex<Vec<Slot>>,
    started: AtomicBool,
    loaded: Mutex<BTreeSet<String>>,
    /// Agent tool name → (client, tool), for the current lists.
    index: Mutex<Vec<Indexed>>,
    live: Arc<Live>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ThreadMcp {
    pub(crate) fn new(inner: Weak<Inner>) -> Self {
        Self {
            inner,
            slots: tokio::sync::Mutex::new(Vec::new()),
            started: AtomicBool::new(false),
            loaded: Mutex::new(BTreeSet::new()),
            index: Mutex::new(Vec::new()),
            live: Arc::default(),
        }
    }

    fn handlers(&self) -> Arc<dyn ClientHandlers> {
        Arc::new(Handlers {
            inner: self.inner.clone(),
            live: Arc::clone(&self.live),
        })
    }

    fn reindex(&self, slots: &[Slot]) {
        let mut index = Vec::new();
        for slot in slots {
            let Some(client) = &slot.client else { continue };
            for tool in &slot.tools {
                index.push((
                    tool_name(&slot.server.name, &tool.name),
                    Arc::clone(client),
                    tool.clone(),
                ));
            }
        }
        *lock(&self.index) = index;
    }
}

fn enabled(inner: &Inner) -> Option<Arc<McpSetup>> {
    inner
        .shared
        .mcp
        .clone()
        .filter(|_| inner.deps().config.mcp.enabled)
}

async fn connect(inner: &Inner, setup: &McpSetup, slot: &mut Slot) {
    slot.state = McpServerState::Starting;
    slot.message = None;
    inner.events.emit(Event::McpServerUpdated {
        server: slot.status(),
    });
    let handlers = inner.mcp.handlers();
    match setup.connector.connect(&slot.server, handlers).await {
        Ok(client) => match client.list_tools().await {
            Ok(tools) => {
                slot.tools = tools;
                slot.client = Some(client);
                slot.state = McpServerState::Ready;
            }
            Err(e) => {
                client.close().await;
                slot.state = McpServerState::Failed;
                slot.message = Some(format!("could not list its tools: {e}"));
            }
        },
        Err(McpError::NeedsAuth(_)) => {
            slot.state = McpServerState::NeedsAuth;
            slot.message = Some(format!(
                "sign in with /mcp login {} (or `manthan mcp login {}`)",
                slot.server.name, slot.server.name
            ));
        }
        Err(e) => {
            slot.state = McpServerState::Failed;
            slot.message = Some(e.to_string());
        }
    }
    inner.events.emit(Event::McpServerUpdated {
        server: slot.status(),
    });
}

/// Before a turn: connects the servers the first time, tries those waiting for sign-in again,
/// and refreshes tool lists that changed.
#[allow(clippy::if_not_else)] // the first call reads in order: connect, then retry
pub(crate) async fn prepare(inner: &Inner, turn: TurnId) {
    *lock(&inner.mcp.live.turn) = Some(turn);
    let Some(setup) = enabled(inner) else { return };
    let mut slots = inner.mcp.slots.lock().await;
    if !inner.mcp.started.swap(true, Ordering::SeqCst) {
        for skipped in &setup.skipped {
            inner.events.emit(Event::McpServerUpdated {
                server: McpServerStatus {
                    name: skipped.server.name.clone(),
                    scope: scope_name(skipped.server.scope).to_owned(),
                    state: McpServerState::Disabled,
                    tools: 0,
                    message: Some(skipped.reason.to_string()),
                },
            });
        }
        *slots = setup
            .servers
            .iter()
            .map(|s| Slot {
                server: s.clone(),
                state: McpServerState::Starting,
                client: None,
                tools: Vec::new(),
                message: None,
            })
            .collect();
        futures::future::join_all(slots.iter_mut().map(|slot| connect(inner, &setup, slot))).await;
    } else {
        let retry = slots.iter_mut().filter(|s| {
            s.state == McpServerState::NeedsAuth
                || s.client
                    .as_ref()
                    .is_some_and(|c| c.state() == McpServerState::Failed)
        });
        futures::future::join_all(retry.map(|slot| connect(inner, &setup, slot))).await;
    }
    if inner.mcp.live.stale.swap(false, Ordering::SeqCst) {
        for slot in slots.iter_mut() {
            let Some(client) = slot.client.clone() else {
                continue;
            };
            match client.list_tools().await {
                Ok(tools) if tools != slot.tools => {
                    slot.tools = tools;
                    inner.events.emit(Event::McpServerUpdated {
                        server: slot.status(),
                    });
                }
                Ok(_) => {}
                Err(e) => inner.warn(format!(
                    "MCP server {}: could not list its tools again: {e}",
                    slot.server.name
                )),
            }
        }
    }
    inner.mcp.reindex(&slots);
}

/// After a turn: requests from servers are no longer tied to it.
pub(crate) fn turn_ended(inner: &Inner) {
    *lock(&inner.mcp.live.turn) = None;
}

/// Closes every server (thread shutdown).
pub(crate) async fn close(inner: &Inner) {
    let mut slots = inner.mcp.slots.lock().await;
    for slot in slots.iter_mut() {
        if let Some(client) = slot.client.take() {
            client.close().await;
        }
    }
    lock(&inner.mcp.index).clear();
}

fn deferred(inner: &Inner, count: usize) -> bool {
    count > usize::try_from(inner.deps().config.mcp.deferred_tools_threshold).unwrap_or(usize::MAX)
}

fn spec_of(name: &str, tool: &McpTool) -> ToolSpec {
    let mut description = match &tool.annotations.title {
        Some(t) if !tool.description.starts_with(t.as_str()) => {
            format!("{t}. {}", tool.description)
        }
        _ => tool.description.clone(),
    };
    if description.len() > MAX_DESCRIPTION {
        let mut cut = MAX_DESCRIPTION;
        while !description.is_char_boundary(cut) {
            cut -= 1;
        }
        description.truncate(cut);
        description.push('…');
    }
    ToolSpec {
        name: name.to_owned(),
        description: format!("(MCP server {}) {description}", tool.server),
        input_schema: if tool.input_schema.is_object() {
            tool.input_schema.clone()
        } else {
            serde_json::json!({"type": "object"})
        },
    }
}

/// The tool specs for the next model call: the built-in ones, then the MCP ones (only the
/// loaded ones and `tool_search` when deferred), then `mcp_resource`.
pub(crate) fn specs(inner: &Inner, base: &[ToolSpec]) -> Vec<ToolSpec> {
    let index = lock(&inner.mcp.index);
    if index.is_empty() {
        return base.to_vec();
    }
    let mut out = base.to_vec();
    if deferred(inner, index.len()) {
        let loaded = lock(&inner.mcp.loaded);
        let mut names = Vec::new();
        for (name, _, tool) in index.iter() {
            if loaded.contains(name) {
                out.push(spec_of(name, tool));
            } else {
                names.push(name.as_str());
            }
        }
        if !names.is_empty() {
            out.push(search_spec(&names));
        }
    } else {
        out.extend(index.iter().map(|(name, _, tool)| spec_of(name, tool)));
    }
    out.push(resource_spec());
    out
}

fn search_spec(names: &[&str]) -> ToolSpec {
    let mut listed = names
        .iter()
        .take(MAX_LISTED)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MAX_LISTED {
        let _ = write!(
            listed,
            ", and {} more (search to find them)",
            names.len() - MAX_LISTED
        );
    }
    ToolSpec {
        name: TOOL_SEARCH.to_owned(),
        description: format!(
            "Loads MCP tools that are listed here by name only. Give `names` to load those tools, \
             or `query` (words from a name or description) to find some. Their full schemas come \
             back and they can be called from then on. Not yet loaded: {listed}."
        ),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Words to look for in tool names and descriptions."},
                "names": {"type": "array", "items": {"type": "string"}, "description": "Exact tool names to load."}
            }
        }),
    }
}

fn resource_spec() -> ToolSpec {
    ToolSpec {
        name: RESOURCE_TOOL.to_owned(),
        description: "Lists or reads resources of the connected MCP servers. `action: \"list\"` \
                      (optionally for one `server`) lists them as `server:uri`; `action: \"read\"` \
                      with `server` and `uri` returns the resource's text."
            .to_owned(),
        input_schema: serde_json::json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "read"]},
                "server": {"type": "string"},
                "uri": {"type": "string"}
            },
            "required": ["action"]
        }),
    }
}

/// The tool behind `name`, when it is an MCP tool, `tool_search` or `mcp_resource`.
pub(crate) fn tool(inner: &Inner, name: &str) -> Option<Arc<dyn Tool>> {
    let index = lock(&inner.mcp.index);
    if index.is_empty() {
        return None;
    }
    let max_output = inner.deps().config.mcp.max_output_bytes;
    match name {
        TOOL_SEARCH if deferred(inner, index.len()) => Some(Arc::new(SearchTool {
            index: index
                .iter()
                .map(|(n, _, t)| (n.clone(), t.clone()))
                .collect(),
            loaded: Arc::new(LoadedHandle(inner.mcp.inner.clone())),
        })),
        RESOURCE_TOOL => {
            let mut clients: Vec<Arc<dyn McpClient>> = Vec::new();
            for (_, c, _) in index.iter() {
                if !clients.iter().any(|x| x.server() == c.server()) {
                    clients.push(Arc::clone(c));
                }
            }
            Some(Arc::new(ResourceTool {
                clients,
                max_output,
            }))
        }
        _ => {
            let (agent_name, client, tool) = index.iter().find(|(n, _, _)| n == name)?.clone();
            if deferred(inner, index.len()) && !lock(&inner.mcp.loaded).contains(&agent_name) {
                return Some(Arc::new(NotLoaded(agent_name)));
            }
            Some(Arc::new(McpToolAdapter {
                spec: spec_of(&agent_name, &tool),
                client,
                tool,
                live: Arc::clone(&inner.mcp.live),
                max_output,
            }))
        }
    }
}

/// The ready servers, for `@server:uri` and prompts.
async fn client_of(inner: &Inner, server: &str) -> Option<Arc<dyn McpClient>> {
    let slots = inner.mcp.slots.lock().await;
    slots
        .iter()
        .find(|s| s.server.name == server)
        .and_then(|s| s.client.clone())
}

/// Splits `@server:uri` mentions of connected servers from file mentions, reading each
/// resource. Returns the remaining content and the attachments.
pub(crate) async fn resource_mentions(
    inner: &Inner,
    content: &[UserContent],
) -> (Vec<UserContent>, Vec<String>) {
    let mut rest = Vec::with_capacity(content.len());
    let mut attached = Vec::new();
    if enabled(inner).is_none() {
        return (content.to_vec(), attached);
    }
    let max = usize::try_from(inner.deps().config.mcp.max_output_bytes).unwrap_or(usize::MAX);
    for part in content {
        if let UserContent::Mention { path } = part {
            let text = path.to_string_lossy();
            if let Some((server, uri)) = text.split_once(':')
                && !uri.is_empty()
                && let Some(client) = client_of(inner, server).await
            {
                let body = match client.read_resource(uri).await {
                    Ok(mut t) => {
                        cut(&mut t, max);
                        t
                    }
                    Err(e) => format!("Not attached: {e}"),
                };
                attached.push(format!(
                    "<resource server=\"{server}\" uri=\"{uri}\">\n{body}\n</resource>"
                ));
                continue;
            }
        }
        rest.push(part.clone());
    }
    (rest, attached)
}

fn cut(text: &mut String, max: usize) {
    if text.len() > max {
        let mut at = max;
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        text.truncate(at);
        text.push_str("\n… (cut at mcp.max_output_bytes)");
    }
}

/// `/mcp__<server>__<prompt> args`: the message becomes the server's rendered prompt. The
/// words fill the prompt's arguments in order, the last one taking the rest of the line.
pub(crate) async fn expand_prompt(inner: &Inner, user: UserInput) -> UserInput {
    if enabled(inner).is_none() || !inner.deps().config.mcp.prompts_as_commands {
        return user;
    }
    let text = crate::input::text_of(&user.content);
    let Some(line) = text.trim_start().strip_prefix('/') else {
        return user;
    };
    let (command, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let Some((server, cleaned)) = manthan_mcp::parse_tool_name(command) else {
        return user;
    };
    let Some(client) = client_of(inner, server).await else {
        return user;
    };
    let prompts = match client.list_prompts().await {
        Ok(p) => p,
        Err(e) => {
            inner.warn(format!(
                "MCP server {server}: could not list its prompts: {e}"
            ));
            return user;
        }
    };
    let Some(prompt) = prompts
        .iter()
        .find(|p| tool_name(server, &p.name) == command || p.name == cleaned)
    else {
        return user;
    };
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut map = serde_json::Map::new();
    let count = prompt.arguments.len();
    for (n, arg) in prompt.arguments.iter().enumerate() {
        let value = if n + 1 == count {
            words.get(n..).map(|w| w.join(" "))
        } else {
            words.get(n).map(|w| (*w).to_owned())
        };
        match value.filter(|v| !v.is_empty()) {
            Some(v) => {
                map.insert(arg.name.clone(), serde_json::Value::String(v));
            }
            None if arg.required => {
                inner.warn(format!(
                    "/{command} needs the argument {}; the message is sent as typed",
                    arg.name
                ));
                return user;
            }
            None => {}
        }
    }
    match client.get_prompt(&prompt.name, map).await {
        Ok(rendered) => UserInput {
            content: vec![UserContent::Text { text: rendered }],
        },
        Err(e) => {
            inner.warn(format!("/{command}: {e}"));
            user
        }
    }
}

/// Requests a server makes of the client, for one thread.
struct Handlers {
    inner: Weak<Inner>,
    live: Arc<Live>,
}

impl Handlers {
    fn running(&self, server: &str) -> Option<Running> {
        lock(&self.live.running).get(server).cloned()
    }
}

#[async_trait]
impl ClientHandlers for Handlers {
    async fn elicit(
        &self,
        server: &str,
        message: String,
        schema: serde_json::Value,
    ) -> InputResponse {
        let Some(inner) = self.inner.upgrade() else {
            return InputResponse::Cancel;
        };
        let Some(turn_id) = *lock(&self.live.turn) else {
            return InputResponse::Decline;
        };
        let id = InputRequestId::new_v7();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let cancel = {
            let mut control = inner.control();
            control.inputs.insert(id, tx);
            control.running.clone()
        };
        inner.events.emit(Event::InputRequested {
            request: InputRequest {
                id,
                turn_id,
                source: InputSource::McpElicitation {
                    server: server.to_owned(),
                },
                message,
                options: Vec::new(),
                schema: Some(schema),
            },
        });
        let answer = match cancel {
            Some(cancel) => tokio::select! {
                r = rx => r.unwrap_or(InputResponse::Cancel),
                () = cancel.cancelled() => InputResponse::Cancel,
            },
            None => rx.await.unwrap_or(InputResponse::Cancel),
        };
        inner.control().inputs.remove(&id);
        inner.events.emit(Event::InputResolved { request_id: id });
        answer
    }

    async fn sample(&self, request: SamplingRequest) -> Result<String, String> {
        let inner = self.inner.upgrade().ok_or("the session ended")?;
        if !inner.deps().config.mcp.sampling {
            return Err("sampling is off ([mcp] sampling)".to_owned());
        }
        let turn_id = (*lock(&self.live.turn)).ok_or("no turn is running")?;
        let running = self
            .running(&request.server)
            .ok_or("sampling is allowed only while one of the server's tools runs")?;
        let cancel = inner
            .control()
            .running
            .clone()
            .ok_or("no turn is running")?;
        let approval_id = ApprovalId::new_v7();
        let shown: Vec<String> = request
            .messages
            .iter()
            .map(|(r, t)| format!("{r}: {t}"))
            .collect();
        let prompt = ApprovalPrompt {
            tool: format!("mcp__{}__sampling", request.server),
            kind: ToolKind::Network,
            target: PermissionTarget::None,
            summary: format!("Let MCP server {} use the model", request.server),
            reason: "the server asks for a model call (sampling); it sees the answer".to_owned(),
            detail: ApprovalDetail::Input {
                input: serde_json::json!({"system": request.system, "messages": shown, "max_tokens": request.max_tokens}),
            },
            suggested_rules: Vec::new(),
        };
        let approval = ApprovalRequest {
            approval_id,
            thread_id: inner.id,
            turn_id,
            call_id: running.call_id.clone(),
            prompt,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        inner.control().approvals.insert(approval_id, tx);
        inner.events.emit(Event::ApprovalRequested {
            request: approval.clone(),
        });
        let ui = Arc::clone(&inner.deps().approvals);
        let decision = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            Ok(d) = rx => Some(d),
            d = ui.ask(approval) => Some(d),
        };
        inner.control().approvals.remove(&approval_id);
        match decision {
            None => return Err("the user interrupted the turn".to_owned()),
            Some(ApprovalDecision::Deny { .. }) => {
                return Err("the user declined the model call".to_owned());
            }
            Some(_) => {}
        }
        run_model(&inner, request, &cancel).await
    }

    fn roots(&self) -> Vec<PathBuf> {
        let Some(inner) = self.inner.upgrade() else {
            return Vec::new();
        };
        let mut roots = vec![inner.project_root.clone()];
        if let Some(setup) = &inner.shared.mcp {
            for r in &setup.roots {
                if !roots.contains(r) {
                    roots.push(r.clone());
                }
            }
        }
        roots
    }

    fn notify(&self, server: &str, notification: McpNotification) {
        match notification {
            McpNotification::ToolsChanged => self.live.stale.store(true, Ordering::SeqCst),
            McpNotification::Progress {
                progress,
                total,
                message,
            } => {
                if let Some(Running {
                    progress: Some(tx), ..
                }) = self.running(server)
                {
                    let mut line = match total {
                        Some(t) => format!("[progress {progress}/{t}]"),
                        None => format!("[progress {progress}]"),
                    };
                    if let Some(m) = message {
                        line.push(' ');
                        line.push_str(&m);
                    }
                    line.push('\n');
                    let _ = tx.send(line);
                }
            }
            McpNotification::Log { level, message } => {
                tracing::debug!(server, level, "{message}");
            }
            _ => {}
        }
    }
}

/// Runs a sampling request with the thread's model.
async fn run_model(
    inner: &Inner,
    request: SamplingRequest,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<String, String> {
    let model = inner.control().model.clone();
    let provider = inner
        .deps()
        .providers
        .get(&model.provider)
        .cloned()
        .ok_or("the session's model has no provider")?;
    let messages = request
        .messages
        .into_iter()
        .map(|(role, text)| Message {
            role: if role == "assistant" {
                Role::Assistant
            } else {
                Role::User
            },
            content: vec![ContentBlock::Text { text }],
        })
        .collect();
    let chat = ChatRequest {
        model: model.model.clone(),
        system: request.system.into_iter().collect(),
        messages,
        tools: Vec::new(),
        tool_choice: ToolChoice::Auto,
        max_output_tokens: Some(u64::from(request.max_tokens)),
        temperature: None,
        reasoning: None,
        cache_points: Vec::new(),
    };
    let mut stream = tokio::select! {
        () = cancel.cancelled() => return Err("the user interrupted the turn".to_owned()),
        s = provider.stream_chat(chat) => s.map_err(|e| e.to_string())?,
    };
    let mut text = String::new();
    loop {
        let next = tokio::select! {
            () = cancel.cancelled() => return Err("the user interrupted the turn".to_owned()),
            n = stream.next() => n,
        };
        match next {
            None => break,
            Some(Ok(ProviderEvent::TextDelta { text: t })) => text.push_str(&t),
            Some(Ok(_)) => {}
            Some(Err(e)) => return Err(e.to_string()),
        }
    }
    Ok(text)
}

/// An MCP tool as an agent tool.
struct McpToolAdapter {
    spec: ToolSpec,
    client: Arc<dyn McpClient>,
    tool: McpTool,
    live: Arc<Live>,
    max_output: u64,
}

#[async_trait]
impl Tool for McpToolAdapter {
    fn name(&self) -> &str {
        &self.spec.name
    }

    fn description(&self) -> &str {
        &self.spec.description
    }

    fn input_schema(&self) -> serde_json::Value {
        self.spec.input_schema.clone()
    }

    fn kind(&self) -> ToolKind {
        // Hints only: read-only tools may run in parallel; the permission rules for MCP tools
        // go by name and never trust the hint.
        if self.tool.annotations.read_only {
            ToolKind::Read
        } else {
            ToolKind::Network
        }
    }

    fn permission_target(
        &self,
        _input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }

    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let server = self.client.server().to_owned();
        lock(&self.live.running).insert(
            server.clone(),
            Running {
                call_id: ctx.call_id.clone(),
                progress: ctx.progress.clone(),
            },
        );
        let result = self
            .client
            .call_tool(&self.tool.name, input, ctx.cancel.clone())
            .await;
        lock(&self.live.running).remove(&server);
        match result {
            Ok(r) => render(&r, &ctx, self.max_output),
            Err(McpError::Cancelled) => Err(ToolError::Cancelled),
            Err(McpError::Timeout) => Ok(manthan_tools::output::model_error(format!(
                "The MCP server {server} did not answer in time ([mcp] tool_timeout_secs)."
            ))),
            Err(e) => Ok(manthan_tools::output::model_error(e.to_string())),
        }
    }
}

fn extension(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "bin",
    }
}

/// A tool result as the model sees it.
pub(crate) fn render(
    result: &McpCallResult,
    ctx: &ToolContext,
    max_output: u64,
) -> Result<ToolOutput, ToolError> {
    let mut parts = Vec::new();
    let mut images = Vec::new();
    for part in &result.content {
        match part {
            McpContent::Text { text } => parts.push(text.clone()),
            McpContent::Image { mime_type, data } => {
                let label = format!("MCP image {}", images.len() + 1);
                let saved = save_image(ctx, images.len() + 1, mime_type, data);
                parts.push(format!("[Image: {label}] {saved}"));
                images.push(ImagePart {
                    media_type: mime_type.clone(),
                    data: data.trim().to_owned(),
                    label,
                });
            }
            McpContent::Resource { uri, text } => parts.push(match text {
                Some(t) => format!("[resource {uri}]\n{t}"),
                None => format!("[resource {uri}]"),
            }),
            _ => parts.push("[content of a kind Manthan does not show]".to_owned()),
        }
    }
    if let Some(s) = &result.structured
        && !result
            .content
            .iter()
            .any(|c| matches!(c, McpContent::Text { .. }))
    {
        parts.push(serde_json::to_string_pretty(s).unwrap_or_default());
    }
    let mut content = parts.join("\n");
    if content.is_empty() {
        "(the tool returned nothing)".clone_into(&mut content);
    }
    let mut config = (*ctx.config).clone();
    config.max_output_bytes = max_output;
    let capped = ToolContext {
        config: Arc::new(config),
        ..ctx.clone()
    };
    let mut out = manthan_tools::output::finish(content, result.is_error, &capped)?;
    out.images = images;
    Ok(out)
}

fn save_image(ctx: &ToolContext, n: usize, mime: &str, data: &str) -> String {
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data.trim()) else {
        return format!("[an image ({mime}) that was not valid base64]");
    };
    let path = ctx
        .spill_dir
        .join(format!("mcp-image-{}-{n}.{}", ctx.call_id, extension(mime)));
    let saved =
        std::fs::create_dir_all(&ctx.spill_dir).and_then(|()| std::fs::write(&path, &bytes));
    match saved {
        Ok(()) => format!(
            "[image ({mime}, {} bytes) saved to {}]",
            bytes.len(),
            path.display()
        ),
        Err(e) => format!(
            "[an image ({mime}, {} bytes) that could not be saved: {e}]",
            bytes.len()
        ),
    }
}

/// A deferred tool called before `tool_search` loaded it.
struct NotLoaded(String);

#[async_trait]
impl Tool for NotLoaded {
    fn name(&self) -> &str {
        &self.0
    }
    fn description(&self) -> &'static str {
        "not loaded"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }
    fn permission_target(
        &self,
        _: &serde_json::Value,
        _: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }
    async fn run(&self, _: serde_json::Value, _: ToolContext) -> Result<ToolOutput, ToolError> {
        Ok(manthan_tools::output::model_error(format!(
            "{} is not loaded yet: call {TOOL_SEARCH} with names [\"{}\"] first, then call it again.",
            self.0, self.0
        )))
    }
}

/// Adds names to a thread's loaded set.
struct LoadedHandle(Weak<Inner>);

impl LoadedHandle {
    fn load(&self, names: &[String]) {
        if let Some(inner) = self.0.upgrade() {
            lock(&inner.mcp.loaded).extend(names.iter().cloned());
        }
    }
}

struct SearchTool {
    index: Vec<(String, McpTool)>,
    loaded: Arc<LoadedHandle>,
}

#[async_trait]
impl Tool for SearchTool {
    fn name(&self) -> &str {
        TOOL_SEARCH
    }
    fn description(&self) -> &'static str {
        "Loads deferred MCP tools."
    }
    fn input_schema(&self) -> serde_json::Value {
        let names: Vec<&str> = self.index.iter().map(|(n, _)| n.as_str()).collect();
        search_spec(&names).input_schema
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }
    fn permission_target(
        &self,
        _: &serde_json::Value,
        _: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }
    async fn run(
        &self,
        input: serde_json::Value,
        _ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let names: Vec<String> = input["names"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|n| n.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let query = input["query"].as_str().unwrap_or_default().to_lowercase();
        if names.is_empty() && query.trim().is_empty() {
            return Err(ToolError::InvalidInput(
                "give `names` or `query`".to_owned(),
            ));
        }
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut found: Vec<&(String, McpTool)> = self
            .index
            .iter()
            .filter(|(n, _)| names.contains(n))
            .collect();
        if !words.is_empty() {
            let mut scored: Vec<(usize, &(String, McpTool))> = self
                .index
                .iter()
                .filter(|e| !found.iter().any(|f| f.0 == e.0))
                .map(|e| {
                    let hay = format!("{} {}", e.0, e.1.description).to_lowercase();
                    (words.iter().filter(|w| hay.contains(*w)).count(), e)
                })
                .filter(|(s, _)| *s > 0)
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.0.cmp(&b.1.0)));
            found.extend(scored.into_iter().take(MAX_MATCHES).map(|(_, e)| e));
        }
        let missing: Vec<&String> = names
            .iter()
            .filter(|n| !self.index.iter().any(|(x, _)| x == *n))
            .collect();
        if found.is_empty() {
            return Ok(manthan_tools::output::model_error(format!(
                "No MCP tool matched{}.",
                if missing.is_empty() {
                    String::new()
                } else {
                    format!(
                        " (unknown: {})",
                        missing
                            .iter()
                            .map(|s| s.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            )));
        }
        let loaded: Vec<String> = found.iter().map(|(n, _)| n.clone()).collect();
        self.loaded.load(&loaded);
        let schemas: Vec<serde_json::Value> = found
            .iter()
            .map(|(n, t)| {
                let s = spec_of(n, t);
                serde_json::json!({"name": s.name, "description": s.description, "input_schema": s.input_schema})
            })
            .collect();
        let mut text = format!(
            "Loaded {} tool(s); call them by name from now on.\n",
            schemas.len()
        );
        text.push_str(&serde_json::to_string_pretty(&schemas).unwrap_or_default());
        Ok(manthan_tools::output::ok(text))
    }
}

struct ResourceTool {
    clients: Vec<Arc<dyn McpClient>>,
    max_output: u64,
}

#[async_trait]
impl Tool for ResourceTool {
    fn name(&self) -> &str {
        RESOURCE_TOOL
    }
    fn description(&self) -> &'static str {
        "Lists or reads MCP resources."
    }
    fn input_schema(&self) -> serde_json::Value {
        resource_spec().input_schema
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Read
    }
    fn permission_target(
        &self,
        _: &serde_json::Value,
        _: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::None)
    }
    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let server = input["server"].as_str();
        let pick = |name: &str| self.clients.iter().find(|c| c.server() == name);
        if let Some(s) = server
            && pick(s).is_none()
        {
            return Err(ToolError::InvalidInput(format!(
                "no connected MCP server named {s}"
            )));
        }
        let content = match input["action"].as_str() {
            Some("list") => {
                let mut lines = Vec::new();
                for c in self
                    .clients
                    .iter()
                    .filter(|c| server.is_none_or(|s| s == c.server()))
                {
                    match c.list_resources().await {
                        Ok(list) => lines.extend(list.iter().map(|r| {
                            let mut l = format!("{}:{} — {}", r.server, r.uri, r.name);
                            if let Some(m) = &r.mime_type {
                                let _ = write!(l, " ({m})");
                            }
                            if let Some(d) = &r.description {
                                let _ = write!(l, ": {d}");
                            }
                            l
                        })),
                        Err(e) => lines.push(format!("{}: {e}", c.server())),
                    }
                }
                if lines.is_empty() {
                    "No resources.".to_owned()
                } else {
                    lines.join("\n")
                }
            }
            Some("read") => {
                let (Some(s), Some(uri)) = (server, input["uri"].as_str()) else {
                    return Err(ToolError::InvalidInput(
                        "read needs `server` and `uri`".to_owned(),
                    ));
                };
                match pick(s).map(|c| c.read_resource(uri)) {
                    Some(f) => match f.await {
                        Ok(t) => t,
                        Err(e) => return Ok(manthan_tools::output::model_error(e.to_string())),
                    },
                    None => {
                        return Err(ToolError::InvalidInput(format!(
                            "no connected MCP server named {s}"
                        )));
                    }
                }
            }
            _ => {
                return Err(ToolError::InvalidInput(
                    "action is \"list\" or \"read\"".to_owned(),
                ));
            }
        };
        let mut config = (*ctx.config).clone();
        config.max_output_bytes = self.max_output;
        manthan_tools::output::finish(
            content,
            false,
            &ToolContext {
                config: Arc::new(config),
                ..ctx
            },
        )
    }
}

/// Runs stdio servers inside the session's sandbox.
pub struct SandboxProcessWrapper(pub Arc<manthan_sandbox::CommandSandbox>);

impl manthan_mcp::ProcessWrapper for SandboxProcessWrapper {
    fn wrap(&self, spec: manthan_mcp::ProcessSpec) -> Result<manthan_mcp::ProcessSpec, String> {
        let wrapped = self
            .0
            .wrap(manthan_sandbox::CommandSpec {
                program: spec.program,
                args: spec.args,
                cwd: spec.cwd,
                env: spec.env,
                clear_env: spec.clear_env,
            })
            .map_err(|e| e.to_string())?;
        Ok(manthan_mcp::ProcessSpec {
            program: wrapped.program,
            args: wrapped.args,
            cwd: wrapped.cwd,
            env: wrapped.env,
            clear_env: wrapped.clear_env,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_name_the_server_and_cap_descriptions() {
        let tool = McpTool {
            server: "gh".into(),
            name: "get_me".into(),
            description: "x".repeat(5000),
            input_schema: serde_json::json!("not an object"),
            annotations: manthan_mcp::ToolAnnotations {
                title: Some("Me".into()),
                ..Default::default()
            },
        };
        let s = spec_of("mcp__gh__get_me", &tool);
        assert!(s.description.starts_with("(MCP server gh) Me. xxx"));
        assert!(s.description.len() < MAX_DESCRIPTION + 40);
        assert_eq!(s.input_schema, serde_json::json!({"type": "object"}));
        let names: Vec<String> = (0..400).map(|n| format!("mcp__s__t{n}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        assert!(search_spec(&refs).description.contains("and 100 more"));
        assert_eq!(extension("image/jpeg"), "jpg");
        assert_eq!(
            image_block("image/png", "AAAA"),
            UserContent::Image {
                source: ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AAAA".into()
                }
            }
        );
        let mut t = "héllo".to_owned();
        cut(&mut t, 2);
        assert!(t.starts_with('h') && t.contains("cut at"));
    }
}
