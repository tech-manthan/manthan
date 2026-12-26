//! Requests per minute, tokens per day, concurrency and queue depth.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt as _;
use manthan_backends::BackendRequestCtx;
use manthan_db::testing::PLAN_MEMBER;
use manthan_db::{NewUsageEvent, NewUser, PlanLimits, UsageEndpoint, UsageStatus};
use manthan_protocol::ids::{ApiKeyId, RequestId, UserId};
use manthan_protocol::manthan::{Priority, Role, SignupSource};
use manthan_protocol::time::{Clock as _, UnixMillis};
use manthan_router::{Admission, QueueRouter, RateLimitStore, Router as _, RouterDeps};
use pretty_assertions::assert_eq;
use serde_json::json;
use uuid::Uuid;

use crate::bench::{Bench, MIDNIGHT, plan, request, settle};

const SECOND: Duration = Duration::from_secs(1);
const DAY: Duration = Duration::from_hours(24);

/// T-DOS-03.
#[tokio::test(start_paused = true)]
async fn rpm_limit_returns_rate_limit_exceeded() {
    let bench = Bench::new(4).await;
    let (user, plan) = (UserId::new_v7(), PlanLimits { rpm: 2, ..plan() });
    for _ in 0..2 {
        drop(bench.lease(request(user, &plan)).await);
    }
    let refusal = bench.refusal(request(user, &plan)).await;
    assert_eq!(refusal, ("rate_limit_exceeded", 429, SECOND * 30));
    drop(bench.lease(request(UserId::new_v7(), &plan)).await);

    bench.clock.advance(Duration::from_millis(29_999));
    let (_, _, wait) = bench.refusal(request(user, &plan)).await;
    assert_eq!(wait, Duration::from_millis(1));
    bench.clock.advance(wait);
    drop(bench.lease(request(user, &plan)).await);

    let none = PlanLimits { rpm: 0, ..plan };
    let refusal = bench.refusal(request(user, &none)).await;
    assert_eq!(refusal, ("rate_limit_exceeded", 429, DAY));
}

/// T-DOS-03.
#[tokio::test(start_paused = true)]
async fn concurrency_limit_returns_429_with_retry_after() {
    let bench = Bench::new(1).await;
    let user = UserId::new_v7();
    let plan = PlanLimits {
        concurrent_streams: 2,
        ..plan()
    };
    let running = bench.lease(request(user, &plan)).await;
    let queued = bench.admit(request(user, &plan)).await;
    for _ in 0..3 {
        let refusal = bench.refusal(request(user, &plan)).await;
        assert_eq!(refusal, ("concurrency_limit_exceeded", 429, SECOND));
    }
    let mut other_model = request(user, &plan);
    other_model.model = "b".to_owned();
    bench.refusal(other_model).await;
    let other = bench.admit(request(UserId::new_v7(), &plan)).await;

    // Each way to end a request gives back exactly one.
    drop(queued);
    let queued = bench.admit(request(user, &plan)).await;
    bench.refusal(request(user, &plan)).await;
    running.finish(1, 1);
    let next = bench.admit(request(user, &plan)).await;
    bench.refusal(request(user, &plan)).await;
    drop((queued, next, other));
    settle().await;
    assert_eq!(bench.stats("a"), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn the_limit_per_api_key_is_separate() {
    let bench = Bench::new(4).await;
    bench.flags.set("limits.max_concurrent_per_key", json!(1));
    let (user, plan) = (UserId::new_v7(), plan());
    let with_key = |key| Admission {
        api_key_id: Some(key),
        ..request(user, &plan)
    };
    let (one, two) = (ApiKeyId::new_v7(), ApiKeyId::new_v7());
    let first = bench.lease(with_key(one)).await;
    let refusal = bench.refusal(with_key(one)).await;
    assert_eq!(refusal, ("concurrency_limit_exceeded", 429, SECOND));
    let _second = bench.lease(with_key(two)).await;
    let _no_key = bench.lease(request(user, &plan)).await;
    drop(first);
    let _first = bench.lease(with_key(one)).await;
    bench.flags.set("limits.max_concurrent_per_key", json!(0));
    bench.lease(with_key(one)).await;
}

/// T-DOS-03.
#[tokio::test(start_paused = true)]
async fn queue_full_returns_429() {
    let bench = Bench::new(2).await;
    bench.flags.set("ops.queue.max_depth", json!(2));
    let plan = plan();
    let new = || request(UserId::new_v7(), &plan);
    // Sent at once: two take the free slots, two wait.
    let mut tickets = Vec::new();
    for _ in 0..4 {
        tickets.push(bench.admit(new()).await);
    }
    assert_eq!(bench.refusal(new()).await, ("queue_full", 429, SECOND));
    settle().await;
    assert_eq!(bench.stats("a"), (2, 2));
    assert_eq!(bench.refusal(new()).await, ("queue_full", 429, SECOND));

    // The estimate follows how long requests take: 20 s in two slots.
    let first = tickets.remove(0).ready().await.unwrap();
    tokio::time::advance(SECOND * 20).await;
    drop(first);
    settle().await;
    tickets.push(bench.admit(new()).await);
    assert_eq!(bench.refusal(new()).await, ("queue_full", 429, SECOND * 10));

    // Other models have their own queue, and a refused request holds nothing.
    let mut other = new();
    other.model = "b".to_owned();
    bench.lease(other).await;
    drop(tickets);
    settle().await;
    assert_eq!(bench.stats("a"), (0, 0));

    // Depth 0: only what a slot takes at once.
    bench.flags.set("ops.queue.max_depth", json!(0));
    let _leases = (bench.lease(new()).await, bench.lease(new()).await);
    assert_eq!(bench.refusal(new()).await.0, "queue_full");
}

#[tokio::test(start_paused = true)]
async fn checks_run_in_the_order_of_the_spec() {
    let bench = Bench::new(1).await;
    bench.flags.set("ops.queue.max_depth", json!(0));
    let user = UserId::new_v7();
    let mut plan = PlanLimits {
        rpm: 3,
        tokens_per_day: 10,
        concurrent_streams: 1,
        ..plan()
    };
    let _lease = bench.lease(request(user, &plan)).await;
    // Every limit is hit now; lift them one by one.
    assert_eq!(
        bench.refusal(request(user, &plan)).await.0,
        "tokens_per_day_exceeded"
    );
    plan.tokens_per_day = 1000;
    assert_eq!(
        bench.refusal(request(user, &plan)).await.0,
        "concurrency_limit_exceeded"
    );
    assert_eq!(
        bench.refusal(request(user, &plan)).await.0,
        "rate_limit_exceeded"
    );
    bench.clock.advance(DAY);
    plan.concurrent_streams = 2;
    assert_eq!(bench.refusal(request(user, &plan)).await.0, "queue_full");
}

#[tokio::test(start_paused = true)]
async fn the_daily_budget_is_never_overrun() {
    let bench = Bench::new(4).await;
    let user = UserId::new_v7();
    let plan = PlanLimits {
        tokens_per_day: 25,
        ..plan()
    };
    bench.clock.advance(SECOND * 3600);
    // Requests in flight count with their estimate, so parallel requests cannot overshoot.
    let first = bench.lease(request(user, &plan)).await;
    let second = bench.lease(request(user, &plan)).await;
    let refusal = bench.refusal(request(user, &plan)).await;
    assert_eq!(
        refusal,
        ("tokens_per_day_exceeded", 429, SECOND * 3600 * 23)
    );
    // Then with what they used.
    first.finish(3, 2);
    drop(second);
    let limits = bench.router.limits(user, &plan).await;
    assert_eq!((limits.limit_tokens, limits.remaining_tokens), (25, 20));
    assert_eq!(limits.reset_tokens, SECOND * 3600 * 23);
    bench.lease(request(user, &plan)).await.finish(4, 6);
    bench.lease(request(user, &plan)).await.finish(5, 4);
    let mut tiny = request(user, &plan);
    tiny.estimated_tokens = 1;
    bench.lease(tiny.clone()).await.finish(1, 0);
    tiny.estimated_tokens = 0;
    bench.refusal(tiny).await;

    bench.clock.advance(SECOND * 3600 * 23);
    bench.lease(request(user, &plan)).await.finish(5, 5);
    let limits = bench.router.limits(user, &plan).await;
    assert_eq!((limits.remaining_tokens, limits.reset_tokens), (15, DAY));
}

/// T-DATA-05. The gateway reports what was produced before the client left.
#[tokio::test(start_paused = true)]
async fn cancelled_stream_tokens_count_toward_daily_quota() {
    let bench = Bench::new(1).await;
    let user = UserId::new_v7();
    let plan = PlanLimits {
        tokens_per_day: 14,
        ..plan()
    };
    let lease = bench.lease(request(user, &plan)).await;
    let body = json!({"model": "a", "messages": [{"role": "user", "content": "hello"}]});
    let ctx = BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: tokio_util::sync::CancellationToken::new(),
        deadline: tokio::time::Instant::now() + SECOND * 60,
    };
    let body = serde_json::from_value(body).unwrap();
    let mut stream = lease.backend.chat_stream(body, ctx).await.unwrap();
    for _ in 0..3 {
        stream.next().await.unwrap().unwrap();
    }
    drop(stream);
    lease.finish(2, 3);
    assert_eq!(bench.stats("a"), (0, 0));
    let refusal = bench.refusal(request(user, &plan)).await;
    assert_eq!(refusal, ("tokens_per_day_exceeded", 429, DAY));
    assert_eq!(bench.router.limits(user, &plan).await.remaining_tokens, 9);
}

#[tokio::test(start_paused = true)]
async fn todays_usage_survives_a_restart() {
    let bench = Bench::new(1).await;
    let id = Uuid::now_v7();
    let new = NewUser {
        id,
        email: "a@x.test".to_owned(),
        email_normalized: "a@x.test".to_owned(),
        display_name: String::new(),
        role: Role::Member,
        plan_id: PLAN_MEMBER,
        signup_source: SignupSource::Cli,
        invited_by: None,
        email_verified_at: None,
        created_at: MIDNIGHT,
    };
    bench.repos.users.create(new, None, None).await.unwrap();
    let event = |at: UnixMillis, prompt_tokens, completion_tokens| NewUsageEvent {
        org_id: None,
        team_id: None,
        id: Uuid::now_v7(),
        request_id: RequestId::new_v7(),
        user_id: id,
        api_key_id: None,
        model_id: None,
        model_name: "a".to_owned(),
        requested_model: "a".to_owned(),
        endpoint: UsageEndpoint::Chat,
        stream: true,
        priority: Priority::Interactive,
        status: UsageStatus::Cancelled,
        error_code: None,
        prompt_tokens,
        completion_tokens,
        cached_tokens: 0,
        queue_ms: 0,
        ttft_ms: None,
        duration_ms: 0,
        created_at: at,
    };
    let yesterday = event(UnixMillis(MIDNIGHT.0 - 1), 500, 0);
    let events = vec![yesterday, event(MIDNIGHT, 40, 20), event(MIDNIGHT, 25, 10)];
    bench.repos.usage.insert_batch(events).await.unwrap();

    bench.clock.advance(SECOND * 60);
    let router = QueueRouter::start(bench.deps()).await.unwrap();
    let user = UserId::from_uuid(id);
    let plan = PlanLimits {
        tokens_per_day: 100,
        ..plan()
    };
    assert_eq!(router.limits(user, &plan).await.remaining_tokens, 5);
    let error = router.admit(request(user, &plan)).await.unwrap_err();
    assert_eq!(error.code().as_str(), "tokens_per_day_exceeded");

    // A store that kept its counters is not counted twice.
    let deps = bench.deps();
    for _ in 0..2 {
        let router = QueueRouter::start(deps.clone()).await.unwrap();
        assert_eq!(router.limits(user, &plan).await.remaining_tokens, 5);
    }
}

#[tokio::test(start_paused = true)]
async fn the_request_budget_is_reported_without_using_it() {
    let bench = Bench::new(1).await;
    let (user, plan) = (UserId::new_v7(), PlanLimits { rpm: 30, ..plan() });
    for _ in 0..2 {
        let limits = bench.router.limits(user, &plan).await;
        assert_eq!((limits.limit_requests, limits.remaining_requests), (30, 30));
        assert_eq!(limits.reset_requests, Duration::ZERO);
    }
    bench.lease(request(user, &plan)).await;
    let limits = bench.router.limits(user, &plan).await;
    assert_eq!(
        (limits.remaining_requests, limits.reset_requests),
        (29, SECOND * 2)
    );
    let none = PlanLimits { rpm: 0, ..plan };
    assert_eq!(
        bench.router.limits(user, &none).await.reset_requests,
        Duration::ZERO
    );
}

/// A store over a network.
struct SlowStore(Arc<dyn RateLimitStore>);

#[async_trait]
impl RateLimitStore for SlowStore {
    async fn take(&self, key: &str, cost: u32, cap: u32, refill: f64) -> Result<u32, Duration> {
        tokio::time::sleep(SECOND).await;
        self.0.take(key, cost, cap, refill).await
    }

    async fn add_daily(&self, key: &str, amount: u64) -> u64 {
        tokio::time::sleep(SECOND).await;
        self.0.add_daily(key, amount).await
    }

    async fn get_daily(&self, key: &str) -> u64 {
        let total = self.0.get_daily(key).await;
        tokio::time::sleep(SECOND).await;
        total
    }
}

#[tokio::test(start_paused = true)]
async fn usage_is_exact_with_a_slow_store() {
    let bench = Bench::new(4).await;
    let deps = bench.deps();
    let store = Arc::new(SlowStore(deps.store.clone()));
    let router = QueueRouter::start(RouterDeps { store, ..deps })
        .await
        .unwrap();
    let (user, start) = (UserId::new_v7(), bench.clock.now());
    let plan = PlanLimits {
        tokens_per_day: 15,
        ..plan()
    };
    let lease = router
        .admit(request(user, &plan))
        .await
        .unwrap()
        .ready()
        .await;
    lease.unwrap().finish(4, 6);
    // This one reads the counter before the usage is written, and must notice.
    let late = router.admit(request(user, &plan)).await.unwrap_err();
    assert_eq!(late.code().as_str(), "tokens_per_day_exceeded");
    tokio::time::sleep(SECOND * 5).await;
    assert_eq!(router.limits(user, &plan).await.remaining_tokens, 5);
    assert_eq!(router.queue_stats("a").active, 0);
    assert_eq!(bench.clock.now(), start);
}

/// Holds back the answers of `get_daily` that were read while the gate is closed.
struct GatedStore {
    inner: Arc<dyn RateLimitStore>,
    open: tokio::sync::watch::Sender<bool>,
}

#[async_trait]
impl RateLimitStore for GatedStore {
    async fn take(&self, key: &str, cost: u32, cap: u32, refill: f64) -> Result<u32, Duration> {
        self.inner.take(key, cost, cap, refill).await
    }

    async fn add_daily(&self, key: &str, amount: u64) -> u64 {
        self.inner.add_daily(key, amount).await
    }

    async fn get_daily(&self, key: &str) -> u64 {
        let total = self.inner.get_daily(key).await;
        let mut open = self.open.subscribe();
        if !*open.borrow() {
            open.changed().await.unwrap();
        }
        total
    }
}

/// The user's last request ends and another begins while a third holds an old counter value.
#[tokio::test(start_paused = true)]
async fn an_old_counter_value_is_noticed_when_the_user_was_idle_in_between() {
    let bench = Bench::new(4).await;
    let deps = bench.deps();
    let store = Arc::new(GatedStore {
        inner: deps.store.clone(),
        open: tokio::sync::watch::Sender::new(true),
    });
    let gate = store.clone();
    let router = QueueRouter::start(RouterDeps { store, ..deps }).await;
    let router = Arc::new(router.unwrap());
    let plan = PlanLimits {
        tokens_per_day: 20,
        ..plan()
    };
    let request = request(UserId::new_v7(), &plan);
    let admit = || {
        let (router, request) = (router.clone(), request.clone());
        tokio::spawn(async move { router.admit(request).await })
    };

    let first = admit().await.unwrap().unwrap().ready().await.unwrap();
    gate.open.send_replace(false);
    let late = admit();
    settle().await;
    gate.open.send_if_modified(|open| {
        *open = true;
        false // `late` goes on waiting
    });
    first.finish(4, 6);
    let second = admit().await.unwrap().unwrap();
    gate.open.send_replace(true);
    let error = late.await.unwrap().unwrap_err();
    assert_eq!(error.code().as_str(), "tokens_per_day_exceeded");
    drop(second);
}

/// A counter store shared by several routers, like Valkey for the replicas of a cluster: the
/// in-memory counters plus concurrency slots with leases on the (paused) tokio clock.
struct SharedSlotStore {
    inner: manthan_router::MemoryRateLimitStore,
    lease: Duration,
    slots: std::sync::Mutex<
        std::collections::HashMap<String, std::collections::HashMap<String, tokio::time::Instant>>,
    >,
}

impl SharedSlotStore {
    fn held(&self, key: &str) -> usize {
        let now = tokio::time::Instant::now();
        let slots = self.slots.lock().unwrap();
        slots.get(key).map_or(0, |held| {
            held.values().filter(|until| **until > now).count()
        })
    }
}

#[async_trait]
impl RateLimitStore for SharedSlotStore {
    async fn take(
        &self,
        key: &str,
        cost: u32,
        capacity: u32,
        refill: f64,
    ) -> Result<u32, Duration> {
        self.inner.take(key, cost, capacity, refill).await
    }

    async fn add_daily(&self, key: &str, amount: u64) -> u64 {
        self.inner.add_daily(key, amount).await
    }

    async fn get_daily(&self, key: &str) -> u64 {
        self.inner.get_daily(key).await
    }

    async fn acquire_slot(&self, key: &str, holder: &str, limit: u32, lease: Duration) -> bool {
        let now = tokio::time::Instant::now();
        let mut slots = self.slots.lock().unwrap();
        let held = slots.entry(key.to_owned()).or_default();
        held.retain(|_, until| *until > now);
        if !held.contains_key(holder) && held.len() >= usize::try_from(limit).unwrap() {
            return false;
        }
        held.insert(holder.to_owned(), now + lease);
        true
    }

    async fn release_slot(&self, key: &str, holder: &str) {
        if let Some(held) = self.slots.lock().unwrap().get_mut(key) {
            held.remove(holder);
        }
    }

    fn slot_lease(&self) -> Option<Duration> {
        Some(self.lease)
    }
}

/// Two routers on one shared store, as two replicas of a cluster.
async fn two_replicas(bench: &Bench, lease: Duration) -> (Arc<SharedSlotStore>, [QueueRouter; 2]) {
    let store = Arc::new(SharedSlotStore {
        inner: manthan_router::MemoryRateLimitStore::new(bench.clock.clone()),
        lease,
        slots: std::sync::Mutex::default(),
    });
    let mut deps = bench.deps();
    deps.store = store.clone();
    let a = QueueRouter::start(deps.clone()).await.unwrap();
    let b = QueueRouter::start(deps).await.unwrap();
    (store, [a, b])
}

async fn code_of(router: &QueueRouter, a: Admission) -> &'static str {
    match router.admit(a).await {
        Ok(ticket) => {
            drop(ticket);
            "admitted"
        }
        Err(error) => error.code().as_str(),
    }
}

#[tokio::test(start_paused = true)]
async fn a_shared_store_holds_the_plan_and_key_limits_across_replicas() {
    let bench = Bench::new(8).await;
    bench.flags.set("limits.max_concurrent_per_key", json!(1));
    let (store, [a, b]) = two_replicas(&bench, Duration::from_secs(30)).await;
    let user = UserId::new_v7();
    let plan = PlanLimits {
        concurrent_streams: 2,
        ..plan()
    };

    // The plan's two streams: one on each replica, then neither takes a third.
    let on_a = a.admit(request(user, &plan)).await.unwrap();
    let on_b = b.admit(request(user, &plan)).await.unwrap();
    let on_a = on_a.ready().await.unwrap();
    for router in [&a, &b] {
        let refused = code_of(router, request(user, &plan)).await;
        assert_eq!(refused, "concurrency_limit_exceeded");
    }
    let user_key = format!("streams:user:{user}");
    assert_eq!(store.held(&user_key), 2);

    // Held well past the lease: renewed, so still counted.
    tokio::time::sleep(Duration::from_secs(95)).await;
    assert_eq!(store.held(&user_key), 2);
    assert_eq!(
        code_of(&b, request(user, &plan)).await,
        "concurrency_limit_exceeded"
    );

    // Ending a stream on A frees its slot for B.
    on_a.finish(1, 1);
    settle().await;
    assert_eq!(store.held(&user_key), 1);
    let third = b.admit(request(user, &plan)).await.unwrap();
    drop((third, on_b));
    settle().await;
    assert_eq!(store.held(&user_key), 0);

    // One stream per API key, whichever replica it reaches.
    let key = ApiKeyId::new_v7();
    let with_key = Admission {
        api_key_id: Some(key),
        ..request(user, &plan)
    };
    let held = a.admit(with_key.clone()).await.unwrap();
    assert_eq!(
        code_of(
            &b,
            Admission {
                request_id: RequestId::new_v7(),
                ..with_key.clone()
            }
        )
        .await,
        "concurrency_limit_exceeded"
    );
    // The refused one gave its user slot back.
    settle().await;
    assert_eq!(store.held(&user_key), 1);
    drop(held);
    settle().await;
    assert_eq!(code_of(&b, with_key).await, "admitted");
}

#[tokio::test(start_paused = true)]
async fn slots_of_a_replica_that_stops_renewing_come_back_after_the_lease() {
    let bench = Bench::new(8).await;
    let (store, [a, b]) = two_replicas(&bench, Duration::from_secs(3)).await;
    let user = UserId::new_v7();
    let plan = PlanLimits {
        concurrent_streams: 1,
        ..plan()
    };
    let held = a.admit(request(user, &plan)).await.unwrap();
    assert_eq!(
        code_of(&b, request(user, &plan)).await,
        "concurrency_limit_exceeded"
    );
    // A replica that dies neither renews nor releases: here its slot is taken over by a holder
    // that never renews, and A's own is given back.
    let key = format!("streams:user:{user}");
    drop(held);
    settle().await;
    assert!(
        store
            .acquire_slot(&key, "dead-replica", 1, Duration::from_secs(3))
            .await
    );
    assert_eq!(
        code_of(&b, request(user, &plan)).await,
        "concurrency_limit_exceeded"
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(code_of(&b, request(user, &plan)).await, "admitted");
}
