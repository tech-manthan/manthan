//! The older HTTP + SSE transport: a `GET` opens an event stream whose first `endpoint` event
//! names the URL to `POST` messages to; the server's messages arrive as `message` events.
//!
//! rmcp no longer ships this transport, so a small bridge turns it into a byte stream of
//! newline-delimited JSON that rmcp's async read/write transport speaks.

use std::collections::BTreeMap;

use futures::StreamExt as _;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream};

use crate::McpError;

/// Largest event accepted.
const MAX_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// `event:` (default `message`).
    pub event: String,
    /// `data:` lines joined by `\n`.
    pub data: String,
}

/// Splits a byte stream into events.
#[derive(Debug, Default)]
pub struct EventDecoder {
    line: Vec<u8>,
    event: Option<String>,
    data: Option<String>,
}

impl EventDecoder {
    /// Feeds bytes; returns the events they complete.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<SseEvent>, String> {
        let mut out = Vec::new();
        for &b in bytes {
            if b != b'\n' {
                self.line.push(b);
                if self.line.len() + self.data.as_ref().map_or(0, String::len) > MAX_EVENT_BYTES {
                    return Err("an event is too long".to_owned());
                }
                continue;
            }
            let mut line = std::mem::take(&mut self.line);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8(line).map_err(|_| "an event is not UTF-8".to_owned())?;
            if line.is_empty() {
                if let Some(data) = self.data.take() {
                    out.push(SseEvent {
                        event: self.event.take().unwrap_or_else(|| "message".to_owned()),
                        data,
                    });
                }
                self.event = None;
                continue;
            }
            let (field, value) = match line.split_once(':') {
                Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
                None => (line.as_str(), ""),
            };
            match field {
                "event" => self.event = Some(value.to_owned()),
                "data" => match &mut self.data {
                    Some(d) => {
                        d.push('\n');
                        d.push_str(value);
                    }
                    None => self.data = Some(value.to_owned()),
                },
                _ => {}
            }
        }
        Ok(out)
    }
}

fn connect_error(server: &str, message: impl Into<String>) -> McpError {
    McpError::Connect {
        server: server.to_owned(),
        message: message.into(),
    }
}

/// Opens the stream and returns rmcp's end of the bridge plus the bridge's tasks.
#[allow(clippy::too_many_lines)] // one handshake and two bridge tasks
pub async fn connect(
    server: &str,
    http: &reqwest::Client,
    url: &str,
    headers: &BTreeMap<String, String>,
    bearer: Option<&str>,
) -> Result<(DuplexStream, Vec<tokio::task::AbortHandle>), McpError> {
    let base =
        url::Url::parse(url).map_err(|e| connect_error(server, format!("bad URL {url}: {e}")))?;
    let with_headers = |mut rb: reqwest::RequestBuilder| {
        for (k, v) in headers {
            rb = rb.header(k, v);
        }
        if let Some(token) = bearer
            && !headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("authorization"))
        {
            rb = rb.bearer_auth(token);
        }
        rb
    };
    let response = with_headers(http.get(base.clone()).header("Accept", "text/event-stream"))
        .send()
        .await
        .map_err(|e| connect_error(server, format!("could not reach {url}: {e}")))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(McpError::NeedsAuth(server.to_owned()));
    }
    if !response.status().is_success() {
        return Err(connect_error(
            server,
            format!("{url} answered {}", response.status()),
        ));
    }
    let mut body = response.bytes_stream();
    let mut decoder = EventDecoder::default();
    let mut early = Vec::new();
    let endpoint = 'find: loop {
        let Some(chunk) = body.next().await else {
            return Err(connect_error(
                server,
                "the event stream ended before the endpoint event",
            ));
        };
        let chunk = chunk.map_err(|e| connect_error(server, e.to_string()))?;
        for event in decoder.push(&chunk).map_err(|e| connect_error(server, e))? {
            if event.event == "endpoint" {
                break 'find base
                    .join(event.data.trim())
                    .map_err(|e| connect_error(server, format!("bad endpoint: {e}")))?;
            }
            early.push(event);
        }
    };
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (read_half, mut write_half) = tokio::io::split(ours);
    let name = server.to_owned();
    let incoming = tokio::spawn(async move {
        for event in early {
            if event.event == "message" {
                let _ = write_half
                    .write_all(format!("{}\n", event.data.replace('\n', "")).as_bytes())
                    .await;
            }
        }
        while let Some(chunk) = body.next().await {
            let Ok(chunk) = chunk else { break };
            let Ok(events) = decoder.push(&chunk) else {
                break;
            };
            for event in events.into_iter().filter(|e| e.event == "message") {
                let line = format!("{}\n", event.data.replace('\n', ""));
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
        }
        tracing::debug!(server = %name, "the SSE stream ended");
        let _ = write_half.shutdown().await;
    });
    let http = http.clone();
    let headers = headers.clone();
    let bearer = bearer.map(str::to_owned);
    let name = server.to_owned();
    let outgoing = tokio::spawn(async move {
        let mut lines = BufReader::new(read_half).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if line.trim().is_empty() {
                continue;
            }
            let mut rb = http
                .post(endpoint.clone())
                .header("Content-Type", "application/json")
                .body(line);
            for (k, v) in &headers {
                rb = rb.header(k, v);
            }
            if let Some(token) = &bearer
                && !headers
                    .keys()
                    .any(|k| k.eq_ignore_ascii_case("authorization"))
            {
                rb = rb.bearer_auth(token);
            }
            match rb.send().await {
                Ok(r) if r.status().is_success() => {}
                Ok(r) => {
                    tracing::debug!(server = %name, status = %r.status(), "a message was refused");
                }
                Err(e) => tracing::debug!(server = %name, "could not post a message: {e}"),
            }
        }
    });
    Ok((
        theirs,
        vec![incoming.abort_handle(), outgoing.abort_handle()],
    ))
}

#[cfg(test)]
#[allow(clippy::assert_is_empty)] // `assert!(x.is_empty())` reads plainly
mod tests {
    use super::*;

    #[test]
    fn events_split_across_chunks() {
        let mut d = EventDecoder::default();
        assert!(
            d.push(b"event: endpoint\r\ndata: /messages?s")
                .unwrap()
                .is_empty()
        );
        let events = d
            .push(b"=1\r\n\r\n: comment\n\ndata: {\"a\":\ndata: 1}\n\n")
            .unwrap();
        assert_eq!(
            events,
            [
                SseEvent {
                    event: "endpoint".into(),
                    data: "/messages?s=1".into()
                },
                SseEvent {
                    event: "message".into(),
                    data: "{\"a\":\n1}".into()
                },
            ]
        );
        assert!(d.push(&[0xff, b'\n']).is_err());
        let mut d = EventDecoder::default();
        assert!(d.push(&vec![b'x'; MAX_EVENT_BYTES + 1]).is_err());
    }
}
