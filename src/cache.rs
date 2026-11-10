//! Session-only caches (never persisted, cleared on close).
//!
//! Ported from `electron/season-cache.ts`: the resolved episode list for a
//! `(imdb/tmdb id, season)` pair is reused while the app runs so a retry of the
//! same season does not re-resolve everything from the providers.
//!
//! Contract: bounded capacity, TTL, deterministic clock injection
//! (`get_at`/`insert_at`) so tests never depend on wall-clock time.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// Bounded TTL cache. `get` is lazy eviction (no background task).
#[derive(Debug)]
pub struct SessionCache<K, V> {
    ttl: Duration,
    capacity: usize,
    entries: HashMap<K, Entry<V>>,
}

#[derive(Debug)]
struct Entry<V> {
    inserted: Instant,
    value: V,
}

impl<K, V> SessionCache<K, V>
where
    K: Eq + Hash + Clone,
    V: Clone,
{
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Self {
            ttl,
            capacity: capacity.max(1),
            entries: HashMap::new(),
        }
    }

    /// Look up a live entry using the real clock.
    pub fn get(&self, key: &K) -> Option<V> {
        self.get_at(key, Instant::now())
    }

    /// Look up a live entry at an explicit instant (deterministic tests).
    pub fn get_at(&self, key: &K, now: Instant) -> Option<V> {
        let entry = self.entries.get(key)?;
        if now.duration_since(entry.inserted) >= self.ttl {
            return None;
        }
        Some(entry.value.clone())
    }

    /// Insert using the real clock, evicting the oldest entry when full.
    pub fn insert(&mut self, key: K, value: V) {
        self.insert_at(key, value, Instant::now());
    }

    /// Insert at an explicit instant.
    pub fn insert_at(&mut self, key: K, value: V, now: Instant) {
        if self.entries.len() >= self.capacity && !self.entries.contains_key(&key) {
            self.evict_oldest();
        }
        self.entries.insert(
            key,
            Entry {
                inserted: now,
                value,
            },
        );
    }

    /// Drop expired entries; returns how many were removed.
    pub fn purge_expired_at(&mut self, now: Instant) -> usize {
        let ttl = self.ttl;
        let before = self.entries.len();
        self.entries
            .retain(|_, e| now.duration_since(e.inserted) < ttl);
        before - self.entries.len()
    }

    fn evict_oldest(&mut self) {
        if let Some(oldest) = self
            .entries
            .iter()
            .min_by_key(|(_, e)| e.inserted)
            .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest);
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Cleared on app close; also used by tests and by "forget this season".
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Resolution cache key: one entry per (series identity, season).
pub fn resolution_key(series_id: &str, season: u32) -> String {
    format!("{series_id}:s{season}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_within_ttl_and_miss_after() {
        let mut cache: SessionCache<String, Vec<u32>> =
            SessionCache::new(Duration::from_secs(60), 10);
        let t0 = Instant::now();
        cache.insert_at("x".into(), vec![1, 2, 3], t0);
        assert_eq!(
            cache.get_at(&"x".into(), t0 + Duration::from_secs(30)),
            Some(vec![1, 2, 3])
        );
        assert_eq!(
            cache.get_at(&"x".into(), t0 + Duration::from_secs(61)),
            None
        );
    }

    #[test]
    fn evicts_oldest_when_capacity_reached() {
        let mut cache: SessionCache<String, u32> = SessionCache::new(Duration::from_secs(60), 2);
        let t0 = Instant::now();
        cache.insert_at("a".into(), 1, t0);
        cache.insert_at("b".into(), 2, t0 + Duration::from_millis(1));
        cache.insert_at("c".into(), 3, t0 + Duration::from_millis(2));
        assert_eq!(cache.len(), 2);
        assert_eq!(
            cache.get_at(&"a".into(), t0 + Duration::from_millis(3)),
            None
        );
        assert_eq!(
            cache.get_at(&"c".into(), t0 + Duration::from_millis(3)),
            Some(3)
        );
    }

    #[test]
    fn purge_removes_only_expired() {
        let mut cache: SessionCache<String, u32> = SessionCache::new(Duration::from_secs(10), 10);
        let t0 = Instant::now();
        cache.insert_at("old".into(), 1, t0);
        cache.insert_at("new".into(), 2, t0 + Duration::from_secs(9));
        let removed = cache.purge_expired_at(t0 + Duration::from_secs(11));
        assert_eq!(removed, 1);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn cache_is_session_only() {
        let mut cache: SessionCache<String, u32> = SessionCache::new(Duration::from_secs(10), 5);
        cache.insert("k".into(), 1);
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn resolution_key_shape() {
        assert_eq!(resolution_key("tt12345", 3), "tt12345:s3");
    }
}
