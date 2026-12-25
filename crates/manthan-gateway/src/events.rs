//! Named SSE events (`event: <name>`) for the Responses and Messages streams: a chat chunk stream
//! goes through a [`Translate`] and comes out as batches of frames that [`crate::sse::respond`]
//! writes as they are.

use std::collections::VecDeque;
use std::marker::PhantomData;

use futures::StreamExt as _;
use futures::stream::BoxStream;
use manthan_backends::BackendError;
use manthan_protocol::openai::{ChatCompletionChunk, Usage};
use manthan_protocol::sse::SseFrame;
use serde_json::Value;

use crate::error::ApiError;
use crate::sse::{Chunk, Fixed};

/// The error event of one API.
pub(crate) trait Dialect: Send + Sync + 'static {
    /// The frame of a mid-stream error.
    fn error(error: &ApiError) -> SseFrame;
}

/// Frames made from one chat chunk (or from the end of the stream).
pub(crate) struct Events<D> {
    pub(crate) frames: Vec<SseFrame>,
    pub(crate) usage: Option<Usage>,
    pub(crate) text: String,
    pub(crate) ident: (String, i64),
    dialect: PhantomData<fn() -> D>,
}

impl<D> serde::Serialize for Events<D> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_unit()
    }
}

impl<D: Dialect> Chunk for Events<D> {
    fn fix(&mut self, _fixed: &Fixed) -> bool {
        true
    }
    fn usage(&self) -> Option<&Usage> {
        self.usage.as_ref()
    }
    fn hide_cached(&mut self) {}
    fn text(&self) -> String {
        self.text.clone()
    }
    fn ident(&self) -> (String, i64) {
        self.ident.clone()
    }
    fn frames(&self, _fixed: &Fixed) -> Vec<SseFrame> {
        self.frames.clone()
    }
    fn done_frame() -> Option<SseFrame> {
        None
    }
    fn error_frame(error: &ApiError) -> SseFrame {
        D::error(error)
    }
}

/// A named event frame.
pub(crate) fn event(name: &str, data: &Value) -> SseFrame {
    SseFrame::Event {
        name: name.to_owned(),
        data: serde_json::to_string(data).unwrap_or_default(),
    }
}

/// Turns chat chunks into the events of another API.
pub(crate) trait Translate: Send + 'static {
    /// The events of one chunk.
    fn chunk(&mut self, chunk: &ChatCompletionChunk) -> Vec<SseFrame>;
    /// The closing events, once the chat stream ended without error.
    fn finish(&mut self) -> Vec<SseFrame>;
}

/// The output text of a chunk, for counting.
fn text_of(chunk: &ChatCompletionChunk) -> String {
    let mut text = String::new();
    for choice in &chunk.choices {
        text.push_str(choice.delta.content.as_deref().unwrap_or_default());
        for call in choice.delta.tool_calls.iter().flatten() {
            if let Some(f) = &call.function {
                text.push_str(f.arguments.as_deref().unwrap_or_default());
            }
        }
    }
    text
}

/// The translated stream. The usage of the chat stream rides on the batch of its chunk; the
/// closing events come last.
pub(crate) fn translate<D: Dialect, T: Translate>(
    inner: BoxStream<'static, Result<ChatCompletionChunk, BackendError>>,
    translator: T,
) -> BoxStream<'static, Result<Events<D>, BackendError>> {
    let state = (Some(inner), translator, VecDeque::<Events<D>>::new());
    futures::stream::unfold(state, |(mut inner, mut t, mut queue)| async move {
        loop {
            if let Some(batch) = queue.pop_front() {
                return Some((Ok(batch), (inner, t, queue)));
            }
            let stream = inner.as_mut()?;
            match stream.next().await {
                Some(Ok(chunk)) => {
                    let frames = t.chunk(&chunk);
                    let usage = chunk.usage.clone().flatten();
                    queue.push_back(Events {
                        frames,
                        usage,
                        text: text_of(&chunk),
                        ident: (chunk.id.clone(), chunk.created),
                        dialect: PhantomData,
                    });
                }
                Some(Err(error)) => return Some((Err(error), (None, t, queue))),
                None => {
                    let frames = t.finish();
                    inner = None;
                    if !frames.is_empty() {
                        return Some((
                            Ok(Events {
                                frames,
                                usage: None,
                                text: String::new(),
                                ident: (String::new(), 0),
                                dialect: PhantomData,
                            }),
                            (inner, t, queue),
                        ));
                    }
                }
            }
        }
    })
    .boxed()
}

/// `<prefix>_<24 random alphanumerics>`.
pub(crate) fn random_id(prefix: &str) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let bytes: [u8; 24] = rand::random();
    let tail: String = bytes
        .iter()
        .map(|b| char::from(CHARS[usize::from(*b) % CHARS.len()]))
        .collect();
    format!("{prefix}_{tail}")
}

/// The JSON arguments of a tool call as an object; `{}` when the model wrote no valid JSON.
pub(crate) fn arguments(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(value @ Value::Object(_)) => value,
        _ => Value::Object(serde_json::Map::new()),
    }
}
