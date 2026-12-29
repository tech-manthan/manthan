//! Embeddings through the OpenAI-format endpoint against a local mock server: the request
//! shape, answers out of order, malformed answers, errors, and providers without embeddings.

mod support;

use manthan_providers::{ProviderError, build};
use pretty_assertions::assert_eq;
use serde_json::json;
use support::{MockServer, Reply, config, key};

fn inputs(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|t| (*t).to_owned()).collect()
}

#[tokio::test]
async fn embeddings_are_requested_and_returned_in_input_order() {
    let answer = json!({
        "object": "list",
        "data": [
            {"object": "embedding", "index": 1, "embedding": [0.5, -0.25]},
            {"object": "embedding", "index": 0, "embedding": [1.0, 0.0]},
        ],
        "model": "embed-small",
        "usage": {"prompt_tokens": 4, "total_tokens": 4},
    });
    let server = MockServer::start(vec![Reply::json(200, &answer.to_string())]).await;
    let provider = build(
        "srv",
        &config("openai-compatible", &server, json!({})),
        &key("k"),
    )
    .unwrap();
    let got = provider
        .embed("embed-small", &inputs(&["first", "second"]))
        .await
        .unwrap();
    assert_eq!(got, vec![vec![1.0, 0.0], vec![0.5, -0.25]]);
    let sent = &server.requests()[0];
    assert_eq!(sent.path, "/v1/embeddings");
    assert_eq!(sent.body["model"], "embed-small");
    assert_eq!(sent.body["input"], json!(["first", "second"]));
    assert_eq!(sent.body["encoding_format"], "float");
}

#[tokio::test]
async fn no_inputs_means_no_request() {
    let server = MockServer::start(vec![]).await;
    let provider = build(
        "srv",
        &config("openai-compatible", &server, json!({})),
        &key("k"),
    )
    .unwrap();
    assert_eq!(
        provider.embed("m", &[]).await.unwrap(),
        Vec::<Vec<f32>>::new()
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn malformed_answers_are_protocol_errors() {
    let cases = [
        json!({"nothing": []}),
        json!({"data": []}),
        json!({"data": [{"index": 0}]}),
        json!({"data": [{"index": 0, "embedding": []}]}),
        json!({"data": [{"index": 0, "embedding": ["x"]}]}),
        json!({"data": [{"index": 3, "embedding": [1.0]}]}),
        json!({"data": [{"index": 0, "embedding": [1.0]}, {"index": 0, "embedding": [2.0]}]}),
    ];
    for case in cases {
        let server = MockServer::start(vec![Reply::json(200, &case.to_string())]).await;
        let provider = build(
            "srv",
            &config("openai-compatible", &server, json!({"max_retries": 0})),
            &key("k"),
        )
        .unwrap();
        let n = case["data"].as_array().map_or(1, |d| d.len().max(1));
        let texts: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let err = provider.embed("m", &texts).await.unwrap_err();
        assert!(matches!(err, ProviderError::Protocol(_)), "{case}: {err:?}");
    }
}

#[tokio::test]
async fn server_errors_map_like_chat_errors() {
    let server = MockServer::start(vec![Reply::json(
        404,
        &json!({"error": {"message": "model embed-x not found", "type": "invalid_request_error", "code": "model_not_found"}}).to_string(),
    )])
    .await;
    let provider = build(
        "srv",
        &config("openai-compatible", &server, json!({"max_retries": 0})),
        &key("k"),
    )
    .unwrap();
    let err = provider
        .embed("embed-x", &inputs(&["a"]))
        .await
        .unwrap_err();
    assert!(
        !matches!(err, ProviderError::Protocol(_)),
        "an HTTP error is not a protocol error: {err:?}"
    );
}

#[tokio::test]
async fn providers_without_embeddings_say_so() {
    let server = MockServer::start(vec![]).await;
    let provider = build("a", &config("anthropic", &server, json!({})), &key("sk")).unwrap();
    let err = provider.embed("m", &inputs(&["a"])).await.unwrap_err();
    assert!(matches!(err, ProviderError::Unsupported(_)), "{err:?}");
    assert!(server.requests().is_empty());
}
