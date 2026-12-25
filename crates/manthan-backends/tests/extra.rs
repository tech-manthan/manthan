//! Rerank and transcription through the HTTP backends, against a stub upstream.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use manthan_backends::{
    Backend, BackendError, BackendHealth, BackendRequestCtx, LlamaServerBackend,
    OpenAiCompatBackend, TranscriptionJob, WhisperBackend, backend_http_client,
};
use manthan_config::Secret;
use manthan_protocol::ids::RequestId;
use manthan_protocol::openai::audio::TranscriptionFormat;
use manthan_protocol::openai::rerank::RerankRequest;
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

type Seen = Arc<Mutex<Vec<(String, String, Vec<u8>)>>>;
type Reply = Arc<dyn Fn(&str) -> (u16, Value) + Send + Sync>;

/// Records path, content type and raw body; answers `reply(path)`.
async fn stub(reply: impl Fn(&str) -> (u16, Value) + Send + Sync + 'static) -> (url::Url, Seen) {
    let seen: Seen = Arc::default();
    let state: (Seen, Reply) = (seen.clone(), Arc::new(reply));
    let app = Router::new().fallback(handle).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url.parse().unwrap(), seen)
}

async fn handle(State((seen, reply)): State<(Seen, Reply)>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let kind = request
        .headers()
        .get("content-type")
        .map_or(String::new(), |v| v.to_str().unwrap().to_owned());
    let body = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .unwrap();
    seen.lock()
        .unwrap()
        .push((path.clone(), kind, body.to_vec()));
    let (status, body) = reply(&path);
    Response::builder()
        .status(status)
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn ctx() -> BackendRequestCtx {
    BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_secs(30),
    }
}

fn rerank_request() -> RerankRequest {
    serde_json::from_value(json!({
        "model": "alias", "query": "giant panda",
        "documents": ["hello", "The giant panda is a bear", "Paris"],
        "top_n": 1, "return_documents": true,
    }))
    .unwrap()
}

fn job() -> TranscriptionJob {
    TranscriptionJob {
        audio: bytes::Bytes::from_static(b"RIFF....WAVEfmt "),
        filename: "../../etc/audio\"x.wav".to_owned(),
        media_type: "audio/wav".to_owned(),
        language: Some("en".to_owned()),
        prompt: Some("Manthan".to_owned()),
        temperature: Some(0.0),
        format: TranscriptionFormat::Srt,
    }
}

#[tokio::test]
async fn rerank_asks_for_every_score_and_checks_the_indexes() {
    let (url, seen) = stub(|path| match path {
        // llama-server's shape: no id, prompt and total tokens.
        "/v1/rerank" => (
            200,
            json!({"model": "/models/secret.gguf", "object": "list",
                   "usage": {"prompt_tokens": 40, "total_tokens": 40},
                   "results": [{"index": 1, "relevance_score": 0.9},
                               {"index": 0, "relevance_score": 0.1},
                               {"index": 2, "relevance_score": -3.5}]}),
        ),
        // vLLM's shape, with documents and an id.
        "/remote/rerank" => (
            200,
            json!({"id": "x", "model": "m", "usage": {"total_tokens": 7},
                   "results": [{"index": 1, "relevance_score": 0.5,
                                "document": {"text": "The giant panda is a bear"}}]}),
        ),
        _ => (404, json!({})),
    })
    .await;
    let http = backend_http_client().unwrap();
    let key = Secret::new("k".to_owned());
    let llama = LlamaServerBackend::new(url.clone(), key, http.clone()).with_model("rr", 1);
    let answer = llama.rerank(rerank_request(), ctx()).await.unwrap();
    assert_eq!(answer.model, "rr");
    assert_eq!(answer.results.len(), 3, "every score, the gateway cuts");
    assert_eq!(answer.usage.total_tokens, 40);
    let (path, kind, body) = seen.lock().unwrap().last().unwrap().clone();
    assert_eq!(
        (path.as_str(), kind.as_str()),
        ("/v1/rerank", "application/json")
    );
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["model"], "rr");
    assert_eq!(body["top_n"], 3);
    assert_eq!(body["return_documents"], false);

    let remote =
        OpenAiCompatBackend::new(url.join("remote").unwrap(), None, http).with_model("rr", 1);
    let answer = remote.rerank(rerank_request(), ctx()).await.unwrap();
    assert_eq!(answer.results[0].index, 1);
    assert_eq!(
        answer.results[0].document, None,
        "upstream text is not relayed"
    );
    assert_eq!(answer.usage.total_tokens, 7);
}

#[tokio::test]
async fn a_rerank_index_outside_the_documents_is_a_protocol_error() {
    let (url, _) = stub(|_| {
        (
            200,
            json!({"results": [{"index": 9, "relevance_score": 0.5}]}),
        )
    })
    .await;
    let remote = OpenAiCompatBackend::new(url, None, backend_http_client().unwrap());
    let error = remote.rerank(rerank_request(), ctx()).await.unwrap_err();
    assert!(
        matches!(error, BackendError::Upstream { status: 502, .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn transcription_posts_a_form_and_always_asks_for_verbose_json() {
    let (url, seen) = stub(|path| match path {
        "/v1/audio/transcriptions" | "/remote/audio/transcriptions" => (
            200,
            json!({"task": "transcribe", "language": "english", "duration": 3.2,
                   "text": " Hello there.\n",
                   "segments": [{"id": 0, "start": 0.0, "end": 3.2, "text": " Hello there.",
                                 "tokens": [1, 2]}],
                   "language_probabilities": {"en": 0.9}}),
        ),
        "/health" => (200, json!({"status": "ok"})),
        _ => (404, json!({})),
    })
    .await;
    let http = backend_http_client().unwrap();
    let whisper = WhisperBackend::new(url.clone(), http.clone()).with_model("whisper");
    let remote = OpenAiCompatBackend::new(url.join("remote").unwrap(), None, http);
    let backends: [&dyn Backend; 2] = [&whisper, &remote];
    for backend in backends {
        let answer = backend.transcribe(job(), ctx()).await.unwrap();
        assert_eq!(answer.text, "Hello there.");
        assert_eq!(answer.language.as_deref(), Some("english"));
        assert_eq!(answer.duration, Some(3.2));
        assert_eq!(answer.segments.unwrap()[0].end, 3.2);
        let (_, kind, body) = seen.lock().unwrap().last().unwrap().clone();
        assert!(
            kind.starts_with("multipart/form-data; boundary=manthan-"),
            "{kind}"
        );
        let body = String::from_utf8_lossy(&body).to_string();
        assert!(
            body.contains("name=\"response_format\"\r\n\r\nverbose_json\r\n"),
            "{body}"
        );
        assert!(body.contains("name=\"language\"\r\n\r\nen\r\n"));
        assert!(
            body.contains("filename=\"....etcaudiox.wav\""),
            "the name is sanitised"
        );
        assert!(body.contains("RIFF....WAVEfmt "));
    }
    assert_eq!(whisper.health().await, BackendHealth::Ready);
    assert_eq!(whisper.capacity().slots_total, 1);
    assert!(
        whisper
            .chat(
                serde_json::from_value(json!({"model": "m",
        "messages": [{"role": "user", "content": "hi"}]}))
                .unwrap(),
                ctx()
            )
            .await
            .is_err()
    );
}
