//! Framing and connections.
//!
//! stdio and local sockets: one JSON message per line (UTF-8, `\n`; no embedded newlines,
//! since JSON escapes them). WebSocket: one message per text frame. A line longer than
//! [`MAX_MESSAGE_BYTES`] ends the connection with a parse error.

use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite,
    AsyncWriteExt as _, BufReader,
};
use tokio::sync::mpsc;

use crate::jsonrpc::{Message, RequestId};

/// Largest message read, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Errors of a connection.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The peer closed it.
    #[error("connection closed")]
    Closed,
    /// A message is not JSON (answered with `parse_error`; the connection stays open).
    #[error("bad message: {0}")]
    Parse(String),
    /// A message is JSON but not a JSON-RPC message (answered with `invalid_request`, with the
    /// message's `id` when it has a readable one; the connection stays open).
    #[error("not a JSON-RPC message: {message}")]
    Invalid {
        /// The `id` member, if it is a number or a string.
        id: Option<RequestId>,
        /// What is wrong.
        message: String,
    },
    /// A message is too long (answered with `parse_error`, then the connection closes).
    #[error("message longer than {MAX_MESSAGE_BYTES} bytes")]
    TooLong,
    /// The peer sent something the transport does not carry (a binary WebSocket frame); the
    /// connection closes.
    #[error("{0}")]
    Unsupported(String),
    /// I/O.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

impl TransportError {
    /// Whether the connection can go on after this error.
    #[must_use]
    pub const fn recoverable(&self) -> bool {
        matches!(self, Self::Parse(_) | Self::Invalid { .. })
    }
}

/// A message connection, whatever the transport.
///
/// `recv` must be cancel-safe: the server waits for the next message and for its own output at
/// the same time, and drops whichever future did not finish. The connections here read in a
/// task of their own and hand messages over through a channel.
#[async_trait]
pub trait Connection: Send + 'static {
    /// Next message; `Err(Closed)` at the end.
    async fn recv(&mut self) -> Result<Message, TransportError>;

    /// Sends one message.
    async fn send(&mut self, message: &Message) -> Result<(), TransportError>;
}

/// Reads one message from its JSON text: [`TransportError::Parse`] if it is not JSON,
/// [`TransportError::Invalid`] if it is JSON but not a JSON-RPC 2.0 message.
pub fn parse_message(bytes: &[u8]) -> Result<Message, TransportError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| TransportError::Parse(e.to_string()))?;
    let id = value
        .get("id")
        .and_then(|id| serde_json::from_value::<RequestId>(id.clone()).ok());
    serde_json::from_value(value).map_err(|_| TransportError::Invalid {
        id,
        message: "not a JSON-RPC 2.0 request, response or notification".to_owned(),
    })
}

/// Reads one line-framed message. `Ok(None)` at end of input.
pub async fn read_line_message<R: AsyncBufRead + Unpin + Send>(
    reader: &mut R,
    buf: &mut Vec<u8>,
) -> Result<Option<Message>, TransportError> {
    loop {
        buf.clear();
        let mut limited = (&mut *reader).take(MAX_MESSAGE_BYTES as u64 + 1);
        let n = limited.read_until(b'\n', buf).await?;
        if n == 0 {
            return Ok(None);
        }
        if buf.len() > MAX_MESSAGE_BYTES {
            return Err(TransportError::TooLong);
        }
        let line = buf.trim_ascii();
        if line.is_empty() {
            continue;
        }
        return parse_message(line).map(Some);
    }
}

/// Writes one line-framed message and flushes.
pub async fn write_line_message<W: AsyncWrite + Unpin + Send>(
    writer: &mut W,
    message: &Message,
) -> Result<(), TransportError> {
    let mut line = serde_json::to_vec(message).map_err(|e| TransportError::Parse(e.to_string()))?;
    line.push(b'\n');
    writer.write_all(&line).await?;
    writer.flush().await?;
    Ok(())
}

/// Messages read ahead of the server; reading pauses when this many wait.
const READ_AHEAD: usize = 64;

/// A line-framed connection over any byte stream (stdio, a unix socket, a named pipe). A task
/// reads lines and hands them over, so [`Connection::recv`] is cancel-safe.
pub struct LineConnection {
    incoming: mpsc::Receiver<Result<Message, TransportError>>,
    writer: Box<dyn AsyncWrite + Send + Unpin>,
    reader: tokio::task::JoinHandle<()>,
}

impl LineConnection {
    /// A connection reading `reader` and writing `writer`.
    pub fn new<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let (tx, incoming) = mpsc::channel(READ_AHEAD);
        let reader = tokio::spawn(async move {
            let mut reader = BufReader::new(reader);
            let mut buf = Vec::new();
            loop {
                let next = read_line_message(&mut reader, &mut buf).await;
                let end = match &next {
                    Ok(None) => true,
                    Ok(Some(_)) => false,
                    Err(e) => !e.recoverable(),
                };
                let item = match next {
                    Ok(None) => break,
                    Ok(Some(message)) => Ok(message),
                    Err(e) => Err(e),
                };
                if tx.send(item).await.is_err() || end {
                    break;
                }
            }
        });
        Self {
            incoming,
            writer: Box::new(writer),
            reader,
        }
    }

    /// The process's standard input and output.
    #[must_use]
    pub fn stdio() -> Self {
        Self::new(tokio::io::stdin(), tokio::io::stdout())
    }
}

impl Drop for LineConnection {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

#[async_trait]
impl Connection for LineConnection {
    async fn recv(&mut self) -> Result<Message, TransportError> {
        self.incoming
            .recv()
            .await
            .unwrap_or(Err(TransportError::Closed))
    }

    async fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        write_line_message(&mut self.writer, message).await
    }
}
