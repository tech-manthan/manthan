//! The batched usage writer: the request path hands over an event and never waits for the database.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{Mutex, Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval};

use crate::repo::{HealthRepo, RepoError, Repos, UsageRepo};
use crate::rows::NewUsageEvent;

/// Sizes and timing of a [`UsageWriter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsageWriterOptions {
    /// Events that may wait for the writer. A full queue drops new events. At least 1.
    pub capacity: usize,
    /// Write as soon as this many events are waiting. At least 1.
    pub max_batch: usize,
    /// Write whatever is waiting this often.
    pub flush_interval: Duration,
}

impl Default for UsageWriterOptions {
    fn default() -> Self {
        Self {
            capacity: 10_000,
            max_batch: 200,
            flush_interval: Duration::from_secs(1),
        }
    }
}

/// Writes usage events in batches from a background task.
///
/// The telemetry crate wraps this in its `UsageSink`: [`Self::record`] has the same contract, and
/// [`Self::dropped`] feeds the metric. Call [`Self::shutdown`] before closing the pool.
#[derive(Debug)]
pub struct UsageWriter {
    queue: mpsc::Sender<NewUsageEvent>,
    shared: Arc<Shared>,
    task: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Debug, Default)]
struct Shared {
    written: AtomicU64,
    dropped: AtomicU64,
    stop: Notify,
}

impl UsageWriter {
    /// Starts the background task. Must be called inside a Tokio runtime.
    pub fn spawn(repos: &Repos, options: UsageWriterOptions) -> Self {
        let (queue, events) = mpsc::channel(options.capacity.max(1));
        let shared = Arc::new(Shared::default());
        let worker = Worker {
            usage: repos.usage.clone(),
            health: repos.health.clone(),
            shared: shared.clone(),
            events,
            batch: Vec::new(),
            max_batch: options.max_batch.max(1),
        };
        // A zero interval panics in tokio.
        let every = options.flush_interval.max(Duration::from_millis(1));
        Self {
            queue,
            shared,
            task: Mutex::new(Some(tokio::spawn(worker.run(every)))),
        }
    }

    /// Queues an event. Never blocks: when the queue is full, or after [`Self::shutdown`], the event
    /// is dropped and counted.
    pub fn record(&self, event: NewUsageEvent) {
        if self.queue.try_send(event).is_err() {
            self.shared.drop_events(1);
        }
    }

    /// Events lost so far: queue full, recorded after shutdown, or refused by the database.
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// Events stored so far.
    pub fn written(&self) -> u64 {
        self.shared.written.load(Ordering::Relaxed)
    }

    /// Stops accepting events, writes the queued ones and returns when that is done. Takes as long
    /// as the database does, so callers with a shutdown deadline wrap it in a timeout.
    pub async fn shutdown(&self) {
        self.shared.stop.notify_one();
        let mut task = self.task.lock().await;
        if let Some(handle) = task.as_mut() {
            // Awaited in place, so a cancelled shutdown can be called again.
            if let Err(error) = handle.await {
                tracing::error!(%error, "usage writer task failed");
            }
            *task = None;
        }
    }
}

impl Shared {
    fn drop_events(&self, n: usize) {
        self.dropped.fetch_add(n as u64, Ordering::Relaxed);
    }
}

struct Worker {
    usage: Arc<dyn UsageRepo>,
    health: Arc<dyn HealthRepo>,
    shared: Arc<Shared>,
    events: mpsc::Receiver<NewUsageEvent>,
    /// Received, not yet written. Never longer than `max_batch`.
    batch: Vec<NewUsageEvent>,
    max_batch: usize,
}

impl Worker {
    async fn run(mut self, every: Duration) {
        let mut tick = interval(every);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            // While the database is down the batch stays full: stop receiving, retry on each tick,
            // and let the queue fill up.
            let room = self.batch.len() < self.max_batch;
            tokio::select! {
                () = self.shared.stop.notified() => break,
                _ = tick.tick() => self.flush().await,
                event = self.events.recv(), if room => match event {
                    Some(event) => {
                        self.batch.push(event);
                        if self.batch.len() >= self.max_batch {
                            self.flush().await;
                        }
                    }
                    None => break, // the writer was dropped without a shutdown
                },
            }
        }
        self.events.close();
        loop {
            while self.batch.len() < self.max_batch {
                let Some(event) = self.events.recv().await else {
                    break;
                };
                self.batch.push(event);
            }
            if self.batch.is_empty() {
                return;
            }
            self.flush().await;
            if !self.batch.is_empty() {
                // The database is down and there is no later.
                let lost = self.batch.len() + self.events.len();
                self.shared.drop_events(lost);
                tracing::error!(lost, "usage events lost at shutdown");
                return;
            }
        }
    }

    /// Writes the batch. Keeps it for the next try if the database is unreachable.
    async fn flush(&mut self) {
        if self.batch.is_empty() {
            return;
        }
        let Err(error) = self.usage.insert_batch(self.batch.clone()).await else {
            self.shared
                .written
                .fetch_add(self.batch.len() as u64, Ordering::Relaxed);
            self.batch.clear();
            return;
        };
        if self.health.ping().await.is_err() {
            tracing::warn!(%error, waiting = self.batch.len(), "usage events not written, will retry");
            return;
        }
        // The database works, so one event is bad, and a batch is all or nothing: write them one
        // by one so that the others are still counted against their quotas.
        for event in std::mem::take(&mut self.batch) {
            match self.insert_one(event).await {
                Ok(()) => {
                    self.shared.written.fetch_add(1, Ordering::Relaxed);
                }
                Err(error) => {
                    self.shared.drop_events(1);
                    tracing::error!(%error, "usage event refused");
                }
            }
        }
    }

    /// A key or model can be deleted between the request and the write. The schema would have set
    /// those references to NULL, so do the same and keep the tokens.
    async fn insert_one(&self, event: NewUsageEvent) -> Result<(), RepoError> {
        let bare = NewUsageEvent {
            api_key_id: None,
            model_id: None,
            ..event.clone()
        };
        match self.usage.insert_batch(vec![event.clone()]).await {
            Err(_) if bare != event => self.usage.insert_batch(vec![bare]).await,
            result => result,
        }
    }
}

#[cfg(test)]
#[path = "tests/usage_writer.rs"]
mod tests;
