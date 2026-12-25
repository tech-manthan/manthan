//! [`MemoryRateLimitStore`]: token buckets and daily counters in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use manthan_protocol::time::{Clock, UnixMillis};

use crate::RateLimitStore;

/// How often entries that no longer matter are dropped.
const SWEEP_EVERY: Duration = Duration::from_hours(1);
/// A daily counter not written for this long belongs to a past day.
const DAILY_LIFETIME: Duration = Duration::from_hours(48);
/// Absorbs rounding, so that a request sent exactly after `retry_after` passes.
const EPSILON: f64 = 1e-6;

/// The in-memory [`RateLimitStore`] of a single server. Its content is lost on restart.
pub struct MemoryRateLimitStore {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

struct State {
    buckets: HashMap<String, Bucket>,
    daily: HashMap<String, Daily>,
    /// Counters with their own lifetime: total and when they are forgotten.
    windows: HashMap<String, (u64, UnixMillis)>,
    next_sweep: UnixMillis,
}

struct Bucket {
    left: f64,
    at: UnixMillis,
    /// A full bucket is the same as none.
    full_at: UnixMillis,
}

struct Daily {
    total: u64,
    at: UnixMillis,
}

fn seconds(s: f64) -> Duration {
    Duration::try_from_secs_f64(s.max(0.0)).unwrap_or(Duration::MAX)
}

/// Rounds up, because clocks here count milliseconds.
fn whole_millis(d: Duration) -> Duration {
    match u64::try_from(d.as_nanos().div_ceil(1_000_000)) {
        Ok(ms) => Duration::from_millis(ms),
        Err(_) => Duration::MAX,
    }
}

impl MemoryRateLimitStore {
    /// An empty store that refills by this clock.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let state = State {
            buckets: HashMap::new(),
            daily: HashMap::new(),
            windows: HashMap::new(),
            next_sweep: clock.now().saturating_add(SWEEP_EVERY),
        };
        Self {
            clock,
            state: Mutex::new(state),
        }
    }

    fn lock(&self, now: UnixMillis) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if now >= state.next_sweep {
            state.next_sweep = now.saturating_add(SWEEP_EVERY);
            state.buckets.retain(|_, b| b.full_at > now);
            state
                .daily
                .retain(|_, d| d.at.saturating_add(DAILY_LIFETIME) > now);
            state.windows.retain(|_, (_, until)| *until > now);
        }
        state
    }
}

#[async_trait]
impl RateLimitStore for MemoryRateLimitStore {
    async fn take(
        &self,
        key: &str,
        cost: u32,
        capacity: u32,
        refill_per_sec: f64,
    ) -> Result<u32, Duration> {
        let now = self.clock.now();
        let (cost, capacity) = (f64::from(cost), f64::from(capacity));
        let mut state = self.lock(now);
        let left = state.buckets.get(key).map_or(capacity, |b| {
            // A clock that was set back refills nothing.
            let elapsed = Duration::from_millis(u64::try_from(now.0 - b.at.0).unwrap_or(0));
            (b.left + elapsed.as_secs_f64() * refill_per_sec).min(capacity)
        });
        let enough = left + EPSILON >= cost;
        let left = if enough { (left - cost).max(0.0) } else { left };
        let full_at = now.saturating_add(seconds((capacity - left) / refill_per_sec));
        let bucket = Bucket {
            left,
            at: now,
            full_at,
        };
        if left < capacity {
            state.buckets.insert(key.to_owned(), bucket);
        } else {
            state.buckets.remove(key);
        }
        if !enough {
            // More than the bucket holds never passes.
            let wait = if cost > capacity {
                f64::INFINITY
            } else {
                (cost - left) / refill_per_sec
            };
            return Err(whole_millis(seconds(wait)));
        }
        // Between 0 and `capacity`, which is a u32.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Ok((left + EPSILON) as u32)
    }

    async fn add_daily(&self, key: &str, amount: u64) -> u64 {
        let now = self.clock.now();
        let mut state = self.lock(now);
        let daily = state
            .daily
            .entry(key.to_owned())
            .or_insert(Daily { total: 0, at: now });
        daily.total = daily.total.saturating_add(amount);
        daily.at = now;
        daily.total
    }

    async fn get_daily(&self, key: &str) -> u64 {
        let state = self.lock(self.clock.now());
        state.daily.get(key).map_or(0, |d| d.total)
    }

    async fn add_window(&self, key: &str, amount: u64, ttl: Duration) -> u64 {
        let now = self.clock.now();
        let mut state = self.lock(now);
        let entry = state
            .windows
            .entry(key.to_owned())
            .or_insert((0, now.saturating_add(ttl)));
        if entry.1 <= now {
            *entry = (0, now.saturating_add(ttl));
        }
        entry.0 = entry.0.saturating_add(amount);
        entry.0
    }

    async fn get_window(&self, key: &str) -> u64 {
        let now = self.clock.now();
        let state = self.lock(now);
        state
            .windows
            .get(key)
            .filter(|(_, until)| *until > now)
            .map_or(0, |(total, _)| *total)
    }
}

#[cfg(test)]
mod tests {
    use futures::FutureExt as _;
    use manthan_protocol::time::FakeClock;
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;

    use super::*;

    fn store() -> (Arc<FakeClock>, MemoryRateLimitStore) {
        let clock = Arc::new(FakeClock::new(UnixMillis(1_797_638_400_000)));
        (clock.clone(), MemoryRateLimitStore::new(clock))
    }

    #[tokio::test]
    async fn a_bucket_starts_full_and_refills() {
        let (clock, store) = store();
        assert_eq!(store.take("k", 1, 2, 0.5).await, Ok(1));
        assert_eq!(store.take("k", 1, 2, 0.5).await, Ok(0));
        let wait = store.take("k", 1, 2, 0.5).await.unwrap_err();
        assert_eq!(wait, Duration::from_secs(2));
        assert_eq!(store.take("k", 0, 2, 0.5).await, Ok(0), "peeking is free");
        clock.advance(wait);
        assert_eq!(store.take("k", 1, 2, 0.5).await, Ok(0));
        assert_eq!(store.take("other", 1, 2, 0.5).await, Ok(1));
        clock.set(UnixMillis(0));
        assert!(store.take("k", 1, 2, 0.5).await.is_err());
        clock.advance(Duration::from_secs(2));
        assert_eq!(store.take("k", 1, 2, 0.5).await, Ok(0), "clock set back");
    }

    #[tokio::test]
    async fn window_counters_live_for_their_ttl() {
        let (clock, store) = store();
        let month = Duration::from_hours(24 * 31);
        assert_eq!(store.add_window("m", 5, month).await, 5);
        clock.advance(Duration::from_hours(72));
        assert_eq!(
            store.add_window("m", 2, month).await,
            7,
            "outlives a daily counter"
        );
        assert_eq!(store.get_window("m").await, 7);
        clock.advance(month);
        assert_eq!(store.get_window("m").await, 0);
        assert_eq!(store.add_window("m", 1, month).await, 1);
        assert!(
            store.acquire_slot("s", "r1", 1, month).await,
            "one server always grants"
        );
        assert_eq!(store.check().await, Ok(()));
    }

    #[tokio::test]
    async fn what_can_never_pass_waits_forever() {
        let (_, store) = store();
        assert_eq!(store.take("k", 3, 2, 1.0).await, Err(Duration::MAX));
        assert_eq!(store.take("k", 1, 0, 0.0).await, Err(Duration::MAX));
    }

    #[tokio::test]
    async fn daily_counters_add_up_per_key() {
        let (_, store) = store();
        assert_eq!(store.add_daily("a", 5).await, 5);
        assert_eq!(store.add_daily("a", u64::MAX).await, u64::MAX);
        assert_eq!(
            (store.get_daily("a").await, store.get_daily("b").await),
            (u64::MAX, 0)
        );
    }

    #[tokio::test]
    async fn old_entries_are_dropped() {
        let (clock, store) = store();
        let sizes = || {
            let state = store.state.lock().unwrap();
            (state.buckets.len(), state.daily.len())
        };
        store.take("fast", 1, 10, 1.0).await.unwrap();
        store.take("slow", 10, 10, 0.001).await.unwrap();
        store.add_daily("day", 1).await;
        assert_eq!(sizes(), (2, 1));
        clock.advance(SWEEP_EVERY);
        assert_eq!(store.get_daily("day").await, 1);
        assert_eq!(sizes(), (1, 1));
        clock.advance(DAILY_LIFETIME);
        store.get_daily("day").await;
        assert_eq!(sizes(), (0, 0));
    }

    proptest! {
        /// Over any window the bucket lets through at most its capacity plus the refill, and a
        /// request sent after exactly `retry_after` always passes, but not one millisecond before.
        #[test]
        fn the_limit_is_exact(rpm in 1..500_u32, steps in prop::collection::vec(0..5000_u64, 1..200)) {
            let (clock, store) = store();
            let rate = f64::from(rpm) / 60.0;
            let take = || store.take("k", 1, rpm, rate).now_or_never().unwrap();
            let (mut passed, mut elapsed) = (0_u32, 0_u64);
            for step in steps {
                clock.advance(Duration::from_millis(step));
                elapsed += step;
                match take() {
                    Ok(_) => passed += 1,
                    Err(wait) => {
                        prop_assert!(wait > Duration::ZERO);
                        let ms = u64::try_from(wait.as_millis()).unwrap();
                        clock.advance(Duration::from_millis(ms - 1));
                        prop_assert!(take().is_err());
                        clock.advance(Duration::from_millis(1));
                        prop_assert!(take().is_ok());
                        passed += 1;
                        elapsed += ms;
                    }
                }
                let most = f64::from(rpm) + Duration::from_millis(elapsed).as_secs_f64() * rate;
                prop_assert!(f64::from(passed) <= most + 1e-3, "{passed} > {most}");
            }
        }
    }
}
