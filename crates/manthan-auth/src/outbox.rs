//! Runs mail work off the request path (GAP-10).

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Semaphore, watch};

use crate::{EmailMessage, Mailer};

/// Work waiting or running at most; more is dropped with a warning.
const MAX_PENDING: usize = 1000;
const CONCURRENT: usize = 4;
/// A mailer that hangs must not hold a slot for ever.
const SEND_TIMEOUT: Duration = Duration::from_mins(1);

#[derive(Clone)]
pub struct Outbox {
    mailer: Arc<dyn Mailer>,
    slots: Arc<Semaphore>,
    pending: watch::Sender<usize>,
}

/// Counts a job as done even if it panics.
struct Pending(watch::Sender<usize>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

impl Outbox {
    pub fn new(mailer: Arc<dyn Mailer>) -> Self {
        Self {
            mailer,
            slots: Arc::new(Semaphore::new(CONCURRENT)),
            pending: watch::Sender::new(0),
        }
    }

    /// Runs `work` in the background and returns at once.
    pub fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut accepted = false;
        self.pending.send_modify(|n| {
            accepted = *n < MAX_PENDING;
            *n += usize::from(accepted);
        });
        if !accepted {
            tracing::warn!("the background queue is full; dropped a message");
            return;
        }
        let pending = Pending(self.pending.clone());
        let slots = Arc::clone(&self.slots);
        tokio::spawn(async move {
            let _pending = pending;
            let _slot = slots.acquire_owned().await;
            work.await;
        });
    }

    pub fn send(&self, message: EmailMessage) {
        let outbox = self.clone();
        self.spawn(async move { outbox.deliver(message).await });
    }

    /// Sends now; for work that is already in the background. Failures are only logged.
    pub async fn deliver(&self, message: EmailMessage) {
        let kind = message.kind;
        match tokio::time::timeout(SEND_TIMEOUT, self.mailer.send(message)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(?kind, %error, "could not send a mail"),
            Err(_) => tracing::warn!(?kind, "sending a mail timed out"),
        }
    }

    /// Waits until nothing is queued or running.
    pub async fn drain(&self) {
        let mut pending = self.pending.subscribe();
        let _ = pending.wait_for(|n| *n == 0).await;
    }
}
