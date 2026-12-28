//! An in-memory connection pair.

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::jsonrpc::Message;
use crate::transport::{Connection, TransportError};

/// One end of [`pair`].
#[derive(Debug)]
pub struct MemoryConnection {
    tx: mpsc::UnboundedSender<Message>,
    rx: mpsc::UnboundedReceiver<Message>,
}

/// Two connected ends: what one sends, the other receives.
#[must_use]
pub fn pair() -> (MemoryConnection, MemoryConnection) {
    let (a_tx, b_rx) = mpsc::unbounded_channel();
    let (b_tx, a_rx) = mpsc::unbounded_channel();
    (
        MemoryConnection { tx: a_tx, rx: a_rx },
        MemoryConnection { tx: b_tx, rx: b_rx },
    )
}

#[async_trait]
impl Connection for MemoryConnection {
    async fn recv(&mut self) -> Result<Message, TransportError> {
        self.rx.recv().await.ok_or(TransportError::Closed)
    }

    async fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        self.tx
            .send(message.clone())
            .map_err(|_| TransportError::Closed)
    }
}
