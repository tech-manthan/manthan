//! Runs mail work off the request path (GAP-10), and delivers mail with retries (`[email.retry]`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use manthan_config::EmailConfig;
use manthan_protocol::manthan::admin::EmailErrorClass;
use manthan_protocol::time::{Clock, UnixMillis};
use tokio::sync::{Semaphore, watch};

use crate::bounded::lock;
use crate::mail::class_label;
use crate::{EmailMessage, MailError, Mailer};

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

/// How one mail is delivered: `email.send_timeout` and `[email.retry]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Delivery {
    /// One attempt at most; a mailer that hangs must not hold a slot for ever.
    pub send_timeout: Duration,
    /// Tries, the first included.
    pub attempts: u32,
    /// Wait before the second try, doubled for each further one.
    pub initial_backoff: Duration,
    /// Longest wait.
    pub max_backoff: Duration,
}

impl Delivery {
    /// From `[email]`.
    pub fn from_config(email: &EmailConfig) -> Self {
        Self {
            send_timeout: email.send_timeout,
            attempts: email.retry.attempts.max(1),
            initial_backoff: email.retry.initial_backoff,
            max_backoff: email.retry.max_backoff,
        }
    }

    /// The wait after failed try number `failed` (1 = the first).
    pub fn backoff(&self, failed: u32) -> Duration {
        let factor = 2u32.saturating_pow(failed.saturating_sub(1));
        self.initial_backoff
            .saturating_mul(factor)
            .min(self.max_backoff)
    }
}

impl Default for Delivery {
    fn default() -> Self {
        Self::from_config(&EmailConfig::default())
    }
}

/// What happened to mail since the server started (`GET /admin/email/status`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MailHealth {
    /// Mails delivered.
    pub sent: u64,
    /// Mails given up on.
    pub failed: u64,
    /// Last delivery.
    pub last_success: Option<UnixMillis>,
    /// Last failed attempt, retried or not.
    pub last_failure: Option<UnixMillis>,
    /// Class of the last failed attempt.
    pub last_error: Option<EmailErrorClass>,
}

/// Running at once, per producer.
const CONCURRENT: usize = 4;
const CONCURRENT_ANONYMOUS: usize = 2;

/// One budget: how much may wait or run, and how much may run at once.
struct Lane {
    max: usize,
    slots: Arc<Semaphore>,
}

#[derive(Clone)]
pub struct Outbox {
    mailer: Arc<dyn Mailer>,
    clock: Arc<dyn Clock>,
    delivery: Delivery,
    health: Arc<Mutex<MailHealth>>,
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
    pub fn new(mailer: Arc<dyn Mailer>, clock: Arc<dyn Clock>, delivery: Delivery) -> Self {
        Self::with_limits(mailer, clock, delivery, Limits::default())
    }

    pub fn with_limits(
        mailer: Arc<dyn Mailer>,
        clock: Arc<dyn Clock>,
        delivery: Delivery,
        limits: Limits,
    ) -> Self {
        let lane = |max, slots| {
            Arc::new(Lane {
                max,
                slots: Arc::new(Semaphore::new(slots)),
            })
        };
        Self {
            mailer,
            clock,
            delivery,
            health: Arc::default(),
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

    /// Sends now, trying transient failures again with backoff; for work that is already in
    /// the background. Failures are only logged, without the recipient or the link.
    pub async fn deliver(&self, message: EmailMessage) {
        let kind = message.kind;
        let mut tried = 1;
        loop {
            let Err(error) = self.attempt(message.clone()).await else {
                return;
            };
            let reason = class_label(error.class());
            if !error.is_transient() || tried >= self.delivery.attempts {
                self.gave_up(error.class());
                tracing::warn!(?kind, reason, attempts = tried, %error, "could not send a mail");
                return;
            }
            let wait = self.delivery.backoff(tried);
            tracing::info!(
                ?kind,
                reason,
                attempt = tried,
                wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                "sending a mail failed; trying again"
            );
            tokio::time::sleep(wait).await;
            tried += 1;
        }
    }

    /// One attempt now, without retries, for an admin who waits for the answer (a test mail).
    pub async fn send_now(&self, message: EmailMessage) -> Result<(), MailError> {
        let sent = self.attempt(message).await;
        if let Err(error) = &sent {
            self.gave_up(error.class());
        }
        sent
    }

    /// One attempt within `email.send_timeout`; updates the health and `manthan_mail_sent_total`.
    async fn attempt(&self, message: EmailMessage) -> Result<(), MailError> {
        let sent = tokio::time::timeout(self.delivery.send_timeout, self.mailer.send(message))
            .await
            .unwrap_or(Err(MailError::Timeout));
        let now = self.clock.now();
        let mut health = lock(&self.health);
        match &sent {
            Ok(()) => {
                health.sent += 1;
                health.last_success = Some(now);
                metrics::counter!("manthan_mail_sent_total").increment(1);
            }
            Err(error) => {
                health.last_failure = Some(now);
                health.last_error = Some(error.class());
            }
        }
        sent
    }

    /// Counts a mail that is not tried again in `manthan_mail_failed_total{reason}`.
    fn gave_up(&self, class: EmailErrorClass) {
        lock(&self.health).failed += 1;
        metrics::counter!("manthan_mail_failed_total", "reason" => class_label(class)).increment(1);
    }

    /// Counts since the start.
    pub fn health(&self) -> MailHealth {
        *lock(&self.health)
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

    use std::sync::atomic::{AtomicU32, Ordering};

    use manthan_protocol::time::FakeClock;

    use super::*;
    use crate::emails::{Brand, Composer};
    use crate::testing::RecordingMailer;
    use crate::{EmailKind, MailError};

    fn outbox(mailer: Arc<dyn Mailer>, delivery: Delivery) -> Outbox {
        Outbox::new(mailer, Arc::new(FakeClock::new(UnixMillis(1000))), delivery)
    }

    /// Fails the first `failures` sends with `error`, then delivers.
    struct Flaky {
        failures: u32,
        error: MailError,
        calls: AtomicU32,
        recorded: RecordingMailer,
    }

    impl Flaky {
        fn new(failures: u32, error: MailError) -> Arc<Self> {
            Arc::new(Self {
                failures,
                error,
                calls: AtomicU32::new(0),
                recorded: RecordingMailer::default(),
            })
        }
    }

    #[async_trait]
    impl Mailer for Flaky {
        async fn send(&self, message: EmailMessage) -> Result<(), MailError> {
            if self.calls.fetch_add(1, Ordering::SeqCst) < self.failures {
                return Err(self.error.clone());
            }
            self.recorded.send(message).await
        }
    }

    fn delivery(attempts: u32) -> Delivery {
        Delivery {
            send_timeout: Duration::from_secs(5),
            attempts,
            initial_backoff: Duration::from_secs(5),
            max_backoff: Duration::from_secs(12),
        }
    }

    fn mail() -> EmailMessage {
        Composer::new(&Brand::default(), true).verify("a@x.test", "https://l")
    }

    #[test]
    fn backoff_doubles_up_to_the_cap() {
        let d = delivery(5);
        let waits: Vec<u64> = (1..=4).map(|n| d.backoff(n).as_secs()).collect();
        assert_eq!(waits, [5, 10, 12, 12]);
        assert_eq!(d.backoff(40), Duration::from_secs(12));
    }

    #[tokio::test(start_paused = true)]
    async fn transient_failures_are_retried_with_backoff() {
        for error in [
            MailError::Transport("the connection failed".to_owned()),
            MailError::Timeout,
            MailError::Temporary("status 451".to_owned()),
        ] {
            let flaky = Flaky::new(2, error.clone());
            let outbox = outbox(flaky.clone(), delivery(3));
            let started = tokio::time::Instant::now();
            outbox.deliver(mail()).await;
            assert_eq!(flaky.recorded.sent().len(), 1, "{error:?}");
            assert_eq!(flaky.calls.load(Ordering::SeqCst), 3);
            assert_eq!(started.elapsed(), Duration::from_secs(15), "5 s, then 10 s");
            let health = outbox.health();
            assert_eq!((health.sent, health.failed), (1, 0));
            assert_eq!(health.last_error, Some(error.class()));
            assert_eq!(health.last_success, Some(UnixMillis(1000)));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn permanent_failures_are_not_retried() {
        for error in [
            MailError::Rejected("status 554".to_owned()),
            MailError::Auth("status 535".to_owned()),
            MailError::Tls("TLS failed".to_owned()),
            MailError::Invalid("invalid recipient".to_owned()),
        ] {
            let flaky = Flaky::new(10, error.clone());
            let outbox = outbox(flaky.clone(), delivery(4));
            outbox.deliver(mail()).await;
            assert_eq!(flaky.calls.load(Ordering::SeqCst), 1, "{error:?}");
            let health = outbox.health();
            assert_eq!((health.sent, health.failed), (0, 1));
            assert_eq!(health.last_error, Some(error.class()));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn retries_stop_after_the_last_attempt() {
        let flaky = Flaky::new(10, MailError::Timeout);
        let outbox = outbox(flaky.clone(), delivery(3));
        outbox.deliver(mail()).await;
        assert_eq!(flaky.calls.load(Ordering::SeqCst), 3);
        assert_eq!(outbox.health().failed, 1);
    }

    /// Never answers.
    struct Hang;

    #[async_trait]
    impl Mailer for Hang {
        async fn send(&self, _: EmailMessage) -> Result<(), MailError> {
            std::future::pending().await
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_hanging_mailer_times_out_per_attempt() {
        let outbox = outbox(Arc::new(Hang), delivery(1));
        assert_eq!(outbox.send_now(mail()).await, Err(MailError::Timeout));
        assert_eq!(outbox.health().last_error, Some(EmailErrorClass::Timeout));
    }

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
        let clock = Arc::new(FakeClock::new(UnixMillis(0)));
        let outbox = Outbox::with_limits(gate.clone(), clock, Delivery::default(), limits);
        let brand = Brand::default();
        let c = Composer::new(&brand, false);
        for _ in 0..5 {
            let (o, mail) = (outbox.clone(), c.reset("a@x.test", "https://l"));
            outbox.spawn_for(Producer::Anonymous, async move { o.deliver(mail).await });
        }
        for _ in 0..3 {
            outbox.send(c.verify("b@x.test", "https://l"));
        }
        gate.open.add_permits(Semaphore::MAX_PERMITS);
        outbox.drain().await;
        let sent = gate.recorded.sent();
        let count = |kind| sent.iter().filter(|m| m.kind == kind).count();
        assert_eq!(count(EmailKind::PasswordReset), 1);
        assert_eq!(count(EmailKind::VerifyEmail), 2);
    }
}
