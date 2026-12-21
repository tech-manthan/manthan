//! Runs mail work off the request path (GAP-10).

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{Semaphore, watch};

use crate::{EmailMessage, Mailer};

/// Who asked for the work, so that a flood from one kind cannot crowd out the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Producer {
    /// A signed-in user, an admin or the server itself: verification mail, invites, alerts.
    Known,
    /// Nobody signed in: forgot password and waitlist requests.
    Anonymous,
}

/// Work waiting or running at most, per producer; more is dropped with a warning.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub known: usize,
    pub anonymous: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            known: 1000,
            anonymous: 200,
        }
    }
}

/// Running at once, per producer.
const CONCURRENT: usize = 4;
const CONCURRENT_ANONYMOUS: usize = 2;
/// A mailer that hangs must not hold a slot for ever.
const SEND_TIMEOUT: Duration = Duration::from_mins(1);

/// One budget: how much may wait or run, and how much may run at once.
struct Lane {
    max: usize,
    slots: Arc<Semaphore>,
}

#[derive(Clone)]
pub struct Outbox {
    mailer: Arc<dyn Mailer>,
    known: Arc<Lane>,
    anonymous: Arc<Lane>,
    /// Work waiting or running: `[known, anonymous]`.
    pending: watch::Sender<[usize; 2]>,
}

/// Counts a job as done even if it panics.
struct Pending(watch::Sender<[usize; 2]>, usize);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.send_modify(|n| n[self.1] -= 1);
    }
}

impl Outbox {
    pub fn new(mailer: Arc<dyn Mailer>) -> Self {
        Self::with_limits(mailer, Limits::default())
    }

    pub fn with_limits(mailer: Arc<dyn Mailer>, limits: Limits) -> Self {
        let lane = |max, slots| {
            Arc::new(Lane {
                max,
                slots: Arc::new(Semaphore::new(slots)),
            })
        };
        Self {
            mailer,
            known: lane(limits.known, CONCURRENT),
            anonymous: lane(limits.anonymous, CONCURRENT_ANONYMOUS),
            pending: watch::Sender::new([0, 0]),
        }
    }

    /// Runs `work` in the background and returns at once.
    pub fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.spawn_for(Producer::Known, work);
    }

    /// The same, on the budget of `producer`.
    pub fn spawn_for(&self, producer: Producer, work: impl Future<Output = ()> + Send + 'static) {
        let (lane, index) = match producer {
            Producer::Known => (&self.known, 0),
            Producer::Anonymous => (&self.anonymous, 1),
        };
        let mut accepted = false;
        self.pending.send_modify(|n| {
            accepted = n[index] < lane.max;
            n[index] += usize::from(accepted);
        });
        if !accepted {
            tracing::warn!(?producer, "the background queue is full; dropped a message");
            return;
        }
        let pending = Pending(self.pending.clone(), index);
        let slots = Arc::clone(&lane.slots);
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
        let _ = pending.wait_for(|n| *n == [0, 0]).await;
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::testing::RecordingMailer;
    use crate::{EmailKind, MailError, emails};

    /// Holds every send until opened.
    struct Gate {
        open: Semaphore,
        recorded: RecordingMailer,
    }

    #[async_trait]
    impl Mailer for Gate {
        async fn send(&self, message: EmailMessage) -> Result<(), MailError> {
            drop(self.open.acquire().await);
            self.recorded.send(message).await
        }
    }

    #[tokio::test]
    async fn anonymous_work_cannot_crowd_out_known_mail() {
        let gate = Arc::new(Gate {
            open: Semaphore::new(0),
            recorded: RecordingMailer::default(),
        });
        let limits = Limits {
            known: 2,
            anonymous: 1,
        };
        let outbox = Outbox::with_limits(gate.clone(), limits);
        for _ in 0..5 {
            let (o, mail) = (outbox.clone(), emails::reset("a@x.test", "https://l"));
            outbox.spawn_for(Producer::Anonymous, async move { o.deliver(mail).await });
        }
        for _ in 0..3 {
            outbox.send(emails::verify("b@x.test", "https://l"));
        }
        gate.open.add_permits(Semaphore::MAX_PERMITS);
        outbox.drain().await;
        let sent = gate.recorded.sent();
        let count = |kind| sent.iter().filter(|m| m.kind == kind).count();
        assert_eq!(count(EmailKind::PasswordReset), 1);
        assert_eq!(count(EmailKind::VerifyEmail), 2);
    }
}
