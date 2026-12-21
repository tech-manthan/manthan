use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use manthan_protocol::time::{Clock, UnixMillis};

use crate::bounded::lock;

/// What is being limited, e.g. `("login_ip", "198.51.100.7")`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AttemptKey {
    /// The throttle.
    pub scope: &'static str,
    /// Account, IP key, or both.
    pub subject: String,
}

/// Whether an attempt may proceed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptDecision {
    /// Go ahead.
    Allowed,
    /// Refuse without doing the work (no Argon2 hash during a backoff).
    Blocked {
        /// When to try again.
        retry_after: Duration,
    },
}

/// Built from the current flag values on each call, so flag changes apply at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttemptPolicy {
    /// At most `max` attempts per sliding `window` (per-IP limits).
    Window {
        /// Attempts allowed.
        max: u32,
        /// Length of the window.
        window: Duration,
    },
    /// After `free` failures: `base × 2^(n − free)`, capped at `max_backoff` (account backoff).
    Backoff {
        /// Failures without a delay.
        free: u32,
        /// First delay.
        base: Duration,
        /// Longest delay.
        max_backoff: Duration,
    },
}

/// The one implementation behind every auth throttle. Memory is bounded: entries expire after
/// their window or backoff, and a scope that is full refuses new subjects (fails closed).
pub trait AttemptLimiter: Send + Sync + 'static {
    /// Checks before doing the work. Does not count.
    fn check(&self, key: &AttemptKey, policy: &AttemptPolicy) -> AttemptDecision;
    /// Counts a failure (or, for pure rate limits, every attempt).
    fn record_failure(&self, key: &AttemptKey, policy: &AttemptPolicy);
    /// Resets the counter after a success.
    fn reset(&self, key: &AttemptKey);
}

/// The subject of every per-IP limit. IPv6 counts as its /64, because one user owns at least that
/// much; IPv4-mapped IPv6 counts as the IPv4 address.
pub fn ip_key(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.to_string(),
        IpAddr::V6(ip) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{}/64", Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}

/// Subjects remembered at most per scope. An entry is small, so this is a few megabytes each.
const MAX_SUBJECTS: usize = 50_000;
/// How often a full scope looks for expired entries.
const PRUNE_EVERY: Duration = Duration::from_secs(1);

/// [`AttemptLimiter`] in memory. Counters are lost on restart (flags.md § Login throttling).
pub struct MemoryAttemptLimiter {
    clock: Arc<dyn Clock>,
    cap: usize,
    scopes: Mutex<HashMap<&'static str, Scope>>,
}

/// The subjects of one throttle. An entry that still matters is never evicted, or a flood of new
/// subjects would wipe a victim's counter: a full scope refuses new subjects instead (fail closed).
#[derive(Debug, Default)]
struct Scope {
    entries: HashMap<String, Entry>,
    next_prune: i64,
}

impl Scope {
    /// Drops expired entries, at most once per [`PRUNE_EVERY`]. Whether there is room afterwards.
    fn has_room(&mut self, cap: usize, now: UnixMillis) -> bool {
        if self.entries.len() >= cap && now.0 >= self.next_prune {
            self.entries.retain(|_, e| e.until > now);
            self.next_prune = now.saturating_add(PRUNE_EVERY).0;
        }
        self.entries.len() < cap
    }
}

impl std::fmt::Debug for MemoryAttemptLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryAttemptLimiter")
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Entry {
    /// For windows: when the latest attempts happened, at most `max` of them.
    times: VecDeque<i64>,
    /// For backoffs: failures in a row.
    failures: u32,
    last: UnixMillis,
    /// When the entry no longer matters.
    until: UnixMillis,
}

impl MemoryAttemptLimiter {
    /// No attempts yet.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_capacity(clock, MAX_SUBJECTS)
    }

    /// `cap` subjects per scope.
    pub fn with_capacity(clock: Arc<dyn Clock>, cap: usize) -> Self {
        Self {
            clock,
            cap,
            scopes: Mutex::new(HashMap::new()),
        }
    }
}

/// `base × 2^(failures − free)`, capped; nothing below `free` failures.
fn backoff(failures: u32, free: u32, base: Duration, max: Duration) -> Duration {
    match failures.checked_sub(free) {
        None => Duration::ZERO,
        Some(doublings) => 1_u32
            .checked_shl(doublings)
            .map_or(max, |factor| base.saturating_mul(factor))
            .min(max),
    }
}

fn millis(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Blocked until `end`, or allowed if that has passed.
fn until(end: i64, now: UnixMillis) -> AttemptDecision {
    match u64::try_from(end.saturating_sub(now.0)) {
        Ok(left) if left > 0 => AttemptDecision::Blocked {
            retry_after: Duration::from_millis(left),
        },
        _ => AttemptDecision::Allowed,
    }
}

impl AttemptLimiter for MemoryAttemptLimiter {
    fn check(&self, key: &AttemptKey, policy: &AttemptPolicy) -> AttemptDecision {
        let now = self.clock.now();
        let mut scopes = lock(&self.scopes);
        let scope = scopes.entry(key.scope).or_default();
        let entry = scope.entries.get(&key.subject);
        if entry.is_none() && !scope.has_room(self.cap, now) {
            return AttemptDecision::Blocked {
                retry_after: PRUNE_EVERY,
            };
        }
        let entry = scope.entries.get(&key.subject);
        match *policy {
            AttemptPolicy::Window { max: 0, window } => AttemptDecision::Blocked {
                retry_after: window,
            },
            AttemptPolicy::Window { max, window } => {
                // Blocked until the `max`-th latest attempt leaves the window.
                let times = entry.map(|e| &e.times);
                let decisive = times.and_then(|t| {
                    let index = t.len().checked_sub(max as usize)?;
                    t.get(index)
                });
                decisive.map_or(AttemptDecision::Allowed, |at| {
                    until(at.saturating_add(millis(window)), now)
                })
            }
            AttemptPolicy::Backoff {
                free,
                base,
                max_backoff,
            } => entry.map_or(AttemptDecision::Allowed, |e| {
                let delay = backoff(e.failures, free, base, max_backoff);
                until(e.last.saturating_add(delay).0, now)
            }),
        }
    }

    fn record_failure(&self, key: &AttemptKey, policy: &AttemptPolicy) {
        let now = self.clock.now();
        let mut scopes = lock(&self.scopes);
        let scope = scopes.entry(key.scope).or_default();
        if !scope.entries.contains_key(&key.subject) && !scope.has_room(self.cap, now) {
            return; // `check` refuses this subject until there is room.
        }
        let mut entry = match scope.entries.remove(&key.subject) {
            Some(e) if e.until > now => e,
            _ => Entry {
                times: VecDeque::new(),
                failures: 0,
                last: now,
                until: now,
            },
        };
        entry.last = now;
        entry.until = match *policy {
            AttemptPolicy::Window { max, window } => {
                entry.times.push_back(now.0);
                let oldest = now.0.saturating_sub(millis(window));
                while entry.times.len() > max as usize
                    || entry.times.front().is_some_and(|t| *t <= oldest)
                {
                    entry.times.pop_front();
                }
                now.saturating_add(window)
            }
            AttemptPolicy::Backoff {
                free,
                base,
                max_backoff,
            } => {
                entry.failures = entry.failures.saturating_add(1);
                // Remembered beyond the delay itself, or the delay would never double.
                let delay = backoff(entry.failures, free, base, max_backoff);
                now.saturating_add(delay).saturating_add(max_backoff)
            }
        };
        scope.entries.insert(key.subject.clone(), entry);
    }

    fn reset(&self, key: &AttemptKey) {
        if let Some(scope) = lock(&self.scopes).get_mut(key.scope) {
            scope.entries.remove(&key.subject);
        }
    }
}

#[cfg(test)]
mod tests {
    use manthan_protocol::time::FakeClock;

    use super::*;

    const SEC: Duration = Duration::from_secs(1);

    fn limiter() -> (Arc<FakeClock>, MemoryAttemptLimiter) {
        let clock = Arc::new(FakeClock::new(UnixMillis(1_797_638_400_000)));
        (Arc::clone(&clock), MemoryAttemptLimiter::new(clock))
    }

    fn subject(name: &str) -> AttemptKey {
        AttemptKey {
            scope: "test",
            subject: name.to_owned(),
        }
    }

    fn wait(limiter: &MemoryAttemptLimiter, policy: &AttemptPolicy) -> u64 {
        match limiter.check(&subject("a"), policy) {
            AttemptDecision::Allowed => 0,
            AttemptDecision::Blocked { retry_after } => retry_after.as_secs(),
        }
    }

    #[test]
    fn windows_slide() {
        let (clock, limiter) = limiter();
        let policy = AttemptPolicy::Window {
            max: 2,
            window: 60 * SEC,
        };
        limiter.record_failure(&subject("a"), &policy);
        clock.advance(40 * SEC);
        assert_eq!(wait(&limiter, &policy), 0);
        limiter.record_failure(&subject("a"), &policy);
        assert_eq!(wait(&limiter, &policy), 20);
        let other = limiter.check(&subject("b"), &policy);
        assert_eq!(other, AttemptDecision::Allowed);
        clock.advance(20 * SEC);
        assert_eq!(wait(&limiter, &policy), 0);
        limiter.record_failure(&subject("a"), &policy);
        assert_eq!(wait(&limiter, &policy), 40);
        limiter.reset(&subject("a"));
        assert_eq!(wait(&limiter, &policy), 0);
    }

    #[test]
    fn backoff_doubles_is_capped_and_is_forgotten() {
        let (clock, limiter) = limiter();
        let policy = AttemptPolicy::Backoff {
            free: 2,
            base: 30 * SEC,
            max_backoff: 100 * SEC,
        };
        let mut seen = Vec::new();
        for _ in 0..40 {
            limiter.record_failure(&subject("a"), &policy);
            let delay = wait(&limiter, &policy);
            clock.advance(u32::try_from(delay).unwrap() * SEC);
            assert_eq!(wait(&limiter, &policy), 0);
            seen.push(delay);
        }
        assert_eq!(seen[..5], [0, 30, 60, 100, 100]);
        assert!(seen[5..].iter().all(|d| *d == 100));
        clock.advance(101 * SEC);
        limiter.record_failure(&subject("a"), &policy);
        assert_eq!(wait(&limiter, &policy), 0);
    }

    #[test]
    fn memory_is_bounded() {
        let (_, limiter) = limiter();
        let policy = AttemptPolicy::Window {
            max: 1,
            window: SEC,
        };
        for i in 0..MAX_SUBJECTS + 10 {
            limiter.record_failure(&subject(&i.to_string()), &policy);
        }
        assert!(
            lock(&limiter.scopes)
                .values()
                .all(|s| s.entries.len() <= MAX_SUBJECTS)
        );
    }

    fn scoped(scope: &'static str, name: &str) -> AttemptKey {
        AttemptKey {
            scope,
            subject: name.to_owned(),
        }
    }

    /// T-AUTH-01, T-AUTH-08: junk subjects cannot push a victim's counter out of memory.
    #[test]
    fn a_flood_neither_evicts_live_counters_nor_opens_a_full_scope() {
        let clock = Arc::new(FakeClock::new(UnixMillis(1_797_638_400_000)));
        let limiter = MemoryAttemptLimiter::with_capacity(Arc::clone(&clock) as _, 8);
        let backoff = AttemptPolicy::Backoff {
            free: 1,
            base: 30 * SEC,
            max_backoff: 900 * SEC,
        };
        let window = AttemptPolicy::Window {
            max: 1,
            window: 60 * SEC,
        };
        let victim = scoped("login_account", "victim");
        limiter.record_failure(&victim, &backoff);
        limiter.record_failure(&victim, &backoff);
        // Other scopes have their own room.
        for i in 0..100 {
            limiter.record_failure(&scoped("login_ip", &i.to_string()), &window);
        }
        // The same scope fills up, and then refuses newcomers instead of forgetting.
        for i in 0..100 {
            limiter.record_failure(&scoped("login_account", &i.to_string()), &backoff);
        }
        assert_ne!(limiter.check(&victim, &backoff), AttemptDecision::Allowed);
        let newcomer = scoped("login_account", "new");
        assert_ne!(limiter.check(&newcomer, &backoff), AttemptDecision::Allowed);
        let newcomer_ip = scoped("login_ip", "new");
        assert_ne!(
            limiter.check(&newcomer_ip, &window),
            AttemptDecision::Allowed
        );
        // Once the entries have expired there is room again.
        clock.advance(2000 * SEC);
        assert_eq!(limiter.check(&newcomer, &backoff), AttemptDecision::Allowed);
        limiter.record_failure(&newcomer, &backoff);
        assert_eq!(limiter.check(&victim, &backoff), AttemptDecision::Allowed);
    }

    fn key(ip: &str) -> String {
        ip_key(ip.parse().unwrap())
    }

    #[test]
    fn ipv4_counts_per_address_even_when_mapped() {
        assert_eq!(key("198.51.100.7"), "198.51.100.7");
        assert_eq!(key("::ffff:198.51.100.7"), "198.51.100.7");
        assert_ne!(key("198.51.100.7"), key("198.51.100.8"));
    }

    #[test]
    fn ipv6_counts_per_64() {
        assert_eq!(key("2001:db8:1:2:3:4:5:6"), "2001:db8:1:2::/64");
        assert_eq!(key("2001:db8:1:2::"), key("2001:db8:1:2:ffff::1"));
        assert_ne!(key("2001:db8:1:2::1"), key("2001:db8:1:3::1"));
        assert_eq!(key("::1"), "::/64");
    }
}
