//! `manthan mcp serve`: this agent as an MCP server over stdio. It offers the built-in tools
//! (`read`, `edit`, `bash`, ...) and `run_agent`, which runs a whole task as one agent turn
//! and answers with the agent's last message.
//!
//! Every call goes through this project's permission rules, as the agent's own calls do.
//! Nobody is there to approve, so a call the rules would ask about is refused with the rule
//! that would allow it (as in `manthan exec`); `run_agent` turns refuse the same way.

use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt as _;
use manthan_agent_core::Agent as _;
use manthan_agent_protocol::{Event, ItemKind, Op, ThreadId, ToolCallId, UserContent, UserInput};
use manthan_mcp::serve::{ServeBackend, ServedResult, ServedTool};
use manthan_permissions::{PermissionDecision, PermissionRequest};
use manthan_store::ProjectKey;
use manthan_tools::{Tool, ToolContext};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::runtime::Runtime;

/// The tool that runs a task as an agent turn.
pub const RUN_AGENT: &str = "run_agent";

/// Built-in tools left out: they only make sense inside a session (the plan list, questions
/// to the user).
const LEFT_OUT: &[&str] = &["todo", "ask_user"];

/// The backend: the runtime's built-in tools and its agent.
pub struct CliBackend {
    runtime: Arc<Runtime>,
    tools: Vec<Arc<dyn Tool>>,
    tools_config: Arc<manthan_tools::ToolsConfig>,
    /// The shell `bash` calls share (so `cd` carries over between calls).
    shell: ThreadId,
}

impl CliBackend {
    /// The backend for `runtime`.
    #[must_use]
    pub fn new(runtime: Runtime) -> Self {
        let tools = manthan_agent_core::setup::builtin_tools(&runtime.config)
            .tools
            .into_iter()
            .filter(|t| !LEFT_OUT.contains(&t.name()))
            .collect();
        let tools_config = Arc::new(manthan_agent_core::setup::effective_tools_config(
            &runtime.config,
        ));
        Self {
            runtime: Arc::new(runtime),
            tools,
            tools_config,
            shell: ThreadId::new_v7(),
        }
    }

    fn context(&self, cancel: CancellationToken) -> ToolContext {
        let rt = &self.runtime;
        ToolContext {
            thread_id: self.shell,
            call_id: ToolCallId(format!("mcp-{}", crate::files::now_ms())),
            project_root: rt.project.root.clone(),
            cwd: rt.project.cwd.clone(),
            spill_dir: rt
                .home
                .outputs_dir(&ProjectKey::for_root(&rt.project.root))
                .join("mcp-serve"),
            cancel,
            progress: None,
            todos: Arc::default(),
            config: Arc::clone(&self.tools_config),
            sandbox: rt.sandbox.as_ref().and_then(|s| s.sandbox.clone()),
            media: None,
            questions: None,
        }
    }

    async fn run_tool(
        &self,
        tool: &Arc<dyn Tool>,
        input: Value,
        cancel: CancellationToken,
    ) -> ServedResult {
        let ctx = self.context(cancel);
        let target = match tool.permission_target(&input, &ctx) {
            Ok(t) => t,
            Err(e) => return error(e.to_string()),
        };
        let request = PermissionRequest {
            tool: tool.name().to_owned(),
            kind: tool.kind(),
            target,
            input: input.clone(),
            project_root: self.runtime.project.root.clone(),
        };
        match self.runtime.permissions.check(&request) {
            PermissionDecision::Allow { .. } => {}
            PermissionDecision::Deny(reason) => {
                return error(format!("Permission denied: {}", reason.message));
            }
            PermissionDecision::Ask(ask) => {
                let hint = ask.suggested_rules.first().map_or_else(String::new, |r| {
                    format!(" Allow it with a settings rule such as {r}.")
                });
                return error(format!(
                    "this call needs approval ({}), and `manthan mcp serve` cannot ask.{hint}",
                    ask.reason
                ));
            }
        }
        match tool.run(input, ctx).await {
            Ok(out) => ServedResult {
                text: out.content,
                is_error: out.is_error,
            },
            Err(e) => error(format!("{} failed: {e}", tool.name())),
        }
    }

    async fn run_agent(&self, arguments: &Value, cancel: CancellationToken) -> ServedResult {
        let Some(task) = arguments
            .get("task")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return error("run_agent needs a task (a string)".into());
        };
        let rt = &self.runtime;
        let options = match rt.thread_options() {
            Ok(o) => o,
            Err(e) => return error(e.to_string()),
        };
        let thread = match rt.agent.start_thread(options).await {
            Ok(t) => t,
            Err(e) => return error(e.to_string()),
        };
        let mut events = thread.subscribe();
        if let Err(e) = thread
            .submit(Op::StartTurn {
                input: UserInput {
                    content: vec![UserContent::Text {
                        text: task.to_owned(),
                    }],
                },
            })
            .await
        {
            return error(e.message);
        }
        let mut answer = None;
        let mut failure = None;
        let mut interrupted = false;
        loop {
            let envelope = tokio::select! {
                e = events.next() => e,
                () = cancel.cancelled(), if !interrupted => {
                    interrupted = true;
                    let _ = thread.submit(Op::Interrupt).await;
                    continue;
                }
            };
            let Some(envelope) = envelope else { break };
            match envelope.event {
                Event::ItemCompleted { item } => {
                    if let ItemKind::AssistantText { text } = item.kind {
                        answer = Some(text);
                    }
                }
                Event::TurnCompleted { status, error, .. } => {
                    if let Some(e) = error {
                        failure = Some(e.message);
                    } else if status != manthan_agent_protocol::TurnStatus::Completed {
                        failure = Some(format!("the turn ended: {status:?}"));
                    }
                    break;
                }
                _ => {}
            }
        }
        let id = thread.id();
        let _ = thread.shutdown().await;
        match (answer, failure) {
            (Some(text), None) => ServedResult {
                text: format!("{text}\n\n(session {id})"),
                is_error: false,
            },
            (answer, Some(why)) => error(match answer {
                Some(text) => format!("{text}\n\n{why}"),
                None => why,
            }),
            (None, None) => error("the agent gave no answer".into()),
        }
    }
}

fn error(text: String) -> ServedResult {
    ServedResult {
        text,
        is_error: true,
    }
}

/// The `run_agent` tool as listed.
fn run_agent_tool() -> ServedTool {
    ServedTool {
        name: RUN_AGENT.to_owned(),
        description: "Runs a coding task with the Manthan agent in this project (it reads, \
                      edits and runs commands under the project's permission rules) and \
                      returns its final answer."
            .to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "task": {"type": "string", "description": "What the agent should do."}
            },
            "required": ["task"]
        }),
        read_only: false,
    }
}

#[async_trait]
impl ServeBackend for CliBackend {
    fn tools(&self) -> Vec<ServedTool> {
        let mut out: Vec<ServedTool> = self
            .tools
            .iter()
            .map(|t| ServedTool {
                name: t.name().to_owned(),
                description: t.description().to_owned(),
                input_schema: t.input_schema(),
                read_only: t.is_read_only(),
            })
            .collect();
        out.push(run_agent_tool());
        out
    }

    async fn call(&self, name: &str, arguments: Value, cancel: CancellationToken) -> ServedResult {
        if name == RUN_AGENT {
            return self.run_agent(&arguments, cancel).await;
        }
        match self.tools.iter().find(|t| t.name() == name) {
            Some(tool) => self.run_tool(tool, arguments, cancel).await,
            None => error(format!("no tool named {name}")),
        }
    }
}
