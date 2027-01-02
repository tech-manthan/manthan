//! The adapter: one ACP client over one [`Connection`].
//!
//! The connection task reads and writes; requests run one after another on a worker in arrival
//! order (so `session/cancel` lands after the prompt it cancels); each open session has a
//! forwarder that turns the thread's events into `session/update` notifications, asks the
//! client for permissions, and answers the pending `session/prompt` when the turn ends. All
//! output goes through one queue, so a prompt's answer always follows its updates.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use futures::StreamExt as _;
use futures::stream::BoxStream;
use manthan_agent_core::{ThreadHandle, ThreadOptions};
use manthan_agent_protocol::{
    AgentError, ApprovalDecision, ApprovalDetail, ApprovalId, ApprovalRequest, Event,
    EventEnvelope, InputResponse, ItemDelta, ItemId, ItemKind, Op, ThreadId, TodoItem, TodoStatus,
    TurnId, TurnStatus,
};
use manthan_app_server::history::{thread_of, turns_of};
use manthan_app_server::jsonrpc::{ErrorObject, Message, RequestId};
use manthan_app_server::transport::{Connection, TransportError};
use manthan_store::{ProjectKey, SessionFilter, SessionStore, StoreError, TranscriptStore};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::PROTOCOL_VERSION;
use crate::engine::{Engine, EngineRequest, Engines};
use crate::translate::{self, MAX_LIVE_OUTPUT, Settings};
use crate::wire::{
    AgentCapabilities, AvailableCommand, ClientCapabilities, CommandInput, ConfigOptions,
    ContentBlock, ContentChunk, Implementation, InitializeRequest, InitializeResponse,
    ListSessionsRequest, ListSessionsResponse, LoadSessionRequest, McpCapabilities,
    NewSessionRequest, PermissionOption, PermissionOutcome, PromptCapabilities, PromptRequest,
    PromptResponse, RequestPermissionRequest, RequestPermissionResponse, SessionCapabilities,
    SessionIdParams, SessionInfo, SessionNotification, SessionOpened, SessionUpdate,
    SetConfigOptionRequest, SetModeRequest, StopReason, ToolCallContent, ToolCallLocation,
    ToolCallStatus, ToolCallUpdate, ToolKind, codes, names,
};

/// Sessions per `session/list` page.
const PAGE: u32 = 50;

/// Everything the adapter uses.
#[derive(Clone)]
pub struct AcpDeps {
    /// Builds an agent per session.
    pub engines: Arc<dyn Engines>,
    /// Session index (`session/list`, `session/load`).
    pub sessions: Arc<dyn SessionStore>,
    /// Transcripts (the replay of `session/load`).
    pub transcripts: Arc<dyn TranscriptStore>,
    /// `agentInfo`.
    pub agent_info: Implementation,
}

/// The ACP adapter.
#[derive(Clone)]
pub struct AcpServer {
    deps: AcpDeps,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

type Reply = Result<Value, ErrorObject>;

fn error(code: i64, message: impl Into<String>) -> ErrorObject {
    ErrorObject {
        code,
        message: message.into(),
        data: None,
    }
}

fn invalid_params(path: &str, message: impl Into<String>) -> ErrorObject {
    ErrorObject {
        code: codes::INVALID_PARAMS,
        message: message.into(),
        data: Some(json!({ "path": path })),
    }
}

fn agent_error(e: &AgentError) -> ErrorObject {
    ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: e.message.clone(),
        data: Some(json!({ "agent_code": e.code })),
    }
}

fn storage_error(e: &StoreError) -> ErrorObject {
    ErrorObject {
        code: codes::INTERNAL_ERROR,
        message: e.to_string(),
        data: Some(json!({ "agent_code": "storage" })),
    }
}

fn not_found(id: &str) -> ErrorObject {
    ErrorObject {
        code: codes::RESOURCE_NOT_FOUND,
        message: format!("no session {id}"),
        data: Some(json!({ "uri": id })),
    }
}

/// Reads `params` as `T`; on failure says which field is wrong.
fn params<T: DeserializeOwned>(params: Option<Value>) -> Result<T, ErrorObject> {
    let value = params.unwrap_or_else(|| json!({}));
    serde_path_to_error::deserialize(value).map_err(|e| {
        let path = e.path().to_string();
        let mut path = if path == "." { String::new() } else { path };
        let message = e.inner().to_string();
        if let Some(field) = message
            .strip_prefix("missing field `")
            .and_then(|rest| rest.split('`').next())
        {
            path = if path.is_empty() {
                field.to_owned()
            } else {
                format!("{path}.{field}")
            };
        }
        invalid_params(&path, format!("invalid params: {}", e.inner()))
    })
}

fn to_value<T: serde::Serialize>(value: &T) -> Reply {
    serde_json::to_value(value).map_err(|e| error(codes::INTERNAL_ERROR, e.to_string()))
}

/// The git work tree containing `cwd`, else `cwd`.
fn project_root(cwd: &Path) -> PathBuf {
    cwd.ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd)
        .to_path_buf()
}

/// `cwd` checked (absolute, a directory) and resolved, so paths compare with the project's.
fn check_cwd(cwd: &Path) -> Result<PathBuf, ErrorObject> {
    if !cwd.is_absolute() {
        return Err(invalid_params("cwd", "cwd must be an absolute path"));
    }
    if !cwd.is_dir() {
        return Err(invalid_params("cwd", "cwd is not a directory"));
    }
    std::fs::canonicalize(cwd).map_err(|e| invalid_params("cwd", format!("cwd: {e}")))
}

fn parse_session(id: &str) -> Result<ThreadId, ErrorObject> {
    id.parse::<ThreadId>().map_err(|_| not_found(id))
}

/// Output, in order.
#[derive(Clone)]
struct Outbox(mpsc::UnboundedSender<Message>);

impl Outbox {
    fn send(&self, message: Message) {
        let _ = self.0.send(message);
    }

    fn reply(&self, id: RequestId, reply: Reply) {
        self.send(match reply {
            Ok(value) => Message::response(id, value),
            Err(e) => Message::error(Some(id), e),
        });
    }

    fn update(&self, session: ThreadId, update: SessionUpdate) {
        let note = SessionNotification {
            session_id: session.to_string(),
            update,
        };
        match serde_json::to_value(&note) {
            Ok(v) => self.send(Message::notification(names::SESSION_UPDATE, v)),
            Err(e) => tracing::warn!("an update could not be encoded: {e}"),
        }
    }
}

/// Requests to the client waiting for an answer.
#[derive(Default)]
struct Peer {
    next: AtomicU64,
    pending: Mutex<HashMap<RequestId, oneshot::Sender<Reply>>>,
}

impl Peer {
    fn request(
        &self,
        out: &Outbox,
        method: &str,
        params: Value,
    ) -> (RequestId, oneshot::Receiver<Reply>) {
        let n = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let id = RequestId::Text(format!("manthan-{n}"));
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), tx);
        out.send(Message::request(id.clone(), method, params));
        (id, rx)
    }

    fn answer(&self, id: &RequestId, answer: Reply) {
        if let Some(tx) = lock(&self.pending).remove(id) {
            let _ = tx.send(answer);
        }
    }

    /// Stops waiting for `id` and tells the client.
    fn withdraw(&self, out: &Outbox, id: &RequestId) {
        lock(&self.pending).remove(id);
        out.send(Message::notification(
            names::CANCEL_REQUEST,
            json!({ "requestId": id }),
        ));
    }
}

/// The `session/prompt` waiting for its turn to end.
struct Pending {
    id: RequestId,
    /// `session/cancel` arrived.
    cancelled: bool,
    /// The turn, once it started.
    turn: Option<TurnId>,
    /// A warning said why the turn stopped early.
    hint: Option<StopReason>,
}

/// One tool call as far as the client has seen it.
#[derive(Default)]
struct Call {
    tool: String,
    diff: Option<ToolCallContent>,
    title: String,
    kind: ToolKind,
    locations: Vec<ToolCallLocation>,
    input: Option<Value>,
    output: String,
}

/// What a session's forwarder and its requests share.
struct Live {
    settings: Settings,
    prompt: Option<Pending>,
    calls: HashMap<String, Call>,
    /// Tool-call and tool-result items, by item id, to their call id.
    items: HashMap<ItemId, String>,
    /// Text and reasoning items that streamed deltas.
    streamed: HashSet<ItemId>,
    /// `reject_always` answers: rules (or tool names) denied without asking.
    rejected: HashSet<String>,
    /// Permission requests open at the client.
    asks: HashMap<ApprovalId, RequestId>,
}

/// An open session.
struct Session {
    id: ThreadId,
    cwd: PathBuf,
    handle: Arc<dyn ThreadHandle>,
    engine: Engine,
    live: Arc<Mutex<Live>>,
}

/// One connection's state.
struct Conn {
    deps: AcpDeps,
    out: Outbox,
    peer: Peer,
    client: OnceLock<ClientCapabilities>,
    sessions: Mutex<HashMap<ThreadId, Arc<Session>>>,
    forwarders: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

enum Work {
    Request(RequestId, String, Option<Value>),
    Notification(String, Option<Value>),
}

impl AcpServer {
    /// An adapter over `deps`.
    #[must_use]
    pub fn new(deps: AcpDeps) -> Self {
        Self { deps }
    }

    /// Serves one client until it closes the connection. Every session is closed (a running
    /// turn interrupted, transcripts flushed) before this returns.
    pub async fn serve<C: Connection>(&self, connection: C) {
        self.serve_until(connection, CancellationToken::new()).await;
    }

    /// [`AcpServer::serve`], also ending when `stop` is cancelled (a stop signal).
    pub async fn serve_until<C: Connection>(&self, mut connection: C, stop: CancellationToken) {
        let (tx, mut outgoing) = mpsc::unbounded_channel();
        let conn = Arc::new(Conn {
            deps: self.deps.clone(),
            out: Outbox(tx),
            peer: Peer::default(),
            client: OnceLock::new(),
            sessions: Mutex::new(HashMap::new()),
            forwarders: Mutex::new(Vec::new()),
        });
        let (work, mut work_rx) = mpsc::unbounded_channel::<Work>();
        let worker = {
            let conn = Arc::clone(&conn);
            tokio::spawn(async move {
                while let Some(item) = work_rx.recv().await {
                    match item {
                        Work::Request(id, method, p) => conn.handle(id, &method, p).await,
                        Work::Notification(method, p) => conn.notification(&method, p).await,
                    }
                }
            })
        };
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                next = outgoing.recv() => {
                    let Some(message) = next else { break };
                    if connection.send(&message).await.is_err() {
                        break;
                    }
                }
                incoming = connection.recv() => match incoming {
                    Ok(message) => conn.incoming(message, &work),
                    Err(e) => {
                        let answer = match &e {
                            TransportError::Parse(m) => Some(Message::error(
                                None,
                                error(codes::PARSE_ERROR, format!("not JSON: {m}")),
                            )),
                            TransportError::TooLong => Some(Message::error(
                                None,
                                error(codes::PARSE_ERROR, e.to_string()),
                            )),
                            TransportError::Invalid { id, message } => Some(Message::error(
                                id.clone(),
                                error(codes::INVALID_REQUEST, message.clone()),
                            )),
                            _ => None,
                        };
                        if let Some(answer) = answer {
                            let _ = connection.send(&answer).await;
                        }
                        if !e.recoverable() {
                            break;
                        }
                    }
                }
            }
        }
        drop(work);
        worker.abort();
        let open: Vec<Arc<Session>> = lock(&conn.sessions).drain().map(|(_, s)| s).collect();
        futures::future::join_all(open.iter().map(|s| async move {
            if let Err(e) = s.handle.shutdown().await {
                tracing::warn!(session = %s.id, "closing a session failed: {e}");
            }
        }))
        .await;
        let forwarders: Vec<_> = lock(&conn.forwarders).drain(..).collect();
        for f in forwarders {
            f.abort();
        }
        lock(&conn.peer.pending).clear();
    }
}

impl Conn {
    fn incoming(&self, message: Message, work: &mpsc::UnboundedSender<Work>) {
        match message {
            Message::Response { id, result, .. } => self.peer.answer(&id, Ok(result)),
            Message::Error {
                id: Some(id),
                error,
                ..
            } => self.peer.answer(&id, Err(error)),
            Message::Error {
                id: None, error, ..
            } => {
                tracing::debug!("client error without an id: {}", error.message);
            }
            Message::Notification { method, params, .. } => {
                if self.client.get().is_some() {
                    let _ = work.send(Work::Notification(method, params));
                }
            }
            Message::Request {
                id, method, params, ..
            } => {
                if method == names::INITIALIZE {
                    self.initialize(id, params);
                } else if self.client.get().is_none() {
                    self.out.reply(
                        id,
                        Err(error(codes::INVALID_REQUEST, "send initialize first")),
                    );
                } else {
                    let _ = work.send(Work::Request(id, method, params));
                }
            }
        }
    }

    fn initialize(&self, id: RequestId, raw: Option<Value>) {
        if self.client.get().is_some() {
            return self.out.reply(
                id,
                Err(error(codes::INVALID_REQUEST, "already initialized")),
            );
        }
        let p: InitializeRequest = match params(raw) {
            Ok(p) => p,
            Err(e) => return self.out.reply(id, Err(e)),
        };
        if let Some(info) = &p.client_info {
            tracing::debug!(client = %info.name, version = %info.version, protocol = p.protocol_version, "client connected");
        }
        let _ = self.client.set(p.client_capabilities);
        let result = InitializeResponse {
            protocol_version: PROTOCOL_VERSION,
            agent_capabilities: AgentCapabilities {
                load_session: true,
                prompt_capabilities: PromptCapabilities {
                    image: true,
                    audio: false,
                    embedded_context: true,
                },
                mcp_capabilities: McpCapabilities {
                    http: true,
                    sse: true,
                },
                session_capabilities: SessionCapabilities {
                    list: Some(json!({})),
                    close: Some(json!({})),
                    resume: Some(json!({})),
                },
            },
            auth_methods: Vec::new(),
            agent_info: self.deps.agent_info.clone(),
        };
        self.out.reply(id, to_value(&result));
    }

    fn notices(&self) -> bool {
        self.client
            .get()
            .and_then(|c| c.session.as_ref())
            .is_some_and(|s| s.notices.as_ref().is_some_and(|v| !v.is_null()))
    }

    fn session(&self, id: &str) -> Result<Arc<Session>, ErrorObject> {
        let thread = parse_session(id)?;
        lock(&self.sessions)
            .get(&thread)
            .cloned()
            .ok_or_else(|| not_found(id))
    }

    async fn notification(self: &Arc<Self>, method: &str, raw: Option<Value>) {
        match method {
            names::SESSION_CANCEL => match params::<SessionIdParams>(raw) {
                Ok(p) => {
                    if let Ok(session) = self.session(&p.session_id) {
                        self.cancel(&session).await;
                    } else {
                        tracing::debug!("session/cancel for an unknown session");
                    }
                }
                Err(e) => tracing::debug!("bad session/cancel: {}", e.message),
            },
            // Nothing the agent serves runs long enough to cancel; prompts stop with
            // `session/cancel`.
            names::CANCEL_REQUEST => {}
            other => tracing::debug!("ignored notification {other}"),
        }
    }

    async fn cancel(&self, session: &Session) {
        let running = {
            let mut live = lock(&session.live);
            let asks: Vec<RequestId> = live.asks.drain().map(|(_, id)| id).collect();
            for id in &asks {
                self.peer.withdraw(&self.out, id);
            }
            match live.prompt.as_mut() {
                Some(p) => {
                    p.cancelled = true;
                    true
                }
                None => false,
            }
        };
        if running && let Err(e) = session.handle.submit(Op::Interrupt).await {
            tracing::debug!("interrupt not taken: {}", e.message);
        }
    }

    async fn handle(self: &Arc<Self>, id: RequestId, method: &str, raw: Option<Value>) {
        let reply = match method {
            names::AUTHENTICATE => Ok(json!({})),
            names::SESSION_NEW => return self.session_new(id, raw).await,
            names::SESSION_LOAD => return self.session_load(id, raw, true).await,
            names::SESSION_RESUME => return self.session_load(id, raw, false).await,
            names::SESSION_LIST => self.session_list(raw).await,
            names::SESSION_CLOSE => self.session_close(raw).await,
            names::SESSION_PROMPT => return self.prompt(id, raw).await,
            names::SESSION_SET_CONFIG_OPTION => self.set_config_option(raw).await,
            names::SESSION_SET_MODE => self.set_mode(raw).await,
            other => Err(error(codes::METHOD_NOT_FOUND, format!("no method {other}"))),
        };
        self.out.reply(id, reply);
    }

    /// The engine for a session in `cwd` (checked and resolved), and the resolved `cwd`.
    async fn engine_for(
        &self,
        cwd: &Path,
        servers: &[crate::wire::McpServer],
    ) -> Result<(Engine, PathBuf), ErrorObject> {
        let cwd = check_cwd(cwd)?;
        let cwd = cwd.as_path();
        let mcp_servers =
            translate::mcp_servers(servers).map_err(|(path, m)| invalid_params(&path, m))?;
        self.deps
            .engines
            .engine(EngineRequest {
                cwd: cwd.to_path_buf(),
                project_root: project_root(cwd),
                mcp_servers,
            })
            .await
            .map_err(|m| ErrorObject {
                code: codes::INTERNAL_ERROR,
                message: m,
                data: Some(json!({ "agent_code": "config" })),
            })
            .map(|engine| (engine, cwd.to_path_buf()))
    }

    async fn session_new(self: &Arc<Self>, id: RequestId, raw: Option<Value>) {
        let opened = async {
            let p: NewSessionRequest = params(raw)?;
            let (engine, cwd) = self.engine_for(&p.cwd, &p.mcp_servers).await?;
            let model = engine.model.clone().ok_or_else(|| ErrorObject {
                code: codes::INTERNAL_ERROR,
                message: "no model selected: run `manthan login`, set `model` in config.toml, \
                          or start the agent with --model <provider>/<model>"
                    .to_owned(),
                data: Some(json!({ "agent_code": "config" })),
            })?;
            let options = ThreadOptions {
                project_root: project_root(&cwd),
                cwd,
                model,
                mode: engine.mode,
            };
            let handle = engine
                .agent
                .start_thread(options.clone())
                .await
                .map_err(|e| agent_error(&e))?;
            Ok::<_, ErrorObject>((handle, engine, options))
        }
        .await;
        match opened {
            Ok((handle, engine, options)) => {
                let events = handle.subscribe();
                let session = self.open(handle, engine, &options);
                let mut answer = Self::opened(&session);
                answer.session_id = Some(session.id.to_string());
                self.out.reply(id, to_value(&answer));
                self.start(&session, events);
            }
            Err(e) => self.out.reply(id, Err(e)),
        }
    }

    /// `session/load` (`replay`) and `session/resume`.
    async fn session_load(self: &Arc<Self>, id: RequestId, raw: Option<Value>, replay: bool) {
        let opened = async {
            let p: LoadSessionRequest = params(raw)?;
            let thread = parse_session(&p.session_id)?;
            let meta = self
                .deps
                .sessions
                .get(thread)
                .await
                .map_err(|e| storage_error(&e))?
                .ok_or_else(|| not_found(&p.session_id))?;
            let (engine, cwd) = self.engine_for(&p.cwd, &p.mcp_servers).await?;
            // Open here already: close it, the client gets it back from the start.
            let previous = lock(&self.sessions).remove(&thread);
            if let Some(previous) = previous {
                let _ = previous.handle.shutdown().await;
            }
            let mode = if engine.modes.contains(&meta.mode) {
                meta.mode
            } else {
                engine.mode
            };
            let mut options = ThreadOptions {
                project_root: project_root(&cwd),
                cwd,
                model: meta.model.clone(),
                mode,
            };
            let handle = match engine.agent.resume_thread(thread, options.clone()).await {
                Ok(h) => h,
                // The session's model is gone (provider removed): continue with the default.
                Err(e) => match engine.model.clone() {
                    Some(model) if model != options.model => {
                        tracing::debug!("resuming with the default model: {}", e.message);
                        options.model = model;
                        engine
                            .agent
                            .resume_thread(thread, options.clone())
                            .await
                            .map_err(|e| agent_error(&e))?
                    }
                    _ => return Err(agent_error(&e)),
                },
            };
            let history = if replay {
                let entries = match self.deps.transcripts.load(thread).await {
                    Ok(entries) => entries,
                    Err(StoreError::NotFound(_)) => Vec::new(),
                    Err(e) => {
                        let _ = handle.shutdown().await;
                        return Err(storage_error(&e));
                    }
                };
                let turns = turns_of(&thread_of(&meta), entries);
                turns.into_iter().flat_map(|t| t.items).collect()
            } else {
                Vec::new()
            };
            Ok::<_, ErrorObject>((handle, engine, options, history, meta.title))
        }
        .await;
        match opened {
            Ok((handle, engine, options, history, title)) => {
                let events = handle.subscribe();
                let session = self.open(handle, engine, &options);
                for update in translate::replay(&history, &session.cwd) {
                    self.out.update(session.id, update);
                }
                if let Some(todos) = last_todos(&history) {
                    self.out.update(session.id, translate::plan(&todos));
                }
                if title.is_some() {
                    self.out.update(
                        session.id,
                        SessionUpdate::SessionInfoUpdate {
                            title,
                            updated_at: None,
                        },
                    );
                }
                self.out.reply(id, to_value(&Self::opened(&session)));
                self.start(&session, events);
            }
            Err(e) => self.out.reply(id, Err(e)),
        }
    }

    /// Records an opened thread as a session.
    fn open(
        &self,
        handle: Arc<dyn ThreadHandle>,
        engine: Engine,
        options: &ThreadOptions,
    ) -> Arc<Session> {
        let settings = Settings {
            mode: options.mode,
            modes: engine.modes.clone(),
            model: options.model.clone(),
            models: engine.models.clone(),
            thinking: None,
        };
        let session = Arc::new(Session {
            id: handle.id(),
            cwd: options.cwd.clone(),
            handle,
            engine,
            live: Arc::new(Mutex::new(Live {
                settings,
                prompt: None,
                calls: HashMap::new(),
                items: HashMap::new(),
                streamed: HashSet::new(),
                rejected: HashSet::new(),
                asks: HashMap::new(),
            })),
        });
        lock(&self.sessions).insert(session.id, Arc::clone(&session));
        session
    }

    fn opened(session: &Session) -> SessionOpened {
        let live = lock(&session.live);
        SessionOpened {
            session_id: None,
            modes: live.settings.mode_state(),
            config_options: live.settings.config_options(),
        }
    }

    /// After the answer: the forwarder, the commands, the engine's warnings.
    fn start(self: &Arc<Self>, session: &Arc<Session>, events: BoxStream<'static, EventEnvelope>) {
        let forwarder = tokio::spawn(forward(Arc::clone(self), Arc::clone(session), events));
        lock(&self.forwarders).push(forwarder);
        let mut commands = vec![
            AvailableCommand {
                name: "compact".to_owned(),
                description: "Summarise the conversation so far to free up context".to_owned(),
                input: Some(CommandInput {
                    hint: "what the summary should keep (optional)".to_owned(),
                }),
            },
            AvailableCommand {
                name: "rename".to_owned(),
                description: "Rename this session".to_owned(),
                input: Some(CommandInput {
                    hint: "new title".to_owned(),
                }),
            },
        ];
        for c in &session.engine.commands {
            if commands.iter().any(|known| known.name == c.name) {
                continue;
            }
            commands.push(AvailableCommand {
                name: c.name.clone(),
                description: c.description.clone(),
                input: c.hint.clone().map(|hint| CommandInput { hint }),
            });
        }
        self.out.update(
            session.id,
            SessionUpdate::AvailableCommandsUpdate {
                available_commands: commands,
            },
        );
        for warning in &session.engine.warnings {
            self.warn(session.id, warning);
        }
    }

    fn warn(&self, session: ThreadId, message: &str) {
        tracing::warn!(session = %session, "{message}");
        if self.notices() {
            self.out.update(
                session,
                SessionUpdate::Notice {
                    severity: "warning".to_owned(),
                    title: message.to_owned(),
                },
            );
        }
    }

    async fn session_list(&self, raw: Option<Value>) -> Reply {
        let p: ListSessionsRequest = params(raw)?;
        let before = match p.cursor.as_deref() {
            None | Some("") => None,
            Some(c) => Some(manthan_protocol::time::UnixMillis(
                c.parse::<i64>()
                    .map_err(|_| invalid_params("cursor", "not a cursor from session/list"))?,
            )),
        };
        let cwd = match &p.cwd {
            Some(cwd) if !cwd.is_absolute() => {
                return Err(invalid_params("cwd", "cwd must be an absolute path"));
            }
            Some(cwd) => Some(std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.clone())),
            None => None,
        };
        let project = cwd
            .as_deref()
            .map(|c| ProjectKey::for_root(&project_root(c)));
        let rows = self
            .deps
            .sessions
            .list(SessionFilter {
                project,
                updated_before: before,
                limit: PAGE,
            })
            .await
            .map_err(|e| storage_error(&e))?;
        let next_cursor = (rows.len() == PAGE as usize)
            .then(|| rows.last().map(|r| r.updated_at.0.to_string()))
            .flatten();
        let sessions = rows
            .iter()
            .filter(|r| cwd.as_ref().is_none_or(|cwd| &r.cwd == cwd))
            .map(|r| SessionInfo {
                session_id: r.id.to_string(),
                cwd: r.cwd.clone(),
                title: r.title.clone(),
                updated_at: Some(translate::rfc3339(r.updated_at)),
            })
            .collect();
        to_value(&ListSessionsResponse {
            sessions,
            next_cursor,
        })
    }

    async fn session_close(&self, raw: Option<Value>) -> Reply {
        let p: SessionIdParams = params(raw)?;
        let thread = parse_session(&p.session_id)?;
        let open = lock(&self.sessions).remove(&thread);
        if let Some(session) = open {
            self.cancel(&session).await;
            if let Err(e) = session.handle.shutdown().await {
                tracing::warn!(session = %thread, "closing a session failed: {e}");
            }
        } else {
            let stored = self
                .deps
                .sessions
                .get(thread)
                .await
                .map_err(|e| storage_error(&e))?;
            if stored.is_none() {
                return Err(not_found(&p.session_id));
            }
        }
        Ok(json!({}))
    }

    async fn prompt(self: &Arc<Self>, id: RequestId, raw: Option<Value>) {
        let p: PromptRequest = match params(raw) {
            Ok(p) => p,
            Err(e) => return self.out.reply(id, Err(e)),
        };
        let session = match self.session(&p.session_id) {
            Ok(s) => s,
            Err(e) => return self.out.reply(id, Err(e)),
        };
        let op = match command(&p.prompt) {
            Some(Command::Rename(title)) => {
                if title.is_empty() {
                    return self.out.reply(
                        id,
                        Err(invalid_params("prompt", "give a title: /rename <title>")),
                    );
                }
                let reply = match session.handle.submit(Op::SetTitle { title }).await {
                    Ok(()) => to_value(&PromptResponse {
                        stop_reason: StopReason::EndTurn,
                    }),
                    Err(e) => Err(agent_error(&e)),
                };
                return self.out.reply(id, reply);
            }
            Some(Command::Compact(instructions)) => Op::Compact { instructions },
            None => Op::StartTurn {
                input: translate::user_input(&p.prompt, &session.cwd),
            },
        };
        {
            let mut live = lock(&session.live);
            if live.prompt.is_some() {
                drop(live);
                return self.out.reply(
                    id,
                    Err(error(
                        codes::INVALID_REQUEST,
                        "a prompt is running in this session; cancel it or wait for its answer",
                    )),
                );
            }
            live.prompt = Some(Pending {
                id: id.clone(),
                cancelled: false,
                turn: None,
                hint: None,
            });
        }
        if let Err(e) = session.handle.submit(op).await {
            let pending = lock(&session.live).prompt.take();
            if pending.is_some() {
                self.out.reply(id, Err(agent_error(&e)));
            }
        }
    }

    async fn set_config_option(&self, raw: Option<Value>) -> Reply {
        let p: SetConfigOptionRequest = params(raw)?;
        let session = self.session(&p.session_id)?;
        if p.kind.as_deref() == Some("boolean") || !p.value.is_string() {
            return Err(invalid_params(
                "value",
                "every option here takes a value id (a string)",
            ));
        }
        let value = p.value.as_str().unwrap_or_default();
        match p.config_id.as_str() {
            translate::MODE_OPTION => self.change_mode(&session, value).await?,
            translate::MODEL_OPTION => {
                let model = lock(&session.live)
                    .settings
                    .models()
                    .into_iter()
                    .find(|m| translate::model_id(m) == value)
                    .ok_or_else(|| invalid_params("value", format!("no model {value} here")))?;
                session
                    .handle
                    .submit(Op::SetModel {
                        model: model.clone(),
                    })
                    .await
                    .map_err(|e| agent_error(&e))?;
                lock(&session.live).settings.model = model;
            }
            translate::THOUGHT_OPTION => {
                let level = translate::parse_thinking(value)
                    .ok_or_else(|| invalid_params("value", format!("no thinking level {value}")))?;
                session
                    .handle
                    .submit(Op::SetThinking { level })
                    .await
                    .map_err(|e| agent_error(&e))?;
                lock(&session.live).settings.thinking = level;
            }
            other => {
                return Err(invalid_params(
                    "configId",
                    format!("no config option {other}"),
                ));
            }
        }
        let options = lock(&session.live).settings.config_options();
        to_value(&ConfigOptions {
            config_options: options,
        })
    }

    async fn set_mode(&self, raw: Option<Value>) -> Reply {
        let p: SetModeRequest = params(raw)?;
        let session = self.session(&p.session_id)?;
        self.change_mode(&session, &p.mode_id).await?;
        Ok(json!({}))
    }

    async fn change_mode(&self, session: &Session, value: &str) -> Result<(), ErrorObject> {
        let mode = translate::parse_mode(value)
            .filter(|m| session.engine.modes.contains(m))
            .ok_or_else(|| {
                invalid_params("value", format!("mode {value} cannot be chosen here"))
            })?;
        session
            .handle
            .submit(Op::SetMode { mode })
            .await
            .map_err(|e| agent_error(&e))?;
        lock(&session.live).settings.mode = mode;
        Ok(())
    }
}

/// A command the adapter runs itself.
enum Command {
    Compact(Option<String>),
    Rename(String),
}

fn command(prompt: &[ContentBlock]) -> Option<Command> {
    let [ContentBlock::Text { text }] = prompt else {
        return None;
    };
    let typed = text.trim().strip_prefix('/')?;
    let (name, rest) = typed
        .split_once(char::is_whitespace)
        .map_or((typed, ""), |(n, r)| (n, r.trim()));
    match name {
        "compact" => Some(Command::Compact(
            (!rest.is_empty()).then(|| rest.to_owned()),
        )),
        "rename" => Some(Command::Rename(rest.to_owned())),
        _ => None,
    }
}

/// The plan as the last `todo` call of the history left it.
fn last_todos(items: &[manthan_agent_protocol::Item]) -> Option<Vec<TodoItem>> {
    let input = items.iter().rev().find_map(|i| match &i.kind {
        ItemKind::ToolCall(c) if c.tool == "todo" => Some(&c.input),
        _ => None,
    })?;
    let todos = input.get("todos")?.as_array()?;
    Some(
        todos
            .iter()
            .filter_map(|t| {
                let content = t.get("content")?.as_str()?.to_owned();
                let status = match t.get("status").and_then(Value::as_str) {
                    Some("in_progress") => TodoStatus::InProgress,
                    Some("completed") => TodoStatus::Completed,
                    _ => TodoStatus::Pending,
                };
                Some(TodoItem { content, status })
            })
            .collect(),
    )
}

/// Turns one session's events into updates until the thread ends.
async fn forward(
    conn: Arc<Conn>,
    session: Arc<Session>,
    mut events: BoxStream<'static, EventEnvelope>,
) {
    while let Some(envelope) = events.next().await {
        event(&conn, &session, envelope.event).await;
    }
    // The thread ended (closed) with a prompt still waiting: it was cancelled.
    let pending = lock(&session.live).prompt.take();
    if let Some(p) = pending {
        conn.out.reply(
            p.id,
            to_value(&PromptResponse {
                stop_reason: StopReason::Cancelled,
            }),
        );
    }
}

#[allow(clippy::too_many_lines)] // one arm per event kind
async fn event(conn: &Arc<Conn>, session: &Arc<Session>, event: Event) {
    let sid = session.id;
    let out = &conn.out;
    match event {
        Event::ItemStarted { item } => match &item.kind {
            ItemKind::ToolCall(call) => {
                let shown = translate::tool_call(call, &session.cwd, ToolCallStatus::Pending);
                {
                    let mut live = lock(&session.live);
                    live.items.insert(item.id, call.call_id.0.clone());
                    live.calls.insert(
                        call.call_id.0.clone(),
                        Call {
                            tool: call.tool.clone(),
                            title: shown.title.clone(),
                            kind: shown.kind,
                            ..Call::default()
                        },
                    );
                }
                out.update(sid, SessionUpdate::ToolCall(shown));
            }
            ItemKind::ToolResult(result) => {
                lock(&session.live)
                    .items
                    .insert(item.id, result.call_id.0.clone());
                out.update(
                    sid,
                    SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                        tool_call_id: result.call_id.0.clone(),
                        status: Some(ToolCallStatus::InProgress),
                        ..ToolCallUpdate::default()
                    }),
                );
            }
            _ => {}
        },
        Event::ItemDelta { item_id, delta } => match delta {
            ItemDelta::Text { text } => {
                lock(&session.live).streamed.insert(item_id);
                out.update(
                    sid,
                    SessionUpdate::AgentMessageChunk(ContentChunk {
                        content: ContentBlock::text(text),
                        message_id: Some(item_id.to_string()),
                    }),
                );
            }
            ItemDelta::Reasoning { text } => {
                lock(&session.live).streamed.insert(item_id);
                out.update(
                    sid,
                    SessionUpdate::AgentThoughtChunk(ContentChunk {
                        content: ContentBlock::text(text),
                        message_id: Some(item_id.to_string()),
                    }),
                );
            }
            ItemDelta::ToolOutput { text } => {
                let shown = {
                    let mut live = lock(&session.live);
                    let Some(call_id) = live.items.get(&item_id).cloned() else {
                        return;
                    };
                    let Some(call) = live.calls.get_mut(&call_id) else {
                        return;
                    };
                    call.output.push_str(&text);
                    if call.output.len() > 2 * MAX_LIVE_OUTPUT {
                        call.output = translate::tail(&call.output, MAX_LIVE_OUTPUT).to_owned();
                    }
                    (
                        call_id,
                        translate::tail(&call.output, MAX_LIVE_OUTPUT).to_owned(),
                    )
                };
                out.update(
                    sid,
                    SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                        tool_call_id: shown.0,
                        content: Some(vec![translate::text_content(shown.1)]),
                        ..ToolCallUpdate::default()
                    }),
                );
            }
            _ => {}
        },
        Event::ItemCompleted { item } => match item.kind {
            ItemKind::AssistantText { text } => {
                if !lock(&session.live).streamed.remove(&item.id) && !text.is_empty() {
                    out.update(
                        sid,
                        SessionUpdate::AgentMessageChunk(ContentChunk {
                            content: ContentBlock::text(text),
                            message_id: Some(item.id.to_string()),
                        }),
                    );
                }
            }
            ItemKind::Reasoning { text, .. } => {
                if !lock(&session.live).streamed.remove(&item.id) && !text.is_empty() {
                    out.update(
                        sid,
                        SessionUpdate::AgentThoughtChunk(ContentChunk {
                            content: ContentBlock::text(text),
                            message_id: Some(item.id.to_string()),
                        }),
                    );
                }
            }
            ItemKind::ToolCall(call) => {
                let shown = translate::tool_call(&call, &session.cwd, ToolCallStatus::Pending);
                let announced = {
                    let mut live = lock(&session.live);
                    live.items.insert(item.id, call.call_id.0.clone());
                    let announced = live.calls.contains_key(&call.call_id.0);
                    let entry = live.calls.entry(call.call_id.0.clone()).or_default();
                    entry.tool.clone_from(&call.tool);
                    entry.title.clone_from(&shown.title);
                    entry.kind = shown.kind;
                    entry.diff = shown.content.first().cloned();
                    entry.locations.clone_from(&shown.locations);
                    entry.input.clone_from(&shown.raw_input);
                    announced
                };
                if announced {
                    out.update(
                        sid,
                        SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                            tool_call_id: shown.tool_call_id,
                            title: Some(shown.title),
                            kind: Some(shown.kind),
                            content: Some(shown.content),
                            locations: Some(shown.locations),
                            raw_input: shown.raw_input,
                            ..ToolCallUpdate::default()
                        }),
                    );
                } else {
                    out.update(sid, SessionUpdate::ToolCall(shown));
                }
            }
            ItemKind::ToolResult(result) => {
                let (tool, diff) = {
                    let live = lock(&session.live);
                    live.calls
                        .get(&result.call_id.0)
                        .map(|c| (c.tool.clone(), c.diff.clone()))
                        .unwrap_or_default()
                };
                let (status, content, raw) = translate::result_parts(&tool, &result, diff);
                out.update(
                    sid,
                    SessionUpdate::ToolCallUpdate(ToolCallUpdate {
                        tool_call_id: result.call_id.0.clone(),
                        status: Some(status),
                        content: Some(content),
                        raw_output: Some(raw),
                        ..ToolCallUpdate::default()
                    }),
                );
            }
            ItemKind::ApprovalDecision(outcome) => {
                // Decided without the client (a rule, a hook, an interrupt): stop asking.
                let open = lock(&session.live).asks.remove(&outcome.approval_id);
                if let Some(id) = open {
                    conn.peer.withdraw(out, &id);
                }
            }
            _ => {}
        },
        Event::ApprovalRequested { request } => ask(conn, session, &request),
        Event::InputRequested { request } => {
            // Questions are not asked over ACP yet: the tool learns that no answer came.
            let handle = Arc::clone(&session.handle);
            tokio::spawn(async move {
                let _ = handle
                    .submit(Op::ProvideInput {
                        request_id: request.id,
                        response: InputResponse::Cancel,
                    })
                    .await;
            });
        }
        Event::TodosUpdated { todos } => out.update(sid, translate::plan(&todos)),
        Event::TokenUsage { context, .. } => out.update(
            sid,
            SessionUpdate::UsageUpdate {
                used: context.used_tokens,
                size: context.limit_tokens,
            },
        ),
        Event::ModeChanged { mode } => {
            let options = {
                let mut live = lock(&session.live);
                live.settings.mode = mode;
                live.settings.config_options()
            };
            out.update(
                sid,
                SessionUpdate::CurrentModeUpdate {
                    current_mode_id: mode.as_str().to_owned(),
                },
            );
            out.update(
                sid,
                SessionUpdate::ConfigOptionUpdate {
                    config_options: options,
                },
            );
        }
        Event::ModelChanged { model } => {
            let options = {
                let mut live = lock(&session.live);
                live.settings.model = model;
                live.settings.config_options()
            };
            out.update(
                sid,
                SessionUpdate::ConfigOptionUpdate {
                    config_options: options,
                },
            );
        }
        Event::ThinkingChanged { level } => {
            let options = {
                let mut live = lock(&session.live);
                live.settings.thinking = level;
                live.settings.config_options()
            };
            out.update(
                sid,
                SessionUpdate::ConfigOptionUpdate {
                    config_options: options,
                },
            );
        }
        Event::TitleChanged { title } => out.update(
            sid,
            SessionUpdate::SessionInfoUpdate {
                title: Some(title),
                updated_at: None,
            },
        ),
        Event::Warning { message } => {
            {
                let mut live = lock(&session.live);
                if let Some(p) = live.prompt.as_mut() {
                    if message.contains("output limit") {
                        p.hint = Some(StopReason::MaxTokens);
                    } else if message.contains("agent.max_steps") {
                        p.hint = Some(StopReason::MaxTurnRequests);
                    }
                }
            }
            conn.warn(sid, &message);
        }
        Event::TurnStarted { turn_id, .. } => {
            let cancelled = {
                let mut live = lock(&session.live);
                match live.prompt.as_mut() {
                    Some(p) => {
                        p.turn = Some(turn_id);
                        p.cancelled
                    }
                    None => false,
                }
            };
            // Cancelled before the turn began: stop it now.
            if cancelled {
                let _ = session.handle.submit(Op::Interrupt).await;
            }
        }
        Event::TurnCompleted {
            turn_id,
            status,
            error,
            ..
        } => {
            let pending = {
                let mut live = lock(&session.live);
                let asks: Vec<RequestId> = live.asks.drain().map(|(_, id)| id).collect();
                for id in &asks {
                    conn.peer.withdraw(out, id);
                }
                live.calls.clear();
                live.items.clear();
                live.streamed.clear();
                match &live.prompt {
                    Some(p) if p.turn.is_none_or(|t| t == turn_id) => live.prompt.take(),
                    _ => None,
                }
            };
            let Some(p) = pending else { return };
            let reply = if p.cancelled || status == TurnStatus::Interrupted {
                to_value(&PromptResponse {
                    stop_reason: StopReason::Cancelled,
                })
            } else if status == TurnStatus::Failed {
                Err(error.as_ref().map_or_else(
                    || self::error(codes::INTERNAL_ERROR, "the turn failed"),
                    agent_error,
                ))
            } else {
                to_value(&PromptResponse {
                    stop_reason: p.hint.unwrap_or(StopReason::EndTurn),
                })
            };
            out.reply(p.id, reply);
        }
        other => {
            tracing::debug!(session = %sid, "not forwarded: {:?}", std::mem::discriminant(&other));
        }
    }
}

/// The permission options, in the order clients show them.
fn permission_options() -> Vec<PermissionOption> {
    [
        ("allow_once", "Allow", "allow_once"),
        ("allow_always", "Allow for this session", "allow_always"),
        ("reject_once", "Deny", "reject_once"),
        ("reject_always", "Deny for this session", "reject_always"),
    ]
    .into_iter()
    .map(|(id, name, kind)| PermissionOption {
        option_id: id.to_owned(),
        name: name.to_owned(),
        kind: kind.to_owned(),
    })
    .collect()
}

/// Asks the client, or denies at once what the user rejected for the session.
fn ask(conn: &Arc<Conn>, session: &Arc<Session>, request: &ApprovalRequest) {
    let rule = request
        .prompt
        .suggested_rules
        .first()
        .cloned()
        .unwrap_or_else(|| request.prompt.tool.clone());
    let approval_id = request.approval_id;
    let handle = Arc::clone(&session.handle);
    let (rejected, tool_call) = {
        let live = lock(&session.live);
        let rejected = live.rejected.contains(&rule);
        let call = live.calls.get(&request.call_id.0);
        let mut content: Vec<ToolCallContent> =
            call.and_then(|c| c.diff.clone()).into_iter().collect();
        if content.is_empty() {
            let text = match &request.prompt.detail {
                ApprovalDetail::Command { command, .. } => Some(format!("```sh\n{command}\n```")),
                ApprovalDetail::FileChange { diff, .. } => Some(format!("```diff\n{diff}\n```")),
                ApprovalDetail::Fetch { url } => Some(url.clone()),
                _ => None,
            };
            content.extend(text.map(translate::text_content));
        }
        content.push(translate::text_content(format!(
            "{} ({})",
            request.prompt.summary, request.prompt.reason
        )));
        let update = ToolCallUpdate {
            tool_call_id: request.call_id.0.clone(),
            title: Some(call.map_or_else(|| request.prompt.summary.clone(), |c| c.title.clone())),
            kind: Some(call.map_or(ToolKind::Other, |c| c.kind)),
            status: Some(ToolCallStatus::Pending),
            content: Some(content),
            locations: call.map(|c| c.locations.clone()).filter(|l| !l.is_empty()),
            raw_input: call.and_then(|c| c.input.clone()),
            raw_output: None,
        };
        (rejected, update)
    };
    if rejected {
        tokio::spawn(async move {
            let _ = handle
                .submit(Op::Approve {
                    approval_id,
                    decision: ApprovalDecision::Deny {
                        note: Some("the user denied this for the rest of the session".to_owned()),
                    },
                })
                .await;
        });
        return;
    }
    let params = RequestPermissionRequest {
        session_id: session.id.to_string(),
        tool_call,
        options: permission_options(),
    };
    let Ok(params) = serde_json::to_value(&params) else {
        return;
    };
    let (id, answer) = conn
        .peer
        .request(&conn.out, names::SESSION_REQUEST_PERMISSION, params);
    lock(&session.live).asks.insert(approval_id, id);
    let live = Arc::clone(&session.live);
    tokio::spawn(async move {
        let Ok(answer) = answer.await else { return };
        // Withdrawn meanwhile (cancel, turn over): a late answer changes nothing.
        if lock(&live).asks.remove(&approval_id).is_none() {
            return;
        }
        let option = answer
            .ok()
            .and_then(|v| serde_json::from_value::<RequestPermissionResponse>(v).ok())
            .and_then(|r| match r.outcome {
                PermissionOutcome::Selected { option_id } => Some(option_id),
                PermissionOutcome::Cancelled => None,
            });
        let decision = match option.as_deref() {
            Some("allow_once") => ApprovalDecision::AllowOnce,
            Some("allow_always") => ApprovalDecision::AllowSession { rule },
            Some("reject_always") => {
                lock(&live).rejected.insert(rule);
                ApprovalDecision::Deny { note: None }
            }
            _ => ApprovalDecision::Deny { note: None },
        };
        if let Err(e) = handle
            .submit(Op::Approve {
                approval_id,
                decision,
            })
            .await
        {
            tracing::debug!("an answer from the client was not taken: {}", e.message);
        }
    });
}
