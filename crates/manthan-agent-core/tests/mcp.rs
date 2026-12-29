//! MCP in the loop, with the scripted provider and a real rmcp client talking to the scripted
//! server in-process: tools offered and called, deferred loading, elicitation, sampling,
//! images and the output cap, resource mentions, prompts as commands, server states; plus
//! the permission check's thread and call ids and the session sandbox in tools.

#![allow(clippy::too_many_lines, clippy::assert_is_empty)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::*;
use manthan_agent_core::mcp::McpSetup;
use manthan_agent_core::{Agent, AgentConfig, CoreAgent, ThreadHandle};
use manthan_agent_protocol::{
    ApprovalDecision, Event, EventEnvelope, InputResponse, McpServerState, Op, PermissionTarget,
    ToolKind, ToolOutput, TurnStatus, UserContent, UserInput,
};
use manthan_mcp::client::Offers;
use manthan_mcp::testing::server::{FakeKind, FakeServer, connect_in_process};
use manthan_mcp::{
    ClientHandlers, McpClient, McpConnector, McpError, McpScope, McpServerConfig, ScopedServer,
    SkipReason, SkippedServer,
};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_permissions::{AuditLog, Audited, PermissionEngine};
use manthan_providers::testing::ScriptedProvider;
use manthan_store::ManthanHome;
use manthan_tools::{Tool, ToolContext, ToolError};
use serde_json::json;

/// Connects `fake` in-process to the scripted server; `locked` needs sign-in; anything else
/// fails to start.
struct InProcess;

#[async_trait]
impl McpConnector for InProcess {
    async fn connect(
        &self,
        server: &ScopedServer,
        handlers: Arc<dyn ClientHandlers>,
    ) -> Result<Arc<dyn McpClient>, McpError> {
        match server.name.as_str() {
            "fake" => {
                let offers = Offers {
                    sampling: true,
                    elicitation: true,
                };
                let c = connect_in_process(
                    FakeServer::new(FakeKind::Scripted),
                    "fake",
                    handlers,
                    offers,
                )
                .await?;
                Ok(Arc::new(c))
            }
            "locked" => Err(McpError::NeedsAuth("locked".into())),
            other => Err(McpError::Connect {
                server: other.into(),
                message: "spawn failed".into(),
            }),
        }
    }
}

fn server(name: &str) -> ScopedServer {
    ScopedServer {
        name: name.into(),
        scope: McpScope::User,
        config: McpServerConfig::Stdio {
            command: "x".into(),
            args: vec![],
            env: std::collections::BTreeMap::default(),
            cwd: None,
        },
    }
}

fn setup(names: &[&str]) -> McpSetup {
    McpSetup {
        connector: Arc::new(InProcess),
        servers: names.iter().map(|n| server(n)).collect(),
        skipped: Vec::new(),
        roots: vec![PathBuf::from("/work/shared")],
    }
}

fn mcp_config() -> AgentConfig {
    let mut c = test_config();
    c.mcp.enabled = true;
    c
}

struct World {
    thread: Arc<dyn ThreadHandle>,
    provider: Arc<ScriptedProvider>,
    events: futures::stream::BoxStream<'static, EventEnvelope>,
    _home: tempfile::TempDir,
}

async fn world(
    script: Vec<manthan_providers::testing::ScriptedResponse>,
    config: AgentConfig,
    approvals: Arc<ScriptedApprovalUi>,
    mcp: McpSetup,
) -> World {
    world_with(script, config, approvals, mcp, true).await
}

/// `input_requests`: the client shows questions (`CoreAgent::with_input_requests`).
async fn world_with(
    script: Vec<manthan_providers::testing::ScriptedResponse>,
    config: AgentConfig,
    approvals: Arc<ScriptedApprovalUi>,
    mcp: McpSetup,
    input_requests: bool,
) -> World {
    let provider = Arc::new(ScriptedProvider::new("fake", script));
    let (mut deps, _store) = deps(
        provider.clone(),
        Vec::new(),
        Arc::new(StaticPermissionEngine::allow_all()),
        approvals,
        config,
    );
    let home = tempfile::tempdir().unwrap();
    deps.home = ManthanHome::new(home.path());
    let mut agent = CoreAgent::new(deps).with_mcp(mcp);
    if input_requests {
        agent = agent.with_input_requests();
    }
    let thread = agent.start_thread(options()).await.unwrap();
    let events = thread.subscribe();
    World {
        thread,
        provider,
        events,
        _home: home,
    }
}

fn tool_names(r: &manthan_providers::ChatRequest) -> Vec<String> {
    r.tools.iter().map(|t| t.name.clone()).collect()
}

fn statuses(events: &[EventEnvelope]) -> Vec<(String, McpServerState, Option<String>)> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::McpServerUpdated { server } => {
                Some((server.name.clone(), server.state, server.message.clone()))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn mcp_tools_are_offered_called_and_closed() {
    let mut w = world(
        vec![
            calls(&[("c1", "mcp__fake__echo", json!({"text": "hi there"}))]),
            text("done"),
        ],
        mcp_config(),
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let requests = w.provider.requests();
    let names = tool_names(&requests[0]);
    assert!(
        names.contains(&"mcp__fake__echo".to_owned()) && names.contains(&"mcp_resource".to_owned()),
        "{names:?}"
    );
    assert!(!names.contains(&"tool_search".to_owned()));
    let echo = requests[0]
        .tools
        .iter()
        .find(|t| t.name == "mcp__fake__echo")
        .unwrap();
    assert!(echo.description.starts_with("(MCP server fake)"));
    assert!(seen(&requests[1]).contains("hi there"));
    let s = statuses(&events);
    assert_eq!(s[0].1, McpServerState::Starting);
    assert_eq!(s[1].1, McpServerState::Ready);
    w.thread.shutdown().await.unwrap();
}

#[tokio::test]
async fn servers_that_cannot_start_are_reported_and_sign_in_is_retried() {
    let mut mcp = setup(&["locked", "broken"]);
    mcp.skipped.push(SkippedServer {
        server: server("pending"),
        reason: SkipReason::NeedsApproval,
    });
    let mut w = world(
        vec![text("one"), text("two")],
        mcp_config(),
        Arc::new(ScriptedApprovalUi::new([])),
        mcp,
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("a") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    let s = statuses(&events);
    assert!(s.iter().any(|(n, st, m)| n == "pending"
        && *st == McpServerState::Disabled
        && m.as_deref() == Some("waiting for your approval (run /mcp)")));
    assert!(s.iter().any(|(n, st, m)| {
        n == "locked"
            && *st == McpServerState::NeedsAuth
            && m.as_deref()
                .is_some_and(|m| m.contains("/mcp login locked"))
    }));
    assert!(s.iter().any(|(n, st, m)| n == "broken"
        && *st == McpServerState::Failed
        && m.as_deref().is_some_and(|m| m.contains("spawn failed"))));
    // No MCP tools when nothing connected.
    assert!(
        !tool_names(&w.provider.requests()[0])
            .iter()
            .any(|n| n.starts_with("mcp"))
    );
    // The next turn tries the server that needs sign-in again, not the broken one.
    w.thread
        .submit(Op::StartTurn { input: input("b") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    let s = statuses(&events);
    assert!(s.iter().any(|(n, _, _)| n == "locked"));
    assert!(!s.iter().any(|(n, _, _)| n == "broken" || n == "pending"));
}

#[tokio::test]
async fn mcp_is_off_unless_enabled() {
    let mut w = world(
        vec![text("hi")],
        test_config(),
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert!(statuses(&events).is_empty());
    assert!(
        !tool_names(&w.provider.requests()[0])
            .iter()
            .any(|n| n.starts_with("mcp"))
    );
}

#[tokio::test]
async fn deferred_tools_load_through_tool_search() {
    let mut config = mcp_config();
    config.mcp.deferred_tools_threshold = 3;
    let mut w = world(
        vec![
            calls(&[("c0", "mcp__fake__echo", json!({"text": "early"}))]),
            calls(&[("c1", "tool_search", json!({"query": "echoes"}))]),
            calls(&[("c2", "mcp__fake__echo", json!({"text": "loaded"}))]),
            calls(&[(
                "c3",
                "tool_search",
                json!({"names": ["mcp__fake__nothing"]}),
            )]),
            text("done"),
        ],
        config,
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let r = w.provider.requests();
    let first = tool_names(&r[0]);
    assert!(
        first.contains(&"tool_search".to_owned()) && !first.contains(&"mcp__fake__echo".to_owned()),
        "{first:?}"
    );
    let search = r[0].tools.iter().find(|t| t.name == "tool_search").unwrap();
    assert!(search.description.contains("mcp__fake__echo"));
    assert!(seen(&r[1]).contains("is not loaded yet"));
    assert!(seen(&r[2]).contains("Loaded 1 tool(s)"));
    assert!(tool_names(&r[2]).contains(&"mcp__fake__echo".to_owned()));
    assert!(seen(&r[3]).contains("loaded"));
    assert!(seen(&r[4]).contains("No MCP tool matched (unknown: mcp__fake__nothing)"));
}

#[tokio::test]
async fn elicitation_becomes_an_input_request() {
    let mut w = world(
        vec![calls(&[("c1", "mcp__fake__ask", json!({}))]), text("done")],
        mcp_config(),
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let asked = until(&mut w.events, |e| matches!(e, Event::InputRequested { .. })).await;
    let Event::InputRequested { request } = &asked.last().unwrap().event else {
        unreachable!()
    };
    assert_eq!(request.message, "Which colour?");
    assert!(
        matches!(&request.source, manthan_agent_protocol::InputSource::McpElicitation { server } if server == "fake")
    );
    assert_eq!(
        request.schema.as_ref().unwrap()["required"],
        json!(["colour"])
    );
    // An answer to an unknown question is an error.
    let bad = w
        .thread
        .submit(Op::ProvideInput {
            request_id: manthan_agent_protocol::InputRequestId::new_v7(),
            response: InputResponse::Decline,
        })
        .await;
    assert!(bad.is_err());
    w.thread
        .submit(Op::ProvideInput {
            request_id: request.id,
            response: InputResponse::Accept {
                content: json!({"colour": "red"}),
            },
        })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert!(events.iter().any(
        |e| matches!(&e.event, Event::InputResolved { request_id } if *request_id == request.id)
    ));
    assert!(seen(&w.provider.requests()[1]).contains("red"));
}

#[tokio::test]
async fn elicitation_is_declined_when_the_client_cannot_show_questions() {
    // The default: no client said it shows questions (as in `manthan exec`), so the turn
    // must not wait for an answer nobody can give.
    let mut w = world_with(
        vec![calls(&[("c1", "mcp__fake__ask", json!({}))]), text("done")],
        mcp_config(),
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
        false,
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.event, Event::InputRequested { .. }))
    );
    assert!(events.iter().any(|e| matches!(&e.event, Event::Warning { message } if message.contains("cannot show questions") && message.contains("fake"))));
    assert!(seen(&w.provider.requests()[1]).contains("decline"));
}

#[tokio::test]
async fn an_interrupt_withdraws_an_elicitation() {
    let mut w = world(
        vec![calls(&[("c1", "mcp__fake__ask", json!({}))])],
        mcp_config(),
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let asked = until(&mut w.events, |e| matches!(e, Event::InputRequested { .. })).await;
    let Event::InputRequested { request } = &asked.last().unwrap().event else {
        unreachable!()
    };
    let id = request.id;
    w.thread.submit(Op::Interrupt).await.unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Interrupted);
    assert!(
        events
            .iter()
            .any(|e| matches!(&e.event, Event::InputResolved { request_id } if *request_id == id))
    );
    // A late answer finds nothing waiting.
    let late = w
        .thread
        .submit(Op::ProvideInput {
            request_id: id,
            response: InputResponse::Decline,
        })
        .await;
    assert!(late.is_err());
}

#[tokio::test]
async fn sampling_needs_the_switch_and_an_approval() {
    let mut config = mcp_config();
    config.mcp.sampling = true;
    let approvals = Arc::new(ScriptedApprovalUi::new([
        ApprovalDecision::AllowOnce,
        ApprovalDecision::Deny { note: None },
    ]));
    let mut w = world(
        vec![
            calls(&[("c1", "mcp__fake__sample", json!({}))]),
            text("hello from the model"),
            calls(&[("c2", "mcp__fake__sample", json!({}))]),
            text("done"),
        ],
        config,
        approvals.clone(),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let r = w.provider.requests();
    // The server's request ran with the session's model, its system prompt and message.
    assert_eq!(r[1].system, ["Be brief"]);
    assert!(seen(&r[1]).contains("Say hi"));
    assert!(seen(&r[2]).contains("model said: hello from the model"));
    assert!(seen(&r[3]).contains("sampling failed") && seen(&r[3]).contains("declined"));
    let asked = approvals.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].prompt.tool, "mcp__fake__sampling");

    // With the switch off nothing is asked.
    let approvals = Arc::new(ScriptedApprovalUi::new([]));
    let mut w = world(
        vec![
            calls(&[("c1", "mcp__fake__sample", json!({}))]),
            text("done"),
        ],
        mcp_config(),
        approvals.clone(),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until_done(&mut w.events).await;
    assert!(seen(&w.provider.requests()[1]).contains("sampling is off"));
    assert!(approvals.asked().is_empty());
}

#[tokio::test]
async fn images_are_saved_and_big_results_are_capped() {
    let mut config = mcp_config();
    config.mcp.max_output_bytes = 2_000;
    let mut w = world(
        vec![
            calls(&[
                ("c1", "mcp__fake__image", json!({})),
                ("c2", "mcp__fake__big", json!({"bytes": 50_000})),
                ("c3", "mcp__fake__fail", json!({})),
            ]),
            text("done"),
        ],
        config,
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
    )
    .await;
    w.thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    let results: Vec<ToolOutput> = events
        .iter()
        .filter_map(|e| match &e.event {
            Event::ItemCompleted { item } => match &item.kind {
                manthan_agent_protocol::ItemKind::ToolResult(r) => Some(r.output.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let image = &results[0].content;
    assert!(
        image.contains("a dot")
            && image.contains("[Image: MCP image 1]")
            && image.contains("saved to"),
        "{image}"
    );
    assert_eq!(results[0].images.len(), 1);
    assert_eq!(results[0].images[0].media_type, "image/png");
    let path = image
        .split("saved to ")
        .nth(1)
        .unwrap()
        .trim_end_matches(']');
    assert!(std::fs::read(path).unwrap().starts_with(b"\x89PNG"));
    assert!(
        results[1].truncation.is_some(),
        "{}",
        results[1].content.len()
    );
    assert!(results[1].content.len() < 10_000);
    assert!(results[2].is_error && results[2].content.contains("it broke"));
}

#[tokio::test]
async fn resource_mentions_and_prompt_commands() {
    let mut w = world(
        vec![
            text("one"),
            text("two"),
            calls(&[("c1", "mcp_resource", json!({"action": "list"}))]),
            text("three"),
        ],
        mcp_config(),
        Arc::new(ScriptedApprovalUi::new([])),
        setup(&["fake"]),
    )
    .await;
    let mention = UserInput {
        content: vec![
            UserContent::Text {
                text: "look at ".into(),
            },
            UserContent::Mention {
                path: "fake:note://readme".into(),
            },
            UserContent::Mention {
                path: "fake:note://none".into(),
            },
        ],
    };
    w.thread
        .submit(Op::StartTurn { input: mention })
        .await
        .unwrap();
    until_done(&mut w.events).await;
    let r = w.provider.requests();
    let s = seen(&r[0]);
    assert!(
        s.contains("<resource server=\"fake\" uri=\"note://readme\">\nhello from a resource"),
        "{s}"
    );
    assert!(s.contains("Not attached"));

    w.thread
        .submit(Op::StartTurn {
            input: input("/mcp__fake__review src/lib.rs the error paths"),
        })
        .await
        .unwrap();
    until_done(&mut w.events).await;
    let s = seen(&w.provider.requests()[1]);
    assert!(
        s.contains("Review the file src/lib.rs. Focus on the error paths."),
        "{s}"
    );

    w.thread
        .submit(Op::StartTurn {
            input: input("/mcp__fake__review"),
        })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert!(events.iter().any(|e| matches!(&e.event, Event::Warning { message } if message.contains("needs the argument file"))));
    let s = seen(&w.provider.requests()[3]);
    assert!(
        s.contains("fake:note://readme — readme (text/plain): A note"),
        "{s}"
    );
}

/// A `bash` that the sandbox "blocks" when it runs confined.
struct Bash {
    runs: Arc<Mutex<Vec<bool>>>,
}

#[async_trait]
impl Tool for Bash {
    fn name(&self) -> &'static str {
        "bash"
    }
    fn description(&self) -> &'static str {
        "runs"
    }
    fn input_schema(&self) -> serde_json::Value {
        json!({"type": "object"})
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Execute
    }
    fn permission_target(
        &self,
        input: &serde_json::Value,
        ctx: &ToolContext,
    ) -> Result<PermissionTarget, ToolError> {
        Ok(PermissionTarget::Command {
            command: input["command"].as_str().unwrap_or_default().into(),
            cwd: ctx.cwd.clone(),
        })
    }
    async fn run(
        &self,
        _input: serde_json::Value,
        ctx: ToolContext,
    ) -> Result<ToolOutput, ToolError> {
        self.runs.lock().unwrap().push(ctx.sandbox.is_some());
        let content = if ctx.sandbox.is_some() {
            let blocked = manthan_sandbox::blocked::Blocked {
                hosts: vec!["example.org".into()],
                denial: None,
            };
            format!("curl: could not resolve host\n{}", blocked.marker())
        } else {
            "fetched".to_owned()
        };
        Ok(ToolOutput {
            content,
            is_error: false,
            truncation: None,
            images: Vec::new(),
        })
    }
}

async fn sandboxed(
    allow_unsandboxed: Option<bool>,
    answers: Vec<ApprovalDecision>,
) -> (Vec<bool>, String, Arc<ScriptedApprovalUi>) {
    let runs = Arc::new(Mutex::new(Vec::new()));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        vec![
            calls(&[("c1", "bash", json!({"command": "curl example.org"}))]),
            text("done"),
        ],
    ));
    let approvals = Arc::new(ScriptedApprovalUi::new(answers));
    let (deps, _store) = deps(
        provider.clone(),
        vec![Arc::new(Bash { runs: runs.clone() })],
        Arc::new(StaticPermissionEngine::allow_all()),
        approvals.clone(),
        test_config(),
    );
    let config = manthan_sandbox::SandboxConfig {
        enabled: true,
        ..manthan_sandbox::SandboxConfig::default()
    };
    let settings = manthan_sandbox::session::SessionSettings {
        allow_unsandboxed_commands: allow_unsandboxed,
        ..Default::default()
    };
    let inputs = manthan_sandbox::policy::PolicyInputs {
        project_root: "/work/demo".into(),
        read_only: false,
        writable_roots: Vec::new(),
        allowed_domains: Vec::new(),
        user_home: None,
        manthan_home: None,
    };
    let sb: Arc<dyn manthan_sandbox::Sandbox> =
        Arc::new(manthan_sandbox::testing::RecordingSandbox::default());
    let session =
        manthan_sandbox::session::SessionSandbox::prepare_with(&config, &settings, &inputs, sb)
            .await
            .unwrap();
    assert!(session.sandbox.is_some());
    assert!(manthan_agent_core::sandbox::hook_wrapper(&session).is_some());
    let agent = CoreAgent::new(deps).with_sandbox(session, settings);
    let thread = agent.start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until_done(&mut events).await;
    let runs = runs.lock().unwrap().clone();
    (runs, seen(&provider.requests()[1]), approvals)
}

#[tokio::test]
async fn a_blocked_command_may_run_outside_the_sandbox_once_approved() {
    let (runs, seen_text, approvals) = sandboxed(None, vec![ApprovalDecision::AllowOnce]).await;
    assert_eq!(runs, [true, false]);
    assert!(
        seen_text.contains("Ran outside the sandbox") && seen_text.contains("fetched"),
        "{seen_text}"
    );
    assert!(
        approvals.asked()[0]
            .prompt
            .reason
            .contains("Run it outside the sandbox")
    );

    let (runs, seen_text, _) = sandboxed(None, vec![ApprovalDecision::Deny { note: None }]).await;
    assert_eq!(runs, [true]);
    assert!(seen_text.contains("chose not to run it outside"));

    // `sandbox.allowUnsandboxedCommands: false`: nothing is offered.
    let (runs, _, approvals) = sandboxed(Some(false), vec![]).await;
    assert_eq!(runs, [true]);
    assert!(approvals.asked().is_empty());
}

#[tokio::test]
async fn the_audit_log_gets_the_thread_and_call_ids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let engine: Arc<dyn PermissionEngine> = Arc::new(Audited::new(
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(AuditLog::new(&path)),
    ));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        vec![calls(&[("call-7", "probe", json!({}))]), text("done")],
    ));
    let tool = Arc::new(manthan_tools::testing::FakeTool::new(
        "probe",
        ToolKind::Execute,
        "probed",
    ));
    let (deps, _store) = deps(
        provider,
        vec![tool],
        engine,
        Arc::new(ScriptedApprovalUi::new([])),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until_done(&mut events).await;
    let entries = manthan_permissions::audit::read_audit(&path).unwrap();
    let e = entries
        .iter()
        .find(|e| e.tool == "probe")
        .expect("an audit entry");
    assert_eq!(e.thread, Some(thread.id()));
    assert_eq!(e.call_id.as_deref(), Some("call-7"));
}

#[tokio::test]
async fn media_programs_and_hooks_run_in_the_session_sandbox() {
    use manthan_extensibility::hooks::{CommandWrapper as _, HookCommand};
    use manthan_media::CommandWrapper as _;
    let config = manthan_sandbox::SandboxConfig {
        enabled: true,
        ..manthan_sandbox::SandboxConfig::default()
    };
    let settings = manthan_sandbox::session::SessionSettings::default();
    let inputs = manthan_sandbox::policy::PolicyInputs {
        project_root: "/work/demo".into(),
        read_only: false,
        writable_roots: Vec::new(),
        allowed_domains: Vec::new(),
        user_home: None,
        manthan_home: None,
    };
    let recording = Arc::new(manthan_sandbox::testing::RecordingSandbox::default());
    let sb: Arc<dyn manthan_sandbox::Sandbox> = recording.clone();
    let session =
        manthan_sandbox::session::SessionSandbox::prepare_with(&config, &settings, &inputs, sb)
            .await
            .unwrap();
    let wrapper = manthan_agent_core::sandbox::MediaWrapper(session.sandbox.clone().unwrap());
    let call = manthan_media::ProgramCall {
        program: "/opt/bin/ffmpeg".into(),
        args: vec!["-i".into(), "in.wav".into()],
        cwd: Some("/work/demo".into()),
        writable: Some("/tmp/media-scratch".into()),
    };
    let started = wrapper.wrap(call).unwrap();
    assert_eq!(
        started.writable.as_deref(),
        Some(Path::new("/tmp/media-scratch"))
    );
    let calls = recording.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0.program, "/opt/bin/ffmpeg");
    assert_eq!(calls[0].0.args, ["-i", "in.wav"]);

    let hooks = manthan_agent_core::sandbox::hook_wrapper(&session).unwrap();
    hooks
        .wrap(HookCommand {
            program: "sh".into(),
            args: vec!["-c".into(), "true".into()],
            cwd: "/work/demo".into(),
            env: std::collections::BTreeMap::default(),
            env_remove: Vec::new(),
            clear_env: false,
        })
        .unwrap();
    assert_eq!(recording.calls().len(), 2);
}
