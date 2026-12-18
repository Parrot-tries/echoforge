//! Typed domain errors.
//!
//! Storage, application and CLI errors wrap these variants and keep the
//! original source message for diagnostics. Messages are written for humans
//! and never include file contents, environment values or credentials.

use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid workspace name: {reason}")]
    InvalidWorkspaceName { reason: String },

    #[error("invalid workspace id '{0}': expected 'ws_' followed by 32 hexadecimal characters")]
    InvalidWorkspaceId(String),

    #[error("invalid configuration: {message}")]
    ConfigParse { message: String },

    #[error("invalid configuration value for '{field}': {reason}")]
    InvalidConfig { field: &'static str, reason: String },

    #[error("invalid timestamp '{0}'")]
    InvalidTimestamp(String),

    #[error("path is not valid UTF-8 and cannot be stored: {0}")]
    NonUtf8Path(String),

    #[error("path does not exist: {path}")]
    PathMissing { path: PathBuf },

    #[error("path is not accessible: {path}: {reason}")]
    PathInaccessible { path: PathBuf, reason: String },

    #[error("path is not a directory: {path}")]
    PathNotDirectory { path: PathBuf },

    #[error("refusing to enroll '{path}': {reason}")]
    UnsafeRoot { path: PathBuf, reason: String },

    #[error("cannot {action} a workspace that is already {from}")]
    InvalidWorkspaceTransition {
        from: &'static str,
        action: &'static str,
    },

    #[error(
        "no home directory could be determined from the environment; pass --data-dir or run from a user account"
    )]
    NoHomeDirectory,
}
