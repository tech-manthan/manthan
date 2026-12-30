//! A running thread: its state, the ops clients submit, and how work is started and ended.
//!
//! Work (a turn, a manual compaction, a clear) runs in a background task that holds the
//! thread's state lock, so work items run one after another in submission order. Ops that
//! must reach running work (interrupt, steer, approve) go through a small control block
//! behind a plain mutex that is never held across an await.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures::stream::BoxStream;
use manthan_agent_protocol::{
    AgentError, AgentErrorCode, ApprovalDecision, ApprovalId, Event, EventEnvelope, InputRequestId,
    InputResponse, Item, ItemId, ModelRef, Op, PermissionMode, ThinkingLevel, Thread, ThreadId,
    TodoItem, UserInput,
};
use manthan_providers::{ModelCapabilities, ReasoningEffort};
use manthan_store::{MemoryFile, SessionPatch, TranscriptEntry};
use manthan_tools::ToolsConfig;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;
use crate::setup::{ThreadResource, ToolCatalog};
use crate::{AgentDeps, ThreadHandle};

/// What every thread of one agent shares.
#[derive(Clone)]
pub(crate) struct Shared {
    pub deps: AgentDeps,
    pub catalog: ToolCatalog,
    pub tools_config: Arc<ToolsConfig>,
    pub resources: Vec<Arc<dyn ThreadResource>>,
    /// Runs hooks (`CoreAgent::with_hooks`).
    pub hooks: Option<Arc<dyn manthan_extensibility::hooks::HookRunner>>,
    /// Skills, custom commands, output style (`CoreAgent::with_skills`).
    pub skills: Arc<crate::skills::Skills>,
    pub mcp: Option<Arc<crate::mcp::McpSetup>>,
    pub sandbox: Option<Arc<crate::sandbox::SandboxSetup>>,
    /// Org memory text (`CoreAgent::with_org_memory`).
    pub org_memory: Option<String>,
    /// The media pipeline (`None`: `[media]` is off).
    pub media: Option<Arc<crate::media::MediaService>>,
    /// Agents for the subagent tool and this level of nesting (`CoreAgent::with_subagents`).
    pub subagents: Arc<crate::subagent::Subagents>,
    /// Background tasks of every thread.
    pub tasks: Arc<crate::tasks::Tasks>,
    /// The client shows questions to the user (`CoreAgent::with_input_requests`).
    pub input_requests: bool,
}

/// Work a thread does in the background.
pub(crate) enum Work {
    /// A turn answering this message.
    Turn(UserInput),
    /// `/compact`, with optional instructions.
    Compact(Option<String>),
    /// `/clear`.
    Clear,
}

/// What ops change while work runs.
pub(crate) struct Control {
    /// Model for the next turn.
    pub model: ModelRef,
    /// Current mode (mirrors the permission engine).
    pub mode: PermissionMode,
    /// Thinking level for the next turn (`/thinking`); starts at the configured one.
    pub reasoning: Option<ReasoningEffort>,
    /// The running work's cancel token.
    pub running: Option<CancellationToken>,
    /// Messages for the next model call.
    pub steers: VecDeque<UserInput>,
    /// Approvals waiting for `Op::Approve`.
    pub approvals: HashMap<ApprovalId, oneshot::Sender<ApprovalDecision>>,
    /// Questions waiting for `Op::ProvideInput` (`ask_user`, MCP elicitation).
    pub inputs: HashMap<InputRequestId, oneshot::Sender<InputResponse>>,
    /// Questions shown and not resolved yet (each gets one `input_resolved`).
    pub open_inputs: std::collections::HashSet<InputRequestId>,
    /// The running turn (questions are tied to it).
    pub turn: Option<manthan_agent_protocol::TurnId>,
    /// `shutdown` was called.
    pub closed: bool,
    /// Work items started so far (tells an idle timer whether anything happened since).
    pub works: u64,
    /// The thread's title (`Op::SetTitle`, or the first message).
    pub title: Option<String>,
}

/// The conversation, owned by the running work.
pub(crate) struct ThreadState {
    pub thread: Thread,
    pub items: Vec<Item>,
    pub turns: u64,
    pub memory: Vec<MemoryFile>,
    pub loaded_dirs: Vec<PathBuf>,
    pub mentions: HashMap<ItemId, Vec<String>>,
    /// Images of user messages and their descriptions.
    pub media: crate::media::MediaState,
    pub micro_through: Option<ItemId>,
    pub todos: Arc<Mutex<Vec<TodoItem>>>,
    pub caps: HashMap<ModelRef, ModelCapabilities>,
    pub hooks: crate::hooks::ThreadHooks,
    pub checkpoints: crate::checkpoint::ThreadCheckpoints,
    pub recall: crate::memory::Recall,
}

/// One thread.
pub(crate) struct Inner {
    pub id: ThreadId,
    pub shared: Arc<Shared>,
    pub events: Emitter,
    pub control: Mutex<Control>,
    pub state: tokio::sync::Mutex<ThreadState>,
    pub cwd: PathBuf,
    pub project_root: PathBuf,
    pub spill_dir: PathBuf,
    /// The system prompt; `Op::SetOutputStyle` replaces it between turns.
    pub system_prompt: std::sync::Mutex<Arc<str>>,
    /// Notified when work ends and none follows (`Control::running` became `None`).
    pub idle: tokio::sync::Notify,
    pub mcp: crate::mcp::ThreadMcp,
    /// The `ask_user` hook.
    pub questions: Arc<crate::questions::ThreadQuestions>,
    /// The thread that started this one as a subagent.
    pub parent: Option<ThreadId>,
}

pub(crate) fn error(code: AgentErrorCode, message: impl Into<String>) -> AgentError {
    AgentError {
        code,
        message: message.into(),
    }
}

pub(crate) fn storage(e: &manthan_store::StoreError) -> AgentError {
    error(AgentErrorCode::Storage, e.to_string())
}

impl Inner {
    pub(crate) fn control(&self) -> MutexGuard<'_, Control> {
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn deps(&self) -> &AgentDeps {
        &self.shared.deps
    }

    pub(crate) fn warn(&self, message: impl Into<String>) {
        self.events.emit(Event::Warning {
            message: message.into(),
        });
    }

    /// Starts `work` in the background. The caller holds the control lock.
    pub(crate) fn start(self: &Arc<Self>, control: &mut Control, work: Work) {
        let cancel = CancellationToken::new();
        control.running = Some(cancel.clone());
        control.works += 1;
        let inner = Arc::clone(self);
        tokio::spawn(async move {
            let mut state = inner.state.lock().await;
            let completed = crate::turn::run(&inner, &mut state, work, &cancel).await;
            inner.finish(Some(completed));
            drop(state);
        });
    }

    /// Ends the running work and sends its `completed` event, if any: starts a turn with messages queued
    /// meanwhile, else goes idle (before the event goes out, so a client may act on it at once).
    fn finish(self: &Arc<Self>, completed: Option<Event>) {
        let mut control = self.control();
        control.approvals.clear();
        control.inputs.clear();
        if !control.closed && !control.steers.is_empty() {
            if let Some(event) = completed {
                self.events.emit(event);
            }
            let input = merge(control.steers.drain(..));
            self.start(&mut control, Work::Turn(input));
        } else {
            control.running = None;
            if let Some(event) = completed {
                self.events.emit(event);
            }
            self.idle.notify_waiters();
            if !control.closed {
                crate::hooks::watch_idle(self, control.works);
            }
        }
    }

    async fn set_mode(&self, mode: PermissionMode) -> Result<(), AgentError> {
        self.deps()
            .permissions
            .set_mode(mode)
            .map_err(|e| error(AgentErrorCode::Config, e.to_string()))?;
        self.control().mode = mode;
        self.events.emit(Event::ModeChanged { mode });
        let at = self.deps().clock.now();
        self.deps()
            .transcripts
            .append(self.id, &[TranscriptEntry::ModeChanged { mode, at }])
            .await
            .map_err(|e| storage(&e))?;
        self.patch_session(SessionPatch {
            mode: Some(mode),
            ..SessionPatch::default()
        })
        .await;
        Ok(())
    }

    fn set_thinking(&self, level: Option<ThinkingLevel>) {
        let effort = match level {
            None => self.deps().config.agent.reasoning,
            Some(ThinkingLevel::Low) => Some(ReasoningEffort::Low),
            Some(ThinkingLevel::Medium) => Some(ReasoningEffort::Medium),
            Some(ThinkingLevel::High) => Some(ReasoningEffort::High),
        };
        self.control().reasoning = effort;
        self.events.emit(Event::ThinkingChanged { level });
    }

    /// The system prompt for the next model call.
    pub(crate) fn system_prompt(&self) -> Arc<str> {
        Arc::clone(
            &self
                .system_prompt
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    fn set_output_style(&self, name: &str) -> Result<(), AgentError> {
        if self.parent.is_some() {
            return Err(error(
                AgentErrorCode::Config,
                "a subagent keeps the output style it started with",
            ));
        }
        let Some(style) = crate::skills::find_style(&self.shared, name) else {
            return Err(error(
                AgentErrorCode::Config,
                format!("no output style named {name}"),
            ));
        };
        let prompt = crate::skills::system_prompt_with(
            &self.shared,
            crate::prompts::system(&self.cwd, &self.project_root),
            Some(&style),
        );
        *self
            .system_prompt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = prompt.into();
        self.events
            .emit(Event::OutputStyleChanged { name: style.name });
        Ok(())
    }

    async fn set_model(&self, model: ModelRef) -> Result<(), AgentError> {
        if !self.deps().providers.contains_key(&model.provider) {
            return Err(error(
                AgentErrorCode::Config,
                format!("no provider named {} in config.toml", model.provider),
            ));
        }
        self.control().model = model.clone();
        self.events.emit(Event::ModelChanged {
            model: model.clone(),
        });
        self.patch_session(SessionPatch {
            model: Some(model),
            ..SessionPatch::default()
        })
        .await;
        Ok(())
    }

    /// Renames the thread: the session row, `title_changed` and, when the user named it, the
    /// transcript. The title is one line of at most 120 characters.
    pub(crate) async fn set_title(&self, title: &str, by_user: bool) -> Result<(), AgentError> {
        let title: String = title
            .split(char::is_control)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(120)
            .collect();
        if title.is_empty() {
            return Err(error(AgentErrorCode::Config, "the title is empty"));
        }
        self.control().title = Some(title.clone());
        let at = self.deps().clock.now();
        if by_user
            && let Err(e) = self
                .deps()
                .transcripts
                .append(
                    self.id,
                    &[TranscriptEntry::TitleChanged {
                        title: title.clone(),
                        at,
                    }],
                )
                .await
        {
            self.warn(format!("could not record the title: {e}"));
        }
        self.patch_session(SessionPatch {
            title: Some(title.clone()),
            ..SessionPatch::default()
        })
        .await;
        self.events.emit(Event::TitleChanged { title });
        Ok(())
    }

    /// `Op::Rewind` (`before: false`) and `Op::RewindBefore` (`before: true`). Refused while
    /// work runs; holds the thread like work does, so messages sent meanwhile wait for it.
    async fn rewind(
        self: &Arc<Self>,
        checkpoint_id: manthan_agent_protocol::CheckpointId,
        scope: manthan_agent_protocol::RewindScope,
        before: bool,
    ) -> Result<(), AgentError> {
        {
            let mut control = self.control();
            if control.running.is_some() {
                return Err(error(
                    AgentErrorCode::Internal,
                    "a turn is running; rewind after it ends",
                ));
            }
            control.running = Some(CancellationToken::new());
            control.works += 1;
        }
        let result = {
            let mut state = self.state.lock().await;
            crate::checkpoint::rewind(self, &mut state, checkpoint_id, scope, before).await
        };
        self.finish(None);
        result
    }

    /// Updates the session row; a failure is a warning (the transcript is the record).
    pub(crate) async fn patch_session(&self, patch: SessionPatch) {
        // A subagent's thread has no session of its own.
        if self.parent.is_some() {
            return;
        }
        if let Err(e) = self.deps().sessions.update(self.id, patch).await {
            self.warn(format!("could not update the session index: {e}"));
        }
    }
}

/// Several queued messages as one.
pub(crate) fn merge(inputs: impl IntoIterator<Item = UserInput>) -> UserInput {
    let mut content = Vec::new();
    for (n, input) in inputs.into_iter().enumerate() {
        if n > 0 {
            content.push(manthan_agent_protocol::UserContent::Text {
                text: "\n\n".to_owned(),
            });
        }
        content.extend(input.content);
    }
    UserInput { content }
}

/// The handle clients hold.
pub(crate) struct CoreThread {
    pub inner: Arc<Inner>,
}

#[async_trait]
impl ThreadHandle for CoreThread {
    fn id(&self) -> ThreadId {
        self.inner.id
    }

    #[allow(clippy::too_many_lines)] // one arm per operation
    async fn submit(&self, op: Op) -> Result<(), AgentError> {
        let inner = &self.inner;
        if inner.control().closed {
            return Err(error(AgentErrorCode::Internal, "the thread is shut down"));
        }
        match op {
            Op::StartTurn { input } | Op::Steer { input } => {
                let mut control = inner.control();
                if control.running.is_some() {
                    control.steers.push_back(input);
                } else {
                    inner.start(&mut control, Work::Turn(input));
                }
                Ok(())
            }
            Op::Interrupt => {
                let control = inner.control();
                if let Some(cancel) = &control.running {
                    cancel.cancel();
                }
                Ok(())
            }
            Op::Approve {
                approval_id,
                decision,
            } => {
                let sender = inner.control().approvals.remove(&approval_id);
                match sender {
                    Some(sender) => {
                        let _ = sender.send(decision);
                        Ok(())
                    }
                    None if crate::subagent::approve(inner, approval_id, decision.clone()) => {
                        Ok(())
                    }
                    None => Err(error(
                        AgentErrorCode::Internal,
                        format!("no approval {approval_id} is waiting"),
                    )),
                }
            }
            Op::ProvideInput {
                request_id,
                response,
            } => {
                let sender = inner.control().inputs.remove(&request_id);
                match sender {
                    Some(sender) => {
                        let _ = sender.send(response);
                        Ok(())
                    }
                    None => Err(error(
                        AgentErrorCode::Internal,
                        format!("no question {request_id} is waiting"),
                    )),
                }
            }
            Op::SetMode { mode } => inner.set_mode(mode).await,
            Op::SetModel { model } => inner.set_model(model).await,
            Op::SetThinking { level } => {
                inner.set_thinking(level);
                Ok(())
            }
            Op::SetOutputStyle { name } => inner.set_output_style(&name),
            Op::Compact { instructions } => {
                let mut control = inner.control();
                if control.running.is_some() {
                    return Err(error(
                        AgentErrorCode::Internal,
                        "a turn is running; compact after it ends",
                    ));
                }
                inner.start(&mut control, Work::Compact(instructions));
                Ok(())
            }
            Op::Clear => {
                let mut control = inner.control();
                if control.running.is_some() {
                    return Err(error(
                        AgentErrorCode::Internal,
                        "a turn is running; clear after it ends",
                    ));
                }
                inner.start(&mut control, Work::Clear);
                Ok(())
            }
            Op::SetTitle { title } => inner.set_title(&title, true).await,
            Op::Rewind {
                checkpoint_id,
                scope,
            } => inner.rewind(checkpoint_id, scope, false).await,
            Op::RewindBefore {
                checkpoint_id,
                scope,
            } => inner.rewind(checkpoint_id, scope, true).await,
            Op::KillTask { task_id } => crate::tasks::kill(inner, &task_id),
            _ => Err(error(AgentErrorCode::Internal, "unsupported operation")),
        }
    }

    fn subscribe(&self) -> BoxStream<'static, EventEnvelope> {
        self.inner.events.subscribe()
    }

    async fn shutdown(&self) -> Result<(), AgentError> {
        {
            let mut control = self.inner.control();
            if control.closed {
                return Ok(());
            }
            control.closed = true;
            control.steers.clear();
            if let Some(cancel) = &control.running {
                cancel.cancel();
            }
        }
        // Waits for running work to end, including work started just before that has not
        // taken the state lock yet (it would otherwise write after `shutdown` returned).
        loop {
            let idle = self.inner.idle.notified();
            tokio::pin!(idle);
            idle.as_mut().enable();
            if self.inner.control().running.is_none() {
                break;
            }
            idle.await;
        }
        let state = self.inner.state.lock().await;
        self.inner.shared.tasks.close(self.inner.id);
        crate::hooks::session_end(&self.inner, "exit").await;
        crate::mcp::close(&self.inner).await;
        for resource in &self.inner.shared.resources {
            resource.close_thread(&self.inner.id).await;
        }
        drop(state);
        Ok(())
    }
}
