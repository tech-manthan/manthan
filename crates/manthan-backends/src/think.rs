//! Thinking text that an engine left inside `content`, moved to `reasoning_content` (flag
//! `api.think_tag_split`).
//!
//! llama-server separates a thinking model's `<think>…</think>` block itself. vLLM and SGLang do
//! so only when started with a reasoning parser (`--reasoning-parser qwen3`, `deepseek_r1`, …);
//! without one the block arrives at the start of `content`. Only a block that opens the answer is
//! moved (leading whitespace allowed); an answer that already carries `reasoning_content` is left
//! as it is. A block that never closes (the answer hit its length limit while thinking) is all
//! reasoning, with no content.

use std::collections::{HashMap, VecDeque};

use futures::StreamExt as _;
use futures::stream::BoxStream;
use manthan_protocol::openai::{ChatCompletion, ChatCompletionChunk, ChatDelta, ChunkChoice};

use crate::BackendError;

const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

/// Splits `text` into `(reasoning, content)` when it starts with a thinking block.
#[must_use]
pub fn split_text(text: &str) -> Option<(String, Option<String>)> {
    let rest = text.trim_start().strip_prefix(OPEN)?;
    Some(match rest.find(CLOSE) {
        Some(end) => {
            let content = rest[end + CLOSE.len()..].trim_start();
            (
                rest[..end].trim().to_owned(),
                (!content.is_empty()).then(|| content.to_owned()),
            )
        }
        None => (rest.trim_start().to_owned(), None),
    })
}

/// Rewrites a whole answer. `true` = a thinking block was moved.
pub fn split_completion(answer: &mut ChatCompletion) -> bool {
    let mut changed = false;
    for choice in &mut answer.choices {
        let message = &mut choice.message;
        if message
            .reasoning_content
            .as_deref()
            .is_some_and(|r| !r.is_empty())
        {
            continue;
        }
        let Some((reasoning, content)) = message.content.as_deref().and_then(split_text) else {
            continue;
        };
        message.reasoning_content = Some(reasoning);
        message.content = content;
        changed = true;
    }
    changed
}

/// Where one choice of a stream is.
#[derive(Debug)]
enum Phase {
    /// Not yet known whether the answer opens with a thinking block; holds what came so far.
    Start(String),
    /// Inside the block; holds a tail that may be the start of the closing tag, and whether any
    /// thinking text was sent yet (whitespace before it is dropped).
    Thinking(String, bool),
    /// Just after the block: whitespace before the answer is dropped.
    After,
    /// Nothing more to change.
    Pass,
}

#[derive(Default)]
struct Splitter {
    phases: HashMap<u32, Phase>,
    head: Option<ChatCompletionChunk>,
}

/// Longest end of `text` that is a start of `tag` (a tag split across chunks).
fn partial_tail(text: &str, tag: &str) -> usize {
    (1..tag.len().min(text.len() + 1))
        .rev()
        .find(|&n| {
            text.is_char_boundary(text.len() - n) && tag.starts_with(&text[text.len() - n..])
        })
        .unwrap_or(0)
}

impl Splitter {
    /// Feeds one piece of `content`; returns `(reasoning, content)` to send now.
    fn feed(phase: &mut Phase, piece: &str) -> (String, String) {
        let (mut reasoning, mut content) = (String::new(), String::new());
        let mut piece = piece.to_owned();
        loop {
            match phase {
                Phase::Pass => {
                    content.push_str(&piece);
                    break;
                }
                Phase::After => {
                    let rest = piece.trim_start();
                    if rest.is_empty() {
                        break;
                    }
                    content.push_str(rest);
                    *phase = Phase::Pass;
                    break;
                }
                Phase::Start(held) => {
                    held.push_str(&piece);
                    let trimmed = held.trim_start();
                    if let Some(rest) = trimmed.strip_prefix(OPEN) {
                        piece = rest.trim_start().to_owned();
                        *phase = Phase::Thinking(String::new(), false);
                        continue;
                    }
                    if !OPEN.starts_with(trimmed) {
                        content.push_str(held);
                        *phase = Phase::Pass;
                    }
                    break;
                }
                Phase::Thinking(held, started) => {
                    held.push_str(&piece);
                    if !*started {
                        let rest = held.trim_start().to_owned();
                        *held = rest;
                        *started = !held.is_empty();
                    }
                    if let Some(end) = held.find(CLOSE) {
                        reasoning.push_str(&held[..end]);
                        piece = held[end + CLOSE.len()..].to_owned();
                        *phase = Phase::After;
                        continue;
                    }
                    let keep = partial_tail(held, CLOSE);
                    let cut = held.len() - keep;
                    reasoning.push_str(&held[..cut]);
                    *held = held[cut..].to_owned();
                    break;
                }
            }
        }
        (reasoning, content)
    }

    /// What a choice still holds when it ends: `(reasoning, content)`.
    fn flush(phase: &mut Phase) -> (String, String) {
        let out = match phase {
            Phase::Start(held) => (String::new(), std::mem::take(held)),
            Phase::Thinking(held, _) => (std::mem::take(held), String::new()),
            Phase::After | Phase::Pass => (String::new(), String::new()),
        };
        *phase = Phase::Pass;
        out
    }

    fn set(delta: &mut ChatDelta, reasoning: String, content: String) {
        if !reasoning.is_empty() {
            match &mut delta.reasoning_content {
                Some(r) => r.push_str(&reasoning),
                None => delta.reasoning_content = Some(reasoning),
            }
        }
        delta.content = (!content.is_empty()).then_some(content);
    }

    fn push(&mut self, mut chunk: ChatCompletionChunk) -> ChatCompletionChunk {
        if self.head.is_none() {
            let mut head = chunk.clone();
            head.choices.clear();
            head.usage = None;
            self.head = Some(head);
        }
        for choice in &mut chunk.choices {
            let phase = self
                .phases
                .entry(choice.index)
                .or_insert_with(|| Phase::Start(String::new()));
            if matches!(phase, Phase::Start(held) if held.is_empty())
                && choice
                    .delta
                    .reasoning_content
                    .as_deref()
                    .is_some_and(|r| !r.is_empty())
            {
                // The engine separates thinking itself.
                *phase = Phase::Pass;
            }
            if !matches!(phase, Phase::Pass)
                && let Some(piece) = choice.delta.content.take()
            {
                let (reasoning, content) = Self::feed(phase, &piece);
                Self::set(&mut choice.delta, reasoning, content);
            }
            if choice.finish_reason.is_some() {
                let (reasoning, content) = Self::flush(phase);
                let mut content_now = choice.delta.content.take().unwrap_or_default();
                content_now.insert_str(0, &content);
                Self::set(&mut choice.delta, reasoning, content_now);
            }
        }
        chunk
    }

    /// Text still held when the stream ended without a finish reason.
    fn finish(&mut self) -> Option<ChatCompletionChunk> {
        let mut head = self.head.clone()?;
        let mut indexes: Vec<_> = self.phases.keys().copied().collect();
        indexes.sort_unstable();
        for index in indexes {
            let Some(phase) = self.phases.get_mut(&index) else {
                continue;
            };
            let (reasoning, content) = Self::flush(phase);
            if reasoning.is_empty() && content.is_empty() {
                continue;
            }
            let mut delta = ChatDelta::default();
            Self::set(&mut delta, reasoning, content);
            head.choices.push(ChunkChoice {
                index,
                delta,
                logprobs: None,
                finish_reason: None,
                extra: manthan_protocol::ExtraFields::new(),
            });
        }
        (!head.choices.is_empty()).then_some(head)
    }
}

type Chunks = BoxStream<'static, Result<ChatCompletionChunk, BackendError>>;

/// [`split_completion`] for a stream; tags split across chunks are recognised.
pub fn split_stream(stream: Chunks) -> Chunks {
    let state = (stream, Splitter::default(), VecDeque::new(), false);
    futures::stream::unfold(
        state,
        |(mut stream, mut splitter, mut queue, mut ended)| async move {
            loop {
                if let Some(item) = queue.pop_front() {
                    return Some((item, (stream, splitter, queue, ended)));
                }
                if ended {
                    return None;
                }
                match stream.next().await {
                    Some(Ok(chunk)) => queue.push_back(Ok(splitter.push(chunk))),
                    Some(Err(error)) => {
                        queue.push_back(Err(error));
                        ended = true;
                    }
                    None => {
                        queue.extend(splitter.finish().map(Ok));
                        ended = true;
                    }
                }
            }
        },
    )
    .boxed()
}
