use std::sync::{Arc, Mutex};
use std::time::Duration;

use manthan_protocol::time::{Clock, UnixMillis};
use uuid::Uuid;

use crate::bounded::{BoundedMap, lock};
use crate::{ApiKeyAuth, UserAuth};

/// Short-lived cache of API-key and user lookups. Entries live at most 5 seconds.
///
/// The `invalidate_*` methods run before the call that made them necessary returns: key revoke,
/// user disable, delete or role change, and session revoke.
pub trait CredentialCache: Send + Sync + 'static {
    /// Found keys only; misses are not cached.
    fn get_api_key(&self, prefix: &str) -> Option<Arc<ApiKeyAuth>>;
    /// Stores a key under its prefix.
    fn put_api_key(&self, prefix: &str, value: Arc<ApiKeyAuth>);
    /// Role, status and plan: the authorisation source.
    fn get_user(&self, id: Uuid) -> Option<Arc<UserAuth>>;
    /// Stores a user.
    fn put_user(&self, id: Uuid, value: Arc<UserAuth>);
    /// Forgets one key.
    fn invalidate_api_key(&self, prefix: &str);
    /// Forgets one user.
    fn invalidate_user(&self, id: Uuid);
    /// Forgets every key, when `auth.api_keys.enabled` changes.
    fn clear_api_keys(&self);
}

const TTL: Duration = Duration::from_secs(5);
const MAX_ENTRIES: usize = 10_000;

type Cached<T> = (Arc<T>, UnixMillis);

/// [`CredentialCache`] in memory: 5 seconds, bounded.
pub struct TtlCredentialCache {
    clock: Arc<dyn Clock>,
    keys: Mutex<BoundedMap<String, Cached<ApiKeyAuth>>>,
    users: Mutex<BoundedMap<Uuid, Cached<UserAuth>>>,
}

impl std::fmt::Debug for TtlCredentialCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TtlCredentialCache").finish_non_exhaustive()
    }
}

impl TtlCredentialCache {
    /// Empty.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            keys: Mutex::new(BoundedMap::new(MAX_ENTRIES)),
            users: Mutex::new(BoundedMap::new(MAX_ENTRIES)),
        }
    }

    /// Forgets everything (after missed invalidations, e.g. a lost connection to the other
    /// replicas).
    pub fn clear(&self) {
        lock(&self.keys).clear();
        lock(&self.users).clear();
    }

    fn fresh<T>(&self, cached: Option<&Cached<T>>) -> Option<Arc<T>> {
        let (value, at) = cached?;
        let now = self.clock.now();
        // A clock that was set back must not keep entries alive.
        (*at <= now && now < at.saturating_add(TTL)).then(|| Arc::clone(value))
    }
}

impl CredentialCache for TtlCredentialCache {
    fn get_api_key(&self, prefix: &str) -> Option<Arc<ApiKeyAuth>> {
        self.fresh(lock(&self.keys).get(&prefix.to_owned()))
    }

    fn put_api_key(&self, prefix: &str, value: Arc<ApiKeyAuth>) {
        let now = self.clock.now();
        lock(&self.keys).insert(prefix.to_owned(), (value, now), now.0);
    }

    fn get_user(&self, id: Uuid) -> Option<Arc<UserAuth>> {
        self.fresh(lock(&self.users).get(&id))
    }

    fn put_user(&self, id: Uuid, value: Arc<UserAuth>) {
        let now = self.clock.now();
        lock(&self.users).insert(id, (value, now), now.0);
    }

    fn invalidate_api_key(&self, prefix: &str) {
        lock(&self.keys).remove(&prefix.to_owned());
    }

    fn invalidate_user(&self, id: Uuid) {
        lock(&self.users).remove(&id);
    }

    fn clear_api_keys(&self) {
        lock(&self.keys).clear();
    }
}

#[cfg(test)]
mod tests {
    use manthan_protocol::manthan::{Priority, Role};
    use manthan_protocol::time::FakeClock;

    use super::*;

    #[test]
    fn entries_live_five_seconds_and_can_be_dropped() {
        let clock = Arc::new(FakeClock::new(UnixMillis(1000)));
        let cache = TtlCredentialCache::new(Arc::clone(&clock) as Arc<dyn Clock>);
        let user = Arc::new(crate::testing::user(Role::Member));
        let key = Arc::new(ApiKeyAuth {
            org_id: None,
            id: Uuid::now_v7(),
            user_id: user.id,
            prefix: "p".to_owned(),
            key_hash: String::new(),
            scopes: Vec::new(),
            priority: Priority::Batch,
            expires_at: None,
            revoked_at: None,
        });
        let fill = || {
            cache.put_user(user.id, Arc::clone(&user));
            cache.put_api_key("p", Arc::clone(&key));
        };
        let held = || {
            (
                cache.get_user(user.id).is_some(),
                cache.get_api_key("p").is_some(),
            )
        };
        fill();
        clock.advance(Duration::from_millis(4999));
        assert_eq!(held(), (true, true));
        clock.advance(Duration::from_millis(1));
        assert_eq!(held(), (false, false));
        fill();
        clock.set(UnixMillis(0));
        assert_eq!(held(), (false, false));
        fill();
        cache.invalidate_user(user.id);
        cache.invalidate_api_key("p");
        assert_eq!(held(), (false, false));
        fill();
        cache.clear_api_keys();
        assert_eq!(held(), (true, false));
    }
}
