//! Adapters against recorded wire formats served by a local mock server: stream normalisation,
//! request shapes, error mapping, retries with backoff and `Retry-After`, token refresh,
//! capabilities and token counting.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use manthan_agent_protocol::{ToolCallId, Usage};
use manthan_providers::{
    CachePoint, ContentBlock, Credentials, Message, ProviderError, ProviderEvent, ReasoningEffort,
    Role, Secret, StopReason, TokenSource, build,
};
use pretty_assertions::assert_eq;
use serde_json::{Value, json};
use support::{MockServer, Reply, collect, config, fixture, key, protocol_fixture, request};

fn ok(results: Vec<Result<ProviderEvent, ProviderError>>) -> Vec<ProviderEvent> {
    results
        .into_iter()
        .map(|r| r.unwrap_or_else(|e| panic!("unexpected error {e:?}")))
        .collect()
}

fn text(t: &str) -> ProviderEvent {
    ProviderEvent::TextDelta { text: t.into() }
}

fn stop(reason: StopReason) -> ProviderEvent {
    ProviderEvent::Stop { reason }
}

fn usage(input: u64, output: u64, read: u64, write: u64) -> ProviderEvent {
    ProviderEvent::Usage {
        usage: Usage {
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: read,
            cache_write_tokens: write,
        },
    }
}

/// The tool-call JSON per index, assembled from the deltas, checking start/end order.
fn assembled(events: &[ProviderEvent]) -> Vec<(String, String, Value)> {
    let mut calls: Vec<(String, String, String, bool)> = Vec::new();
    for event in events {
        match event {
            ProviderEvent::ToolCallStart { index, id, name } => {
                assert_eq!(*index as usize, calls.len(), "tool indexes are 0, 1, ...");
                calls.push((id.0.clone(), name.clone(), String::new(), false));
            }
            ProviderEvent::ToolCallDelta { index, json } => {
                let call = &mut calls[*index as usize];
                assert!(!call.3, "delta after end");
                call.2.push_str(json);
            }
            ProviderEvent::ToolCallEnd { index } => calls[*index as usize].3 = true,
            _ => {}
        }
    }
    calls
        .into_iter()
        .map(|(id, name, json, ended)| {
            assert!(ended, "tool call {id} never ended");
            (id, name, serde_json::from_str(&json).expect("valid JSON"))
        })
        .collect()
}

// ---- OpenAI format ---------------------------------------------------------------------------

#[tokio::test]
async fn openai_text_stream_and_request_shape() {
    let server = MockServer::start(vec![Reply::sse(&protocol_fixture(
        "openai/chat_stream.sse",
    ))])
    .await;
    let provider = build(
        "openai",
        &config("openai", &server, json!({})),
        &key("sk-test"),
    )
    .unwrap();
    let events = ok(collect(provider.as_ref(), request("gpt-x")).await.unwrap());
    assert_eq!(events, vec![text("Hello"), stop(StopReason::EndTurn)]);

    let sent = &server.requests()[0];
    assert_eq!(
        (sent.method.as_str(), sent.path.as_str()),
        ("POST", "/v1/chat/completions")
    );
    assert_eq!(sent.headers["authorization"], "Bearer sk-test");
    assert_eq!(
        sent.body,
        json!({
            "model": "gpt-x",
            "messages": [
                {"role": "system", "content": "You are terse."},
                {"role": "user", "content": "What is the weather in Pune?"},
            ],
            "max_completion_tokens": 256,
            "stream": true,
            "stream_options": {"include_usage": true},
            "tools": [{"type": "function", "function": {
                "name": "get_weather",
                "description": "Weather for a city.",
                "parameters": {"type": "object", "properties": {"city": {"type": "string"}}},
            }}],
            "tool_choice": "auto",
        })
    );
}

#[tokio::test]
async fn streamed_tool_call_arguments_are_assembled_whatever_the_split() {
    let body = protocol_fixture("constructed/chat_stream_tool_calls.sse");
    for size in [usize::MAX, 1, 7, 64] {
        let reply = if size == usize::MAX {
            Reply::sse(&body)
        } else {
            Reply::sse_in_pieces(&body, size)
        };
        let server = MockServer::start(vec![reply]).await;
        let provider = build(
            "manthan",
            &config("manthan-server", &server, json!({})),
            &key("mk"),
        )
        .unwrap();
        let events = ok(collect(provider.as_ref(), request("main-chat"))
            .await
            .unwrap());
        assert_eq!(
            assembled(&events),
            vec![(
                "call_DdmO9pD3xa9XTPNJ32zg2hcA".into(),
                "get_weather".into(),
                json!({"city": "Pune"})
            )],
            "split {size}"
        );
        assert_eq!(
            events[events.len() - 2..],
            [usage(81, 15, 0, 0), stop(StopReason::ToolUse)],
            "split {size}"
        );
        // Manthan Server takes `max_tokens`.
        assert_eq!(server.requests()[0].body["max_tokens"], 256);
    }
}

#[tokio::test]
async fn llama_server_style_stream_normalises() {
    let server = MockServer::start(vec![Reply::sse(&fixture(
        "openai/llama_server_reasoning_tools.sse",
    ))])
    .await;
    let provider = build(
        "local",
        &config("openai-compatible", &server, json!({})),
        &Credentials::None,
    )
    .unwrap();
    let mut events = ok(collect(provider.as_ref(), request("tiny")).await.unwrap());
    // The second call has no id: one is made up (checked in `made_up_tool_call_ids_...`).
    let ProviderEvent::ToolCallStart { id, .. } = &mut events[4] else {
        panic!("{events:?}")
    };
    assert!(id.0.starts_with("call_"), "{id:?}");
    id.0 = "call_1".into();
    assert_eq!(
        events,
        vec![
            ProviderEvent::ReasoningDelta {
                text: "The user wants two files.".into()
            },
            ProviderEvent::ToolCallStart {
                index: 0,
                id: ToolCallId("8mDxGh3kq0".into()),
                name: "read".into()
            },
            ProviderEvent::ToolCallDelta {
                index: 0,
                json: "{\"path\":\"a.txt\"}".into()
            },
            ProviderEvent::ToolCallEnd { index: 0 },
            ProviderEvent::ToolCallStart {
                index: 1,
                id: ToolCallId("call_1".into()),
                name: "read".into()
            },
            // The piece that came before the name is sent with the first one after it.
            ProviderEvent::ToolCallDelta {
                index: 1,
                json: "{\"path\":\"b.txt\"}".into()
            },
            ProviderEvent::ToolCallEnd { index: 1 },
            usage(20, 30, 100, 0),
            stop(StopReason::ToolUse),
        ]
    );
    assert!(!server.requests()[0].headers.contains_key("authorization"));
}

/// A made-up id must not repeat in later responses: the agent keys tool results by call id, and
/// the history of a thread holds every turn's calls.
#[tokio::test]
async fn made_up_tool_call_ids_are_unique_across_responses() {
    let body = fixture("openai/llama_server_reasoning_tools.sse");
    let server = MockServer::start(vec![Reply::sse(&body), Reply::sse(&body)]).await;
    let provider = build(
        "local",
        &config("openai-compatible", &server, json!({})),
        &Credentials::None,
    )
    .unwrap();
    let mut ids = Vec::new();
    for _ in 0..2 {
        let events = ok(collect(provider.as_ref(), request("tiny")).await.unwrap());
        let calls = assembled(&events);
        assert_eq!(calls[0].0, "8mDxGh3kq0", "a server id is kept");
        ids.push(calls[1].0.clone());
    }
    assert!(ids.iter().all(|id| id.starts_with("call_")), "{ids:?}");
    assert_ne!(ids[0], ids[1]);
}

/// Some OpenAI-compatible servers (Ollama's compatibility layer, for one) number the tool calls
/// of each chunk from 0, so parallel calls all arrive as `index: 0`, each with its own id.
#[tokio::test]
async fn parallel_calls_sharing_index_zero_stay_separate() {
    let chunk = |delta: &Value, finish: Value| {
        let chunk = json!({
            "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
        });
        format!("data: {chunk}\n\n")
    };
    let call = |id: &str, path: &str| {
        json!({"tool_calls": [{"index": 0, "id": id, "type": "function",
            "function": {"name": "read", "arguments": format!("{{\"path\":\"{path}\"}}")}}]})
    };
    let body = [
        chunk(&json!({"role": "assistant", "content": ""}), Value::Null),
        chunk(&call("call_a", "a.txt"), Value::Null),
        chunk(&call("call_b", "b.txt"), Value::Null),
        chunk(&json!({}), json!("tool_calls")),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let server = MockServer::start(vec![Reply::sse(&body)]).await;
    let provider = build(
        "local",
        &config("openai-compatible", &server, json!({})),
        &Credentials::None,
    )
    .unwrap();
    let events = ok(collect(provider.as_ref(), request("m")).await.unwrap());
    assert_eq!(
        assembled(&events),
        vec![
            ("call_a".into(), "read".into(), json!({"path": "a.txt"})),
            ("call_b".into(), "read".into(), json!({"path": "b.txt"})),
        ]
    );
    assert_eq!(events.last(), Some(&stop(StopReason::ToolUse)));
}

#[tokio::test]
async fn mid_stream_error_frame_ends_the_stream() {
    let server = MockServer::start(vec![Reply::sse(&protocol_fixture(
        "constructed/chat_stream_error.sse",
    ))])
    .await;
    let provider = build(
        "m",
        &config("manthan-server", &server, json!({})),
        &key("k"),
    )
    .unwrap();
    let results = collect(provider.as_ref(), request("main-chat"))
        .await
        .unwrap();
    assert_eq!(
        results,
        vec![Err(ProviderError::Unavailable(
            "The request waited too long in the queue. (queue_timeout)".into()
        ))]
    );
}

#[tokio::test]
async fn a_stream_cut_before_finish_is_a_broken_stream() {
    let body = protocol_fixture("openai/chat_stream.sse");
    let cut = &body[..body.find("finish_reason\":\"stop").unwrap() - 200];
    let server = MockServer::start(vec![Reply::Chunks {
        status: 200,
        pieces: vec![(Duration::ZERO, cut.to_owned())],
        cut: true,
    }])
    .await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let results = collect(provider.as_ref(), request("gpt-x")).await.unwrap();
    let last = results.last().unwrap();
    // A connection closed early may work when tried again (the agent retries it); it is not
    // a stream that could not be read.
    assert!(
        matches!(last, Err(ProviderError::Unavailable(_))),
        "{results:?}"
    );
    assert_eq!(results.iter().filter(|r| r.is_err()).count(), 1);
}

/// A chunk that is not JSON is a protocol error that quotes what came, so the person can see
/// what the server sent (it said only "bad chunk: expected value").
#[tokio::test]
async fn an_unreadable_chunk_is_a_protocol_error_that_quotes_it() {
    let server = MockServer::start(vec![Reply::Chunks {
        status: 200,
        pieces: vec![(Duration::ZERO, "data: <html>oops</html>\n\n".to_owned())],
        cut: true,
    }])
    .await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let results = collect(provider.as_ref(), request("gpt-x")).await.unwrap();
    let Some(Err(ProviderError::Protocol(message))) = results.last() else {
        panic!("{results:?}")
    };
    assert!(
        message.starts_with("the server sent a stream event that could not be read (")
            && message.ends_with("\"<html>oops</html>\""),
        "{message}"
    );
    assert_eq!(results.iter().filter(|r| r.is_err()).count(), 1);
}

fn multi_turn() -> manthan_providers::ChatRequest {
    let mut req = request("m");
    req.messages.push(Message {
        role: Role::Assistant,
        content: vec![
            ContentBlock::Reasoning {
                text: "Need the weather.".into(),
                signature: Some("sig-1".into()),
            },
            ContentBlock::Reasoning {
                text: "unsigned".into(),
                signature: None,
            },
            ContentBlock::Text {
                text: "Checking.".into(),
            },
            ContentBlock::ToolUse {
                id: ToolCallId("call_1".into()),
                name: "get_weather".into(),
                input: json!({"city": "Pune"}),
            },
        ],
    });
    req.messages.push(Message {
        role: Role::User,
        content: vec![
            ContentBlock::ToolResult {
                id: ToolCallId("call_1".into()),
                content: "city not found".into(),
                is_error: true,
            },
            ContentBlock::Text {
                text: String::new(),
            },
            ContentBlock::Text {
                text: "Try Mumbai.".into(),
            },
        ],
    });
    req.temperature = Some(0.2);
    req
}

#[tokio::test]
async fn openai_format_maps_history() {
    for (kind, reasoning) in [("openai-compatible", true), ("openai", false)] {
        let server = MockServer::start(vec![Reply::sse(&protocol_fixture(
            "openai/chat_stream.sse",
        ))])
        .await;
        let provider = build("p", &config(kind, &server, json!({})), &key("k")).unwrap();
        ok(collect(provider.as_ref(), multi_turn()).await.unwrap());
        let body = &server.requests()[0].body;
        let mut assistant = json!({
            "role": "assistant",
            "content": "Checking.",
            "tool_calls": [{"id": "call_1", "type": "function",
                "function": {"name": "get_weather", "arguments": "{\"city\":\"Pune\"}"}}],
        });
        if reasoning {
            assistant["reasoning_content"] = json!("Need the weather.unsigned");
        }
        assert_eq!(
            body["messages"],
            json!([
                {"role": "system", "content": "You are terse."},
                {"role": "user", "content": "What is the weather in Pune?"},
                assistant,
                {"role": "tool", "tool_call_id": "call_1", "content": "Error: city not found"},
                {"role": "user", "content": "Try Mumbai."},
            ]),
            "{kind}"
        );
        assert!((body["temperature"].as_f64().unwrap() - 0.2).abs() < 1e-6);
    }
}

// ---- Retries and errors ----------------------------------------------------------------------

#[tokio::test]
async fn retries_429_respecting_retry_after_then_succeeds() {
    let server = MockServer::start(vec![
        Reply::status_with(429, &[("retry-after", "0")], r#"{"error":{"message":"slow down","type":"rate_limit_error","code":"rate_limit_exceeded","param":null}}"#),
        Reply::status_with(503, &[], "{}"),
        Reply::sse(&protocol_fixture("openai/chat_stream.sse")),
    ])
    .await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let events = ok(collect(provider.as_ref(), request("gpt-x")).await.unwrap());
    assert_eq!(events.last(), Some(&stop(StopReason::EndTurn)));
    assert_eq!(server.requests().len(), 3);
}

#[tokio::test]
async fn retry_after_is_waited_for() {
    let server = MockServer::start(vec![
        Reply::status_with(429, &[("retry-after-ms", "300")], "{}"),
        Reply::sse(&protocol_fixture("openai/chat_stream.sse")),
    ])
    .await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let started = Instant::now();
    ok(collect(provider.as_ref(), request("gpt-x")).await.unwrap());
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn gives_up_after_max_retries() {
    let server = MockServer::start(vec![
        Reply::status_with(502, &[], "bad gateway"),
        Reply::status_with(500, &[], "{}"),
        Reply::status_with(503, &[], r#"{"error":{"message":"Model is loading","type":"service_unavailable_error","code":"model_unavailable","param":null}}"#),
    ])
    .await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let err = collect(provider.as_ref(), request("gpt-x"))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ProviderError::Unavailable("HTTP 503: Model is loading (model_unavailable)".into())
    );
    assert_eq!(server.requests().len(), 3, "1 try + max_retries 2");
}

#[tokio::test]
async fn a_long_retry_after_fails_at_once_with_the_wait() {
    let server = MockServer::start(vec![Reply::status_with(
        429,
        &[("retry-after", "3600")],
        "{}",
    )])
    .await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let err = collect(provider.as_ref(), request("gpt-x"))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ProviderError::RateLimited {
            retry_after: Some(Duration::from_secs(3600))
        }
    );
    assert_eq!(server.requests().len(), 1);
}

/// An error body over the read cap still yields its message, so it classifies.
#[tokio::test]
async fn a_huge_error_body_still_classifies() {
    let body = format!(
        r#"{{"error":{{"message":"prompt is too long: 9000 tokens > 4096","type":"invalid_request_error"}},"pad":"{}"}}"#,
        "x".repeat(100 * 1024)
    );
    let server = MockServer::start(vec![Reply::json(400, &body)]).await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let err = collect(provider.as_ref(), request("m")).await.unwrap_err();
    assert!(matches!(err, ProviderError::ContextLength(_)), "{err:?}");
    assert!(err.to_string().chars().count() < 1000, "the message is cut");
}

/// Some servers echo the credential they rejected; it must not reach the error (which is logged
/// and shown to the user).
#[tokio::test]
async fn an_echoed_key_is_redacted_from_errors() {
    let secret = "sk-live-0123456789abcdef"; // gitleaks:allow (fake key, test fixture)
    let body = format!(
        r#"{{"error":{{"message":"Invalid API key: {secret}","type":"authentication_error"}}}}"#
    );
    for kind in ["openai", "anthropic"] {
        let server = MockServer::start(vec![Reply::json(401, &body)]).await;
        let provider = build(kind, &config(kind, &server, json!({})), &key(secret)).unwrap();
        let err = collect(provider.as_ref(), request("m")).await.unwrap_err();
        assert_eq!(
            err,
            ProviderError::Auth("Invalid API key: ***".into()),
            "{kind}"
        );
        assert!(!format!("{err:?} {err}").contains(secret));
    }
}

#[tokio::test]
async fn errors_that_retrying_cannot_fix_are_not_retried() {
    let cases = [
        (
            Reply::json(
                400,
                r#"{"error":{"message":"bad","type":"invalid_request_error","code":"invalid_body","param":null}}"#,
            ),
            ProviderError::InvalidRequest("HTTP 400: bad (invalid_body)".into()),
        ),
        (
            Reply::json(
                401,
                r#"{"error":{"message":"Incorrect API key provided","type":"invalid_request_error","code":"invalid_api_key","param":null}}"#,
            ),
            ProviderError::Auth("Incorrect API key provided (invalid_api_key)".into()),
        ),
        (
            Reply::status_with(500, &[("x-should-retry", "false")], "{}"),
            ProviderError::Unavailable("HTTP 500: no details".into()),
        ),
        (
            Reply::json(
                429,
                r#"{"error":{"message":"Daily token quota used up","type":"rate_limit_error","code":"tokens_per_day_exceeded","param":null}}"#,
            ),
            ProviderError::RateLimited { retry_after: None },
        ),
        (
            Reply::json(
                404,
                r#"{"error":{"message":"The model `nope` does not exist","type":"not_found_error","code":"model_not_found","param":"model"}}"#,
            ),
            ProviderError::UnknownModel("nope".into()),
        ),
    ];
    for (reply, expected) in cases {
        let server = MockServer::start(vec![reply]).await;
        let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
        let err = collect(provider.as_ref(), request("nope"))
            .await
            .unwrap_err();
        assert_eq!(err, expected);
        assert_eq!(
            server.requests().len(),
            1,
            "{expected:?} must not be retried"
        );
    }
}

#[tokio::test]
async fn first_byte_timeout_and_refused_connections_are_unavailable() {
    let server = MockServer::start(vec![Reply::Hang]).await;
    let cfg = config(
        "openai",
        &server,
        json!({"first_byte_timeout": 1, "max_retries": 0}),
    );
    let provider = build("o", &cfg, &key("k")).unwrap();
    let started = Instant::now();
    let err = collect(provider.as_ref(), request("m")).await.unwrap_err();
    assert!(matches!(err, ProviderError::Unavailable(_)), "{err:?}");
    assert!(started.elapsed() < Duration::from_secs(5));

    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let mut cfg = config("openai", &server, json!({}));
    cfg.base_url = format!("http://127.0.0.1:{port}/v1").parse().unwrap();
    let provider = build("o", &cfg, &key("k")).unwrap();
    let err = collect(provider.as_ref(), request("m")).await.unwrap_err();
    assert!(matches!(err, ProviderError::Unavailable(_)), "{err:?}");
}

struct Refreshing {
    refreshes: AtomicU32,
}

#[async_trait]
impl TokenSource for Refreshing {
    async fn token(&self) -> Result<Secret, ProviderError> {
        Ok(Secret::new("old-token"))
    }

    async fn refresh(&self) -> Result<Secret, ProviderError> {
        self.refreshes.fetch_add(1, Ordering::SeqCst);
        Ok(Secret::new("new-token"))
    }
}

#[tokio::test]
async fn a_401_refreshes_the_login_token_once() {
    let server = MockServer::start(vec![
        Reply::json(401, r#"{"error":{"message":"expired","type":"authentication_error","code":"access_token_expired","param":null}}"#),
        Reply::sse(&protocol_fixture("openai/chat_stream.sse")),
        Reply::json(401, r#"{"error":{"message":"expired","type":"authentication_error","code":"access_token_expired","param":null}}"#),
        Reply::json(401, r#"{"error":{"message":"expired","type":"authentication_error","code":"access_token_expired","param":null}}"#),
    ])
    .await;
    let source = Arc::new(Refreshing {
        refreshes: AtomicU32::new(0),
    });
    let creds = Credentials::Token(source.clone());
    let provider = build("m", &config("manthan-server", &server, json!({})), &creds).unwrap();
    ok(collect(provider.as_ref(), request("main-chat"))
        .await
        .unwrap());
    let sent = server.requests();
    assert_eq!(sent[0].headers["authorization"], "Bearer old-token");
    assert_eq!(sent[1].headers["authorization"], "Bearer new-token");
    assert_eq!(source.refreshes.load(Ordering::SeqCst), 1);

    // A second 401 after the refresh is final.
    let err = collect(provider.as_ref(), request("main-chat"))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ProviderError::Auth("expired (access_token_expired)".into())
    );
    assert_eq!(source.refreshes.load(Ordering::SeqCst), 2);
}

// ---- Manthan Server --------------------------------------------------------------------------

/// A model with the `reasoning` capability can reason, so the agent sends `reasoning_effort`.
#[tokio::test]
async fn manthan_reasoning_capability_reports_reasoning() {
    let models = r#"{"object": "list", "data": [
        {"id": "thinker", "object": "model", "created": 1797638400, "owned_by": "manthan",
         "manthan": {"capabilities": ["chat", "tools", "reasoning"], "max_context": 8192, "state": "ready"}},
        {"id": "plain", "object": "model", "created": 1797638400, "owned_by": "manthan",
         "manthan": {"capabilities": ["chat"], "max_context": 8192, "state": "ready"}}
    ]}"#;
    let server = MockServer::start(vec![
        Reply::json(200, models),
        Reply::json(200, r#"{"plan": {"max_output_tokens": 2048}}"#),
        Reply::json(200, models),
    ])
    .await;
    let cfg = config("manthan-server", &server, json!({}));
    let provider = build("manthan", &cfg, &key("k")).unwrap();
    assert!(provider.capabilities("thinker").await.unwrap().reasoning);
    assert!(!provider.capabilities("plain").await.unwrap().reasoning);
}

#[tokio::test]
async fn manthan_capabilities_come_from_models_and_the_plan() {
    let models = protocol_fixture("manthan/models_with_alias.json");
    let server = MockServer::start(vec![
        Reply::json(200, &models),
        Reply::json(200, r#"{"plan": {"max_output_tokens": 2048}}"#),
        Reply::json(200, &models),
    ])
    .await;
    let cfg = config(
        "manthan-server",
        &server,
        json!({"models": {"main-chat": {"context_window": 32768}}}),
    );
    let provider = build("manthan", &cfg, &key("k")).unwrap();
    let caps = provider.capabilities("manthan-fast").await.unwrap();
    assert_eq!(
        (
            caps.context_window,
            caps.max_output_tokens,
            caps.tool_calling,
            caps.vision
        ),
        (8192, 2048, false, false)
    );
    // Cached: no more requests.
    provider.capabilities("manthan-fast").await.unwrap();
    assert_eq!(server.requests().len(), 2);
    assert_eq!(server.requests()[1].path, "/v1/me");

    let list = provider.list_models().await.unwrap();
    let ids: Vec<_> = list.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["main-chat", "manthan-fast"]);
    assert_eq!(list[0].capabilities.as_ref().unwrap().context_window, 32768);

    // Tools on a model without tool calling are refused before any request.
    let before = server.requests().len();
    let err = provider
        .stream_chat(request("manthan-fast"))
        .await
        .err()
        .unwrap();
    assert!(matches!(err, ProviderError::Unsupported(_)), "{err:?}");
    assert_eq!(server.requests().len(), before);
}

#[tokio::test]
async fn manthan_unknown_model_and_missing_context_window() {
    let models = protocol_fixture("manthan/models_with_alias.json");
    let server = MockServer::start(vec![
        Reply::json(200, &models),
        Reply::json(200, &models),
        Reply::json(404, "{}"),
    ])
    .await;
    let provider = build(
        "manthan",
        &config("manthan-server", &server, json!({})),
        &key("k"),
    )
    .unwrap();
    assert_eq!(
        provider.capabilities("nope").await.unwrap_err(),
        ProviderError::UnknownModel("nope".into())
    );
    let err = provider.capabilities("main-chat").await.unwrap_err();
    assert!(matches!(err, ProviderError::Config(m) if m.contains("context_window")));
}

#[tokio::test]
async fn manthan_token_count_uses_tokenize_or_estimates() {
    let server = MockServer::start(vec![
        Reply::json(200, r#"{"object": "tokenize", "model": "main-chat", "prompt_tokens": 42}"#),
        Reply::json(404, r#"{"error":{"message":"No route","type":"not_found_error","code":"not_found","param":null}}"#),
    ])
    .await;
    let provider = build(
        "manthan",
        &config("manthan-server", &server, json!({})),
        &key("k"),
    )
    .unwrap();
    let req = request("main-chat");
    let exact = provider.count_tokens(&req).await.unwrap();
    assert_eq!((exact.tokens, exact.exact), (42, true));
    let sent = &server.requests()[0];
    assert_eq!(sent.path, "/v1/tokenize");
    assert_eq!(sent.body["model"], "main-chat");
    assert_eq!(sent.body["messages"][0]["role"], "system");
    assert!(sent.body.get("stream").is_none());

    let estimate = provider.count_tokens(&req).await.unwrap();
    assert!(!estimate.exact && estimate.tokens > 0);
    // After a 404 the provider stops asking.
    provider.count_tokens(&req).await.unwrap();
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn openai_token_counts_are_estimates_without_requests() {
    let server = MockServer::start(vec![]).await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let count = provider.count_tokens(&request("m")).await.unwrap();
    assert!(!count.exact);
    assert!(server.requests().is_empty());
}

// ---- Anthropic -------------------------------------------------------------------------------

#[tokio::test]
async fn anthropic_text_stream_headers_and_body() {
    let server = MockServer::start(vec![Reply::sse(&fixture("anthropic/stream_text.sse"))]).await;
    let provider = build(
        "anthropic",
        &config("anthropic", &server, json!({})),
        &key("sk-ant"),
    )
    .unwrap();
    let mut req = request("model-a");
    req.temperature = Some(0.5);
    let events = ok(collect(provider.as_ref(), req).await.unwrap());
    assert_eq!(
        events,
        vec![
            usage(25, 1, 0, 0),
            text("Hello"),
            text("!"),
            usage(25, 15, 0, 0),
            stop(StopReason::EndTurn),
        ]
    );
    let sent = &server.requests()[0];
    assert_eq!(sent.path, "/v1/messages");
    assert_eq!(sent.headers["x-api-key"], "sk-ant");
    assert_eq!(sent.headers["anthropic-version"], "2026-10-21");
    assert!(!sent.headers.contains_key("authorization"));
    assert_eq!(
        sent.body,
        json!({
            "model": "model-a",
            "system": [{"type": "text", "text": "You are terse."}],
            "messages": [{"role": "user", "content": [
                {"type": "text", "text": "What is the weather in Pune?"}]}],
            "tools": [{"name": "get_weather", "description": "Weather for a city.",
                "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}}}],
            "tool_choice": {"type": "auto"},
            "max_tokens": 256,
            "stream": true,
        })
    );
}

#[tokio::test]
async fn anthropic_tool_use_stream_assembles_input() {
    let server = MockServer::start(vec![Reply::sse_in_pieces(
        &fixture("anthropic/stream_tool_use.sse"),
        13,
    )])
    .await;
    let provider = build("a", &config("anthropic", &server, json!({})), &key("k")).unwrap();
    let events = ok(collect(provider.as_ref(), request("m")).await.unwrap());
    let said: String = events
        .iter()
        .filter_map(|e| match e {
            ProviderEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(said, "Okay, let's check the weather for San Francisco, CA:");
    assert_eq!(
        assembled(&events),
        vec![(
            "toolu_01T1x1fJ34qAmk2tNTrN7Up6".into(),
            "get_weather".into(),
            json!({"location": "San Francisco, CA"})
        )]
    );
    assert_eq!(
        events[events.len() - 2..],
        [usage(472, 89, 0, 0), stop(StopReason::ToolUse)]
    );
}

#[tokio::test]
async fn anthropic_thinking_stream_carries_the_signature() {
    let server =
        MockServer::start(vec![Reply::sse(&fixture("anthropic/stream_thinking.sse"))]).await;
    let provider = build("a", &config("anthropic", &server, json!({})), &key("k")).unwrap();
    let mut req = request("m");
    req.reasoning = Some(ReasoningEffort::High);
    let events = ok(collect(provider.as_ref(), req).await.unwrap());
    assert!(
        matches!(&events[0], ProviderEvent::ReasoningDelta { text } if text.starts_with("I need to plan"))
    );
    assert_eq!(
        events[1],
        ProviderEvent::ReasoningSignature {
            signature: "EqQBCgIYAhIM1gbcDa9GJwZA2b3hGgxBdjrkzLoky3dl1pkiMOYds...".into()
        }
    );
    assert!(
        matches!(&events[2], ProviderEvent::TextDelta { text } if text.starts_with("# No-downtime"))
    );
    assert_eq!(events[3], stop(StopReason::EndTurn));
    let body = &server.requests()[0].body;
    assert_eq!(
        body["thinking"],
        json!({"type": "adaptive", "display": "summarized"})
    );
    assert_eq!(body["output_config"], json!({"effort": "high"}));
}

#[tokio::test]
async fn anthropic_error_event_ends_the_stream_and_529_is_retried() {
    let server = MockServer::start(vec![
        Reply::json(529, &fixture("anthropic/error_overloaded.json")),
        Reply::sse(&fixture("anthropic/stream_cached_then_overloaded.sse")),
    ])
    .await;
    let provider = build("a", &config("anthropic", &server, json!({})), &key("k")).unwrap();
    let results = collect(provider.as_ref(), request("m")).await.unwrap();
    assert_eq!(
        results,
        vec![
            Ok(usage(2679, 3, 0, 0)),
            Ok(text("I'll check")),
            Err(ProviderError::Unavailable("Overloaded".into())),
        ]
    );
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn anthropic_unknown_model_is_reported() {
    let server = MockServer::start(vec![Reply::json(
        404,
        &fixture("anthropic/error_not_found.json"),
    )])
    .await;
    let provider = build("a", &config("anthropic", &server, json!({})), &key("k")).unwrap();
    let err = collect(provider.as_ref(), request("nope"))
        .await
        .unwrap_err();
    assert_eq!(err, ProviderError::UnknownModel("nope".into()));
}

#[tokio::test]
async fn anthropic_cache_breakpoints_and_history() {
    let server = MockServer::start(vec![
        Reply::sse(&fixture("anthropic/stream_text.sse")),
        Reply::sse(&fixture("anthropic/stream_text.sse")),
    ])
    .await;
    let provider = build("a", &config("anthropic", &server, json!({})), &key("k")).unwrap();
    let mut req = multi_turn();
    req.cache_points = vec![
        CachePoint::Message { index: 2 },
        CachePoint::Tools,
        CachePoint::System,
        CachePoint::Message { index: 0 },
        CachePoint::Message { index: 1 },
        CachePoint::Message { index: 9 },
        CachePoint::System,
    ];
    ok(collect(provider.as_ref(), req.clone()).await.unwrap());
    let body = &server.requests()[0].body;
    let eph = json!({"type": "ephemeral"});
    // Five valid points; the four furthest into the prompt are kept (not `tools`).
    assert!(body["tools"][0].get("cache_control").is_none());
    assert_eq!(body["system"][0]["cache_control"], eph);
    assert_eq!(
        body["messages"],
        json!([
            {"role": "user", "content": [
                {"type": "text", "text": "What is the weather in Pune?", "cache_control": eph}]},
            {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "Need the weather.", "signature": "sig-1"},
                {"type": "text", "text": "Checking."},
                {"type": "tool_use", "id": "call_1", "name": "get_weather", "input": {"city": "Pune"},
                 "cache_control": eph},
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "call_1", "content": "city not found", "is_error": true},
                {"type": "text", "text": "Try Mumbai.", "cache_control": eph},
            ]},
        ])
    );
    assert!(body.get("temperature").is_none());

    // prompt_cache = false: no breakpoints at all.
    let provider = build(
        "a",
        &config("anthropic", &server, json!({"prompt_cache": false})),
        &key("k"),
    )
    .unwrap();
    ok(collect(provider.as_ref(), req).await.unwrap());
    assert!(
        !server.requests()[1]
            .body
            .to_string()
            .contains("cache_control")
    );
}

#[tokio::test]
async fn anthropic_models_capabilities_and_default_max_tokens() {
    let model: Value = serde_json::from_str(&fixture("anthropic/models_list.json")).unwrap();
    let server = MockServer::start(vec![
        Reply::json(200, &model["data"][0].to_string()),
        Reply::sse(&fixture("anthropic/stream_text.sse")),
        Reply::json(200, &fixture("anthropic/models_list.json")),
        Reply::json(200, &fixture("anthropic/models_list_page2.json")),
    ])
    .await;
    let cfg = config(
        "anthropic",
        &server,
        json!({"models": {"model-a": {"max_output_tokens": 64000}}}),
    );
    let provider = build("a", &cfg, &key("k")).unwrap();
    let mut req = request("model-a");
    req.max_output_tokens = None;
    ok(collect(provider.as_ref(), req).await.unwrap());
    let sent = server.requests();
    assert_eq!(sent[0].path, "/v1/models/model-a");
    assert_eq!(sent[1].body["max_tokens"], 64000);

    let caps = provider.capabilities("model-a").await.unwrap();
    assert_eq!(
        (
            caps.context_window,
            caps.max_output_tokens,
            caps.vision,
            caps.reasoning
        ),
        (1_000_000, 64000, true, true)
    );
    assert_eq!(
        caps.prompt_cache,
        manthan_providers::PromptCache::Breakpoints
    );

    let list = provider.list_models().await.unwrap();
    assert_eq!(server.requests()[2].path, "/v1/models?limit=1000");
    assert_eq!(
        server.requests()[3].path,
        "/v1/models?limit=1000&after_id=model-a"
    );
    assert_eq!(list.len(), 2);
    assert!(list[0].capabilities.is_some());
    assert!(
        list[1].capabilities.is_none(),
        "model-b reports no context window"
    );
}

#[tokio::test]
async fn anthropic_count_tokens_is_exact() {
    let server = MockServer::start(vec![Reply::json(200, r#"{"input_tokens": 2095}"#)]).await;
    let provider = build("a", &config("anthropic", &server, json!({})), &key("k")).unwrap();
    let count = provider.count_tokens(&request("m")).await.unwrap();
    assert_eq!((count.tokens, count.exact), (2095, true));
    let sent = &server.requests()[0];
    assert_eq!(sent.path, "/v1/messages/count_tokens");
    assert!(sent.body.get("max_tokens").is_none() && sent.body.get("stream").is_none());
}

// ---- build() ---------------------------------------------------------------------------------

#[tokio::test]
async fn build_checks_credentials_and_headers() {
    let server = MockServer::start(vec![]).await;
    let config_error = |kind: &str, extra: Value, creds: &Credentials| match build(
        "p",
        &config(kind, &server, extra),
        creds,
    ) {
        Err(ProviderError::Config(m)) => m,
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("{kind} built"),
    };
    assert!(
        config_error("manthan-server", json!({}), &Credentials::None).contains("manthan login")
    );
    assert!(config_error("anthropic", json!({}), &Credentials::None).contains("api_key_env"));
    assert!(config_error("openai", json!({}), &Credentials::None).contains("api_key_env"));
    let secret = config_error(
        "openai-compatible",
        json!({"headers": {"Authorization": "Bearer x"}}),
        &Credentials::None,
    );
    assert!(
        secret.contains("secret") && !secret.contains("Bearer x"),
        "{secret}"
    );
    for name in ["Proxy-Authorization", "x-goog-api-key"] {
        let secret = config_error(
            "openai-compatible",
            json!({"headers": {name: "Basic eA=="}}),
            &Credentials::None,
        );
        assert!(secret.contains("secret"), "{name}: {secret}");
    }
    assert!(
        build(
            "p",
            &config(
                "openai-compatible",
                &server,
                json!({"base_url": "ftp://127.0.0.1/v1"})
            ),
            &Credentials::None
        )
        .is_err()
    );

    // Extra headers are sent; a configured anthropic-version replaces the built-in one.
    let server = MockServer::start(vec![Reply::sse(&fixture("anthropic/stream_text.sse"))]).await;
    let cfg = config(
        "anthropic",
        &server,
        json!({"headers": {"anthropic-version": "2023-06-01", "x-team": "core"}}),
    );
    let provider = build("a", &cfg, &key("k")).unwrap();
    ok(collect(provider.as_ref(), request("m")).await.unwrap());
    let sent = &server.requests()[0];
    assert_eq!(sent.headers["anthropic-version"], "2023-06-01");
    assert_eq!(sent.headers["x-team"], "core");
}

/// One chunk of an OpenAI chat stream with answer text `content`.
fn content_chunk(content: &str, finish: Option<&str>) -> String {
    let chunk = json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "m",
        "choices": [{"index": 0, "delta": {"content": content}, "finish_reason": finish}],
    });
    format!("data: {chunk}\n\n")
}

/// The reasoning and the text of a stream's events, each joined.
fn reasoning_and_text(events: &[ProviderEvent]) -> (String, String) {
    let mut reasoning = String::new();
    let mut text = String::new();
    for e in events {
        match e {
            ProviderEvent::ReasoningDelta { text: t } => reasoning.push_str(t),
            ProviderEvent::TextDelta { text: t } => text.push_str(t),
            _ => {}
        }
    }
    (reasoning, text)
}

/// A vLLM worker without a reasoning parser leaves the model's thinking in the answer as
/// `<think>…</think>`, the tags split across chunks: it arrives as reasoning, not as text.
#[tokio::test]
async fn think_tags_in_the_answer_become_reasoning() {
    let text = "<think>\nThe user says hi. Mention <b>tags</b>.\n</think>\n\nHi there!";
    let mut body: String = text
        .as_bytes()
        .chunks(3)
        .map(|c| content_chunk(std::str::from_utf8(c).unwrap(), None))
        .collect();
    body.push_str(&content_chunk("", Some("stop")));
    body.push_str("data: [DONE]\n\n");
    let server = MockServer::start(vec![Reply::sse(&body), Reply::sse(&body)]).await;
    let provider = build(
        "local",
        &config("openai-compatible", &server, json!({})),
        &Credentials::None,
    )
    .unwrap();
    let events = ok(collect(provider.as_ref(), request("tiny")).await.unwrap());
    assert_eq!(
        reasoning_and_text(&events),
        (
            "The user says hi. Mention <b>tags</b>.".to_owned(),
            "Hi there!".to_owned()
        )
    );
    assert_eq!(events.last(), Some(&stop(StopReason::EndTurn)));

    // `think_tags = false` keeps the text as the model wrote it.
    let provider = build(
        "local",
        &config("openai-compatible", &server, json!({"think_tags": false})),
        &Credentials::None,
    )
    .unwrap();
    let events = ok(collect(provider.as_ref(), request("tiny")).await.unwrap());
    assert_eq!(
        reasoning_and_text(&events),
        (String::new(), text.to_owned())
    );
}

/// Thinking cut off by the output limit (no closing tag) is still reasoning.
#[tokio::test]
async fn an_unclosed_think_tag_is_reasoning() {
    let mut body = content_chunk("<think>\nstill going", None);
    body.push_str(&content_chunk("", Some("length")));
    body.push_str("data: [DONE]\n\n");
    let server = MockServer::start(vec![Reply::sse(&body)]).await;
    let provider = build(
        "local",
        &config("openai-compatible", &server, json!({})),
        &Credentials::None,
    )
    .unwrap();
    let events = ok(collect(provider.as_ref(), request("tiny")).await.unwrap());
    assert_eq!(
        reasoning_and_text(&events),
        ("still going".to_owned(), String::new())
    );
    assert_eq!(events.last(), Some(&stop(StopReason::MaxTokens)));
}

/// Compatible servers that leave `created`, `object` or `owned_by` out of `/models` still list
/// their models.
#[tokio::test]
async fn model_lists_without_optional_fields_are_read() {
    let server = MockServer::start(vec![Reply::json(
        200,
        r#"{"data": [{"id": "tiny"}, {"id": "other", "object": "model"}]}"#,
    )])
    .await;
    let provider = build(
        "local",
        &config("openai-compatible", &server, json!({})),
        &Credentials::None,
    )
    .unwrap();
    let ids: Vec<String> = provider
        .list_models()
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.id)
        .collect();
    assert_eq!(ids, vec!["tiny".to_owned(), "other".to_owned()]);
}

/// A server that is not listening: the error says where the request went and why it failed,
/// not only "error sending request".
#[tokio::test]
async fn connection_failures_name_the_server_and_the_cause() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let config: manthan_providers::ProviderConfig = serde_json::from_value(json!({
        "kind": "openai-compatible",
        "base_url": format!("http://127.0.0.1:{port}/v1"),
        "max_retries": 0,
        "first_byte_timeout": 5,
    }))
    .unwrap();
    let provider = build("local", &config, &Credentials::None).unwrap();
    let Err(e) = provider.stream_chat(request("tiny")).await else {
        panic!("a closed port answered");
    };
    let text = e.to_string();
    assert!(
        text.contains(&format!("could not connect to http://127.0.0.1:{port}")),
        "{text}"
    );
    assert!(text.to_lowercase().contains("refused"), "{text}");
    assert!(!text.contains("/v1"), "{text}");
}

// ---- Images and transcription ------------------------------------------------------------

fn with_image() -> manthan_providers::ChatRequest {
    let mut req = request("vision-x");
    req.messages[0].content.push(ContentBlock::Image {
        media_type: "image/png".into(),
        data: "iVBORw0K".into(),
    });
    req.messages[0].content.push(ContentBlock::Text {
        text: "after the picture".into(),
    });
    req
}

#[tokio::test]
async fn openai_format_sends_images_as_data_url_parts_in_order() {
    let server = MockServer::start(vec![Reply::sse(&protocol_fixture(
        "openai/chat_stream.sse",
    ))])
    .await;
    let provider = build(
        "p",
        &config("openai-compatible", &server, json!({})),
        &key("k"),
    )
    .unwrap();
    ok(collect(provider.as_ref(), with_image()).await.unwrap());
    let body = &server.requests()[0].body;
    assert_eq!(
        body["messages"][1],
        json!({"role": "user", "content": [
            {"type": "text", "text": "What is the weather in Pune?"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0K"}},
            {"type": "text", "text": "after the picture"},
        ]})
    );
}

#[tokio::test]
async fn anthropic_sends_base64_image_blocks() {
    let server = MockServer::start(vec![Reply::sse(&fixture("anthropic/stream_text.sse"))]).await;
    let provider = build(
        "a",
        &config("anthropic", &server, json!({})),
        &key("sk-ant"),
    )
    .unwrap();
    ok(collect(provider.as_ref(), with_image()).await.unwrap());
    let body = &server.requests()[0].body;
    let content = &body["messages"][0]["content"];
    assert_eq!(
        content[1],
        json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0K"}})
    );
    assert_eq!(content[2]["text"], "after the picture");
}

#[tokio::test]
async fn token_estimates_count_images_by_size_not_base64() {
    let server = MockServer::start(vec![]).await;
    let provider = build("o", &config("openai", &server, json!({})), &key("k")).unwrap();
    let mut req = request("gpt-x");
    let before = provider.count_tokens(&req).await.unwrap().tokens;
    req.messages[0].content.push(ContentBlock::Image {
        media_type: "image/png".into(),
        data: "A".repeat(4_000_000),
    });
    let after = provider.count_tokens(&req).await.unwrap().tokens;
    assert_eq!(after - before, manthan_providers::IMAGE_TOKENS as u64);
}

#[tokio::test]
async fn transcription_posts_a_form_and_reads_segments() {
    let server = MockServer::start(vec![Reply::json(
        200,
        r#"{"text":"hello there","language":"en","duration":2.0,"segments":[{"id":0,"start":0.0,"end":1.5,"text":"hello there"}]}"#,
    )])
    .await;
    let provider = build(
        "m",
        &config("manthan-server", &server, json!({})),
        &key("mk-123"),
    )
    .unwrap();
    let audio = b"RIFF\0\0\0\0WAVEfmt binary \r\n--not-a-boundary".to_vec();
    let t = provider
        .transcribe(manthan_providers::TranscriptionRequest {
            model: "asr".into(),
            file_name: "clip.wav".into(),
            audio: audio.clone(),
            language: Some("en".into()),
        })
        .await
        .unwrap();
    assert_eq!(t.text, "hello there");
    assert_eq!(t.segments.len(), 1);
    assert!((t.segments[0].end - 1.5).abs() < 1e-9);
    let sent = &server.requests()[0];
    assert_eq!(
        (sent.method.as_str(), sent.path.as_str()),
        ("POST", "/v1/audio/transcriptions")
    );
    assert_eq!(sent.headers["authorization"], "Bearer mk-123");
    let ct = &sent.headers["content-type"];
    let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
    let raw = String::from_utf8_lossy(&sent.raw);
    assert!(raw.contains("name=\"model\"\r\n\r\nasr\r\n"), "{raw}");
    assert!(
        raw.contains("name=\"response_format\"\r\n\r\nverbose_json"),
        "{raw}"
    );
    assert!(raw.contains("name=\"language\"\r\n\r\nen"), "{raw}");
    assert!(raw.contains("filename=\"clip.wav\""), "{raw}");
    assert!(raw.ends_with(&format!("--{boundary}--\r\n")), "{raw}");
    assert!(
        sent.raw.windows(audio.len()).any(|w| w == audio.as_slice()),
        "the audio is sent unchanged"
    );
}

#[tokio::test]
async fn transcription_errors_map_and_anthropic_has_none() {
    let server = MockServer::start(vec![
        Reply::json(
            403,
            r#"{"error":{"message":"off","type":"feature_disabled","code":"feature_disabled"}}"#,
        ),
        Reply::json(200, "not json"),
    ])
    .await;
    let provider = build(
        "m",
        &config("manthan-server", &server, json!({})),
        &key("mk"),
    )
    .unwrap();
    let req = manthan_providers::TranscriptionRequest {
        model: "asr".into(),
        file_name: "a.mp3".into(),
        audio: vec![1, 2, 3],
        language: None,
    };
    assert!(provider.transcribe(req.clone()).await.is_err());
    assert!(matches!(
        provider.transcribe(req.clone()).await,
        Err(ProviderError::Protocol(_))
    ));
    let anthropic = build("a", &config("anthropic", &server, json!({})), &key("sk")).unwrap();
    assert!(matches!(
        anthropic.transcribe(req).await,
        Err(ProviderError::Unsupported(_))
    ));
}
