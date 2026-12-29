//! The `ask_user` tool through the core with the scripted provider: a question becomes
//! `input_requested`, `Op::ProvideInput` answers it, `input_resolved` follows on the answer and
//! on an interrupt; without `[tools] ask_user` or a client that shows questions the model is
//! told that nobody can answer, and subagents never ask.

#![allow(clippy::too_many_lines)]

mod common;

use std::sync::Arc;

use common::*;
use futures::stream::BoxStream;
use manthan_agent_core::{Agent, AgentConfig, CoreAgent, ThreadHandle};
use manthan_agent_protocol::{
    AgentErrorCode, Event, EventEnvelope, InputRequest, InputRequestId, InputResponse, InputSource,
    Op, ToolCallId, TurnStatus,
};
use manthan_permissions::testing::{ScriptedApprovalUi, StaticPermissionEngine};
use manthan_providers::testing::{ScriptedProvider, ScriptedResponse};
use manthan_tools::Tool;
use manthan_tools::ask::AskUserTool;
use serde_json::json;

struct World {
    thread: Arc<dyn ThreadHandle>,
    provider: Arc<ScriptedProvider>,
    events: BoxStream<'static, EventEnvelope>,
}

fn ask_config(on: bool) -> AgentConfig {
    let mut config = test_config();
    config.tools.ask_user = on;
    config
}

async fn world(script: Vec<ScriptedResponse>, config: AgentConfig, shows: bool) -> World {
    let provider = Arc::new(ScriptedProvider::new("fake", script));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(AskUserTool)];
    let (deps, _store) = deps(
        provider.clone(),
        tools,
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    let mut agent = CoreAgent::new(deps);
    if shows {
        agent = agent.with_input_requests();
    }
    let thread = agent.start_thread(options()).await.unwrap();
    let events = thread.subscribe();
    World {
        thread,
        provider,
        events,
    }
}

fn ask_call(question: &str, options: &[&str]) -> ScriptedResponse {
    calls(&[(
        "q1",
        "ask_user",
        json!({"question": question, "options": options}),
    )])
}

/// Starts a turn and waits for its question.
async fn asked(w: &mut World) -> (InputRequest, Vec<EventEnvelope>) {
    w.thread
        .submit(Op::StartTurn {
            input: input("set it up"),
        })
        .await
        .unwrap();
    let events = until(&mut w.events, |e| matches!(e, Event::InputRequested { .. })).await;
    let Some(Event::InputRequested { request }) = events.last().map(|e| e.event.clone()) else {
        unreachable!("until stops on input_requested")
    };
    (request, events)
}

fn resolved(events: &[EventEnvelope], id: InputRequestId) -> usize {
    events
        .iter()
        .filter(|e| matches!(&e.event, Event::InputResolved { request_id } if *request_id == id))
        .count()
}

fn turn_started(events: &[EventEnvelope]) -> manthan_agent_protocol::TurnId {
    events
        .iter()
        .find_map(|e| match &e.event {
            Event::TurnStarted { turn_id, .. } => Some(*turn_id),
            _ => None,
        })
        .expect("no turn_started")
}

#[tokio::test]
async fn an_answer_reaches_the_model() {
    let mut w = world(
        vec![
            ask_call("Tabs or spaces?", &["tabs", "spaces"]),
            text("Spaces it is."),
        ],
        ask_config(true),
        true,
    )
    .await;
    let (request, before) = asked(&mut w).await;
    assert_eq!(request.message, "Tabs or spaces?");
    assert_eq!(request.options, ["tabs", "spaces"]);
    assert_eq!(request.schema, None);
    assert_eq!(request.turn_id, turn_started(&before));
    assert_eq!(
        request.source,
        InputSource::AskUser {
            call_id: ToolCallId("q1".into())
        }
    );

    // An answer to a question that is not waiting is an error, and changes nothing.
    let err = w
        .thread
        .submit(Op::ProvideInput {
            request_id: InputRequestId::new_v7(),
            response: InputResponse::Decline,
        })
        .await
        .unwrap_err();
    assert_eq!(err.code, AgentErrorCode::Internal);
    assert!(err.message.contains("no question"), "{}", err.message);

    w.thread
        .submit(Op::ProvideInput {
            request_id: request.id,
            response: InputResponse::Accept {
                content: json!("spaces"),
            },
        })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert_eq!(resolved(&events, request.id), 1);
    let requests = w.provider.requests();
    assert!(
        seen(&requests[1]).contains("The user answered: spaces"),
        "{}",
        seen(&requests[1])
    );
    // The same question cannot be answered twice.
    let again = w
        .thread
        .submit(Op::ProvideInput {
            request_id: request.id,
            response: InputResponse::Decline,
        })
        .await;
    assert!(again.is_err());
    w.thread.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_structured_answer_and_a_decline() {
    let mut w = world(
        vec![
            ask_call("Which database?", &[]),
            ask_call("Run the migration now?", &["yes", "no"]),
            text("I will leave it for now."),
        ],
        ask_config(true),
        true,
    )
    .await;
    let (first, _) = asked(&mut w).await;
    assert_eq!(first.options, Vec::<String>::new());
    w.thread
        .submit(Op::ProvideInput {
            request_id: first.id,
            response: InputResponse::Accept {
                content: json!({"answer": "sqlite"}),
            },
        })
        .await
        .unwrap();
    let events = until(&mut w.events, |e| matches!(e, Event::InputRequested { .. })).await;
    assert_eq!(resolved(&events, first.id), 1);
    let Some(Event::InputRequested { request: second }) = events.last().map(|e| e.event.clone())
    else {
        unreachable!()
    };
    assert_ne!(second.id, first.id);
    w.thread
        .submit(Op::ProvideInput {
            request_id: second.id,
            response: InputResponse::Decline,
        })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert_eq!(resolved(&events, second.id), 1);
    let requests = w.provider.requests();
    assert!(seen(&requests[1]).contains("The user answered: sqlite"));
    assert!(seen(&requests[2]).contains("The user declined to answer"));
    w.thread.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_dismissed_question_is_an_error_for_the_model() {
    let mut w = world(
        vec![ask_call("Which branch?", &[]), text("ok")],
        ask_config(true),
        true,
    )
    .await;
    let (request, _) = asked(&mut w).await;
    w.thread
        .submit(Op::ProvideInput {
            request_id: request.id,
            response: InputResponse::Cancel,
        })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(seen(&w.provider.requests()[1]).contains("withdrawn before the user answered"));
    w.thread.shutdown().await.unwrap();
}

#[tokio::test]
async fn an_interrupt_withdraws_the_question() {
    let mut w = world(
        vec![ask_call("Deploy to staging?", &["yes", "no"])],
        ask_config(true),
        true,
    )
    .await;
    let (request, _) = asked(&mut w).await;
    w.thread.submit(Op::Interrupt).await.unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Interrupted);
    // Withdrawn once, before the turn ended.
    assert_eq!(resolved(&events, request.id), 1);
    let late = w
        .thread
        .submit(Op::ProvideInput {
            request_id: request.id,
            response: InputResponse::Accept {
                content: json!("yes"),
            },
        })
        .await;
    assert!(late.is_err());
    // Only the first request reached the model: nothing was answered.
    assert_eq!(w.provider.requests().len(), 1);
    w.thread.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutting_down_withdraws_the_question() {
    let mut w = world(
        vec![ask_call("Keep the old file?", &[])],
        ask_config(true),
        true,
    )
    .await;
    let (request, _) = asked(&mut w).await;
    w.thread.shutdown().await.unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(resolved(&events, request.id), 1);
}

/// Runs one `ask_user` call that nobody can answer; what the model got back.
async fn unanswerable(config: AgentConfig, shows: bool) -> (Vec<EventEnvelope>, String) {
    let mut w = world(
        vec![ask_call("Which port?", &[]), text("I picked one.")],
        config,
        shows,
    )
    .await;
    w.thread
        .submit(Op::StartTurn {
            input: input("set it up"),
        })
        .await
        .unwrap();
    let events = until_done(&mut w.events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.event, Event::InputRequested { .. }))
    );
    let requests = w.provider.requests();
    w.thread.shutdown().await.unwrap();
    (events, seen(&requests[1]))
}

#[tokio::test]
async fn without_a_client_that_shows_questions_nobody_can_answer() {
    let (_, seen) = unanswerable(ask_config(true), false).await;
    assert!(seen.contains("Nobody can answer questions"), "{seen}");
}

#[tokio::test]
async fn without_the_switch_nobody_can_answer() {
    let (_, seen) = unanswerable(ask_config(false), true).await;
    assert!(seen.contains("Nobody can answer questions"), "{seen}");
}

#[tokio::test]
async fn invalid_questions_are_errors_for_the_model_and_ask_nothing() {
    let mut w = world(
        vec![
            calls(&[(
                "q1",
                "ask_user",
                json!({"question": "Pick", "options": ["a", "A"]}),
            )]),
            calls(&[("q2", "ask_user", json!({"question": "  "}))]),
            calls(&[("q3", "ask_user", json!({"text": "wrong field"}))]),
            text("ok"),
        ],
        ask_config(true),
        true,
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
    let requests = w.provider.requests();
    assert!(seen(&requests[1]).contains("The options repeat"));
    assert!(seen(&requests[2]).contains("The question is empty"));
    assert!(seen(&requests[3]).contains("Invalid input for ask_user"));
    w.thread.shutdown().await.unwrap();
}

#[tokio::test]
async fn subagents_never_ask() {
    let mut config = ask_config(true);
    config.subagents.enabled = true;
    let provider = Arc::new(ScriptedProvider::new(
        "fake",
        vec![
            calls(&[("c1", "task", json!({"prompt": "Find out the port."}))]),
            ask_call("Which port?", &[]),
            text("Nobody could tell me; I assumed 8080."),
            text("Done."),
        ],
    ));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(AskUserTool)];
    let (deps, _store) = deps(
        provider.clone(),
        tools,
        Arc::new(StaticPermissionEngine::allow_all()),
        Arc::new(ScriptedApprovalUi::new([])),
        config,
    );
    let agent = CoreAgent::new(deps)
        .with_subagents(&[])
        .with_input_requests();
    let thread = agent.start_thread(options()).await.unwrap();
    let mut events = thread.subscribe();
    thread
        .submit(Op::StartTurn { input: input("go") })
        .await
        .unwrap();
    let events = until_done(&mut events).await;
    assert_eq!(status(&events), TurnStatus::Completed);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e.event, Event::InputRequested { .. }))
    );
    let requests = provider.requests();
    assert_eq!(requests.len(), 4);
    assert!(seen(&requests[2]).contains("Nobody can answer questions"));
    thread.shutdown().await.unwrap();
}
