//! [`ValkeyRateLimitStore`]: the router's counters shared by every replica.
//!
//! The same semantics as the in-memory store (token buckets, daily and windowed counters) plus
//! real concurrency slots. Each operation is one Lua script, so it is atomic across replicas, and
//! it uses the Valkey server's clock, so replicas with slightly different clocks agree.

use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use manthan_config::FailMode;
use manthan_router::RateLimitStore;

use crate::valkey::{Reply, Valkey, ValkeyError};

/// Server time in milliseconds, inside a script.
const NOW: &str = "local t = redis.call('TIME') local now = tonumber(t[1]) * 1000 + math.floor(tonumber(t[2]) / 1000)";

/// KEYS[1] bucket; ARGV cost, capacity, refill per second. Returns `{1, left}` or `{0, wait}`
/// with `wait` in seconds (`-1` = never), both as text so Lua keeps the fraction.
const TAKE: &str = r"
local cost = tonumber(ARGV[1])
local cap = tonumber(ARGV[2])
local refill = tonumber(ARGV[3])
local b = redis.call('HMGET', KEYS[1], 'left', 'at')
local left = cap
if b[1] then
  local elapsed = math.max(0, now - tonumber(b[2])) / 1000
  left = math.min(cap, tonumber(b[1]) + elapsed * refill)
end
local enough = left + 1e-6 >= cost
if enough then left = math.max(0, left - cost) end
if left < cap then
  redis.call('HSET', KEYS[1], 'left', string.format('%.17g', left), 'at', now)
  local ttl = 86400000
  if refill > 0 then ttl = math.ceil((cap - left) / refill * 1000) + 1000 end
  redis.call('PEXPIRE', KEYS[1], ttl)
else
  redis.call('DEL', KEYS[1])
end
if enough then return {1, string.format('%.17g', left)} end
if cost > cap or refill <= 0 then return {0, '-1'} end
return {0, string.format('%.17g', (cost - left) / refill)}
";

/// KEYS[1] counter; ARGV amount, ttl ms (set at the first write only), the largest value.
const ADD: &str = r"
local ok = pcall(redis.call, 'INCRBY', KEYS[1], ARGV[1])
if not ok then
  redis.call('SET', KEYS[1], ARGV[3], 'KEEPTTL')
end
if redis.call('PTTL', KEYS[1]) < 0 then redis.call('PEXPIRE', KEYS[1], ARGV[2]) end
-- The stored string, not a Lua number: Lua numbers are doubles and lose large totals.
return redis.call('GET', KEYS[1])
";

/// KEYS[1] slot set; ARGV holder, limit, lease ms. 1 = granted.
const ACQUIRE: &str = r"
redis.call('ZREMRANGEBYSCORE', KEYS[1], '-inf', now)
local lease = tonumber(ARGV[3])
if redis.call('ZSCORE', KEYS[1], ARGV[1]) then
  redis.call('ZADD', KEYS[1], now + lease, ARGV[1])
  redis.call('PEXPIRE', KEYS[1], lease)
  return 1
end
if redis.call('ZCARD', KEYS[1]) >= tonumber(ARGV[2]) then return 0 end
redis.call('ZADD', KEYS[1], now + lease, ARGV[1])
redis.call('PEXPIRE', KEYS[1], lease)
return 1
";

/// How long a concurrency slot lasts without renewal, by default.
pub const DEFAULT_SLOT_LEASE: Duration = Duration::from_secs(60);
/// A daily counter is kept two days, like the in-memory store.
const DAILY_TTL: Duration = Duration::from_hours(48);
/// What `take` answers while Valkey is down and the store fails closed.
const RETRY_WHILE_DOWN: Duration = Duration::from_secs(1);
/// Outage warnings at most this often.
const WARN_EVERY_MS: i64 = 10_000;

/// The cluster's [`RateLimitStore`] in Valkey.
pub struct ValkeyRateLimitStore {
    valkey: Valkey,
    fail: FailMode,
    slot_lease: Duration,
    last_warning: AtomicI64,
}

impl std::fmt::Debug for ValkeyRateLimitStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValkeyRateLimitStore")
            .field("fail", &self.fail)
            .field("slot_lease", &self.slot_lease)
            .finish_non_exhaustive()
    }
}

fn millis(d: Duration) -> String {
    u64::try_from(d.as_millis())
        .unwrap_or(u64::MAX)
        .max(1)
        .to_string()
}

/// Rounds up to whole milliseconds, like the in-memory store.
fn wait_from_secs(secs: f64) -> Duration {
    if secs < 0.0 || !secs.is_finite() {
        return Duration::MAX;
    }
    let d = Duration::try_from_secs_f64(secs).unwrap_or(Duration::MAX);
    u64::try_from(d.as_nanos().div_ceil(1_000_000)).map_or(Duration::MAX, Duration::from_millis)
}

impl ValkeyRateLimitStore {
    /// A store on `valkey`; `fail` says what happens while it cannot be reached. Concurrency
    /// slots last [`DEFAULT_SLOT_LEASE`] unless renewed ([`Self::with_slot_lease`]).
    #[must_use]
    pub fn new(valkey: Valkey, fail: FailMode) -> Self {
        Self {
            valkey,
            fail,
            slot_lease: DEFAULT_SLOT_LEASE,
            last_warning: AtomicI64::new(i64::MIN),
        }
    }

    /// How long a concurrency slot lasts without renewal (`cluster.stream_slot_lease`): the
    /// longest a dead replica's streams still count.
    #[must_use]
    pub fn with_slot_lease(mut self, lease: Duration) -> Self {
        self.slot_lease = lease.max(Duration::from_secs(1));
        self
    }

    fn key(&self, key: &str) -> String {
        self.valkey.key(&format!("rl:{key}"))
    }

    async fn script(&self, body: &str, key: &str, args: &[&[u8]]) -> Result<Reply, ValkeyError> {
        let script = format!("{NOW}\n{body}");
        self.valkey.eval(&script, &[&self.key(key)], args).await
    }

    fn down(&self, error: &ValkeyError) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        let last = self.last_warning.load(Ordering::Relaxed);
        if now.saturating_sub(last) >= WARN_EVERY_MS
            && self
                .last_warning
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            tracing::warn!(%error, fail = ?self.fail, "shared rate limits: valkey unavailable");
        }
    }

    async fn add(&self, key: &str, amount: u64, ttl: Duration) -> u64 {
        let amount = i64::try_from(amount).unwrap_or(i64::MAX).to_string();
        let max = i64::MAX.to_string();
        let ttl = millis(ttl);
        let args: [&[u8]; 3] = [amount.as_bytes(), ttl.as_bytes(), max.as_bytes()];
        match self.script(ADD, key, &args).await.and_then(|r| r.int()) {
            Ok(total) => u64::try_from(total).unwrap_or(0),
            Err(error) => {
                self.down(&error);
                0
            }
        }
    }

    async fn get(&self, key: &str) -> u64 {
        let key = self.key(key);
        match self
            .valkey
            .cmd(&[b"GET", key.as_bytes()])
            .await
            .and_then(|r| r.int())
        {
            Ok(n) => u64::try_from(n).unwrap_or(0),
            Err(error) => {
                self.down(&error);
                0
            }
        }
    }
}

fn parse_take(reply: &Reply) -> Result<Result<u32, Duration>, ValkeyError> {
    let Reply::Array(items) = reply else {
        return Err(ValkeyError::Protocol);
    };
    let [ok, value] = items.as_slice() else {
        return Err(ValkeyError::Protocol);
    };
    let value: f64 = value
        .text()?
        .and_then(|t| t.parse().ok())
        .ok_or(ValkeyError::Protocol)?;
    if ok.int()? == 1 {
        // Between 0 and the capacity, a u32.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        Ok(Ok((value + 1e-6) as u32))
    } else {
        Ok(Err(wait_from_secs(value)))
    }
}

#[async_trait]
impl RateLimitStore for ValkeyRateLimitStore {
    async fn take(
        &self,
        key: &str,
        cost: u32,
        capacity: u32,
        refill_per_sec: f64,
    ) -> Result<u32, Duration> {
        let (cost_s, cap_s) = (cost.to_string(), capacity.to_string());
        let refill = format!("{refill_per_sec:.17}");
        let args: [&[u8]; 3] = [cost_s.as_bytes(), cap_s.as_bytes(), refill.as_bytes()];
        let reply = self.script(TAKE, key, &args).await;
        match reply.as_ref().map_err(Clone::clone).and_then(parse_take) {
            Ok(result) => result,
            Err(error) => {
                self.down(&error);
                match self.fail {
                    FailMode::Closed => Err(RETRY_WHILE_DOWN),
                    FailMode::Open => Ok(capacity.saturating_sub(cost)),
                }
            }
        }
    }

    async fn add_daily(&self, key: &str, amount: u64) -> u64 {
        self.add(key, amount, DAILY_TTL).await
    }

    async fn get_daily(&self, key: &str) -> u64 {
        self.get(key).await
    }

    async fn add_window(&self, key: &str, amount: u64, ttl: Duration) -> u64 {
        self.add(key, amount, ttl).await
    }

    async fn get_window(&self, key: &str) -> u64 {
        self.get(key).await
    }

    async fn acquire_slot(&self, key: &str, holder: &str, limit: u32, lease: Duration) -> bool {
        let limit = limit.to_string();
        let lease = millis(lease);
        let args: [&[u8]; 3] = [holder.as_bytes(), limit.as_bytes(), lease.as_bytes()];
        match self.script(ACQUIRE, key, &args).await.and_then(|r| r.int()) {
            Ok(granted) => granted == 1,
            Err(error) => {
                self.down(&error);
                self.fail == FailMode::Open
            }
        }
    }

    async fn release_slot(&self, key: &str, holder: &str) {
        let key = self.key(key);
        if let Err(error) = self
            .valkey
            .cmd(&[b"ZREM", key.as_bytes(), holder.as_bytes()])
            .await
        {
            self.down(&error);
        }
    }

    fn slot_lease(&self) -> Option<Duration> {
        Some(self.slot_lease)
    }

    async fn check(&self) -> Result<(), String> {
        self.valkey.ping().await.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_round_up_to_milliseconds_and_never_is_forever() {
        assert_eq!(wait_from_secs(2.0), Duration::from_secs(2));
        assert_eq!(wait_from_secs(0.000_1), Duration::from_millis(1));
        assert_eq!(wait_from_secs(-1.0), Duration::MAX);
        let ok = Reply::Array(vec![Reply::Int(1), Reply::Bulk(b"1.9999999".to_vec())]);
        assert_eq!(parse_take(&ok), Ok(Ok(2)));
        let wait = Reply::Array(vec![Reply::Int(0), Reply::Bulk(b"0.5".to_vec())]);
        assert_eq!(parse_take(&wait), Ok(Err(Duration::from_millis(500))));
    }
}
