//! Workers, `/v1/responses`, `/v1/messages`, tool-call normalisation and model fallbacks.

use std::sync::Arc;

use http::StatusCode;
use manthan_backends::BackendError;
use manthan_backends::testing::{MockBackend, MockBehaviour, MockFailure, StaticModelManager};
use manthan_config::{Secret, ToolCallFormat};
use manthan_db::UsageEndpoint;
use manthan_gateway::testing::{MODEL, TestApp};
use manthan_router::ModelDetails;
use manthan_router::testing::AdmitAll;
use serde_json::{Value, json};

use crate::common::*;

const TOKEN: &str = "worker-token-0123456789abcdef0123456789";

fn with_workers(app: &mut TestApp) {
    let mut config = (*app.state.config).clone();
    config.cluster.workers.tokens = Some(Secret::new(format!(
        "{TOKEN}, other-token-0123456789abcdef0123"
    )));
    config.cluster.workers.allowed_base_urls = vec!["http://*.gpu.test:8000/v1".to_owned()];
    app.state.config = Arc::new(config);
}

fn worker_req(uri: &str, token: Option<&str>, body: &Value) -> http::Request<axum::body::Body> {
    json_req("POST", uri, token, body)
}

fn register_body(name: &str, url: &str) -> Value {
    json!({"name": name, "engine": "vllm", "base_url": url, "models": [MODEL],
        "version": "0.11.0", "max_concurrency": 16})
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn workers_register_beat_show_up_and_can_be_removed() {
    let mut app = app();
    with_workers(&mut app);
    let ok = register_body("gpu-a", "http://pc.gpu.test:8000/v1");
    let off = send(
        &app.state,
        worker_req("/internal/workers/register", Some(TOKEN), &ok),
    )
    .await;
    assert_eq!(
        error(off).await,
        (StatusCode::FORBIDDEN, "feature_disabled".to_owned())
    );
    app.flags.set("ops.workers.registration", json!(true));

    let none = send(
        &app.state,
        worker_req("/internal/workers/register", None, &ok),
    )
    .await;
    assert_eq!(none.status(), StatusCode::UNAUTHORIZED);
    let wrong = send(
        &app.state,
        worker_req(
            "/internal/workers/register",
            Some("nope-nope-nope-nope-nope-nope-nope"),
            &ok,
        ),
    )
    .await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    for url in [
        "http://evil.test:8000/v1",
        "http://pc.gpu.test:9000/v1",
        "https://pc.gpu.test:8000/v1",
        "http://user:pw@pc.gpu.test:8000/v1",
        "not a url",
    ] {
        let bad = register_body("gpu-a", url);
        let refused = send(
            &app.state,
            worker_req("/internal/workers/register", Some(TOKEN), &bad),
        )
        .await;
        assert_eq!(
            error(refused).await,
            (StatusCode::BAD_REQUEST, "invalid_body".to_owned()),
            "{url}"
        );
    }

    let registered = send(
        &app.state,
        worker_req("/internal/workers/register", Some(TOKEN), &ok),
    )
    .await;
    assert_eq!(registered.status(), StatusCode::OK);
    let registered = json(registered).await;
    let id = registered["worker_id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("wrk_"));
    assert!(registered["heartbeat_interval_secs"].as_u64().unwrap() >= 1);

    let taken = send(
        &app.state,
        worker_req(
            "/internal/workers/register",
            Some(TOKEN),
            &register_body("gpu-b", "http://b.gpu.test:8000/v1"),
        ),
    )
    .await;
    assert_eq!(
        error(taken).await,
        (StatusCode::CONFLICT, "already_exists".to_owned())
    );

    let beat = json!({"worker_id": id, "status": "ready", "models": [MODEL, "m-sql"], "active": 3,
        "queued": 1, "kv_cache_usage": 0.4, "kv_blocks_total": 1000, "kv_blocks_free": 600,
        "loras": ["m-sql"]});
    let beaten = send(
        &app.state,
        worker_req("/internal/workers/heartbeat", Some(TOKEN), &beat),
    )
    .await;
    assert_eq!(beaten.status(), StatusCode::NO_CONTENT);
    let mut stranger = beat.clone();
    stranger["worker_id"] = json!(manthan_protocol::ids::WorkerId::new_v7().to_string());
    let other = send(
        &app.state,
        worker_req("/internal/workers/heartbeat", Some(TOKEN), &stranger),
    )
    .await;
    assert_eq!(other.status(), StatusCode::NOT_FOUND);

    let member = send(&app.state, get("/admin/workers", Some(MEMBER))).await;
    assert_eq!(member.status(), StatusCode::FORBIDDEN);
    let list = json(send(&app.state, get("/admin/workers", Some(ADMIN))).await).await;
    let worker = &list["data"][0];
    assert_eq!(worker["name"], "gpu-a");
    assert_eq!(worker["status"], "ready");
    assert_eq!(worker["routable"], true);
    assert_eq!(
        (worker["active"].clone(), worker["queued"].clone()),
        (json!(3), json!(1))
    );
    assert_eq!(worker["loras"], json!(["m-sql"]));
    assert_eq!(worker["version"], "0.11.0");

    // Silent past the timeout: shown down, not routable.
    app.clock.advance(std::time::Duration::from_secs(120));
    let list = json(send(&app.state, get("/admin/workers", Some(ADMIN))).await).await;
    assert_eq!(list["data"][0]["status"], "down");
    assert_eq!(list["data"][0]["routable"], false);

    let delete = req("DELETE", &format!("/admin/workers/{id}"))
        .header("authorization", format!("Bearer {ADMIN}"))
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        send(&app.state, delete).await.status(),
        StatusCode::NO_CONTENT
    );
    let list = json(send(&app.state, get("/admin/workers", Some(ADMIN))).await).await;
    assert_eq!(list["data"], json!([]));
    assert!(
        app.audit
            .events()
            .iter()
            .any(|e| e.action == "worker.remove")
    );
}

/// Splits an SSE body into `(event name, JSON)` pairs.
fn events(body: &str) -> Vec<(String, Value)> {
    body.split("\n\n")
        .filter_map(|frame| {
            let mut name = String::new();
            let mut data = String::new();
            for line in frame.lines() {
                if let Some(n) = line.strip_prefix("event: ") {
                    n.clone_into(&mut name);
                } else if let Some(d) = line.strip_prefix("data: ") {
                    data.push_str(d);
                }
            }
            (!data.is_empty()).then(|| (name, serde_json::from_str(&data).unwrap_or(Value::Null)))
        })
        .collect()
}

fn tokens(words: &[&str]) -> MockBehaviour {
    MockBehaviour {
        tokens: words.iter().map(|w| (*w).to_owned()).collect(),
        ..MockBehaviour::default()
    }
}

#[tokio::test]
async fn messages_round_trip_with_x_api_key_and_anthropic_errors() {
    let mut app = app();
    let spy = Spy::new(tokens(&["Hello", " from", " Manthan"]));
    with_spy(&mut app, &spy);
    let body = json!({
        "model": MODEL, "max_tokens": 100,
        "system": [{"type": "text", "text": "Be brief."}],
        "messages": [
            {"role": "user", "content": "What is the weather?"},
            {"role": "assistant", "content": [
                {"type": "text", "text": "Let me look."},
                {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {"city": "Pune"}},
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "toolu_1", "content": "31 C"},
                {"type": "text", "text": "Thanks, and tomorrow?"},
            ]},
        ],
        "tools": [{"name": "get_weather", "description": "Weather", "input_schema": {"type": "object"}}],
        "tool_choice": {"type": "auto"},
    });
    let messages = |body: &Value| {
        req("POST", "/v1/messages")
            .header("x-api-key", KEY)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap()
    };
    let off = send(&app.state, messages(&body)).await;
    assert_eq!(off.status(), StatusCode::FORBIDDEN);
    assert_eq!(off.headers()["x-manthan-error-code"], "feature_disabled");
    let off = json(off).await;
    assert_eq!(off["type"], "error");
    assert_eq!(off["error"]["type"], "permission_error");

    app.flags.set("features.anthropic_messages", json!(true));
    let answer = send(&app.state, messages(&body)).await;
    assert_eq!(answer.status(), StatusCode::OK);
    let answer = json(answer).await;
    assert_eq!(answer["type"], "message");
    assert_eq!(answer["role"], "assistant");
    assert!(answer["id"].as_str().unwrap().starts_with("msg_"));
    assert_eq!(answer["content"][0]["type"], "text");
    assert_eq!(answer["content"][0]["text"], "Hello from Manthan");
    assert_eq!(answer["stop_reason"], "end_turn");
    assert!(answer["usage"]["output_tokens"].as_u64().unwrap() > 0);

    let sent = serde_json::to_value(spy.last()).unwrap();
    let roles: Vec<&str> = sent["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "user"]);
    assert_eq!(
        sent["messages"][2]["tool_calls"][0]["function"]["name"],
        "get_weather"
    );
    assert_eq!(sent["messages"][3]["tool_call_id"], "toolu_1");
    assert_eq!(
        sent["tools"][0]["function"]["parameters"],
        json!({"type": "object"})
    );
    assert_eq!(
        app.usage.events().last().unwrap().endpoint,
        UsageEndpoint::Messages
    );

    let mut unknown = body.clone();
    unknown["model"] = json!("no-such-model");
    let missing = send(&app.state, messages(&unknown)).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    assert_eq!(missing.headers()["x-manthan-error-code"], "model_not_found");
    assert_eq!(json(missing).await["error"]["type"], "not_found_error");
    let anonymous = json_req("POST", "/v1/messages", None, &body);
    let anonymous = send(&app.state, anonymous).await;
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        json(anonymous).await["error"]["type"],
        "authentication_error"
    );

    // Streaming: the Anthropic event sequence.
    let mut streamed = body.clone();
    streamed["stream"] = json!(true);
    let response = send(&app.state, messages(&streamed)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let all = events(&text(response).await);
    let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.first(), Some(&"message_start"));
    assert_eq!(&names[names.len() - 2..], ["message_delta", "message_stop"]);
    assert!(names.contains(&"content_block_start") && names.contains(&"content_block_stop"));
    let text: String = all
        .iter()
        .filter(|(n, _)| n == "content_block_delta")
        .map(|(_, d)| d["delta"]["text"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(text, "Hello from Manthan");
    let (_, delta) = &all[all.len() - 2];
    assert_eq!(delta["delta"]["stop_reason"], "end_turn");
    assert!(delta["usage"]["output_tokens"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn messages_stream_tool_use_blocks() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour {
        tool_calls: vec![manthan_backends::testing::MockToolCall {
            name: "get_weather".to_owned(),
            arguments: r#"{"city":"Pune"}"#.to_owned(),
        }],
        ..MockBehaviour::default()
    });
    with_spy(&mut app, &spy);
    app.flags.set("features.anthropic_messages", json!(true));
    let body = json!({"model": MODEL, "max_tokens": 50, "stream": true,
        "messages": [{"role": "user", "content": "weather?"}],
        "tools": [{"name": "get_weather", "input_schema": {"type": "object"}}]});
    let response = send(
        &app.state,
        json_req("POST", "/v1/messages", Some(KEY), &body),
    )
    .await;
    let all = events(&text(response).await);
    let start = all
        .iter()
        .find(|(n, d)| n == "content_block_start" && d["content_block"]["type"] == "tool_use")
        .unwrap();
    assert_eq!(start.1["content_block"]["name"], "get_weather");
    let json_text: String = all
        .iter()
        .filter_map(|(_, d)| d["delta"]["partial_json"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(
        serde_json::from_str::<Value>(&json_text).unwrap(),
        json!({"city": "Pune"})
    );
    let delta = all.iter().find(|(n, _)| n == "message_delta").unwrap();
    assert_eq!(delta.1["delta"]["stop_reason"], "tool_use");
    let plain = json!({"model": MODEL, "max_tokens": 50,
        "messages": [{"role": "user", "content": "weather?"}],
        "tools": [{"name": "get_weather", "input_schema": {"type": "object"}}]});
    let answer = json(
        send(
            &app.state,
            json_req("POST", "/v1/messages", Some(KEY), &plain),
        )
        .await,
    )
    .await;
    let block = answer["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["type"] == "tool_use")
        .unwrap();
    assert_eq!(block["input"], json!({"city": "Pune"}));
    assert_eq!(answer["stop_reason"], "tool_use");
}

#[tokio::test]
async fn responses_store_continue_and_belong_to_their_owner() {
    let mut app = app();
    let spy = Spy::new(tokens(&["Namaste", " Pune"]));
    with_spy(&mut app, &spy);
    let body = json!({"model": MODEL, "instructions": "Be brief.", "input": "Say hello to Pune."});
    let off = send(
        &app.state,
        json_req("POST", "/v1/responses", Some(KEY), &body),
    )
    .await;
    assert_eq!(
        error(off).await,
        (StatusCode::FORBIDDEN, "feature_disabled".to_owned())
    );
    app.flags.set("features.responses_api", json!(true));

    let first = json(
        send(
            &app.state,
            json_req("POST", "/v1/responses", Some(KEY), &body),
        )
        .await,
    )
    .await;
    let id = first["id"].as_str().unwrap().to_owned();
    assert!(id.starts_with("resp_"));
    assert_eq!(first["object"], "response");
    assert_eq!(first["status"], "completed");
    assert_eq!(first["output"][0]["type"], "message");
    assert_eq!(first["output"][0]["content"][0]["type"], "output_text");
    assert_eq!(first["output"][0]["content"][0]["text"], "Namaste Pune");
    assert!(first["usage"]["output_tokens"].as_u64().unwrap() > 0);
    assert_eq!(
        app.usage.events().last().unwrap().endpoint,
        UsageEndpoint::Responses
    );

    let fetched =
        json(send(&app.state, get(&format!("/v1/responses/{id}"), Some(KEY))).await).await;
    assert_eq!(fetched, first);
    let other = send(
        &app.state,
        get(&format!("/v1/responses/{id}"), Some(MEMBER)),
    )
    .await;
    assert_eq!(other.status(), StatusCode::NOT_FOUND);

    let next = json!({"model": MODEL, "previous_response_id": id, "input": [
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "And again?"}]}]});
    let stranger = send(
        &app.state,
        json_req("POST", "/v1/responses", Some(MEMBER), &next),
    )
    .await;
    assert_eq!(
        error(stranger).await,
        (StatusCode::NOT_FOUND, "not_found".to_owned())
    );
    let second = json(
        send(
            &app.state,
            json_req("POST", "/v1/responses", Some(KEY), &next),
        )
        .await,
    )
    .await;
    assert_eq!(second["previous_response_id"], id);
    let sent = serde_json::to_value(spy.last()).unwrap();
    let texts: Vec<Value> = sent["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["content"].clone())
        .collect();
    assert_eq!(
        texts,
        [
            json!("Say hello to Pune."),
            json!("Namaste Pune"),
            json!("And again?")
        ],
        "the stored conversation comes first; instructions are not carried over"
    );

    let deleted = req("DELETE", &format!("/v1/responses/{id}"))
        .header("authorization", format!("Bearer {KEY}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let deleted = json(send(&app.state, deleted).await).await;
    assert_eq!(
        deleted,
        json!({"id": id, "object": "response", "deleted": true})
    );
    let gone = send(&app.state, get(&format!("/v1/responses/{id}"), Some(KEY))).await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);

    // Expired after `api.responses.store_ttl`.
    let kept = second["id"].as_str().unwrap();
    app.clock.advance(std::time::Duration::from_hours(31 * 24));
    let expired = send(&app.state, get(&format!("/v1/responses/{kept}"), Some(KEY))).await;
    assert_eq!(expired.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn responses_stream_events_and_function_calls() {
    let mut app = app();
    let spy = Spy::new(tokens(&["Hi", " there"]));
    with_spy(&mut app, &spy);
    app.flags.set("features.responses_api", json!(true));
    let body = json!({"model": MODEL, "input": "hello", "stream": true});
    let response = send(
        &app.state,
        json_req("POST", "/v1/responses", Some(KEY), &body),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let all = events(&text(response).await);
    let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        &names[..3],
        [
            "response.created",
            "response.in_progress",
            "response.output_item.added"
        ]
    );
    assert_eq!(names.last(), Some(&"response.completed"));
    let seq: Vec<u64> = all
        .iter()
        .map(|(_, d)| d["sequence_number"].as_u64().unwrap())
        .collect();
    assert_eq!(seq, (0..seq.len() as u64).collect::<Vec<_>>());
    let text: String = all
        .iter()
        .filter(|(n, _)| n == "response.output_text.delta")
        .map(|(_, d)| d["delta"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(text, "Hi there");
    let done = &all.last().unwrap().1["response"];
    assert_eq!(done["output"][0]["content"][0]["text"], "Hi there");
    let id = done["id"].as_str().unwrap().to_owned();
    // The streamed response is stored once the stream ends.
    let mut stored = StatusCode::NOT_FOUND;
    for _ in 0..50 {
        stored = send(&app.state, get(&format!("/v1/responses/{id}"), Some(KEY)))
            .await
            .status();
        if stored == StatusCode::OK {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(stored, StatusCode::OK);

    spy.inner.set(MockBehaviour {
        tool_calls: vec![manthan_backends::testing::MockToolCall {
            name: "lookup".to_owned(),
            arguments: r#"{"q":"x"}"#.to_owned(),
        }],
        ..MockBehaviour::default()
    });
    let tools = json!({"model": MODEL, "input": [
        {"role": "user", "content": "look it up"},
        {"type": "function_call", "call_id": "call_1", "name": "lookup", "arguments": "{}"},
        {"type": "function_call_output", "call_id": "call_1", "output": "nothing"},
    ], "tools": [{"type": "function", "name": "lookup", "parameters": {"type": "object"}}]});
    let answer = json(
        send(
            &app.state,
            json_req("POST", "/v1/responses", Some(KEY), &tools),
        )
        .await,
    )
    .await;
    let call = answer["output"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["type"] == "function_call")
        .unwrap();
    assert_eq!(call["name"], "lookup");
    assert_eq!(call["arguments"], r#"{"q":"x"}"#);
    let sent = serde_json::to_value(spy.last()).unwrap();
    assert_eq!(sent["messages"][1]["tool_calls"][0]["id"], "call_1");
    assert_eq!(sent["messages"][2]["role"], "tool");
    let web = json!({"model": MODEL, "input": "x", "tools": [{"type": "web_search"}]});
    let refused = send(
        &app.state,
        json_req("POST", "/v1/responses", Some(KEY), &web),
    )
    .await;
    assert_eq!(
        error(refused).await,
        (StatusCode::BAD_REQUEST, "unsupported_parameter".to_owned())
    );
}

#[tokio::test]
async fn tool_calls_written_as_text_become_tool_calls() {
    let mut app = app();
    let spy = Spy::new(tokens(&[
        "<tool_call>{\"name\": \"get_weather\", \"arguments\": {\"city\": \"Pune\"}}</tool_call>",
    ]));
    let router = with_spy(&mut app, &spy);
    let _ = router;
    let body = chat_body(
        json!({"tools": [{"type": "function", "function": {"name": "get_weather",
        "parameters": {"type": "object"}}}]}),
    );
    let raw = json(
        send(
            &app.state,
            json_req("POST", "/v1/chat/completions", Some(KEY), &body),
        )
        .await,
    )
    .await;
    assert!(
        raw["choices"][0]["message"]["tool_calls"].is_null(),
        "off by default: {raw}"
    );
    app.flags.set("api.tool_call_normalisation", json!(true));
    let fixed = json(
        send(
            &app.state,
            json_req("POST", "/v1/chat/completions", Some(KEY), &body),
        )
        .await,
    )
    .await;
    let call = &fixed["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(call["function"]["name"], "get_weather");
    assert_eq!(
        serde_json::from_str::<Value>(call["function"]["arguments"].as_str().unwrap()).unwrap(),
        json!({"city": "Pune"})
    );
    assert_eq!(fixed["choices"][0]["finish_reason"], "tool_calls");

    let mut streamed = body.clone();
    streamed["stream"] = json!(true);
    let all = events(
        &text(
            send(
                &app.state,
                json_req("POST", "/v1/chat/completions", Some(KEY), &streamed),
            )
            .await,
        )
        .await,
    );
    let name: String = all
        .iter()
        .filter_map(|(_, d)| {
            d["choices"][0]["delta"]["tool_calls"][0]["function"]["name"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(name, "get_weather");
}

#[tokio::test]
async fn a_failing_model_falls_back_before_streaming() {
    let mut app = app();
    let failing = MockBackend::with(
        "a",
        MockBehaviour {
            failure: Some(MockFailure {
                after_tokens: 0,
                error: BackendError::Upstream {
                    status: 503,
                    message: "down".to_owned(),
                },
            }),
            ..MockBehaviour::default()
        },
    );
    let backup = MockBackend::with("b", tokens(&["from", " b"]));
    let manager = Arc::new(StaticModelManager::new([
        Arc::new(failing) as Arc<dyn manthan_backends::Backend>,
        Arc::new(backup),
    ]));
    let details = ModelDetails {
        fallbacks: vec!["b".to_owned()],
        tool_call_format: Some(ToolCallFormat::Auto),
        ..ModelDetails::default()
    };
    let router = AdmitAll::new(manager.clone())
        .with_model("a")
        .with_model("b")
        .with_details("a", details);
    app.state.models = manager;
    app.state.router = Arc::new(router);
    let body = json!({"model": "a", "messages": [{"role": "user", "content": "hi"}]});
    let failed = send(
        &app.state,
        json_req("POST", "/v1/chat/completions", Some(KEY), &body),
    )
    .await;
    assert_eq!(failed.status(), StatusCode::BAD_GATEWAY);
    app.flags.set("routing.fallbacks.enabled", json!(true));
    let answer = json(
        send(
            &app.state,
            json_req("POST", "/v1/chat/completions", Some(KEY), &body),
        )
        .await,
    )
    .await;
    assert_eq!(answer["choices"][0]["message"]["content"], "from b");
    let mut streamed = body.clone();
    streamed["stream"] = json!(true);
    let all = events(
        &text(
            send(
                &app.state,
                json_req("POST", "/v1/chat/completions", Some(KEY), &streamed),
            )
            .await,
        )
        .await,
    );
    let text: String = all
        .iter()
        .filter_map(|(_, d)| {
            d["choices"][0]["delta"]["content"]
                .as_str()
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(text, "from b");
}

/// A thinking block an OpenAI-compatible engine left in `content` reaches the client as
/// `reasoning_content`, streamed or not; with the flag off the text stays as the engine sent it.
#[tokio::test]
async fn thinking_text_moves_to_reasoning_content() {
    let mut app = app();
    let backend = MockBackend::with("a", tokens(&["<th", "ink>plan", "</think>", "\n\nHello"]));
    let manager = Arc::new(StaticModelManager::new([
        Arc::new(backend) as Arc<dyn manthan_backends::Backend>
    ]));
    let details = ModelDetails {
        openai_compat: true,
        ..ModelDetails::default()
    };
    let router = AdmitAll::new(manager.clone())
        .with_model("a")
        .with_details("a", details);
    app.state.models = manager;
    app.state.router = Arc::new(router);
    app.flags.set("features.reasoning_content", json!(true));
    let body = json!({"model": "a", "messages": [{"role": "user", "content": "hi"}]});
    let answer = json(
        send(
            &app.state,
            json_req("POST", "/v1/chat/completions", Some(KEY), &body),
        )
        .await,
    )
    .await;
    assert_eq!(answer["choices"][0]["message"]["content"], "Hello");
    assert_eq!(answer["choices"][0]["message"]["reasoning_content"], "plan");
    let mut streamed = body.clone();
    streamed["stream"] = json!(true);
    let all = events(
        &text(
            send(
                &app.state,
                json_req("POST", "/v1/chat/completions", Some(KEY), &streamed),
            )
            .await,
        )
        .await,
    );
    let pick = |field: &str| -> String {
        all.iter()
            .filter_map(|(_, d)| d["choices"][0]["delta"][field].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(pick("content"), "Hello");
    assert_eq!(pick("reasoning_content"), "plan");
    app.flags.set("api.think_tag_split", json!(false));
    let answer = json(
        send(
            &app.state,
            json_req("POST", "/v1/chat/completions", Some(KEY), &body),
        )
        .await,
    )
    .await;
    assert_eq!(
        answer["choices"][0]["message"]["content"],
        "<think>plan</think>\n\nHello"
    );
}

/// A worker request from `ip` (a direct TCP peer).
fn worker_from(ip: &str, token: Option<&str>) -> http::Request<axum::body::Body> {
    let body = register_body("gpu-a", "http://pc.gpu.test:8000/v1");
    let mut request = worker_req("/internal/workers/register", token, &body);
    let addr = std::net::SocketAddr::new(ip.parse().unwrap(), 40000);
    request
        .extensions_mut()
        .insert(manthan_gateway::client_ip::Peer::Tcp(addr));
    request
}

#[tokio::test]
async fn worker_routes_answer_only_the_allowed_networks() {
    let mut app = app();
    with_workers(&mut app);
    app.flags.set("ops.workers.registration", json!(true));
    let mut config = (*app.state.config).clone();
    config.cluster.workers.allowed_networks = vec!["100.64.0.0/10".parse().unwrap()];
    app.state.config = Arc::new(config);

    for ip in ["203.0.113.9", "::ffff:203.0.113.9"] {
        let outside = send(&app.state, worker_from(ip, Some(TOKEN))).await;
        assert_eq!(
            error(outside).await,
            (StatusCode::NOT_FOUND, "not_found".to_owned()),
            "{ip}"
        );
    }
    // No known client IP (as behind a Unix socket without a forwarding header).
    let unknown = send(
        &app.state,
        worker_req(
            "/internal/workers/register",
            Some(TOKEN),
            &register_body("gpu-a", "http://pc.gpu.test:8000/v1"),
        ),
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    let inside = send(&app.state, worker_from("100.100.1.2", Some(TOKEN))).await;
    assert_eq!(inside.status(), StatusCode::OK);
    let text = app.state.metrics.render();
    assert!(
        text.contains(r#"manthan_worker_auth_failures_total{reason="network"} 3"#),
        "{text}"
    );
    assert!(!text.contains("203.0.113.9"), "{text}");
}

#[tokio::test]
async fn wrong_worker_tokens_are_counted_and_lock_out_only_behind_the_flag() {
    let mut app = app();
    with_workers(&mut app);
    app.flags.set("ops.workers.registration", json!(true));
    app.state.attempts = Arc::new(manthan_auth::MemoryAttemptLimiter::new(
        app.state.clock.clone(),
    ));
    let wrong = Some("nope-nope-nope-nope-nope-nope-nope");
    // Off by default: many wrong tokens, still 401 each time.
    for _ in 0..5 {
        let refused = send(&app.state, worker_from("198.51.100.4", wrong)).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
    let missing = send(&app.state, worker_from("198.51.100.4", None)).await;
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);

    app.flags.set("ops.workers.token_failures_per_ip", json!(2));
    for _ in 0..2 {
        let refused = send(&app.state, worker_from("192.0.2.50", wrong)).await;
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    }
    // Locked now, even with the right token; another address is not.
    let locked = send(&app.state, worker_from("192.0.2.50", Some(TOKEN))).await;
    assert!(locked.headers().contains_key("retry-after"));
    assert_eq!(
        error(locked).await,
        (
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_attempts".to_owned()
        )
    );
    let other = send(&app.state, worker_from("192.0.2.51", Some(TOKEN))).await;
    assert_eq!(other.status(), StatusCode::OK);

    let text = app.state.metrics.render();
    for line in [
        r#"manthan_worker_auth_failures_total{reason="invalid"} 7"#,
        r#"manthan_worker_auth_failures_total{reason="missing"} 1"#,
        r#"manthan_worker_auth_failures_total{reason="locked"} 1"#,
    ] {
        assert!(text.lines().any(|l| l == line), "{line} not in:\n{text}");
    }
}
