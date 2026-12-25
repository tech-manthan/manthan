//! Server-sent events: an incremental, bounded decoder and the event stream that chat and
//! completion calls return.

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::Duration;

use bytes::Bytes;
use futures::StreamExt as _;
use futures::stream::{self, BoxStream, Stream};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{ApiError, Error, Result};

/// Longest line or event accepted (the server's own frames are far smaller).
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// A stream of parsed events. Dropping it closes the connection, and the server then cancels
/// the generation. An `{"error": …}` event yields an [`Error::Api`] with `in_stream` set.
pub type EventStream<T> = Pin<Box<dyn Stream<Item = Result<T>> + Send>>;

/// Incremental SSE decoder: lines end at LF, CR LF or CR; comments are dropped; the `data:`
/// lines of one event are joined with LF. Yields the data of each event.
#[derive(Debug, Default)]
pub struct SseDecoder {
    line: Vec<u8>,
    data: Option<Vec<u8>>,
    after_cr: bool,
    started: bool,
}

impl SseDecoder {
    /// Feeds bytes and returns the data of the events they complete.
    ///
    /// # Errors
    /// An event longer than the limit, or data that is not UTF-8.
    pub fn push(&mut self, mut bytes: &[u8]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            if std::mem::take(&mut self.after_cr) && bytes[0] == b'\n' {
                bytes = &bytes[1..];
                continue;
            }
            let end = bytes.iter().position(|b| matches!(b, b'\n' | b'\r'));
            let part = &bytes[..end.unwrap_or(bytes.len())];
            if self.line.len() + part.len() > MAX_EVENT_BYTES {
                return Err(Error::Decode("stream event too long".into()));
            }
            self.line.extend_from_slice(part);
            let Some(end) = end else { break };
            self.after_cr = bytes[end] == b'\r';
            bytes = &bytes[end + 1..];
            out.extend(self.end_line()?);
        }
        Ok(out)
    }

    /// The body ended: a last event without its closing blank line is still delivered.
    ///
    /// # Errors
    /// As [`SseDecoder::push`].
    pub fn finish(&mut self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        if !self.line.is_empty() {
            out.extend(self.end_line()?);
        }
        out.extend(self.end_line()?);
        Ok(out)
    }

    fn end_line(&mut self) -> Result<Option<String>> {
        let line = std::mem::take(&mut self.line);
        let mut line = line.as_slice();
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.is_empty() {
            return match self.data.take() {
                None => Ok(None),
                Some(data) => String::from_utf8(data)
                    .map(Some)
                    .map_err(|_| Error::Decode("the stream is not UTF-8".into())),
            };
        }
        if line.starts_with(b":") {
            return Ok(None);
        }
        let (field, value) = match line.iter().position(|b| *b == b':') {
            Some(i) => (&line[..i], &line[i + 1..]),
            None => (line, &[][..]),
        };
        let value = value.strip_prefix(b" ").unwrap_or(value);
        if field == b"data" {
            let data = self.data.get_or_insert_with(Vec::new);
            if !data.is_empty() {
                data.push(b'\n');
            }
            data.extend_from_slice(value);
            if data.len() > MAX_EVENT_BYTES {
                return Err(Error::Decode("stream event too long".into()));
            }
        }
        Ok(None)
    }
}

struct State {
    body: BoxStream<'static, reqwest::Result<Bytes>>,
    decoder: SseDecoder,
    queue: VecDeque<String>,
    done: bool,
}

/// The events of a streaming response, parsed as `T`, each wait bounded by `idle`.
pub(crate) fn events<T>(response: reqwest::Response, idle: Duration) -> EventStream<T>
where
    T: DeserializeOwned + Send + 'static,
{
    let state = State {
        body: response.bytes_stream().boxed(),
        decoder: SseDecoder::default(),
        queue: VecDeque::new(),
        done: false,
    };
    stream::unfold(state, move |mut s| async move {
        loop {
            if let Some(data) = s.queue.pop_front() {
                if data == "[DONE]" {
                    return None;
                }
                let item = parse::<T>(&data);
                if item.is_err() {
                    s.queue.clear();
                    s.done = true;
                }
                return Some((item, s));
            }
            if s.done {
                return None;
            }
            let fail = |s: State, e: Error| Some((Err(e), State { done: true, ..s }));
            match tokio::time::timeout(idle, s.body.next()).await {
                Err(_) => return fail(s, Error::Timeout(idle)),
                Ok(Some(Err(e))) => return fail(s, Error::Connection(e.to_string())),
                Ok(Some(Ok(bytes))) => match s.decoder.push(&bytes) {
                    Ok(events) => s.queue.extend(events),
                    Err(e) => return fail(s, e),
                },
                Ok(None) => {
                    s.done = true;
                    match s.decoder.finish() {
                        Ok(events) => s.queue.extend(events),
                        Err(e) => return fail(s, e),
                    }
                }
            }
        }
    })
    .boxed()
}

fn parse<T: DeserializeOwned>(data: &str) -> Result<T> {
    let value: Value = serde_json::from_str(data)
        .map_err(|e| Error::Decode(format!("stream event is not JSON: {e}")))?;
    if value.get("error").is_some() {
        return Err(ApiError::from_event(value).into());
    }
    serde_json::from_value(value).map_err(|e| Error::Decode(format!("stream event: {e}")))
}

#[cfg(test)]
mod tests {
    use super::SseDecoder;

    #[test]
    fn decodes_line_endings_bom_comments_and_multiline_data() {
        let mut d = SseDecoder::default();
        let mut got = d
            .push(b"\xef\xbb\xbfdata: a\r\ndata: b\r\r: keep-alive\n\n")
            .unwrap();
        got.extend(d.push(b"event: x\ndata: c").unwrap());
        got.extend(d.finish().unwrap());
        assert_eq!(got, vec!["a\nb".to_owned(), "c".to_owned()]);
    }

    #[test]
    fn splits_anywhere() {
        let text = b"data: {\"a\":1}\n\ndata: [DONE]\n\n";
        for cut in 0..text.len() {
            let mut d = SseDecoder::default();
            let mut got = d.push(&text[..cut]).unwrap();
            got.extend(d.push(&text[cut..]).unwrap());
            assert_eq!(
                got,
                vec!["{\"a\":1}".to_owned(), "[DONE]".to_owned()],
                "cut {cut}"
            );
        }
    }
}
