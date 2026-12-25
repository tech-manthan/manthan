//! Telling the other replicas that a flag changed (`docs/specs/server-v1.md` § Cluster mode).
//!
//! Every replica already polls the database for overrides and rules every 2 s. A
//! [`FlagChangeFeed`] makes a change visible at once: the replica that wrote it publishes a
//! [`FlagChange`], and every subscriber reloads its database layer immediately. Losing a message
//! is harmless, because the poll still catches up. One server uses [`LocalFlagChangeFeed`]; a
//! cluster uses Valkey pub/sub behind the same trait.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// One published change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagChange {
    /// The publishing replica, so it can skip its own message.
    pub origin: String,
    /// The keys whose override or rules changed; empty = reload everything.
    pub keys: Vec<String>,
}

/// Why publishing failed. Never fatal: the database poll still delivers the change.
#[derive(thiserror::Error, Debug, Clone, PartialEq, Eq)]
#[error("flag change feed: {0}")]
pub struct FeedError(pub String);

/// Publish and subscribe for flag changes.
#[async_trait]
pub trait FlagChangeFeed: Send + Sync + 'static {
    /// Sends to every subscriber, this replica's included.
    async fn publish(&self, change: FlagChange) -> Result<(), FeedError>;
    /// A receiver of every change published after this call. A lagging receiver gets
    /// `RecvError::Lagged` and should reload everything.
    fn subscribe(&self) -> broadcast::Receiver<FlagChange>;
}

/// The feed of a single server: an in-process broadcast channel. Tests share one between two
/// flag services to play two replicas.
#[derive(Debug)]
pub struct LocalFlagChangeFeed {
    sender: broadcast::Sender<FlagChange>,
}

impl Default for LocalFlagChangeFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalFlagChangeFeed {
    /// A feed that buffers 256 changes per subscriber.
    #[must_use]
    pub fn new() -> Self {
        Self {
            sender: broadcast::channel(256).0,
        }
    }
}

#[async_trait]
impl FlagChangeFeed for LocalFlagChangeFeed {
    async fn publish(&self, change: FlagChange) -> Result<(), FeedError> {
        // No subscriber is not an error.
        let _ = self.sender.send(change);
        Ok(())
    }

    fn subscribe(&self) -> broadcast::Receiver<FlagChange> {
        self.sender.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_subscriber_hears_a_change() {
        let feed = LocalFlagChangeFeed::new();
        feed.publish(FlagChange {
            origin: "a".into(),
            keys: vec![],
        })
        .await
        .unwrap();
        let (mut one, mut two) = (feed.subscribe(), feed.subscribe());
        let change = FlagChange {
            origin: "a".into(),
            keys: vec!["chat.memory.enabled".into()],
        };
        feed.publish(change.clone()).await.unwrap();
        assert_eq!(one.recv().await.unwrap(), change);
        assert_eq!(two.recv().await.unwrap(), change);
    }
}
