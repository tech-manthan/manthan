//! [`ChatStops`]: "stop" on a web chat answer, whichever replica receives it.
//!
//! The replica writing an answer notes it under `chat:writing:<conversation>` (its node id, for at
//! most the request time limit). A stop that reaches another replica reads the note and sends a
//! message on channel `events:chat` to the writer, which stops the answer as if the stop had
//! reached it. A new answer in the same conversation on another replica stops the older one, as
//! on one server.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::valkey::{Subscription, Valkey, ValkeyError};

/// Channel of chat stops (after `cluster.key_prefix`).
pub const CHAT_CHANNEL: &str = "events:chat";

/// KEYS[1] note; ARGV node. Deletes the note only if this node wrote it.
const FORGET: &str = r"
if redis.call('GET', KEYS[1]) == ARGV[1] then return redis.call('DEL', KEYS[1]) end
return 0
";

/// One stop, for the replica `target`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stop {
    origin: String,
    target: String,
    conversation: Uuid,
}

/// Notes and stops of the answers this replica writes.
#[derive(Clone)]
pub struct ChatStops {
    valkey: Valkey,
    node_id: String,
}

impl std::fmt::Debug for ChatStops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatStops")
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

impl ChatStops {
    /// For the replica `node_id`.
    #[must_use]
    pub fn new(valkey: Valkey, node_id: String) -> Self {
        Self { valkey, node_id }
    }

    fn note(&self, conversation: Uuid) -> String {
        self.valkey.key(&format!("chat:writing:{conversation}"))
    }

    async fn send(&self, target: String, conversation: Uuid) -> Result<(), ValkeyError> {
        let stop = Stop {
            origin: self.node_id.clone(),
            target,
            conversation,
        };
        let body = serde_json::to_vec(&stop).map_err(|_| ValkeyError::Protocol)?;
        self.valkey.publish(CHAT_CHANNEL, &body).await?;
        Ok(())
    }

    /// This replica started writing an answer in `conversation`, for at most `ttl`. An answer
    /// another replica was still writing there is stopped.
    ///
    /// # Errors
    /// Valkey cannot be reached.
    pub async fn started(&self, conversation: Uuid, ttl: Duration) -> Result<(), ValkeyError> {
        let note = self.note(conversation);
        let ms = u64::try_from(ttl.as_millis())
            .unwrap_or(u64::MAX)
            .max(1)
            .to_string();
        let previous = self
            .valkey
            .cmd(&[
                b"SET",
                note.as_bytes(),
                self.node_id.as_bytes(),
                b"PX",
                ms.as_bytes(),
                b"GET",
            ])
            .await?
            .text()?;
        match previous {
            Some(writer) if writer != self.node_id => self.send(writer, conversation).await,
            _ => Ok(()),
        }
    }

    /// This replica's answer in `conversation` ended.
    ///
    /// # Errors
    /// Valkey cannot be reached.
    pub async fn finished(&self, conversation: Uuid) -> Result<(), ValkeyError> {
        let note = self.note(conversation);
        self.valkey
            .eval(FORGET, &[&note], &[self.node_id.as_bytes()])
            .await?;
        Ok(())
    }

    /// Asks the replica writing an answer in `conversation` to stop it. `false`: no other
    /// replica writes one.
    ///
    /// # Errors
    /// Valkey cannot be reached.
    pub async fn stop(&self, conversation: Uuid) -> Result<bool, ValkeyError> {
        let note = self.note(conversation);
        let writer = self.valkey.cmd(&[b"GET", note.as_bytes()]).await?.text()?;
        match writer {
            Some(writer) if writer != self.node_id => {
                self.send(writer, conversation).await?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

/// Calls `on_stop` with each conversation whose answer another replica asked this one
/// (`node_id`) to stop, until `stop`.
pub fn listen_chat_stops(
    subscription: &Subscription,
    node_id: String,
    stop: CancellationToken,
    on_stop: impl Fn(Uuid) + Send + 'static,
) {
    let mut messages = subscription.messages();
    tokio::spawn(async move {
        loop {
            let message = tokio::select! {
                () = stop.cancelled() => return,
                message = messages.recv() => message,
            };
            match message {
                Ok((channel, payload)) if channel == CHAT_CHANNEL => {
                    match serde_json::from_slice::<Stop>(&payload) {
                        Ok(s) if s.target == node_id => on_stop(s.conversation),
                        Ok(_) => {}
                        Err(error) => tracing::warn!(%error, "unreadable chat stop"),
                    }
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            }
        }
    });
}
