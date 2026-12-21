//! The HTTP backends against a stub upstream.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use futures::{Stream, StreamExt, stream};
use manthan_backends::{
    Backend, BackendError, BackendHealth, BackendRequestCtx, LlamaServerBackend,
    OpenAiCompatBackend, backend_http_client,
};
use manthan_config::Secret;
use manthan_flags::testing::StaticFlags;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::ids::RequestId;
use manthan_protocol::openai::{ChatCompletionChunk, ChatCompletionRequest, EmbeddingRequest};
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const SENTINEL: &str = "SENTINEL_UPSTREAM";

type Reply = Box<dyn Fn(&str) -> Response + Send + Sync>;

/// Answers every request with `reply(path)` and records what it got.
struct Stub {
    url: url::Url,
    seen: Arc<Mutex<Vec<(String, String, Value)>>>,
}

impl Stub {
    async fn start(reply: impl Fn(&str) -> Response + Send + Sync + 'static) -> Self {
        let seen: Arc<Mutex<Vec<_>>> = Arc::default();
        let state: (_, Arc<Reply>) = (seen.clone(), Arc::new(Box::new(reply)));
        let app = Router::new().fallback(handle).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let url = url.parse().unwrap();
        Self { url, seen }
    }

    fn llama(&self) -> LlamaServerBackend {
        let key = Secret::new("sidecar-key".to_owned());
        LlamaServerBackend::new(self.url.clone(), key, backend_http_client().unwrap())
            .with_model("m", 2)
            .with_max_output_tokens(50)
    }

    fn remote(&self) -> OpenAiCompatBackend {
        let url = self.url.join("v1").unwrap();
        OpenAiCompatBackend::new(url, None, backend_http_client().unwrap()).with_model("m", 2)
    }

    fn last(&self) -> (String, String, Value) {
        self.seen.lock().unwrap().last().unwrap().clone()
    }
}

type Shared = (Arc<Mutex<Vec<(String, String, Value)>>>, Arc<Reply>);

async fn handle(State((seen, reply)): State<Shared>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let auth = request.headers().get("authorization");
    let auth = auth.map_or(String::new(), |v| v.to_str().unwrap().to_owned());
    let body = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .unwrap();
    let response = reply(&path);
    let body = serde_json::from_slice(&body).unwrap_or_default();
    seen.lock().unwrap().push((path, auth, body));
    response
}

fn text(status: u16, body: impl Into<Body>) -> Response {
    Response::builder()
        .status(status)
        .body(body.into())
        .unwrap()
}

fn chunk(delta: &Value) -> String {
    let chunk = json!({
        "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "/models/secret.gguf",
        "system_fingerprint": "b11146", "timings": {"predicted_ms": 1}, "__verbose": {"prompt": "p"},
        "choices": [{"index": 0, "delta": delta, "finish_reason": null, "tokens": [1]}],
    });
    format!("data: {chunk}\n\n")
}

fn ctx() -> BackendRequestCtx {
    BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_secs(30),
    }
}

fn chat() -> ChatCompletionRequest {
    let body = json!({"model": "alias", "messages": [{"role": "user", "content": "hi"}]});
    serde_json::from_value(body).unwrap()
}

async fn collect(backend: &dyn Backend) -> Vec<Result<ChatCompletionChunk, BackendError>> {
    backend
        .chat_stream(chat(), ctx())
        .await
        .unwrap()
        .collect()
        .await
}

/// An endless stream that sets `closed` when the server side drops it.
fn endless(closed: &Arc<AtomicBool>, every: Duration, part: String) -> Response {
    struct SetOnDrop(Arc<AtomicBool>);
    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let guard = SetOnDrop(closed.clone());
    let body = stream::unfold((guard, part), move |(guard, part)| async move {
        tokio::time::sleep(every).await;
        Some((
            Ok::<_, std::io::Error>(Bytes::from(part.clone())),
            (guard, part),
        ))
    });
    text(200, Body::from_stream(body))
}

async fn within_1s(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(1), "{what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn frames_are_rebuilt_from_typed_chunks() {
    let stub = Stub::start(|_| {
        let body = [
            ": \u{200b}comment\n\n".to_owned(),
            chunk(&json!({"role": "assistant", "content": null})),
            chunk(&json!({"content": "Hi", "secret": SENTINEL})),
            "data: [DONE]\n\n".to_owned(),
            chunk(&json!({"content": "after the end"})),
        ];
        text(200, body.concat())
    })
    .await;
    let chunks = collect(&stub.llama()).await;
    let chunks: Vec<Value> = chunks
        .into_iter()
        .map(|c| serde_json::to_value(c.unwrap()).unwrap())
        .collect();
    let expected = |delta: Value| {
        json!({
            "id": "c", "object": "chat.completion.chunk", "created": 1, "model": "m",
            "choices": [{"index": 0, "delta": delta, "logprobs": null, "finish_reason": null}],
        })
    };
    let expected = [
        expected(json!({"role": "assistant"})),
        expected(json!({"content": "Hi"})),
    ];
    assert_eq!(chunks, expected);

    let (path, auth, body) = stub.last();
    assert_eq!(
        (&*path, &*auth),
        ("/v1/chat/completions", "Bearer sidecar-key")
    );
    assert_eq!(body["n_predict"], 50);
    assert_eq!(body["model"], "m");
}

#[tokio::test]
async fn malformed_tool_arguments_pass_through_unchanged() {
    let call = |arguments: &str| {
        chunk(&json!({"tool_calls": [{"index": 0, "function": {"arguments": arguments}}]}))
    };
    let body = [
        call("{\"path\":\"a"),
        call("\\\n{{"),
        "data: [DONE]\n\n".to_owned(),
    ]
    .concat();
    let stub = Stub::start(move |_| text(200, body.clone())).await;
    let mut arguments = String::new();
    for chunk in collect(&stub.llama()).await {
        let calls = chunk.unwrap().choices.remove(0).delta.tool_calls.unwrap();
        arguments += &calls[0]
            .function
            .as_ref()
            .unwrap()
            .arguments
            .clone()
            .unwrap();
    }
    assert_eq!(arguments, "{\"path\":\"a\\\n{{");
}

#[tokio::test]
async fn malformed_backend_stream_yields_backend_error() {
    let good = chunk(&json!({"content": "x"}));
    let huge = format!("data: {}", "x".repeat(10 * 1024 * 1024));
    let llama_error = json!({"error": {"code": 500, "message": SENTINEL, "type": "server_error"}});
    for (name, tail) in [
        ("invalid JSON", format!("data: {{{SENTINEL}\n\n")),
        ("wrong shape", "data: [1]\n\n".to_owned()),
        ("10 MiB line", huge),
        ("no [DONE]", String::new()),
        (
            "error object",
            format!("data: {llama_error}\n\ndata: [DONE]\n\n"),
        ),
    ] {
        let body = good.clone() + &tail;
        let stub = Stub::start(move |_| text(200, body.clone())).await;
        let chunks = collect(&stub.llama()).await;
        assert_eq!(chunks.len(), 2, "{name}");
        assert!(chunks[0].is_ok(), "{name}");
        let error = chunks[1].as_ref().unwrap_err();
        assert!(
            matches!(error, BackendError::Upstream { .. }),
            "{name}: {error}"
        );
        assert!(!error.to_string().contains(SENTINEL), "{name}");
    }
}

#[tokio::test]
async fn upstream_errors_are_mapped_without_their_text() {
    for (status, error, expected) in [
        (500, json!({"message": SENTINEL}), "upstream error 500"),
        (401, json!({"message": SENTINEL}), "upstream error 401"),
        (302, json!({"message": SENTINEL}), "upstream error 302"),
        (503, json!({"message": SENTINEL}), "unavailable"),
        (504, json!({"message": SENTINEL}), "timeout"),
        (
            400,
            json!({"message": SENTINEL}),
            "bad request: the model server rejected",
        ),
        (
            400,
            json!({"message": SENTINEL, "type": "exceed_context_size_error",
                   "n_prompt_tokens": 900, "n_ctx": 512}),
            "bad request: the prompt has 900 tokens, but the model's context is 512",
        ),
    ] {
        let body = json!({"error": error}).to_string();
        let stub = Stub::start(move |_| text(status, body.clone())).await;
        let one = stub.llama().chat(chat(), ctx()).await.unwrap_err();
        let Err(streamed) = stub.llama().chat_stream(chat(), ctx()).await else {
            panic!("{status} must fail before the stream starts");
        };
        assert_eq!(one, streamed);
        assert!(one.to_string().starts_with(expected), "{status}: {one}");
        assert!(!format!("{one:?}").contains(SENTINEL));
        if let BackendError::BadRequest { code, .. } = one {
            let context = expected.contains("900");
            assert_eq!(code == ErrorCode::ContextLengthExceeded, context);
        }
    }
    let stub = Stub::start(|_| text(200, SENTINEL)).await;
    let error = stub.llama().chat(chat(), ctx()).await.unwrap_err();
    assert!(!format!("{error:?}").contains(SENTINEL));
}

#[tokio::test]
async fn an_unreachable_sidecar_is_unavailable_and_its_address_stays_private() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let url = format!("http://{address}").parse().unwrap();
    let key = Secret::new("k".to_owned());
    let backend = LlamaServerBackend::new(url, key, backend_http_client().unwrap());
    let error = backend.chat(chat(), ctx()).await.unwrap_err();
    assert!(matches!(error, BackendError::Unavailable { .. }), "{error}");
    let BackendHealth::Unhealthy(why) = backend.health().await else {
        panic!("must be unhealthy");
    };
    for text in [format!("{error:?}"), why] {
        assert!(
            !text.contains(&address.port().to_string()) && !text.contains("127."),
            "{text}"
        );
    }
}

/// Ways to end a stream early. The reader never polls it after the first chunk.
#[tokio::test]
async fn abandoning_a_stream_closes_the_upstream_request() {
    for way in ["drop", "cancel", "deadline"] {
        let closed = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicU32::new(1));
        let (flag, slots) = (closed.clone(), busy.clone());
        let stub = Stub::start(move |path| {
            if path == "/slots" {
                let busy = slots.load(Ordering::SeqCst) > 0;
                return text(200, json!([{"is_processing": busy}]).to_string());
            }
            endless(
                &flag,
                Duration::from_millis(5),
                chunk(&json!({"content": "x"})),
            )
        })
        .await;
        let backend = stub.llama();
        let mut ctx = ctx();
        if way == "deadline" {
            ctx.deadline = Instant::now() + Duration::from_millis(300);
        }
        let cancel = ctx.cancel.clone();
        let mut stream = backend.chat_stream(chat(), ctx).await.unwrap();
        assert!(stream.next().await.unwrap().is_ok());
        assert_eq!(backend.capacity().slots_busy, 1);
        assert!(!closed.load(Ordering::SeqCst));
        let mut held = Some(stream);
        match way {
            "drop" => drop(held.take()),
            "cancel" => cancel.cancel(),
            _ => {}
        }
        within_1s(way, || closed.load(Ordering::SeqCst)).await;

        // The slot counts as busy until the sidecar says it is free.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(backend.capacity().slots_busy, 1, "{way}");
        busy.store(0, Ordering::SeqCst);
        within_1s(way, || backend.capacity().slots_busy == 0).await;

        if let Some(stream) = held {
            let last = stream.collect::<Vec<_>>().await.pop().unwrap().unwrap_err();
            let timeout = way == "deadline";
            assert_eq!(
                last,
                if timeout {
                    BackendError::Timeout
                } else {
                    BackendError::Cancelled
                }
            );
        }
    }
}

#[tokio::test]
async fn a_silent_upstream_hits_the_idle_timeout() {
    let stub = Stub::start(|_| {
        let first = stream::iter([Ok::<_, std::io::Error>(chunk(&json!({"content": "x"})))]);
        let silent: std::pin::Pin<Box<dyn Stream<Item = _> + Send>> = Box::pin(stream::pending());
        text(200, Body::from_stream(first.chain(silent)))
    })
    .await;
    let flags = StaticFlags::with([("limits.upstream_idle_timeout", json!("1s"))]);
    let backend = stub.llama().with_flags(flags);
    let start = Instant::now();
    let chunks = collect(&backend).await;
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[1], Err(BackendError::Timeout));
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn single_answers_work_and_stop_on_cancel_and_deadline() {
    let stub = Stub::start(|path| {
        let usage = json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2});
        let body = match path {
            "/v1/chat/completions" => json!({
                "id": "c", "object": "chat.completion", "created": 1, "model": "x", "usage": usage,
                "choices": [{"index": 0, "finish_reason": "stop",
                             "message": {"role": "assistant", "content": "Hi"}}],
                "timings": {},
            }),
            "/v1/completions" => json!({
                "id": "c", "object": "text_completion", "created": 1, "model": "x",
                "choices": [{"index": 0, "text": "Hi", "finish_reason": "stop"}], "usage": usage,
            }),
            "/v1/embeddings" => json!({
                "object": "list", "model": "x", "usage": {"prompt_tokens": 1, "total_tokens": 1},
                "data": [{"object": "embedding", "index": 0, "embedding": [0.5, 1.0]}],
            }),
            "/tokenize" => json!({"tokens": [1, 2, 3], "count": 3}),
            "/health" => json!({"status": "ok"}),
            _ => return text(404, ""),
        };
        text(200, body.to_string())
    })
    .await;
    let remote = stub.remote();
    let backends: [&dyn Backend; 2] = [&stub.llama(), &remote];
    for backend in backends {
        let answer = backend.chat(chat(), ctx()).await.unwrap();
        assert_eq!(answer.choices[0].message.content.as_deref(), Some("Hi"));
        assert_eq!((&*answer.model, answer.extra.len()), ("m", 0));
        let prompt = serde_json::from_value(json!({"model": "a", "prompt": "p"})).unwrap();
        let answer = backend.completion(prompt, ctx()).await.unwrap();
        assert_eq!(answer.choices[0].text, "Hi");
        let req: EmbeddingRequest =
            serde_json::from_value(json!({"model": "a", "input": "p"})).unwrap();
        let answer = backend.embed(req, ctx()).await.unwrap();
        assert_eq!((answer.data.len(), &*answer.model), (1, "m"));
        assert_eq!(backend.count_tokens("abc").await, Ok(3));
        assert_eq!(backend.capacity().slots_busy, 0);
    }
    assert_eq!(stub.llama().health().await, BackendHealth::Ready);
    assert!(matches!(remote.health().await, BackendHealth::Unhealthy(_)));

    let silent = Stub::start(|_| {
        let body = stream::pending::<Result<Bytes, std::io::Error>>();
        text(200, Body::from_stream(body))
    })
    .await;
    let mut late = ctx();
    late.deadline = Instant::now() + Duration::from_millis(50);
    let result = silent.remote().chat(chat(), late).await;
    assert_eq!(result, Err(BackendError::Timeout));
    let gone = ctx();
    gone.cancel.cancel();
    assert_eq!(
        silent.remote().chat(chat(), gone).await,
        Err(BackendError::Cancelled)
    );
}

#[tokio::test]
async fn a_remote_without_tokenizer_gets_an_estimate() {
    let stub = Stub::start(|_| text(404, "")).await;
    let remote = stub.remote();
    for _ in 0..3 {
        assert_eq!(remote.count_tokens("1234567").await, Ok(3));
    }
    assert_eq!(stub.seen.lock().unwrap().len(), 1, "asked once");
    let (path, auth, _) = stub.last();
    assert_eq!((&*path, &*auth), ("/tokenize", ""));
}
