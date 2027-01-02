//! Shared test helpers: a scripted HTTP/1.1 server on 127.0.0.1 (an OS-chosen port) that
//! records each request and answers with the next scripted reply, temporary directories, and
//! OpenAI-format SSE builders.

#![allow(dead_code, clippy::missing_panics_doc)] // each test file uses a different part

pub mod chat;
pub mod pty;
pub mod screen;

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The variables a program started with a cleared environment still needs on Windows:
/// without `SystemRoot` Winsock cannot load and every connection fails (os error 10106), and
/// the temporary and system folders come from the others. Nothing elsewhere.
pub fn system_env() -> Vec<(&'static str, std::ffi::OsString)> {
    const NAMES: &[&str] = if cfg!(windows) {
        &[
            "SystemRoot",
            "SystemDrive",
            "windir",
            "TEMP",
            "TMP",
            "PATHEXT",
            "ComSpec",
        ]
    } else {
        &[]
    };
    NAMES
        .iter()
        .filter_map(|name| std::env::var_os(name).map(|value| (*name, value)))
        .collect()
}

/// A request the server received.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    /// Lower-case names.
    pub headers: HashMap<String, String>,
    pub body: Value,
}

/// One scripted answer.
#[derive(Debug, Clone)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl Reply {
    pub fn json(status: u16, body: &Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: body.to_string(),
        }
    }

    pub fn sse(body: String) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream",
            body,
        }
    }
}

pub struct MockServer {
    pub addr: SocketAddr,
    requests: Arc<Mutex<Vec<Recorded>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockServer {
    /// Serves `replies` in order; afterwards every request gets a 599 so a test notices.
    pub async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let replies = Arc::new(Mutex::new(VecDeque::from(replies)));
        let recorded = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                let recorded = Arc::clone(&recorded);
                let replies = Arc::clone(&replies);
                tokio::spawn(async move {
                    let _ = serve(socket, &recorded, &replies).await;
                });
            }
        });
        Self {
            addr,
            requests,
            task,
        }
    }

    /// The server's URL (`http://127.0.0.1:<port>`).
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }

    pub fn paths(&self) -> Vec<String> {
        self.requests().into_iter().map(|r| r.path).collect()
    }
}

async fn serve(
    mut socket: TcpStream,
    recorded: &Mutex<Vec<Recorded>>,
    replies: &Mutex<VecDeque<Reply>>,
) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    while buf.len() < head_end + length {
        let n = socket.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = &buf[head_end..(head_end + length).min(buf.len())];
    recorded.lock().unwrap().push(Recorded {
        method,
        path,
        headers,
        body: serde_json::from_slice(body).unwrap_or(Value::Null),
    });
    let reply = replies
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| Reply::json(599, &json!({"error": "script exhausted"})));
    let mut out = format!(
        "HTTP/1.1 {} X\r\nconnection: close\r\ncontent-type: {}\r\n",
        reply.status, reply.content_type
    );
    let _ = write!(
        out,
        "content-length: {}\r\n\r\n{}",
        reply.body.len(),
        reply.body
    );
    socket.write_all(out.as_bytes()).await?;
    socket.flush().await?;
    socket.shutdown().await
}

/// A fresh directory under the system temp dir (resolved), removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        // The clock alone can repeat across threads (microseconds on macOS): add a counter.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "manthan-cli-{name}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn chunk(delta: &Value, finish: Option<&str>) -> String {
    let body = json!({
        "id": "chatcmpl-test",
        "object": "chat.completion.chunk",
        "created": 1_797_638_400,
        "model": "tiny",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    });
    format!("data: {body}\n\n")
}

fn usage_chunk() -> String {
    let body = json!({
        "id": "chatcmpl-test",
        "object": "chat.completion.chunk",
        "created": 1_797_638_400,
        "model": "tiny",
        "choices": [],
        "usage": {"prompt_tokens": 120, "completion_tokens": 12, "total_tokens": 132},
    });
    format!("data: {body}\n\n")
}

/// An OpenAI chat stream answering with text.
pub fn sse_text(text: &str) -> String {
    let mut out = chunk(&json!({"role": "assistant", "content": ""}), None);
    for word in text.split_inclusive(' ') {
        out.push_str(&chunk(&json!({"content": word}), None));
    }
    out.push_str(&chunk(&json!({}), Some("stop")));
    out.push_str(&usage_chunk());
    out.push_str("data: [DONE]\n\n");
    out
}

/// An OpenAI chat stream calling one tool.
pub fn sse_tool_call(id: &str, name: &str, arguments: &Value) -> String {
    let mut out = chunk(&json!({"role": "assistant", "content": null}), None);
    out.push_str(&chunk(
        &json!({"tool_calls": [{"index": 0, "id": id, "type": "function",
            "function": {"name": name, "arguments": arguments.to_string()}}]}),
        None,
    ));
    out.push_str(&chunk(&json!({}), Some("tool_calls")));
    out.push_str(&usage_chunk());
    out.push_str("data: [DONE]\n\n");
    out
}

/// A `config.toml` with one openai-compatible provider `local` at `server` and model
/// `local/tiny`.
pub fn local_config(server: &str) -> String {
    format!(
        r#"model = {{ provider = "local", model = "tiny" }}

[providers.local]
kind = "openai-compatible"
base_url = "{server}/v1"
max_retries = 0
first_byte_timeout = 10

[providers.local.models.tiny]
context_window = 8192
max_output_tokens = 1024
tool_calling = true

[store]
sync_transcripts = false
"#
    )
}
