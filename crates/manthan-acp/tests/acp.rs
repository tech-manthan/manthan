//! The adapter end to end: an ACP client over an in-process pipe drives the real agent core
//! with a scripted model.

mod support;

use std::time::Duration;

use manthan_acp::wire::{codes, names};
use manthan_agent_protocol::{ApprovalDecision, ThreadId};
use manthan_app_server::jsonrpc::Message;
use manthan_mcp::McpServerConfig;
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use support::{Harness, Options, asking, call, kind, text, thinking_then};
use tokio::io::AsyncWriteExt as _;

fn prompt(session: &str, words: &str) -> Value {
    json!({"sessionId": session, "prompt": [{"type": "text", "text": words}]})
}

#[tokio::test]
async fn the_handshake_pins_version_one_and_says_what_the_agent_can_do() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    let early = c.call(names::SESSION_LIST, json!({})).await.unwrap_err();
    assert_eq!(early.code, codes::INVALID_REQUEST);
    let id = c
        .request(
            names::INITIALIZE,
            json!({"protocolVersion": 7, "clientCapabilities": {"fs": {"readTextFile": true}, "terminal": true}}),
        )
        .await;
    let init = c.answer(&id).await.unwrap();
    assert_eq!(init["protocolVersion"], 1);
    assert_eq!(init["agentInfo"]["name"], "manthan");
    assert_eq!(init["authMethods"], json!([]));
    let caps = &init["agentCapabilities"];
    assert_eq!(caps["loadSession"], true);
    assert_eq!(
        caps["promptCapabilities"],
        json!({"image": true, "audio": false, "embeddedContext": true})
    );
    assert_eq!(caps["mcpCapabilities"], json!({"http": true, "sse": true}));
    assert_eq!(
        caps["sessionCapabilities"],
        json!({"list": {}, "close": {}, "resume": {}})
    );
    let again = c
        .call(names::INITIALIZE, json!({"protocolVersion": 1}))
        .await
        .unwrap_err();
    assert_eq!(again.code, codes::INVALID_REQUEST);
    assert_eq!(
        c.call(names::AUTHENTICATE, json!({"methodId": "x"}))
            .await
            .unwrap(),
        json!({})
    );
}

#[tokio::test]
async fn a_new_session_offers_modes_models_thinking_and_commands() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    c.initialize().await;
    let (session, result) = c.new_session(&h.cwd()).await;
    assert!(session.starts_with("thr_"), "{session}");
    assert_eq!(result["modes"]["currentModeId"], "default");
    let modes: Vec<&str> = result["modes"]["availableModes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(modes, ["default", "accept-edits", "plan"]);
    let options = result["configOptions"].as_array().unwrap();
    let ids: Vec<&str> = options.iter().map(|o| o["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["mode", "model", "thought_level"]);
    assert_eq!(options[1]["category"], "model");
    assert_eq!(options[1]["type"], "select");
    assert_eq!(options[1]["currentValue"], "fake/fake-model");
    assert_eq!(options[1]["options"].as_array().unwrap().len(), 2);
    let updates = c
        .updates_until(|u| kind(u) == "available_commands_update")
        .await;
    let commands: Vec<&str> = updates.last().unwrap()["availableCommands"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(commands, ["compact", "rename", "review"]);
    let requests = h.engines.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].cwd, h.cwd());
}

#[tokio::test]
async fn a_prompt_streams_text_and_thoughts_and_ends_the_turn() {
    let h = Harness::new(Options {
        script: vec![thinking_then("let me think", "hello there")],
        ..Options::default()
    });
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "hi"))
        .await;
    let answer = c.answer(&id).await.unwrap();
    assert_eq!(answer, json!({"stopReason": "end_turn"}));
    let updates: Vec<Value> = c
        .drain(Duration::from_millis(100))
        .await
        .into_iter()
        .filter_map(|m| match m {
            Message::Notification { method, params, .. } if method == names::SESSION_UPDATE => {
                Some(params.unwrap()["update"].clone())
            }
            _ => None,
        })
        .collect();
    let thought: String = updates
        .iter()
        .filter(|u| kind(u) == "agent_thought_chunk")
        .map(|u| u["content"]["text"].as_str().unwrap())
        .collect();
    let said: String = updates
        .iter()
        .filter(|u| kind(u) == "agent_message_chunk")
        .map(|u| u["content"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(thought, "let me think");
    assert_eq!(said, "hello there");
    assert!(
        updates
            .iter()
            .filter(|u| kind(u) == "agent_message_chunk")
            .all(|u| u["messageId"]
                .as_str()
                .is_some_and(|m| m.starts_with("item_")))
    );
    assert!(
        updates.iter().any(|u| kind(u) == "usage_update"),
        "{updates:#?}"
    );
}

#[tokio::test]
async fn a_tool_call_shows_its_diff_asks_and_completes() {
    let h = Harness::new(Options {
        script: vec![
            call(
                "call_1",
                "write",
                &json!({"path": "hello.txt", "content": "hi\n"}),
            ),
            text("done"),
        ],
        permissions: asking(&["write"]),
        ..Options::default()
    });
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "write it"))
        .await;
    let (ask, params, before) = c.permission_request().await;
    let path = h.cwd().join("hello.txt");
    let first = before.iter().find(|u| kind(u) == "tool_call").unwrap();
    assert_eq!(first["toolCallId"], "call_1");
    assert_eq!(first["status"], "pending");
    assert_eq!(first["kind"], "edit");
    let full = before
        .iter()
        .find(|u| kind(u) == "tool_call_update" && u.get("rawInput").is_some())
        .expect("the call's input");
    assert_eq!(full["title"], "Write hello.txt");
    assert_eq!(
        full["content"],
        json!([{"type": "diff", "path": path, "newText": "hi\n"}])
    );
    assert_eq!(full["locations"], json!([{"path": path}]));
    assert_eq!(params["sessionId"], session.as_str());
    assert_eq!(params["toolCall"]["toolCallId"], "call_1");
    assert_eq!(params["toolCall"]["content"][0]["type"], "diff");
    let kinds: Vec<&str> = params["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["allow_once", "allow_always", "reject_once", "reject_always"]
    );
    c.choose(ask, "allow_once").await;
    assert_eq!(
        c.answer(&id).await.unwrap(),
        json!({"stopReason": "end_turn"})
    );
    let rest: Vec<Value> = c
        .drain(Duration::from_millis(100))
        .await
        .into_iter()
        .filter_map(|m| match m {
            Message::Notification { params, .. } => Some(params.unwrap()["update"].clone()),
            _ => None,
        })
        .collect();
    let statuses: Vec<&str> = rest
        .iter()
        .filter(|u| kind(u) == "tool_call_update")
        .filter_map(|u| u["status"].as_str())
        .collect();
    assert_eq!(statuses, ["in_progress", "completed"]);
    let done = rest.iter().find(|u| u["status"] == "completed").unwrap();
    assert_eq!(done["content"][0]["type"], "diff");
    assert_eq!(done["rawOutput"]["is_error"], false);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hi\n");
    assert!(rest.iter().any(|u| kind(u) == "agent_message_chunk"));
}

async fn probe_session(
    script: Vec<manthan_providers::testing::ScriptedResponse>,
) -> (Harness, support::Client, String) {
    let h = Harness::new(Options {
        script,
        permissions: asking(&["probe"]),
        ..Options::default()
    });
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    (h, c, session)
}

#[tokio::test]
async fn a_denied_call_does_not_run_and_fails() {
    let (h, mut c, session) =
        probe_session(vec![call("call_1", "probe", &json!({"x": 1})), text("ok")]).await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "go"))
        .await;
    let (ask, _, _) = c.permission_request().await;
    c.choose(ask, "reject_once").await;
    let updates = c
        .updates_until(|u| kind(u) == "tool_call_update" && u.get("rawOutput").is_some())
        .await;
    assert_eq!(updates.last().unwrap()["status"], "failed");
    assert_eq!(c.answer(&id).await.unwrap()["stopReason"], "end_turn");
    assert_eq!(h.tool.calls().len(), 0);
    let recorded = h.permissions.recorded();
    assert!(
        matches!(recorded.last(), Some((_, ApprovalDecision::Deny { .. }))),
        "{recorded:?}"
    );
}

#[tokio::test]
async fn allow_always_becomes_a_session_rule() {
    let (h, mut c, session) =
        probe_session(vec![call("call_1", "probe", &json!({"x": 1})), text("ok")]).await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "go"))
        .await;
    let (ask, _, _) = c.permission_request().await;
    c.choose(ask, "allow_always").await;
    assert_eq!(c.answer(&id).await.unwrap()["stopReason"], "end_turn");
    assert_eq!(h.tool.calls().len(), 1);
    let recorded = h.permissions.recorded();
    assert_eq!(
        recorded.last().map(|(_, d)| d.clone()),
        Some(ApprovalDecision::AllowSession {
            rule: "probe(*)".to_owned()
        })
    );
}

#[tokio::test]
async fn reject_always_denies_the_next_call_without_asking() {
    let (h, mut c, session) = probe_session(vec![
        call("call_1", "probe", &json!({"x": 1})),
        call("call_2", "probe", &json!({"x": 2})),
        text("gave up"),
    ])
    .await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "go"))
        .await;
    let (ask, _, _) = c.permission_request().await;
    c.choose(ask, "reject_always").await;
    assert_eq!(c.answer(&id).await.unwrap()["stopReason"], "end_turn");
    let rest = c.drain(Duration::from_millis(100)).await;
    assert!(
        !rest.iter().any(|m| matches!(m, Message::Request { .. })),
        "asked again: {rest:#?}"
    );
    let failed: Vec<Value> = rest
        .iter()
        .filter_map(|m| match m {
            Message::Notification { params, .. } => Some(params.clone().unwrap()["update"].clone()),
            _ => None,
        })
        .filter(|u| u["status"] == "failed")
        .collect();
    assert!(
        failed.iter().any(|u| u["toolCallId"] == "call_2"),
        "{failed:#?}"
    );
    assert_eq!(h.tool.calls().len(), 0);
}

#[tokio::test]
async fn an_error_answer_or_dismissal_counts_as_deny() {
    let (h, mut c, session) =
        probe_session(vec![call("call_1", "probe", &json!({"x": 1})), text("ok")]).await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "go"))
        .await;
    let (ask, _, _) = c.permission_request().await;
    c.send(Message::response(
        ask,
        json!({"outcome": {"outcome": "cancelled"}}),
    ))
    .await;
    assert_eq!(c.answer(&id).await.unwrap()["stopReason"], "end_turn");
    assert_eq!(h.tool.calls().len(), 0);
}

#[tokio::test]
async fn cancel_mid_turn_answers_cancelled_and_withdraws_the_question() {
    let (h, mut c, session) = probe_session(vec![call("call_1", "probe", &json!({"x": 1}))]).await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "go"))
        .await;
    let (ask, _, _) = c.permission_request().await;
    c.notify(names::SESSION_CANCEL, json!({"sessionId": session}))
        .await;
    assert_eq!(
        c.answer(&id).await.unwrap(),
        json!({"stopReason": "cancelled"})
    );
    let rest = c.drain(Duration::from_millis(100)).await;
    assert!(
        rest.iter().any(|m| matches!(m, Message::Notification { method, params, .. }
            if method == names::CANCEL_REQUEST && params.as_ref().unwrap()["requestId"] == json!(ask))),
        "{rest:#?}"
    );
    assert_eq!(h.tool.calls().len(), 0);
    // The session goes on.
    h.provider.push(text("back"));
    let again = c
        .call(names::SESSION_PROMPT, prompt(&session, "again"))
        .await
        .unwrap();
    assert_eq!(again["stopReason"], "end_turn");
}

#[tokio::test]
async fn a_second_prompt_while_one_runs_is_refused() {
    let (_h, mut c, session) = probe_session(vec![call("call_1", "probe", &json!({}))]).await;
    let first = c
        .request(names::SESSION_PROMPT, prompt(&session, "go"))
        .await;
    let _ = c.permission_request().await;
    let second = c
        .call(names::SESSION_PROMPT, prompt(&session, "more"))
        .await
        .unwrap_err();
    assert_eq!(second.code, codes::INVALID_REQUEST);
    c.notify(names::SESSION_CANCEL, json!({"sessionId": session}))
        .await;
    assert_eq!(c.answer(&first).await.unwrap()["stopReason"], "cancelled");
}

#[tokio::test]
async fn load_replays_the_history_before_answering() {
    let h = Harness::new(Options {
        script: vec![call("call_1", "probe", &json!({"x": 1})), text("all done")],
        ..Options::default()
    });
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    c.call(names::SESSION_PROMPT, prompt(&session, "run the probe"))
        .await
        .unwrap();
    c.call(names::SESSION_CLOSE, json!({"sessionId": session}))
        .await
        .unwrap();
    drop(c);

    let mut c = h.connect();
    c.initialize().await;
    let id = c
        .request(
            names::SESSION_LOAD,
            json!({"sessionId": session, "cwd": h.cwd(), "mcpServers": []}),
        )
        .await;
    let (answer, replayed) = c.answer_with_updates(&id).await;
    let answer = answer.unwrap();
    let kinds: Vec<&str> = replayed.iter().map(kind).collect();
    assert_eq!(
        kinds,
        [
            "user_message_chunk",
            "tool_call",
            "agent_message_chunk",
            "session_info_update"
        ]
    );
    assert_eq!(replayed[0]["content"]["text"], "run the probe");
    assert_eq!(replayed[1]["toolCallId"], "call_1");
    assert_eq!(replayed[1]["status"], "completed");
    assert_eq!(replayed[1]["content"][0]["content"]["text"], "probe ran");
    assert_eq!(replayed[2]["content"]["text"], "all done");
    assert_eq!(answer["modes"]["currentModeId"], "default");
    assert!(answer.get("sessionId").is_none());
    // The loaded session takes prompts.
    h.provider.push(text("again"));
    let again = c
        .call(names::SESSION_PROMPT, prompt(&session, "more"))
        .await
        .unwrap();
    assert_eq!(again["stopReason"], "end_turn");
}

#[tokio::test]
async fn resume_opens_without_replay() {
    let h = Harness::new(Options {
        script: vec![text("first")],
        ..Options::default()
    });
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    c.call(names::SESSION_PROMPT, prompt(&session, "hello"))
        .await
        .unwrap();
    drop(c);
    let mut c = h.connect();
    c.initialize().await;
    let answer = c
        .call(
            names::SESSION_RESUME,
            json!({"sessionId": session, "cwd": h.cwd()}),
        )
        .await
        .unwrap();
    assert_eq!(answer["configOptions"][0]["id"], "mode");
    let before = c.drain(Duration::from_millis(100)).await;
    assert!(
        !before
            .iter()
            .any(|m| matches!(m, Message::Notification { params, .. }
            if kind(&params.clone().unwrap()["update"]) == "user_message_chunk")),
        "{before:#?}"
    );
}

#[tokio::test]
async fn list_shows_stored_sessions_by_folder() {
    let h = Harness::new(Options {
        script: vec![text("one"), text("two")],
        ..Options::default()
    });
    let mut c = h.connect();
    c.initialize().await;
    let (a, _) = c.new_session(&h.cwd()).await;
    c.call(names::SESSION_PROMPT, prompt(&a, "first"))
        .await
        .unwrap();
    let (b, _) = c.new_session(&h.cwd()).await;
    c.call(names::SESSION_PROMPT, prompt(&b, "second"))
        .await
        .unwrap();
    let all = c.call(names::SESSION_LIST, json!({})).await.unwrap();
    let ids: Vec<&str> = all["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sessionId"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(&a.as_str()) && ids.contains(&b.as_str()));
    let first = &all["sessions"][0];
    assert_eq!(first["cwd"], json!(h.cwd()));
    assert!(first["updatedAt"].as_str().unwrap().ends_with('Z'));
    assert!(all.get("nextCursor").is_none());
    let here = c
        .call(names::SESSION_LIST, json!({"cwd": h.cwd()}))
        .await
        .unwrap();
    assert_eq!(here["sessions"].as_array().unwrap().len(), 2);
    let elsewhere = tempfile::tempdir().unwrap();
    let none = c
        .call(names::SESSION_LIST, json!({"cwd": elsewhere.path()}))
        .await
        .unwrap();
    assert_eq!(none["sessions"], json!([]));
    let bad = c
        .call(names::SESSION_LIST, json!({"cursor": "yesterday"}))
        .await
        .unwrap_err();
    assert_eq!(bad.code, codes::INVALID_PARAMS);
}

#[tokio::test]
async fn close_ends_the_session_and_is_idempotent_for_stored_ones() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    assert_eq!(
        c.call(names::SESSION_CLOSE, json!({"sessionId": session}))
            .await
            .unwrap(),
        json!({})
    );
    let after = c
        .call(names::SESSION_PROMPT, prompt(&session, "hi"))
        .await
        .unwrap_err();
    assert_eq!(after.code, codes::RESOURCE_NOT_FOUND);
    assert_eq!(
        c.call(names::SESSION_CLOSE, json!({"sessionId": session}))
            .await
            .unwrap(),
        json!({})
    );
    let unknown = c
        .call(
            names::SESSION_CLOSE,
            json!({"sessionId": ThreadId::new_v7().to_string()}),
        )
        .await
        .unwrap_err();
    assert_eq!(unknown.code, codes::RESOURCE_NOT_FOUND);
}

#[tokio::test]
async fn close_during_a_prompt_answers_it_cancelled() {
    let (_h, mut c, session) = probe_session(vec![call("call_1", "probe", &json!({}))]).await;
    let id = c
        .request(names::SESSION_PROMPT, prompt(&session, "go"))
        .await;
    let _ = c.permission_request().await;
    c.call(names::SESSION_CLOSE, json!({"sessionId": session}))
        .await
        .unwrap();
    assert_eq!(c.answer(&id).await.unwrap()["stopReason"], "cancelled");
}

#[tokio::test]
async fn unknown_sessions_are_resource_not_found() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    c.initialize().await;
    let unknown = ThreadId::new_v7().to_string();
    for (method, params) in [
        (names::SESSION_PROMPT, prompt(&unknown, "hi")),
        (names::SESSION_PROMPT, prompt("not-an-id", "hi")),
        (
            names::SESSION_LOAD,
            json!({"sessionId": unknown, "cwd": h.cwd(), "mcpServers": []}),
        ),
        (
            names::SESSION_RESUME,
            json!({"sessionId": unknown, "cwd": h.cwd()}),
        ),
        (
            names::SESSION_SET_MODE,
            json!({"sessionId": unknown, "modeId": "plan"}),
        ),
        (
            names::SESSION_SET_CONFIG_OPTION,
            json!({"sessionId": unknown, "configId": "mode", "value": "plan"}),
        ),
    ] {
        let e = c.call(method, params).await.unwrap_err();
        assert_eq!(e.code, codes::RESOURCE_NOT_FOUND, "{method}: {e:?}");
    }
    // A cancel for nothing is a notification: no answer, nothing breaks.
    c.notify(names::SESSION_CANCEL, json!({"sessionId": unknown}))
        .await;
    assert!(c.call(names::SESSION_LIST, json!({})).await.is_ok());
}

#[tokio::test]
async fn bad_params_are_invalid_params_with_the_field() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    c.initialize().await;
    let missing = c
        .call(names::SESSION_PROMPT, json!({"prompt": []}))
        .await
        .unwrap_err();
    assert_eq!(missing.code, codes::INVALID_PARAMS);
    assert_eq!(missing.data.unwrap()["path"], "sessionId");
    let relative = c
        .call(
            names::SESSION_NEW,
            json!({"cwd": "relative/dir", "mcpServers": []}),
        )
        .await
        .unwrap_err();
    assert_eq!(relative.code, codes::INVALID_PARAMS);
    assert_eq!(relative.data.unwrap()["path"], "cwd");
    let acp = c
        .call(
            names::SESSION_NEW,
            json!({"cwd": h.cwd(), "mcpServers": [{"type": "acp", "name": "x", "serverId": "1"}]}),
        )
        .await
        .unwrap_err();
    assert_eq!(acp.code, codes::INVALID_PARAMS);
    assert_eq!(acp.data.unwrap()["path"], "mcpServers[0].type");
    let block = c
        .call(
            names::SESSION_PROMPT,
            json!({"sessionId": "x", "prompt": [{"type": "hologram"}]}),
        )
        .await
        .unwrap_err();
    assert_eq!(block.code, codes::INVALID_PARAMS);
    let (session, _) = c.new_session(&h.cwd()).await;
    for params in [
        json!({"sessionId": session, "configId": "mode", "value": "bypass"}),
        json!({"sessionId": session, "configId": "model", "value": "nope/none"}),
        json!({"sessionId": session, "configId": "colour", "value": "red"}),
        json!({"sessionId": session, "configId": "mode", "type": "boolean", "value": true}),
    ] {
        let e = c
            .call(names::SESSION_SET_CONFIG_OPTION, params.clone())
            .await
            .unwrap_err();
        assert_eq!(e.code, codes::INVALID_PARAMS, "{params}");
    }
    let unknown = c.call("session/teleport", json!({})).await.unwrap_err();
    assert_eq!(unknown.code, codes::METHOD_NOT_FOUND);
}

#[tokio::test]
async fn lines_that_are_not_json_get_a_parse_error_and_the_connection_stays() {
    let h = Harness::new(Options::default());
    let (mut w, mut lines) = h.connect_raw();
    w.write_all(b"this is not json\n").await.unwrap();
    let line = lines.next_line().await.unwrap().unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["error"]["code"], codes::PARSE_ERROR);
    assert_eq!(v["id"], Value::Null);
    w.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1}}\n")
        .await
        .unwrap();
    let line = lines.next_line().await.unwrap().unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["result"]["protocolVersion"], 1);
}

#[tokio::test]
async fn every_line_written_is_one_json_rpc_message() {
    let h = Harness::new(Options {
        script: vec![text("line one\nline two")],
        ..Options::default()
    });
    let (mut w, mut lines) = h.connect_raw();
    let cwd = serde_json::to_string(&h.cwd()).unwrap();
    let input = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":1}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"session/new\",\"params\":{{\"cwd\":{cwd},\"mcpServers\":[]}}}}\n"
    );
    w.write_all(input.as_bytes()).await.unwrap();
    let mut session = None;
    while session.is_none() {
        let line = tokio::time::timeout(support::WAIT, lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(&line).expect("JSON");
        if v["id"] == 2 {
            session = v["result"]["sessionId"].as_str().map(str::to_owned);
        }
    }
    let p = json!({"jsonrpc": "2.0", "id": 3, "method": "session/prompt",
        "params": {"sessionId": session.unwrap(), "prompt": [{"type": "text", "text": "hi"}]}});
    w.write_all(format!("{p}\n").as_bytes()).await.unwrap();
    loop {
        let line = tokio::time::timeout(support::WAIT, lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let v: Value = serde_json::from_str(&line).expect("every line is JSON");
        assert_eq!(v["jsonrpc"], "2.0", "{line}");
        if v["id"] == 3 {
            assert_eq!(v["result"]["stopReason"], "end_turn");
            break;
        }
    }
}

#[tokio::test]
async fn modes_models_and_thinking_change_through_config_options() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    let r = c
        .call(
            names::SESSION_SET_CONFIG_OPTION,
            json!({"sessionId": session, "configId": "mode", "value": "accept-edits"}),
        )
        .await
        .unwrap();
    assert_eq!(r["configOptions"][0]["currentValue"], "accept-edits");
    let updates = c.updates_until(|u| kind(u) == "current_mode_update").await;
    assert_eq!(updates.last().unwrap()["currentModeId"], "accept-edits");
    let r = c
        .call(
            names::SESSION_SET_CONFIG_OPTION,
            json!({"sessionId": session, "configId": "model", "value": "fake/other-model"}),
        )
        .await
        .unwrap();
    assert_eq!(r["configOptions"][1]["currentValue"], "fake/other-model");
    let r = c
        .call(
            names::SESSION_SET_CONFIG_OPTION,
            json!({"sessionId": session, "configId": "thought_level", "value": "high"}),
        )
        .await
        .unwrap();
    assert_eq!(r["configOptions"][2]["currentValue"], "high");
    assert_eq!(
        c.call(
            names::SESSION_SET_MODE,
            json!({"sessionId": session, "modeId": "plan"})
        )
        .await
        .unwrap(),
        json!({})
    );
    let updates = c
        .updates_until(|u| kind(u) == "current_mode_update" && u["currentModeId"] == "plan")
        .await;
    assert_ne!(updates.len(), 0);
}

#[tokio::test]
async fn rename_sets_the_title_without_a_turn() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    let r = c
        .call(
            names::SESSION_PROMPT,
            prompt(&session, "/rename Fix the parser"),
        )
        .await
        .unwrap();
    assert_eq!(r["stopReason"], "end_turn");
    let updates = c.updates_until(|u| kind(u) == "session_info_update").await;
    assert_eq!(updates.last().unwrap()["title"], "Fix the parser");
    let empty = c
        .call(names::SESSION_PROMPT, prompt(&session, "/rename"))
        .await
        .unwrap_err();
    assert_eq!(empty.code, codes::INVALID_PARAMS);
}

#[tokio::test]
async fn client_mcp_servers_reach_the_engine() {
    let h = Harness::new(Options::default());
    let mut c = h.connect();
    c.initialize().await;
    c.call(
        names::SESSION_NEW,
        json!({"cwd": h.cwd(), "mcpServers": [
            {"name": "fs", "command": "/usr/bin/fs-server", "args": ["--root", "."], "env": [{"name": "TOKEN", "value": "t"}]},
            {"type": "http", "name": "docs", "url": "http://127.0.0.1:9/mcp", "headers": []}
        ]}),
    )
    .await
    .unwrap();
    let requests = h.engines.requests.lock().unwrap().clone();
    let servers = &requests[0].mcp_servers;
    assert_eq!(servers.len(), 2);
    assert!(
        matches!(&servers[0].config, McpServerConfig::Stdio { command, args, .. }
        if command == "/usr/bin/fs-server" && args == &["--root", "."])
    );
    assert!(
        matches!(&servers[1].config, McpServerConfig::Http { url, .. } if url == "http://127.0.0.1:9/mcp")
    );
}

#[tokio::test]
async fn warnings_are_notices_only_for_clients_that_show_them() {
    let h = Harness::new(Options {
        warnings: vec!["provider x could not be built".to_owned()],
        ..Options::default()
    });
    let mut c = h.connect();
    c.initialize_with(json!({"session": {"notices": {}}})).await;
    c.new_session(&h.cwd()).await;
    let updates = c.updates_until(|u| kind(u) == "notice").await;
    assert_eq!(
        updates.last().unwrap()["title"],
        "provider x could not be built"
    );
    assert_eq!(updates.last().unwrap()["severity"], "warning");

    let mut quiet = h.connect();
    quiet.initialize().await;
    quiet.new_session(&h.cwd()).await;
    let rest = quiet.drain(Duration::from_millis(100)).await;
    assert!(
        !rest
            .iter()
            .any(|m| matches!(m, Message::Notification { params, .. }
        if kind(&params.clone().unwrap()["update"]) == "notice"))
    );
}

#[tokio::test]
async fn prompt_content_becomes_text_mentions_and_images() {
    let h = Harness::new(Options {
        script: vec![text("seen")],
        ..Options::default()
    });
    std::fs::write(h.cwd().join("notes.md"), "remember this").unwrap();
    let mut c = h.connect();
    c.initialize().await;
    let (session, _) = c.new_session(&h.cwd()).await;
    let link = format!("file://{}", h.cwd().join("notes.md").display());
    let r = c
        .call(
            names::SESSION_PROMPT,
            json!({"sessionId": session, "prompt": [
                {"type": "text", "text": "look at"},
                {"type": "resource_link", "uri": link, "name": "notes.md"},
                {"type": "resource", "resource": {"uri": "file:///x.txt", "text": "inline text"}},
                {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}
            ]}),
        )
        .await
        .unwrap();
    assert_eq!(r["stopReason"], "end_turn");
    let request = h
        .provider
        .requests()
        .into_iter()
        .last()
        .expect("a model call");
    let sent = serde_json::to_string(&request.messages).unwrap();
    assert!(sent.contains("look at"), "{sent}");
    assert!(sent.contains("inline text"), "{sent}");
    assert!(
        sent.contains("remember this"),
        "the mention attaches the file: {sent}"
    );
}
