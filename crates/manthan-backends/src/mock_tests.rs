use manthan_protocol::ids::RequestId;
use pretty_assertions::assert_eq;
use serde_json::json;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::*;

fn ctx() -> BackendRequestCtx {
    BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_mins(1),
    }
}

fn chat(extra: &serde_json::Value) -> ChatCompletionRequest {
    let mut body = json!({"model": "m", "messages": [{"role": "user", "content": "hi there"}]});
    let fields = extra.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(fields);
    serde_json::from_value(body).unwrap()
}

fn mock(change: impl FnOnce(&mut MockBehaviour)) -> MockBackend {
    let mut behaviour = MockBehaviour {
        tokens: ["a", "b", "c"].map(str::to_owned).to_vec(),
        ..MockBehaviour::default()
    };
    change(&mut behaviour);
    MockBackend::with("m", behaviour)
}

type Chunks = Vec<Result<ChatCompletionChunk, BackendError>>;

async fn collect(m: &MockBackend, req: ChatCompletionRequest, ctx: BackendRequestCtx) -> Chunks {
    m.chat_stream(req, ctx).await.unwrap().collect().await
}

fn content(chunks: &Chunks) -> String {
    let choices = chunks.iter().flatten().flat_map(|c| &c.choices);
    choices.filter_map(|c| c.delta.content.clone()).collect()
}

#[tokio::test]
async fn stream_follows_the_openai_chunk_rules() {
    let m = mock(|_| {});
    let req = chat(&json!({"stream_options": {"include_usage": true}}));
    let chunks = collect(&m, req, ctx()).await;
    assert_eq!(content(&chunks), "abc");
    let chunks: Vec<_> = chunks.into_iter().map(Result::unwrap).collect();
    assert_eq!(chunks.len(), 5);
    let role = chunks[0].choices[0].delta.role.as_deref();
    assert_eq!(role, Some("assistant"));
    assert_eq!(chunks[0].usage, Some(None));
    assert_eq!(chunks[3].choices[0].finish_reason, Some(FinishReason::Stop));
    assert_eq!(chunks[4].choices, []);
    let usage = chunks[4].usage.clone().unwrap().unwrap();
    assert_eq!(usage.completion_tokens, 3);

    let plain = collect(&m, chat(&json!({})), ctx()).await;
    assert_eq!(plain.len(), 4);
    assert!(plain.iter().flatten().all(|c| c.usage.is_none()));
}

#[tokio::test]
async fn max_tokens_cuts_the_answer() {
    let m = mock(|_| {});
    let done = m
        .chat(chat(&json!({"max_tokens": 2})), ctx())
        .await
        .unwrap();
    assert_eq!(done.choices[0].message.content.as_deref(), Some("ab"));
    assert_eq!(done.choices[0].finish_reason, Some(FinishReason::Length));
    assert_eq!(done.usage.unwrap().completion_tokens, 2);
}

#[tokio::test]
async fn malformed_tool_arguments_survive_streaming() {
    let bad = r#"{"path": "/tmp/é"#;
    let m = mock(|b| {
        b.tool_calls = vec![MockToolCall {
            name: "read".to_owned(),
            arguments: bad.to_owned(),
        }];
    });
    let tools = json!({"tools": [{"type": "function", "function": {"name": "read"}}]});
    let chunks = collect(&m, chat(&tools), ctx()).await;
    let deltas: Vec<ToolCallDelta> = chunks
        .iter()
        .flatten()
        .filter_map(|c| c.choices[0].delta.tool_calls.clone())
        .flatten()
        .collect();
    assert!(deltas[0].id.is_some() && deltas[1].id.is_none());
    let joined: String = deltas
        .into_iter()
        .filter_map(|d| d.function?.arguments)
        .collect();
    assert_eq!(joined, bad);

    let whole = m.chat(chat(&tools), ctx()).await.unwrap();
    let choice = &whole.choices[0];
    assert_eq!(choice.finish_reason, Some(FinishReason::ToolCalls));
    let calls = choice.message.tool_calls.as_ref().unwrap();
    assert_eq!(calls[0].function.arguments, bad);
    // Without tools in the request there is nothing to call.
    assert_eq!(content(&collect(&m, chat(&json!({})), ctx()).await), "abc");
}

#[tokio::test]
async fn failures_come_before_or_after_the_first_token() {
    let fail = |after_tokens| {
        move |b: &mut MockBehaviour| {
            b.failure = Some(MockFailure {
                after_tokens,
                error: BackendError::Timeout,
            });
        }
    };
    let early = mock(fail(0)).chat_stream(chat(&json!({})), ctx()).await;
    assert_eq!(early.err(), Some(BackendError::Timeout));
    let m = mock(fail(2));
    let late = collect(&m, chat(&json!({})), ctx()).await;
    assert_eq!(content(&late), "ab");
    assert_eq!(late.len(), 3);
    assert_eq!(late[2], Err(BackendError::Timeout));
    let whole = m.chat(chat(&json!({})), ctx()).await;
    assert_eq!(whole, Err(BackendError::Timeout));
}

#[tokio::test(start_paused = true)]
async fn cancel_deadline_and_drop_end_the_stream() {
    let m = mock(|b| b.latency = Duration::from_secs(1));
    let started = Instant::now();
    let cancelled = ctx();
    let mut stream = m
        .chat_stream(chat(&json!({})), cancelled.clone())
        .await
        .unwrap();
    assert!(stream.next().await.unwrap().is_ok());
    assert_eq!(started.elapsed(), Duration::from_secs(1));
    assert_eq!(m.capacity().slots_busy, 1);
    cancelled.cancel.cancel();
    let next = stream.next().await;
    assert_eq!(next, Some(Err(BackendError::Cancelled)));
    assert_eq!(stream.next().await, None);

    let short = BackendRequestCtx {
        deadline: Instant::now() + Duration::from_millis(1500),
        ..ctx()
    };
    let chunks = collect(&m, chat(&json!({})), short).await;
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[1], Err(BackendError::Timeout));

    drop(stream);
    let mut stream = m.chat_stream(chat(&json!({})), ctx()).await.unwrap();
    stream.next().await;
    assert_eq!(m.capacity().slots_busy, 1);
    drop(stream);
    assert_eq!(m.capacity().slots_busy, 0);
}

#[tokio::test]
async fn completions_and_embeddings_are_deterministic() {
    let m = mock(|_| {});
    let body = json!({"model": "m", "prompt": "one two", "max_tokens": 2});
    let req: CompletionRequest = serde_json::from_value(body).unwrap();
    let whole = m.completion(req.clone(), ctx()).await.unwrap();
    assert_eq!(whole.choices[0].text, "ab");
    assert_eq!(whole.usage.unwrap().prompt_tokens, 2);
    let chunks: Vec<_> = m
        .completion_stream(req, ctx())
        .await
        .unwrap()
        .collect()
        .await;
    assert_eq!(chunks.len(), 3);

    let body = json!({"model": "m", "input": ["x", "y", "x"]});
    let req: EmbeddingRequest = serde_json::from_value(body).unwrap();
    let data = m.embed(req, ctx()).await.unwrap().data;
    assert_eq!(data[0].embedding, data[2].embedding);
    assert_ne!(data[0].embedding, data[1].embedding);
}
