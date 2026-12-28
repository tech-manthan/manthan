//! In-memory connections for tests: a pair whose ends deliver to each other.

use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::jsonrpc::Message;
use crate::transport::{Connection, TransportError};

enum Tx {
    Unbounded(mpsc::UnboundedSender<Message>),
    Bounded(mpsc::Sender<Message>),
}

enum Rx {
    Unbounded(mpsc::UnboundedReceiver<Message>),
    Bounded(mpsc::Receiver<Message>),
}

/// One end of [`pair`] or [`bounded_pair`].
pub struct MemoryConnection {
    tx: Tx,
    rx: Rx,
}

impl std::fmt::Debug for MemoryConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemoryConnection")
    }
}

/// Two connected ends: what one sends, the other receives.
#[must_use]
pub fn pair() -> (MemoryConnection, MemoryConnection) {
    let (a_tx, b_rx) = mpsc::unbounded_channel();
    let (b_tx, a_rx) = mpsc::unbounded_channel();
    (
        MemoryConnection {
            tx: Tx::Unbounded(a_tx),
            rx: Rx::Unbounded(a_rx),
        },
        MemoryConnection {
            tx: Tx::Unbounded(b_tx),
            rx: Rx::Unbounded(b_rx),
        },
    )
}

/// Like [`pair`], but the first end's sends wait while `capacity` messages are unread by the
/// second end: a client that does not keep up.
#[must_use]
pub fn bounded_pair(capacity: usize) -> (MemoryConnection, MemoryConnection) {
    let (a_tx, b_rx) = mpsc::channel(capacity.max(1));
    let (b_tx, a_rx) = mpsc::unbounded_channel();
    (
        MemoryConnection {
            tx: Tx::Bounded(a_tx),
            rx: Rx::Unbounded(a_rx),
        },
        MemoryConnection {
            tx: Tx::Unbounded(b_tx),
            rx: Rx::Bounded(b_rx),
        },
    )
}

#[async_trait]
impl Connection for MemoryConnection {
    async fn recv(&mut self) -> Result<Message, TransportError> {
        let next = match &mut self.rx {
            Rx::Unbounded(rx) => rx.recv().await,
            Rx::Bounded(rx) => rx.recv().await,
        };
        next.ok_or(TransportError::Closed)
    }

    async fn send(&mut self, message: &Message) -> Result<(), TransportError> {
        let sent = match &self.tx {
            Tx::Unbounded(tx) => tx.send(message.clone()).is_ok(),
            Tx::Bounded(tx) => tx.send(message.clone()).await.is_ok(),
        };
        if sent {
            Ok(())
        } else {
            Err(TransportError::Closed)
        }
    }
}
