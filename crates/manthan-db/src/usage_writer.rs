//! The batched usage writer: the request path hands over an event and never waits for the database.
//!
//! Refused requests can come by the million (one misbehaving client, a load test), so they need
//! not take a row each: [`UsageWriter::record_rejection`] only counts them in memory, per
//! [`RejectionBucket`], and each write adds the counts to one `usage_rejections` row per bucket.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use tokio::sync::{Mutex, Notify, mpsc};
use tokio::task::JoinHandle;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

use crate::repo::{RepoError, Repos, UsageRepo};
use crate::rows::{NewUsageEvent, RejectionBucket, RejectionCount};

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
    /// Distinct buckets of refused requests counted between two writes. Beyond it a refusal is
    /// counted in the "other" bucket of its model, error and minute, so memory stays bounded by
    /// this plus models × error codes. At least 1.
    pub max_rejection_buckets: usize,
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
            max_rejection_buckets: 10_000,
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
    tally: std::sync::Mutex<Tally>,
}

/// Refused requests counted since the last write.
#[derive(Debug, Default)]
struct Tally {
    counts: HashMap<RejectionBucket, u64>,
    max_buckets: usize,
    /// After a shutdown nothing is counted any more.
    closed: bool,
}

impl Tally {
    /// Counts one refusal; `false` once closed.
    fn add(&mut self, bucket: RejectionBucket) -> bool {
        if self.closed {
            return false;
        }
        let bucket = if self.counts.len() < self.max_buckets || self.counts.contains_key(&bucket) {
            bucket
        } else {
            bucket.other()
        };
        *self.counts.entry(bucket).or_default() += 1;
        true
    }

    fn take(&mut self) -> Vec<RejectionCount> {
        self.counts
            .drain()
            .map(|(bucket, requests)| RejectionCount { bucket, requests })
            .collect()
    }
}

fn total(counts: &[RejectionCount]) -> u64 {
    counts.iter().map(|c| c.requests).sum()
}

impl UsageWriter {
    /// Starts the background task. Must be called inside a Tokio runtime.
    pub fn spawn(repos: &Repos, options: UsageWriterOptions) -> Self {
        let (queue, events) = mpsc::channel(options.capacity.max(1));
        let shared = Arc::new(Shared::default());
        shared.tally().max_buckets = options.max_rejection_buckets.max(1);
        let worker = Worker {
            usage: repos.usage.clone(),
            shared: shared.clone(),
            events,
            batch: Vec::new(),
            rejections: Vec::new(),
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

    /// Counts a refused request (status `rejected`) towards its bucket instead of queueing a row.
    /// Never blocks for long and never fails: after [`Self::shutdown`] it is dropped and counted.
    pub fn record_rejection(&self, event: &NewUsageEvent) {
        if !self.shared.tally().add(RejectionBucket::of(event)) {
            self.shared.drop_events(1);
        }
    }

    /// Events lost so far: queue full, recorded after shutdown, or refused by the database.
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// Events stored so far, counted refusals included.
    pub fn written(&self) -> u64 {
        self.shared.written.load(Ordering::Relaxed)
    }

    /// Stops accepting events, writes the queued ones and returns when that is done, or after
    /// [`UsageWriterOptions::shutdown_timeout`]: events not written by then count as dropped.
    pub async fn shutdown(&self) {
        self.shared.tally().closed = true;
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
        self.wrote_requests(n as u64);
    }

    fn wrote_requests(&self, n: u64) {
        self.written.fetch_add(n, Ordering::Relaxed);
    }

    fn drop_events(&self, n: usize) {
        self.drop_requests(n as u64);
    }

    fn drop_requests(&self, n: u64) {
        self.dropped.fetch_add(n, Ordering::Relaxed);
    }

    /// The lock is held for a map update only, so a panic cannot leave the map half-changed.
    fn tally(&self) -> std::sync::MutexGuard<'_, Tally> {
        self.tally.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Worker {
    usage: Arc<dyn UsageRepo>,
    shared: Arc<Shared>,
    events: mpsc::Receiver<NewUsageEvent>,
    /// Received, not yet written. Never longer than `max_batch`.
    batch: Vec<NewUsageEvent>,
    /// Counted refusals taken from the tally and not written yet (the database was away). The
    /// tally is not taken again until these are written, so this stays as bounded as the tally.
    rejections: Vec<RejectionCount>,
    max_batch: usize,
    shutdown_timeout: Duration,
}

/// However the task ends, also aborted in the middle of a write, what it still holds is counted.
impl Drop for Worker {
    fn drop(&mut self) {
        self.events.close();
        let mut lost = self.batch.len() as u64 + total(&self.rejections);
        while self.events.try_recv().is_ok() {
            lost += 1;
        }
        let mut tally = self.shared.tally();
        tally.closed = true;
        lost += total(&tally.take());
        drop(tally);
        if lost > 0 {
            self.shared.drop_requests(lost);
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
                _ = tick.tick() => {
                    self.flush().await;
                    self.flush_rejections().await;
                }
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

    /// Writes the batch, the rest of the closed queue and the counted refusals, however many tries
    /// it takes.
    async fn drain(&mut self) {
        loop {
            while self.batch.len() < self.max_batch {
                let Some(event) = self.events.recv().await else {
                    break;
                };
                self.batch.push(event);
            }
            if self.batch.is_empty() {
                break;
            }
            self.flush().await;
            if !self.batch.is_empty() {
                sleep(SHUTDOWN_RETRY).await;
            }
        }
        self.shared.tally().closed = true;
        loop {
            self.flush_rejections().await;
            if self.rejections.is_empty() && self.shared.tally().counts.is_empty() {
                return;
            }
            sleep(SHUTDOWN_RETRY).await;
        }
    }

    /// Adds the counted refusals to their rows. Counts the database could not take now are kept
    /// for the next try; only a count that can never be stored is dropped.
    async fn flush_rejections(&mut self) {
        if self.rejections.is_empty() {
            self.rejections = self.shared.tally().take();
        }
        if self.rejections.is_empty() {
            return;
        }
        match self.usage.add_rejections(self.rejections.clone()).await {
            Ok(()) => {
                self.shared.wrote_requests(total(&self.rejections));
                self.rejections.clear();
                return;
            }
            Err(error) if !is_refusal(&error) => {
                let waiting = total(&self.rejections);
                tracing::warn!(%error, waiting, "counted refusals not written, will retry");
                return;
            }
            Err(_) => {}
        }
        // A key or user deleted in between: count it in the "other" bucket instead.
        while let Some(count) = self.rejections.first().cloned() {
            let other = RejectionCount {
                bucket: count.bucket.other(),
                requests: count.requests,
            };
            let result = match self.usage.add_rejections(vec![count.clone()]).await {
                Err(RepoError::ForeignKey(_)) if other != count => {
                    self.usage.add_rejections(vec![other]).await
                }
                result => result,
            };
            match result {
                Ok(()) => self.shared.wrote_requests(count.requests),
                Err(error) if is_refusal(&error) => {
                    self.shared.drop_requests(count.requests);
                    tracing::error!(%error, "counted refusals refused");
                }
                Err(error) => {
                    tracing::warn!(%error, "counted refusals not written, will retry");
                    return;
                }
            }
            self.rejections.remove(0);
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
