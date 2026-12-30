//! Subagents: the `task` tool runs a child thread with its own context and returns its
//! summary. A child uses the parent's permission engine and mode (or a narrower mode, never
//! a wider one), a filtered tool list, `[subagents] max_steps` model calls and at most
//! `max_depth` levels of nesting. Runs can be parallel (`max_parallel`), in the background
//! (a [`BackgroundTask`](manthan_agent_protocol::BackgroundTask) that `send_message` can
//! talk to) and in their own git worktree.

mod scope;
mod worktree;

use std::fmt::Write as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::StreamExt;
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalId, Event, ItemKind, ModelRef, PermissionMode, PermissionTarget,
    SubagentRun, TaskKind, TaskStatus, Thread, ThreadId, ToolCallId, ToolKind, ToolOutput,
    TurnStatus, UserContent, UserInput,
};
use manthan_extensibility::agents::AgentDefinition;
use manthan_permissions::PermissionEngine;
use manthan_store::ProjectKey;
use manthan_tools::{Tool, ToolContext, ToolError};
use tokio_util::sync::CancellationToken;

use crate::CoreAgent;
use crate::events::Emitter;
use crate::setup::ToolCatalog;
use crate::tasks::{BackgroundBash, MonitorTool, ScheduleTool, TaskHandle, Tasks};
use crate::thread::{Control, Inner, Shared, ThreadState, Work};

pub(crate) use scope::width;

/// Name of the subagent tool.
pub const TASK_TOOL: &str = "task";
/// Name of the tool that writes to a running background subagent.
pub const SEND_MESSAGE_TOOL: &str = "send_message";
/// The agent used when the call names none.
pub const DEFAULT_AGENT: &str = "general";
/// Tools only the main thread keeps (scheduling belongs to the session, not a child).
const MAIN_ONLY: [&str; 1] = ["schedule"];

/// An agent a subagent run can use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Def {
    pub name: String,
    pub description: String,
    /// `None`: every tool of the parent.
    pub tools: Option<Vec<String>>,
    /// `None` or `inherit`: the parent's model.
    pub model: Option<String>,
    pub prompt: String,
    /// Only tools that change nothing, in plan mode.
    pub read_only: bool,
}

/// The built-in agents: `general` and `explorer`.
pub(crate) fn builtins() -> Vec<Def> {
    vec![
        Def {
            name: DEFAULT_AGENT.to_owned(),
            description: "General-purpose agent for multi-step work: research, code changes, \
                          running commands. Has the same tools as you."
                .to_owned(),
            tools: None,
            model: None,
            prompt: String::new(),
            read_only: false,
        },
        Def {
            name: "explorer".to_owned(),
            description: "Fast read-only exploration: finds files and code and answers \
                          questions about the codebase. Cannot change anything."
                .to_owned(),
            tools: None,
            model: None,
            prompt: "Search broadly first (glob, grep), then read the relevant parts. Quote \
                     file paths with line numbers in your answer."
                .to_owned(),
            read_only: true,
        },
    ]
}

/// Agents from files override built-ins of the same name; the first file of a name wins
/// (project before user before plugins).
pub(crate) fn definitions(files: &[AgentDefinition]) -> Vec<Def> {
    let mut defs = builtins();
    let mut from_files: Vec<Def> = Vec::new();
    for file in files {
        let name = file.qualified_name();
        if from_files.iter().any(|d| d.name == name) {
            continue;
        }
        from_files.push(Def {
            name,
            description: file.meta.description.clone(),
            tools: file
                .meta
                .tools
                .as_ref()
                .map(manthan_extensibility::agents::ToolList::names),
            model: file.meta.model.clone(),
            prompt: file.prompt.clone(),
            read_only: false,
        });
    }
    defs.retain(|b| !from_files.iter().any(|f| f.name == b.name));
    defs.extend(from_files);
    defs
}

/// One agent as `/agents` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSummary {
    /// The name the `task` tool takes.
    pub name: String,
    /// When to use it.
    pub description: String,
    /// Its tools (`None`: the parent's).
    pub tools: Option<Vec<String>>,
    /// `<provider>/<model>`, or `None` for the parent's model.
    pub model: Option<String>,
    /// Only reading tools, in plan mode.
    pub read_only: bool,
}

/// The agents a session offers: the built-ins, then those from `files` (which replace a
/// built-in of the same name).
#[must_use]
pub fn agent_list(files: &[AgentDefinition]) -> Vec<AgentSummary> {
    definitions(files)
        .into_iter()
        .map(|d| AgentSummary {
            name: d.name,
            description: d.description,
            tools: d.tools,
            model: d.model.filter(|m| m != "inherit"),
            read_only: d.read_only,
        })
        .collect()
}

/// What the engine keeps for subagents; each thread level has its own `depth`.
#[derive(Default)]
pub(crate) struct Subagents {
    pub defs: Vec<Def>,
    /// 0 for a main thread, 1 for its subagents, ...
    pub depth: u32,
}

impl CoreAgent {
    /// Offers subagents (with `[subagents] enabled`): the `task` tool over the built-in agents
    /// and `agents` (from `.manthan/agents/*.md`); with `background_tasks` also background
    /// runs, `send_message`, `monitor` and `bash` with `run_in_background`; with
    /// `scheduled_tasks` also `schedule`.
    #[must_use]
    pub fn with_subagents(self, agents: &[AgentDefinition]) -> Self {
        let mut shared = Shared::clone(&self.shared);
        let config = shared.deps.config.subagents.clone();
        let tasks = Arc::clone(&shared.tasks);
        let ours = [TASK_TOOL, SEND_MESSAGE_TOOL, "monitor", "schedule"];
        let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
        for tool in &shared.catalog.tools {
            if ours.contains(&tool.name()) {
                continue;
            }
            if tool.name() == "bash" && config.background_tasks {
                tools.push(Arc::new(BackgroundBash::new(
                    Arc::clone(tool),
                    Arc::clone(&tasks),
                )));
            } else {
                tools.push(Arc::clone(tool));
            }
        }
        let defs = definitions(agents);
        if config.enabled {
            tools.push(Arc::new(TaskTool::new(
                &defs,
                Arc::clone(&tasks),
                config.background_tasks,
            )));
            if config.background_tasks {
                tools.push(Arc::new(SendMessageTool {
                    tasks: Arc::clone(&tasks),
                }));
            }
        }
        if config.background_tasks {
            tools.push(Arc::new(MonitorTool {
                tasks: Arc::clone(&tasks),
            }));
        }
        if config.scheduled_tasks {
            tools.push(Arc::new(ScheduleTool { tasks }));
        }
        shared.catalog = ToolCatalog::new(tools);
        shared.subagents = Arc::new(Subagents { defs, depth: 0 });
        Self {
            shared: Arc::new(shared),
        }
    }
}

/// `Op::Approve` for an approval a subagent of `inner`'s session waits for. `Ok(false)`:
/// no subagent waits for it.
pub(crate) fn approve(inner: &Inner, id: ApprovalId, decision: ApprovalDecision) -> bool {
    let tasks = &inner.shared.tasks;
    for child in tasks.children_of(tasks.owner_of(inner.id)) {
        let sender = child.control().approvals.remove(&id);
        if let Some(sender) = sender {
            let _ = sender.send(decision);
            return true;
        }
    }
    false
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::InvalidInput(message.into())
}

fn text_output(text: String, is_error: bool) -> ToolOutput {
    ToolOutput {
        content: text,
        is_error,
        truncation: None,
        images: Vec::new(),
    }
}

/// The `task` tool.
pub(crate) struct TaskTool {
    tasks: Arc<Tasks>,
    description: String,
    background: bool,
}

impl TaskTool {
    fn new(defs: &[Def], tasks: Arc<Tasks>, background: bool) -> Self {
        let mut description = String::from(
            "Hand a self-contained piece of work to a subagent. It starts with an empty \
             context, works with its own tools and returns only a summary, which keeps your \
             context small. Give it everything it needs in `prompt`. Several task calls in one \
             answer run in parallel.",
        );
        if background {
            description.push_str(
                " `run_in_background: true` returns a task id at once; you are told the result \
                 when it ends, and `send_message` writes to it while it runs.",
            );
        }
        description.push_str(
            " `isolation: \"worktree\"` gives it its own git worktree and branch. `mode` may \
             narrow its permission mode (`plan`, `default`), never widen it.\n\nAgents:",
        );
        for d in defs {
            let _ = write!(description, "\n- {}: {}", d.name, d.description);
        }
        Self {
            tasks,
            description,
            background,
        }
    }
}

/// A parsed `task` call.
struct Request {
    agent: String,
    prompt: String,
    title: String,
    mode: Option<PermissionMode>,
    background: bool,
    worktree: bool,
}

fn parse(input: &serde_json::Value) -> Result<Request, ToolError> {
    let obj = input
        .as_object()
        .ok_or_else(|| invalid("the input must be an object"))?;
    let allowed = [
        "agent",
        "prompt",
        "description",
        "mode",
        "run_in_background",
        "isolation",
    ];
    if let Some(k) = obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        return Err(invalid(format!("unknown field `{k}`")));
    }
    let text = |key: &str| -> Result<Option<String>, ToolError> {
        match obj.get(key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(s)) => Ok(Some(s.trim().to_owned())),
            Some(_) => Err(invalid(format!("`{key}` must be text"))),
        }
    };
    let prompt = text("prompt")?
        .filter(|p| !p.is_empty())
        .ok_or_else(|| invalid("`prompt` (non-empty text) is required"))?;
    let agent = text("agent")?
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| DEFAULT_AGENT.to_owned());
    let title = text("description")?
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| {
            prompt
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(60)
                .collect()
        });
    let mode = match text("mode")? {
        None => None,
        Some(m) if m == "inherit" => None,
        Some(m) => Some(scope::parse_mode(&m).ok_or_else(|| {
            invalid(format!(
                "unknown mode `{m}` (plan, default, accept_edits, auto, bypass)"
            ))
        })?),
    };
    let background = match obj.get("run_in_background") {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(_) => return Err(invalid("`run_in_background` must be true or false")),
    };
    let worktree = match text("isolation")?.as_deref() {
        None | Some("" | "none") => false,
        Some("worktree") => true,
        Some(other) => return Err(invalid(format!("unknown isolation `{other}` (worktree)"))),
    };
    Ok(Request {
        agent,
        prompt,
        title,
        mode,
        background,
        worktree,
    })
}

#[async_trait]
impl Tool for TaskTool {
    fn name(&self) -> &'static str {
        TASK_TOOL
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> serde_json::Value {
        let mut props = serde_json::json!({
            "agent": {"type": "string", "description": "Which agent (default general)."},
            "prompt": {"type": "string", "description": "The whole task, with the context it needs."},
            "description": {"type": "string", "description": "3 to 6 words for the display."},
            "mode": {"type": "string", "enum": ["inherit", "plan", "default", "accept_edits", "auto", "bypass"]},
            "isolation": {"type": "string", "enum": ["none", "worktree"]}
        });
        if self.background
            && let Some(p) = props.as_object_mut()
        {
            p.insert(
                "run_in_background".to_owned(),
                serde_json::json!({"type": "boolean"}),
            );
        }
        serde_json::json!({
            "type": "object",
            "properties": props,
            "required": ["prompt"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Internal
    }

    /// The child checks each of its own calls, so subagent calls may run side by side.
    fn is_read_only(&self) -> bool {
        true
    }

    fn permission_target(
        &self,
        input: &serde_json::Value,
        _ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        parse(input)?;
        Ok(PermissionTarget::None)
    }

    #[allow(clippy::too_many_lines)] // foreground and background runs side by side
    async fn run(
        &self,
        input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        let req = parse(&input)?;
        let parent = self
            .tasks
            .thread(ctx.thread_id)
            .ok_or_else(|| ToolError::Internal("the calling thread is closed".to_owned()))?;
        let child = match Child::prepare(&parent, &req).await {
            Ok(child) => child,
            Err(message) => return Ok(text_output(message, true)),
        };
        if req.background {
            if !self.background {
                return Err(invalid(
                    "background subagents are off ([subagents] background_tasks)",
                ));
            }
            let Some(slots) = self.tasks.slots(ctx.thread_id) else {
                return Err(ToolError::Internal("the session is closed".to_owned()));
            };
            let Ok(permit) = slots.try_acquire_owned() else {
                child.discard().await;
                return Ok(text_output(
                    "too many subagents are running at once ([subagents] max_parallel); \
                     try again when one ends"
                        .to_owned(),
                    true,
                ));
            };
            let task = match self.tasks.start(
                ctx.thread_id,
                TaskKind::Subagent,
                format!("{}: {}", child.def.name, req.title),
                None,
            ) {
                Ok(task) => task,
                Err(m) => {
                    child.discard().await;
                    return Ok(text_output(m, true));
                }
            };
            self.tasks.set_thread(&task.id, child.inner.id);
            let id = task.id;
            let call_id = ctx.call_id.clone();
            tokio::spawn(async move {
                let cancel = task.cancel.clone();
                let name = child.def.name.clone();
                let outcome = child
                    .run(&parent, call_id, Some(task.clone()), None, &cancel)
                    .await;
                drop(permit);
                let (status, notice) = match outcome {
                    Ok((TurnStatus::Completed, summary)) => (
                        TaskStatus::Completed,
                        format!("Background subagent {id} ({name}) finished:\n\n{summary}"),
                    ),
                    Ok((_, _)) => (
                        TaskStatus::Killed,
                        format!("Background subagent {id} ({name}) was stopped."),
                    ),
                    Err(e) => (
                        TaskStatus::Failed,
                        format!("Background subagent {id} ({name}) failed: {e}"),
                    ),
                };
                task.write(&format!("\n{notice}\n"));
                task.finish(status, None, Some(notice));
            });
            return Ok(text_output(
                format!(
                    "Started the subagent in the background as task {id}. You will be told \
                     its result when it ends; `send_message` writes to it meanwhile."
                ),
                false,
            ));
        }
        let permit = match self.tasks.slots(ctx.thread_id) {
            // A subagent's own subagents must not wait for a slot its parent holds.
            Some(slots) if parent.parent.is_some() => {
                if let Ok(p) = slots.try_acquire_owned() {
                    Some(p)
                } else {
                    child.discard().await;
                    return Ok(text_output(
                        "too many subagents are running at once ([subagents] max_parallel)"
                            .to_owned(),
                        true,
                    ));
                }
            }
            Some(slots) => tokio::select! {
                p = slots.acquire_owned() => p.ok(),
                () = ctx.cancel.cancelled() => {
                    child.discard().await;
                    return Err(ToolError::Cancelled);
                }
            },
            None => None,
        };
        let outcome = child
            .run(
                &parent,
                ctx.call_id.clone(),
                None,
                ctx.progress.clone(),
                &ctx.cancel,
            )
            .await;
        drop(permit);
        match outcome {
            Ok((TurnStatus::Completed, summary)) => Ok(text_output(summary, false)),
            Ok((_, _)) => Err(ToolError::Cancelled),
            Err(e) => Ok(text_output(format!("The subagent failed: {e}"), true)),
        }
    }
}

/// A child thread ready to run.
struct Child {
    inner: Arc<Inner>,
    state: ThreadState,
    def: Def,
    prompt: String,
    model: ModelRef,
    worktree: Option<(worktree::Worktree, String)>,
}

impl Child {
    #[allow(clippy::too_many_lines)] // one linear set-up of the child thread
    /// Checks the call against the limits and builds the child. `Err`: why not, for the model.
    async fn prepare(parent: &Arc<Inner>, req: &Request) -> Result<Self, String> {
        let config = parent.deps().config.subagents.clone();
        let depth = parent.shared.subagents.depth;
        if depth >= config.max_depth {
            return Err(format!(
                "subagents cannot start more subagents here ([subagents] max_depth is {})",
                config.max_depth
            ));
        }
        let Some(def) = parent
            .shared
            .subagents
            .defs
            .iter()
            .find(|d| d.name == req.agent)
            .cloned()
        else {
            let names: Vec<&str> = parent
                .shared
                .subagents
                .defs
                .iter()
                .map(|d| d.name.as_str())
                .collect();
            return Err(format!(
                "no agent named `{}` (agents: {})",
                req.agent,
                names.join(", ")
            ));
        };
        let parent_mode = parent.control().mode;
        let mut mode = req.mode.unwrap_or(parent_mode);
        if width(mode) > width(parent_mode) {
            return Err(format!(
                "a subagent cannot run in a wider mode than yours: asked for {mode:?}, you run \
                 in {parent_mode:?}"
            ));
        }
        if def.read_only && width(mode) > width(PermissionMode::Plan) {
            mode = PermissionMode::Plan;
        }
        let model = match def.model.as_deref() {
            None | Some("" | "inherit") => parent.control().model.clone(),
            Some(m) => {
                let Some((provider, name)) = m.split_once('/') else {
                    return Err(format!(
                        "agent {}: model `{m}` is not `<provider>/<model>`",
                        def.name
                    ));
                };
                if !parent.deps().providers.contains_key(provider) {
                    return Err(format!("agent {}: no provider named {provider}", def.name));
                }
                ModelRef {
                    provider: provider.to_owned(),
                    model: name.to_owned(),
                }
            }
        };
        let id = ThreadId::new_v7();
        let (mut cwd, mut root) = (parent.cwd.clone(), parent.project_root.clone());
        let mut wt = None;
        if req.worktree {
            if !config.worktrees {
                return Err("worktree isolation is off ([subagents] worktrees)".to_owned());
            }
            let path = parent
                .deps()
                .home
                .root()
                .join("worktrees")
                .join(id.to_string());
            let branch = format!("manthan/agent-{}", id.to_string().replace('_', "-"));
            let created = worktree::create(&parent.project_root, &path, &branch).await?;
            let base = created.head().await?;
            cwd = created.map(&parent.cwd);
            root = created.map(&parent.project_root);
            wt = Some((created, base));
        }
        let tools = child_tools(parent, &def, depth + 1 < config.max_depth);
        let mut shared = Shared::clone(&parent.shared);
        let mut agent_config = (*shared.deps.config).clone();
        agent_config.agent.max_steps = config.max_steps.max(1);
        shared.deps.config = Arc::new(agent_config);
        if mode != parent_mode {
            shared.deps.permissions = Arc::new(scope::ScopedEngine {
                inner: Arc::clone(&parent.shared.deps.permissions),
                mode,
            }) as Arc<dyn PermissionEngine>;
        }
        // The child's items stay in memory: the parent's transcript records its summary.
        shared.deps.transcripts = Arc::new(Unrecorded);
        shared.catalog = ToolCatalog::new(tools);
        shared.subagents = Arc::new(Subagents {
            defs: parent.shared.subagents.defs.clone(),
            depth: depth + 1,
        });
        let shared = Arc::new(shared);
        let deps = &shared.deps;
        let now = deps.clock.now();
        let thread = Thread {
            id,
            created_at: now,
            updated_at: now,
            project_root: root.clone(),
            cwd: cwd.clone(),
            title: Some(format!("{}: {}", def.name, req.title)),
            model: model.clone(),
            mode,
            forked_from: None,
        };
        let memory = deps.memory.load(&root).await.unwrap_or_default();
        let mut system_prompt =
            crate::skills::system_prompt(&shared, crate::prompts::system(&cwd, &root));
        let _ = write!(
            system_prompt,
            "\n\n# You are a subagent\nYou are the `{}` subagent. Another agent gave you one \
             task; nobody can answer questions while you work. Do the task, then reply with a \
             short, complete summary of what you found or did (paths, results, open problems): \
             that reply is all the other agent sees.",
            def.name
        );
        if !def.prompt.trim().is_empty() {
            system_prompt.push_str("\n\n");
            system_prompt.push_str(def.prompt.trim());
        }
        let spill_dir = deps
            .home
            .outputs_dir(&ProjectKey::for_root(&root))
            .join(id.to_string());
        let inner = Arc::new_cyclic(|me| Inner {
            id,
            shared: Arc::clone(&shared),
            events: Emitter::new(
                id,
                Arc::clone(&deps.clock),
                Event::ThreadStarted {
                    thread: thread.clone(),
                },
            ),
            control: Mutex::new(Control {
                model: model.clone(),
                mode,
                reasoning: deps.config.agent.reasoning,
                running: None,
                steers: std::collections::VecDeque::new(),
                approvals: std::collections::HashMap::new(),
                inputs: std::collections::HashMap::new(),
                open_inputs: std::collections::HashSet::new(),
                turn: None,
                closed: false,
                works: 0,
                title: None,
            }),
            state: tokio::sync::Mutex::new(ThreadState {
                thread: thread.clone(),
                items: Vec::new(),
                turns: 0,
                memory: Vec::new(),
                loaded_dirs: Vec::new(),
                mentions: std::collections::HashMap::new(),
                micro_through: None,
                todos: Arc::default(),
                caps: std::collections::HashMap::new(),
                hooks: crate::hooks::ThreadHooks::default(),
                media: crate::media::MediaState::default(),
                checkpoints: crate::checkpoint::ThreadCheckpoints::default(),
                recall: crate::memory::Recall::default(),
            }),
            cwd,
            project_root: root,
            spill_dir,
            system_prompt: std::sync::Mutex::new(system_prompt.into()),
            idle: tokio::sync::Notify::new(),
            mcp: crate::mcp::ThreadMcp::new(me.clone()),
            questions: Arc::new(crate::questions::ThreadQuestions::new(me.clone())),
            parent: Some(parent.id),
        });
        shared.tasks.register(&inner, Some(parent.id));
        let state = ThreadState {
            thread,
            items: Vec::new(),
            turns: 0,
            memory,
            loaded_dirs: Vec::new(),
            mentions: std::collections::HashMap::new(),
            micro_through: None,
            todos: Arc::default(),
            caps: std::collections::HashMap::new(),
            hooks: crate::hooks::ThreadHooks::default(),
            media: crate::media::MediaState::default(),
            checkpoints: crate::checkpoint::ThreadCheckpoints::default(),
            recall: crate::memory::Recall::default(),
        };
        Ok(Self {
            inner,
            state,
            def,
            prompt: req.prompt.clone(),
            model,
            worktree: wt,
        })
    }

    /// Drops a child that will not run.
    async fn discard(self) {
        self.inner.shared.tasks.unregister(self.inner.id);
        if let Some((wt, base)) = &self.worktree {
            let _ = wt.finish(base).await;
        }
    }

    /// Runs the child's one turn; returns how it ended and its summary.
    async fn run(
        mut self,
        parent: &Arc<Inner>,
        call_id: ToolCallId,
        task: Option<TaskHandle>,
        progress: Option<tokio::sync::mpsc::UnboundedSender<String>>,
        cancel: &CancellationToken,
    ) -> Result<(TurnStatus, String), String> {
        let child = Arc::clone(&self.inner);
        parent.events.emit(Event::SubagentStarted {
            subagent: SubagentRun {
                thread_id: child.id,
                parent_call_id: call_id,
                agent: self.def.name.clone(),
                model: self.model.clone(),
                background: task.is_some(),
                task_id: task.as_ref().map(|t| t.id),
            },
        });
        let mut guard = Completed {
            parent: Arc::clone(parent),
            child: child.id,
            status: TurnStatus::Interrupted,
            summary: String::new(),
        };
        let events = child.events.subscribe();
        let forward = tokio::spawn(forward(
            events,
            Arc::downgrade(parent),
            self.def.name.clone(),
            progress,
            task.clone(),
        ));
        let cancel = cancel.child_token();
        child.control().running = Some(cancel.clone());
        let input = UserInput {
            content: vec![UserContent::Text {
                text: self.prompt.clone(),
            }],
        };
        let completed = crate::turn::run(&child, &mut self.state, Work::Turn(input), &cancel).await;
        child.control().running = None;
        child.events.emit(completed);
        child.control().closed = true;
        let status = tokio::time::timeout(std::time::Duration::from_secs(5), forward)
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
            .unwrap_or(if cancel.is_cancelled() {
                TurnStatus::Interrupted
            } else {
                TurnStatus::Failed
            });
        for resource in &child.shared.resources {
            resource.close_thread(&child.id).await;
        }
        child.shared.tasks.unregister(child.id);
        let mut summary = last_text(&self.state);
        let failure = self.state.items.iter().rev().find_map(|i| match &i.kind {
            ItemKind::Error { error } => Some(error.message.clone()),
            _ => None,
        });
        if let Some((wt, base)) = &self.worktree {
            match wt.finish(base).await {
                Ok(true) => {
                    let _ = write!(
                        summary,
                        "\n\n(The subagent worked in the git worktree {} on branch {}; its \
                     changes are there.)",
                        wt.path.display(),
                        wt.branch
                    );
                }
                Ok(false) => {}
                Err(e) => {
                    let _ = write!(summary, "\n\n(The worktree could not be cleaned up: {e})");
                }
            }
        }
        guard.status = status;
        guard.summary.clone_from(&summary);
        drop(guard);
        match status {
            TurnStatus::Failed => {
                Err(failure.unwrap_or_else(|| "the subagent's turn failed".to_owned()))
            }
            _ => Ok((status, summary)),
        }
    }
}

/// Transcript store of a subagent's thread: nothing is written.
struct Unrecorded;

#[async_trait]
impl manthan_store::TranscriptStore for Unrecorded {
    async fn append(
        &self,
        _thread: ThreadId,
        _entries: &[manthan_store::TranscriptEntry],
    ) -> Result<(), manthan_store::StoreError> {
        Ok(())
    }

    async fn load(
        &self,
        _thread: ThreadId,
    ) -> Result<Vec<manthan_store::TranscriptEntry>, manthan_store::StoreError> {
        Ok(Vec::new())
    }
}

/// Emits `subagent_completed` once, also when the run is dropped (the parent was stopped).
struct Completed {
    parent: Arc<Inner>,
    child: ThreadId,
    status: TurnStatus,
    summary: String,
}

impl Drop for Completed {
    fn drop(&mut self) {
        self.parent.events.emit(Event::SubagentCompleted {
            thread_id: self.child,
            status: self.status,
            summary: std::mem::take(&mut self.summary),
        });
        self.parent.shared.tasks.unregister(self.child);
    }
}

/// The child's final answer.
fn last_text(state: &ThreadState) -> String {
    let text = state.items.iter().rev().find_map(|i| match &i.kind {
        ItemKind::AssistantText { text } if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    });
    text.unwrap_or_else(|| "(The subagent ended without an answer.)".to_owned())
}

/// The tools a child gets: the agent's list (or all) from the parent's, without the main
/// thread's own tools, without `task` past `max_depth`, and only reading tools for a
/// read-only agent.
fn child_tools(parent: &Inner, def: &Def, nest: bool) -> Vec<Arc<dyn Tool>> {
    parent
        .shared
        .catalog
        .tools
        .iter()
        .filter(|t| !MAIN_ONLY.contains(&t.name()))
        .filter(|t| nest || (t.name() != TASK_TOOL && t.name() != SEND_MESSAGE_TOOL))
        .filter(|t| !def.read_only || t.kind() == ToolKind::Read || t.name() == TASK_TOOL)
        .filter(|t| {
            def.tools
                .as_ref()
                .is_none_or(|list| list.iter().any(|n| n == t.name()))
        })
        .cloned()
        .collect()
}

/// A short line for a child's tool call.
fn call_line(agent: &str, tool: &str, input: &serde_json::Value) -> String {
    let detail = ["command", "path", "pattern", "url", "query", "description"]
        .iter()
        .find_map(|k| input.get(*k).and_then(serde_json::Value::as_str))
        .unwrap_or_default();
    let detail: String = detail
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(80)
        .collect();
    if detail.is_empty() {
        format!("[{agent}] {tool}\n")
    } else {
        format!("[{agent}] {tool} {detail}\n")
    }
}

/// Passes a child's approvals and nested subagent events to the parent, shows its tool calls
/// and warnings as progress, and returns how its turn ended.
async fn forward(
    mut events: futures::stream::BoxStream<'static, manthan_agent_protocol::EventEnvelope>,
    parent: std::sync::Weak<Inner>,
    agent: String,
    progress: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    task: Option<TaskHandle>,
) -> Option<TurnStatus> {
    let show = |line: String| {
        if let Some(p) = &progress {
            let _ = p.send(line.clone());
        }
        if let Some(t) = &task {
            t.write(&line);
        }
    };
    while let Some(envelope) = events.next().await {
        match envelope.event {
            Event::TurnCompleted { status, .. } => return Some(status),
            Event::ItemStarted { item } => {
                if let ItemKind::ToolCall(call) = &item.kind {
                    show(call_line(&agent, &call.tool, &call.input));
                }
            }
            Event::Warning { message } => show(format!("[{agent}] warning: {message}\n")),
            e @ (Event::ApprovalRequested { .. }
            | Event::SubagentStarted { .. }
            | Event::SubagentCompleted { .. }) => {
                if let Some(parent) = parent.upgrade() {
                    parent.events.emit(e);
                }
            }
            _ => {}
        }
    }
    None
}

/// `send_message`: writes to a running background subagent; it reads the message before
/// its next model call.
pub(crate) struct SendMessageTool {
    pub tasks: Arc<Tasks>,
}

#[async_trait]
impl Tool for SendMessageTool {
    fn name(&self) -> &'static str {
        SEND_MESSAGE_TOOL
    }

    fn description(&self) -> &'static str {
        "Send a message to a subagent running in the background (by its task id): more \
         instructions, an answer, or a request to wrap up. It reads it before its next step."
    }

    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
                "message": {"type": "string"}
            },
            "required": ["task_id", "message"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Internal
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
        let get = |k: &str| {
            input
                .get(k)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
        };
        let task_id = get("task_id")
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| invalid("`task_id` must be a task id such as task_…"))?;
        let message = get("message")
            .filter(|m| !m.is_empty())
            .ok_or_else(|| invalid("`message` (non-empty text) is required"))?;
        let owner = self.tasks.owner_of(ctx.thread_id);
        let child = match self.tasks.subagent_thread(owner, &task_id) {
            Ok(child) => child,
            Err(m) => return Ok(text_output(m, true)),
        };
        let mut control = child.control();
        if control.running.is_none() || control.closed {
            return Ok(text_output(format!("task {task_id} is not running"), true));
        }
        control.steers.push_back(UserInput {
            content: vec![UserContent::Text {
                text: format!("Message from the agent that started you:\n\n{message}"),
            }],
        });
        drop(control);
        Ok(text_output(format!("Sent to task {task_id}."), false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_input_is_checked() {
        let r = parse(&serde_json::json!({"prompt": " find x ", "mode": "plan"})).unwrap();
        assert_eq!(r.agent, DEFAULT_AGENT);
        assert_eq!(r.prompt, "find x");
        assert_eq!(r.title, "find x");
        assert_eq!(r.mode, Some(PermissionMode::Plan));
        assert!(!r.background && !r.worktree);
        assert!(parse(&serde_json::json!({})).is_err());
        assert!(parse(&serde_json::json!({"prompt": "x", "mode": "wide"})).is_err());
        assert!(parse(&serde_json::json!({"prompt": "x", "isolation": "vm"})).is_err());
        assert!(parse(&serde_json::json!({"prompt": "x", "extra": 1})).is_err());
        assert!(parse(&serde_json::json!({"prompt": 3})).is_err());
        let r = parse(&serde_json::json!({"prompt": "x", "isolation": "worktree", "run_in_background": true, "mode": "inherit"})).unwrap();
        assert!(r.worktree && r.background && r.mode.is_none());
    }

    #[test]
    fn files_override_builtins() {
        let file = AgentDefinition::parse(
            "---\nname: explorer\ndescription: mine\ntools: read, grep\n---\nBe brief.",
            "/p/.manthan/agents/explorer.md".into(),
            manthan_extensibility::Source::Project,
        )
        .unwrap();
        let defs = definitions(&[file.clone(), file]);
        assert_eq!(defs.len(), 2);
        let explorer = defs.iter().find(|d| d.name == "explorer").unwrap();
        assert_eq!(explorer.description, "mine");
        assert_eq!(
            explorer.tools,
            Some(vec!["read".to_owned(), "grep".to_owned()])
        );
        assert!(!explorer.read_only);
        assert!(defs.iter().any(|d| d.name == DEFAULT_AGENT));
    }

    #[test]
    fn call_lines_are_short() {
        let line = call_line(
            "explorer",
            "grep",
            &serde_json::json!({"pattern": "fn main"}),
        );
        assert_eq!(line, "[explorer] grep fn main\n");
        assert_eq!(call_line("g", "todo", &serde_json::json!({})), "[g] todo\n");
    }
}
