//! Subagents and background tasks through the real engine with the scripted provider: parent
//! and child turns, depth and mode limits, cancellation, background runs, `send_message`,
//! background shell commands, `monitor`, `Op::KillTask`, schedules, worktrees, the
//! `SubagentStop` hook and approvals asked by a child.

mod common;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use common::*;

use futures::stream::BoxStream;
use manthan_agent_core::{Agent, AgentConfig, CoreAgent, ThreadHandle, ThreadOptions};
use manthan_agent_protocol::{
    ApprovalDecision, ApprovalRequest, Event, EventEnvelope, ItemKind, Op, TaskStatus, ToolKind,
    TurnStatus,
};
use manthan_extensibility::HookEventName;
use manthan_extensibility::hooks::{HookEventData, HookInput, HookOutcome, HookRunner};
use manthan_permissions::testing::StaticPermissionEngine;
use manthan_permissions::{ApprovalUi, AskPrompt, PermissionDecision, PermissionEngine};
use manthan_providers::testing::{ScriptedProvider, ScriptedResponse};
use manthan_providers::{
    ChatRequest, ModelCapabilities, ModelInfo, ModelProvider, ProviderError, ProviderStream,
    TokenCount,
};
use manthan_tools::Tool;
use manthan_tools::testing::FakeTool;
use serde_json::json;

fn config(f: impl FnOnce(&mut AgentConfig)) -> AgentConfig {
    let mut c = test_config();
    c.subagents.enabled = true;
    f(&mut c);
    c
}

struct Setup {
    thread: Arc<dyn ThreadHandle>,
    events: BoxStream<'static, EventEnvelope>,
    provider: Arc<ScriptedProvider>,
}

async fn setup_with(
    script: Vec<ScriptedResponse>,
    tools: Vec<Arc<dyn Tool>>,
    permissions: Arc<dyn PermissionEngine>,
    approvals: Arc<dyn ApprovalUi>,
    config: AgentConfig,
    options: ThreadOptions,
    build: impl FnOnce(CoreAgent) -> CoreAgent,
) -> Setup {
    let provider = Arc::new(ScriptedProvider::new("fake", script));
    let (deps, _store) = deps(provider.clone(), tools, permissions, approvals, config);
    let agent = build(CoreAgent::new(deps).with_subagents(&[]));
    let thread = agent.start_thread(options).await.unwrap();
    let events = thread.subscribe();
    Setup {
        thread,
        events,
        provider,
    }
}

async fn setup(
    script: Vec<ScriptedResponse>,
    tools: Vec<Arc<dyn Tool>>,
    config: AgentConfig,
) -> Setup {
    setup_with(
        script,
        tools,
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(manthan_permissions::testing::ScriptedApprovalUi::default()),
        config,
        options(),
        |a| a,
    )
    .await
}

fn tool_names(request: &ChatRequest) -> Vec<String> {
    request.tools.iter().map(|t| t.name.clone()).collect()
}

fn results(events: &[EventEnvelope]) -> Vec<(String, bool)> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::ItemCompleted { item } => match &item.kind {
                ItemKind::ToolResult(r) => Some((r.output.content.clone(), r.output.is_error)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn completed(events: &[EventEnvelope]) -> Vec<(TurnStatus, String)> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::SubagentCompleted {
                status, summary, ..
            } => Some((*status, summary.clone())),
            _ => None,
        })
        .collect()
}

async fn until_task(
    events: &mut BoxStream<'static, EventEnvelope>,
    status: TaskStatus,
) -> Vec<EventEnvelope> {
    until(
        events,
        |e| matches!(e, Event::TaskUpdated { task } if task.status == status),
    )
    .await
}

fn task_id_of(events: &[EventEnvelope]) -> manthan_agent_protocol::TaskId {
    events
        .iter()
        .find_map(|e| match &e.event {
            Event::TaskUpdated { task } => Some(task.id),
            _ => None,
        })
        .expect("a task event")
}

#[tokio::test]
async fn a_child_runs_in_its_own_context_and_returns_its_summary() {
    let read = Arc::new(FakeTool::new("read", ToolKind::Read, "file text"));
    let mut s = setup(
        vec![
            calls(&[("c1", "task", json!({"agent": "explorer", "prompt": "Find the parser.", "description": "find parser"}))]),
            calls(&[("k1", "read", json!({"path": "src/lib.rs"}))]),
            text("The parser is in src/parse.rs."),
            text("Done."),
        ],
        vec![read.clone(), Arc::new(FakeTool::new("write", ToolKind::Edit, "ok"))],
        config(|_| {}),
    )
    .await;
    s.thread
        .submit(Op::StartTurn {
            input: input("look"),
        })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let started = events.iter().find_map(|e| match &e.event {
        Event::SubagentStarted { subagent } => Some(subagent.clone()),
        _ => None,
    });
    let started = started.expect("subagent_started");
    assert_eq!(started.agent, "explorer");
    assert!(!started.background);
    assert_eq!(started.parent_call_id.0, "c1");
    assert_eq!(
        completed(&events),
        vec![(
            TurnStatus::Completed,
            "The parser is in src/parse.rs.".to_owned()
        )]
    );
    assert_eq!(
        results(&events)[0],
        ("The parser is in src/parse.rs.".to_owned(), false)
    );
    assert_eq!(read.calls().len(), 1);
    let requests = s.provider.requests();
    assert_eq!(requests.len(), 4);
    // The child starts empty: only its prompt, its own system prompt, reading tools only,
    // and no subagent tool (max_depth 1).
    let child = &requests[1];
    let seen_child = seen(child);
    assert!(seen_child.contains("Find the parser."), "{seen_child}");
    assert!(!seen_child.contains("look"), "{seen_child}");
    assert!(child.system.join("\n").contains("`explorer` subagent"));
    assert_eq!(tool_names(child), vec!["read".to_owned()]);
    assert!(tool_names(&requests[0]).contains(&"task".to_owned()));
    // The parent sees only the summary.
    assert!(seen(&requests[3]).contains("The parser is in src/parse.rs."));
    assert!(!seen(&requests[3]).contains("file text"));
}

#[tokio::test]
async fn depth_is_limited() {
    // max_depth 2: the child may start one more level, the grandchild may not.
    let mut s = setup(
        vec![
            calls(&[("c1", "task", json!({"prompt": "level one"}))]),
            calls(&[("c2", "task", json!({"prompt": "level two"}))]),
            calls(&[("c3", "task", json!({"prompt": "level three"}))]),
            text("grandchild done"),
            text("child done"),
            text("parent done"),
        ],
        vec![],
        config(|c| c.subagents.max_depth = 2),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let requests = s.provider.requests();
    assert!(tool_names(&requests[1]).contains(&"task".to_owned()));
    assert!(!tool_names(&requests[2]).contains(&"task".to_owned()));
    // The grandchild's call of a tool it does not have is refused by the engine.
    let summaries: Vec<String> = completed(&events).into_iter().map(|c| c.1).collect();
    assert_eq!(
        summaries,
        vec!["grandchild done".to_owned(), "child done".to_owned()]
    );
}

#[tokio::test]
async fn a_wider_mode_is_refused() {
    let mut s = setup(
        vec![
            calls(&[("c1", "task", json!({"prompt": "x", "mode": "bypass"}))]),
            text("ok"),
        ],
        vec![],
        config(|_| {}),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    let (content, is_error) = results(&events).remove(0);
    assert!(is_error);
    assert!(content.contains("wider mode"), "{content}");
    assert_eq!(completed(&events), Vec::new());
    assert_eq!(s.provider.requests().len(), 2);
}

#[tokio::test]
async fn a_narrower_mode_holds_in_the_child() {
    let write = Arc::new(FakeTool::new("write", ToolKind::Edit, "written"));
    let mut s = setup(
        vec![
            calls(&[("c1", "task", json!({"prompt": "edit it", "mode": "plan"}))]),
            calls(&[("k1", "write", json!({"path": "a.txt"}))]),
            text("could not write"),
            text("ok"),
        ],
        vec![write.clone()],
        config(|_| {}),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(write.calls().is_empty(), "plan mode refused the write");
    let child = seen(&s.provider.requests()[2]);
    assert!(child.contains("plan mode"), "{child}");
}

#[tokio::test]
async fn unknown_agents_and_disabled_features_are_errors_for_the_model() {
    let mut s = setup(
        vec![
            calls(&[
                ("c1", "task", json!({"agent": "nobody", "prompt": "x"})),
                (
                    "c2",
                    "task",
                    json!({"prompt": "x", "isolation": "worktree"}),
                ),
            ]),
            text("ok"),
        ],
        vec![],
        config(|c| c.subagents.worktrees = false),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    let r = results(&events);
    assert!(
        r[0].1 && r[0].0.contains("no agent named `nobody`"),
        "{r:?}"
    );
    assert!(r[0].0.contains("general, explorer"), "{r:?}");
    assert!(
        r[1].1 && r[1].0.contains("worktree isolation is off"),
        "{r:?}"
    );
}

#[tokio::test]
async fn subagents_are_off_by_default() {
    let mut s = setup(vec![text("hi")], vec![], test_config()).await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until_done(&mut s.events).await;
    let names = tool_names(&s.provider.requests()[0]);
    for tool in ["task", "send_message", "monitor", "schedule"] {
        assert!(!names.contains(&tool.to_owned()), "{names:?}");
    }
}

#[tokio::test]
async fn a_child_error_comes_back_as_a_tool_error() {
    let mut s = setup(
        vec![
            calls(&[("c1", "task", json!({"prompt": "x"}))]),
            Err(ProviderError::InvalidRequest("the model broke".to_owned())),
            text("handled"),
        ],
        vec![],
        config(|_| {}),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let (content, is_error) = results(&events).remove(0);
    assert!(
        is_error && content.starts_with("The subagent failed"),
        "{content}"
    );
    assert_eq!(completed(&events)[0].0, TurnStatus::Failed);
}

#[tokio::test]
async fn interrupting_the_parent_cancels_the_child() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut s = setup(
        vec![
            calls(&[("c1", "task", json!({"prompt": "slow"}))]),
            calls(&[("k1", "slow", json!({"tag": "a"}))]),
            text("never"),
        ],
        vec![Arc::new(SlowTool::new(
            "slow",
            ToolKind::Read,
            30_000,
            &log,
        ))],
        config(|_| {}),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until(&mut s.events, |e| {
        matches!(e, Event::SubagentStarted { .. })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    s.thread.submit(Op::Interrupt).await.unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(status(&events), TurnStatus::Interrupted);
    assert_eq!(completed(&events)[0].0, TurnStatus::Interrupted);
    assert_eq!(s.provider.requests().len(), 2);
}

/// Sends subagent requests to `child` and the rest to `parent`, so threads running at the
/// same time each get their own script.
struct Routed {
    parent: Arc<ScriptedProvider>,
    child: Arc<ScriptedProvider>,
}

#[async_trait]
impl ModelProvider for Routed {
    fn name(&self) -> &'static str {
        "fake"
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn capabilities(&self, model: &str) -> Result<ModelCapabilities, ProviderError> {
        self.parent.capabilities(model).await
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ProviderStream, ProviderError> {
        if request.system.join("\n").contains("You are a subagent") {
            self.child.stream_chat(request).await
        } else {
            self.parent.stream_chat(request).await
        }
    }

    async fn count_tokens(&self, request: &ChatRequest) -> Result<TokenCount, ProviderError> {
        self.parent.count_tokens(request).await
    }
}

async fn routed(
    parent: Vec<ScriptedResponse>,
    child: Vec<ScriptedResponse>,
    tools: Vec<Arc<dyn Tool>>,
    config: AgentConfig,
) -> (Setup, Arc<ScriptedProvider>) {
    let parent = Arc::new(ScriptedProvider::new("fake", parent));
    let child = Arc::new(ScriptedProvider::new("fake", child));
    let provider = Arc::new(Routed {
        parent: parent.clone(),
        child: child.clone(),
    });
    let (deps, _store) = deps(
        provider,
        tools,
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(manthan_permissions::testing::ScriptedApprovalUi::default()),
        config,
    );
    let agent = CoreAgent::new(deps).with_subagents(&[]);
    let thread = agent.start_thread(options()).await.unwrap();
    let events = thread.subscribe();
    (
        Setup {
            thread,
            events,
            provider: parent,
        },
        child,
    )
}

#[tokio::test]
async fn a_background_child_reports_back_and_takes_messages() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (mut s, child) = routed(
        vec![
            calls(&[(
                "c1",
                "task",
                json!({"prompt": "work", "run_in_background": true}),
            )]),
            text("started it"),
        ],
        vec![
            // The child's first step runs a slow tool; the message arrives meanwhile.
            calls(&[("k1", "slow", json!({"tag": "a"}))]),
            text("child result"),
        ],
        vec![Arc::new(SlowTool::new("slow", ToolKind::Read, 800, &log))],
        config(|c| c.subagents.background_tasks = true),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    let id = task_id_of(&events);
    assert!(results(&events)[0].0.contains("in the background"));
    let find = |events: &[EventEnvelope]| {
        events.iter().find_map(|e| match &e.event {
            Event::SubagentStarted { subagent } => Some(subagent.clone()),
            _ => None,
        })
    };
    let started = match find(&events) {
        Some(started) => started,
        None => find(
            &until(&mut s.events, |e| {
                matches!(e, Event::SubagentStarted { .. })
            })
            .await,
        )
        .unwrap(),
    };
    assert!(started.background);
    assert_eq!(started.task_id, Some(id));
    // The parent's turn ended while the child still runs; a message reaches it.
    s.provider.push(calls(&[(
        "c2",
        "send_message",
        json!({"task_id": id.to_string(), "message": "use tabs"}),
    )]));
    s.provider.push(text("sent"));
    s.thread
        .submit(Op::StartTurn {
            input: input("tell it"),
        })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(results(&events)[0], (format!("Sent to task {id}."), false));
    let events = until_task(&mut s.events, TaskStatus::Completed).await;
    assert_eq!(
        completed(&events),
        vec![(TurnStatus::Completed, "child result".to_owned())]
    );
    let requests = child.requests();
    assert!(
        seen(&requests[1]).contains("use tabs"),
        "the child read the message"
    );
    // A message to an ended task is refused; the result waits for the next turn.
    s.provider.push(calls(&[(
        "c3",
        "send_message",
        json!({"task_id": id.to_string(), "message": "more"}),
    )]));
    s.provider.push(text("ok"));
    s.thread
        .submit(Op::StartTurn {
            input: input("again"),
        })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    let r = results(&events);
    assert!(r[0].1 && r[0].0.contains("has ended"), "{r:?}");
    let parent = s.provider.requests();
    assert!(
        seen(&parent[4]).contains("finished:\n\nchild result"),
        "{}",
        seen(&parent[4])
    );
}

#[tokio::test]
async fn a_background_child_can_be_killed() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let (mut s, _child) = routed(
        vec![
            calls(&[(
                "c1",
                "task",
                json!({"prompt": "work", "run_in_background": true}),
            )]),
            text("started"),
        ],
        vec![calls(&[("k1", "slow", json!({"tag": "a"}))]), text("never")],
        vec![Arc::new(SlowTool::new(
            "slow",
            ToolKind::Read,
            30_000,
            &log,
        ))],
        config(|c| c.subagents.background_tasks = true),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    let id = task_id_of(&events);
    s.thread.submit(Op::KillTask { task_id: id }).await.unwrap();
    until_task(&mut s.events, TaskStatus::Killed).await;
    let events = until(&mut s.events, |e| {
        matches!(e, Event::SubagentCompleted { .. })
    })
    .await;
    assert_eq!(completed(&events)[0].0, TurnStatus::Interrupted);
    // A second kill and an unknown id are errors.
    assert!(s.thread.submit(Op::KillTask { task_id: id }).await.is_err());
    assert!(
        s.thread
            .submit(Op::KillTask {
                task_id: manthan_agent_protocol::TaskId::new_v7()
            })
            .await
            .is_err()
    );
}

fn bash_tool() -> Arc<dyn Tool> {
    Arc::new(manthan_tools::bash::BashTool::new())
}

#[cfg(unix)]
#[tokio::test]
async fn background_shell_commands_run_as_tasks_and_monitor_reads_them() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut opts = options();
    opts.cwd = root.clone();
    opts.project_root = root;
    let mut s = setup_with(
        vec![
            calls(&[(
                "c1",
                "bash",
                json!({"command": "echo hello; echo oops >&2", "run_in_background": true}),
            )]),
            text("started"),
        ],
        vec![bash_tool()],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(manthan_permissions::testing::ScriptedApprovalUi::default()),
        config(|c| c.subagents.background_tasks = true),
        opts,
        |a| a,
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let first = until_done(&mut s.events).await;
    let id = task_id_of(&first);
    let done = until_task(&mut s.events, TaskStatus::Completed).await;
    let task = done.iter().find_map(|e| match &e.event {
        Event::TaskUpdated { task } => Some(task.clone()),
        _ => None,
    });
    let task = task.unwrap();
    assert_eq!(task.kind, manthan_agent_protocol::TaskKind::Shell);
    assert_eq!(task.exit_code, Some(0));
    assert!(task.ended_at.is_some());
    s.provider.push(calls(&[(
        "c2",
        "monitor",
        json!({"task_id": id.to_string()}),
    )]));
    s.provider.push(calls(&[(
        "c3",
        "monitor",
        json!({"task_id": id.to_string()}),
    )]));
    s.provider.push(calls(&[("c4", "monitor", json!({}))]));
    s.provider.push(text("seen"));
    s.thread
        .submit(Op::StartTurn {
            input: input("check"),
        })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    let r = results(&events);
    assert!(
        r[0].0.contains("completed, exit code 0")
            && r[0].0.contains("hello")
            && r[0].0.contains("oops"),
        "{r:?}"
    );
    assert!(r[1].0.contains("No new output."), "{r:?}");
    assert!(r[2].0.contains("shell  completed  echo hello"), "{r:?}");
    // The finished command's notice joined the next turn.
    let requests = s.provider.requests();
    assert!(
        seen(&requests[2]).contains("finished with exit code 0"),
        "{}",
        seen(&requests[2])
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_background_shell_command_can_be_killed_and_monitor_waits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut opts = options();
    opts.cwd = root.clone();
    opts.project_root = root;
    let mut s = setup_with(
        vec![
            calls(&[(
                "c1",
                "bash",
                json!({"command": "echo ready; sleep 30", "run_in_background": true}),
            )]),
            text("started"),
        ],
        vec![bash_tool()],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(manthan_permissions::testing::ScriptedApprovalUi::default()),
        config(|c| {
            c.subagents.background_tasks = true;
            c.subagents.max_background_tasks = 1;
        }),
        opts,
        |a| a,
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let first = until_done(&mut s.events).await;
    let id = task_id_of(&first);
    // monitor waits for the text; a second background command is over the limit.
    s.provider.push(calls(&[(
        "c2",
        "monitor",
        json!({"task_id": id.to_string(), "wait_seconds": 10, "until": "ready"}),
    )]));
    s.provider.push(calls(&[(
        "c3",
        "bash",
        json!({"command": "sleep 1", "run_in_background": true}),
    )]));
    s.provider.push(text("ok"));
    s.thread
        .submit(Op::StartTurn {
            input: input("wait"),
        })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    let r = results(&events);
    assert!(
        r[0].0.contains("is running") && r[0].0.contains("ready"),
        "{r:?}"
    );
    assert!(r[1].1 && r[1].0.contains("limit is 1"), "{r:?}");
    s.thread.submit(Op::KillTask { task_id: id }).await.unwrap();
    until_task(&mut s.events, TaskStatus::Killed).await;
}

#[cfg(unix)]
#[tokio::test]
async fn shutting_down_stops_background_commands() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let marker = root.join("marker");
    let mut opts = options();
    opts.cwd = root.clone();
    opts.project_root = root;
    let command = format!("sleep 1; touch {}", marker.display());
    let mut s = setup_with(
        vec![
            calls(&[(
                "c1",
                "bash",
                json!({"command": command, "run_in_background": true}),
            )]),
            text("started"),
        ],
        vec![bash_tool()],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(manthan_permissions::testing::ScriptedApprovalUi::default()),
        config(|c| c.subagents.background_tasks = true),
        opts,
        |a| a,
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until_done(&mut s.events).await;
    s.thread.shutdown().await.unwrap();
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(!marker.exists(), "the command was killed with the session");
}

#[tokio::test]
async fn a_schedule_starts_turns_while_the_session_is_open() {
    let mut s = setup(
        vec![
            calls(&[(
                "c1",
                "schedule",
                json!({"prompt": "check the build", "every_seconds": 1, "times": 2}),
            )]),
            text("scheduled"),
            text("first run"),
            text("second run"),
        ],
        vec![],
        config(|c| c.subagents.scheduled_tasks = true),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert!(results(&events)[0].0.contains("every 1 s, 2 times"));
    let events = until_task(&mut s.events, TaskStatus::Completed).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, Event::TurnStarted { .. }))
    );
    until_done(&mut s.events).await;
    let requests = s.provider.requests();
    assert_eq!(requests.len(), 4);
    assert!(seen(&requests[3]).contains("check the build"));
}

#[tokio::test]
async fn schedule_input_is_checked() {
    let mut s = setup(
        vec![
            calls(&[
                ("c1", "schedule", json!({"prompt": "x"})),
                ("c2", "schedule", json!({"prompt": "", "after_seconds": 5})),
                ("c3", "schedule", json!({"prompt": "x", "after_seconds": 0})),
            ]),
            text("ok"),
        ],
        vec![],
        config(|c| c.subagents.scheduled_tasks = true),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert!(
        results(&events).iter().all(|r| r.1),
        "{:?}",
        results(&events)
    );
}

type Answer = dyn Fn(&HookInput) -> Option<HookOutcome> + Send + Sync;

struct Hooks {
    answer: Box<Answer>,
    seen: Mutex<Vec<HookEventData>>,
}

#[async_trait]
impl HookRunner for Hooks {
    fn wants(&self, _event: HookEventName) -> bool {
        true
    }

    async fn run(&self, input: HookInput) -> HookOutcome {
        let out = (self.answer)(&input);
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(input.event);
        out.unwrap_or_default()
    }
}

#[tokio::test]
async fn subagent_stop_fires_when_a_child_ends() {
    let hooks = Arc::new(Hooks {
        answer: Box::new(|_| None),
        seen: Mutex::new(Vec::new()),
    });
    let runner: Arc<dyn HookRunner> = hooks.clone();
    let mut s = setup_with(
        vec![
            calls(&[("c1", "task", json!({"prompt": "x"}))]),
            text("child"),
            text("parent"),
        ],
        vec![],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(manthan_permissions::testing::ScriptedApprovalUi::default()),
        config(|c| c.hooks.enabled = true),
        options(),
        move |a| a.with_hooks(runner),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until_done(&mut s.events).await;
    let seen = hooks.seen.lock().unwrap().clone();
    let stops: Vec<&HookEventData> = seen
        .iter()
        .filter(|e| {
            matches!(
                e,
                HookEventData::Stop { .. } | HookEventData::SubagentStop { .. }
            )
        })
        .collect();
    assert!(
        matches!(stops[0], HookEventData::SubagentStop { .. }),
        "{stops:?}"
    );
    assert!(matches!(stops[1], HookEventData::Stop { .. }), "{stops:?}");
    let starts = seen
        .iter()
        .filter(|e| matches!(e, HookEventData::SessionStart { .. }))
        .count();
    assert_eq!(starts, 1, "a subagent is not a new session");
}

/// Never answers: approvals come through `Op::Approve`.
struct SilentUi;

#[async_trait]
impl ApprovalUi for SilentUi {
    async fn ask(&self, _request: ApprovalRequest) -> ApprovalDecision {
        futures::future::pending().await
    }
}

#[tokio::test]
async fn a_childs_approval_reaches_the_client_and_its_answer_the_child() {
    let write = Arc::new(FakeTool::new("write", ToolKind::Edit, "written"));
    let engine = StaticPermissionEngine::allow_all().with(
        "write",
        PermissionDecision::Ask(AskPrompt {
            reason: "writes".to_owned(),
            suggested_rules: vec![],
        }),
    );
    let mut s = setup_with(
        vec![
            calls(&[("c1", "task", json!({"prompt": "write it"}))]),
            calls(&[("k1", "write", json!({"path": "a"}))]),
            text("wrote"),
            text("ok"),
        ],
        vec![write.clone()],
        Arc::new(engine),
        Arc::new(SilentUi),
        config(|_| {}),
        options(),
        |a| a,
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until(&mut s.events, |e| {
        matches!(e, Event::ApprovalRequested { .. })
    })
    .await;
    let request = events.iter().find_map(|e| match &e.event {
        Event::ApprovalRequested { request } => Some(request.clone()),
        _ => None,
    });
    let request = request.unwrap();
    assert_ne!(
        request.thread_id,
        s.thread.id(),
        "asked by the child's thread"
    );
    s.thread
        .submit(Op::Approve {
            approval_id: request.approval_id,
            decision: ApprovalDecision::AllowOnce,
        })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert_eq!(write.calls().len(), 1);
    assert_eq!(completed(&events)[0].1, "wrote");
}

#[tokio::test]
async fn parallel_children_respect_max_parallel() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut s = setup(
        vec![
            calls(&[
                ("c1", "task", json!({"prompt": "one"})),
                ("c2", "task", json!({"prompt": "two"})),
            ]),
            calls(&[("k1", "slow", json!({"tag": "a"}))]),
            text("first"),
            calls(&[("k2", "slow", json!({"tag": "b"}))]),
            text("second"),
            text("both"),
        ],
        vec![Arc::new(SlowTool::new("slow", ToolKind::Read, 100, &log))],
        config(|c| c.subagents.max_parallel = 1),
    )
    .await;
    s.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut s.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    // One slot: the second child starts only after the first ended.
    let order: Vec<&str> = events
        .iter()
        .filter_map(|e| match &e.event {
            Event::SubagentStarted { .. } => Some("start"),
            Event::SubagentCompleted { .. } => Some("end"),
            _ => None,
        })
        .collect();
    assert_eq!(order, vec!["start", "end", "start", "end"]);
    let mut summaries: Vec<String> = completed(&events).into_iter().map(|c| c.1).collect();
    summaries.sort();
    assert_eq!(summaries, vec!["first".to_owned(), "second".to_owned()]);
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

#[tokio::test]
async fn a_worktree_child_works_in_its_own_checkout() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path().canonicalize().unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["config", "user.email", "t@example.invalid"]);
    git(&root, &["config", "user.name", "t"]);
    std::fs::write(root.join("a.txt"), "a").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    let home = tempfile::tempdir().unwrap();
    let mut opts = options();
    opts.cwd = root.clone();
    opts.project_root = root.clone();
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        vec![
            calls(&[(
                "c1",
                "task",
                json!({"prompt": "change", "isolation": "worktree"}),
            )]),
            calls(&[("k1", "write", json!({"path": "b.txt", "content": "b\n"}))]),
            text("made b.txt"),
            text("ok"),
        ],
    ));
    let write: Arc<dyn Tool> = Arc::new(manthan_tools::write::WriteTool::new(Arc::new(
        manthan_tools::state::FileState::default(),
    )));
    let (mut d, _store) = deps(
        provider.clone(),
        vec![write],
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(manthan_permissions::testing::ScriptedApprovalUi::default()),
        config(|_| {}),
    );
    d.home = manthan_store::ManthanHome::new(home.path());
    let agent = CoreAgent::new(d).with_subagents(&[]);
    let thread = agent.start_thread(opts).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let summary = &completed(&events)[0].1;
    assert!(
        summary.contains("git worktree") && summary.contains("manthan/agent-"),
        "{summary}"
    );
    assert!(
        !root.join("b.txt").exists(),
        "the main checkout is untouched"
    );
    let worktrees = std::fs::read_dir(home.path().join("worktrees"))
        .unwrap()
        .count();
    assert_eq!(worktrees, 1);
    thread.shutdown().await.unwrap();
}
