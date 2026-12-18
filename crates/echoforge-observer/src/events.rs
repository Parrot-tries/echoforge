//! Normalised event vocabulary (WP-014, WP-016).

use echoforge_core::Timestamp;
use serde::{Deserialize, Serialize};

/// Canonical change vocabulary. Platform-specific events are mapped to these
/// values before persistence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    Created,
    Modified,
    Deleted,
    Renamed,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Modified => "modified",
            Self::Deleted => "deleted",
            Self::Renamed => "renamed",
        }
    }
}

/// Coarse entry type stored with indexed state and events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryType {
    File,
    Dir,
    Symlink,
    Other,
}

impl EntryType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Dir => "dir",
            Self::Symlink => "symlink",
            Self::Other => "other",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "file" => Some(Self::File),
            "dir" => Some(Self::Dir),
            "symlink" => Some(Self::Symlink),
            "other" => Some(Self::Other),
            _ => None,
        }
    }

    pub fn is_dir(self) -> bool {
        self == Self::Dir
    }
}

/// One normalised change ready for persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedEvent {
    pub kind: EventKind,
    pub relative_path: String,
    pub path_key: String,
    pub previous_relative_path: Option<String>,
    pub previous_path_key: Option<String>,
    pub occurred_at: Timestamp,
    pub entry_type: Option<EntryType>,
    pub size_bytes: Option<u64>,
    pub modified_at_ns: Option<i64>,
    pub content_sha256: Option<String>,
    pub metadata_captured: bool,
}
