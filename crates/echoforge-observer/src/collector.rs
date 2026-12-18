//! Platform-neutral collector interface (WP-004).
//!
//! Operating-system notifications are hints: they may be duplicated,
//! reordered, coalesced or dropped. The `notify` watcher sits behind
//! [`EventCollector`]; its callback only pushes into a bounded queue and never
//! blocks. Queue overflow is counted and handled by reconciliation in the app
//! layer.

use crate::error::ObserverError;
use echoforge_core::Timestamp;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::{error::TrySendError, Receiver};

/// Raw event vocabulary before path and consent filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawEventKind {
    Created,
    Modified,
    Removed,
    Renamed,
    Other,
}

/// One raw notification batch item from a collector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFsEvent {
    pub kind: RawEventKind,
    pub paths: Vec<PathBuf>,
    pub observed_at: Timestamp,
}

/// Platform-neutral source of filesystem hints.
pub trait EventCollector: Send {
    /// Start delivering hints for `root`. `capacity` bounds the pending queue.
    fn watch(&mut self, root: &Path, capacity: usize) -> Result<(), ObserverError>;
    /// Drain at most `max_events` pending hints without blocking.
    fn poll(&mut self, max_events: usize) -> Vec<RawFsEvent>;
    /// Number of hints lost because the bounded queue was full or the watcher
    /// reported an error. These trigger reconciliation and a recorded gap.
    fn dropped_count(&self) -> u64;
}

/// `notify`-backed collector with a bounded, non-blocking queue.
pub struct NotifyCollector {
    watcher: Option<notify::RecommendedWatcher>,
    receiver: Option<Receiver<RawFsEvent>>,
    dropped: Arc<AtomicU64>,
}

impl NotifyCollector {
    pub fn new() -> Self {
        Self {
            watcher: None,
            receiver: None,
            dropped: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl Default for NotifyCollector {
    fn default() -> Self {
        Self::new()
    }
}

fn raw_from_notify(event: notify::Event) -> Option<RawFsEvent> {
    use notify::event::ModifyKind;
    use notify::EventKind;
    let kind = match event.kind {
        EventKind::Create(_) => RawEventKind::Created,
        EventKind::Modify(ModifyKind::Name(_)) => RawEventKind::Renamed,
        EventKind::Modify(_) => RawEventKind::Modified,
        EventKind::Remove(_) => RawEventKind::Removed,
        EventKind::Access(_) => return None,
        EventKind::Other | EventKind::Any => RawEventKind::Other,
    };
    if event.paths.is_empty() {
        return None;
    }
    let mut paths = event.paths;
    if paths.len() > 8 {
        paths.truncate(8);
    }
    Some(RawFsEvent {
        kind,
        paths,
        observed_at: Timestamp::now(),
    })
}

impl EventCollector for NotifyCollector {
    fn watch(&mut self, root: &Path, capacity: usize) -> Result<(), ObserverError> {
        use notify::{RecursiveMode, Watcher};
        let (tx, rx) = tokio::sync::mpsc::channel::<RawFsEvent>(capacity.max(1));
        let dropped = Arc::clone(&self.dropped);
        let dropped_cb = Arc::clone(&dropped);
        let mut watcher = notify::recommended_watcher(
            move |result: notify::Result<notify::Event>| match result {
                Ok(event) => {
                    if let Some(raw) = raw_from_notify(event) {
                        if let Err(TrySendError::Full(_)) = tx.try_send(raw) {
                            dropped_cb.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                Err(_) => {
                    dropped_cb.fetch_add(1, Ordering::Relaxed);
                }
            },
        )
        .map_err(|source| ObserverError::Watch {
            path: root.to_path_buf(),
            source,
        })?;
        watcher
            .watch(root, RecursiveMode::Recursive)
            .map_err(|source| ObserverError::Watch {
                path: root.to_path_buf(),
                source,
            })?;
        self.watcher = Some(watcher);
        self.receiver = Some(rx);
        Ok(())
    }

    fn poll(&mut self, max_events: usize) -> Vec<RawFsEvent> {
        let mut events = Vec::new();
        if let Some(receiver) = &mut self.receiver {
            let limit = max_events.max(1);
            while events.len() < limit {
                match receiver.try_recv() {
                    Ok(event) => events.push(event),
                    Err(_) => break,
                }
            }
        }
        events
    }

    fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// Deterministic collector for tests. It applies the same bounded-queue and
/// dropped-count semantics without depending on OS timing.
pub struct MemoryCollector {
    queue: Arc<Mutex<VecDeque<RawFsEvent>>>,
    dropped: Arc<AtomicU64>,
}

#[derive(Clone)]
pub struct MemoryCollectorHandle {
    queue: Arc<Mutex<VecDeque<RawFsEvent>>>,
    dropped: Arc<AtomicU64>,
    capacity: usize,
}

impl MemoryCollectorHandle {
    /// Push one hint. Returns `false` and counts a drop when the queue is full.
    pub fn push(&self, event: RawFsEvent) -> bool {
        let Ok(mut queue) = self.queue.lock() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        };
        if queue.len() >= self.capacity {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        queue.push_back(event);
        true
    }

    pub fn pending(&self) -> usize {
        self.queue.lock().map(|queue| queue.len()).unwrap_or(0)
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl MemoryCollector {
    pub fn new(capacity: usize) -> (Self, MemoryCollectorHandle) {
        let capacity = capacity.max(1);
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let dropped = Arc::new(AtomicU64::new(0));
        let handle = MemoryCollectorHandle {
            queue: Arc::clone(&queue),
            dropped: Arc::clone(&dropped),
            capacity,
        };
        (Self { queue, dropped }, handle)
    }
}

impl EventCollector for MemoryCollector {
    fn watch(&mut self, _root: &Path, _capacity: usize) -> Result<(), ObserverError> {
        Ok(())
    }

    fn poll(&mut self, max_events: usize) -> Vec<RawFsEvent> {
        let Ok(mut queue) = self.queue.lock() else {
            return Vec::new();
        };
        let count = queue.len().min(max_events);
        queue.drain(..count).collect()
    }

    fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(kind: RawEventKind, name: &str) -> RawFsEvent {
        RawFsEvent {
            kind,
            paths: vec![PathBuf::from(name)],
            observed_at: Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
        }
    }

    #[test]
    fn memory_collector_is_bounded_and_counts_drops() {
        let (mut collector, handle) = MemoryCollector::new(2);
        collector.watch(Path::new("/synthetic"), 2).unwrap();
        assert!(handle.push(raw(RawEventKind::Created, "a")));
        assert!(handle.push(raw(RawEventKind::Modified, "a")));
        assert!(!handle.push(raw(RawEventKind::Modified, "b")));
        assert_eq!(collector.dropped_count(), 1);
        assert_eq!(handle.pending(), 2);
        let first = collector.poll(1);
        assert_eq!(first.len(), 1);
        assert_eq!(handle.pending(), 1);
        let rest = collector.poll(10);
        assert_eq!(rest.len(), 1);
        assert!(collector.poll(10).is_empty());
    }

    #[test]
    fn notify_collector_reports_events_for_a_synthetic_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let mut collector = NotifyCollector::new();
        collector.watch(&root, 64).unwrap();
        std::fs::write(root.join("hello.txt"), "synthetic").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut seen = false;
        while std::time::Instant::now() < deadline && !seen {
            for event in collector.poll(32) {
                if event.paths.iter().any(|path| path.ends_with("hello.txt")) {
                    seen = true;
                }
            }
            if !seen {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
        assert!(seen, "notify watcher did not report the synthetic file");
    }
}
