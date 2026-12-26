//! A scripted OpenAI-compatible server for the end-to-end tests, on 127.0.0.1 with an
//! OS-chosen port, on plain threads (the tests need no runtime). `GET …/models` always lists
//! the models, `POST /auth/refresh` hands out a new token; each `POST …/chat/completions`
//! takes the next [`Step`]: a stream sent chunk by
//! chunk (with a pause between chunks, optionally cut off), or an error status.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

/// One answer to a chat request.
#[derive(Debug, Clone)]
pub enum Step {
    /// An SSE stream.
    Stream {
        /// `data:` events, each written on its own.
        chunks: Vec<String>,
        /// Pause before each chunk.
        pause: Duration,
        /// Close the connection after the chunks, without `[DONE]` or a finish reason.
        cut: bool,
    },
    /// An error status with an OpenAI error body.
    Status(u16, String),
}

impl Step {
    /// A stream of `chunks` ending with `finish` and `[DONE]`.
    pub fn stream(mut chunks: Vec<String>, finish: &str) -> Self {
        chunks.push(chunk(&json!({}), Some(finish)));
        chunks.push(usage());
        chunks.push("data: [DONE]\n\n".to_owned());
        Self::Stream {
            chunks,
            pause: Duration::ZERO,
            cut: false,
        }
    }

    /// The answer `text`, a few words per chunk.
    pub fn text(text: &str) -> Self {
        Self::stream(text_chunks(text), "stop")
    }

    /// Thinking in `reasoning_content`, then the answer.
    pub fn reasoning(thinking: &str, answer: &str) -> Self {
        let mut chunks: Vec<String> = pieces(thinking, 3)
            .iter()
            .map(|p| chunk(&json!({"reasoning_content": p}), None))
            .collect();
        chunks.extend(text_chunks(answer));
        Self::stream(chunks, "stop")
    }

    /// `text` as answer content sent `size` characters at a time (tags split across chunks).
    pub fn content_in_pieces(text: &str, size: usize) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let chunks = chars
            .chunks(size)
            .map(|c| chunk(&json!({"content": c.iter().collect::<String>()}), None))
            .collect();
        Self::stream(chunks, "stop")
    }

    /// One call of `tool` with `input`.
    pub fn tool(id: &str, tool: &str, input: &Value) -> Self {
        Self::stream(
            vec![chunk(
                &json!({"tool_calls": [{"index": 0, "id": id, "type": "function",
                    "function": {"name": tool, "arguments": input.to_string()}}]}),
                None,
            )],
            "tool_calls",
        )
    }

    /// The same step with `pause` before each chunk.
    pub fn paced(self, pause: Duration) -> Self {
        match self {
            Self::Stream { chunks, cut, .. } => Self::Stream { chunks, pause, cut },
            other @ Self::Status(..) => other,
        }
    }

    /// The first `keep` chunks of the step, then the connection closes.
    pub fn cut_after(self, keep: usize) -> Self {
        match self {
            Self::Stream { chunks, pause, .. } => Self::Stream {
                chunks: chunks.into_iter().take(keep).collect(),
                pause,
                cut: true,
            },
            other @ Self::Status(..) => other,
        }
    }

    /// An error `status` saying `message`.
    pub fn error(status: u16, message: &str) -> Self {
        Self::Status(
            status,
            json!({"error": {"message": message, "type": "server_error", "code": null}})
                .to_string(),
        )
    }
}

/// One `chat.completion.chunk` event.
pub fn chunk(delta: &Value, finish: Option<&str>) -> String {
    let body = json!({
        "id": "chatcmpl-e2e", "object": "chat.completion.chunk", "created": 1, "model": "tiny",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    });
    format!("data: {body}\n\n")
}

fn usage() -> String {
    let body = json!({
        "id": "chatcmpl-e2e", "object": "chat.completion.chunk", "created": 1, "model": "tiny",
        "choices": [],
        "usage": {"prompt_tokens": 120, "completion_tokens": 12, "total_tokens": 132},
    });
    format!("data: {body}\n\n")
}

/// `text` cut into pieces of `words` words (spaces and line breaks kept).
fn pieces(text: &str, words: usize) -> Vec<String> {
    let parts: Vec<&str> = text.split_inclusive(' ').collect();
    parts.chunks(words).map(<[&str]>::concat).collect()
}

/// Answer-text chunks for `text`.
pub fn text_chunks(text: &str) -> Vec<String> {
    let mut chunks = vec![chunk(&json!({"role": "assistant", "content": ""}), None)];
    chunks.extend(
        pieces(text, 3)
            .iter()
            .map(|p| chunk(&json!({"content": p}), None)),
    );
    chunks
}

/// The running server.
pub struct ChatMock {
    pub port: u16,
    /// Bodies of the chat requests, in order.
    requests: Arc<Mutex<Vec<Value>>>,
}

impl ChatMock {
    /// Serves `script`; once it is used up every chat request gets a 500.
    pub fn start(script: Vec<Step>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(socket) = socket else { return };
                let script = Arc::clone(&script);
                let recorded = Arc::clone(&recorded);
                std::thread::spawn(move || {
                    let _ = serve(socket, &script, &recorded);
                });
            }
        });
        Self { port, requests }
    }

    /// `http://127.0.0.1:<port>`.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The chat requests so far.
    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

fn serve(
    socket: TcpStream,
    script: &Mutex<VecDeque<Step>>,
    recorded: &Mutex<Vec<Value>>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(socket.try_clone()?);
    let mut first = String::new();
    reader.read_line(&mut first)?;
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let mut out = socket;
    let path = first.split(' ').nth(1).unwrap_or_default().to_owned();
    if first.starts_with("GET") && path.ends_with("/models") {
        let list = json!({"object": "list", "data": [
            {"id": "tiny", "object": "model", "created": 1, "owned_by": "e2e"},
            {"id": "other", "object": "model", "created": 1, "owned_by": "e2e"},
        ]})
        .to_string();
        return respond(&mut out, 200, "application/json", &list);
    }
    if first.starts_with("POST") && path.ends_with("/auth/refresh") {
        // A Manthan Server token refresh that works (the next chat request decides).
        let token = json!({"access_token": "refreshed-token", "expires_in": 3600,
            "refresh_token": "refresh-2"})
        .to_string();
        return respond(&mut out, 200, "application/json", &token);
    }
    if !path.ends_with("/chat/completions") {
        return respond(
            &mut out,
            404,
            "application/json",
            r#"{"error":{"message":"no route"}}"#,
        );
    }
    recorded
        .lock()
        .unwrap()
        .push(serde_json::from_slice(&body).unwrap_or(Value::Null));
    let step = script.lock().unwrap().pop_front();
    match step {
        None => respond(
            &mut out,
            500,
            "application/json",
            r#"{"error":{"message":"the test script is used up"}}"#,
        ),
        Some(Step::Status(status, body)) => respond(&mut out, status, "application/json", &body),
        Some(Step::Stream { chunks, pause, cut }) => {
            write!(
                out,
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n"
            )?;
            out.flush()?;
            for c in chunks {
                if !pause.is_zero() {
                    std::thread::sleep(pause);
                }
                out.write_all(c.as_bytes())?;
                out.flush()?;
            }
            if cut {
                out.shutdown(std::net::Shutdown::Both)?;
            }
            Ok(())
        }
    }
}

fn respond(out: &mut TcpStream, status: u16, kind: &str, body: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )?;
    out.flush()
}
