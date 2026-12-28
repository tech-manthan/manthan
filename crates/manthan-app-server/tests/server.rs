//! The server over the real agent core (scripted model, in-memory stores, a fake tool): the
//! handshake, every client method, approvals as server requests, opt-out events, cancelling,
//! backpressure, and threads shared between connections.

#![allow(clippy::too_many_lines)]

mod support;

use std::time::Duration;

use manthan_agent_protocol::{Event, ItemKind, TurnStatus};
use manthan_app_server::jsonrpc::{ErrorCode, Message, RequestId};
use manthan_app_server::methods::names;
use manthan_app_server::{Limits, PROTOCOL_VERSION};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use support::{
    Client, Harness, Options, asking, call, envelopes, event_type, server_requests, text,
};

fn code(e: &manthan_app_server::ErrorObject) -> i64 {
    e.code
}

fn say(text: &str) -> Value {
    json!([{"type": "text", "text": text}])
}

async fn ready(h: &Harness, capabilities: Value) -> Client {
    let mut c = h.connect();
    c.initialize(capabilities).await;
    c
}

#[tokio::test]
async fn the_handshake_comes_first_and_holds_early_requests() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    let e = c.call(names::THREAD_LIST, json!({})).await.unwrap_err();
    assert_eq!(code(&e), ErrorCode::NotInitialized.code());

    let e = c
        .call(
            names::INITIALIZE,
            json!({"client_info": {"name": "x", "version": "1"}, "protocol_version": "2.0"}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&e), ErrorCode::UnsupportedVersion.code());
    assert_eq!(e.data, Some(json!({"server": PROTOCOL_VERSION})));

    let e = c
        .call(names::INITIALIZE, json!({"protocol_version": "1.0"}))
        .await
        .unwrap_err();
    assert_eq!(code(&e), ErrorCode::InvalidParams.code());
    assert_eq!(e.data, Some(json!({"path": "client_info"})));

    // A newer minor version is fine.
    let result = c
        .call(
            names::INITIALIZE,
            json!({"client_info": {"name": "x", "version": "1"}, "protocol_version": "1.7"}),
        )
        .await
        .unwrap();
    assert_eq!(result["protocol_version"], PROTOCOL_VERSION);
    assert_eq!(result["server_info"]["name"], "manthan");
    assert_eq!(result["home"], "/home/test/.manthan");

    // Before `initialized`, requests wait; then they are answered in order.
    let held = c.request(names::THREAD_LIST, json!({})).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(c.conn_is_quiet().await);
    c.notify(names::INITIALIZED, json!({})).await;
    let listed = c.answer(&held).await.unwrap();
    assert_eq!(listed, json!({"threads": []}));

    let again = c
        .call(
            names::INITIALIZE,
            json!({"client_info": {"name": "x", "version": "1"}, "protocol_version": "1.0"}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&again), ErrorCode::InvalidRequest.code());
    let unknown = c.call("thread/teleport", json!({})).await.unwrap_err();
    assert_eq!(code(&unknown), ErrorCode::MethodNotFound.code());
    // Unknown notifications are ignored.
    c.notify("$/progress", json!({})).await;
    assert!(c.call(names::THREAD_LIST, json!({})).await.is_ok());
}

trait Quiet {
    async fn conn_is_quiet(&mut self) -> bool;
}

impl Quiet for Client {
    async fn conn_is_quiet(&mut self) -> bool {
        use manthan_app_server::Connection as _;
        tokio::time::timeout(Duration::from_millis(50), self.conn.recv())
            .await
            .is_err()
    }
}

#[tokio::test]
async fn a_full_turn_streams_every_event_in_order() {
    let h = Harness::new(Options {
        script: vec![
            call("c1", "probe", &json!({"x": 1})),
            text("The probe ran fine."),
        ],
        ..Options::default()
    });
    let mut c = ready(&h, json!({})).await;
    let opened_id = c
        .request(names::THREAD_START, json!({"cwd": h.cwd(), "mode": "plan"}))
        .await;
    // The answer comes before the thread's first event.
    let first = c.next().await.unwrap();
    let Message::Response { id, result, .. } = first else {
        panic!("{first:?}")
    };
    assert_eq!(id, opened_id);
    let thread_id = result["thread"]["id"].as_str().unwrap().to_owned();
    assert_eq!(result["thread"]["mode"], "plan");
    assert_eq!(result["thread"]["cwd"], json!(h.cwd()));

    let started = c.next().await.unwrap();
    assert_eq!(event_type(&started), Some("thread_started"));

    let turn = c
        .request(
            names::TURN_START,
            json!({"thread_id": thread_id, "input": {"content": say("run the probe")}}),
        )
        .await;
    let ack = c.next().await.unwrap();
    assert_eq!(ack, Message::response(turn, json!({})));
    let messages = c.until_turn_completed().await;
    let events = envelopes(&messages);
    let mut all = vec![
        serde_json::from_value(match &started {
            Message::Notification {
                params: Some(p), ..
            } => p.clone(),
            _ => unreachable!(),
        })
        .unwrap(),
    ];
    all.extend(events.clone());
    for (i, e) in all.iter().enumerate() {
        assert_eq!(e.seq, i as u64, "{e:?}");
        assert_eq!(e.thread_id.to_string(), thread_id);
    }
    assert!(matches!(events[0].event, Event::TurnStarted { .. }));
    assert!(
        events
            .iter()
            .any(|e| matches!(e.event, Event::ItemDelta { .. }))
    );
    let Event::TurnCompleted { status, .. } = &events.last().unwrap().event else {
        panic!()
    };
    assert_eq!(*status, TurnStatus::Completed);
    assert_eq!(h.tool.calls(), vec![json!({"x": 1})]);

    // The stored thread reads back with its turn.
    let read = c
        .call(names::THREAD_READ, json!({"thread_id": thread_id}))
        .await
        .unwrap();
    assert_eq!(read["thread"]["id"], thread_id);
    let turns = read["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0]["status"], "completed");
    let kinds: Vec<&str> = turns[0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["user_message", "tool_call", "tool_result", "assistant_text"]
    );

    let listed = c.call(names::THREAD_LIST, json!({})).await.unwrap();
    assert_eq!(listed["threads"][0]["id"], thread_id);
    let none = c
        .call(names::THREAD_LIST, json!({"project_root": "/elsewhere"}))
        .await
        .unwrap();
    assert_eq!(none, json!({"threads": []}));
}

#[tokio::test]
async fn approvals_go_to_clients_that_answer_them() {
    let h = Harness::new(Options {
        script: vec![call("c1", "probe", &json!({})), text("done")],
        permissions: asking("probe"),
        ..Options::default()
    });
    let mut c = ready(&h, json!({"approvals": true})).await;
    let thread = c.start(&h.cwd()).await;
    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": say("go")}}),
    )
    .await
    .unwrap();
    let before = c
        .until(
            |m| matches!(m, Message::Request { method, .. } if method == names::APPROVAL_REQUEST),
        )
        .await;
    // The event comes first, so a second viewer can show the prompt too.
    assert_eq!(
        event_type(&before[before.len() - 2]),
        Some("approval_requested")
    );
    let (id, _, params) = server_requests(&before).pop().unwrap();
    assert_eq!(params["request"]["prompt"]["tool"], "probe");
    assert_eq!(params["request"]["thread_id"], thread);
    c.send(Message::response(
        id,
        json!({"decision": {"type": "allow_once"}}),
    ))
    .await;
    let after = c.until_turn_completed().await;
    assert!(after.iter().all(
        |m| !matches!(m, Message::Notification { method, .. } if method == names::CANCEL_REQUEST)
    ));
    let decided = envelopes(&after).into_iter().any(|e| matches!(
        &e.event,
        Event::ItemCompleted { item } if matches!(&item.kind, ItemKind::ApprovalDecision(o) if o.decision == manthan_agent_protocol::ApprovalDecision::AllowOnce)
    ));
    assert!(decided);
    assert_eq!(h.tool.calls().len(), 1);
}

#[tokio::test]
async fn an_error_answer_or_a_bad_one_denies() {
    for answer in [
        Message::error(
            Some(RequestId::Text("srv-1".into())),
            ErrorCode::InternalError.with("no"),
        ),
        Message::response(RequestId::Text("srv-1".into()), json!({"decision": "sure"})),
    ] {
        let h = Harness::new(Options {
            script: vec![call("c1", "probe", &json!({})), text("ok, not running it")],
            permissions: asking("probe"),
            ..Options::default()
        });
        let mut c = ready(&h, json!({"approvals": true})).await;
        let thread = c.start(&h.cwd()).await;
        c.call(
            names::TURN_START,
            json!({"thread_id": thread, "input": {"content": say("go")}}),
        )
        .await
        .unwrap();
        c.until(|m| matches!(m, Message::Request { .. })).await;
        c.send(answer).await;
        let after = c.until_turn_completed().await;
        let denied = envelopes(&after).into_iter().any(|e| matches!(
            &e.event,
            Event::ItemCompleted { item } if matches!(&item.kind, ItemKind::ApprovalDecision(o) if o.decision == manthan_agent_protocol::ApprovalDecision::Deny { note: None })
        ));
        assert!(denied);
        assert!(h.tool.calls().is_empty());
    }
}

#[tokio::test]
async fn without_the_capability_approvals_come_as_events_and_thread_op_answers() {
    let h = Harness::new(Options {
        script: vec![call("c1", "probe", &json!({})), text("done")],
        permissions: asking("probe"),
        ..Options::default()
    });
    let mut c = ready(&h, json!({})).await;
    let thread = c.start(&h.cwd()).await;
    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": say("go")}}),
    )
    .await
    .unwrap();
    let before = c
        .until(|m| event_type(m) == Some("approval_requested"))
        .await;
    assert!(server_requests(&before).is_empty());
    let approval = envelopes(&before)
        .into_iter()
        .find_map(|e| match e.event {
            Event::ApprovalRequested { request } => Some(request.approval_id),
            _ => None,
        })
        .unwrap();
    // A wrong id is the agent's error.
    let wrong = c
        .call(
            names::THREAD_OP,
            json!({"thread_id": thread, "op": {"type": "approve", "approval_id": manthan_agent_protocol::ApprovalId::new_v7(), "decision": {"type": "allow_once"}}}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&wrong), ErrorCode::AgentError.code());
    assert_eq!(wrong.data, Some(json!({"agent_code": "internal"})));
    c.call(
        names::THREAD_OP,
        json!({"thread_id": thread, "op": {"type": "approve", "approval_id": approval, "decision": {"type": "allow_once"}}}),
    )
    .await
    .unwrap();
    let after = c.until_turn_completed().await;
    assert!(server_requests(&after).is_empty());
    assert_eq!(h.tool.calls().len(), 1);
}

#[tokio::test]
async fn an_interrupt_withdraws_the_pending_approval() {
    let h = Harness::new(Options {
        script: vec![call("c1", "probe", &json!({}))],
        permissions: asking("probe"),
        ..Options::default()
    });
    let mut c = ready(&h, json!({"approvals": true})).await;
    let thread = c.start(&h.cwd()).await;
    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": say("go")}}),
    )
    .await
    .unwrap();
    let before = c.until(|m| matches!(m, Message::Request { .. })).await;
    let (id, _, _) = server_requests(&before).pop().unwrap();

    // Rewind needs an idle thread.
    let rewind = c
        .call(
            names::THREAD_OP,
            json!({"thread_id": thread, "op": {"type": "rewind", "checkpoint_id": manthan_agent_protocol::CheckpointId::new_v7(), "scope": "conversation"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&rewind), ErrorCode::TurnInProgress.code());

    c.call(names::TURN_INTERRUPT, json!({"thread_id": thread}))
        .await
        .unwrap();
    let after = c.until_turn_completed().await;
    let cancelled = after.iter().any(|m| {
        matches!(
            m,
            Message::Notification { method, params: Some(p), .. }
                if method == names::CANCEL_REQUEST && p["id"] == json!(id)
        )
    });
    assert!(cancelled, "{after:?}");
    let Some(Event::TurnCompleted { status, .. }) =
        envelopes(&after).last().map(|e| e.event.clone())
    else {
        panic!()
    };
    assert_eq!(status, TurnStatus::Interrupted);
    // A late answer is ignored.
    c.send(Message::response(
        id,
        json!({"decision": {"type": "allow_once"}}),
    ))
    .await;
    assert!(c.call(names::THREAD_LIST, json!({})).await.is_ok());
    assert!(h.tool.calls().is_empty());
}

#[tokio::test]
async fn opted_out_events_are_skipped_but_counted() {
    let h = Harness::new(Options {
        script: vec![text("one two three four")],
        ..Options::default()
    });
    let mut c = ready(&h, json!({"opt_out_events": ["item_delta", "token_usage"]})).await;
    let thread = c.start(&h.cwd()).await;
    c.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": say("hi")}}),
    )
    .await
    .unwrap();
    let messages = c.until_turn_completed().await;
    let events = envelopes(&messages);
    assert!(
        events
            .iter()
            .all(|e| !matches!(e.event, Event::ItemDelta { .. } | Event::TokenUsage { .. }))
    );
    let seqs: Vec<u64> = events.iter().map(|e| e.seq).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    assert!(
        seqs.windows(2).any(|w| w[1] > w[0] + 1),
        "gaps where deltas were: {seqs:?}"
    );
}

#[tokio::test]
async fn ops_shortcuts_and_errors() {
    let h = Harness::new(Options {
        script: vec![text("first"), text("second")],
        ..Options::default()
    });
    let mut c = ready(&h, json!({})).await;
    let thread = c.start(&h.cwd()).await;
    // Every op through thread/op.
    c.call(
        names::THREAD_OP,
        json!({"thread_id": thread, "op": {"type": "set_mode", "mode": "accept-edits"}}),
    )
    .await
    .unwrap();
    c.call(
        names::THREAD_OP,
        json!({"thread_id": thread, "op": {"type": "set_thinking", "level": "high"}}),
    )
    .await
    .unwrap();
    let bad_model = c
        .call(
            names::THREAD_OP,
            json!({"thread_id": thread, "op": {"type": "set_model", "model": {"provider": "nope", "model": "m"}}}),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_model.data, Some(json!({"agent_code": "config"})));
    let bad_op = c
        .call(
            names::THREAD_OP,
            json!({"thread_id": thread, "op": {"type": "fly"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&bad_op), ErrorCode::InvalidParams.code());
    assert_eq!(bad_op.data, Some(json!({"path": "op.type"})));
    let modes = c.until(|m| event_type(m) == Some("thinking_changed")).await;
    assert!(modes.iter().any(|m| event_type(m) == Some("mode_changed")));

    // Steer while idle starts a turn.
    c.call(
        names::TURN_STEER,
        json!({"thread_id": thread, "input": {"content": say("steer")}}),
    )
    .await
    .unwrap();
    c.until_turn_completed().await;
    // A resume of a thread already open here answers it again, with what changed since.
    let again = c
        .call(
            names::THREAD_RESUME,
            json!({"thread_id": thread, "cwd": h.cwd()}),
        )
        .await
        .unwrap();
    assert_eq!(again["thread"]["mode"], "accept-edits");

    for (method, params) in [
        (
            names::TURN_START,
            json!({"thread_id": manthan_agent_protocol::ThreadId::new_v7(), "input": {"content": say("x")}}),
        ),
        (
            names::TURN_INTERRUPT,
            json!({"thread_id": manthan_agent_protocol::ThreadId::new_v7()}),
        ),
        (
            names::THREAD_CLOSE,
            json!({"thread_id": manthan_agent_protocol::ThreadId::new_v7()}),
        ),
        (
            names::THREAD_READ,
            json!({"thread_id": manthan_agent_protocol::ThreadId::new_v7()}),
        ),
        (
            names::THREAD_RESUME,
            json!({"thread_id": manthan_agent_protocol::ThreadId::new_v7(), "cwd": h.cwd()}),
        ),
        (
            names::THREAD_FORK,
            json!({"fork": {"thread_id": manthan_agent_protocol::ThreadId::new_v7(), "through_item": null}, "cwd": h.cwd()}),
        ),
    ] {
        let e = c.call(method, params).await.unwrap_err();
        assert_eq!(code(&e), ErrorCode::ThreadNotFound.code(), "{method}");
    }
    let bad_id = c
        .call(
            names::THREAD_READ,
            json!({"thread_id": "usr_01kd7jw400e008000000000001"}),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_id.data, Some(json!({"path": "thread_id"})));

    c.call(names::THREAD_CLOSE, json!({"thread_id": thread}))
        .await
        .unwrap();
    let closed = c
        .call(
            names::TURN_START,
            json!({"thread_id": thread, "input": {"content": say("x")}}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&closed), ErrorCode::ThreadNotFound.code());
    assert!(h.server.open_threads().is_empty());

    // Resumed from its transcript, then forked.
    let resumed = c
        .call(
            names::THREAD_RESUME,
            json!({"thread_id": thread, "cwd": h.cwd()}),
        )
        .await
        .unwrap();
    assert_eq!(resumed["thread"]["id"], thread);
    let forked = c
        .call(
            names::THREAD_FORK,
            json!({"fork": {"thread_id": thread, "through_item": null}, "cwd": h.cwd()}),
        )
        .await
        .unwrap();
    assert_ne!(forked["thread"]["id"], thread);
    assert_eq!(forked["thread"]["forked_from"]["thread_id"], thread);
    assert_eq!(h.server.open_threads().len(), 2);
}

#[tokio::test]
async fn thread_options_are_checked() {
    let h = Harness::new(Options {
        default_model: None,
        ..Options::default()
    });
    let mut c = ready(&h, json!({})).await;
    let relative = c
        .call(names::THREAD_START, json!({"cwd": "relative/dir"}))
        .await
        .unwrap_err();
    assert_eq!(relative.data, Some(json!({"path": "cwd"})));
    let missing = c
        .call(names::THREAD_START, json!({"cwd": h.cwd().join("missing")}))
        .await
        .unwrap_err();
    assert_eq!(missing.data, Some(json!({"path": "cwd"})));
    let root = c
        .call(
            names::THREAD_START,
            json!({"cwd": h.cwd(), "project_root": "x"}),
        )
        .await
        .unwrap_err();
    assert_eq!(root.data, Some(json!({"path": "project_root"})));
    let no_model = c
        .call(names::THREAD_START, json!({"cwd": h.cwd()}))
        .await
        .unwrap_err();
    assert_eq!(no_model.data, Some(json!({"agent_code": "config"})));
    let sandbox = c
        .call(
            names::THREAD_START,
            json!({"cwd": h.cwd(), "model": {"provider": "fake", "model": "m"}, "sandbox": {"mode": "read_only"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(sandbox.data, Some(json!({"agent_code": "config"})));
    let unknown_provider = c
        .call(
            names::THREAD_START,
            json!({"cwd": h.cwd(), "model": {"provider": "other", "model": "m"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&unknown_provider), ErrorCode::AgentError.code());

    // The project root is the git work tree around cwd.
    let inner = h.cwd().join("repo").join("src");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::create_dir_all(h.cwd().join("repo").join(".git")).unwrap();
    let opened = c
        .call(
            names::THREAD_START,
            json!({"cwd": inner, "model": {"provider": "fake", "model": "m"}}),
        )
        .await
        .unwrap();
    assert_eq!(
        opened["thread"]["project_root"],
        json!(h.cwd().join("repo"))
    );
}

#[tokio::test]
async fn the_thread_limit_per_connection_holds() {
    let h = Harness::new(Options {
        limits: Limits {
            max_threads_per_connection: 1,
            max_queued_events: 100,
            ..Limits::default()
        },
        ..Options::default()
    });
    let mut c = ready(&h, json!({})).await;
    let first = c.start(&h.cwd()).await;
    let e = c
        .call(names::THREAD_START, json!({"cwd": h.cwd()}))
        .await
        .unwrap_err();
    assert_eq!(code(&e), ErrorCode::InvalidRequest.code());
    c.call(names::THREAD_CLOSE, json!({"thread_id": first}))
        .await
        .unwrap();
    c.start(&h.cwd()).await;
}

#[tokio::test]
async fn a_second_connection_takes_an_idle_thread_over_but_not_a_running_one() {
    let h = Harness::new(Options {
        script: vec![call("c1", "probe", &json!({})), text("done")],
        permissions: asking("probe"),
        ..Options::default()
    });
    let mut a = ready(&h, json!({})).await;
    let mut b = ready(&h, json!({})).await;
    let thread = a.start(&h.cwd()).await;
    a.call(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": say("go")}}),
    )
    .await
    .unwrap();
    let asked = a
        .until(|m| event_type(m) == Some("approval_requested"))
        .await;
    let busy = b
        .call(
            names::THREAD_RESUME,
            json!({"thread_id": thread, "cwd": h.cwd()}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&busy), ErrorCode::TurnInProgress.code());
    let busy_fork = b
        .call(
            names::THREAD_FORK,
            json!({"fork": {"thread_id": thread, "through_item": null}, "cwd": h.cwd()}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&busy_fork), ErrorCode::TurnInProgress.code());
    // Another connection cannot drive it.
    let foreign = b
        .call(names::TURN_INTERRUPT, json!({"thread_id": thread}))
        .await
        .unwrap_err();
    assert_eq!(code(&foreign), ErrorCode::ThreadNotFound.code());
    let approval = envelopes(&asked)
        .into_iter()
        .find_map(|e| match e.event {
            Event::ApprovalRequested { request } => Some(request.approval_id),
            _ => None,
        })
        .unwrap();
    a.call(
        names::THREAD_OP,
        json!({"thread_id": thread, "op": {"type": "approve", "approval_id": approval, "decision": {"type": "allow_once"}}}),
    )
    .await
    .unwrap();
    a.until_turn_completed().await;

    let taken = b
        .call(
            names::THREAD_RESUME,
            json!({"thread_id": thread, "cwd": h.cwd()}),
        )
        .await
        .unwrap();
    assert_eq!(taken["thread"]["id"], thread);
    let warned = a.until(|m| event_type(m) == Some("warning")).await;
    let message = envelopes(&warned).pop().unwrap();
    let Event::Warning { message } = message.event else {
        panic!()
    };
    assert!(message.starts_with("thread_closed:"), "{message}");
    let gone = a
        .call(names::TURN_INTERRUPT, json!({"thread_id": thread}))
        .await
        .unwrap_err();
    assert_eq!(code(&gone), ErrorCode::ThreadNotFound.code());
    b.call(names::TURN_INTERRUPT, json!({"thread_id": thread}))
        .await
        .unwrap();
}

#[tokio::test]
async fn shutdown_closes_threads_and_the_connection() {
    let h = Harness::new(Options::default());
    let mut c = ready(&h, json!({})).await;
    c.start(&h.cwd()).await;
    assert_eq!(h.server.open_threads().len(), 1);
    let ack = c.call(names::SHUTDOWN, json!({})).await.unwrap();
    assert_eq!(ack, json!({}));
    // What was queued before the answer still arrives; then the connection ends.
    while let Some(m) = c.next().await {
        assert!(matches!(m, Message::Notification { .. }), "{m:?}");
    }
    tokio::time::timeout(Duration::from_secs(5), &mut c.task)
        .await
        .unwrap()
        .unwrap();
    assert!(h.server.open_threads().is_empty());
}

#[tokio::test]
async fn a_client_that_goes_away_leaves_no_threads_open() {
    let h = Harness::new(Options::default());
    let mut c = ready(&h, json!({})).await;
    c.start(&h.cwd()).await;
    let Client { conn, task, .. } = c;
    drop(conn);
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(h.server.open_threads().is_empty());
}

#[tokio::test]
async fn a_client_that_stops_reading_is_cut_off() {
    let long: String = (0..400).map(|i| format!("w{i} ")).collect();
    let h = Harness::new(Options {
        script: vec![text(&long)],
        limits: Limits {
            max_threads_per_connection: 4,
            max_queued_events: 20,
            ..Limits::default()
        },
        ..Options::default()
    });
    let mut c = h.connect_slow(1);
    c.initialize(json!({})).await;
    let thread = c.start(&h.cwd()).await;
    c.request(
        names::TURN_START,
        json!({"thread_id": thread, "input": {"content": say("talk")}}),
    )
    .await;
    // Not reading: the server must end the connection on its own.
    tokio::time::timeout(Duration::from_secs(10), &mut c.task)
        .await
        .expect("the server kept a client that fell behind")
        .unwrap();
    assert!(h.server.open_threads().is_empty());
    let mut rest = Vec::new();
    while let Some(m) = c.next().await {
        rest.push(m);
    }
    assert!(rest.len() < 25, "{} messages", rest.len());
}
