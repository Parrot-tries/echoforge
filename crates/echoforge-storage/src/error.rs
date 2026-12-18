//! Typed storage errors. Messages never include file contents or secrets.

use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),

    #[error("migration error: {0}")]
    Migration(#[from] sqlx::migrate::MigrateError),

    #[error("database file not found: {path}")]
    DatabaseMissing { path: PathBuf },

    #[error("backup destination already exists: {path}")]
    BackupTargetExists { path: PathBuf },

    #[error("path is not valid UTF-8: {path}")]
    NonUtf8Path { path: PathBuf },

    #[error("unsupported database schema: {0}")]
    SchemaUnsupported(String),

    #[error("a workspace named '{name}' already exists (id {existing_id})")]
    DuplicateName { name: String, existing_id: String },

    #[error("this path is already enrolled as workspace '{existing_name}' ({existing_id})")]
    DuplicatePath {
        existing_id: String,
        existing_name: String,
    },

    #[error("an exclusion rule with pattern '{pattern}' already exists for this workspace")]
    DuplicateExcludeRule { pattern: String },

    #[error("stored data is invalid for column '{column}': {value}")]
    CorruptData { column: &'static str, value: String },

    #[error("unexpected storage error: {0}")]
    Internal(String),
}
