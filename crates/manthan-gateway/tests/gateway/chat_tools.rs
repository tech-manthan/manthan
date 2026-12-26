//! The web chat's `run_code` tool (with a fake runner) and MCP connectors (with a fake MCP
//! server on this machine): flags, the admin registry, sealing, the address guard, the
//! person's confirmation, audit rows.

// Each test walks one story from start to end.
#![allow(clippy::too_many_lines)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, StatusCode};
use manthan_auth::UserAuth;
use manthan_auth::testing::{session, user};
use manthan_backends::testing::{MockBehaviour, MockToolCall};
use manthan_db::{AuditQuery, NewUser, PageReq};
use manthan_gateway::chat::{ChatRuntime, FetchSettings};
use manthan_gateway::testing::TestApp;
use manthan_protocol::manthan::{Role, SignupSource};
use manthan_protocol::time::Clock as _;
use manthan_tools::code_runner::{OutputFile, RunOutput};
use manthan_tools::testing::FakeCodeRunner;
use serde_json::{Value, json};

use crate::common::*;

async fn person(app: &TestApp, bearer: &str, role: Role) -> UserAuth {
    let mut u = user(role);
    u.email = format!("{bearer}@example.test");
    u.email_verified = true;
    let now = app.clock.now();
    let new = NewUser {
        id: u.id,
        email: u.email.clone(),
        email_normalized: u.email.clone(),
        display_name: bearer.to_owned(),
        role,
        plan_id: u.plan.plan_id,
        signup_source: SignupSource::Admin,
        invited_by: None,
        email_verified_at: Some(now),
        created_at: now,
    };
    app.state.repos.users.create(new, None, None).await.unwrap();
    app.auth.insert(bearer, session(u.clone(), now));
    u
}

async fn call(
    app: &TestApp,
    method: &str,
    path: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call_state(&app.state, method, path, bearer, body).await
}

async fn call_state(
    state: &manthan_gateway::AppState,
    method: &str,
    path: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let b = req(method, path).header("authorization", format!("Bearer {bearer}"));
    let request = match body {
        Some(body) => b
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap(),
        None if matches!(method, "GET" | "DELETE") => b.body(axum::body::Body::empty()).unwrap(),
        None => b
            .header("content-type", "application/json")
            .body(axum::body::Body::from("{}"))
            .unwrap(),
    };
    let response = send(state, request).await;
    let status = response.status();
    let text = text(response).await;
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

fn spied(tool: &str, arguments: &str) -> TestApp {
    let mut app = TestApp::new();
    let spy = Spy::new(MockBehaviour {
        tool_calls: vec![MockToolCall {
            name: tool.into(),
            arguments: arguments.into(),
        }],
        ..MockBehaviour::default()
    });
    with_spy(&mut app, &spy);
    app.flags.set("features.web_chat_ui", json!(true));
    app
}

async fn new_chat(app: &TestApp, bearer: &str) -> String {
    let (status, body) = call(app, "POST", "/v1/conversations", bearer, Some(json!({}))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["id"].as_str().unwrap().to_owned()
}

fn tool_parts(detail: &Value) -> Vec<Value> {
    let answer = detail["messages"].as_array().unwrap().last().unwrap();
    answer["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["type"] == "tool")
        .cloned()
        .collect()
}

#[tokio::test]
async fn run_code_runs_in_the_runner_behind_its_flag_and_is_audited() {
    let mut app = spied(
        "run_code",
        r#"{"language":"python","code":"print(6*7)","files":[{"name":"in.csv","content":"1,2"}]}"#,
    );
    app.flags.set("chat.artifacts.enabled", json!(true));
    person(&app, "ann", Role::Member).await;
    let runner = Arc::new(FakeCodeRunner::default());
    runner.answer(Ok(RunOutput {
        exit_code: Some(0),
        stdout: "42\n".into(),
        files: vec![OutputFile {
            name: "result.csv".into(),
            size: 4,
            bytes: Some(b"a,b\n".to_vec()),
        }],
        duration: Duration::from_millis(300),
        ..RunOutput::default()
    }));
    app.state.chat =
        Arc::new(ChatRuntime::new(FetchSettings::default()).with_code_runner(runner.clone(), 4, 1));
    let chat = new_chat(&app, "ann").await;
    let path = format!("/v1/conversations/{chat}/messages");
    let body = json!({"content": "What is 6*7?", "tools": ["run_code"], "stream": false});

    // Off: the tool cannot be asked for and is not listed.
    let (status, error) = call(&app, "POST", &path, "ann", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error["error"]["param"], "chat.tools.run_code.enabled");
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["available_tools"], json!([]));

    app.flags.set("chat.tools.run_code.enabled", json!(true));
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["available_tools"], json!(["run_code"]));

    let (status, detail) = call(&app, "POST", &path, "ann", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let requests = runner.requests();
    assert!((1..=3).contains(&requests.len()));
    assert_eq!(requests[0].code, "print(6*7)");
    assert_eq!(requests[0].files[0].name, "in.csv");
    let parts = tool_parts(&detail);
    let run = &parts[0];
    assert_eq!(run["name"], "run_code");
    assert_eq!(run["status"], "done");
    assert_eq!(run["stdout"], "42\n");
    assert_eq!(run["exit_code"], 0);
    assert_eq!(run["files"][0]["name"], "result.csv");
    assert_eq!(run["files"][0]["data_base64"], "YSxiCg==");

    // The text file became an artifact of the answer.
    let (_, artifacts) = call(
        &app,
        "GET",
        &format!("/v1/conversations/{chat}/artifacts"),
        "ann",
        None,
    )
    .await;
    assert!(
        artifacts["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["title"] == "result.csv"),
        "{artifacts}"
    );

    // Audited without the code.
    let runs: Vec<_> = app
        .audit
        .events()
        .into_iter()
        .filter(|e| e.action == "chat.run_code")
        .collect();
    assert_eq!(runs.len(), requests.len());
    assert_eq!(runs[0].details["language"], "python");
    assert_eq!(runs[0].details["result"], "ok");
    assert!(!runs[0].details.to_string().contains("print(6*7)"));
}

#[tokio::test]
async fn a_busy_runner_says_so_and_an_unavailable_one_too() {
    let mut app = spied("run_code", r#"{"language":"js","code":"1"}"#);
    app.flags.set("chat.tools.run_code.enabled", json!(true));
    person(&app, "ann", Role::Member).await;
    let runner = Arc::new(FakeCodeRunner::default());
    runner.answer(Err(manthan_tools::code_runner::RunError::Unavailable(
        "no image".into(),
    )));
    app.state.chat =
        Arc::new(ChatRuntime::new(FetchSettings::default()).with_code_runner(runner.clone(), 1, 1));
    let chat = new_chat(&app, "ann").await;
    let path = format!("/v1/conversations/{chat}/messages");
    let body = json!({"content": "run", "tools": ["run_code"], "stream": false});
    let (status, detail) = call(&app, "POST", &path, "ann", Some(body.clone())).await;
    assert_eq!(status, StatusCode::OK);
    let part = &tool_parts(&detail)[0];
    assert_eq!(part["status"], "error");
    assert_eq!(part["summary"], "sandbox unavailable");

    // Two answers at once from two chats of the same person: the second finds the slot taken.
    runner.answer(Ok(RunOutput::default()));
    runner.delay(Duration::from_millis(400));
    let other = new_chat(&app, "ann").await;
    let state = app.state.clone();
    let first_body = body.clone();
    let first =
        tokio::spawn(
            async move { call_state(&state, "POST", &path, "ann", Some(first_body)).await },
        );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let (_, second) = call(
        &app,
        "POST",
        &format!("/v1/conversations/{other}/messages"),
        "ann",
        Some(body),
    )
    .await;
    let summaries: Vec<String> = tool_parts(&second)
        .iter()
        .map(|p| p["summary"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(summaries.iter().any(|s| s == "busy"), "{summaries:?}");
    let (status, _) = first.await.unwrap();
    assert_eq!(status, StatusCode::OK);
}

// --- MCP ---------------------------------------------------------------------------------------

/// What the fake MCP server saw.
#[derive(Default)]
struct Seen {
    authorization: Vec<String>,
    methods: Vec<String>,
    calls: Vec<Value>,
}

type Shared = Arc<Mutex<Seen>>;

async fn fake_mcp(
    State(seen): State<Shared>,
    headers: HeaderMap,
    Json(msg): Json<Value>,
) -> Response {
    let method = msg["method"].as_str().unwrap_or_default().to_owned();
    {
        let mut s = seen.lock().unwrap();
        s.authorization.push(
            headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_owned(),
        );
        s.methods.push(method.clone());
        if method == "tools/call" {
            s.calls.push(msg["params"].clone());
        }
    }
    let id = msg["id"].clone();
    match method.as_str() {
        "initialize" => (
            [("mcp-session-id", "s-1")],
            Json(json!({"jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake-docs", "version": "1"}
            }})),
        )
            .into_response(),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "tools/list" => Json(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": [
            {"name": "search", "description": "Find pages",
             "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}},
             "annotations": {"readOnlyHint": true}},
            {"name": "delete", "description": "Delete a page",
             "inputSchema": {"type": "object"}, "annotations": {"destructiveHint": true}}
        ]}}))
        .into_response(),
        "tools/call" => {
            let name = msg["params"]["name"].as_str().unwrap_or_default();
            let body = json!({"jsonrpc": "2.0", "id": id, "result": {
                "content": [{"type": "text", "text": format!("{name} done")}]
            }});
            // Answered as an event stream, like many servers do.
            (
                [("content-type", "text/event-stream")],
                format!("event: message\ndata: {body}\n\n"),
            )
                .into_response()
        }
        _ => Json(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no"}}))
            .into_response(),
    }
}

async fn start_fake_mcp() -> (String, Shared, tokio::task::JoinHandle<()>) {
    let seen: Shared = Arc::default();
    let router = axum::Router::new()
        .route("/mcp", axum::routing::post(fake_mcp))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (url, seen, task)
}

fn mcp_runtime(local_allowed: bool) -> Arc<ChatRuntime> {
    let mcp = manthan_config::McpConfig {
        allowed_networks: if local_allowed {
            vec!["127.0.0.0/8".parse().unwrap()]
        } else {
            Vec::new()
        },
        approval_timeout: Duration::from_secs(5),
        ..manthan_config::McpConfig::default()
    };
    let sealer = manthan_auth::sealer::ChaChaSealer::new(&[[7; 32]]).unwrap();
    Arc::new(
        ChatRuntime::new(FetchSettings::default())
            .with_mcp(mcp)
            .with_sealer(Arc::new(sealer)),
    )
}

#[tokio::test]
async fn admins_register_test_and_remove_connectors_with_sealed_tokens() {
    let mut app = TestApp::new();
    app.state.chat = mcp_runtime(true);
    person(&app, "root", Role::Admin).await;
    person(&app, "ann", Role::Member).await;
    let (url, seen, server) = start_fake_mcp().await;

    let body = json!({"name": "docs", "title": "Docs", "url": url, "auth": "bearer",
        "secret": "tok-123", "read_only_tools": ["search"]});
    let (status, _) = call(&app, "POST", "/admin/connectors", "ann", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "admins only");
    for bad in [
        json!({"name": "Docs!", "url": url}),
        json!({"name": "a__b", "url": url}),
        json!({"name": "docs", "url": "ftp://x"}),
        json!({"name": "docs", "url": "https://u:p@x.example/"}),
        json!({"name": "docs", "url": url, "auth": "bearer"}),
        json!({"name": "docs", "url": url, "auth": "oauth_client_credentials", "secret": "s"}),
    ] {
        let (status, e) = call(&app, "POST", "/admin/connectors", "root", Some(bad.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad} {e}");
    }
    let (status, created) = call(
        &app,
        "POST",
        "/admin/connectors",
        "root",
        Some(body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert!(created["id"].as_str().unwrap().starts_with("con_"));
    assert_eq!(created["has_secret"], true);
    assert!(!created.to_string().contains("tok-123"), "never returned");
    let stored = app.state.repos.connectors.list().await.unwrap();
    let sealed = stored[0].secret_sealed.clone().unwrap();
    assert!(!sealed.contains("tok-123"), "sealed at rest");
    let (status, _) = call(&app, "POST", "/admin/connectors", "root", Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT, "name taken");

    let id = created["id"].as_str().unwrap().to_owned();
    let (status, tested) = call(
        &app,
        "POST",
        &format!("/admin/connectors/{id}/test"),
        "root",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tested}");
    assert_eq!(tested["ok"], true, "{tested}");
    assert_eq!(tested["server_name"], "fake-docs");
    let tools = tested["connector"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["read_only_hint"], true);
    assert_eq!(tools[1]["destructive_hint"], true);
    {
        let s = seen.lock().unwrap();
        assert_eq!(
            s.methods,
            ["initialize", "notifications/initialized", "tools/list"]
        );
        assert!(s.authorization.iter().all(|a| a == "Bearer tok-123"));
    }

    // A new token is sealed again; `auth: none` drops it.
    let (status, changed) = call(
        &app,
        "PATCH",
        &format!("/admin/connectors/{id}"),
        "root",
        Some(json!({"secret": "tok-456", "enabled": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["enabled"], true);
    let now_sealed = app.state.repos.connectors.list().await.unwrap()[0]
        .secret_sealed
        .clone()
        .unwrap();
    assert_ne!(now_sealed, sealed);
    let (_, changed) = call(
        &app,
        "PATCH",
        &format!("/admin/connectors/{id}"),
        "root",
        Some(json!({"auth": "none"})),
    )
    .await;
    assert_eq!(changed["has_secret"], false);

    let actions: Vec<String> = app
        .state
        .repos
        .audit
        .list(
            AuditQuery {
                action_prefix: Some("connector.".into()),
                ..AuditQuery::default()
            },
            PageReq {
                limit: 50,
                after: None,
            },
        )
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|a| {
            assert!(
                !a.details.to_string().contains("tok-"),
                "no secret in audit rows"
            );
            a.action
        })
        .collect();
    assert!(
        actions.contains(&"connector.create".to_owned()),
        "{actions:?}"
    );
    assert!(
        actions.contains(&"connector.update".to_owned()),
        "{actions:?}"
    );
    assert!(app.audit.actions().contains(&"connector.test"));

    let (status, _) = call(
        &app,
        "DELETE",
        &format!("/admin/connectors/{id}"),
        "root",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(
        &app,
        "GET",
        &format!("/admin/connectors/{id}"),
        "root",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    server.abort();
}

#[tokio::test]
async fn connector_urls_on_this_machine_are_refused_without_the_allow_list() {
    let mut app = TestApp::new();
    app.state.chat = mcp_runtime(false);
    person(&app, "root", Role::Admin).await;
    let (url, seen, server) = start_fake_mcp().await;
    let (_, created) = call(
        &app,
        "POST",
        "/admin/connectors",
        "root",
        Some(json!({"name": "local", "url": url})),
    )
    .await;
    let id = created["id"].as_str().unwrap();
    let (status, tested) = call(
        &app,
        "POST",
        &format!("/admin/connectors/{id}/test"),
        "root",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tested["ok"], false);
    assert!(
        tested["error"]
            .as_str()
            .unwrap()
            .contains("private or local"),
        "{tested}"
    );
    assert!(seen.lock().unwrap().methods.is_empty(), "nothing was sent");
    server.abort();
}

/// Registers, tests and enables the fake server as `docs` for everyone.
async fn docs_connector(app: &TestApp, url: &str) -> String {
    let (_, created) = call(
        app,
        "POST",
        "/admin/connectors",
        "root",
        Some(
            json!({"name": "docs", "title": "Docs", "url": url, "enabled": true,
            "read_only_tools": ["search"], "log_arguments": true}),
        ),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_owned();
    let (_, tested) = call(
        app,
        "POST",
        &format!("/admin/connectors/{id}/test"),
        "root",
        None,
    )
    .await;
    assert_eq!(tested["ok"], true, "{tested}");
    id
}

#[tokio::test]
async fn read_only_connector_tools_run_and_are_audited() {
    let mut app = spied("docs__search", r#"{"q":"otters"}"#);
    app.state.chat = mcp_runtime(true);
    person(&app, "root", Role::Admin).await;
    person(&app, "ann", Role::Member).await;
    let (url, seen, server) = start_fake_mcp().await;
    docs_connector(&app, &url).await;
    let chat = new_chat(&app, "ann").await;
    let path = format!("/v1/conversations/{chat}/messages");
    let body = json!({"content": "find otters", "tools": ["mcp:docs"], "stream": false});

    let (status, error) = call(&app, "POST", &path, "ann", Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error["error"]["param"], "chat.tools.mcp.enabled");
    app.flags.set("chat.tools.mcp.enabled", json!(true));
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["available_tools"], json!(["mcp:docs"]));
    assert_eq!(settings["connectors"][0]["title"], "Docs");
    assert_eq!(settings["connectors"][0]["tools"], 2);

    let (status, detail) = call(&app, "POST", &path, "ann", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    let parts = tool_parts(&detail);
    assert_eq!(parts[0]["name"], "docs__search");
    assert_eq!(parts[0]["status"], "done");
    assert_eq!(parts[0]["connector_title"], "Docs");
    let calls = seen.lock().unwrap().calls.clone();
    assert_ne!(calls.len(), 0);
    assert_eq!(
        calls[0],
        json!({"name": "search", "arguments": {"q": "otters"}})
    );
    let audited: Vec<_> = app
        .audit
        .events()
        .into_iter()
        .filter(|e| e.action == "chat.mcp.call")
        .collect();
    assert_eq!(audited.len(), calls.len());
    assert_eq!(audited[0].details["result"], "ok");
    assert_eq!(
        audited[0].details["arguments"],
        json!({"q": "otters"}),
        "small and logging on"
    );

    // A plan the connector does not allow sees nothing.
    let id = app.state.repos.connectors.list().await.unwrap()[0].id;
    let id = manthan_protocol::ids::ConnectorId::from_uuid(id).to_string();
    call(
        &app,
        "PATCH",
        &format!("/admin/connectors/{id}"),
        "root",
        Some(json!({"allowed_plans": ["team"]})),
    )
    .await;
    let (_, settings) = call(&app, "GET", "/v1/me/chat-settings", "ann", None).await;
    assert_eq!(settings["available_tools"], json!([]));
    server.abort();
}

#[tokio::test]
async fn other_connector_tools_wait_for_the_person() {
    let mut app = spied("docs__delete", r#"{"page":"home"}"#);
    app.state.chat = mcp_runtime(true);
    app.flags.set("chat.tools.mcp.enabled", json!(true));
    person(&app, "root", Role::Admin).await;
    person(&app, "ann", Role::Member).await;
    person(&app, "bob", Role::Member).await;
    let (url, seen, server) = start_fake_mcp().await;
    docs_connector(&app, &url).await;
    let chat = new_chat(&app, "ann").await;
    let path = format!("/v1/conversations/{chat}/messages");
    let approve = format!("/v1/conversations/{chat}/tool-calls/call_mock0/approval");
    let body = json!({"content": "delete home", "tools": ["mcp:docs"], "stream": false});

    // Nothing waits yet.
    let (status, r) = call(
        &app,
        "POST",
        &approve,
        "ann",
        Some(json!({"decision": "allow"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(r["accepted"], false);

    let state = app.state.clone();
    let answer =
        tokio::spawn(async move { call_state(&state, "POST", &path, "ann", Some(body)).await });
    // The first call is allowed, the later ones denied.
    let mut answered = 0;
    for _ in 0..200 {
        if answer.is_finished() {
            break;
        }
        // Someone else cannot answer for ann.
        let (status, _) = call(
            &app,
            "POST",
            &approve,
            "bob",
            Some(json!({"decision": "allow"})),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let decision = if answered == 0 { "allow" } else { "deny" };
        let (_, r) = call(
            &app,
            "POST",
            &approve,
            "ann",
            Some(json!({"decision": decision})),
        )
        .await;
        if r["accepted"] == true {
            answered += 1;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, detail) = answer.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert!(answered >= 1);
    let parts = tool_parts(&detail);
    assert_eq!(parts[0]["status"], "done", "{parts:?}");
    assert!(
        parts[1..].iter().all(|p| p["status"] == "denied"),
        "{parts:?}"
    );
    assert_eq!(
        seen.lock().unwrap().calls.len(),
        1,
        "only the allowed call ran"
    );
    let results: Vec<String> = app
        .audit
        .events()
        .into_iter()
        .filter(|e| e.action == "chat.mcp.call")
        .map(|e| e.details["result"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(results[0], "ok");
    assert!(results[1..].iter().all(|r| r == "denied"), "{results:?}");
    server.abort();
}
