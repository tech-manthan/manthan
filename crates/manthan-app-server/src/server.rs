//! The server loop: one [`AppServer`] per process, any number of connections.
//!
//! Per connection, one task reads and writes the [`Connection`]; requests go to a worker that
//! runs them one after another in arrival order (`thread/list` and `thread/read` run on their
//! own, so `$/cancelRequest` can stop them); each open thread has a forwarder that turns the
//! thread's events into `thread/event` notifications and, for clients that asked for them,
//! `approval/request` and `input/request` server requests.
//!
//! Output is queued per connection. Responses always go through; events count against
//! `max_queued_events`, and a client that falls further behind is cut off with
//! `shutting_down` rather than slowing the agent down.
//!
//! Threads are shared by the whole server: a thread is open on at most one connection. A
//! second connection resuming an open, idle thread takes it over (the first gets a warning
//! event that starts with `thread_closed:`); resuming one whose turn runs is refused with
//! `turn_in_progress`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use futures::StreamExt as _;
use futures::stream::BoxStream;
use manthan_agent_core::config::AppServerConfig;
use manthan_agent_core::{Agent, ThreadHandle, ThreadOptions};
use manthan_agent_protocol::{
    AgentError, ApprovalDecision, ApprovalId, Clock, Event, EventEnvelope, InputRequestId,
    InputResponse, ItemKind, ModelRef, Op, PermissionMode, Thread, ThreadId,
};
use manthan_store::{ProjectKey, SessionFilter, SessionStore, StoreError, TranscriptStore};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::PROTOCOL_VERSION;
use crate::history::{thread_of, turns_of};
use crate::jsonrpc::{ErrorCode, ErrorObject, Message, RequestId};
use crate::methods::{
    Ack, ApprovalRequestParams, ApprovalRequestResult, CancelParams, ClientCapabilities,
    InitializeParams, InitializeResult, InputRequestParams, InputRequestResult, PeerInfo,
    ThreadForkParams, ThreadIdParams, ThreadListParams, ThreadListResult, ThreadOpParams,
    ThreadOpened, ThreadParams, ThreadReadResult, ThreadResumeParams, ThreadStartParams,
    TurnInputParams, names,
};
use crate::transport::{Connection, TransportError};

/// How long a newly opened thread may take to send its `thread_started` event.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(30);
/// `thread/list` without a limit.
const DEFAULT_LIST_LIMIT: u32 = 50;
/// The most `thread/list` returns.
const MAX_LIST_LIMIT: u32 = 1_000;
/// The start of the warning a connection gets when another one takes its thread over.
pub const THREAD_CLOSED_WARNING: &str = "thread_closed:";

/// Per-connection limits (`[app_server]` in `config.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Most open threads per connection.
    pub max_threads_per_connection: usize,
    /// Events queued per connection before the client is cut off.
    pub max_queued_events: usize,
    /// How long a newly opened thread may take to send its `thread_started` event.
    pub open_timeout: Duration,
}

impl From<&AppServerConfig> for Limits {
    fn from(config: &AppServerConfig) -> Self {
        Self {
            max_threads_per_connection: usize::try_from(config.max_threads_per_connection)
                .unwrap_or(usize::MAX)
                .max(1),
            max_queued_events: usize::try_from(config.max_queued_events)
                .unwrap_or(usize::MAX)
                .max(1),
            open_timeout: OPEN_TIMEOUT,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::from(&AppServerConfig::default())
    }
}

/// What a thread gets when `thread/start`, `thread/resume` or `thread/fork` leave a field out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadDefaults {
    /// Model (`None`: the client must name one).
    pub model: Option<ModelRef>,
    /// Starting mode.
    pub mode: PermissionMode,
}

/// Everything the server uses.
#[derive(Clone)]
pub struct AppServerDeps {
    /// The engine.
    pub agent: Arc<dyn Agent>,
    /// Session index (`thread/list`, `thread/read`).
    pub sessions: Arc<dyn SessionStore>,
    /// Transcripts (`thread/read`).
    pub transcripts: Arc<dyn TranscriptStore>,
    /// Time source (for the server's own events).
    pub clock: Arc<dyn Clock>,
    /// Defaults for new threads.
    pub defaults: ThreadDefaults,
    /// The Manthan home, shown in `initialize`.
    pub home: PathBuf,
    /// The server's name and version, sent in `initialize`.
    pub server_info: PeerInfo,
    /// Limits.
    pub limits: Limits,
}

/// The app-server. Clones share the same threads.
#[derive(Clone)]
pub struct AppServer {
    shared: Arc<Shared>,
}

struct Shared {
    deps: AppServerDeps,
    threads: Mutex<HashMap<ThreadId, Open>>,
    /// Opening a thread (start, resume, fork, take-over) runs one at a time.
    opening: tokio::sync::Mutex<()>,
    next_connection: AtomicU64,
}

/// A thread open on some connection.
struct Open {
    handle: Arc<dyn ThreadHandle>,
    owner: u64,
    owner_out: Outbox,
    live: Arc<Mutex<Live>>,
    forwarder: CancellationToken,
    gate: Arc<tokio::sync::Mutex<()>>,
}

/// What the forwarder learns from a thread's events.
struct Live {
    thread: Thread,
    running: bool,
    last_seq: Option<u64>,
    /// Server requests waiting for the client, by what they ask.
    prompts: HashMap<Prompt, RequestId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Prompt {
    Approval(ApprovalId),
    Input(InputRequestId),
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One outgoing message.
struct Outgoing {
    message: Message,
    /// Counts against the event limit.
    event: bool,
    /// The connection ends after this message.
    last: bool,
}

/// A connection's output queue.
#[derive(Clone)]
struct Outbox {
    tx: mpsc::UnboundedSender<Outgoing>,
    queued: Arc<AtomicUsize>,
    max: usize,
    overflow: CancellationToken,
}

impl Outbox {
    fn new(max: usize) -> (Self, mpsc::UnboundedReceiver<Outgoing>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                tx,
                queued: Arc::new(AtomicUsize::new(0)),
                max,
                overflow: CancellationToken::new(),
            },
            rx,
        )
    }

    fn send(&self, message: Message) {
        let _ = self.tx.send(Outgoing {
            message,
            event: false,
            last: false,
        });
    }

    fn send_last(&self, message: Message) {
        let _ = self.tx.send(Outgoing {
            message,
            event: false,
            last: true,
        });
    }

    /// Queues an event, or cuts the client off if too many wait.
    fn event(&self, message: Message) {
        if self.overflow.is_cancelled() {
            return;
        }
        if self.queued.fetch_add(1, Ordering::SeqCst) >= self.max {
            self.overflow.cancel();
            return;
        }
        let _ = self.tx.send(Outgoing {
            message,
            event: true,
            last: false,
        });
    }

    fn reply(&self, id: RequestId, result: Result<Value, ErrorObject>) {
        self.send(match result {
            Ok(value) => Message::response(id, value),
            Err(error) => Message::error(Some(id), error),
        });
    }
}

/// Server requests waiting for the client's answer.
#[derive(Default)]
struct Peer {
    next: AtomicU64,
    pending: Mutex<HashMap<RequestId, oneshot::Sender<Result<Value, ErrorObject>>>>,
}

impl Peer {
    fn request(
        &self,
        out: &Outbox,
        method: &str,
        params: Value,
    ) -> (RequestId, oneshot::Receiver<Result<Value, ErrorObject>>) {
        let n = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let id = RequestId::Text(format!("srv-{n}"));
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), tx);
        out.send(Message::request(id.clone(), method, params));
        (id, rx)
    }

    /// The client answered; an answer to nothing (late, or withdrawn) is ignored.
    fn answer(&self, id: &RequestId, answer: Result<Value, ErrorObject>) {
        if let Some(tx) = lock(&self.pending).remove(id) {
            let _ = tx.send(answer);
        }
    }

    fn withdraw(&self, id: &RequestId) {
        lock(&self.pending).remove(id);
    }
}

/// Where the handshake is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Waiting for `initialize`.
    New,
    /// `initialize` answered, waiting for `initialized`; requests are held.
    Answered,
    /// Running.
    Ready,
}

/// One connection's state, shared by its tasks.
struct Conn {
    id: u64,
    server: Arc<Shared>,
    out: Outbox,
    peer: Peer,
    capabilities: OnceLock<(ClientCapabilities, HashSet<String>)>,
    /// `thread/list` and `thread/read` in flight, by request id.
    cancellable: Mutex<HashMap<RequestId, tokio::task::AbortHandle>>,
    /// `shutdown` was answered: refuse new requests.
    closing: CancellationToken,
}

type Reply = Result<Value, ErrorObject>;

fn error(code: ErrorCode, message: impl Into<String>) -> ErrorObject {
    code.with(message)
}

fn agent_error(e: &AgentError) -> ErrorObject {
    ErrorObject {
        code: ErrorCode::AgentError.code(),
        message: e.message.clone(),
        data: Some(json!({ "agent_code": e.code })),
    }
}

fn storage_error(e: &StoreError) -> ErrorObject {
    ErrorObject {
        code: ErrorCode::AgentError.code(),
        message: e.to_string(),
        data: Some(json!({ "agent_code": "storage" })),
    }
}

fn config_error(message: impl Into<String>) -> ErrorObject {
    ErrorObject {
        code: ErrorCode::AgentError.code(),
        message: message.into(),
        data: Some(json!({ "agent_code": "config" })),
    }
}

fn invalid_params(path: &str, message: impl Into<String>) -> ErrorObject {
    ErrorObject {
        code: ErrorCode::InvalidParams.code(),
        message: message.into(),
        data: Some(json!({ "path": path })),
    }
}

/// Reads `params` as `T`; on failure says which field is wrong.
fn params<T: DeserializeOwned>(params: Option<Value>) -> Result<T, ErrorObject> {
    let value = params.unwrap_or_else(|| json!({}));
    serde_path_to_error::deserialize(value).map_err(|e| {
        let path = e.path().to_string();
        let mut path = if path == "." { String::new() } else { path };
        let message = e.inner().to_string();
        // A missing field is reported at its parent; name the field itself.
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
    serde_json::to_value(value).map_err(|e| error(ErrorCode::InternalError, e.to_string()))
}

fn ack() -> Reply {
    to_value(&Ack {})
}

/// The git work tree containing `cwd`, else `cwd`.
fn project_root(cwd: &Path) -> PathBuf {
    cwd.ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd)
        .to_path_buf()
}

fn major(version: &str) -> &str {
    version.split('.').next().unwrap_or(version)
}

impl AppServer {
    /// A server over `deps`.
    #[must_use]
    pub fn new(deps: AppServerDeps) -> Self {
        Self {
            shared: Arc::new(Shared {
                deps,
                threads: Mutex::new(HashMap::new()),
                opening: tokio::sync::Mutex::new(()),
                next_connection: AtomicU64::new(0),
            }),
        }
    }

    /// Threads open on any connection.
    #[must_use]
    pub fn open_threads(&self) -> Vec<ThreadId> {
        lock(&self.shared.threads).keys().copied().collect()
    }

    /// Closes every open thread (a running turn is interrupted, transcripts flushed).
    pub async fn close_all(&self) {
        let all: Vec<Open> = lock(&self.shared.threads).drain().map(|(_, o)| o).collect();
        close(all).await;
    }

    /// Serves one connection until the client shuts it down or goes away. The connection's
    /// threads are closed before this returns.
    #[allow(clippy::too_many_lines)] // one loop over the three sources of work
    pub async fn serve_connection<C: Connection>(&self, mut connection: C) {
        let id = self.shared.next_connection.fetch_add(1, Ordering::SeqCst) + 1;
        let (out, mut outgoing) = Outbox::new(self.shared.deps.limits.max_queued_events);
        let conn = Arc::new(Conn {
            id,
            server: Arc::clone(&self.shared),
            out,
            peer: Peer::default(),
            capabilities: OnceLock::new(),
            cancellable: Mutex::new(HashMap::new()),
            closing: CancellationToken::new(),
        });
        let (work, work_rx) = mpsc::unbounded_channel();
        let worker = tokio::spawn(run_worker(Arc::clone(&conn), work_rx));
        let mut phase = Phase::New;
        let mut held: Vec<(RequestId, String, Option<Value>)> = Vec::new();
        loop {
            tokio::select! {
                biased;
                () = conn.out.overflow.cancelled() => {
                    let mut e = error(
                        ErrorCode::ShuttingDown,
                        "the client fell too far behind; the connection is closed",
                    );
                    e.data = Some(json!({ "reason": "too many queued events" }));
                    let _ = connection.send(&Message::error(None, e)).await;
                    break;
                }
                next = outgoing.recv() => {
                    let Some(next) = next else { break };
                    if next.event {
                        conn.out.queued.fetch_sub(1, Ordering::SeqCst);
                    }
                    // A client that stops reading must not hold the loop: past the event
                    // limit the connection ends even in the middle of a send.
                    let sent = tokio::select! {
                        sent = connection.send(&next.message) => sent.is_ok(),
                        () = conn.out.overflow.cancelled() => false,
                    };
                    if !sent || next.last {
                        break;
                    }
                }
                incoming = connection.recv() => match incoming {
                    Ok(message) => {
                        conn.incoming(message, &mut phase, &mut held, &work);
                    }
                    Err(e) => {
                        let answer = match &e {
                            TransportError::Parse(m) => Some(Message::error(
                                None,
                                error(ErrorCode::ParseError, format!("not JSON: {m}")),
                            )),
                            TransportError::TooLong => Some(Message::error(
                                None,
                                error(ErrorCode::ParseError, e.to_string()),
                            )),
                            TransportError::Invalid { id, message } => Some(Message::error(
                                id.clone(),
                                error(ErrorCode::InvalidRequest, message.clone()),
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
        for (_, task) in lock(&conn.cancellable).drain() {
            task.abort();
        }
        let owned = conn.server.take_owned(conn.id);
        close(owned).await;
        lock(&conn.peer.pending).clear();
    }
}

impl Shared {
    fn owned_count_locked(threads: &HashMap<ThreadId, Open>, owner: u64) -> usize {
        threads.values().filter(|o| o.owner == owner).count()
    }

    fn take_owned(&self, owner: u64) -> Vec<Open> {
        let mut threads = lock(&self.threads);
        let ids: Vec<ThreadId> = threads
            .iter()
            .filter(|(_, o)| o.owner == owner)
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| threads.remove(&id))
            .collect()
    }

    fn owned_count(&self, owner: u64) -> usize {
        Self::owned_count_locked(&lock(&self.threads), owner)
    }
}

/// Stops forwarding and shuts the threads down.
async fn close(threads: Vec<Open>) {
    let closing = threads.into_iter().map(|open| async move {
        open.forwarder.cancel();
        if let Err(e) = open.handle.shutdown().await {
            tracing::warn!(thread = %open.handle.id(), "closing a thread failed: {e}");
        }
    });
    futures::future::join_all(closing).await;
}

async fn run_worker(
    conn: Arc<Conn>,
    mut work: mpsc::UnboundedReceiver<(RequestId, String, Option<Value>)>,
) {
    while let Some((id, method, params)) = work.recv().await {
        conn.handle(id, &method, params).await;
    }
}

impl Conn {
    fn deps(&self) -> &AppServerDeps {
        &self.server.deps
    }

    fn incoming(
        self: &Arc<Self>,
        message: Message,
        phase: &mut Phase,
        held: &mut Vec<(RequestId, String, Option<Value>)>,
        work: &mpsc::UnboundedSender<(RequestId, String, Option<Value>)>,
    ) {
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
            Message::Notification { method, params, .. } => match method.as_str() {
                names::INITIALIZED if *phase == Phase::Answered => {
                    *phase = Phase::Ready;
                    for (id, method, params) in held.drain(..) {
                        self.route(id, method, params, work);
                    }
                }
                names::CANCEL_REQUEST => match self::params::<CancelParams>(params) {
                    Ok(cancel) => self.cancel(&cancel.id),
                    Err(e) => tracing::debug!("bad $/cancelRequest: {}", e.message),
                },
                // Unknown notifications are ignored (JSON-RPC 2.0).
                _ => {}
            },
            Message::Request {
                id, method, params, ..
            } => {
                if method == names::INITIALIZE {
                    if *phase == Phase::New {
                        if self.initialize(id, params) {
                            *phase = Phase::Answered;
                        }
                    } else {
                        self.out.reply(
                            id,
                            Err(error(ErrorCode::InvalidRequest, "already initialized")),
                        );
                    }
                    return;
                }
                match phase {
                    Phase::New => self.out.reply(
                        id,
                        Err(error(ErrorCode::NotInitialized, "send initialize first")),
                    ),
                    Phase::Answered => held.push((id, method, params)),
                    Phase::Ready => self.route(id, method, params, work),
                }
            }
        }
    }

    fn route(
        self: &Arc<Self>,
        id: RequestId,
        method: String,
        params: Option<Value>,
        work: &mpsc::UnboundedSender<(RequestId, String, Option<Value>)>,
    ) {
        if self.closing.is_cancelled() {
            self.out.reply(
                id,
                Err(error(
                    ErrorCode::ShuttingDown,
                    "the connection is shutting down",
                )),
            );
            return;
        }
        if method == names::THREAD_LIST || method == names::THREAD_READ {
            self.spawn_cancellable(id, method, params);
            return;
        }
        let _ = work.send((id, method, params));
    }

    fn spawn_cancellable(self: &Arc<Self>, id: RequestId, method: String, params: Option<Value>) {
        let conn = Arc::clone(self);
        let task_id = id.clone();
        // Held until the task is in the map, so a quick finish cannot miss its entry.
        let mut map = lock(&self.cancellable);
        let task = tokio::spawn(async move {
            let reply = if method == names::THREAD_LIST {
                conn.thread_list(params).await
            } else {
                conn.thread_read(params).await
            };
            if lock(&conn.cancellable).remove(&task_id).is_some() {
                conn.out.reply(task_id, reply);
            }
        });
        map.insert(id, task.abort_handle());
    }

    fn cancel(&self, id: &RequestId) {
        let task = lock(&self.cancellable).remove(id);
        if let Some(task) = task {
            task.abort();
            self.out.reply(
                id.clone(),
                Err(error(
                    ErrorCode::RequestCancelled,
                    "cancelled by the client",
                )),
            );
        }
    }

    /// Answers `initialize`; `true` when the handshake may go on.
    fn initialize(&self, id: RequestId, raw: Option<Value>) -> bool {
        let p: InitializeParams = match params(raw) {
            Ok(p) => p,
            Err(e) => {
                self.out.reply(id, Err(e));
                return false;
            }
        };
        if major(&p.protocol_version) != major(PROTOCOL_VERSION) {
            let mut e = error(
                ErrorCode::UnsupportedVersion,
                format!(
                    "this server speaks protocol {PROTOCOL_VERSION}; the client speaks {}",
                    p.protocol_version
                ),
            );
            e.data = Some(json!({ "server": PROTOCOL_VERSION }));
            self.out.reply(id, Err(e));
            return false;
        }
        tracing::debug!(client = %p.client_info.name, version = %p.client_info.version, "client connected");
        let opt_out = p.capabilities.opt_out_events.iter().cloned().collect();
        let _ = self.capabilities.set((p.capabilities, opt_out));
        let result = InitializeResult {
            server_info: self.deps().server_info.clone(),
            protocol_version: PROTOCOL_VERSION.to_owned(),
            home: self.deps().home.clone(),
        };
        self.out.reply(id, to_value(&result));
        true
    }

    fn capabilities(&self) -> (bool, bool) {
        self.capabilities
            .get()
            .map_or((false, false), |(c, _)| (c.approvals, c.input_requests))
    }

    fn opted_out(&self, kind: &str) -> bool {
        self.capabilities
            .get()
            .is_some_and(|(_, set)| set.contains(kind))
    }

    async fn handle(self: &Arc<Self>, id: RequestId, method: &str, raw: Option<Value>) {
        let reply = match method {
            names::THREAD_START | names::THREAD_RESUME | names::THREAD_FORK => {
                let opened = match method {
                    names::THREAD_START => self.thread_start(raw).await,
                    names::THREAD_RESUME => self.thread_resume(raw).await,
                    _ => self.thread_fork(raw).await,
                };
                match opened {
                    Ok((value, forwarder)) => {
                        // The answer is queued before the thread's first event.
                        self.out.reply(id, Ok(value));
                        if let Some(forwarder) = forwarder {
                            tokio::spawn(forwarder.run());
                        }
                    }
                    Err(e) => self.out.reply(id, Err(e)),
                }
                return;
            }
            names::THREAD_CLOSE => self.thread_close(raw).await,
            names::TURN_START | names::TURN_STEER => {
                let p: TurnInputParams = match params(raw) {
                    Ok(p) => p,
                    Err(e) => return self.out.reply(id, Err(e)),
                };
                let op = if method == names::TURN_START {
                    Op::StartTurn { input: p.input }
                } else {
                    Op::Steer { input: p.input }
                };
                return self.submit(id, p.thread_id, op).await;
            }
            names::TURN_INTERRUPT => {
                let p: ThreadIdParams = match params(raw) {
                    Ok(p) => p,
                    Err(e) => return self.out.reply(id, Err(e)),
                };
                return self.submit(id, p.thread_id, Op::Interrupt).await;
            }
            names::THREAD_OP => {
                let p: ThreadOpParams = match params(raw) {
                    Ok(p) => p,
                    Err(e) => return self.out.reply(id, Err(e)),
                };
                return self.submit(id, p.thread_id, p.op).await;
            }
            names::SHUTDOWN => {
                self.closing.cancel();
                let owned = self.server.take_owned(self.id);
                close(owned).await;
                let message = match ack() {
                    Ok(v) => Message::response(id, v),
                    Err(e) => Message::error(Some(id), e),
                };
                self.out.send_last(message);
                return;
            }
            other => Err(error(
                ErrorCode::MethodNotFound,
                format!("no method {other}"),
            )),
        };
        self.out.reply(id, reply);
    }

    /// Thread options from the client's params and the server's defaults.
    fn options(&self, p: ThreadParams) -> Result<ThreadOptions, ErrorObject> {
        if !p.cwd.is_absolute() {
            return Err(invalid_params("cwd", "cwd must be an absolute path"));
        }
        if !p.cwd.is_dir() {
            return Err(invalid_params("cwd", "cwd is not a directory"));
        }
        let project_root = match p.project_root {
            Some(root) if !root.is_absolute() => {
                return Err(invalid_params(
                    "project_root",
                    "project_root must be an absolute path",
                ));
            }
            Some(root) => root,
            None => project_root(&p.cwd),
        };
        if p.sandbox.is_some() {
            return Err(config_error(
                "this agent cannot apply a sandbox policy from the client yet; leave `sandbox` out",
            ));
        }
        let model = p
            .model
            .or_else(|| self.deps().defaults.model.clone())
            .ok_or_else(|| {
                config_error(
                    "no model selected: pass `model`, or set `model` in config.toml on the server",
                )
            })?;
        Ok(ThreadOptions {
            cwd: p.cwd,
            project_root,
            model,
            mode: p.mode.unwrap_or(self.deps().defaults.mode),
        })
    }

    fn check_limit(&self) -> Result<(), ErrorObject> {
        let max = self.deps().limits.max_threads_per_connection;
        if self.server.owned_count(self.id) >= max {
            return Err(error(
                ErrorCode::InvalidRequest,
                format!(
                    "this connection already has {max} open threads \
                     (app_server.max_threads_per_connection); close one first"
                ),
            ));
        }
        Ok(())
    }

    async fn thread_start(self: &Arc<Self>, raw: Option<Value>) -> Result<Opened, ErrorObject> {
        let p: ThreadStartParams = params(raw)?;
        let options = self.options(p.options)?;
        let _opening = self.server.opening.lock().await;
        self.check_limit()?;
        let handle = self
            .deps()
            .agent
            .start_thread(options)
            .await
            .map_err(|e| agent_error(&e))?;
        self.register(handle).await
    }

    async fn thread_resume(self: &Arc<Self>, raw: Option<Value>) -> Result<Opened, ErrorObject> {
        let p: ThreadResumeParams = params(raw)?;
        let _opening = self.server.opening.lock().await;
        if let Some(opened) = self.take_over(p.thread_id) {
            return opened;
        }
        let options = self.options(p.options)?;
        self.check_limit()?;
        self.require_stored(p.thread_id).await?;
        let handle = self
            .deps()
            .agent
            .resume_thread(p.thread_id, options)
            .await
            .map_err(|e| agent_error(&e))?;
        self.register(handle).await
    }

    async fn thread_fork(self: &Arc<Self>, raw: Option<Value>) -> Result<Opened, ErrorObject> {
        let p: ThreadForkParams = params(raw)?;
        let _opening = self.server.opening.lock().await;
        let source = p.fork.thread_id;
        let running = lock(&self.server.threads)
            .get(&source)
            .is_some_and(|o| lock(&o.live).running);
        if running {
            return Err(error(
                ErrorCode::TurnInProgress,
                "a turn of that thread is running; fork it after the turn ends",
            ));
        }
        let options = self.options(p.options)?;
        self.check_limit()?;
        self.require_stored(source).await?;
        let handle = self
            .deps()
            .agent
            .fork_thread(p.fork, options)
            .await
            .map_err(|e| agent_error(&e))?;
        self.register(handle).await
    }

    async fn require_stored(&self, id: ThreadId) -> Result<(), ErrorObject> {
        match self.deps().sessions.get(id).await {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(error(ErrorCode::ThreadNotFound, format!("no thread {id}"))),
            Err(e) => Err(storage_error(&e)),
        }
    }

    /// `thread/resume` of a thread that is open already: here (answer again), elsewhere and
    /// idle (take it over), elsewhere and running (refuse). `None`: it is not open.
    fn take_over(self: &Arc<Self>, id: ThreadId) -> Option<Result<Opened, ErrorObject>> {
        let mut threads = lock(&self.server.threads);
        let owned = Shared::owned_count_locked(&threads, self.id);
        let open = threads.get_mut(&id)?;
        if open.owner == self.id {
            let thread = lock(&open.live).thread.clone();
            return Some(to_value(&ThreadOpened { thread }).map(|v| (v, None)));
        }
        if lock(&open.live).running {
            return Some(Err(error(
                ErrorCode::TurnInProgress,
                "a turn of this thread is running on another connection",
            )));
        }
        if owned >= self.deps().limits.max_threads_per_connection {
            return Some(self.check_limit().map(|()| (Value::Null, None)));
        }
        open.forwarder.cancel();
        let (thread, seq) = {
            let mut live = lock(&open.live);
            for (_, request) in live.prompts.drain() {
                open.owner_out.send(Message::notification(
                    names::CANCEL_REQUEST,
                    json!({ "id": request }),
                ));
            }
            (live.thread.clone(), live.last_seq.unwrap_or(0))
        };
        let warning = EventEnvelope {
            thread_id: id,
            seq,
            at: self.deps().clock.now(),
            event: Event::Warning {
                message: format!(
                    "{THREAD_CLOSED_WARNING} another client opened this thread; it is closed here"
                ),
            },
        };
        if let Ok(params) = serde_json::to_value(&warning) {
            open.owner_out
                .send(Message::notification(names::THREAD_EVENT, params));
        }
        let token = CancellationToken::new();
        open.owner = self.id;
        open.owner_out = self.out.clone();
        open.forwarder = token.clone();
        let forwarder = Forwarder {
            conn: Arc::clone(self),
            events: open.handle.subscribe(),
            handle: Arc::clone(&open.handle),
            first: None,
            live: Arc::clone(&open.live),
            gate: Arc::clone(&open.gate),
            token,
        };
        drop(threads);
        Some(to_value(&ThreadOpened { thread }).map(|v| (v, Some(forwarder))))
    }

    /// Subscribes to a new handle, waits for its `thread_started` and records the thread; its
    /// forwarder starts once the answer is queued.
    async fn register(
        self: &Arc<Self>,
        handle: Arc<dyn ThreadHandle>,
    ) -> Result<Opened, ErrorObject> {
        let mut events = handle.subscribe();
        let Ok(Some(first)) =
            tokio::time::timeout(self.deps().limits.open_timeout, events.next()).await
        else {
            let _ = handle.shutdown().await;
            return Err(error(
                ErrorCode::InternalError,
                "the thread did not start (no thread_started event)",
            ));
        };
        let Event::ThreadStarted { thread } = &first.event else {
            let _ = handle.shutdown().await;
            return Err(error(
                ErrorCode::InternalError,
                "the thread's first event was not thread_started",
            ));
        };
        let thread = thread.clone();
        let live = Arc::new(Mutex::new(Live {
            thread: thread.clone(),
            running: false,
            last_seq: None,
            prompts: HashMap::new(),
        }));
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        let token = CancellationToken::new();
        let previous = lock(&self.server.threads).insert(
            thread.id,
            Open {
                handle: Arc::clone(&handle),
                owner: self.id,
                owner_out: self.out.clone(),
                live: Arc::clone(&live),
                forwarder: token.clone(),
                gate: Arc::clone(&gate),
            },
        );
        if let Some(previous) = previous {
            // The agent handed out a thread that is open already: one forwarder only.
            previous.forwarder.cancel();
        }
        let forwarder = Forwarder {
            conn: Arc::clone(self),
            handle,
            events,
            first: Some(first),
            live,
            gate,
            token,
        };
        Ok((to_value(&ThreadOpened { thread })?, Some(forwarder)))
    }

    /// The handle of a thread open on this connection.
    fn owned(&self, id: ThreadId) -> Result<Owned, ErrorObject> {
        let threads = lock(&self.server.threads);
        match threads.get(&id) {
            Some(open) if open.owner == self.id => Ok((
                Arc::clone(&open.handle),
                Arc::clone(&open.live),
                Arc::clone(&open.gate),
            )),
            _ => Err(error(
                ErrorCode::ThreadNotFound,
                format!("thread {id} is not open on this connection"),
            )),
        }
    }

    /// Submits `op` and answers; events the op causes wait until the answer is queued.
    async fn submit(&self, id: RequestId, thread: ThreadId, op: Op) {
        let (handle, live, gate) = match self.owned(thread) {
            Ok(found) => found,
            Err(e) => return self.out.reply(id, Err(e)),
        };
        if matches!(op, Op::Rewind { .. }) && lock(&live).running {
            return self.out.reply(
                id,
                Err(error(
                    ErrorCode::TurnInProgress,
                    "a turn is running; rewind after it ends",
                )),
            );
        }
        let _gate = gate.lock().await;
        let reply = match handle.submit(op).await {
            Ok(()) => ack(),
            Err(e) => Err(agent_error(&e)),
        };
        self.out.reply(id, reply);
    }

    async fn thread_close(&self, raw: Option<Value>) -> Reply {
        let p: ThreadIdParams = params(raw)?;
        self.owned(p.thread_id)?;
        let open = lock(&self.server.threads).remove(&p.thread_id);
        if let Some(open) = open {
            withdraw_all(self, &open.live);
            close(vec![open]).await;
        }
        ack()
    }

    async fn thread_list(&self, raw: Option<Value>) -> Reply {
        let p: ThreadListParams = params(raw)?;
        let limit = match p.limit {
            0 => DEFAULT_LIST_LIMIT,
            n => n.min(MAX_LIST_LIMIT),
        };
        let filter = SessionFilter {
            project: p.project_root.as_deref().map(ProjectKey::for_root),
            updated_before: None,
            limit,
        };
        let sessions = &self.deps().sessions;
        let threads = match p.query.as_deref().map(str::trim) {
            Some(query) if !query.is_empty() => {
                let hits = sessions
                    .search(query, filter)
                    .await
                    .map_err(|e| storage_error(&e))?;
                let mut seen = HashSet::new();
                hits.into_iter()
                    .filter(|h| seen.insert(h.session.id))
                    .map(|h| thread_of(&h.session))
                    .collect()
            }
            _ => sessions
                .list(filter)
                .await
                .map_err(|e| storage_error(&e))?
                .iter()
                .map(thread_of)
                .collect(),
        };
        to_value(&ThreadListResult { threads })
    }

    async fn thread_read(&self, raw: Option<Value>) -> Reply {
        let p: ThreadIdParams = params(raw)?;
        let meta = self
            .deps()
            .sessions
            .get(p.thread_id)
            .await
            .map_err(|e| storage_error(&e))?
            .ok_or_else(|| {
                error(
                    ErrorCode::ThreadNotFound,
                    format!("no thread {}", p.thread_id),
                )
            })?;
        let entries = match self.deps().transcripts.load(p.thread_id).await {
            Ok(entries) => entries,
            Err(StoreError::NotFound(_)) => Vec::new(),
            Err(e) => return Err(storage_error(&e)),
        };
        let thread = thread_of(&meta);
        let turns = turns_of(&thread, entries);
        to_value(&ThreadReadResult { thread, turns })
    }
}

/// A thread open on the asking connection: its handle, what its forwarder knows, its gate.
type Owned = (
    Arc<dyn ThreadHandle>,
    Arc<Mutex<Live>>,
    Arc<tokio::sync::Mutex<()>>,
);

/// What `thread/start`, `thread/resume` and `thread/fork` produce: the answer, and the
/// forwarder to start once it is queued (none when the thread was open here already).
type Opened = (Value, Option<Forwarder>);

/// Withdraws every server request of a thread (its turn ended, or it closed).
fn withdraw_all(conn: &Conn, live: &Mutex<Live>) {
    let prompts: Vec<RequestId> = lock(live).prompts.drain().map(|(_, id)| id).collect();
    for id in prompts {
        conn.withdraw(&id);
    }
}

impl Conn {
    fn withdraw(&self, id: &RequestId) {
        self.peer.withdraw(id);
        self.out.send(Message::notification(
            names::CANCEL_REQUEST,
            json!({ "id": id }),
        ));
    }
}

/// Turns one thread's events into notifications and server requests for its connection.
struct Forwarder {
    conn: Arc<Conn>,
    handle: Arc<dyn ThreadHandle>,
    events: BoxStream<'static, EventEnvelope>,
    first: Option<EventEnvelope>,
    live: Arc<Mutex<Live>>,
    gate: Arc<tokio::sync::Mutex<()>>,
    token: CancellationToken,
}

impl Forwarder {
    async fn run(self) {
        let Self {
            conn,
            handle,
            mut events,
            first,
            live,
            gate,
            token,
        } = self;
        let ctx = Forward {
            conn,
            handle,
            live,
            gate,
        };
        if let Some(first) = first {
            ctx.event(first).await;
        }
        loop {
            let next = tokio::select! {
                biased;
                () = token.cancelled() => break,
                next = events.next() => next,
            };
            let Some(envelope) = next else { break };
            if token.is_cancelled() {
                break;
            }
            ctx.event(envelope).await;
        }
        if !token.is_cancelled() {
            withdraw_all(&ctx.conn, &ctx.live);
        }
    }
}

/// What a forwarder works with, apart from its event stream.
struct Forward {
    conn: Arc<Conn>,
    handle: Arc<dyn ThreadHandle>,
    live: Arc<Mutex<Live>>,
    gate: Arc<tokio::sync::Mutex<()>>,
}

impl Forward {
    async fn event(&self, envelope: EventEnvelope) {
        {
            let mut live = lock(&self.live);
            live.last_seq = Some(envelope.seq);
            match &envelope.event {
                Event::TurnStarted { .. } => live.running = true,
                Event::TurnCompleted { .. } => live.running = false,
                Event::TitleChanged { title } => live.thread.title = Some(title.clone()),
                Event::ModeChanged { mode } => live.thread.mode = *mode,
                Event::ModelChanged { model } => live.thread.model = model.clone(),
                _ => {}
            }
        }
        let _gate = self.gate.lock().await;
        // Withdrawn prompts go first, so a client never answers what already ended.
        match &envelope.event {
            Event::ItemCompleted { item } => {
                if let ItemKind::ApprovalDecision(outcome) = &item.kind {
                    self.withdraw(Prompt::Approval(outcome.approval_id));
                }
            }
            Event::InputResolved { request_id } => self.withdraw(Prompt::Input(*request_id)),
            Event::TurnCompleted { .. } => withdraw_all(&self.conn, &self.live),
            _ => {}
        }
        let value = match serde_json::to_value(&envelope) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("an event could not be encoded: {e}");
                return;
            }
        };
        let kind = value
            .get("event")
            .and_then(|e| e.get("type"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !self.conn.opted_out(kind) {
            self.conn
                .out
                .event(Message::notification(names::THREAD_EVENT, value));
        }
        let (approvals, inputs) = self.conn.capabilities();
        match &envelope.event {
            Event::ApprovalRequested { request } if approvals => {
                let params = ApprovalRequestParams {
                    request: request.clone(),
                };
                self.ask(
                    Prompt::Approval(request.approval_id),
                    names::APPROVAL_REQUEST,
                    &params,
                );
            }
            Event::InputRequested { request } if inputs => {
                let params = InputRequestParams {
                    request: request.clone(),
                };
                self.ask(Prompt::Input(request.id), names::INPUT_REQUEST, &params);
            }
            _ => {}
        }
    }

    fn withdraw(&self, prompt: Prompt) {
        let id = lock(&self.live).prompts.remove(&prompt);
        if let Some(id) = id {
            self.conn.withdraw(&id);
        }
    }

    /// Sends a server request and, when the client answers, submits the matching op.
    fn ask<P: serde::Serialize>(&self, prompt: Prompt, method: &str, params: &P) {
        let Ok(params) = serde_json::to_value(params) else {
            return;
        };
        let (id, answer) = self.conn.peer.request(&self.conn.out, method, params);
        lock(&self.live).prompts.insert(prompt, id);
        let live = Arc::clone(&self.live);
        let handle = Arc::clone(&self.handle);
        tokio::spawn(async move {
            // Dropped (withdrawn, or the connection ended): nothing to do.
            let Ok(answer) = answer.await else { return };
            // Withdrawn meanwhile: a late answer is ignored.
            if lock(&live).prompts.remove(&prompt).is_none() {
                return;
            }
            let op = match prompt {
                Prompt::Approval(approval_id) => Op::Approve {
                    approval_id,
                    decision: answer
                        .ok()
                        .and_then(|v| serde_json::from_value::<ApprovalRequestResult>(v).ok())
                        .map_or(ApprovalDecision::Deny { note: None }, |r| r.decision),
                },
                Prompt::Input(request_id) => Op::ProvideInput {
                    request_id,
                    response: answer
                        .ok()
                        .and_then(|v| serde_json::from_value::<InputRequestResult>(v).ok())
                        .map_or(InputResponse::Cancel, |r| r.response),
                },
            };
            if let Err(e) = handle.submit(op).await {
                tracing::debug!("an answer from the client was not taken: {}", e.message);
            }
        });
    }
}
