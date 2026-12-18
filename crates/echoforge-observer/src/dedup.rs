//! Bounded, explainable event deduplication (WP-015).
//!
//! Only repeated notifications with the same path, the same event kind and
//! the same metadata signature inside a short window are suppressed. Distinct
//! kinds, distinct paths, or a changed metadata signature are never collapsed,
//! even when they arrive at the same instant.

use crate::events::{EntryType, EventKind};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const DEFAULT_DEDUP_WINDOW_MS: u64 = 250;
pub const MAX_DEDUP_ENTRIES: usize = 1024;

/// Explainable identity of a notification for deduplication.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DedupKey {
    pub path_key: String,
    pub previous_path_key: Option<String>,
    pub kind: EventKind,
    pub entry_type: Option<EntryType>,
    pub size_bytes: Option<u64>,
    pub modified_at_ns: Option<i64>,
    pub content_sha256: Option<String>,
}

impl DedupKey {
    pub fn new(
        path_key: impl Into<String>,
        kind: EventKind,
        entry_type: Option<EntryType>,
        size_bytes: Option<u64>,
        modified_at_ns: Option<i64>,
        content_sha256: Option<String>,
    ) -> Self {
        Self {
            path_key: path_key.into(),
            previous_path_key: None,
            kind,
            entry_type,
            size_bytes,
            modified_at_ns,
            content_sha256,
        }
    }

    pub fn with_previous(mut self, previous_path_key: Option<String>) -> Self {
        self.previous_path_key = previous_path_key;
        self
    }
}

/// Bounded deduplicator. `is_duplicate(key, now)` returns `true` when the
/// same key was accepted inside the window.
#[derive(Debug, Clone)]
pub struct Deduper {
    window: Duration,
    max_entries: usize,
    entries: VecDeque<(Instant, DedupKey)>,
}

impl Default for Deduper {
    fn default() -> Self {
        Self::new(
            Duration::from_millis(DEFAULT_DEDUP_WINDOW_MS),
            MAX_DEDUP_ENTRIES,
        )
    }
}

impl Deduper {
    pub fn new(window: Duration, max_entries: usize) -> Self {
        Self {
            window,
            max_entries: max_entries.max(1),
            entries: VecDeque::new(),
        }
    }

    pub fn window(&self) -> Duration {
        self.window
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn is_duplicate(&mut self, key: &DedupKey, now: Instant) -> bool {
        while let Some((seen_at, _)) = self.entries.front() {
            if now.saturating_duration_since(*seen_at) > self.window {
                self.entries.pop_front();
            } else {
                break;
            }
        }
        if self.entries.iter().any(|(seen_at, existing)| {
            existing == key && now.saturating_duration_since(*seen_at) <= self.window
        }) {
            return true;
        }
        if self.entries.len() >= self.max_entries {
            self.entries.pop_front();
        }
        self.entries.push_back((now, key.clone()));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(path: &str, kind: EventKind, size: Option<u64>) -> DedupKey {
        DedupKey::new(path, kind, Some(EntryType::File), size, Some(10), None)
    }

    #[test]
    fn suppresses_identical_notifications_inside_window_only() {
        let mut dedup = Deduper::new(Duration::from_millis(250), 8);
        let base = Instant::now();
        let event = key("src/a.txt", EventKind::Modified, Some(3));
        assert!(!dedup.is_duplicate(&event, base));
        assert!(dedup.is_duplicate(&event, base + Duration::from_millis(100)));
        assert!(!dedup.is_duplicate(&event, base + Duration::from_millis(300)));
    }

    #[test]
    fn distinct_kinds_paths_and_metadata_are_kept() {
        let mut dedup = Deduper::new(Duration::from_millis(250), 16);
        let base = Instant::now();
        assert!(!dedup.is_duplicate(&key("a", EventKind::Created, Some(1)), base));
        assert!(!dedup.is_duplicate(&key("a", EventKind::Modified, Some(1)), base));
        assert!(!dedup.is_duplicate(&key("b", EventKind::Created, Some(1)), base));
        assert!(!dedup.is_duplicate(&key("a", EventKind::Created, Some(2)), base));
        assert!(!dedup.is_duplicate(&key("a", EventKind::Created, None), base));
    }

    #[test]
    fn rename_key_includes_previous_path() {
        let mut dedup = Deduper::new(Duration::from_millis(250), 8);
        let base = Instant::now();
        let first = key("new.txt", EventKind::Renamed, None).with_previous(Some("old.txt".into()));
        let second =
            key("new.txt", EventKind::Renamed, None).with_previous(Some("other.txt".into()));
        assert!(!dedup.is_duplicate(&first, base));
        assert!(!dedup.is_duplicate(&second, base));
        assert!(dedup.is_duplicate(&first, base));
    }

    #[test]
    fn capacity_is_bounded() {
        let mut dedup = Deduper::new(Duration::from_secs(60), 2);
        let base = Instant::now();
        assert!(!dedup.is_duplicate(&key("a", EventKind::Created, None), base));
        assert!(!dedup.is_duplicate(&key("b", EventKind::Created, None), base));
        assert_eq!(dedup.len(), 2);
        assert!(!dedup.is_duplicate(&key("c", EventKind::Created, None), base));
        assert_eq!(dedup.len(), 2);
        // The oldest entry was evicted, so it is accepted again.
        assert!(!dedup.is_duplicate(&key("a", EventKind::Created, None), base));
        assert_eq!(dedup.len(), 2);
    }
}
