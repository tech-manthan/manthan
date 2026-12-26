use async_trait::async_trait;
use manthan_protocol::error::ErrorCode;
use manthan_protocol::manthan::TokenTotals;
use manthan_protocol::manthan::admin::UsageBucket;
use manthan_protocol::time::UnixMillis;
use pretty_assertions::assert_eq;
use std::sync::atomic::AtomicBool;
use tokio::sync::Semaphore;
use tokio::time::{advance, sleep};
use uuid::Uuid;

use super::*;
use crate::rows::{Page, PageReq, UsageEventRow, UsageQuery, UsageStatus};
use crate::testing::MemoryDb;
use crate::tests::suite::{T0, new_model, new_usage, user};

const SECOND: Duration = Duration::from_secs(1);

/// The fake, with a switch that takes the database down and a gate that makes writes hang.
struct Flaky {
    inner: Repos,
    down: AtomicBool,
    gate: Semaphore,
    batches: std::sync::Mutex<Vec<usize>>,
    /// Rows of each successful `add_rejections`.
    counted: std::sync::Mutex<Vec<Vec<RejectionCount>>>,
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
            counted: std::sync::Mutex::default(),
        });
        let repos = Repos {
            usage: flaky.clone(),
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
impl UsageRepo for Flaky {
    async fn insert_batch(&self, events: Vec<NewUsageEvent>) -> Result<(), RepoError> {
        self.gate.acquire().await.unwrap().forget();
        self.check()?;
        self.batches.lock().unwrap().push(events.len());
        self.inner.usage.insert_batch(events).await
    }
    async fn add_rejections(&self, counts: Vec<RejectionCount>) -> Result<(), RepoError> {
        self.gate.acquire().await.unwrap().forget();
        self.check()?;
        self.inner.usage.add_rejections(counts.clone()).await?;
        self.counted.lock().unwrap().push(counts);
        Ok(())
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
        shutdown_timeout: 10 * SECOND,
        max_rejection_buckets: 10_000,
    }
}

fn refused(user_id: Uuid, at: UnixMillis, code: ErrorCode) -> NewUsageEvent {
    NewUsageEvent {
        status: UsageStatus::Rejected,
        error_code: Some(code),
        prompt_tokens: 0,
        completion_tokens: 0,
        ..new_usage(user_id, at)
    }
}

/// Rows per successful write, each sorted by count.
fn rows(db: &Flaky) -> Vec<Vec<u64>> {
    let counted = db.counted.lock().unwrap();
    counted
        .iter()
        .map(|write| {
            let mut n: Vec<u64> = write.iter().map(|c| c.requests).collect();
            n.sort_unstable();
            n
        })
        .collect()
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

#[tokio::test(start_paused = true)]
async fn a_hanging_write_does_not_hang_the_shutdown() {
    let (db, repos, id) = Flaky::new().await;
    db.gate.forget_permits(Semaphore::MAX_PERMITS);
    let writer = UsageWriter::spawn(&repos, options(100, 2));
    settle().await;
    for _ in 0..5 {
        writer.record(new_usage(id, T0));
    }
    settle().await; // the task now hangs in the first write
    let done = tokio::time::timeout(60 * SECOND, writer.shutdown()).await;
    assert!(done.is_ok());
    assert_eq!((writer.written(), writer.dropped()), (0, 5));
    writer.shutdown().await;
    assert_eq!(writer.dropped(), 5);
}

async fn until(what: impl Fn() -> bool) {
    let wait = async {
        while !what() {
            sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(10 * SECOND, wait).await.unwrap();
}

/// Reads work while another process holds the write lock, so a ping says nothing about the batch.
#[tokio::test]
async fn a_locked_database_loses_no_event_and_no_reference() {
    use sqlx::{Connection, Executor};

    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}?mode=rwc", dir.path().join("t.db").display());
    let config = manthan_config::DatabaseConfig {
        url: manthan_config::Secret::new(url.clone()),
        sqlite_busy_timeout: Duration::from_millis(20),
        ..manthan_config::DatabaseConfig::default()
    };
    let db = crate::Database::connect(&config).await.unwrap();
    db.migrate().await.unwrap();
    let repos = db.repos();
    let id = user(&repos, "a@x").await;
    let model = repos.models.create(new_model("m")).await.unwrap().id;
    let event = || NewUsageEvent {
        model_id: Some(model),
        ..new_usage(id, T0)
    };

    let mut other = sqlx::SqliteConnection::connect(&url).await.unwrap();
    other.execute("BEGIN IMMEDIATE").await.unwrap();
    let options = UsageWriterOptions {
        flush_interval: Duration::from_millis(10),
        ..options(100, 3)
    };
    let writer = UsageWriter::spawn(&repos, options);
    for _ in 0..7 {
        writer.record(event());
    }
    sleep(Duration::from_millis(400)).await;
    assert_eq!((writer.written(), writer.dropped()), (0, 0));
    other.execute("ROLLBACK").await.unwrap();
    until(|| writer.written() + writer.dropped() == 7).await;
    assert_eq!((writer.written(), writer.dropped()), (7, 0));

    // The lock goes away during the shutdown.
    other.execute("BEGIN IMMEDIATE").await.unwrap();
    writer.record(event());
    let unlock = async {
        sleep(Duration::from_millis(200)).await;
        other.execute("ROLLBACK").await.unwrap();
    };
    tokio::join!(writer.shutdown(), unlock);
    assert_eq!((writer.written(), writer.dropped()), (8, 0));
    let query = UsageQuery {
        org_id: None,
        team_id: None,
        from: T0,
        to: UnixMillis(T0.0 + 1),
        group_by: crate::rows::UsageGroupBy::Day,
        user_id: None,
        model_name: None,
        status: None,
    };
    let page = PageReq {
        limit: 50,
        after: None,
    };
    let stored = repos.usage.events(query, page).await.unwrap().items;
    assert_eq!(stored.len(), 8);
    assert!(stored.iter().all(|e| e.model_id == Some(model)));
    db.close().await;
}

#[tokio::test(start_paused = true)]
async fn refusals_are_counted_per_bucket_and_written_on_the_tick() {
    let (db, repos, id) = Flaky::new().await;
    let writer = UsageWriter::spawn(&repos, options(100, 10));
    settle().await;
    for _ in 0..1_000 {
        writer.record_rejection(&refused(id, T0, ErrorCode::QueueFull));
    }
    // Same minute, other error; then the next minute.
    writer.record_rejection(&refused(
        id,
        UnixMillis(T0.0 + 59_999),
        ErrorCode::RateLimitExceeded,
    ));
    writer.record_rejection(&refused(
        id,
        UnixMillis(T0.0 + 60_000),
        ErrorCode::QueueFull,
    ));
    settle().await;
    assert!(rows(&db).is_empty(), "nothing is written before the tick");
    assert!(
        db.batches.lock().unwrap().is_empty(),
        "no usage_events row at all"
    );
    advance(SECOND).await;
    settle().await;
    assert_eq!(rows(&db), [vec![1, 1, 1_000]]);
    assert_eq!((writer.written(), writer.dropped()), (1_002, 0));
    assert_eq!(db.stored().await, 1_002);
    // The next write adds to the same rows.
    writer.record_rejection(&refused(id, T0, ErrorCode::QueueFull));
    advance(SECOND).await;
    settle().await;
    assert_eq!(rows(&db).len(), 2);
    assert_eq!(db.stored().await, 1_003);
    let q = UsageQuery {
        from: T0,
        to: UnixMillis(T0.0 + 60_000),
        group_by: crate::rows::UsageGroupBy::User,
        user_id: None,
        model_name: None,
        status: Some(UsageStatus::Rejected),
        org_id: None,
        team_id: None,
    };
    let buckets = repos.usage.aggregate(q).await.unwrap();
    assert_eq!(
        (buckets.len(), buckets[0].requests, buckets[0].rejected),
        (1, 1_002, 1_002)
    );
}

#[tokio::test(start_paused = true)]
async fn beyond_the_cap_refusals_fold_into_the_other_bucket() {
    let (db, repos, a) = Flaky::new().await;
    let b = user(&db.inner, "b@x").await;
    let c = user(&db.inner, "c@x").await;
    let writer = UsageWriter::spawn(
        &repos,
        UsageWriterOptions {
            max_rejection_buckets: 2,
            ..options(100, 10)
        },
    );
    settle().await;
    for who in [a, b, c, c, a] {
        writer.record_rejection(&refused(who, T0, ErrorCode::QueueFull));
    }
    advance(SECOND).await;
    settle().await;
    let counted = db.counted.lock().unwrap().concat();
    let mut seen: Vec<(Option<Uuid>, u64)> = counted
        .iter()
        .map(|r| (r.bucket.user_id, r.requests))
        .collect();
    seen.sort_unstable();
    let mut named = vec![(None, 2), (Some(a), 2), (Some(b), 1)];
    named.sort_unstable();
    assert_eq!(seen, named, "c came after the cap: counted, without who");
    assert_eq!(db.stored().await, 5);
    // The cap is per write: the next one starts empty.
    writer.record_rejection(&refused(c, T0, ErrorCode::QueueFull));
    writer.shutdown().await;
    let last = db.counted.lock().unwrap().last().unwrap().clone();
    assert_eq!(last[0].bucket.user_id, Some(c));
}

#[tokio::test(start_paused = true)]
async fn shutdown_writes_the_counted_refusals_and_later_ones_are_dropped() {
    let (db, repos, id) = Flaky::new().await;
    let writer = UsageWriter::spawn(&repos, options(100, 10));
    for _ in 0..40 {
        writer.record_rejection(&refused(id, T0, ErrorCode::QueueFull));
    }
    writer.record(new_usage(id, T0));
    writer.shutdown().await;
    assert_eq!(rows(&db), [vec![40]]);
    assert_eq!(db.stored().await, 41);
    writer.record_rejection(&refused(id, T0, ErrorCode::QueueFull));
    writer.shutdown().await;
    assert_eq!((writer.written(), writer.dropped()), (41, 1));
}

#[tokio::test(start_paused = true)]
async fn an_outage_keeps_the_counts_and_a_deleted_key_moves_to_the_other_bucket() {
    let (db, repos, id) = Flaky::new().await;
    let writer = UsageWriter::spawn(&repos, options(100, 10));
    settle().await;
    db.down.store(true, Ordering::SeqCst);
    for _ in 0..7 {
        writer.record_rejection(&refused(id, T0, ErrorCode::QueueFull));
    }
    writer.record_rejection(&NewUsageEvent {
        api_key_id: Some(Uuid::now_v7()), // deleted since the request
        ..refused(id, T0, ErrorCode::QueueFull)
    });
    advance(3 * SECOND).await;
    settle().await;
    assert_eq!((writer.written(), writer.dropped()), (0, 0));
    db.down.store(false, Ordering::SeqCst);
    advance(SECOND).await;
    settle().await;
    assert_eq!((writer.written(), writer.dropped()), (8, 0));
    assert_eq!(db.stored().await, 8);

    db.down.store(true, Ordering::SeqCst);
    for _ in 0..5 {
        writer.record_rejection(&refused(id, T0, ErrorCode::QueueFull));
    }
    writer.shutdown().await;
    assert_eq!((writer.written(), writer.dropped()), (8, 5));
}
