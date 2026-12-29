//! A scripted HTTP/1.1 server on 127.0.0.1 (an OS-chosen port) for adapter tests: it records
//! each request and answers with the next scripted reply, one connection per request.

#![allow(dead_code, clippy::needless_pass_by_value)] // each test file uses a different part

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use manthan_providers::{
    ChatRequest, ContentBlock, Credentials, Message, ModelProvider, ProviderConfig, ProviderError,
    ProviderEvent, Role, Secret, ToolChoice,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A request the server received.
#[derive(Debug, Clone)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    /// Lower-case names.
    pub headers: HashMap<String, String>,
    pub body: Value,
    /// The body as sent (for non-JSON uploads).
    pub raw: Vec<u8>,
}

/// One scripted answer.
#[derive(Debug, Clone)]
pub enum Reply {
    /// A complete response.
    Full {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    },
    /// A chunked response; each piece is written after its delay. `cut` drops the connection
    /// after the last piece without finishing the body.
    Chunks {
        status: u16,
        pieces: Vec<(Duration, String)>,
        cut: bool,
    },
    /// Accept the request and never answer.
    Hang,
}

impl Reply {
    pub fn json(status: u16, body: &str) -> Self {
        Self::Full {
            status,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.to_owned(),
        }
    }

    pub fn status_with(status: u16, headers: &[(&str, &str)], body: &str) -> Self {
        Self::Full {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: body.to_owned(),
        }
    }

    /// An SSE body sent whole.
    pub fn sse(body: &str) -> Self {
        Self::Chunks {
            status: 200,
            pieces: vec![(Duration::ZERO, body.to_owned())],
            cut: false,
        }
    }

    /// An SSE body sent in pieces of `size` bytes (split anywhere, even inside UTF-8).
    pub fn sse_in_pieces(body: &str, size: usize) -> Self {
        let pieces = body
            .as_bytes()
            .chunks(size)
            .map(|c| (Duration::ZERO, String::from_utf8_lossy(c).into_owned()))
            .collect::<Vec<_>>();
        // Lossy splitting could break multi-byte characters; the fixtures are ASCII.
        assert!(body.is_ascii(), "sse_in_pieces needs an ASCII body");
        Self::Chunks {
            status: 200,
            pieces,
            cut: false,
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

    pub fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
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
        raw: body.to_vec(),
    });
    let reply = replies
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| Reply::json(599, r#"{"error":"script exhausted"}"#));
    match reply {
        Reply::Full {
            status,
            headers,
            body,
        } => {
            let mut out = format!("HTTP/1.1 {status} X\r\nconnection: close\r\n");
            for (k, v) in headers {
                let _ = write!(out, "{k}: {v}\r\n");
            }
            let _ = write!(out, "content-length: {}\r\n\r\n{body}", body.len());
            socket.write_all(out.as_bytes()).await?;
        }
        Reply::Chunks {
            status,
            pieces,
            cut,
        } => {
            let head = format!(
                "HTTP/1.1 {status} X\r\nconnection: close\r\ncontent-type: text/event-stream\r\n\
                 transfer-encoding: chunked\r\n\r\n"
            );
            socket.write_all(head.as_bytes()).await?;
            for (delay, piece) in pieces {
                tokio::time::sleep(delay).await;
                if piece.is_empty() {
                    continue;
                }
                socket
                    .write_all(format!("{:x}\r\n{piece}\r\n", piece.len()).as_bytes())
                    .await?;
                socket.flush().await?;
            }
            if !cut {
                socket.write_all(b"0\r\n\r\n").await?;
            }
        }
        Reply::Hang => {
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    }
    socket.flush().await?;
    socket.shutdown().await
}

/// A provider config for `kind` against `server`, with fast retries.
pub fn config(kind: &str, server: &MockServer, extra: Value) -> ProviderConfig {
    let mut value = json!({
        "kind": kind,
        "base_url": server.base_url(),
        "max_retries": 2,
        "retry_initial_backoff_ms": 1,
        "retry_max_backoff_ms": 5,
        "retry_max_wait_secs": 2,
        "first_byte_timeout": 5,
    });
    for (k, v) in extra.as_object().into_iter().flatten() {
        value[k] = v.clone();
    }
    serde_json::from_value(value).unwrap()
}

pub fn key(value: &str) -> Credentials {
    Credentials::ApiKey(Secret::new(value))
}

/// A user question with one tool, as the agent core would send it.
pub fn request(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.to_owned(),
        system: vec!["You are terse.".into()],
        messages: vec![Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: "What is the weather in Pune?".into(),
            }],
        }],
        tools: vec![manthan_agent_protocol::ToolSpec {
            name: "get_weather".into(),
            description: "Weather for a city.".into(),
            input_schema: json!({"type": "object", "properties": {"city": {"type": "string"}}}),
        }],
        tool_choice: ToolChoice::Auto,
        max_output_tokens: Some(256),
        temperature: None,
        reasoning: None,
        cache_points: vec![],
    }
}

/// Runs a stream to the end.
pub async fn collect(
    provider: &dyn ModelProvider,
    request: ChatRequest,
) -> Result<Vec<Result<ProviderEvent, ProviderError>>, ProviderError> {
    use futures::StreamExt;
    let stream = provider.stream_chat(request).await?;
    Ok(stream.collect().await)
}

/// The fixture file `name` under `tests/fixtures/`.
pub fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A `manthan-protocol` fixture (OpenAI and Manthan wire samples).
pub fn protocol_fixture(name: &str) -> String {
    let path = format!(
        "{}/../manthan-protocol/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}
