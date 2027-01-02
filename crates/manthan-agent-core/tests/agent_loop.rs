//! The loop, deterministically: scripted provider, fake tools, permissions and approvals.

#![allow(clippy::too_many_lines, clippy::assert_is_empty)]

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use manthan_agent_core::{Agent, CoreAgent};
use manthan_agent_protocol::{
    AgentErrorCode, ApprovalDecision, Event, ForkPoint, Item, ItemDelta, ItemKind, Op,
    PermissionMode, ToolKind, TurnStatus,
};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_permissions::{
    ApprovalUi, AskPrompt, DenyReason, PermissionDecision, PermissionEngine,
};
use manthan_providers::testing::ScriptedProvider;
use manthan_providers::{ContentBlock, ModelProvider, ProviderError, ProviderEvent, StopReason};
use manthan_store::testing::MemoryStore;
use manthan_store::{SessionFilter, SessionStore, TranscriptEntry, TranscriptStore};
use manthan_tools::Tool;
use manthan_tools::testing::FakeTool;
use pretty_assertions::assert_eq;
use serde_json::json;

fn allow() -> Arc<StaticPermissionEngine> {
    Arc::new(StaticPermissionEngine::allow_all())
}

fn no_answers() -> Arc<ScriptedApprovalUi> {
    Arc::new(ScriptedApprovalUi::new([]))
}

fn ask() -> PermissionDecision {
    PermissionDecision::Ask(AskPrompt {
        reason: "edits need approval in default mode".to_owned(),
        suggested_rules: vec!["Edit(src/**)".to_owned()],
    })
}

fn items_of(events: &[manthan_agent_protocol::EventEnvelope]) -> Vec<Item> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::ItemCompleted { item } => Some(item.clone()),
            _ => None,
        })
        .collect()
}

fn results(items: &[Item]) -> Vec<(String, String, bool)> {
    items
        .iter()
        .filter_map(|i| match &i.kind {
            ItemKind::ToolResult(r) => Some((
                r.call_id.0.clone(),
                r.output.content.clone(),
                r.output.is_error,
            )),
            _ => None,
        })
        .collect()
}

async fn transcript(
    store: &MemoryStore,
    thread: manthan_agent_protocol::ThreadId,
) -> Vec<TranscriptEntry> {
    store.load(thread).await.unwrap()
}

#[tokio::test]
async fn text_answer_emits_events_in_order_and_persists() {
    let provider = Arc::new(ScriptedProvider::new("fake", [text("Hello!")]));
    let (deps, store) = deps(
        provider.clone(),
        vec![],
        allow(),
        no_answers(),
        test_config(),
    );
    let agent = CoreAgent::new(deps);
    let thread = agent.start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("hi there"),
        })
        .await
        .unwrap();
    let events = until_done(&mut events).await;

    let seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (0..events.len() as u64).collect::<Vec<_>>());
    assert!(matches!(events[0].event, Event::ThreadStarted { .. }));
    assert!(matches!(events[1].event, Event::TurnStarted { .. }));
    assert!(events.iter().any(|e| matches!(&e.event, Event::ItemDelta { delta: ItemDelta::Text { text }, .. } if text == "Hello!")));
    assert!(events.iter().any(|e| matches!(&e.event, Event::TokenUsage { context, .. } if context.limit_tokens == 32_768 && context.used_tokens > 0)));
    assert_eq!(status(&events), TurnStatus::Completed);

    let request = &provider.requests()[0];
    assert_eq!(request.tool_choice, manthan_providers::ToolChoice::Auto);
    assert!(request.system[0].contains(&format!("Working directory: {}", work_dir().display())));

    let entries = transcript(&store, thread.id()).await;
    assert!(matches!(entries[0], TranscriptEntry::Thread { .. }));
    assert!(matches!(entries[1], TranscriptEntry::TurnStarted { .. }));
    assert!(
        matches!(&entries[2], TranscriptEntry::Item { item } if matches!(item.kind, ItemKind::UserMessage { .. }))
    );
    assert!(
        matches!(&entries[3], TranscriptEntry::Item { item } if matches!(&item.kind, ItemKind::AssistantText { text } if text == "Hello!"))
    );
    assert!(
        matches!(&entries[4], TranscriptEntry::TurnCompleted { status: TurnStatus::Completed, usage, .. } if usage.output_tokens == 5)
    );
    let meta = store.get(thread.id()).await.unwrap().unwrap();
    assert_eq!(meta.title.as_deref(), Some("hi there"));
    assert_eq!(meta.turn_count, 1);
    assert_eq!(
        store
            .search("hello", SessionFilter::default())
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn read_only_calls_run_in_parallel_and_mutating_ones_in_order() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(SlowTool::new("look", ToolKind::Read, 150, &log)),
        Arc::new(SlowTool::new("change", ToolKind::Edit, 30, &log)),
    ];
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[
                ("c1", "look", json!({"tag": "r1"})),
                ("c2", "look", json!({"tag": "r2"})),
                ("c3", "change", json!({"tag": "e1"})),
                ("c4", "change", json!({"tag": "e2"})),
                ("c5", "look", json!({"tag": "r3"})),
            ]),
            text("all done"),
        ],
    ));
    let (deps, _) = deps(
        provider.clone(),
        tools,
        allow(),
        no_answers(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed);

    let log = log_of(&log);
    // Both reads started before either finished; the edits ran one after the other, after the
    // reads; the last read ran after the edits.
    assert_eq!(&log[..2], ["start r1", "start r2"]);
    assert_eq!(
        &log[4..],
        [
            "start e1", "end e1", "start e2", "end e2", "start r3", "end r3"
        ]
    );
    // Results are recorded in call order, each streamed as started / delta / completed.
    let ids: Vec<String> = results(&items_of(&events))
        .into_iter()
        .map(|r| r.0)
        .collect();
    assert_eq!(ids, ["c1", "c2", "c3", "c4", "c5"]);
    assert!(events.iter().any(|e| matches!(&e.event, Event::ItemDelta { delta: ItemDelta::ToolOutput { text }, .. } if text == "working on e1\n")));
    // The second call saw every result, and the request kept its prefix.
    let requests = provider.requests();
    assert_eq!(requests[0].system, requests[1].system);
    assert_eq!(requests[0].tools, requests[1].tools);
    assert_eq!(requests[0].messages[..1], requests[1].messages[..1]);
    let last = requests[1].messages.last().unwrap();
    assert_eq!(last.content.len(), 5);
}

#[tokio::test]
async fn denied_and_unknown_calls_answer_the_model_without_running() {
    let tool = Arc::new(FakeTool::new("bash", ToolKind::Execute, "ran"));
    let permissions = Arc::new(StaticPermissionEngine::allow_all().with(
        "bash",
        PermissionDecision::Deny(DenyReason {
            message: "Denied by rule Bash(rm:*)".to_owned(),
            rule: None,
        }),
    ));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[
                ("c1", "bash", json!({"command": "rm -rf /"})),
                ("c2", "nope", json!({})),
            ]),
            text("ok"),
        ],
    ));
    let (deps, _) = deps(
        provider,
        vec![tool.clone()],
        permissions,
        no_answers(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert!(tool.calls().is_empty());
    let r = results(&items_of(&events));
    assert_eq!(r[0].1, "Permission denied: Denied by rule Bash(rm:*)");
    assert!(r[0].2);
    assert!(
        r[1].1
            .starts_with("There is no tool named nope. Available tools: bash")
    );
}

#[tokio::test]
async fn ask_then_approve_runs_and_records_the_answer() {
    let tool = Arc::new(FakeTool::new("edit", ToolKind::Edit, "edited"));
    let permissions = Arc::new(StaticPermissionEngine::allow_all().with("edit", ask()));
    let approvals = Arc::new(ScriptedApprovalUi::new([ApprovalDecision::AllowSession {
        rule: "Edit(src/**)".to_owned(),
    }]));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[("c1", "edit", json!({"path": "src/a.rs"}))]),
            text("ok"),
        ],
    ));
    let (deps, _) = deps(
        provider,
        vec![tool.clone()],
        permissions.clone(),
        approvals.clone(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut events).await;

    assert_eq!(tool.calls(), [json!({"path": "src/a.rs"})]);
    let asked = approvals.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].prompt.reason,
        "edits need approval in default mode"
    );
    assert_eq!(asked[0].prompt.suggested_rules, ["Edit(src/**)"]);
    assert!(events.iter().any(|e| matches!(&e.event, Event::ApprovalRequested { request } if request.approval_id == asked[0].approval_id)));
    let recorded = permissions.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0.tool, "edit");
    let items = items_of(&events);
    let kinds: Vec<&str> = items
        .iter()
        .map(|i| match &i.kind {
            ItemKind::UserMessage { .. } => "user",
            ItemKind::ToolCall(_) => "call",
            ItemKind::ApprovalRequest { .. } => "ask",
            ItemKind::ApprovalDecision(_) => "answer",
            ItemKind::ToolResult(_) => "result",
            ItemKind::AssistantText { .. } => "text",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["user", "call", "ask", "answer", "result", "text"]);
}

#[tokio::test]
async fn ask_then_deny_sends_the_note_and_edit_then_allow_runs_the_new_input() {
    let tool = Arc::new(FakeTool::new("edit", ToolKind::Edit, "edited"));
    let permissions = Arc::new(StaticPermissionEngine::allow_all().with("edit", ask()));
    let approvals = Arc::new(ScriptedApprovalUi::new([
        ApprovalDecision::Deny {
            note: Some("use the other file".to_owned()),
        },
        ApprovalDecision::EditThenAllow {
            input: json!({"path": "src/b.rs"}),
        },
    ]));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[("c1", "edit", json!({"path": "src/a.rs"}))]),
            calls(&[("c2", "edit", json!({"path": "src/a.rs"}))]),
            text("ok"),
        ],
    ));
    let (deps, _) = deps(
        provider,
        vec![tool.clone()],
        permissions,
        approvals,
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    let r = results(&items_of(&events));
    assert_eq!(r[0].1, "The user denied this call: use the other file");
    assert!(
        r[1].1
            .starts_with("Note: the user changed the input before it ran")
    );
    assert_eq!(tool.calls(), [json!({"path": "src/b.rs"})]);
}

/// Never answers, so the answer must come through `Op::Approve`.
struct SilentUi;

#[async_trait::async_trait]
impl ApprovalUi for SilentUi {
    async fn ask(&self, _: manthan_agent_protocol::ApprovalRequest) -> ApprovalDecision {
        futures::future::pending().await
    }
}

#[tokio::test]
async fn op_approve_answers_a_waiting_approval() {
    let tool = Arc::new(FakeTool::new("edit", ToolKind::Edit, "edited"));
    let permissions = Arc::new(StaticPermissionEngine::allow_all().with("edit", ask()));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [calls(&[("c1", "edit", json!({}))]), text("ok")],
    ));
    let (deps, _) = deps(
        provider,
        vec![tool.clone()],
        permissions,
        Arc::new(SilentUi),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let seen = until(&mut events, |e| {
        matches!(e, Event::ApprovalRequested { .. })
    })
    .await;
    let Event::ApprovalRequested { request } = &seen.last().unwrap().event else {
        unreachable!()
    };
    thread
        .submit(Op::Approve {
            approval_id: request.approval_id,
            decision: ApprovalDecision::AllowOnce,
        })
        .await
        .unwrap();
    let rest = until_done(&mut events).await;
    assert_eq!(status(&rest), TurnStatus::Completed);
    assert_eq!(tool.calls().len(), 1);
    assert!(
        thread
            .submit(Op::Approve {
                approval_id: request.approval_id,
                decision: ApprovalDecision::AllowOnce,
            })
            .await
            .is_err()
    );
}

#[tokio::test]
async fn interrupt_mid_stream_keeps_a_consistent_transcript() {
    let provider = Arc::new(HangingProvider::new(vec![
        (
            vec![
                ProviderEvent::TextDelta {
                    text: "Let me look".to_owned(),
                },
                ProviderEvent::ToolCallStart {
                    index: 0,
                    id: manthan_agent_protocol::ToolCallId("c1".to_owned()),
                    name: "look".to_owned(),
                },
                ProviderEvent::ToolCallDelta {
                    index: 0,
                    json: "{\"tag\":".to_owned(),
                },
            ],
            true,
        ),
        (
            vec![
                ProviderEvent::TextDelta {
                    text: "fresh".to_owned(),
                },
                ProviderEvent::Stop {
                    reason: StopReason::EndTurn,
                },
            ],
            false,
        ),
    ]));
    let log = Arc::new(Mutex::new(Vec::new()));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SlowTool::new("look", ToolKind::Read, 1, &log))];
    let (deps, store) = deps(
        provider.clone(),
        tools,
        allow(),
        no_answers(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until(&mut events, |e| {
        matches!(
            e,
            Event::ItemDelta {
                delta: ItemDelta::ToolInput { .. },
                ..
            }
        )
    })
    .await;
    thread.submit(Op::Interrupt).await.unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Interrupted);
    let items: Vec<Item> = transcript(&store, thread.id())
        .await
        .into_iter()
        .filter_map(|e| match e {
            TranscriptEntry::Item { item } => Some(item),
            _ => None,
        })
        .collect();
    assert_eq!(items.len(), 4);
    assert!(matches!(&items[1].kind, ItemKind::AssistantText { text } if text == "Let me look"));
    assert!(matches!(&items[2].kind, ItemKind::ToolCall(c) if c.input == json!("{\"tag\":")));
    assert!(matches!(&items[3].kind, ItemKind::ToolResult(r) if r.output.is_error));
    assert!(log_of(&log).is_empty());

    // The next turn works, and the model sees a valid history.
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("again"),
        })
        .await
        .unwrap();
    assert_eq!(
        status(&until_done(&mut events).await),
        TurnStatus::Completed
    );
    let requests = provider.requests.lock().unwrap().clone();
    let second = &requests[1];
    assert!(
        matches!(&second.messages[1].content[1], ContentBlock::ToolUse { input, .. } if *input == json!({}))
    );
    assert!(matches!(
        &second.messages[2].content[0],
        ContentBlock::ToolResult { is_error: true, .. }
    ));
    let entries = transcript(&store, thread.id()).await;
    let completed = entries
        .iter()
        .filter(|e| matches!(e, TranscriptEntry::TurnCompleted { .. }))
        .count();
    assert_eq!(completed, 2);
}

#[tokio::test]
async fn interrupt_mid_tool_cancels_it_and_skips_the_rest() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(SlowTool::new(
        "change",
        ToolKind::Edit,
        10_000,
        &log,
    ))];
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [calls(&[
            ("c1", "change", json!({"tag": "e1"})),
            ("c2", "change", json!({"tag": "e2"})),
        ])],
    ));
    let (deps, _) = deps(
        provider.clone(),
        tools,
        allow(),
        no_answers(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until(&mut events, |e| {
        matches!(
            e,
            Event::ItemDelta {
                delta: ItemDelta::ToolOutput { .. },
                ..
            }
        )
    })
    .await;
    thread.submit(Op::Interrupt).await.unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Interrupted);
    assert_eq!(log_of(&log), ["start e1", "cancel e1"]);
    let r = results(&items_of(&events));
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].1, "Interrupted by the user.");
    assert!(r[1].1.starts_with("Interrupted by the user before"));
    assert_eq!(provider.requests().len(), 1);
}

#[tokio::test]
async fn a_message_sent_mid_turn_reaches_the_next_model_call() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let tools: Vec<Arc<dyn Tool>> =
        vec![Arc::new(SlowTool::new("look", ToolKind::Read, 200, &log))];
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[("c1", "look", json!({"tag": "r"}))]),
            text("ok, using pnpm"),
        ],
    ));
    let (deps, _) = deps(
        provider.clone(),
        tools,
        allow(),
        no_answers(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    until(&mut events, |e| {
        matches!(
            e,
            Event::ItemDelta {
                delta: ItemDelta::ToolOutput { .. },
                ..
            }
        )
    })
    .await;
    // A new message while the turn runs is a steer.
    thread
        .submit(Op::StartTurn {
            input: input("use pnpm instead"),
        })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    let last = requests[1].messages.last().unwrap();
    assert!(
        matches!(&last.content[0], ContentBlock::ToolResult { content, .. } if content == "done r")
    );
    assert!(matches!(&last.content[1], ContentBlock::Text { text } if text == "use pnpm instead"));
    // Still the same turn: no second one started.
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e.event, Event::TurnStarted { .. }))
            .count(),
        0
    );
}

#[tokio::test]
async fn transient_errors_are_retried_with_a_warning_and_others_fail_the_turn() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            // The stream started, then broke before anything of it was shown.
            Ok(vec![Err(ProviderError::Unavailable(
                "overloaded".to_owned(),
            ))]),
            text("hello"),
            Err(ProviderError::Auth("bad key".to_owned())),
            Ok(vec![
                Ok(ProviderEvent::TextDelta {
                    text: "part".to_owned(),
                }),
                Err(ProviderError::Unavailable("connection reset".to_owned())),
            ]),
        ],
    ));
    let (deps, store) = deps(provider, vec![], allow(), no_answers(), test_config());
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("one"),
        })
        .await
        .unwrap();
    let first = until_done(&mut events).await;
    assert_eq!(status(&first), TurnStatus::Completed);
    assert!(first.iter().any(|e| matches!(&e.event, Event::Warning { message } if message.contains("overloaded") && message.contains("retrying"))));

    thread
        .submit(Op::StartTurn {
            input: input("two"),
        })
        .await
        .unwrap();
    let second = until_done(&mut events).await;
    assert_eq!(status(&second), TurnStatus::Failed);
    let Some(Event::TurnCompleted {
        error: Some(err), ..
    }) = second.last().map(|e| &e.event)
    else {
        panic!("{second:?}")
    };
    assert_eq!(err.code, AgentErrorCode::ProviderAuth);
    assert!(items_of(&second).iter().any(|i| matches!(&i.kind, ItemKind::Error { error } if error.code == AgentErrorCode::ProviderAuth)));

    // A stream that breaks after output was shown is not retried; what came is kept.
    thread
        .submit(Op::StartTurn {
            input: input("three"),
        })
        .await
        .unwrap();
    let third = until_done(&mut events).await;
    assert_eq!(status(&third), TurnStatus::Failed);
    assert!(
        items_of(&third)
            .iter()
            .any(|i| matches!(&i.kind, ItemKind::AssistantText { text } if text == "part"))
    );
    let entries = transcript(&store, thread.id()).await;
    assert!(matches!(
        entries.last(),
        Some(TranscriptEntry::TurnCompleted {
            status: TurnStatus::Failed,
            ..
        })
    ));
}

/// Runs one turn against `script` with `config`; returns its events and how many model calls
/// it made.
async fn one_turn(
    script: Vec<manthan_providers::testing::ScriptedResponse>,
    config: manthan_agent_core::AgentConfig,
) -> (Vec<manthan_agent_protocol::EventEnvelope>, usize) {
    let provider = Arc::new(ScriptedProvider::new("fake", script));
    let (deps, _store) = deps(provider.clone(), vec![], allow(), no_answers(), config);
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let done = until_done(&mut events).await;
    (done, provider.requests().len())
}

fn retry_warnings(events: &[manthan_agent_protocol::EventEnvelope]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match &e.event {
            Event::Warning { message } if message.contains("retrying") => Some(message.clone()),
            _ => None,
        })
        .collect()
}

/// `test_config` with provider `fake` configured with `max_retries`.
fn with_max_retries(max_retries: u32) -> manthan_agent_core::AgentConfig {
    let mut config = test_config();
    config.providers.insert(
        "fake".to_owned(),
        serde_json::from_value(json!({
            "kind": "openai-compatible",
            "base_url": "http://127.0.0.1:9/v1",
            "max_retries": max_retries,
        }))
        .unwrap(),
    );
    config
}

#[allow(clippy::unnecessary_wraps)] // a scripted response is a `Result`
fn broken() -> manthan_providers::testing::ScriptedResponse {
    Ok(vec![Err(ProviderError::Unavailable(
        "connection reset".to_owned(),
    ))])
}

/// The transcript keeps the context fill a turn ended with, so a resumed session can show it.
#[tokio::test]
async fn the_turn_entry_keeps_the_context_fill() {
    let provider = Arc::new(ScriptedProvider::new("fake", [text("hello")]));
    let (deps, store) = deps(provider, vec![], allow(), no_answers(), test_config());
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let done = until_done(&mut events).await;
    let reported = done
        .iter()
        .rev()
        .find_map(|e| match &e.event {
            Event::TokenUsage { context, .. } => Some(*context),
            _ => None,
        })
        .expect("a token_usage event");
    let entries = transcript(&store, thread.id()).await;
    let Some(TranscriptEntry::TurnCompleted { context, .. }) = entries.last() else {
        panic!("{entries:?}")
    };
    assert_eq!(*context, Some(reported));
    assert_eq!(reported.limit_tokens, 32_768);
}

/// `max_retries = 0` means no retry at all: the agent's own retry of a broken stream used to
/// be counted separately and tried once more ("attempt 1 of 2").
#[tokio::test]
async fn max_retries_zero_means_no_retry_at_all() {
    let (events, calls) = one_turn(vec![broken(), text("hello")], with_max_retries(0)).await;
    assert_eq!(status(&events), TurnStatus::Failed);
    assert_eq!(calls, 1);
    assert_eq!(retry_warnings(&events), Vec::<String>::new());
}

/// The provider's `max_retries` is the count for broken streams too.
#[tokio::test]
async fn broken_streams_are_retried_up_to_max_retries() {
    let (events, calls) = one_turn(
        vec![broken(), broken(), broken(), text("hello")],
        with_max_retries(2),
    )
    .await;
    assert_eq!(status(&events), TurnStatus::Failed);
    assert_eq!(calls, 3, "one try and two retries");
    let warnings = retry_warnings(&events);
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[1].contains("attempt 2 of 2"), "{warnings:?}");

    // `agent.stream_retries`, when set, still decides for broken streams.
    let mut config = with_max_retries(0);
    config.agent.stream_retries = Some(1);
    let (events, calls) = one_turn(vec![broken(), text("hello")], config).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert_eq!(calls, 2);
    assert!(retry_warnings(&events)[0].contains("attempt 1 of 1"));
}

/// A call that failed before its stream started was already retried by the provider (429,
/// 5xx, a refused connection): the agent does not try it again on top.
#[tokio::test]
async fn a_call_that_failed_before_streaming_is_not_retried_again() {
    let (events, calls) = one_turn(
        vec![
            Err(ProviderError::Unavailable("HTTP 503: busy".to_owned())),
            text("hello"),
        ],
        with_max_retries(4),
    )
    .await;
    assert_eq!(status(&events), TurnStatus::Failed);
    assert_eq!(calls, 1);
    assert_eq!(retry_warnings(&events), Vec::<String>::new());
}

/// A stream the client cannot read fails the same way when tried again: it is not retried,
/// and the turn's error says what was wrong.
#[tokio::test]
async fn an_unreadable_stream_is_not_retried() {
    let (events, calls) = one_turn(
        vec![
            Ok(vec![Err(ProviderError::Protocol(
                "the server sent a stream event that could not be read".to_owned(),
            ))]),
            text("hello"),
        ],
        with_max_retries(4),
    )
    .await;
    assert_eq!(status(&events), TurnStatus::Failed);
    assert_eq!(calls, 1);
    assert_eq!(retry_warnings(&events), Vec::<String>::new());
    let Some(Event::TurnCompleted {
        error: Some(err), ..
    }) = events.last().map(|e| &e.event)
    else {
        panic!("{events:?}")
    };
    assert!(err.message.contains("could not be read"), "{}", err.message);
}

#[tokio::test]
async fn compaction_summarises_older_turns_above_the_threshold() {
    let mut config = test_config();
    config.context.compact_percent = 1;
    config.context.keep_recent_turns = 1;
    let long = "x".repeat(4_000);
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            text(&format!("answer {long}")),
            text("## Goal\nSay hi."),
            text("second answer"),
        ],
    ));
    let (deps, store) = deps(provider.clone(), vec![], allow(), no_answers(), config);
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input(&format!("first {long}")),
        })
        .await
        .unwrap();
    until_done(&mut events).await;
    thread
        .submit(Op::StartTurn {
            input: input("second"),
        })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    let compacted = events.iter().find_map(|e| match e.event {
        Event::Compacted {
            tokens_before,
            tokens_after,
        } => Some((tokens_before, tokens_after)),
        _ => None,
    });
    let (before, after) = compacted.expect("no compaction");
    assert!(after < before, "{before} -> {after}");
    let requests = provider.requests();
    assert_eq!(requests.len(), 3);
    // The summary call read the first turn; the next call saw the summary, not the turn.
    assert!(seen(&requests[1]).contains("first xxx"));
    assert!(requests[1].tools.is_empty());
    let next = seen(&requests[2]);
    assert!(next.contains("## Goal\nSay hi.") && next.contains("second"));
    // The first request stays pinned, cut short; the rest of the turn is gone.
    assert!(next.contains("## Original request (pinned)\nfirst xxx"));
    assert!(!next.contains(&long));
    // The transcript keeps everything.
    let entries = transcript(&store, thread.id()).await;
    assert!(entries.iter().any(|e| matches!(e, TranscriptEntry::Item { item } if matches!(&item.kind, ItemKind::UserMessage { .. }) && serde_json::to_string(item).unwrap().contains("first xxx"))));
    assert!(entries.iter().any(|e| matches!(e, TranscriptEntry::Item { item } if matches!(item.kind, ItemKind::ContextSummary(_)))));
}

#[tokio::test]
async fn todo_calls_emit_todos_updated_and_manual_compact_and_clear_work() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[(
                "c1",
                "todo",
                json!({"todos": [{"content": "fix the bug", "status": "in_progress"}]}),
            )]),
            text("planned"),
            text("## Goal\nFix the bug."),
            text("after clear"),
        ],
    ));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(manthan_tools::todo::TodoTool)];
    let (deps, _) = deps(
        provider.clone(),
        tools,
        allow(),
        no_answers(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("plan it"),
        })
        .await
        .unwrap();
    let first = until_done(&mut events).await;
    assert!(first.iter().any(|e| matches!(&e.event, Event::TodosUpdated { todos } if todos.len() == 1 && todos[0].content == "fix the bug")));

    thread
        .submit(Op::Compact {
            instructions: Some("keep it short".to_owned()),
        })
        .await
        .unwrap();
    let compact = until_done(&mut events).await;
    assert!(
        compact
            .iter()
            .any(|e| matches!(e.event, Event::Compacted { .. }))
    );
    let summary = items_of(&compact)
        .into_iter()
        .find_map(|i| match i.kind {
            ItemKind::ContextSummary(s) => Some(s.text),
            _ => None,
        })
        .unwrap();
    assert!(summary.contains("## Plan (pinned)") && summary.contains("[>] fix the bug"));
    assert!(seen(&provider.requests()[2]).contains("Also: keep it short"));

    thread.submit(Op::Clear).await.unwrap();
    until_done(&mut events).await;
    thread
        .submit(Op::StartTurn {
            input: input("fresh start"),
        })
        .await
        .unwrap();
    until_done(&mut events).await;
    let last = provider.requests().last().unwrap().clone();
    assert_eq!(last.messages.len(), 1);
    assert!(!seen(&last).contains("Fix the bug"));
}

#[tokio::test]
async fn resume_rebuilds_the_context_and_mode_and_model_changes_persist() {
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [text("first answer"), text("second answer")],
    ));
    let (deps, store) = deps(
        provider.clone(),
        vec![],
        allow(),
        no_answers(),
        test_config(),
    );
    let agent = CoreAgent::new(deps);
    let thread = agent.start_thread(options()).await.unwrap();
    let id = thread.id();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("remember 42"),
        })
        .await
        .unwrap();
    until_done(&mut events).await;
    thread
        .submit(Op::SetMode {
            mode: PermissionMode::AcceptEdits,
        })
        .await
        .unwrap();
    assert!(
        thread
            .submit(Op::SetModel {
                model: manthan_agent_protocol::ModelRef {
                    provider: "missing".into(),
                    model: "m".into()
                }
            })
            .await
            .is_err()
    );
    thread.shutdown().await.unwrap();
    assert!(
        thread
            .submit(Op::StartTurn { input: input("x") })
            .await
            .is_err()
    );

    let resumed = agent.resume_thread(id, options()).await.unwrap();
    let mut events = resumed.subscribe();
    let first = until(&mut events, |e| matches!(e, Event::ThreadStarted { .. })).await;
    assert!(
        matches!(&first[0].event, Event::ThreadStarted { thread } if thread.title.as_deref() == Some("remember 42"))
    );
    resumed
        .submit(Op::StartTurn {
            input: input("what number?"),
        })
        .await
        .unwrap();
    until_done(&mut events).await;
    let requests = provider.requests();
    let text = seen(&requests[1]);
    assert!(
        text.contains("remember 42")
            && text.contains("first answer")
            && text.contains("what number?")
    );
    assert_eq!(requests[0].messages[..1], requests[1].messages[..1]);
    let entries = transcript(&store, id).await;
    assert!(entries.iter().any(|e| matches!(
        e,
        TranscriptEntry::ModeChanged {
            mode: PermissionMode::AcceptEdits,
            ..
        }
    )));
}

#[tokio::test]
async fn fork_cut_inside_a_turn_resumes_cleanly() {
    let tool = Arc::new(FakeTool::new("look", ToolKind::Read, "contents"));
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[("c1", "look", json!({}))]),
            text("done"),
            text("forked answer"),
        ],
    ));
    let (deps, store) = deps(
        provider.clone(),
        vec![tool],
        allow(),
        no_answers(),
        test_config(),
    );
    let agent = CoreAgent::new(deps);
    let thread = agent.start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("look at it"),
        })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    let call = items_of(&events)
        .into_iter()
        .find(|i| matches!(i.kind, ItemKind::ToolCall(_)))
        .unwrap();

    let fork = agent
        .fork_thread(
            ForkPoint {
                thread_id: thread.id(),
                through_item: Some(call.id),
            },
            options(),
        )
        .await
        .unwrap();
    assert_ne!(fork.id(), thread.id());
    let entries = transcript(&store, fork.id()).await;
    // The open turn was closed: a result for the cut-off call, then turn_completed.
    let n = entries.len();
    assert!(
        matches!(&entries[n - 2], TranscriptEntry::Item { item } if matches!(&item.kind, ItemKind::ToolResult(r) if r.call_id.0 == "c1" && r.output.is_error))
    );
    assert!(matches!(
        &entries[n - 1],
        TranscriptEntry::TurnCompleted {
            status: TurnStatus::Interrupted,
            ..
        }
    ));

    let mut events = fork.subscribe();
    fork.submit(Op::StartTurn {
        input: input("go on"),
    })
    .await
    .unwrap();
    assert_eq!(
        status(&until_done(&mut events).await),
        TurnStatus::Completed
    );
    let last = provider.requests().last().unwrap().clone();
    let text = seen(&last);
    assert!(text.contains("look at it") && text.contains("go on"));
    assert!(
        !text.contains("contents"),
        "the fork ends before the result"
    );
    // The original thread is untouched.
    let original = transcript(&store, thread.id()).await;
    assert!(original.iter().any(|e| matches!(e, TranscriptEntry::Item { item } if matches!(&item.kind, ItemKind::AssistantText { text } if text == "done"))));
}

#[tokio::test]
async fn bad_options_are_config_errors() {
    let provider: Arc<dyn ModelProvider> = Arc::new(ScriptedProvider::new("fake", []));
    let (deps, _) = deps(provider, vec![], allow(), no_answers(), test_config());
    let agent = CoreAgent::new(deps);
    let mut opts = options();
    opts.model.provider = "elsewhere".to_owned();
    assert_eq!(
        agent.start_thread(opts).await.err().unwrap().code,
        AgentErrorCode::Config
    );
    let mut opts = options();
    opts.cwd = "relative".into();
    assert!(agent.start_thread(opts).await.is_err());
    let missing = agent
        .resume_thread(manthan_agent_protocol::ThreadId::new_v7(), options())
        .await;
    assert_eq!(missing.err().unwrap().code, AgentErrorCode::Storage);
    let _ = Duration::ZERO;
    let _: Option<&dyn PermissionEngine> = None;
}

/// A thinking model that spends the summary call on reasoning alone is asked once more, told
/// to write at once, and gets twice the summary cap to think in.
#[tokio::test]
async fn a_summary_that_is_only_reasoning_is_asked_for_again() {
    let only_reasoning: manthan_providers::testing::ScriptedResponse = Ok(vec![
        Ok(ProviderEvent::ReasoningDelta {
            text: "Let me think about what to keep...".to_owned(),
        }),
        Ok(ProviderEvent::Usage { usage: usage() }),
        Ok(ProviderEvent::Stop {
            reason: StopReason::MaxTokens,
        }),
    ]);
    let provider = Arc::new(
        ScriptedProvider::new(
            "fake",
            [
                text("first answer"),
                only_reasoning,
                text("## Goal\nAnswer questions."),
            ],
        )
        .with_capabilities(manthan_providers::ModelCapabilities {
            reasoning: true,
            ..ScriptedProvider::default_capabilities()
        }),
    );
    let (deps, _) = deps(
        provider.clone(),
        Vec::new(),
        allow(),
        no_answers(),
        test_config(),
    );
    let thread = CoreAgent::new(deps).start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("hello"),
        })
        .await
        .unwrap();
    until_done(&mut events).await;
    thread
        .submit(Op::Compact { instructions: None })
        .await
        .unwrap();
    let compact = until_done(&mut events).await;
    assert!(
        compact
            .iter()
            .any(|e| matches!(e.event, Event::Compacted { .. })),
        "{compact:?}"
    );
    let requests = provider.requests();
    assert_eq!(requests.len(), 3);
    let cap = test_config().context.summary_max_tokens * 2;
    assert_eq!(
        requests[1].max_output_tokens,
        Some(cap.min(ScriptedProvider::default_capabilities().max_output_tokens))
    );
    assert!(!seen(&requests[1]).contains("without thinking first"));
    assert!(seen(&requests[2]).contains("without thinking first"));
}

/// A model that closes a string argument with the wrong quote, so the next arguments end up
/// inside it, gets its call split back into arguments before the tool runs and before the
/// call is recorded (so it does not copy the broken call next time).
#[tokio::test]
async fn run_on_tool_arguments_are_split_before_the_tool_runs() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::write(dir.path().join("src/a.rs"), "// TODO one\n// TODO two\n").unwrap();
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        [
            calls(&[(
                "g1",
                "grep",
                json!({"pattern": "TODO", "path": "src\", \"output_mode\": \"count\""}),
            )]),
            text("two"),
        ],
    ));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(manthan_tools::grep::GrepTool)];
    let (deps, _) = deps(
        provider.clone(),
        tools,
        allow(),
        no_answers(),
        test_config(),
    );
    let mut opts = options();
    opts.cwd = dir.path().to_path_buf();
    opts.project_root = dir.path().to_path_buf();
    let thread = CoreAgent::new(deps).start_thread(opts).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn {
            input: input("how many TODOs in src?"),
        })
        .await
        .unwrap();
    let done = until_done(&mut events).await;
    let items = items_of(&done);
    let call = items
        .iter()
        .find_map(|i| match &i.kind {
            ItemKind::ToolCall(c) => Some(c.input.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        call,
        json!({"pattern": "TODO", "path": "src", "output_mode": "count"})
    );
    let result = items
        .iter()
        .find_map(|i| match &i.kind {
            ItemKind::ToolResult(r) => Some(r.output.clone()),
            _ => None,
        })
        .unwrap();
    assert!(!result.is_error, "{}", result.content);
    assert!(result.content.contains('2'), "{}", result.content);
}
