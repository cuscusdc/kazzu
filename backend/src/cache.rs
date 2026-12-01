//! Bounded, opt-in cache for successful metadata searches.
use crate::{SearchQuery, SearchReport};
use std::{
    collections::VecDeque,
    sync::Mutex,
    time::{Duration, Instant},
};

struct Entry {
    scope: u64,
    query: SearchQuery,
    value: SearchReport,
    inserted: Instant,
}
/// Stores at most `capacity` successful searches for a limited time.
pub struct MetadataCache {
    capacity: usize,
    ttl: Duration,
    entries: Mutex<VecDeque<Entry>>,
}
impl MetadataCache {
    pub fn new(capacity: usize, ttl: Duration) -> Self {
        Self {
            capacity,
            ttl,
            entries: Mutex::new(VecDeque::new()),
        }
    }
    pub(crate) fn get(&self, scope: u64, query: &SearchQuery) -> Option<SearchReport> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|entry| entry.inserted.elapsed() < self.ttl);
        let index = entries
            .iter()
            .position(|entry| entry.scope == scope && entry.query == *query)?;
        let entry = entries.remove(index)?;
        let value = entry.value.clone();
        entries.push_back(entry);
        Some(value)
    }
    pub(crate) fn insert(&self, scope: u64, query: SearchQuery, value: SearchReport) {
        if self.capacity == 0 || self.ttl.is_zero() || !value.failures.is_empty() {
            return;
        }
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|entry| {
            entry.inserted.elapsed() < self.ttl && (entry.scope != scope || entry.query != query)
        });
        while entries.len() >= self.capacity {
            entries.pop_front();
        }
        entries.push_back(Entry {
            scope,
            query,
            value,
            inserted: Instant::now(),
        });
    }
    pub fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_recent_entries_survive() {
        let c = MetadataCache::new(2, Duration::from_secs(60));
        let (a, b, d) = (
            SearchQuery::new("a"),
            SearchQuery::new("b"),
            SearchQuery::new("d"),
        );
        c.insert(1, a.clone(), SearchReport::default());
        c.insert(1, b.clone(), SearchReport::default());
        assert!(c.get(1, &a).is_some());
        c.insert(1, d.clone(), SearchReport::default());
        assert!(c.get(1, &b).is_none());
        assert!(c.get(1, &a).is_some());
        assert!(c.get(1, &d).is_some());
        c.clear();
        assert!(c.get(1, &a).is_none());
    }
    #[test]
    fn isolates_registries_and_expires_entries() {
        let q = SearchQuery::new("test");
        let c = MetadataCache::new(2, Duration::from_millis(10));
        c.insert(1, q.clone(), SearchReport::default());
        assert!(c.get(2, &q).is_none());
        std::thread::sleep(Duration::from_millis(20));
        assert!(c.get(1, &q).is_none());
    }
    #[test]
    fn disabled_or_failed_results_are_not_cached() {
        let q = SearchQuery::new("x");
        let c = MetadataCache::new(1, Duration::from_secs(1));
        let mut report = SearchReport::default();
        report.failures.push(crate::ProviderFailure {
            provider: crate::ProviderId::NetEase,
            message: "offline".into(),
        });
        c.insert(1, q.clone(), report);
        assert!(c.get(1, &q).is_none());
        let c = MetadataCache::new(0, Duration::from_secs(1));
        c.insert(1, q.clone(), SearchReport::default());
        assert!(c.get(1, &q).is_none());
    }
}
