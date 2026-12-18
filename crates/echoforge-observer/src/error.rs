//! Typed observer errors. Messages never contain file contents.

use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ObserverError {
    #[error("could not watch {path}: {source}")]
    Watch {
        path: PathBuf,
        #[source]
        source: notify::Error,
    },

    #[error("invalid ignore pattern '{pattern}': {reason}")]
    InvalidPattern { pattern: String, reason: String },

    #[error("filesystem error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid observer lock file: {reason}")]
    LockFile { reason: String },

    #[error("observer lock already exists: {path}")]
    LockExists { path: PathBuf },

    #[error("could not write observer control file {path}: {source}")]
    ControlFile {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}
