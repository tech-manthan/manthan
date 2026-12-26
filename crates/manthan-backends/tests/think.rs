//! Thinking blocks left in `content` by engines without a reasoning parser, against recorded
//! vLLM answers (`tests/fixtures/engines`).

use futures::StreamExt as _;
use manthan_backends::BackendError;
use manthan_backends::think::{split_completion, split_stream, split_text};
use manthan_protocol::openai::{ChatCompletion, ChatCompletionChunk, FinishReason};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/engines/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(path).unwrap()
}

fn completion(name: &str) -> ChatCompletion {
    serde_json::from_str(&fixture(name)).unwrap()
}

fn chunks(name: &str) -> Vec<ChatCompletionChunk> {
    fixture(name)
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .filter(|d| *d != "[DONE]")
        .map(|d| serde_json::from_str(d).unwrap())
        .collect()
}

/// Streams `chunks` through the splitter: `(reasoning, content, finish)`.
async fn streamed(chunks: Vec<ChatCompletionChunk>) -> (String, String, Option<FinishReason>) {
    let input = futures::stream::iter(chunks.into_iter().map(Ok::<_, BackendError>)).boxed();
    let (mut reasoning, mut content, mut finish) = (String::new(), String::new(), None);
    for chunk in split_stream(input).collect::<Vec<_>>().await {
        for choice in chunk.unwrap().choices {
            reasoning.push_str(
                choice
                    .delta
                    .reasoning_content
                    .as_deref()
                    .unwrap_or_default(),
            );
            content.push_str(choice.delta.content.as_deref().unwrap_or_default());
            finish = finish.or(choice.finish_reason);
        }
    }
    (reasoning, content, finish)
}

#[test]
fn whole_answer_is_split() {
    let mut answer = completion("vllm_qwen3_think.json");
    assert!(split_completion(&mut answer));
    let message = &answer.choices[0].message;
    assert_eq!(
        message.reasoning_content.as_deref(),
        Some("The user greets me. I should answer briefly.")
    );
    assert_eq!(
        message.content.as_deref(),
        Some("Hello! How can I help you today?")
    );
}

#[test]
fn unclosed_block_at_length_limit_is_all_reasoning() {
    let mut answer = completion("vllm_qwen3_think_length.json");
    assert!(split_completion(&mut answer));
    let message = &answer.choices[0].message;
    assert!(
        message
            .reasoning_content
            .as_deref()
            .unwrap()
            .starts_with("Let me work through 17 times 23.")
    );
    assert_eq!(message.content, None);
    assert_eq!(answer.choices[0].finish_reason, Some(FinishReason::Length));
}

#[test]
fn answer_with_reasoning_content_is_left_alone() {
    let mut answer = completion("vllm_qwen3_reasoning_parser.json");
    let before = answer.clone();
    assert!(!split_completion(&mut answer));
    assert_eq!(answer, before);
}

#[test]
fn only_a_leading_block_counts() {
    assert_eq!(split_text("Use <think> tags like this."), None);
    assert_eq!(
        split_text("  \n<think>a</think>b"),
        Some(("a".to_owned(), Some("b".to_owned())))
    );
    assert_eq!(split_text("<think>a</think>"), Some(("a".to_owned(), None)));
}

#[tokio::test]
async fn stream_with_tags_split_across_chunks() {
    let (reasoning, content, finish) = streamed(chunks("vllm_qwen3_think_stream.sse")).await;
    assert_eq!(reasoning, "The user greets me.");
    assert_eq!(content, "Hello! How can I help?");
    assert_eq!(finish, Some(FinishReason::Stop));
}

#[tokio::test]
async fn unclosed_stream_keeps_held_text_as_reasoning() {
    let (reasoning, content, finish) = streamed(chunks("vllm_qwen3_think_length_stream.sse")).await;
    assert_eq!(reasoning, "Counting... 1, 2, 3, </thi");
    assert_eq!(content, "");
    assert_eq!(finish, Some(FinishReason::Length));
}

#[tokio::test]
async fn stream_without_a_block_passes_through() {
    let input = chunks("vllm_hermes_stream.sse");
    let expected: String = input
        .iter()
        .flat_map(|c| c.choices.iter())
        .filter_map(|c| c.delta.content.clone())
        .collect();
    let (reasoning, content, _) = streamed(input).await;
    assert_eq!(reasoning, "");
    assert_eq!(content, expected);
}

#[tokio::test]
async fn stream_ending_without_finish_reason_flushes() {
    let mut input = chunks("vllm_qwen3_think_length_stream.sse");
    input.pop();
    let (reasoning, _, finish) = streamed(input).await;
    assert_eq!(reasoning, "Counting... 1, 2, 3, </thi");
    assert_eq!(finish, None);
}
