//! Bounded workspace scanning and reconciliation diffing (WP-005, WP-007,
//! WP-008, WP-009, WP-045, WP-047).
//!
//! Reconciliation walks the workspace without following symlinks or escaping
//! the canonical root, applies ignore rules (including ancestor directories),
//! captures metadata only when consented and streams SHA-256 content hashes
//! only when separately opted in. Scans are bounded by entry count, depth and
//! duration; an incomplete scan never produces deletion conclusions.

use crate::error::ObserverError;
use crate::events::EntryType;
use crate::ignore::{ExclusionDecision, IgnoreRuleSet};
use echoforge_core::normalize_identity_key;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const DEFAULT_MAX_SCAN_ENTRIES: usize = 50_000;
pub const DEFAULT_MAX_SCAN_DEPTH: usize = 64;
pub const DEFAULT_MAX_SCAN_DURATION: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_HASH_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_LISTED_EXCLUDED_ITEMS: usize = 200;
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const MAX_RELATIVE_PATH_CHARS: usize = 4096;

/// Resource bounds for one workspace scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanLimits {
    pub max_entries: usize,
    pub max_depth: usize,
    pub max_duration: Duration,
    pub max_hash_file_bytes: u64,
}

impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_SCAN_ENTRIES,
            max_depth: DEFAULT_MAX_SCAN_DEPTH,
            max_duration: DEFAULT_MAX_SCAN_DURATION,
            max_hash_file_bytes: DEFAULT_MAX_HASH_FILE_BYTES,
        }
    }
}

/// What the stored consent scope allows the scanner to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturePolicy {
    pub metadata: bool,
    pub content_hash: bool,
}

impl Default for CapturePolicy {
    fn default() -> Self {
        Self {
            metadata: true,
            content_hash: false,
        }
    }
}

/// One observed filesystem entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedEntry {
    pub relative_path: String,
    pub path_key: String,
    pub entry_type: EntryType,
    pub size_bytes: Option<u64>,
    pub modified_at_ns: Option<i64>,
    pub content_sha256: Option<String>,
    pub metadata_captured: bool,
}

/// One excluded item with the deciding rule, for dry-run previews.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExcludedItem {
    pub relative_path: String,
    pub entry_type: EntryType,
    pub excluded_by: ExclusionDecision,
}

/// One path the scan could not read or deliberately did not traverse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InaccessibleItem {
    pub relative_path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanLimit {
    MaxEntries,
    MaxDepth,
    MaxDuration,
}

impl ScanLimit {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaxEntries => "max_entries",
            Self::MaxDepth => "max_depth",
            Self::MaxDuration => "max_duration",
        }
    }
}

/// Result of one bounded scan.
#[derive(Debug, Clone)]
pub struct ScanOutcome {
    pub entries: BTreeMap<String, ObservedEntry>,
    pub excluded_count: u64,
    pub excluded_items: Vec<ExcludedItem>,
    pub excluded_items_truncated: bool,
    pub inaccessible: Vec<InaccessibleItem>,
    pub skipped_outside_root: u64,
    pub hash_skipped_large: u64,
    pub scanned_entries: u64,
    pub limit_hit: Option<ScanLimit>,
    pub complete: bool,
}

/// Compact indexed signature used for comparisons (storage rows convert to
/// this type in the app layer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedEntry {
    pub relative_path: String,
    pub entry_type: EntryType,
    pub size_bytes: Option<u64>,
    pub modified_at_ns: Option<i64>,
    pub content_sha256: Option<String>,
    pub metadata_captured: bool,
}

impl From<&ObservedEntry> for IndexedEntry {
    fn from(entry: &ObservedEntry) -> Self {
        Self {
            relative_path: entry.relative_path.clone(),
            entry_type: entry.entry_type,
            size_bytes: entry.size_bytes,
            modified_at_ns: entry.modified_at_ns,
            content_sha256: entry.content_sha256.clone(),
            metadata_captured: entry.metadata_captured,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletedEntry {
    pub path_key: String,
    pub previous: IndexedEntry,
}

/// Changes found by comparing indexed state with a scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReconcileDiff {
    pub added: Vec<ObservedEntry>,
    pub modified: Vec<ObservedEntry>,
    pub deleted: Vec<DeletedEntry>,
    pub excluded_pruned: Vec<String>,
}

fn io_err(path: &Path, source: std::io::Error) -> ObserverError {
    ObserverError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Stream SHA-256 for a file. Returns `Ok(None)` without hashing the whole
/// file when it is larger than `max_bytes`. The file is opened read-only.
pub fn hash_file_within_limit(path: &Path, max_bytes: u64) -> std::io::Result<Option<String>> {
    let file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    let mut reader = file.take(max_bytes.saturating_add(1));
    let mut total: u64 = 0;
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > max_bytes {
            return Ok(None);
        }
        hasher.update(&buffer[..read]);
    }
    let hex = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(Some(hex))
}

fn path_key(relative: &str) -> String {
    normalize_identity_key(relative, cfg!(windows))
}

/// Scan a workspace root with bounded resources. The workspace is only read;
/// nothing is created, modified or deleted.
pub fn scan_workspace(
    root: &Path,
    rules: &IgnoreRuleSet,
    capture: CapturePolicy,
    limits: &ScanLimits,
    collect_excluded: bool,
) -> Result<ScanOutcome, ObserverError> {
    let root_canonical = fs::canonicalize(root).map_err(|err| io_err(root, err))?;
    let started = Instant::now();
    let mut out = ScanOutcome {
        entries: BTreeMap::new(),
        excluded_count: 0,
        excluded_items: Vec::new(),
        excluded_items_truncated: false,
        inaccessible: Vec::new(),
        skipped_outside_root: 0,
        hash_skipped_large: 0,
        scanned_entries: 0,
        limit_hit: None,
        complete: false,
    };
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    let mut stop = false;

    while let Some((dir_abs, dir_rel, dir_depth)) = stack.pop() {
        if stop {
            break;
        }
        let read_dir = match fs::read_dir(&dir_abs) {
            Ok(read_dir) => read_dir,
            Err(err) => {
                out.inaccessible.push(InaccessibleItem {
                    relative_path: if dir_rel.is_empty() {
                        ".".to_string()
                    } else {
                        dir_rel
                    },
                    reason: format!("cannot read directory: {err}"),
                });
                continue;
            }
        };
        for entry_result in read_dir {
            if stop {
                break;
            }
            if out.scanned_entries.is_multiple_of(256) && started.elapsed() > limits.max_duration {
                out.limit_hit = Some(ScanLimit::MaxDuration);
                stop = true;
                break;
            }
            let entry = match entry_result {
                Ok(entry) => entry,
                Err(err) => {
                    out.inaccessible.push(InaccessibleItem {
                        relative_path: if dir_rel.is_empty() {
                            ".".to_string()
                        } else {
                            dir_rel.clone()
                        },
                        reason: format!("directory entry error: {err}"),
                    });
                    continue;
                }
            };
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                out.inaccessible.push(InaccessibleItem {
                    relative_path: format!(
                        "<non-UTF-8 name in {}>",
                        if dir_rel.is_empty() { "." } else { &dir_rel }
                    ),
                    reason: "file name is not valid UTF-8".to_string(),
                });
                continue;
            };
            let relative = if dir_rel.is_empty() {
                name.to_string()
            } else {
                format!("{dir_rel}/{name}")
            };
            if relative.chars().count() > MAX_RELATIVE_PATH_CHARS {
                out.inaccessible.push(InaccessibleItem {
                    relative_path: "<path too long>".to_string(),
                    reason: format!(
                        "relative path is longer than {MAX_RELATIVE_PATH_CHARS} characters"
                    ),
                });
                continue;
            }
            let absolute = entry.path();
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(err) => {
                    out.inaccessible.push(InaccessibleItem {
                        relative_path: relative,
                        reason: format!("cannot read entry type: {err}"),
                    });
                    continue;
                }
            };
            let is_symlink = file_type.is_symlink();
            let is_dir = file_type.is_dir();
            let coarse_type = if is_dir {
                EntryType::Dir
            } else if is_symlink {
                EntryType::Symlink
            } else if file_type.is_file() {
                EntryType::File
            } else {
                EntryType::Other
            };
            if let Some(decision) = rules.decide(&relative, is_dir) {
                out.excluded_count += 1;
                if collect_excluded && out.excluded_items.len() < MAX_LISTED_EXCLUDED_ITEMS {
                    out.excluded_items.push(ExcludedItem {
                        relative_path: relative,
                        entry_type: coarse_type,
                        excluded_by: decision,
                    });
                }
                continue;
            }
            let child_depth = dir_depth + 1;
            if child_depth > limits.max_depth {
                out.limit_hit = Some(ScanLimit::MaxDepth);
                stop = true;
                break;
            }
            if out.scanned_entries as usize >= limits.max_entries {
                out.limit_hit = Some(ScanLimit::MaxEntries);
                stop = true;
                break;
            }
            if is_dir {
                let canonical = match fs::canonicalize(&absolute) {
                    Ok(canonical) => canonical,
                    Err(err) => {
                        out.inaccessible.push(InaccessibleItem {
                            relative_path: relative,
                            reason: format!("cannot resolve directory: {err}"),
                        });
                        continue;
                    }
                };
                if !canonical.starts_with(&root_canonical) {
                    out.skipped_outside_root += 1;
                    out.inaccessible.push(InaccessibleItem {
                        relative_path: relative,
                        reason: "resolves outside the workspace root; not traversed".to_string(),
                    });
                    continue;
                }
                let key = path_key(&relative);
                out.entries.insert(
                    key.clone(),
                    ObservedEntry {
                        relative_path: relative.clone(),
                        path_key: key,
                        entry_type: EntryType::Dir,
                        size_bytes: None,
                        modified_at_ns: None,
                        content_sha256: None,
                        metadata_captured: false,
                    },
                );
                out.scanned_entries += 1;
                stack.push((absolute, relative, child_depth));
                continue;
            }

            let entry_type = if is_symlink {
                EntryType::Symlink
            } else if file_type.is_file() {
                EntryType::File
            } else {
                EntryType::Other
            };
            let mut size_bytes = None;
            let mut modified_at_ns = None;
            let mut content_sha256 = None;
            let mut metadata_captured = false;
            if entry_type == EntryType::File {
                if capture.metadata {
                    match fs::symlink_metadata(&absolute) {
                        Ok(metadata) => {
                            size_bytes = Some(metadata.len());
                            modified_at_ns = metadata
                                .modified()
                                .ok()
                                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                                .and_then(|duration| i64::try_from(duration.as_nanos()).ok());
                            metadata_captured = true;
                        }
                        Err(err) => {
                            out.inaccessible.push(InaccessibleItem {
                                relative_path: relative,
                                reason: format!("metadata unavailable: {err}"),
                            });
                            continue;
                        }
                    }
                }
                if capture.content_hash {
                    match hash_file_within_limit(&absolute, limits.max_hash_file_bytes) {
                        Ok(Some(hash)) => content_sha256 = Some(hash),
                        Ok(None) => out.hash_skipped_large += 1,
                        Err(err) => out.inaccessible.push(InaccessibleItem {
                            relative_path: relative.clone(),
                            reason: format!("content hash unavailable: {err}"),
                        }),
                    }
                }
            }
            let key = path_key(&relative);
            if out.entries.contains_key(&key) {
                out.inaccessible.push(InaccessibleItem {
                    relative_path: relative,
                    reason: "duplicate path identity key".to_string(),
                });
                continue;
            }
            out.entries.insert(
                key.clone(),
                ObservedEntry {
                    relative_path: relative,
                    path_key: key,
                    entry_type,
                    size_bytes,
                    modified_at_ns,
                    content_sha256,
                    metadata_captured,
                },
            );
            out.scanned_entries += 1;
        }
    }

    out.excluded_items
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    out.inaccessible
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    out.excluded_items_truncated = out.excluded_count > out.excluded_items.len() as u64;
    out.complete =
        out.limit_hit.is_none() && out.inaccessible.is_empty() && out.skipped_outside_root == 0;
    Ok(out)
}

/// True when two indexed signatures differ in type, metadata or hash.
pub fn signatures_differ(indexed: &IndexedEntry, observed: &IndexedEntry) -> bool {
    indexed.entry_type != observed.entry_type
        || indexed.size_bytes != observed.size_bytes
        || indexed.modified_at_ns != observed.modified_at_ns
        || indexed.content_sha256 != observed.content_sha256
        || indexed.metadata_captured != observed.metadata_captured
}

/// Compare indexed state with a scan. Deletions are only reported when the
/// scan is complete. Indexed paths that are now excluded are pruned without a
/// deletion event, because the file was not observed to be deleted.
pub fn diff_index(
    indexed: &BTreeMap<String, IndexedEntry>,
    scan: &ScanOutcome,
    rules: &IgnoreRuleSet,
) -> ReconcileDiff {
    let mut diff = ReconcileDiff::default();
    for (key, observed) in &scan.entries {
        match indexed.get(key) {
            None => diff.added.push(observed.clone()),
            Some(previous) => {
                let observed_signature = IndexedEntry::from(observed);
                if signatures_differ(previous, &observed_signature) {
                    diff.modified.push(observed.clone());
                }
            }
        }
    }
    for (key, previous) in indexed {
        if scan.entries.contains_key(key) {
            continue;
        }
        if rules.decide_unknown(&previous.relative_path).is_some() {
            diff.excluded_pruned.push(key.clone());
        } else if scan.complete {
            diff.deleted.push(DeletedEntry {
                path_key: key.clone(),
                previous: previous.clone(),
            });
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ScanLimits {
        ScanLimits::default()
    }

    fn index_map(entries: &BTreeMap<String, ObservedEntry>) -> BTreeMap<String, IndexedEntry> {
        entries
            .iter()
            .map(|(key, entry)| (key.clone(), IndexedEntry::from(entry)))
            .collect()
    }

    fn base_rules(extra: &[&str], ignore_file: Option<&str>) -> IgnoreRuleSet {
        let patterns: Vec<String> = extra.iter().map(|item| item.to_string()).collect();
        IgnoreRuleSet::build(true, &patterns, ignore_file, None)
    }

    #[test]
    fn scan_respects_ignore_rules_and_captures_metadata_by_consent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("notes.tmp"), "temp").unwrap();
        fs::write(root.join("debug.log"), "log").unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "x").unwrap();
        fs::write(root.join(".echoforgeignore"), "*.log\n").unwrap();

        let rules = base_rules(&["*.tmp"], Some("*.log\n"));
        let scan = scan_workspace(
            root,
            &rules,
            CapturePolicy {
                metadata: true,
                content_hash: false,
            },
            &limits(),
            true,
        )
        .unwrap();
        assert!(scan.complete);
        let paths: Vec<&str> = scan
            .entries
            .values()
            .map(|entry| entry.relative_path.as_str())
            .collect();
        assert!(paths.contains(&"src/main.rs"));
        assert!(!paths
            .iter()
            .any(|path| path.ends_with(".tmp") || path.ends_with(".log")));
        assert!(!paths.iter().any(|path| path.contains("node_modules")));
        assert!(!paths.contains(&".echoforgeignore"));
        assert_eq!(
            scan.excluded_count, 4,
            "tmp, log, node_modules and .echoforgeignore"
        );
        let tmp = scan
            .excluded_items
            .iter()
            .find(|item| item.relative_path == "notes.tmp")
            .unwrap();
        assert_eq!(tmp.excluded_by.pattern, "*.tmp");
        assert_eq!(tmp.excluded_by.source, crate::ignore::RuleSource::Workspace);
        let nm = scan
            .excluded_items
            .iter()
            .find(|item| item.relative_path == "node_modules")
            .unwrap();
        assert_eq!(nm.excluded_by.source, crate::ignore::RuleSource::Builtin);
        let file = scan
            .entries
            .values()
            .find(|entry| entry.relative_path.ends_with("main.rs"))
            .unwrap();
        assert_eq!(file.entry_type, EntryType::File);
        assert_eq!(file.size_bytes, Some(13));
        assert!(file.modified_at_ns.is_some());
        assert!(file.metadata_captured);
        assert!(file.content_sha256.is_none());

        // Metadata consent off: no size or modification time stored.
        let scan_no_meta = scan_workspace(
            root,
            &rules,
            CapturePolicy {
                metadata: false,
                content_hash: false,
            },
            &limits(),
            false,
        )
        .unwrap();
        let entry = scan_no_meta
            .entries
            .values()
            .find(|entry| entry.relative_path.ends_with("main.rs"))
            .unwrap();
        assert_eq!(entry.size_bytes, None);
        assert_eq!(entry.modified_at_ns, None);
        assert!(!entry.metadata_captured);

        // Content hashing is a separate opt-in; its result is a streaming SHA-256.
        let scan_hash = scan_workspace(
            root,
            &rules,
            CapturePolicy {
                metadata: true,
                content_hash: true,
            },
            &limits(),
            false,
        )
        .unwrap();
        let entry = scan_hash
            .entries
            .values()
            .find(|entry| entry.relative_path.ends_with("main.rs"))
            .unwrap();
        let expected = hash_file_within_limit(&root.join("src/main.rs"), u64::MAX)
            .unwrap()
            .unwrap();
        assert_eq!(entry.content_sha256.as_deref(), Some(expected.as_str()));

        // The scan never changed the workspace.
        assert_eq!(
            fs::read_to_string(root.join("src/main.rs")).unwrap(),
            "fn main() {}\n"
        );
    }

    #[test]
    fn diff_finds_added_modified_deleted_and_pruned_but_no_deletion_when_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/keep.txt"), "one").unwrap();
        fs::write(root.join("src/remove.txt"), "two").unwrap();
        fs::write(root.join("src/change.txt"), "aaa").unwrap();

        let rules = base_rules(&[], None);
        let baseline =
            scan_workspace(root, &rules, CapturePolicy::default(), &limits(), false).unwrap();
        let indexed = index_map(&baseline.entries);

        fs::remove_file(root.join("src/remove.txt")).unwrap();
        fs::write(root.join("src/change.txt"), "aaab").unwrap();
        fs::write(root.join("src/added.txt"), "new").unwrap();
        let next =
            scan_workspace(root, &rules, CapturePolicy::default(), &limits(), false).unwrap();
        let diff = diff_index(&indexed, &next, &rules);
        assert_eq!(
            diff.added
                .iter()
                .map(|entry| entry.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["src/added.txt"]
        );
        assert_eq!(
            diff.modified
                .iter()
                .map(|entry| entry.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["src/change.txt"]
        );
        assert_eq!(
            diff.deleted
                .iter()
                .map(|entry| entry.previous.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["src/remove.txt"]
        );

        // An incomplete scan never reports deletions.
        let mut truncated = next.clone();
        truncated.complete = false;
        truncated.limit_hit = Some(ScanLimit::MaxEntries);
        let diff_incomplete = diff_index(&indexed, &truncated, &rules);
        assert!(diff_incomplete.deleted.is_empty());

        // Now-excluded indexed paths are pruned without a deletion event.
        let rules_with_exclude = base_rules(&["*.txt"], None);
        let scan_empty = scan_workspace(
            root,
            &rules_with_exclude,
            CapturePolicy::default(),
            &limits(),
            false,
        )
        .unwrap();
        let diff_excluded = diff_index(&indexed, &scan_empty, &rules_with_exclude);
        assert!(diff_excluded.deleted.is_empty());
        assert_eq!(diff_excluded.excluded_pruned.len(), 3);
        assert!(diff_excluded
            .excluded_pruned
            .iter()
            .all(|key| key.ends_with(".txt")));
    }

    #[test]
    fn scan_limits_mark_incomplete_and_stop() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("sub")).unwrap();
        for name in ["a.txt", "b.txt", "sub/c.txt"] {
            fs::write(root.join(name), "x").unwrap();
        }
        let rules = base_rules(&[], None);
        let mut low_entries = limits();
        low_entries.max_entries = 1;
        let scan =
            scan_workspace(root, &rules, CapturePolicy::default(), &low_entries, false).unwrap();
        assert!(!scan.complete);
        assert_eq!(scan.limit_hit, Some(ScanLimit::MaxEntries));
        assert!(scan.entries.len() <= 1);

        let mut shallow = limits();
        shallow.max_depth = 1;
        let scan = scan_workspace(root, &rules, CapturePolicy::default(), &shallow, false).unwrap();
        assert!(!scan.complete);
        assert_eq!(scan.limit_hit, Some(ScanLimit::MaxDepth));
        assert!(!scan.entries.keys().any(|key| key.ends_with("c.txt")));
    }

    #[test]
    fn metadata_comparison_detects_size_change_and_hash_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("file.txt"), "abc").unwrap();
        let rules = base_rules(&[], None);
        let baseline =
            scan_workspace(root, &rules, CapturePolicy::default(), &limits(), false).unwrap();
        let indexed = index_map(&baseline.entries);
        let unchanged =
            scan_workspace(root, &rules, CapturePolicy::default(), &limits(), false).unwrap();
        assert!(diff_index(&indexed, &unchanged, &rules).added.is_empty());

        fs::write(root.join("file.txt"), "abcd").unwrap();
        let changed =
            scan_workspace(root, &rules, CapturePolicy::default(), &limits(), false).unwrap();
        assert_eq!(diff_index(&indexed, &changed, &rules).modified.len(), 1);

        // Without metadata consent, a same-path file with no hash cannot be
        // claimed changed: the scanner reports unknown, not a change.
        let no_meta = scan_workspace(
            root,
            &rules,
            CapturePolicy {
                metadata: false,
                content_hash: false,
            },
            &limits(),
            false,
        )
        .unwrap();
        let no_meta_index = index_map(&no_meta.entries);
        fs::write(root.join("file.txt"), "abcdef").unwrap();
        let no_meta_again = scan_workspace(
            root,
            &rules,
            CapturePolicy {
                metadata: false,
                content_hash: false,
            },
            &limits(),
            false,
        )
        .unwrap();
        assert!(diff_index(&no_meta_index, &no_meta_again, &rules)
            .modified
            .is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn scan_does_not_follow_symlinks() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "outside").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("inside.txt"), "inside").unwrap();
        symlink(outside.path().join("secret.txt"), root.join("link.txt")).unwrap();
        symlink(outside.path(), root.join("linkdir")).unwrap();
        let scan = scan_workspace(
            root,
            &base_rules(&[], None),
            CapturePolicy::default(),
            &limits(),
            false,
        )
        .unwrap();
        let paths: Vec<&str> = scan
            .entries
            .values()
            .map(|entry| entry.relative_path.as_str())
            .collect();
        assert!(paths.contains(&"inside.txt"));
        assert!(paths.contains(&"link.txt"));
        assert!(paths.contains(&"linkdir"));
        assert!(!paths.iter().any(|path| path.contains("secret")));
        assert!(!paths.iter().any(|path| path.starts_with("linkdir/")));
        assert!(
            scan.entries
                .values()
                .find(|entry| entry.relative_path == "link.txt")
                .unwrap()
                .entry_type
                == EntryType::Symlink
        );
    }
}
