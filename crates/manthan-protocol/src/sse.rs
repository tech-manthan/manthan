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
    /// `event: <name>` then `data: <json>`: the Responses and Messages streams. The name must
    /// be a plain word (letters, digits, `.` and `_`).
    Event {
        /// The event name.
        name: String,
        /// The JSON.
        data: String,
    },
}

/// A comment contained CR or LF, which would let its text start a new SSE field or event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("SSE comment contains a line break")]
pub struct CommentLineBreak;

impl SseFrame {
    /// Encodes the frame including the terminating blank line. Data with line breaks becomes one
    /// `data:` line per line, so it always stays a single event.
    ///
    /// # Errors
    /// [`CommentLineBreak`] if a comment contains CR or LF.
    pub fn to_wire(&self) -> Result<String, CommentLineBreak> {
        match self {
            Self::Data(json) => {
                let mut wire = String::with_capacity(json.len() + 8);
                for line in lines(json) {
                    wire.push_str("data: ");
                    wire.push_str(line);
                    wire.push('\n');
                }
                wire.push('\n');
                Ok(wire)
            }
            Self::Done => Ok(format!("data: {DONE}\n\n")),
            Self::Event { name, .. }
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_') =>
            {
                Err(CommentLineBreak)
            }
            Self::Event { name, data } => {
                let mut wire = format!("event: {name}\n");
                wire.push_str(&Self::Data(data.clone()).to_wire()?);
                Ok(wire)
            }
            Self::Comment(text) if text.contains(['\r', '\n']) => Err(CommentLineBreak),
            Self::Comment(text) => Ok(format!(": {text}\n\n")),
        }
    }

    /// The keep-alive comment frame.
    #[must_use]
    pub fn keepalive() -> Self {
        Self::Comment(KEEPALIVE.to_owned())
    }
}

/// Splits at CR LF, LF or a lone CR: the three line endings of the SSE standard.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let current = rest?;
        let Some(end) = current.find(['\r', '\n']) else {
            rest = None;
            return Some(current);
        };
        let (line, tail) = current.split_at(end);
        rest = Some(tail.strip_prefix("\r\n").unwrap_or(&tail[1..]));
        Some(line)
    })
}

/// Parses a complete SSE body into frames. Lines end at CR, LF or CR LF, as in browsers, and a
/// leading byte-order mark is skipped. Multi-line `data:` fields are joined with `\n`;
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
    for line in lines(body.strip_prefix('\u{feff}').unwrap_or(body)) {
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
        assert_eq!(
            SseFrame::Data("{}".into()).to_wire().unwrap(),
            "data: {}\n\n"
        );
        assert_eq!(SseFrame::Done.to_wire().unwrap(), "data: [DONE]\n\n");
        assert_eq!(SseFrame::keepalive().to_wire().unwrap(), ": keep-alive\n\n");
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
        let body: String = frames.iter().map(|f| f.to_wire().unwrap()).collect();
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
