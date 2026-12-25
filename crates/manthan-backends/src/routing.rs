//! Which worker of a model takes a request: pure decisions, no I/O, so every rule is tested
//! without engines.
//!
//! In order:
//! 1. Only workers that are up, fresh (a heartbeat within `ops.workers.heartbeat_timeout`) and,
//!    for a LoRA adapter, that report having it.
//! 2. With `routing.kv_admission`: only workers whose reported free KV cache holds the prompt.
//!    None left: the request is refused (the queue waits, or 503 with `Retry-After`).
//! 3. With `routing.prefix_affinity`: the worker that the prompt's leading messages hash to
//!    (rendezvous hashing, so adding a worker moves few prefixes), unless it is full or
//!    [`AFFINITY_SLACK`] busier than the least busy worker.
//! 4. Otherwise the least busy worker.
//!
//! The rest of the list, least busy first, is where a failed attempt goes next.

use sha2::{Digest as _, Sha256};

/// A sticky worker keeps its prefixes until it carries this much more of its capacity than the
/// least busy one (0.5 = half its slots).
pub const AFFINITY_SLACK: f64 = 0.5;
/// Without a free-block report, a worker whose KV cache is this full takes nothing new.
pub const KV_FULL: f64 = 0.95;

/// What routing knows of one worker.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// Stable name (also the affinity hash input).
    pub name: String,
    /// Requests this server has running on it now.
    pub in_flight: u32,
    /// Running requests the worker reported (all servers).
    pub running: u32,
    /// Requests waiting inside the engine.
    pub waiting: u32,
    /// Requests it takes at once (`max_seqs`).
    pub max: u32,
    /// Free KV cache, in tokens, if reported.
    pub kv_free_tokens: Option<u64>,
    /// KV cache in use, 0–1, if reported.
    pub kv_usage: Option<f64>,
}

impl Candidate {
    /// Share of its capacity in use; may exceed 1 when requests wait inside.
    #[must_use]
    pub fn load(&self) -> f64 {
        let busy = self
            .in_flight
            .max(self.running)
            .saturating_add(self.waiting);
        f64::from(busy) / f64::from(self.max.max(1))
    }

    /// Room in the KV cache for `prompt_tokens` more.
    #[must_use]
    pub fn kv_room(&self, prompt_tokens: u32) -> bool {
        match (self.kv_free_tokens, self.kv_usage) {
            (Some(free), _) => free >= u64::from(prompt_tokens),
            (None, Some(usage)) => usage < KV_FULL,
            (None, None) => true,
        }
    }
}

/// Which rules apply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// `routing.prefix_affinity`.
    pub affinity: bool,
    /// `routing.kv_admission`.
    pub kv_admission: bool,
}

/// Why the first worker of a [`Route`] was picked (metric label `reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The only worker left.
    Only,
    /// The prompt's prefix hashes to it.
    Affinity,
    /// The least busy.
    LeastLoad,
}

impl Reason {
    /// The metric label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Only => "only",
            Self::Affinity => "affinity",
            Self::LeastLoad => "least_load",
        }
    }
}

/// The decision: indexes into the candidates, best first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Try in this order.
    pub order: Vec<usize>,
    /// Why `order[0]`.
    pub reason: Reason,
}

/// Why no worker was picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoRoute {
    /// Nothing serves the model (or the adapter).
    NoWorker,
    /// `routing.kv_admission`: every worker's KV cache is too full.
    NoRoom,
}

/// The affinity key of a prompt: the first `limit` bytes of its leading text.
#[must_use]
pub fn prefix_key(prefix: &[u8], limit: usize) -> [u8; 32] {
    let take = prefix.len().min(limit);
    Sha256::digest(&prefix[..take]).into()
}

fn score(key: &[u8; 32], worker: &str) -> u64 {
    let mut hash = Sha256::new();
    hash.update(key);
    hash.update(worker.as_bytes());
    let digest = hash.finalize();
    u64::from_be_bytes(digest[..8].try_into().unwrap_or_default())
}

/// Orders the workers for one request.
///
/// # Errors
/// [`NoRoute`] when none may take it.
pub fn choose(
    candidates: &[Candidate],
    key: Option<&[u8; 32]>,
    prompt_tokens: u32,
    policy: Policy,
) -> Result<Route, NoRoute> {
    if candidates.is_empty() {
        return Err(NoRoute::NoWorker);
    }
    let mut eligible: Vec<usize> = (0..candidates.len())
        .filter(|&i| !policy.kv_admission || candidates[i].kv_room(prompt_tokens))
        .collect();
    if eligible.is_empty() {
        return Err(NoRoute::NoRoom);
    }
    let by_load = |a: &usize, b: &usize| {
        let (ca, cb) = (&candidates[*a], &candidates[*b]);
        ca.load()
            .total_cmp(&cb.load())
            .then_with(|| ca.name.cmp(&cb.name))
    };
    eligible.sort_by(by_load);
    if eligible.len() == 1 {
        return Ok(Route {
            order: eligible,
            reason: Reason::Only,
        });
    }
    let least = candidates[eligible[0]].load();
    if policy.affinity
        && let Some(key) = key
        && let Some(&sticky) = eligible
            .iter()
            .max_by_key(|&&i| (score(key, &candidates[i].name), std::cmp::Reverse(i)))
    {
        let load = candidates[sticky].load();
        if load < 1.0 && load <= least + AFFINITY_SLACK {
            eligible.retain(|&i| i != sticky);
            eligible.insert(0, sticky);
            return Ok(Route {
                order: eligible,
                reason: Reason::Affinity,
            });
        }
    }
    Ok(Route {
        order: eligible,
        reason: Reason::LeastLoad,
    })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    fn worker(name: &str, in_flight: u32, max: u32) -> Candidate {
        Candidate {
            name: name.to_owned(),
            in_flight,
            running: 0,
            waiting: 0,
            max,
            kv_free_tokens: None,
            kv_usage: None,
        }
    }

    const BOTH: Policy = Policy {
        affinity: true,
        kv_admission: true,
    };

    #[test]
    fn least_load_wins_without_affinity() {
        let workers = [worker("a", 3, 4), worker("b", 1, 4), worker("c", 2, 4)];
        let route = choose(&workers, None, 10, Policy::default()).unwrap();
        assert_eq!(route.order, [1, 2, 0]);
        assert_eq!(route.reason, Reason::LeastLoad);
        let one = choose(&workers[..1], None, 10, Policy::default()).unwrap();
        assert_eq!(one.reason, Reason::Only);
        assert_eq!(choose(&[], None, 1, BOTH), Err(NoRoute::NoWorker));
    }

    #[test]
    fn the_same_prefix_sticks_to_one_worker_until_it_is_busy() {
        let workers: Vec<_> = (0..4).map(|i| worker(&format!("w{i}"), 0, 4)).collect();
        let key = prefix_key(b"You are a coding agent. Repository: ...", 4096);
        let first = choose(&workers, Some(&key), 10, BOTH).unwrap();
        assert_eq!(first.reason, Reason::Affinity);
        let sticky = first.order[0];
        for _ in 0..5 {
            assert_eq!(
                choose(&workers, Some(&key), 10, BOTH).unwrap().order[0],
                sticky
            );
        }
        // Different prefixes spread over the workers.
        let spread: std::collections::BTreeSet<_> = (0..64)
            .map(|i| {
                let key = prefix_key(format!("prompt {i}").as_bytes(), 4096);
                choose(&workers, Some(&key), 10, BOTH).unwrap().order[0]
            })
            .collect();
        assert_eq!(spread.len(), 4);
        // Busier than the slack allows: the least busy takes it.
        let mut busy = workers.clone();
        busy[sticky].in_flight = 3;
        let route = choose(&busy, Some(&key), 10, BOTH).unwrap();
        assert_eq!(route.reason, Reason::LeastLoad);
        assert_ne!(route.order[0], sticky);
        // A worker added later moves few prefixes (rendezvous hashing).
        let mut more = workers.clone();
        more.push(worker("w4", 0, 4));
        let moved = (0..200)
            .filter(|i| {
                let key = prefix_key(format!("p{i}").as_bytes(), 4096);
                let before = choose(&workers, Some(&key), 1, BOTH).unwrap().order[0];
                let after = choose(&more, Some(&key), 1, BOTH).unwrap().order[0];
                before != after
            })
            .count();
        assert!(moved < 80, "{moved} of 200 prefixes moved");
    }

    #[test]
    fn kv_admission_skips_full_workers_and_refuses_when_none_has_room() {
        let mut a = worker("a", 0, 8);
        a.kv_free_tokens = Some(100);
        let mut b = worker("b", 5, 8);
        b.kv_free_tokens = Some(10_000);
        let mut c = worker("c", 0, 8);
        c.kv_usage = Some(0.99);
        let workers = [a, b, c];
        let route = choose(&workers, None, 500, BOTH).unwrap();
        assert_eq!(route.order, [1]);
        assert_eq!(choose(&workers, None, 50_000, BOTH), Err(NoRoute::NoRoom));
        // Off: KV reports do not matter.
        let route = choose(&workers, None, 50_000, Policy::default()).unwrap();
        assert_eq!(route.order.len(), 3);
    }
}
