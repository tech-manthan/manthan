//! The batched usage writer: the request path hands over an event and never waits for the database.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::{Mutex, Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

use crate::repo::{RepoError, Repos, UsageRepo};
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
    /// How long [`UsageWriter::shutdown`] goes on trying. What is not written by then is lost. Longer
    /// than `database.sqlite_busy_timeout`, or one held lock uses it up.
    pub shutdown_timeout: Duration,
}

/// Between two tries during a shutdown.
const SHUTDOWN_RETRY: Duration = Duration::from_millis(100);

impl Default for UsageWriterOptions {
    fn default() -> Self {
        Self {
            capacity: 10_000,
            max_batch: 200,
            flush_interval: Duration::from_secs(1),
            shutdown_timeout: Duration::from_secs(10),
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
    shutdown_timeout: Duration,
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
            shared: shared.clone(),
            events,
            batch: Vec::new(),
            max_batch: options.max_batch.max(1),
            shutdown_timeout: options.shutdown_timeout,
        };
        // A zero interval panics in tokio.
        let every = options.flush_interval.max(Duration::from_millis(1));
        Self {
            queue,
            shared,
            task: Mutex::new(Some(tokio::spawn(worker.run(every)))),
            shutdown_timeout: options.shutdown_timeout,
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

    /// Stops accepting events, writes the queued ones and returns when that is done, or after
    /// [`UsageWriterOptions::shutdown_timeout`]: events not written by then count as dropped.
    pub async fn shutdown(&self) {
        self.shared.stop.notify_one();
        let mut task = self.task.lock().await;
        if let Some(handle) = task.as_mut() {
            // Awaited in place, so a cancelled shutdown can be called again.
            let result = if let Ok(result) = timeout(self.shutdown_timeout, &mut *handle).await {
                result
            } else {
                handle.abort();
                handle.await
            };
            if let Err(error) = result.or_else(|e| if e.is_cancelled() { Ok(()) } else { Err(e) }) {
                tracing::error!(%error, "usage writer task failed");
            }
            *task = None;
        }
    }
}

impl Shared {
    fn wrote(&self, n: usize) {
        self.written.fetch_add(n as u64, Ordering::Relaxed);
    }

    fn drop_events(&self, n: usize) {
        self.dropped.fetch_add(n as u64, Ordering::Relaxed);
    }
}

struct Worker {
    usage: Arc<dyn UsageRepo>,
    shared: Arc<Shared>,
    events: mpsc::Receiver<NewUsageEvent>,
    /// Received, not yet written. Never longer than `max_batch`.
    batch: Vec<NewUsageEvent>,
    max_batch: usize,
    shutdown_timeout: Duration,
}

/// However the task ends, also aborted in the middle of a write, what it still holds is counted.
impl Drop for Worker {
    fn drop(&mut self) {
        self.events.close();
        let mut lost = self.batch.len();
        while self.events.try_recv().is_ok() {
            lost += 1;
        }
        if lost > 0 {
            self.shared.drop_events(lost);
            tracing::error!(lost, "usage events lost at shutdown");
        }
    }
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
        // Bounded here too: a writer dropped without a shutdown has nobody waiting for it.
        let _ = timeout(self.shutdown_timeout, self.drain()).await;
    }

    /// Writes the batch and the rest of the closed queue, however many tries it takes.
    async fn drain(&mut self) {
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
                sleep(SHUTDOWN_RETRY).await;
            }
        }
    }

    /// Writes the batch. Events the database could not take now stay in it for the next try; only
    /// an event that can never be stored is dropped.
    async fn flush(&mut self) {
        if self.batch.is_empty() {
            return;
        }
        match self.usage.insert_batch(self.batch.clone()).await {
            Ok(()) => {
                self.shared.wrote(self.batch.len());
                self.batch.clear();
                return;
            }
            Err(error) if !is_refusal(&error) => return self.will_retry(&error),
            Err(_) => {}
        }
        // One event is bad, and a batch is all or nothing: write them one by one so that the others
        // are still counted against their quotas.
        while let Some(event) = self.batch.first() {
            match self.insert_one(event).await {
                Ok(()) => self.shared.wrote(1),
                Err(error) if is_refusal(&error) => {
                    self.shared.drop_events(1);
                    tracing::error!(%error, "usage event refused");
                }
                Err(error) => return self.will_retry(&error),
            }
            self.batch.remove(0);
        }
    }

    fn will_retry(&self, error: &RepoError) {
        tracing::warn!(%error, waiting = self.batch.len(), "usage events not written, will retry");
    }

    /// A key or model can be deleted between the request and the write. The schema would have set
    /// those references to NULL, so do the same and keep the tokens.
    async fn insert_one(&self, event: &NewUsageEvent) -> Result<(), RepoError> {
        let bare = NewUsageEvent {
            api_key_id: None,
            model_id: None,
            ..event.clone()
        };
        match self.usage.insert_batch(vec![event.clone()]).await {
            Err(RepoError::ForeignKey(_)) if bare != *event => {
                self.usage.insert_batch(vec![bare]).await
            }
            result => result,
        }
    }
}

/// The database works and refuses an event, as opposed to being unreachable, locked or read-only.
fn is_refusal(error: &RepoError) -> bool {
    matches!(
        error,
        RepoError::ForeignKey(_) | RepoError::Constraint(_) | RepoError::Conflict(_)
    )
}

#[cfg(test)]
#[path = "tests/usage_writer.rs"]
mod tests;
