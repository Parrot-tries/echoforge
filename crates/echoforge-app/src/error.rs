//! Application errors, exit codes and user-facing remediation hints.
//!
//! Exit codes (also documented in docs/CLI_REFERENCE.md):
//! * 0 success
//! * 1 failure (invalid input, configuration, storage, I/O, integrity)
//! * 2 usage error (reported by the argument parser)
//! * 3 workspace reference not found or ambiguous
//! * 4 conflict or invalid state (duplicate, wrong lifecycle transition)
//! * 5 explicit consent or confirmation required
//! * 6 command not available in this build

use echoforge_core::CoreError;
use echoforge_storage::StorageError;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error(transparent)]
    Core(#[from] CoreError),

    #[error(transparent)]
    Storage(#[from] StorageError),

    #[error("configuration file {path} is invalid: {message}")]
    InvalidConfigFile { path: PathBuf, message: String },

    #[error("could not read configuration file {path}: {source}")]
    ConfigRead {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("could not write configuration file {path}: {source}")]
    ConfigWrite {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("ECHOFORGE is not initialized in {data_dir}")]
    NotInitialized { data_dir: PathBuf },

    #[error("data directory {path} is not usable: {reason}")]
    DataDirUnavailable { path: PathBuf, reason: String },

    #[error("I/O error while {context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },

    #[error("database schema is out of date or unsupported: {detail}")]
    SchemaOutOfDate { detail: String },

    #[error("verification failed: {detail}")]
    Verification { detail: String },

    #[error("backup destination already exists: {path}")]
    BackupDestinationExists { path: PathBuf },

    #[error("backup file not found: {path}")]
    BackupNotFound { path: PathBuf },

    #[error("backup verification failed: {details}")]
    BackupVerificationFailed { details: String },

    #[error("no workspace matches '{reference}'")]
    WorkspaceNotFound { reference: String },

    #[error("workspace reference '{reference}' is ambiguous; it matches: {matches}")]
    AmbiguousWorkspace { reference: String, matches: String },

    #[error("enrollment requires explicit consent")]
    ConsentRequired,

    #[error("refusing to {action} without --confirm")]
    ConfirmationRequired { action: &'static str },

    #[error("the workspace changed while the command was running; re-run the command")]
    Conflict,

    #[error("`{command}` is not available in this build (planned for {milestone})")]
    Unavailable {
        command: &'static str,
        milestone: &'static str,
    },

    #[error("internal error: {message}")]
    Internal { message: String },
}

impl AppError {
    /// Stable machine-readable error code for JSON output.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Core(err) => match err {
                CoreError::InvalidWorkspaceName { .. } => "invalid_workspace_name",
                CoreError::InvalidWorkspaceId(_) => "invalid_workspace_id",
                CoreError::ConfigParse { .. } | CoreError::InvalidConfig { .. } => {
                    "invalid_configuration"
                }
                CoreError::InvalidTimestamp(_) => "invalid_timestamp",
                CoreError::NonUtf8Path(_) => "non_utf8_path",
                CoreError::PathMissing { .. } => "path_missing",
                CoreError::PathInaccessible { .. } => "path_inaccessible",
                CoreError::PathNotDirectory { .. } => "path_not_directory",
                CoreError::UnsafeRoot { .. } => "unsafe_root",
                CoreError::InvalidWorkspaceTransition { .. } => "invalid_workspace_transition",
                CoreError::NoHomeDirectory => "no_home_directory",
            },
            Self::Storage(err) => match err {
                StorageError::Database(_) => "storage_error",
                StorageError::Migration(_) => "migration_error",
                StorageError::DatabaseMissing { .. } => "database_missing",
                StorageError::BackupTargetExists { .. } => "backup_destination_exists",
                StorageError::NonUtf8Path { .. } => "non_utf8_path",
                StorageError::SchemaUnsupported(_) => "schema_unsupported",
                StorageError::DuplicateName { .. } => "duplicate_workspace_name",
                StorageError::DuplicatePath { .. } => "duplicate_workspace_path",
                StorageError::CorruptData { .. } => "corrupt_data",
                StorageError::Internal(_) => "storage_internal",
            },
            Self::InvalidConfigFile { .. } => "invalid_config_file",
            Self::ConfigRead { .. } => "config_read_error",
            Self::ConfigWrite { .. } => "config_write_error",
            Self::NotInitialized { .. } => "not_initialized",
            Self::DataDirUnavailable { .. } => "data_dir_unavailable",
            Self::Io { .. } => "io_error",
            Self::SchemaOutOfDate { .. } => "schema_out_of_date",
            Self::Verification { .. } => "verification_failed",
            Self::BackupDestinationExists { .. } => "backup_destination_exists",
            Self::BackupNotFound { .. } => "backup_not_found",
            Self::BackupVerificationFailed { .. } => "backup_verification_failed",
            Self::WorkspaceNotFound { .. } => "workspace_not_found",
            Self::AmbiguousWorkspace { .. } => "ambiguous_workspace",
            Self::ConsentRequired => "consent_required",
            Self::ConfirmationRequired { .. } => "confirmation_required",
            Self::Conflict => "conflict",
            Self::Unavailable { .. } => "unavailable",
            Self::Internal { .. } => "internal_error",
        }
    }

    /// Process exit code for this error.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::WorkspaceNotFound { .. } | Self::AmbiguousWorkspace { .. } => 3,
            Self::ConsentRequired | Self::ConfirmationRequired { .. } => 5,
            Self::Unavailable { .. } => 6,
            Self::Conflict | Self::BackupDestinationExists { .. } => 4,
            Self::Core(CoreError::InvalidWorkspaceTransition { .. }) => 4,
            Self::Storage(
                StorageError::DuplicateName { .. }
                | StorageError::DuplicatePath { .. }
                | StorageError::BackupTargetExists { .. },
            ) => 4,
            _ => 1,
        }
    }

    /// One-line remediation hint, when a clear next step exists.
    pub fn hint(&self) -> Option<String> {
        match self {
            Self::Core(CoreError::UnsafeRoot { .. }) => Some(
                "Enroll a specific project directory on a local fixed drive. ECHOFORGE refuses filesystem roots, home directories, their parents, network shares and removable drives."
                    .to_string(),
            ),
            Self::Core(CoreError::NoHomeDirectory) => {
                Some("Pass --data-dir <DIR> or set ECHOFORGE_HOME.".to_string())
            }
            Self::Core(CoreError::PathMissing { .. }) => {
                Some("Check the path and try again.".to_string())
            }
            Self::Core(CoreError::PathInaccessible { .. }) => {
                Some("Check that the path exists and that you can read it.".to_string())
            }
            Self::Core(CoreError::PathNotDirectory { .. }) => {
                Some("Enroll a directory, not a file.".to_string())
            }
            Self::InvalidConfigFile { .. } => Some(
                "Fix the reported setting or move the file aside and run `echoforge init` to regenerate defaults. Existing database history is not touched."
                    .to_string(),
            ),
            Self::NotInitialized { .. } => Some(
                "Run `echoforge init` first. Use --data-dir <DIR> or ECHOFORGE_HOME to select another data directory."
                    .to_string(),
            ),
            Self::DataDirUnavailable { .. } => Some(
                "Choose another --data-dir path or check the directory permissions."
                    .to_string(),
            ),
            Self::SchemaOutOfDate { .. } => {
                Some("Run `echoforge init` to apply pending migrations.".to_string())
            }
            Self::WorkspaceNotFound { .. } => {
                Some("Run `echoforge workspace list` to see enrolled workspaces.".to_string())
            }
            Self::AmbiguousWorkspace { .. } => {
                Some("Use the full workspace ID or a longer ID prefix.".to_string())
            }
            Self::ConsentRequired => Some(
                "Re-run with --consent to confirm you are authorized to observe this workspace. Consent enables filesystem events and file metadata; content hashing stays off unless you also pass --content-hash."
                    .to_string(),
            ),
            Self::ConfirmationRequired { action } => Some(format!(
                "Re-run with --confirm to {action}. This deletes only ECHOFORGE records for the workspace; files inside the workspace are never touched."
            )),
            Self::BackupDestinationExists { .. } => Some(
                "Backups are never overwritten. Choose another --output path or move the existing backup files."
                    .to_string(),
            ),
            Self::BackupNotFound { .. } => Some(
                "Check the path. `backup verify` accepts the backup .db file or its .manifest.json file."
                    .to_string(),
            ),
            Self::BackupVerificationFailed { .. } => Some(
                "Do not restore this backup. It is missing, modified or corrupted relative to its manifest. Create a new backup from a healthy store."
                    .to_string(),
            ),
            Self::Unavailable { .. } => {
                Some("Nothing was changed. See docs/ROADMAP.md for the milestone plan.".to_string())
            }
            Self::Storage(StorageError::DuplicatePath { .. }) => Some(
                "Each directory can be enrolled once. Use `echoforge workspace list` to find the existing workspace."
                    .to_string(),
            ),
            Self::Storage(StorageError::DuplicateName { .. }) => {
                Some("Choose a different --name for the workspace.".to_string())
            }
            _ => None,
        }
    }
}
