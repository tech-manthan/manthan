//! Tests against a stub HTTP server on loopback (no Manthan server, no model).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::StreamExt as _;
use manthan_client::types::openai::chat::ChatCompletionRequest;
use manthan_client::{Client, Error, ErrorKind};
use serde_json::{Value, json};

/// Path and query, and the `authorization` header, of each request.
type Seen = (String, Option<String>);

type Handler = Arc<dyn Fn(&str, &HeaderMap, usize) -> Response + Send + Sync>;

#[derive(Clone)]
struct Stub {
    handler: Handler,
    hits: Arc<AtomicUsize>,
    seen: Arc<std::sync::Mutex<Vec<Seen>>>,
}

async fn serve(
    handler: impl Fn(&str, &HeaderMap, usize) -> Response + Send + Sync + 'static,
) -> (Client, Stub) {
    let stub = Stub {
        handler: Arc::new(handler),
        hits: Arc::default(),
        seen: Arc::default(),
    };
    let app = Router::new().fallback(any).with_state(stub.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = Client::builder()
        .base_url(format!("http://{addr}/v1"))
        .api_key("mk_live_x")
        .timeout(Duration::from_millis(500))
        .build()
        .unwrap();
    (client, stub)
}

async fn any(State(stub): State<Stub>, req: Request) -> Response {
    let n = stub.hits.fetch_add(1, Ordering::SeqCst) + 1;
    let target = req.uri().to_string();
    let auth = req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    stub.seen.lock().unwrap().push((target.clone(), auth));
    (stub.handler)(&target, req.headers(), n)
}

fn json_response(status: u16, body: &Value) -> Response {
    let mut r = (
        StatusCode::from_u16(status).unwrap(),
        axum::Json(body.clone()),
    )
        .into_response();
    r.headers_mut()
        .insert("x-request-id", "req_test".parse().unwrap());
    r
}

fn error(status: u16, code: &str, param: Option<&str>) -> Response {
    let mut r = json_response(
        status,
        &json!({"error": {"message": format!("m {code}"), "type": "x", "code": code, "param": param}}),
    );
    r.headers_mut().insert("retry-after", "0".parse().unwrap());
    r
}

fn completion() -> Value {
    json!({"id": "chatcmpl-1", "object": "chat.completion", "created": 1, "model": "m",
           "choices": [{"index": 0, "message": {"role": "assistant", "content": "hi"}, "finish_reason": "stop"}],
           "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})
}

fn chunk(content: &str) -> String {
    let c = json!({"id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
                   "choices": [{"index": 0, "delta": {"content": content}, "finish_reason": null}]});
    format!("data: {c}\n\n")
}

fn request() -> ChatCompletionRequest {
    serde_json::from_value(json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]}))
        .unwrap()
}

#[tokio::test]
async fn chat_with_key_and_trailing_v1_dropped() {
    let (client, stub) = serve(|_, _, _| json_response(200, &completion())).await;
    let reply = client.chat().create(&request()).await.unwrap();
    assert_eq!(reply.choices.len(), 1);
    let seen = stub.seen.lock().unwrap().clone();
    assert_eq!(seen[0].0, "/v1/chat/completions");
    assert_eq!(seen[0].1.as_deref(), Some("Bearer mk_live_x"));
}

#[tokio::test]
async fn errors_are_typed() {
    for (status, code, kind) in [
        (404, "model_not_found", ErrorKind::NotFound),
        (403, "feature_disabled", ErrorKind::FeatureDisabled),
        (501, "not_implemented", ErrorKind::NotAvailableYet),
        (401, "invalid_api_key", ErrorKind::Authentication),
    ] {
        let (client, _) = serve(move |_, _, _| error(status, code, Some("p"))).await;
        let err = client.models().list().await.unwrap_err();
        let api = err.api().expect("api error");
        assert_eq!(api.kind(), kind);
        assert_eq!(api.code.as_deref(), Some(code));
        assert_eq!(api.request_id.as_deref(), Some("req_test"));
        assert!(api.error_code().is_some());
    }
}

#[tokio::test]
async fn retries_429_and_5xx_but_not_501() {
    let (client, stub) = serve(|_, _, n| {
        if n == 1 {
            error(429, "rate_limited", None)
        } else if n == 2 {
            error(503, "model_unavailable", None)
        } else {
            json_response(200, &json!({"object": "list", "data": []}))
        }
    })
    .await;
    client.models().list().await.unwrap();
    assert_eq!(stub.hits.load(Ordering::SeqCst), 3);

    let (client, stub) = serve(|_, _, _| error(501, "not_implemented", None)).await;
    client.models().list().await.unwrap_err();
    assert_eq!(stub.hits.load(Ordering::SeqCst), 1);

    let (client, stub) = serve(|_, _, _| error(502, "backend_error", None)).await;
    let err = client.models().list().await.unwrap_err();
    assert_eq!(err.api().unwrap().kind(), ErrorKind::InternalServer);
    assert_eq!(
        stub.hits.load(Ordering::SeqCst),
        3,
        "one try and two retries"
    );
}

#[tokio::test]
async fn stream_skips_comments_and_stops_at_done() {
    let (client, _) = serve(|_, _, _| {
        let body = format!(
            ": keep-alive\n\n{}: queue position=1 wait_ms=3\n\n{}data: [DONE]\n\n{}",
            chunk("Hel"),
            chunk("lo"),
            chunk("x")
        );
        Response::builder()
            .header("content-type", "text/event-stream")
            .body(Body::from(body))
            .unwrap()
    })
    .await;
    let mut stream = client.chat().create_stream(&request()).await.unwrap();
    let mut text = String::new();
    while let Some(item) = stream.next().await {
        let chunk = item.unwrap();
        text.push_str(
            chunk.choices[0]
                .delta
                .content
                .as_deref()
                .unwrap_or_default(),
        );
    }
    assert_eq!(text, "Hello");
}

#[tokio::test]
async fn stream_error_event_carries_the_code_status() {
    let (client, _) = serve(|_, _, _| {
        let event = json!({"error": {"message": "waited", "type": "server_error", "code": "queue_timeout", "param": null}});
        Response::builder()
            .body(Body::from(format!("{}data: {event}\n\n", chunk("a"))))
            .unwrap()
    })
    .await;
    let mut stream = client.chat().create_stream(&request()).await.unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    let err = stream.next().await.unwrap().unwrap_err();
    let api = err.api().unwrap();
    assert_eq!(api.code.as_deref(), Some("queue_timeout"));
    assert_eq!(api.status, 504);
    assert!(api.in_stream);
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn stream_idle_timeout() {
    let (client, _) = serve(|_, _, _| {
        let first = futures::stream::once(async { Ok::<_, std::io::Error>(chunk("a")) });
        let never = futures::stream::pending();
        Response::builder()
            .body(Body::from_stream(first.chain(never)))
            .unwrap()
    })
    .await;
    let mut stream = client.chat().create_stream(&request()).await.unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    assert!(matches!(
        stream.next().await.unwrap(),
        Err(Error::Timeout(_))
    ));
}

#[tokio::test]
async fn refreshes_an_expired_token_once() {
    let (client, stub) = serve(|target, headers, _| {
        let tokens = |n: u8| json!({"token_type": "Bearer", "access_token": format!("at{n}"), "refresh_token": format!("rt{n}"), "expires_in": 900,
            "user": {"id": manthan_client::types::ids::UserId::new_v7().to_string(), "object": "user", "email": "a@example.test", "display_name": "A", "role": "member", "status": "active",
                     "email_verified": true, "created_at": 1, "usage_today": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0},
                     "plan": {"id": manthan_client::types::ids::PlanId::new_v7().to_string(), "name": "free", "display_name": "Free", "rpm": 1, "tokens_per_day": 1, "concurrent_streams": 1, "max_context": 1, "max_output_tokens": 1, "allowed_models": [], "priority_max": "interactive"}}});
        match target {
            "/auth/login" => json_response(200, &tokens(1)),
            "/auth/refresh" => json_response(200, &tokens(2)),
            _ if headers.get("authorization").is_some_and(|v| v == "Bearer at1") => error(401, "access_token_expired", None),
            _ => json_response(200, &json!({"object": "list", "data": [], "has_more": false})),
        }
    })
    .await;
    let login = client.auth().login("a@example.test", "pw").await;
    assert!(login.is_ok(), "{login:?}");
    client.api_keys().list(&[]).await.unwrap();
    let seen: Vec<String> = stub
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(t, _)| t.clone())
        .collect();
    assert_eq!(
        seen,
        [
            "/auth/login",
            "/v1/me/api-keys",
            "/auth/refresh",
            "/v1/me/api-keys"
        ]
    );
}

#[tokio::test]
async fn call_by_operation_id_and_list_all() {
    let (client, stub) = serve(|target, _, _| {
        if target.contains("after=usr_2") {
            json_response(200, &json!({"object": "list", "data": [{"id": "usr_3"}], "has_more": false}))
        } else if target.starts_with("/admin/users") {
            json_response(200, &json!({"object": "list", "data": [{"id": "usr_1"}, {"id": "usr_2"}], "has_more": true, "last_id": "usr_2"}))
        } else {
            json_response(200, &json!({"id": "org_1"}))
        }
    })
    .await;
    let org = client
        .call("get_v1_orgs__org_id_", &[("org_id", "org 1")], &[], None)
        .await
        .unwrap();
    assert_eq!(org["id"], "org_1");
    assert!(
        client
            .call("get_v1_orgs__org_id_", &[], &[], None)
            .await
            .is_err()
    );
    let users: Vec<Value> = client
        .list_all("/admin/users", &[("limit", "2".into())])
        .await
        .unwrap();
    assert_eq!(users.len(), 3);
    let seen: Vec<String> = stub
        .seen
        .lock()
        .unwrap()
        .iter()
        .map(|(t, _)| t.clone())
        .collect();
    assert_eq!(seen[0], "/v1/orgs/org%201");
    assert!(
        !manthan_client::operation("get_auth_saml__provider__metadata")
            .unwrap()
            .available
    );
    assert!(
        manthan_client::operation("post_v1_chat_completions")
            .unwrap()
            .available
    );
}

#[tokio::test]
async fn configuration() {
    assert!(matches!(Client::builder().build(), Err(Error::Config(_))));
    assert!(matches!(
        Client::builder().base_url("ftp://x").build(),
        Err(Error::Config(_))
    ));
    let c = Client::builder()
        .base_url("http://h.test/v1/")
        .build()
        .unwrap();
    assert_eq!(c.base_url(), "http://h.test");
    assert_eq!(
        manthan_client::retry_delay(0, Some(Duration::from_secs(999))),
        Duration::from_secs(60)
    );
    assert!(manthan_client::retryable(503) && !manthan_client::retryable(501));
}
