//! Slots, fairness, loading, timeouts and cancellation.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures::FutureExt as _;
use futures::stream::{FuturesUnordered, StreamExt as _};
use manthan_backends::{Backend as _, BackendRequestCtx, MockBehaviour};
use manthan_db::PlanLimits;
use manthan_protocol::ids::{RequestId, UserId};
use manthan_protocol::manthan::Priority;
use manthan_router::{Admission, Lease, QueueStatus, QueueTicket, Router as _};
use pretty_assertions::assert_eq;
use proptest::prelude::*;
use serde_json::json;
use tokio::time::Instant;

use crate::bench::{Bench, Load, code, plan, request, settle};

const SECOND: Duration = Duration::from_secs(1);

fn run<T>(test: impl Future<Output = T>) -> T {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    let runtime = runtime.enable_time().start_paused(true).build().unwrap();
    runtime.block_on(test)
}

fn batch(user: UserId, plan: &PlanLimits) -> Admission {
    Admission {
        priority: Priority::Batch,
        ..request(user, plan)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// T-DOS-03. However much A queues, B gets a slot after at most one more request of A.
    #[test]
    fn fair_share_heavy_user_does_not_starve_others(
        heavy in 1..100_usize, slots in 1..5_u32, late in 0..50_usize,
    ) {
        run(async {
            let bench = Bench::new(slots).await;
            bench.flags.set("ops.queue.max_depth", json!(1000));
            let (a, b, plan) = (UserId::new_v7(), UserId::new_v7(), plan());
            let mut grants = FuturesUnordered::new();
            let wait = |user: UserId, ticket: QueueTicket| {
                ticket.ready().map(move |lease| (user, lease.unwrap()))
            };
            for _ in 0..100 {
                grants.push(wait(a, bench.admit(request(a, &plan)).await));
            }
            // B comes when some of A's requests are done and all slots are taken again.
            for _ in 0..late {
                drop(grants.next().await.unwrap());
                settle().await;
            }
            let mut held: Vec<_> = Vec::new();
            for _ in 0..slots.min(100 - count(late)) {
                held.push(grants.next().await.unwrap());
            }
            grants.push(wait(b, bench.admit(request(b, &plan)).await));
            for _ in 0..heavy {
                grants.push(wait(a, bench.admit(request(a, &plan)).await));
            }
            let mut before = 0;
            loop {
                held.pop();
                let (user, lease) = grants.next().await.unwrap();
                if user == b {
                    break;
                }
                before += 1;
                held.push((user, lease));
            }
            assert!(before <= 1, "B waited for {before} requests of A");
        });
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap()
}

#[tokio::test(start_paused = true)]
async fn without_fair_share_it_is_first_come_first_served() {
    for (fair, position) in [(true, 1), (false, 3)] {
        let bench = Bench::new(1).await;
        bench.flags.set("ops.queue.fair_share", json!(fair));
        let (a, plan) = (UserId::new_v7(), plan());
        let _running = bench.lease(request(a, &plan)).await;
        let mut waiting = Vec::new();
        for _ in 0..3 {
            waiting.push(bench.admit(request(a, &plan)).await);
        }
        let other = bench.admit(request(UserId::new_v7(), &plan)).await;
        assert_eq!(other.position().borrow().position, position);
    }
}

#[tokio::test(start_paused = true)]
async fn higher_priority_goes_first() {
    let bench = Bench::new(1).await;
    let plan = plan();
    let running = bench.lease(request(UserId::new_v7(), &plan)).await;
    let bulk = bench.admit(batch(UserId::new_v7(), &plan)).await;
    let chat = bench.admit(request(UserId::new_v7(), &plan)).await;
    drop(running);
    let chat = chat.ready().await.unwrap();
    let mut bulk = bulk.ready().boxed();
    assert!((&mut bulk).now_or_never().is_none());
    drop(chat);
    bulk.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn positions_are_published() {
    let bench = Bench::new(1).await;
    let plan = plan();
    let running = bench.lease(request(UserId::new_v7(), &plan)).await;
    let first = bench.admit(batch(UserId::new_v7(), &plan)).await;
    let second = bench.admit(batch(UserId::new_v7(), &plan)).await;
    let mut position = second.position();
    let status = |position, waited| QueueStatus { position, waited };
    assert_eq!(*position.borrow(), status(1, Duration::ZERO));
    assert!(!position.has_changed().unwrap());
    tokio::time::advance(SECOND * 2).await;
    let chat = bench.admit(request(UserId::new_v7(), &plan)).await;
    assert_eq!(*position.borrow_and_update(), status(2, SECOND * 2));
    drop(chat);
    assert_eq!(*position.borrow_and_update(), status(1, SECOND * 2));
    tokio::time::advance(SECOND).await;
    drop(first);
    assert_eq!(*position.borrow_and_update(), status(0, SECOND * 3));
    drop(running);
    let _lease = second.ready().await.unwrap();
    assert!(position.changed().await.is_err(), "no longer queued");
}

#[tokio::test(start_paused = true)]
async fn waiting_ends_after_max_wait() {
    let bench = Bench::new(1).await;
    bench.flags.set("ops.queue.max_wait", json!("5s"));
    let (user, plan) = (UserId::new_v7(), plan());
    let start = Instant::now();
    let running = bench.lease(request(user, &plan)).await;
    let ticket = bench.admit(request(user, &plan)).await;
    // The time before `ready` is called counts too.
    tokio::time::advance(SECOND * 2).await;
    assert_eq!(code(ticket.ready().await), "queue_timeout");
    assert_eq!((start.elapsed(), bench.stats("a")), (SECOND * 5, (0, 1)));
    drop(running);
    bench.lease(request(user, &plan)).await;
    // Loading counts as waiting.
    let load = Load::Takes(SECOND * 60);
    bench
        .manager
        .loads
        .lock()
        .unwrap()
        .insert("a".to_owned(), load);
    let ticket = bench.admit(request(user, &plan)).await;
    assert_eq!(code(ticket.ready().await), "queue_timeout");
}

#[tokio::test(start_paused = true)]
async fn a_slow_load_does_not_block_other_models() {
    let bench = Bench::new(1).await;
    let load = Load::Takes(SECOND * 60);
    bench
        .manager
        .loads
        .lock()
        .unwrap()
        .insert("b".to_owned(), load);
    let (plan, start) = (plan(), Instant::now());
    let on_b = || Admission {
        model: "b".to_owned(),
        ..request(UserId::new_v7(), &plan)
    };
    let waiting = bench.admit(on_b()).await;
    let gone = bench.admit(on_b()).await;
    settle().await;
    drop(bench.lease(request(UserId::new_v7(), &plan)).await);
    assert_eq!(
        (start.elapsed(), bench.stats("b")),
        (Duration::ZERO, (2, 0))
    );
    drop(gone);
    assert_eq!(bench.stats("b"), (1, 0));
    drop(waiting);
    assert_eq!(bench.stats("b"), (0, 0));
    // The load goes on without them, and serves whoever comes next.
    tokio::time::advance(SECOND * 30).await;
    drop(bench.lease(on_b()).await);
    assert_eq!(start.elapsed(), SECOND * 60);
    assert_eq!(bench.manager.loaded.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failed_load_refuses_everybody_and_holds_nothing() {
    let bench = Bench::new(1).await;
    let user = UserId::new_v7();
    let plan = PlanLimits {
        concurrent_streams: 2,
        ..plan()
    };
    for load in [Load::Fails, Load::Panics, Load::Fails] {
        bench
            .manager
            .loads
            .lock()
            .unwrap()
            .insert("a".to_owned(), load);
        let first = bench.admit(request(user, &plan)).await;
        let second = bench.admit(request(user, &plan)).await;
        assert_eq!(code(first.ready().await), "model_unavailable");
        assert_eq!(code(second.ready().await), "model_unavailable");
        assert_eq!(bench.stats("a"), (0, 0));
    }
    bench.manager.loads.lock().unwrap().clear();
    let _both = (
        bench.lease(request(user, &plan)).await,
        bench.admit(request(user, &plan)).await,
    );
    let mut unknown = request(UserId::new_v7(), &plan);
    unknown.model = "nope".to_owned();
    let unknown = bench.admit(unknown).await;
    assert_eq!(code(unknown.ready().await), "model_unavailable");
}

/// T-DOS-07. The gateway drops the ticket when the client leaves.
#[tokio::test(start_paused = true)]
async fn queued_request_removed_on_disconnect() {
    let bench = Bench::new(1).await;
    let plan = plan();
    let running = bench.lease(request(UserId::new_v7(), &plan)).await;
    let queued = bench.admit(request(UserId::new_v7(), &plan)).await;
    let mut waiting = queued.ready().boxed();
    assert!((&mut waiting).now_or_never().is_none());
    assert_eq!(bench.stats("a"), (1, 1));
    drop(waiting);
    assert_eq!(bench.stats("a"), (0, 1));
    drop(running);
    settle().await;
    assert_eq!(bench.stats("a"), (0, 0), "nothing was granted");
    assert_eq!(bench.manager.backends["a"].capacity().slots_busy, 0);
}

#[tokio::test(start_paused = true)]
async fn a_granted_lease_nobody_takes_is_released() {
    let bench = Bench::new(1).await;
    let plan = PlanLimits {
        concurrent_streams: 1,
        ..plan()
    };
    let user = UserId::new_v7();
    let ticket = bench.admit(request(user, &plan)).await;
    settle().await;
    assert_eq!(bench.stats("a"), (0, 1));
    drop(ticket);
    assert_eq!(bench.stats("a"), (0, 0));
    bench.lease(request(user, &plan)).await;
}

/// llama-server may work on an abandoned request a little longer than the client.
#[tokio::test(start_paused = true)]
async fn no_lease_while_the_backend_is_still_busy() {
    let bench = Bench::new(1).await;
    let backend = bench.manager.backends["a"].clone();
    backend.set(MockBehaviour {
        latency: SECOND,
        slots: 1,
        ..MockBehaviour::default()
    });
    let body = json!({"model": "a", "messages": [{"role": "user", "content": "hello"}]});
    let ctx = BackendRequestCtx {
        request_id: RequestId::new_v7(),
        cancel: tokio_util::sync::CancellationToken::new(),
        deadline: Instant::now() + SECOND * 60,
    };
    let body = serde_json::from_value(body).unwrap();
    let abandoned = backend.chat_stream(body, ctx).await.unwrap();
    assert_eq!(backend.capacity().slots_busy, 1);
    let ticket = bench.admit(request(UserId::new_v7(), &plan())).await;
    let mut ready = ticket.ready().boxed();
    assert!(tokio::time::timeout(SECOND, &mut ready).await.is_err());
    drop(abandoned);
    let freed = Instant::now();
    ready.await.unwrap();
    assert!(freed.elapsed() <= Duration::from_millis(50));
}

/// A small generator, so that a failing seed can be run again.
struct Random(u64);

impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }
}

/// After everything ended, every user and slot is as good as new.
async fn assert_nothing_leaked(bench: &Bench, users: &[UserId], plan: &PlanLimits, slots: u32) {
    settle().await;
    for model in ["a", "b"] {
        assert_eq!(bench.stats(model), (0, 0));
        let on_model = |user| Admission {
            model: model.to_owned(),
            ..request(user, plan)
        };
        for user in users {
            let mut held = Vec::new();
            for _ in 0..plan.concurrent_streams {
                held.push(bench.admit(on_model(*user)).await);
            }
            assert_eq!(
                bench.refusal(on_model(*user)).await.0,
                "concurrency_limit_exceeded"
            );
        }
        let mut leases = Vec::new();
        for _ in 0..slots {
            leases.push(bench.lease(on_model(UserId::new_v7())).await);
        }
        assert_eq!(bench.stats(model), (0, slots));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Random arrivals, cancels at every stage, finishes, load failures and time: never more
    /// leases than slots or streams than the plan allows, and at the end nothing is left over.
    #[test]
    fn random_cancels_lose_and_leak_nothing(seed: u64, slots in 1..4_u32) {
        run(async {
            let bench = Bench::new(slots).await;
            bench.flags.set("ops.queue.max_depth", json!(6));
            let plan = PlanLimits { concurrent_streams: 3, ..plan() };
            let users: Vec<_> = (0..4).map(|_| UserId::new_v7()).collect();
            let mut random = Random(seed);
            let mut tickets: Vec<(UserId, QueueTicket)> = Vec::new();
            let mut leases: Vec<(UserId, Lease)> = Vec::new();
            let (mut failing, mut failed) = (false, false);
            for _ in 0..300 {
                match random.below(10) {
                    0..=3 => {
                        let user = users[usize::try_from(random.below(4)).unwrap()];
                        let admission = Admission {
                            priority: [Priority::Interactive, Priority::Agent, Priority::Batch]
                                [usize::try_from(random.below(3)).unwrap()],
                            model: ["a", "b"][usize::try_from(random.below(2)).unwrap()].to_owned(),
                            ..request(user, &plan)
                        };
                        if let Ok(ticket) = bench.router.admit(admission).await {
                            tickets.push((user, ticket));
                        }
                    }
                    4 if !tickets.is_empty() => {
                        let at = random.below(tickets.len() as u64);
                        drop(tickets.swap_remove(usize::try_from(at).unwrap()));
                    }
                    5 | 6 if !tickets.is_empty() => {
                        let at = random.below(tickets.len() as u64);
                        let (user, ticket) = tickets.swap_remove(usize::try_from(at).unwrap());
                        // Give up after a moment: cancelled while `ready` runs.
                        let ready = tokio::time::timeout(Duration::from_millis(1), ticket.ready());
                        match ready.await {
                            Ok(Ok(lease)) => leases.push((user, lease)),
                            Ok(Err(error)) => {
                                let code = error.code().as_str();
                                assert!(["model_unavailable", "queue_timeout"].contains(&code));
                            }
                            Err(_) => {}
                        }
                    }
                    7 if !leases.is_empty() => {
                        let at = random.below(leases.len() as u64);
                        let (_, lease) = leases.swap_remove(usize::try_from(at).unwrap());
                        if random.below(2) == 0 { lease.finish(1, 1) } else { drop(lease) }
                    }
                    8 => {
                        failing = !failing && random.below(4) == 0;
                        let mut loads = bench.manager.loads.lock().unwrap();
                        loads.clear();
                        failed |= failing;
                        if failing {
                            loads.insert("a".to_owned(), Load::Fails);
                            loads.insert("b".to_owned(), Load::Takes(SECOND));
                        }
                    }
                    _ => settle().await,
                }
                let mut streams: HashMap<UserId, u32> = HashMap::new();
                // A failed load releases requests whose tickets are still around.
                let queued = tickets.iter().filter(|_| !failed).map(|t| t.0);
                for user in queued.chain(leases.iter().map(|l| l.0)) {
                    *streams.entry(user).or_default() += 1;
                }
                assert!(streams.values().all(|n| *n <= plan.concurrent_streams));
                assert!(bench.stats("a").1 <= slots && bench.stats("b").1 <= slots);
            }
            bench.manager.loads.lock().unwrap().clear();
            // Whoever is still waiting is served.
            leases.clear();
            tokio::time::sleep(SECOND * 2).await;
            let waiting = tickets.into_iter().map(|(_, ticket)| ticket.ready().map(code));
            let mut results: FuturesUnordered<_> = waiting.collect();
            while let Some(result) = results.next().await {
                assert!(result == "lease" || failed && result == "model_unavailable", "{result}");
            }
            bench.flags.set("ops.queue.max_depth", json!(100));
            assert_nothing_leaked(&bench, &users, &plan, slots).await;
        });
    }
}

/// The same on real threads, where grants and cancels truly race.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_cancels_leak_nothing() {
    let slots = 2;
    let bench = Arc::new(Bench::new(slots).await);
    bench.flags.set("ops.queue.max_depth", json!(100));
    let plan = PlanLimits {
        concurrent_streams: 3,
        ..plan()
    };
    let users: Vec<_> = (0..8).map(|_| UserId::new_v7()).collect();
    let clients = (0..32_u64).map(|seed| {
        let (bench, plan, user) = (bench.clone(), plan.clone(), users[(seed % 8) as usize]);
        tokio::spawn(async move {
            let mut random = Random(seed);
            let mut served = 0_u32;
            for _ in 0..200 {
                let Ok(ticket) = bench.router.admit(request(user, &plan)).await else {
                    tokio::task::yield_now().await;
                    continue;
                };
                let patience = Duration::from_micros(random.below(300));
                let Ok(lease) = tokio::time::timeout(patience, ticket.ready()).await else {
                    continue;
                };
                assert!(bench.stats("a").1 <= slots);
                tokio::task::yield_now().await;
                lease.unwrap().finish(1, 1);
                served += 1;
            }
            served
        })
    });
    let served = futures::future::join_all(clients).await;
    let served: u32 = served.into_iter().map(Result::unwrap).sum();
    assert!(served > 0);
    let mut used = 0;
    for user in &users {
        let limits = bench.router.limits(*user, &plan).await;
        used += limits.limit_tokens - limits.remaining_tokens;
    }
    assert_eq!(used, u64::from(served) * 2);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_nothing_leaked(&bench, &users, &plan, slots).await;
}
