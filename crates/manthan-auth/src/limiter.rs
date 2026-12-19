use std::net::{IpAddr, Ipv6Addr};
use std::time::Duration;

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
/// their window or backoff, and the oldest are evicted first.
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

#[cfg(test)]
mod tests {
    use super::*;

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
