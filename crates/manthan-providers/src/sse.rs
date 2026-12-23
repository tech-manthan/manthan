//! Incremental, bounded SSE decoder for provider streams (the same rules as
//! `manthan-backends/src/sse.rs`). Only `data:` payloads leave it: comments (keep-alives, queue
//! positions), `event:`, `id:` and `retry:` lines are dropped. Anthropic repeats the event name
//! in the JSON `type`, so data alone is enough.

use manthan_protocol::sse::DONE;

/// Cap on one line and on the data of one event.
pub(crate) const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// The upstream sent something that is no valid stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SseError {
    TooLong,
    NotUtf8,
}

/// One event's payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SseData {
    Json(String),
    Done,
}

/// Incremental decoder with bounded memory. Lines end at LF, CR LF or CR, as in browsers.
#[derive(Default)]
pub(crate) struct SseDecoder {
    line: Vec<u8>,
    data: Option<Vec<u8>>,
    after_cr: bool,
    started: bool,
}

impl SseDecoder {
    /// Feeds bytes and returns the events they complete.
    pub fn push(&mut self, mut bytes: &[u8]) -> Result<Vec<SseData>, SseError> {
        let mut events = Vec::new();
        while !bytes.is_empty() {
            if std::mem::take(&mut self.after_cr) && bytes[0] == b'\n' {
                bytes = &bytes[1..];
                continue;
            }
            let end = bytes.iter().position(|b| matches!(b, b'\n' | b'\r'));
            let part = &bytes[..end.unwrap_or(bytes.len())];
            if self.line.len() + part.len() > MAX_EVENT_BYTES {
                return Err(SseError::TooLong);
            }
            self.line.extend_from_slice(part);
            let Some(end) = end else { break };
            self.after_cr = bytes[end] == b'\r';
            bytes = &bytes[end + 1..];
            events.extend(self.end_line()?);
        }
        Ok(events)
    }

    /// The body ended: a last event without its closing blank line is still delivered (the
    /// standard would drop it; providers always send the blank line, recorded copies may not).
    pub fn finish(&mut self) -> Result<Vec<SseData>, SseError> {
        let mut events = Vec::new();
        if !self.line.is_empty() {
            events.extend(self.end_line()?);
        }
        events.extend(self.end_line()?);
        Ok(events)
    }

    fn end_line(&mut self) -> Result<Option<SseData>, SseError> {
        let line = std::mem::take(&mut self.line);
        let mut line = line.as_slice();
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.is_empty() {
            let Some(data) = self.data.take() else {
                return Ok(None);
            };
            let text = String::from_utf8(data).map_err(|_| SseError::NotUtf8)?;
            return Ok(Some(if text == DONE {
                SseData::Done
            } else {
                SseData::Json(text)
            }));
        }
        // Comments, `event:`, `id:` and `retry:` carry nothing we use.
        if let Some(value) = line.strip_prefix(b"data:") {
            let value = value.strip_prefix(b" ").unwrap_or(value);
            let data = match &mut self.data {
                Some(data) => {
                    data.push(b'\n');
                    data
                }
                none => none.insert(Vec::new()),
            };
            if data.len() + value.len() > MAX_EVENT_BYTES {
                return Err(SseError::TooLong);
            }
            data.extend_from_slice(value);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> SseData {
        SseData::Json(text.to_owned())
    }

    #[test]
    fn any_split_gives_the_same_events() {
        let body = "\u{feff}: ping\r\n\r\ndata: {\"a\":\"é\"}\n\nevent: x\rdata:b\rdata: c\r\r\
                    data: [DONE]\r\n\r\n";
        let expected = [json("{\"a\":\"é\"}"), json("b\nc"), SseData::Done];
        for size in 1..=body.len() {
            let mut decoder = SseDecoder::default();
            let parts = body.as_bytes().chunks(size);
            let events: Vec<_> = parts.flat_map(|p| decoder.push(p).unwrap()).collect();
            assert_eq!(events, expected, "split at {size}");
        }
    }

    #[test]
    fn memory_is_bounded() {
        let chunk = vec![b'x'; 64 * 1024];
        let mut decoder = SseDecoder::default();
        let results: Vec<_> = (0..80).map(|_| decoder.push(&chunk)).collect();
        assert!(results.contains(&Err(SseError::TooLong)));
        assert!(decoder.line.len() <= MAX_EVENT_BYTES);

        let mut decoder = SseDecoder::default();
        let mut line = b"data: ".to_vec();
        line.extend(vec![b'x'; MAX_EVENT_BYTES / 2 + 1]);
        line.push(b'\n');
        assert_eq!(decoder.push(&line), Ok(vec![]));
        assert_eq!(decoder.push(&line), Err(SseError::TooLong));
    }

    #[test]
    fn an_unterminated_last_event_is_delivered_at_the_end() {
        let mut decoder = SseDecoder::default();
        assert_eq!(
            decoder.push(b"data: {}\n\ndata: [DONE]").unwrap(),
            vec![json("{}")]
        );
        assert_eq!(decoder.finish().unwrap(), vec![SseData::Done]);
        let mut decoder = SseDecoder::default();
        assert_eq!(decoder.push(b"data: x\n").unwrap(), vec![]);
        assert_eq!(decoder.finish().unwrap(), vec![json("x")]);
        assert_eq!(SseDecoder::default().finish().unwrap(), vec![]);
    }

    #[test]
    fn invalid_utf8_is_an_error() {
        let result = SseDecoder::default().push(b"data: \xff\n\n");
        assert_eq!(result, Err(SseError::NotUtf8));
    }
}
