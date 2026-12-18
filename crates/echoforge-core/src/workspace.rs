//! Workspace enrollment and lifecycle invariants (WP-002, WP-003).
//!
//! A workspace is an explicitly enrolled directory and its consent scope.
//! Enrollment stores metadata about the enrollment only. Pausing keeps the
//! record and its history; resuming re-enables the workspace. Forgetting is
//! handled by the storage layer: it removes ECHOFORGE's records for the
//! workspace and never touches files inside the workspace.

use crate::error::CoreError;
use crate::ids::WorkspaceId;
use crate::path::WorkspacePath;
use crate::time::Timestamp;
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

/// Maximum accepted workspace name length, in Unicode scalar values.
pub const MAX_WORKSPACE_NAME_CHARS: usize = 64;

/// Lifecycle state of an enrolled workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceStatus {
    Active,
    Paused,
}

impl WorkspaceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            _ => None,
        }
    }
}

/// Observation categories a workspace has opted into.
///
/// Filesystem events and file metadata are enabled by explicit enrollment
/// consent. Content hashing (SHA-256 fingerprints of file content) is a
/// separate opt-in because fingerprints of small files can identify content;
/// ECHOFORGE never stores file contents itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ObservationScope {
    pub filesystem_events: bool,
    pub metadata: bool,
    pub content_hash: bool,
}

impl Default for ObservationScope {
    fn default() -> Self {
        Self {
            filesystem_events: true,
            metadata: true,
            content_hash: false,
        }
    }
}

impl ObservationScope {
    /// The default scope for an enrolled workspace, with content hashing
    /// either off (default) or explicitly opted in.
    pub fn enrolled(content_hash_opt_in: bool) -> Self {
        Self {
            content_hash: content_hash_opt_in,
            ..Self::default()
        }
    }

    /// Human-readable scope summary that names every category.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if self.filesystem_events {
            parts.push("filesystem events");
        }
        if self.metadata {
            parts.push("file metadata");
        }
        let base = if parts.is_empty() {
            "no observation categories".to_string()
        } else {
            parts.join(", ")
        };
        let hash = if self.content_hash {
            "content hashing on (opt-in SHA-256 fingerprints)"
        } else {
            "content hashing off"
        };
        format!("{base}; {hash}")
    }
}

/// A workspace enrolled for observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub path: WorkspacePath,
    pub status: WorkspaceStatus,
    pub scope: ObservationScope,
    pub consent_granted_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub paused_at: Option<Timestamp>,
}

impl Workspace {
    /// Create a new active workspace record. `name` must already be validated
    /// with [`validate_workspace_name`].
    pub fn enroll(
        id: WorkspaceId,
        name: String,
        path: WorkspacePath,
        scope: ObservationScope,
        now: Timestamp,
    ) -> Self {
        Self {
            id,
            name,
            path,
            status: WorkspaceStatus::Active,
            scope,
            consent_granted_at: now,
            created_at: now,
            updated_at: now,
            paused_at: None,
        }
    }

    /// Pause an active workspace. Pausing an already paused workspace is an
    /// explicit error, not a silent no-op.
    pub fn pause(&mut self, now: Timestamp) -> Result<(), CoreError> {
        if self.status != WorkspaceStatus::Active {
            return Err(CoreError::InvalidWorkspaceTransition {
                from: self.status.as_str(),
                action: "pause",
            });
        }
        self.status = WorkspaceStatus::Paused;
        self.paused_at = Some(now);
        self.updated_at = now;
        Ok(())
    }

    /// Resume a paused workspace. Resuming an active workspace is an error.
    pub fn resume(&mut self, now: Timestamp) -> Result<(), CoreError> {
        if self.status != WorkspaceStatus::Paused {
            return Err(CoreError::InvalidWorkspaceTransition {
                from: self.status.as_str(),
                action: "resume",
            });
        }
        self.status = WorkspaceStatus::Active;
        self.paused_at = None;
        self.updated_at = now;
        Ok(())
    }
}

/// Validate and normalise a workspace display name.
///
/// Names are trimmed, must contain 1 to 64 non-control Unicode scalar values.
/// Names are unique per store under [`normalize_name_key`].
pub fn validate_workspace_name(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidWorkspaceName {
            reason: "the name must not be empty".to_string(),
        });
    }
    let length = trimmed.chars().count();
    if length > MAX_WORKSPACE_NAME_CHARS {
        return Err(CoreError::InvalidWorkspaceName {
            reason: format!(
                "the name is {length} characters long; the limit is {MAX_WORKSPACE_NAME_CHARS}"
            ),
        });
    }
    if trimmed.chars().any(char::is_control) {
        return Err(CoreError::InvalidWorkspaceName {
            reason: "the name must not contain control characters".to_string(),
        });
    }
    Ok(trimmed.to_string())
}

/// Comparison key for workspace names: trimmed, Unicode NFC, lower-cased.
pub fn normalize_name_key(name: &str) -> String {
    name.trim().nfc().collect::<String>().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn workspace() -> Workspace {
        let now = Timestamp::parse("2026-12-18T00:00:00Z").unwrap();
        let path = WorkspacePath::from_stored(
            std::path::PathBuf::from("/synthetic/project"),
            std::path::PathBuf::from("/synthetic/project"),
            "synthetic/project".to_string(),
        );
        Workspace::enroll(
            WorkspaceId::generate(),
            "Synthetic Project".to_string(),
            path,
            ObservationScope::default(),
            now,
        )
    }

    #[test]
    fn default_scope_observes_events_and_metadata_only() {
        let scope = ObservationScope::default();
        assert!(scope.filesystem_events);
        assert!(scope.metadata);
        assert!(!scope.content_hash);
        assert!(scope.summary().contains("content hashing off"));
        assert!(ObservationScope::enrolled(true).content_hash);
    }

    #[test]
    fn pause_and_resume_follow_the_state_machine() {
        let start = Timestamp::parse("2026-12-18T00:00:00Z").unwrap();
        let later = Timestamp::parse("2026-12-18T01:00:00Z").unwrap();
        let mut ws = workspace();
        assert_eq!(ws.status, WorkspaceStatus::Active);
        assert!(ws.paused_at.is_none());

        ws.pause(later).unwrap();
        assert_eq!(ws.status, WorkspaceStatus::Paused);
        assert_eq!(ws.paused_at, Some(later));
        assert_eq!(ws.updated_at, later);
        assert_eq!(ws.created_at, start);

        let err = ws.pause(later).unwrap_err();
        assert!(matches!(err, CoreError::InvalidWorkspaceTransition { .. }));
        assert_eq!(
            err.to_string(),
            "cannot pause a workspace that is already paused"
        );

        ws.resume(later).unwrap();
        assert_eq!(ws.status, WorkspaceStatus::Active);
        assert!(ws.paused_at.is_none());

        let err = ws.resume(later).unwrap_err();
        assert_eq!(
            err.to_string(),
            "cannot resume a workspace that is already active"
        );
    }

    #[test]
    fn name_validation_trims_and_rejects_bad_names() {
        assert_eq!(validate_workspace_name("  Demo App  ").unwrap(), "Demo App");
        assert!(validate_workspace_name("").is_err());
        assert!(validate_workspace_name("   ").is_err());
        assert!(validate_workspace_name("bad\nname").is_err());
        assert!(validate_workspace_name("bad\u{7f}name").is_err());
        let long = "a".repeat(MAX_WORKSPACE_NAME_CHARS + 1);
        assert!(validate_workspace_name(&long).is_err());
        let max = "é".repeat(MAX_WORKSPACE_NAME_CHARS);
        assert_eq!(validate_workspace_name(&max).unwrap().chars().count(), 64);
    }

    #[test]
    fn name_key_is_case_and_unicode_normalised() {
        assert_eq!(normalize_name_key("  Caf\u{e9} App "), "caf\u{e9} app");
        assert_eq!(
            normalize_name_key("Cafe\u{301} App"),
            normalize_name_key("CAF\u{c9} APP")
        );
    }

    proptest! {
        #[test]
        fn validation_accepts_iff_trimmed_is_one_to_64_non_control_chars(raw in ".*") {
            let trimmed = raw.trim();
            let expected_ok = !trimmed.is_empty()
                && trimmed.chars().count() <= MAX_WORKSPACE_NAME_CHARS
                && !trimmed.chars().any(char::is_control);
            prop_assert_eq!(validate_workspace_name(&raw).is_ok(), expected_ok);
        }

        #[test]
        fn name_key_is_idempotent(raw in ".*") {
            let once = normalize_name_key(&raw);
            prop_assert_eq!(normalize_name_key(&once), once);
        }
    }
}
