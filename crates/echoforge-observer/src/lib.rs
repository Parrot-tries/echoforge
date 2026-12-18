//! ECHOFORGE observer subsystem (M2: WP-004, WP-005, WP-009, WP-014–WP-016,
//! WP-045, WP-047, WP-048, WP-055, WP-093–WP-095).
//!
//! This crate is platform-neutral. Operating-system notifications come
//! through the [`collector::EventCollector`] trait; [`collector::NotifyCollector`]
//! is the `notify`-backed implementation and [`collector::MemoryCollector`] is
//! a deterministic test collector. The crate performs no database writes and
//! never modifies files inside an enrolled workspace.

pub mod collector;
pub mod dedup;
pub mod error;
pub mod events;
pub mod ignore;
pub mod lock;
pub mod platform;
pub mod reconcile;

pub use collector::{
    EventCollector, MemoryCollector, MemoryCollectorHandle, NotifyCollector, RawEventKind,
    RawFsEvent,
};
pub use dedup::{DedupKey, Deduper, DEFAULT_DEDUP_WINDOW_MS, MAX_DEDUP_ENTRIES};
pub use error::ObserverError;
pub use events::{EntryType, EventKind, NormalizedEvent};
pub use ignore::{
    builtin_directory_names, validate_pattern, ExclusionDecision, IgnoreFileContent, IgnoreRuleSet,
    RuleSource, IGNORE_FILE_NAME, MAX_IGNORE_FILE_BYTES, MAX_IGNORE_FILE_RULES, MAX_PATTERN_CHARS,
};
pub use lock::{
    acquire_lock, lock_path, read_lock, read_stop_request, release_lock, remove_stop_request,
    stop_path, write_stop_request, ObserverLock, StopRequest, LOCK_FILE_NAME, STOP_FILE_NAME,
};
pub use reconcile::{
    diff_index, hash_file_within_limit, scan_workspace, signatures_differ, CapturePolicy,
    DeletedEntry, ExcludedItem, InaccessibleItem, IndexedEntry, ObservedEntry, ReconcileDiff,
    ScanLimit, ScanLimits, ScanOutcome, DEFAULT_MAX_HASH_FILE_BYTES, DEFAULT_MAX_SCAN_DEPTH,
    DEFAULT_MAX_SCAN_DURATION, DEFAULT_MAX_SCAN_ENTRIES, MAX_LISTED_EXCLUDED_ITEMS,
};
