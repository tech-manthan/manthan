//! Every method, with its params and result. Payload types are `manthan-agent-protocol`'s,
//! unchanged.
//!
//! Client to server (requests): `initialize`, `thread/start`, `thread/resume`, `thread/fork`,
//! `thread/list`, `thread/read`, `thread/close`, `turn/start`, `turn/steer`, `turn/interrupt`,
//! `thread/op`, `shutdown`. Client to server (notifications): `initialized`, `$/cancelRequest`.
//! Server to client (notifications): `thread/event`. Server to client (requests):
//! `approval/request`, `input/request`.

use std::path::PathBuf;

use manthan_agent_protocol::{
    ApprovalDecision, ApprovalRequest, EventEnvelope, ForkPoint, InputRequest, InputResponse,
    ModelRef, Op, PermissionMode, SandboxPolicy, Thread, ThreadId, Turn, UserInput,
};
use serde::{Deserialize, Serialize};

/// Method names.
pub mod names {
    /// Handshake; must be the first request.
    pub const INITIALIZE: &str = "initialize";
    /// Client notification after the `initialize` answer.
    pub const INITIALIZED: &str = "initialized";
    /// New thread.
    pub const THREAD_START: &str = "thread/start";
    /// Reopen a thread from its transcript.
    pub const THREAD_RESUME: &str = "thread/resume";
    /// Copy a thread up to an item.
    pub const THREAD_FORK: &str = "thread/fork";
    /// List stored threads.
    pub const THREAD_LIST: &str = "thread/list";
    /// A stored thread with its turns.
    pub const THREAD_READ: &str = "thread/read";
    /// Close an open thread on this connection.
    pub const THREAD_CLOSE: &str = "thread/close";
    /// Any [`manthan_agent_protocol::Op`] for an open thread.
    pub const THREAD_OP: &str = "thread/op";
    /// `Op::StartTurn`.
    pub const TURN_START: &str = "turn/start";
    /// `Op::Steer`.
    pub const TURN_STEER: &str = "turn/steer";
    /// `Op::Interrupt`.
    pub const TURN_INTERRUPT: &str = "turn/interrupt";
    /// Close every thread and end the connection.
    pub const SHUTDOWN: &str = "shutdown";
    /// Client notification: stop working on a request.
    pub const CANCEL_REQUEST: &str = "$/cancelRequest";
    /// Server notification: one event of an open thread.
    pub const THREAD_EVENT: &str = "thread/event";
    /// Server request: answer an approval.
    pub const APPROVAL_REQUEST: &str = "approval/request";
    /// Server request: answer a question.
    pub const INPUT_REQUEST: &str = "input/request";
}

/// Who is talking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PeerInfo {
    /// Name, e.g. `manthan-vscode`.
    pub name: String,
    /// Version.
    pub version: String,
}

/// What the client can do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClientCapabilities {
    /// It answers `approval/request`. Without it approvals arrive only as
    /// `approval_requested` events and are answered with `thread/op` `approve`.
    #[serde(default)]
    pub approvals: bool,
    /// It answers `input/request`; otherwise `input_requested` events and `provide_input`.
    #[serde(default)]
    pub input_requests: bool,
    /// Event types it does not want (`item_delta`, for example), by their `type` tag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opt_out_events: Vec<String>,
}

/// `initialize` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InitializeParams {
    /// The client.
    pub client_info: PeerInfo,
    /// Protocol version it speaks, e.g. `1.0`.
    pub protocol_version: String,
    /// Its capabilities.
    #[serde(default)]
    pub capabilities: ClientCapabilities,
}

/// `initialize` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InitializeResult {
    /// The server (`manthan`, its version).
    pub server_info: PeerInfo,
    /// Version the server speaks.
    pub protocol_version: String,
    /// The Manthan home the server uses (for display).
    pub home: PathBuf,
}

/// Options shared by `thread/start`, `thread/resume` and `thread/fork`. Absent fields take the
/// config and settings defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadParams {
    /// Working directory (absolute).
    pub cwd: PathBuf,
    /// Project root (default: the git work tree containing `cwd`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<PathBuf>,
    /// Model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    /// Starting mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionMode>,
    /// A sandbox policy narrower than the settings allow (a wider one is refused).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxPolicy>,
}

/// `thread/start` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadStartParams {
    /// Options.
    #[serde(flatten)]
    pub options: ThreadParams,
}

/// `thread/resume` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadResumeParams {
    /// The thread.
    pub thread_id: ThreadId,
    /// Options.
    #[serde(flatten)]
    pub options: ThreadParams,
}

/// `thread/fork` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadForkParams {
    /// Where to fork.
    pub fork: ForkPoint,
    /// Options.
    #[serde(flatten)]
    pub options: ThreadParams,
}

/// Result of `thread/start`, `thread/resume` and `thread/fork`. Events of the thread follow
/// as `thread/event` notifications, starting with `thread_started` (seq 0 for a new thread).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadOpened {
    /// The thread.
    pub thread: Thread,
}

/// `thread/list` params.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadListParams {
    /// Only threads of this project root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<PathBuf>,
    /// Full-text search over user and assistant text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Most results (0 = server default).
    #[serde(default)]
    pub limit: u32,
}

/// `thread/list` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadListResult {
    /// Threads, newest first.
    pub threads: Vec<Thread>,
}

/// `thread/read` and `thread/close` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadIdParams {
    /// The thread.
    pub thread_id: ThreadId,
}

/// `thread/read` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadReadResult {
    /// The thread.
    pub thread: Thread,
    /// Its turns with their items.
    pub turns: Vec<Turn>,
}

/// `turn/start` and `turn/steer` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TurnInputParams {
    /// The thread.
    pub thread_id: ThreadId,
    /// The message.
    pub input: UserInput,
}

/// `thread/op` params: any operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ThreadOpParams {
    /// The thread.
    pub thread_id: ThreadId,
    /// The operation.
    pub op: Op,
}

/// `$/cancelRequest` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CancelParams {
    /// The request to cancel.
    pub id: crate::RequestId,
}

/// `thread/event` params: the envelope as the core emitted it.
pub type ThreadEventParams = EventEnvelope;

/// `approval/request` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ApprovalRequestParams {
    /// The request.
    pub request: ApprovalRequest,
}

/// `approval/request` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ApprovalRequestResult {
    /// The answer.
    pub decision: ApprovalDecision,
}

/// `input/request` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputRequestParams {
    /// The question.
    pub request: InputRequest,
}

/// `input/request` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputRequestResult {
    /// The answer.
    pub response: InputResponse,
}

/// The empty result of methods that only acknowledge (`turn/*`, `thread/op`, `thread/close`,
/// `shutdown`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Ack {}

/// Who sends a method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// The client calls the server.
    ClientToServer,
    /// The server calls the client.
    ServerToClient,
}

/// Whether a method wants an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MethodKind {
    /// A request: one response or error comes back.
    Request,
    /// A notification: nothing comes back.
    Notification,
}

/// One row of the method table: its name, direction, kind, and the names of its params and
/// result types (as in the JSON Schema's `$defs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct MethodSpec {
    /// Method name.
    pub name: &'static str,
    /// Who sends it.
    pub direction: Direction,
    /// Request or notification.
    pub kind: MethodKind,
    /// Params type.
    pub params: &'static str,
    /// Result type (`None` for notifications).
    pub result: Option<&'static str>,
}

const fn request(
    name: &'static str,
    direction: Direction,
    params: &'static str,
    result: &'static str,
) -> MethodSpec {
    MethodSpec {
        name,
        direction,
        kind: MethodKind::Request,
        params,
        result: Some(result),
    }
}

const fn notification(
    name: &'static str,
    direction: Direction,
    params: &'static str,
) -> MethodSpec {
    MethodSpec {
        name,
        direction,
        kind: MethodKind::Notification,
        params,
        result: None,
    }
}

/// Every method of the protocol.
pub const METHODS: &[MethodSpec] = &[
    request(
        names::INITIALIZE,
        Direction::ClientToServer,
        "InitializeParams",
        "InitializeResult",
    ),
    notification(names::INITIALIZED, Direction::ClientToServer, "Ack"),
    request(
        names::THREAD_START,
        Direction::ClientToServer,
        "ThreadStartParams",
        "ThreadOpened",
    ),
    request(
        names::THREAD_RESUME,
        Direction::ClientToServer,
        "ThreadResumeParams",
        "ThreadOpened",
    ),
    request(
        names::THREAD_FORK,
        Direction::ClientToServer,
        "ThreadForkParams",
        "ThreadOpened",
    ),
    request(
        names::THREAD_LIST,
        Direction::ClientToServer,
        "ThreadListParams",
        "ThreadListResult",
    ),
    request(
        names::THREAD_READ,
        Direction::ClientToServer,
        "ThreadIdParams",
        "ThreadReadResult",
    ),
    request(
        names::THREAD_CLOSE,
        Direction::ClientToServer,
        "ThreadIdParams",
        "Ack",
    ),
    request(
        names::TURN_START,
        Direction::ClientToServer,
        "TurnInputParams",
        "Ack",
    ),
    request(
        names::TURN_STEER,
        Direction::ClientToServer,
        "TurnInputParams",
        "Ack",
    ),
    request(
        names::TURN_INTERRUPT,
        Direction::ClientToServer,
        "ThreadIdParams",
        "Ack",
    ),
    request(
        names::THREAD_OP,
        Direction::ClientToServer,
        "ThreadOpParams",
        "Ack",
    ),
    request(names::SHUTDOWN, Direction::ClientToServer, "Ack", "Ack"),
    notification(
        names::CANCEL_REQUEST,
        Direction::ClientToServer,
        "CancelParams",
    ),
    notification(
        names::THREAD_EVENT,
        Direction::ServerToClient,
        "EventEnvelope",
    ),
    notification(
        names::CANCEL_REQUEST,
        Direction::ServerToClient,
        "CancelParams",
    ),
    request(
        names::APPROVAL_REQUEST,
        Direction::ServerToClient,
        "ApprovalRequestParams",
        "ApprovalRequestResult",
    ),
    request(
        names::INPUT_REQUEST,
        Direction::ServerToClient,
        "InputRequestParams",
        "InputRequestResult",
    ),
];
