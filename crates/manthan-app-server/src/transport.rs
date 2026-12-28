//! Framing and connections.
//!
//! stdio and local sockets: one JSON message per line (UTF-8, `\n`; no embedded newlines,
//! since JSON escapes them). WebSocket: one message per text frame. A line longer than
//! [`MAX_MESSAGE_BYTES`] ends the connection with a parse error.

use async_trait::async_trait;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _,
};

use crate::jsonrpc::Message;

/// Largest message read, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Errors of a connection.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransportError {
    /// The peer closed it.
    #[error("connection closed")]
    Closed,
    /// A message is not JSON-RPC.
    #[error("bad message: {0}")]
    Parse(String),
    /// A message is too long.
    #[error("message longer than {MAX_MESSAGE_BYTES} bytes")]
    TooLong,
    /// I/O.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// A message connection, whatever the transport.
#[async_trait]
pub trait Connection: Send + 'static {
    /// Next message; `Err(Closed)` at the end.
    async fn recv(&mut self) -> Result<Message, TransportError>;

    /// Sends one message.
    async fn send(&mut self, message: &Message) -> Result<(), TransportError>;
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
        return serde_json::from_slice(line)
            .map(Some)
            .map_err(|e| TransportError::Parse(e.to_string()));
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
