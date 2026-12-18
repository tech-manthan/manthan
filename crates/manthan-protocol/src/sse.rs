//! Server-sent events framing (`docs/specs/streaming.md`).
//!
//! Manthan writes only `data:` events and comments. The helpers here encode frames exactly as
//! the spec says, and parse a byte-complete SSE body (used for tests and for reading backend
//! streams after line splitting).

use serde::de::DeserializeOwned;

use crate::error::ErrorBody;

/// The terminal data payload.
pub const DONE: &str = "[DONE]";
/// The keep-alive comment text.
pub const KEEPALIVE: &str = "keep-alive";

/// One SSE frame as Manthan uses them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseFrame {
    /// `data: <json>`.
    Data(String),
    /// `data: [DONE]`.
    Done,
    /// `: <text>` comment (keep-alive, queue position, or anything else).
    Comment(String),
}

impl SseFrame {
    /// Encodes the frame including the terminating blank line.
    #[must_use]
    pub fn to_wire(&self) -> String {
        match self {
            Self::Data(json) => format!("data: {json}\n\n"),
            Self::Done => format!("data: {DONE}\n\n"),
            Self::Comment(text) => format!(": {text}\n\n"),
        }
    }

    /// The keep-alive comment frame.
    #[must_use]
    pub fn keepalive() -> Self {
        Self::Comment(KEEPALIVE.to_owned())
    }
}

/// Parses a complete SSE body into frames. Multi-line `data:` fields are joined with `\n`;
/// `event:`, `id:` and `retry:` fields are ignored. Comment lines become [`SseFrame::Comment`].
#[must_use]
pub fn parse_sse(body: &str) -> Vec<SseFrame> {
    let mut frames = Vec::new();
    let mut data: Option<String> = None;
    let flush = |data: &mut Option<String>, frames: &mut Vec<SseFrame>| {
        if let Some(d) = data.take() {
            frames.push(if d == DONE {
                SseFrame::Done
            } else {
                SseFrame::Data(d)
            });
        }
    };
    for raw in body.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            flush(&mut data, &mut frames);
        } else if let Some(comment) = line.strip_prefix(':') {
            frames.push(SseFrame::Comment(
                comment.strip_prefix(' ').unwrap_or(comment).to_owned(),
            ));
        } else if let Some(value) = line.strip_prefix("data:") {
            let value = value.strip_prefix(' ').unwrap_or(value);
            match &mut data {
                Some(d) => {
                    d.push('\n');
                    d.push_str(value);
                }
                None => data = Some(value.to_owned()),
            }
        }
    }
    flush(&mut data, &mut frames);
    frames
}

/// A decoded `data:` payload: a chunk or a mid-stream error.
#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent<T> {
    /// A normal chunk.
    Chunk(T),
    /// `{"error": {...}}`: the stream ends after this.
    Error(ErrorBody),
}

/// Decodes a `data:` payload, recognising the error object.
///
/// # Errors
/// Returns the JSON error if the payload is neither a valid chunk nor an error body.
pub fn decode_data<T: DeserializeOwned>(data: &str) -> Result<StreamEvent<T>, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_str(data)?;
    if value.get("error").is_some() && value.get("choices").is_none() {
        return serde_json::from_value(value).map(StreamEvent::Error);
    }
    serde_json::from_value(value).map(StreamEvent::Chunk)
}

/// Queue position comment: `: queue position=<n> wait_ms=<ms>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueuePosition {
    /// 1-based position (1 = next).
    pub position: u32,
    /// Time waited so far, milliseconds.
    pub wait_ms: u64,
}

impl QueuePosition {
    /// Comment text (without the leading `: `).
    #[must_use]
    pub fn to_comment(self) -> String {
        format!("queue position={} wait_ms={}", self.position, self.wait_ms)
    }

    /// Parses a comment text produced by [`QueuePosition::to_comment`].
    #[must_use]
    pub fn parse(comment: &str) -> Option<Self> {
        let rest = comment.strip_prefix("queue ")?;
        let mut position = None;
        let mut wait_ms = None;
        for pair in rest.split(' ') {
            match pair.split_once('=')? {
                ("position", v) => position = v.parse().ok(),
                ("wait_ms", v) => wait_ms = v.parse().ok(),
                _ => {}
            }
        }
        Some(Self {
            position: position?,
            wait_ms: wait_ms?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_format() {
        assert_eq!(SseFrame::Data("{}".into()).to_wire(), "data: {}\n\n");
        assert_eq!(SseFrame::Done.to_wire(), "data: [DONE]\n\n");
        assert_eq!(SseFrame::keepalive().to_wire(), ": keep-alive\n\n");
    }

    #[test]
    fn parse_round_trip() {
        let frames = vec![
            SseFrame::Comment(
                QueuePosition {
                    position: 3,
                    wait_ms: 1200,
                }
                .to_comment(),
            ),
            SseFrame::keepalive(),
            SseFrame::Data("{\"a\":1}".into()),
            SseFrame::Done,
        ];
        let body: String = frames.iter().map(SseFrame::to_wire).collect();
        assert_eq!(parse_sse(&body), frames);
        let SseFrame::Comment(c) = &frames[0] else {
            unreachable!()
        };
        assert_eq!(
            QueuePosition::parse(c),
            Some(QueuePosition {
                position: 3,
                wait_ms: 1200
            })
        );
        assert_eq!(QueuePosition::parse(KEEPALIVE), None);
    }
}
