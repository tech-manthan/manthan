//! Small in-memory building blocks: a map with a size cap, and one async lock per key.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// Locks a map that stays valid even if a holder panicked.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A map that forgets its oldest entries instead of growing past `cap`.
#[derive(Debug)]
pub struct BoundedMap<K, V> {
    cap: usize,
    map: HashMap<K, (V, i64)>,
}

impl<K: Eq + Hash, V> BoundedMap<K, V> {
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            map: HashMap::new(),
        }
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key).map(|(v, _)| v)
    }

    pub fn remove(&mut self, key: &K) {
        self.map.remove(key);
    }

    pub fn take(&mut self, key: &K) -> Option<V> {
        self.map.remove(key).map(|(v, _)| v)
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&V) -> bool) {
        self.map.retain(|_, (v, _)| keep(v));
    }

    pub fn is_full_for(&self, key: &K) -> bool {
        self.map.len() >= self.cap && !self.map.contains_key(key)
    }

    /// Stores a value stamped with the current time. A full map first drops its oldest eighth, so
    /// the scan is paid rarely.
    pub fn insert(&mut self, key: K, value: V, now: i64) {
        if self.is_full_for(&key) {
            let mut stamps: Vec<i64> = self.map.values().map(|(_, at)| *at).collect();
            let mut drop_count = (self.cap / 8).max(1);
            let (_, cutoff, _) = stamps.select_nth_unstable(drop_count - 1);
            let cutoff = *cutoff;
            self.map.retain(|_, (_, at)| {
                let goes = *at <= cutoff && drop_count > 0;
                drop_count -= usize::from(goes);
                !goes
            });
        }
        self.map.insert(key, (value, now));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

/// Serialises work per key. Unused locks are dropped.
#[derive(Debug)]
pub struct KeyedLocks<K>(Mutex<HashMap<K, Weak<AsyncMutex<()>>>>);

impl<K> Default for KeyedLocks<K> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl<K: Eq + Hash> KeyedLocks<K> {
    pub async fn lock(&self, key: K) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut map = lock(&self.0);
            if let Some(mutex) = map.get(&key).and_then(Weak::upgrade) {
                mutex
            } else {
                // Amortised clean-up: only when the map is about to grow.
                if map.len() == map.capacity() {
                    map.retain(|_, weak| weak.strong_count() > 0);
                }
                let mutex = Arc::new(AsyncMutex::new(()));
                map.insert(key, Arc::downgrade(&mutex));
                mutex
            }
        };
        mutex.lock_owned().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_map_drops_the_oldest() {
        let mut map = BoundedMap::new(8);
        for i in 0..8 {
            map.insert(i, (), i);
        }
        map.insert(8, (), 8);
        assert_eq!((map.len(), map.get(&0), map.get(&8)), (8, None, Some(&())));
        // Equal stamps must not empty the map.
        let mut same = BoundedMap::new(8);
        for i in 0..100 {
            same.insert(i, (), 0);
        }
        assert_eq!(same.len(), 8);
    }

    #[tokio::test]
    async fn locks_are_per_key_and_cleaned_up() {
        let locks = KeyedLocks::default();
        let a = locks.lock(1).await;
        let _b = locks.lock(2).await;
        let wait = std::time::Duration::from_millis(20);
        assert!(tokio::time::timeout(wait, locks.lock(1)).await.is_err());
        drop(a);
        drop(locks.lock(1).await);
        for i in 10..1010 {
            drop(locks.lock(i).await);
        }
        assert!(lock(&locks.0).len() < 1000);
    }
}
