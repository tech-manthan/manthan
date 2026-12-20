use async_trait::async_trait;
use manthan_protocol::manthan::TokenTotals;
use manthan_protocol::manthan::admin::UsageBucket;
use manthan_protocol::time::UnixMillis;
use pretty_assertions::assert_eq;
use std::sync::atomic::AtomicBool;
use tokio::sync::Semaphore;
use tokio::time::{advance, sleep};
use uuid::Uuid;

use super::*;
use crate::rows::{Page, PageReq, UsageEventRow, UsageQuery};
use crate::testing::MemoryDb;
use crate::tests::suite::{T0, new_usage, user};

const SECOND: Duration = Duration::from_secs(1);

/// The fake, with a switch that takes the database down and a gate that makes writes hang.
struct Flaky {
    inner: Repos,
    down: AtomicBool,
    gate: Semaphore,
    batches: std::sync::Mutex<Vec<usize>>,
}

impl Flaky {
    async fn new() -> (Arc<Self>, Repos, Uuid) {
        let inner = MemoryDb::repos();
        let id = user(&inner, "a@x").await;
        let flaky = Arc::new(Self {
            inner: inner.clone(),
            down: AtomicBool::new(false),
            gate: Semaphore::new(Semaphore::MAX_PERMITS),
            batches: std::sync::Mutex::default(),
        });
        let repos = Repos {
            usage: flaky.clone(),
            health: flaky.clone(),
            ..inner
        };
        (flaky, repos, id)
    }

    fn check(&self) -> Result<(), RepoError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(RepoError::Database("down".to_owned()));
        }
        Ok(())
    }

    async fn stored(&self) -> u64 {
        self.inner
            .usage
            .totals_since(UnixMillis(0))
            .await
            .unwrap()
            .0
    }
}

#[async_trait]
impl HealthRepo for Flaky {
    async fn ping(&self) -> Result<(), RepoError> {
        self.check()
    }
}

#[async_trait]
impl UsageRepo for Flaky {
    async fn insert_batch(&self, events: Vec<NewUsageEvent>) -> Result<(), RepoError> {
        self.gate.acquire().await.unwrap().forget();
        self.check()?;
        self.batches.lock().unwrap().push(events.len());
        self.inner.usage.insert_batch(events).await
    }
    async fn tokens_since(&self, u: Uuid, s: UnixMillis) -> Result<TokenTotals, RepoError> {
        self.inner.usage.tokens_since(u, s).await
    }
    async fn aggregate(&self, q: UsageQuery) -> Result<Vec<UsageBucket>, RepoError> {
        self.inner.usage.aggregate(q).await
    }
    async fn events(&self, q: UsageQuery, p: PageReq) -> Result<Page<UsageEventRow>, RepoError> {
        self.inner.usage.events(q, p).await
    }
    async fn totals_since(&self, s: UnixMillis) -> Result<(u64, u64), RepoError> {
        self.inner.usage.totals_since(s).await
    }
    async fn delete_before(&self, b: UnixMillis) -> Result<u64, RepoError> {
        self.inner.usage.delete_before(b).await
    }
}

fn options(capacity: usize, max_batch: usize) -> UsageWriterOptions {
    UsageWriterOptions {
        capacity,
        max_batch,
        flush_interval: SECOND,
    }
}

/// Lets the writer task run without moving the paused clock far.
async fn settle() {
    sleep(Duration::from_millis(1)).await;
}

#[tokio::test(start_paused = true)]
async fn flushes_when_the_batch_is_full_or_after_the_interval() {
    let (db, repos, id) = Flaky::new().await;
    let writer = UsageWriter::spawn(&repos, options(100, 3));
    settle().await;
    for _ in 0..4 {
        writer.record(new_usage(id, T0));
    }
    settle().await;
    assert_eq!(*db.batches.lock().unwrap(), [3]);
    advance(SECOND).await;
    settle().await;
    assert_eq!(*db.batches.lock().unwrap(), [3, 1]);
    assert_eq!((writer.written(), writer.dropped()), (4, 0));
    // Nothing to write, nothing written.
    advance(5 * SECOND).await;
    settle().await;
    assert_eq!(db.batches.lock().unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_and_counts_without_blocking() {
    let (db, repos, id) = Flaky::new().await;
    db.gate.forget_permits(Semaphore::MAX_PERMITS);
    let writer = UsageWriter::spawn(&repos, options(5, 2));
    settle().await; // past the interval's immediate first tick
    for _ in 0..2 {
        writer.record(new_usage(id, T0));
    }
    settle().await; // the task now hangs in the first write
    for _ in 0..12 {
        writer.record(new_usage(id, T0)); // returns at once: it is not async
    }
    assert_eq!(writer.dropped(), 7);
    db.gate.add_permits(100);
    writer.shutdown().await;
    assert_eq!((writer.written(), db.stored().await), (7, 7));
}

#[tokio::test(start_paused = true)]
async fn shutdown_drains_the_queue_and_later_events_are_counted_as_dropped() {
    let (db, repos, id) = Flaky::new().await;
    let writer = UsageWriter::spawn(&repos, options(100, 10));
    for _ in 0..25 {
        writer.record(new_usage(id, T0));
    }
    tokio::join!(writer.shutdown(), writer.shutdown());
    assert_eq!(db.stored().await, 25);
    writer.record(new_usage(id, T0));
    writer.shutdown().await;
    assert_eq!((writer.written(), writer.dropped()), (25, 1));
}

#[tokio::test(start_paused = true)]
async fn an_outage_keeps_the_batch_and_a_shutdown_during_it_reports_the_loss() {
    let (db, repos, id) = Flaky::new().await;
    let writer = UsageWriter::spawn(&repos, options(100, 2));
    settle().await;
    db.down.store(true, Ordering::SeqCst);
    for _ in 0..5 {
        writer.record(new_usage(id, T0));
    }
    advance(3 * SECOND).await;
    settle().await;
    assert_eq!((writer.written(), writer.dropped()), (0, 0));
    db.down.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        advance(SECOND).await;
        settle().await;
    }
    assert_eq!((writer.written(), writer.dropped()), (5, 0));

    db.down.store(true, Ordering::SeqCst);
    for _ in 0..5 {
        writer.record(new_usage(id, T0));
    }
    writer.shutdown().await;
    assert_eq!((writer.written(), writer.dropped()), (5, 5));
}

#[tokio::test(start_paused = true)]
async fn one_bad_event_does_not_lose_the_batch() {
    let (db, repos, id) = Flaky::new().await;
    let writer = UsageWriter::spawn(&repos, options(100, 10));
    writer.record(new_usage(id, T0));
    writer.record(new_usage(Uuid::nil(), T0)); // no such user
    writer.record(NewUsageEvent {
        api_key_id: Some(Uuid::now_v7()), // deleted since the request
        prompt_tokens: 7,
        completion_tokens: 0,
        ..new_usage(id, UnixMillis(T0.0 + 1))
    });
    writer.shutdown().await;
    assert_eq!((writer.written(), writer.dropped()), (2, 1));
    let late = repos.usage.tokens_since(id, UnixMillis(T0.0 + 1)).await;
    assert_eq!(late.unwrap().total_tokens, 7);
    assert_eq!(db.stored().await, 2);
}
