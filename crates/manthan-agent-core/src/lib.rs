//! The headless agent engine (workstream 2.E): the loop of ARCHITECTURE-PLAN §2.2, context
//! assembly with a stable prefix, the token meter, basic compaction, and session state.
//!
//! Clients (the CLI now; the app-server, ACP and the editor later) only see [`Agent`] and
//! [`ThreadHandle`]: they submit [`Op`]s and read [`EventEnvelope`]s. Everything the engine
//! needs comes in through [`AgentDeps`], so every part can be faked.
//!
//! Contract: `docs/specs/agent-interfaces.md` § Agent core.

pub mod config;
pub mod prompts;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_agent_protocol::{
    AgentError, Clock, EventEnvelope, ForkPoint, ModelRef, Op, PermissionMode, ThreadId,
};
use manthan_permissions::{ApprovalUi, PermissionEngine};
use manthan_providers::ModelProvider;
use manthan_store::{ManthanHome, MemoryLoader, SessionStore, TranscriptStore};
use manthan_tools::Tool;

pub use config::{AgentConfig, ContextConfig, LoopConfig, StoreConfig};

/// Everything the engine uses, injected.
#[derive(Clone)]
pub struct AgentDeps {
    /// Providers by config name.
    pub providers: BTreeMap<String, Arc<dyn ModelProvider>>,
    /// Tools offered to the model.
    pub tools: Vec<Arc<dyn Tool>>,
    /// Permission engine (one per session; it holds session approvals).
    pub permissions: Arc<dyn PermissionEngine>,
    /// Where approvals are asked.
    pub approvals: Arc<dyn ApprovalUi>,
    /// Session index.
    pub sessions: Arc<dyn SessionStore>,
    /// Transcripts.
    pub transcripts: Arc<dyn TranscriptStore>,
    /// Memory files.
    pub memory: Arc<dyn MemoryLoader>,
    /// Time source.
    pub clock: Arc<dyn Clock>,
    /// `~/.manthan` layout.
    pub home: ManthanHome,
    /// Settings.
    pub config: Arc<AgentConfig>,
}

/// How to start a thread.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadOptions {
    /// Working directory (absolute).
    pub cwd: PathBuf,
    /// Project root (absolute; the git work tree containing `cwd`, else `cwd`).
    pub project_root: PathBuf,
    /// Model.
    pub model: ModelRef,
    /// Starting mode.
    pub mode: PermissionMode,
}

/// Starts, resumes and forks threads.
#[async_trait]
pub trait Agent: Send + Sync + 'static {
    /// A new thread.
    async fn start_thread(
        &self,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError>;

    /// An existing thread, rebuilt from its transcript.
    async fn resume_thread(
        &self,
        id: ThreadId,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError>;

    /// A copy of a thread up to `fork.through_item`, continuing as a new thread.
    async fn fork_thread(
        &self,
        fork: ForkPoint,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError>;
}

/// A running thread. Turns run in the background; events report progress.
#[async_trait]
pub trait ThreadHandle: Send + Sync + 'static {
    /// The thread's id.
    fn id(&self) -> ThreadId;

    /// Submits an operation. Returns when it is accepted, not when the turn ends.
    async fn submit(&self, op: Op) -> Result<(), AgentError>;

    /// Events from now on (each subscriber gets all of them, in `seq` order). A subscriber
    /// that falls far behind gets a `Warning` event and continues from the newest.
    fn subscribe(&self) -> BoxStream<'static, EventEnvelope>;

    /// Ends the thread: interrupts a running turn, flushes the transcript.
    async fn shutdown(&self) -> Result<(), AgentError>;
}
