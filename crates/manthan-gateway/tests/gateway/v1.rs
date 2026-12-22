//! The OpenAI-compatible routes against MockBackend.

use std::time::Duration;

use axum::body::Body;
use http::StatusCode;
use manthan_backends::BackendError;
use manthan_backends::testing::{MockBehaviour, MockFailure, MockToolCall};
use manthan_db::UsageStatus;
use manthan_gateway::testing::MODEL;
use manthan_protocol::manthan::Priority;
use manthan_protocol::sse::{SseFrame, parse_sse};
use serde_json::{Value, json};

use crate::common::*;

async fn chat(state: &manthan_gateway::AppState, body: Value) -> http::Response<Body> {
    send(
        state,
        json_req("POST", "/v1/chat/completions", Some(KEY), &body),
    )
    .await
}

#[tokio::test]
async fn chat_answers_with_the_resolved_model_and_no_fingerprint() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    let response = chat(&app.state, chat_body(json!({}))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let h = response.headers().clone();
    assert_eq!(h["x-manthan-model"], MODEL);
    assert_eq!(h["x-ratelimit-limit-requests"], "30");
    assert!(h.get("x-ratelimit-reset-tokens").is_some());
    let body = json(response).await;
    assert_eq!(body["model"], MODEL);
    assert!(
        body.get("system_fingerprint").is_none_or(Value::is_null),
        "{body}"
    );
    assert_eq!(app.usage.events().len(), 1);
    assert_eq!(app.usage.events()[0].status, UsageStatus::Ok);
}

/// T-DOS-02.
#[tokio::test]
async fn max_tokens_above_cap_returns_400() {
    let app = app();
    let response = chat(&app.state, chat_body(json!({"max_tokens": 5000}))).await;
    assert_eq!(
        error(response).await,
        (StatusCode::BAD_REQUEST, "max_tokens_too_large".to_owned())
    );
}

/// T-DOS-02.
#[tokio::test]
async fn default_max_tokens_is_plan_value() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    assert_eq!(
        chat(&app.state, chat_body(json!({}))).await.status(),
        StatusCode::OK
    );
    let sent = spy.last();
    assert_eq!(sent.max_tokens, Some(1024));
    assert_eq!(sent.max_completion_tokens, None);
}

/// Without `max_tokens`, the default shrinks to the context that is left instead of failing.
#[tokio::test]
async fn default_max_tokens_shrinks_to_the_room_left() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    // The test model has a context of 8192; this prompt leaves room for 100 tokens.
    let long = "abc ".repeat(8092);
    let body = chat_body(json!({"messages": [{"role": "user", "content": long}]}));
    assert_eq!(chat(&app.state, body).await.status(), StatusCode::OK);
    let sent = spy.last().max_tokens.unwrap();
    assert!(sent > 0 && sent <= 100, "{sent}");
}

/// T-DOS-02.
#[tokio::test]
async fn context_over_plan_max_returns_context_length_exceeded() {
    let app = app();
    let long = "word ".repeat(40_000);
    let body = chat_body(json!({"messages": [{"role": "user", "content": long}]}));
    let response = chat(&app.state, body).await;
    assert_eq!(
        error(response).await,
        (
            StatusCode::BAD_REQUEST,
            "context_length_exceeded".to_owned()
        )
    );
}

/// A JWT member whose plan allows at most `max`.
fn capped_member(app: &manthan_gateway::testing::TestApp, max: Priority) -> &'static str {
    use manthan_protocol::time::Clock as _;
    let mut member = manthan_auth::testing::user(manthan_protocol::manthan::Role::Member);
    let mut plan = (*member.plan).clone();
    plan.priority_max = max;
    member.plan = std::sync::Arc::new(plan);
    app.auth.insert(
        "jwt-capped",
        manthan_auth::testing::session(member, app.clock.now()),
    );
    "jwt-capped"
}

/// M1: a caller who sent no priority header is clamped to the plan's maximum, never refused,
/// also while `ops.queue.reject_priority_overreach` is on; a header above it is refused.
#[tokio::test]
async fn defaulted_priority_is_clamped_and_only_a_sent_header_is_refused() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    app.flags
        .set("ops.queue.reject_priority_overreach", json!(true));
    let bearer = capped_member(&app, Priority::Batch);
    let plain = json_req(
        "POST",
        "/v1/chat/completions",
        Some(bearer),
        &chat_body(json!({})),
    );
    assert_eq!(send(&app.state, plain).await.status(), StatusCode::OK);
    assert_eq!(app.usage.events().last().unwrap().priority, Priority::Batch);

    let mut asked = json_req(
        "POST",
        "/v1/chat/completions",
        Some(bearer),
        &chat_body(json!({})),
    );
    asked
        .headers_mut()
        .insert("x-manthan-priority", "interactive".parse().unwrap());
    let response = send(&app.state, asked).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body = json(response).await;
    assert_eq!(body["error"]["code"], "priority_not_allowed");
    assert_eq!(
        body["error"]["message"],
        "Your plan does not allow this priority."
    );
}

/// M3: a caller refused at admission (here: over the rate limit) never reaches the tokenizer.
#[tokio::test]
async fn refused_admission_makes_no_tokenize_call() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    let router = with_spy(&mut app, &spy);
    let tokenized = || spy.tokenized.load(std::sync::atomic::Ordering::SeqCst);
    // The first request loads the model; from then on prompts are counted exactly.
    assert_eq!(
        chat(&app.state, chat_body(json!({}))).await.status(),
        StatusCode::OK
    );
    let before = tokenized();
    router.refuse_with(Some(manthan_router::AdmissionError::RateLimited {
        retry_after: Duration::from_secs(10),
    }));
    let response = chat(&app.state, chat_body(json!({}))).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(tokenized(), before);
    router.refuse_with(None);
    assert_eq!(
        chat(&app.state, chat_body(json!({}))).await.status(),
        StatusCode::OK
    );
    assert_eq!(tokenized(), before + 1);
}

/// L3: while the backend is still opening its stream, keep-alives go out.
#[tokio::test]
async fn keepalive_is_sent_while_the_backend_stream_opens() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    *spy.open_delay.lock().unwrap() = Duration::from_millis(1300);
    with_spy(&mut app, &spy);
    app.flags
        .set("streaming.keepalive_interval", json!("500ms"));
    let response = chat(&app.state, chat_body(json!({"stream": true}))).await;
    let text = text(response).await;
    let first_data = text.find("data: ").unwrap();
    let keepalives = text[..first_data].matches(": keep-alive").count();
    assert!(keepalives >= 2, "{text}");
}

/// L11: with `include_usage`, completion chunks carry `"usage": null` until the usage chunk.
#[tokio::test]
async fn completion_stream_chunks_carry_null_usage_under_include_usage() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    let body = json!({
        "model": MODEL, "prompt": "hello", "max_tokens": 4, "stream": true,
        "stream_options": {"include_usage": true}
    });
    let response = send(
        &app.state,
        json_req("POST", "/v1/completions", Some(KEY), &body),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let text = text(response).await;
    let chunks: Vec<Value> = frames(&text)
        .into_iter()
        .filter_map(|f| match f {
            SseFrame::Data(d) if d != "[DONE]" => serde_json::from_str(&d).ok(),
            _ => None,
        })
        .collect();
    let (last, rest) = chunks.split_last().expect("chunks");
    assert!(!rest.is_empty(), "{text}");
    for chunk in rest {
        assert!(chunk.get("usage").is_some_and(Value::is_null), "{chunk}");
    }
    assert!(last["usage"].is_object(), "{last}");
}

fn frames(text: &str) -> Vec<SseFrame> {
    parse_sse(text)
}

#[tokio::test]
async fn streams_follow_the_sse_contract() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    let response = chat(
        &app.state,
        chat_body(json!({"stream": true, "stream_options": {"include_usage": true}})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let h = response.headers().clone();
    assert_eq!(h["content-type"], "text/event-stream; charset=utf-8");
    assert_eq!(h["cache-control"], "no-cache, no-transform");
    assert_eq!(h["x-accel-buffering"], "no");
    assert!(h.get("content-encoding").is_none() && h.get("content-length").is_none());
    let text = text(response).await;
    assert!(text.ends_with("data: [DONE]\n\n"), "{text}");
    let data: Vec<Value> = frames(&text)
        .into_iter()
        .filter_map(|f| match f {
            SseFrame::Data(d) => Some(serde_json::from_str(&d).unwrap()),
            _ => None,
        })
        .collect();
    assert_eq!(data[0]["choices"][0]["delta"]["role"], "assistant");
    let id = data[0]["id"].clone();
    for chunk in &data {
        assert_eq!(chunk["id"], id);
        assert_eq!(chunk["model"], MODEL);
        assert!(chunk.get("system_fingerprint").is_none_or(Value::is_null));
    }
    let last = data.last().unwrap();
    assert_eq!(last["choices"], json!([]));
    assert!(last["usage"]["completion_tokens"].as_u64().unwrap() > 0);
    assert!(data[..data.len() - 1].iter().all(|c| c["usage"].is_null()));
    // The backend was asked for usage although the client may not want it.
    assert_eq!(spy.last().stream_options.unwrap().include_usage, Some(true));
}

#[tokio::test]
async fn without_include_usage_chunks_carry_no_usage() {
    let app = app();
    let text = text(chat(&app.state, chat_body(json!({"stream": true}))).await).await;
    for frame in frames(&text) {
        if let SseFrame::Data(d) = frame {
            let chunk: Value = serde_json::from_str(&d).unwrap();
            assert!(chunk.get("usage").is_none(), "{d}");
            assert_ne!(chunk["choices"], json!([]));
        }
    }
}

/// Malformed tool-call arguments pass through unchanged (api.md).
#[tokio::test]
async fn malformed_tool_arguments_pass_through() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour {
        tool_calls: vec![MockToolCall {
            name: "get_weather".to_owned(),
            arguments: "{\"city\": \"Pu".to_owned(),
        }],
        ..MockBehaviour::default()
    });
    with_spy(&mut app, &spy);
    let tools = json!({"tools": [{"type": "function", "function": {"name": "get_weather", "parameters": {"type": "object"}}}]});
    let body = json(chat(&app.state, chat_body(tools.clone())).await).await;
    let call = &body["choices"][0]["message"]["tool_calls"][0];
    assert_eq!(call["function"]["arguments"], "{\"city\": \"Pu");
    assert!(call["id"].as_str().unwrap().starts_with("call_"));
    let mut streamed = tools;
    streamed["stream"] = json!(true);
    let text = text(chat(&app.state, chat_body(streamed)).await).await;
    let mut arguments = String::new();
    for frame in frames(&text) {
        if let SseFrame::Data(d) = frame
            && d != "[DONE]"
        {
            let chunk: Value = serde_json::from_str(&d).unwrap();
            if let Some(a) =
                chunk["choices"][0]["delta"]["tool_calls"][0]["function"]["arguments"].as_str()
            {
                arguments.push_str(a);
            }
        }
    }
    assert_eq!(arguments, "{\"city\": \"Pu");
}

/// T-DOS-02.
#[tokio::test(start_paused = true)]
async fn request_timeout_aborts_long_generation() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour {
        tokens: vec!["x ".to_owned(); 1000],
        latency: Duration::from_millis(500),
        ..MockBehaviour::default()
    });
    with_spy(&mut app, &spy);
    app.flags.set("limits.request_timeout", json!("2s"));
    let text = text(chat(&app.state, chat_body(json!({"stream": true}))).await).await;
    assert!(text.contains("\"code\":\"backend_timeout\""), "{text}");
    assert!(!text.contains("[DONE]"));
    assert_eq!(app.usage.events()[0].status, UsageStatus::Error);
}

/// T-PRIV-01.
#[tokio::test]
async fn backend_error_body_not_forwarded_to_client() {
    let mut app = app();
    let failure = MockFailure {
        after_tokens: 0,
        error: BackendError::Upstream {
            status: 500,
            message: "SENTINEL_UPSTREAM".to_owned(),
        },
    };
    let spy = Spy::new(MockBehaviour {
        failure: Some(failure),
        ..MockBehaviour::default()
    });
    with_spy(&mut app, &spy);
    let response = chat(&app.state, chat_body(json!({}))).await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let body = text(response).await;
    assert!(
        body.contains("backend_error") && !body.contains("SENTINEL"),
        "{body}"
    );
    let text = text(chat(&app.state, chat_body(json!({"stream": true}))).await).await;
    assert!(
        text.contains("backend_error") && !text.contains("SENTINEL"),
        "{text}"
    );
}

/// T-PRIV-04 (GAP-14).
#[tokio::test]
async fn cached_tokens_not_reported_across_users() {
    let mut app = app();
    let mut spy = Spy::new(MockBehaviour::default());
    std::sync::Arc::get_mut(&mut spy).unwrap().cached = 100;
    with_spy(&mut app, &spy);
    let cached = |v: &Value| v["usage"]["prompt_tokens_details"]["cached_tokens"].clone();
    let body = json(chat(&app.state, chat_body(json!({}))).await).await;
    assert_eq!(cached(&body), json!(0));
    app.flags.set("privacy.expose_cached_tokens", json!(true));
    let body = json(chat(&app.state, chat_body(json!({}))).await).await;
    assert_eq!(cached(&body), json!(100));
    assert!(app.usage.events().iter().all(|e| e.cached_tokens == 100));
}

/// T-DOS-05 (GAP-12).
#[tokio::test]
async fn oversized_response_schema_rejected() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    let big = json!({"type": "object", "description": "x".repeat(1 << 20)});
    let mut deep = json!({"type": "string"});
    for _ in 0..100 {
        deep = json!({"type": "array", "items": deep});
    }
    for schema in [big, deep] {
        let format = json!({"response_format": {"type": "json_schema", "json_schema": {"name": "s", "schema": schema}}});
        let response = chat(&app.state, chat_body(format)).await;
        let status = response.status();
        let body = json(response).await;
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            continue; // the 1 MiB schema may already exceed the body limit
        }
        assert_eq!(body["error"]["code"], "invalid_response_format", "{body}");
        assert_eq!(body["error"]["param"], "response_format.json_schema.schema");
    }
    assert_eq!(spy.calls(), 0);
}

/// T-SSRF-03.
#[tokio::test]
async fn json_schema_remote_ref_rejected() {
    let app = app();
    let remote = json!({"$ref": "http://169.254.169.254/latest"});
    let format = json!({"response_format": {"type": "json_schema", "json_schema": {"name": "s", "schema": remote}}});
    let response = chat(&app.state, chat_body(format)).await;
    assert_eq!(error(response).await.1, "invalid_response_format");
    let tool = json!({"tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object", "properties": {"a": remote}}}}]});
    let response = chat(&app.state, chat_body(tool)).await;
    assert_eq!(error(response).await.1, "invalid_tools");
}

/// T-SSRF-01 (GAP-13).
#[tokio::test]
async fn chat_image_url_non_data_scheme_rejected() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    let router = std::sync::Arc::new(
        manthan_router::testing::AdmitAll::new(std::sync::Arc::new(
            manthan_backends::testing::StaticModelManager::new([
                spy.clone() as std::sync::Arc<dyn manthan_backends::Backend>
            ]),
        ))
        .with_resolved(manthan_router::ResolvedModel {
            model_id: uuid::Uuid::now_v7(),
            name: MODEL.to_owned(),
            requested: MODEL.to_owned(),
            capabilities: vec!["chat".to_owned(), "vision".to_owned()],
            max_context: 8192,
            max_output_tokens: 1024,
        }),
    );
    app.state.router = router;
    for url in [
        "http://127.0.0.1:9/x.png",
        "https://example.test/x.png",
        "file:///etc/passwd",
        "ftp://example.test/x",
        "data:text/html;base64,PGI+",
    ] {
        let content = json!([{"type": "text", "text": "what is this"}, {"type": "image_url", "image_url": {"url": url}}]);
        let body = chat_body(json!({"messages": [{"role": "user", "content": content}]}));
        let body = json(chat(&app.state, body).await).await;
        let code = body["error"]["code"].as_str().unwrap();
        assert!(
            code == "unsupported_content_part" || code == "invalid_body",
            "{url}: {body}"
        );
        assert_eq!(
            body["error"]["param"], "messages[0].content[1].image_url.url",
            "{url}"
        );
    }
    assert_eq!(spy.calls(), 0);
}

/// T-DOS-01.
#[tokio::test]
async fn body_over_max_request_bytes_returns_413() {
    let app = app();
    let size = 2 * 1024 * 1024 + 1;
    let filler = "a".repeat(size);
    let request = req("POST", "/v1/chat/completions")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {KEY}"))
        .header("content-length", size.to_string())
        .body(Body::from(filler.clone()))
        .unwrap();
    assert_eq!(
        error(send(&app.state, request).await).await.1,
        "request_too_large"
    );
    let chunked = futures::stream::iter(
        filler
            .into_bytes()
            .chunks(65536)
            .map(|c| Ok::<_, std::io::Error>(bytes::Bytes::copy_from_slice(c)))
            .collect::<Vec<_>>(),
    );
    let request = req("POST", "/v1/chat/completions")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {KEY}"))
        .body(Body::from_stream(chunked))
        .unwrap();
    assert_eq!(
        error(send(&app.state, request).await).await,
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            "request_too_large".to_owned()
        )
    );
}

/// T-DOS-01.
#[tokio::test]
async fn deeply_nested_json_rejected() {
    let app = app();
    let nested = format!(
        "{{\"model\":\"m\",\"messages\":[],\"x\":{}{}}}",
        "[".repeat(10_000),
        "]".repeat(10_000)
    );
    let request = req("POST", "/v1/chat/completions")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {KEY}"))
        .body(Body::from(nested))
        .unwrap();
    let (status, code) = error(send(&app.state, request).await).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(code == "invalid_json" || code == "invalid_body", "{code}");
}

/// T-DOS-01 (R1-1): bodies are parsed only while holding a permit.
#[tokio::test]
async fn concurrent_parses_are_bounded() {
    let mut app = app();
    app.state.parses = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    let request = json_req(
        "POST",
        "/v1/chat/completions",
        Some(KEY),
        &chat_body(json!({})),
    );
    let waiting = tokio::time::timeout(Duration::from_millis(200), send(&app.state, request)).await;
    assert!(waiting.is_err(), "parsed without a permit");
    // Unauthenticated requests are refused before they wait for a permit.
    let request = json_req("POST", "/v1/chat/completions", None, &chat_body(json!({})));
    let response =
        tokio::time::timeout(Duration::from_millis(200), send(&app.state, request)).await;
    assert_eq!(response.unwrap().status(), StatusCode::UNAUTHORIZED);
}

/// T-SIDE-05 (R5-4).
#[tokio::test]
async fn sidecar_internal_endpoints_are_not_proxied() {
    let mut app = app();
    let spy = Spy::new(MockBehaviour::default());
    with_spy(&mut app, &spy);
    for path in [
        "/props",
        "/slots",
        "/v1/props",
        "/v1/slots",
        "/tokenize",
        "/health",
    ] {
        let response = send(&app.state, get(path, Some(KEY))).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(spy.calls(), 0);
}

#[tokio::test]
async fn models_need_the_inference_scope_and_hide_unknown_models() {
    let app = app();
    let body = json(send(&app.state, get("/v1/models", Some(KEY))).await).await;
    assert_eq!(body["data"][0]["id"], MODEL);
    let response = send(&app.state, get("/v1/models", Some(KEY_NO_SCOPE))).await;
    assert_eq!(error(response).await.1, "insufficient_scope");
    let response = send(&app.state, get(&format!("/v1/models/{MODEL}"), Some(KEY))).await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = send(&app.state, get("/v1/models/other", Some(KEY))).await;
    assert_eq!(
        error(response).await,
        (StatusCode::NOT_FOUND, "model_not_found".to_owned())
    );
}

#[tokio::test]
async fn maintenance_and_feature_flags_refuse_model_routes() {
    let app = app();
    app.flags.set("features.embeddings", json!(false));
    let body = json!({"model": MODEL, "input": "hi"});
    let response = send(
        &app.state,
        json_req("POST", "/v1/embeddings", Some(KEY), &body),
    )
    .await;
    assert_eq!(
        error(response).await,
        (StatusCode::FORBIDDEN, "feature_disabled".to_owned())
    );
    app.flags.set("ops.maintenance.enabled", json!(true));
    let response = chat(&app.state, chat_body(json!({}))).await;
    assert_eq!(
        error(response).await,
        (StatusCode::SERVICE_UNAVAILABLE, "maintenance".to_owned())
    );
}

#[tokio::test]
async fn refusals_carry_retry_after_and_rate_headers() {
    let app = app();
    app.router
        .refuse_with(Some(manthan_router::AdmissionError::QueueFull {
            retry_after: Duration::from_millis(2500),
        }));
    let response = chat(&app.state, chat_body(json!({"stream": true}))).await;
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(response.headers()["retry-after"], "3");
    assert!(
        response
            .headers()
            .get("x-ratelimit-remaining-requests")
            .is_some()
    );
    assert_eq!(app.usage.events()[0].status, UsageStatus::Rejected);
}
