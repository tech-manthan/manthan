//! The headless agent engine: the loop of ARCHITECTURE-PLAN §2.2, context
//! assembly with a stable prefix, the token meter, basic compaction, and session state.
//!
//! Clients (the CLI now; the app-server, ACP and the editor later) only see [`Agent`] and
//! [`ThreadHandle`]: they submit [`Op`]s and read [`EventEnvelope`]s. Everything the engine
//! needs comes in through [`AgentDeps`], so every part can be faked.
//!
//! Contract: `docs/specs/agent-interfaces.md` § Agent core.

mod args;
mod checkpoint;
mod compact;
pub mod config;
mod context;
mod events;
mod history;
mod hooks;
mod input;
pub mod mcp;
mod media;
pub mod memory;
pub mod prompts;
mod questions;
pub mod sandbox;
pub mod setup;
mod skills;
pub mod subagent;
mod tasks;
#[cfg(any(test, feature = "test-util"))]
pub mod testing;
mod thread;
mod turn;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_agent_protocol::{
    AgentError, AgentErrorCode, Clock, Event, EventEnvelope, ForkPoint, ModelRef, Op,
    PermissionMode, Thread, ThreadId,
};
use manthan_permissions::{ApprovalUi, PermissionEngine};
use manthan_providers::ModelProvider;
use manthan_store::{
    ManthanHome, MemoryLoader, NewSession, ProjectKey, SessionStore, StoreError, TranscriptEntry,
    TranscriptStore,
};
use manthan_tools::Tool;

pub use config::{
    AgentConfig, ContextConfig, ContextOverrides, LoopConfig, PermissionsConfig, ServerConfig,
    StoreConfig, UiConfig,
};
pub use hooks::SandboxWrapper;
pub use setup::{BuiltinTools, Stores, ThreadResource, builtin_tools, open_stores};
pub use skills::SkillSet;

use crate::history::Replay;
use crate::setup::ToolCatalog;
use crate::thread::{Control, CoreThread, Inner, Shared, ThreadState, error, storage};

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

/// The agent engine: starts, resumes and forks threads that run the loop of
/// ARCHITECTURE-PLAN §2.2 over the injected [`AgentDeps`].
pub struct CoreAgent {
    shared: Arc<Shared>,
}

impl CoreAgent {
    /// An agent over `deps`. Tool descriptions come from `prompts/` where one exists;
    /// `bash` loses every provider's `api_key_env` from its environment.
    pub fn new(deps: AgentDeps) -> Self {
        let tools_config = Arc::new(setup::effective_tools_config(&deps.config));
        let mut tools = deps.tools.clone();
        tools.extend(memory::tools(&deps.config, &deps.home));
        let catalog = ToolCatalog::new(tools);
        let media =
            media::MediaService::new(&deps.config, deps.home.root(), &deps.providers).map(Arc::new);
        Self {
            shared: Arc::new(Shared {
                deps,
                catalog,
                tools_config,
                resources: Vec::new(),
                hooks: None,
                skills: Arc::default(),
                mcp: None,
                sandbox: None,
                org_memory: None,
                media,
                subagents: Arc::default(),
                tasks: Arc::default(),
                input_requests: false,
            }),
        }
    }

    /// Per-thread resources to close when a thread shuts down (see [`builtin_tools`]).
    #[must_use]
    pub fn with_thread_resources(self, resources: Vec<Arc<dyn ThreadResource>>) -> Self {
        let mut shared = Shared::clone(&self.shared);
        shared.resources = resources;
        Self {
            shared: Arc::new(shared),
        }
    }

    fn deps(&self) -> &AgentDeps {
        &self.shared.deps
    }

    fn check_options(&self, options: &ThreadOptions) -> Result<(), AgentError> {
        if !options.cwd.is_absolute() || !options.project_root.is_absolute() {
            return Err(error(
                AgentErrorCode::Config,
                "cwd and project_root must be absolute",
            ));
        }
        if !self.deps().providers.contains_key(&options.model.provider) {
            return Err(error(
                AgentErrorCode::Config,
                format!(
                    "no provider named {} in config.toml",
                    options.model.provider
                ),
            ));
        }
        let permissions = &self.deps().permissions;
        if permissions.mode() != options.mode {
            permissions
                .set_mode(options.mode)
                .map_err(|e| error(AgentErrorCode::Config, e.to_string()))?;
        }
        Ok(())
    }

    async fn open(
        &self,
        thread: Thread,
        replay: Replay,
        options: &ThreadOptions,
    ) -> Arc<dyn ThreadHandle> {
        let deps = self.deps();
        let project = ProjectKey::for_root(&options.project_root);
        let mut warnings = Vec::new();
        let mut memory = match deps.memory.load(&options.project_root).await {
            Ok(files) => files,
            Err(e) => {
                warnings.push(format!("could not load memory files: {e}"));
                Vec::new()
            }
        };
        memory::session_files(
            &self.shared,
            &options.project_root,
            &mut memory,
            &mut warnings,
        );
        let id = thread.id;
        let resumed = !replay.items.is_empty() || replay.turns > 0;
        let inner = Arc::new_cyclic(|me| Inner {
            id,
            shared: Arc::clone(&self.shared),
            events: events::Emitter::new(
                id,
                Arc::clone(&deps.clock),
                Event::ThreadStarted {
                    thread: thread.clone(),
                },
            ),
            control: std::sync::Mutex::new(Control {
                model: options.model.clone(),
                mode: options.mode,
                reasoning: deps.config.agent.reasoning,
                running: None,
                steers: std::collections::VecDeque::new(),
                approvals: std::collections::HashMap::new(),
                inputs: std::collections::HashMap::new(),
                open_inputs: std::collections::HashSet::new(),
                turn: None,
                closed: false,
                works: 0,
                title: thread.title.clone(),
            }),
            state: tokio::sync::Mutex::new(ThreadState {
                thread,
                items: replay.items,
                turns: replay.turns,
                memory,
                loaded_dirs: Vec::new(),
                mentions: std::collections::HashMap::new(),
                media: media::MediaState::default(),
                micro_through: None,
                todos: Arc::new(std::sync::Mutex::new(replay.todos)),
                caps: std::collections::HashMap::new(),
                hooks: hooks::ThreadHooks::new(resumed),
                checkpoints: checkpoint::ThreadCheckpoints::new(
                    replay.checkpoints,
                    deps.config.checkpoints.keep,
                ),
                recall: memory::Recall::default(),
            }),
            cwd: options.cwd.clone(),
            project_root: options.project_root.clone(),
            spill_dir: deps.home.outputs_dir(&project).join(id.to_string()),
            system_prompt: std::sync::Mutex::new(
                skills::system_prompt(
                    &self.shared,
                    prompts::system(&options.cwd, &options.project_root),
                )
                .into(),
            ),
            idle: tokio::sync::Notify::new(),
            mcp: mcp::ThreadMcp::new(me.clone()),
            questions: Arc::new(questions::ThreadQuestions::new(me.clone())),
            parent: None,
        });
        self.shared.tasks.register(&inner, None);
        for warning in warnings {
            inner.warn(warning);
        }
        Arc::new(CoreThread { inner })
    }
}

#[async_trait]
impl Agent for CoreAgent {
    async fn start_thread(
        &self,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        self.check_options(&options)?;
        let deps = self.deps();
        let id = ThreadId::new_v7();
        let now = deps.clock.now();
        let project = ProjectKey::for_root(&options.project_root);
        deps.sessions
            .create(NewSession {
                id,
                project,
                project_root: options.project_root.clone(),
                cwd: options.cwd.clone(),
                model: options.model.clone(),
                mode: options.mode,
                created_at: now,
            })
            .await
            .map_err(|e| storage(&e))?;
        let thread = Thread {
            id,
            created_at: now,
            updated_at: now,
            project_root: options.project_root.clone(),
            cwd: options.cwd.clone(),
            title: None,
            model: options.model.clone(),
            mode: options.mode,
            forked_from: None,
        };
        deps.transcripts
            .append(
                id,
                &[TranscriptEntry::Thread {
                    thread: thread.clone(),
                }],
            )
            .await
            .map_err(|e| storage(&e))?;
        Ok(self.open(thread, Replay::default(), &options).await)
    }

    async fn resume_thread(
        &self,
        id: ThreadId,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        self.check_options(&options)?;
        let deps = self.deps();
        let meta = deps
            .sessions
            .get(id)
            .await
            .map_err(|e| storage(&e))?
            .ok_or_else(|| error(AgentErrorCode::Storage, format!("no session {id}")))?;
        let entries = match deps.transcripts.load(id).await {
            Ok(entries) => entries,
            Err(StoreError::NotFound(_)) => Vec::new(),
            Err(e) => return Err(storage(&e)),
        };
        let mut replay = history::replay(entries);
        if let Some((turn, _)) = replay.open_turn.take() {
            // A crash, or a fork cut inside a turn: close it so the transcript is consistent.
            let at = deps.clock.now();
            let (results, done) = history::close_open_turn(&replay.items, turn, at);
            let mut entries: Vec<TranscriptEntry> = results
                .iter()
                .map(|item| TranscriptEntry::Item { item: item.clone() })
                .collect();
            entries.push(done);
            deps.transcripts
                .append(id, &entries)
                .await
                .map_err(|e| storage(&e))?;
            replay.items.extend(results);
        }
        let thread = Thread {
            id,
            created_at: meta.created_at,
            updated_at: meta.updated_at,
            project_root: options.project_root.clone(),
            cwd: options.cwd.clone(),
            title: meta.title.clone(),
            model: options.model.clone(),
            mode: options.mode,
            forked_from: meta.forked_from.clone(),
        };
        Ok(self.open(thread, replay, &options).await)
    }

    async fn fork_thread(
        &self,
        fork: ForkPoint,
        options: ThreadOptions,
    ) -> Result<Arc<dyn ThreadHandle>, AgentError> {
        self.check_options(&options)?;
        let new_id = ThreadId::new_v7();
        let now = self.deps().clock.now();
        self.deps()
            .sessions
            .fork(fork, new_id, now)
            .await
            .map_err(|e| storage(&e))?;
        self.resume_thread(new_id, options).await
    }
}
