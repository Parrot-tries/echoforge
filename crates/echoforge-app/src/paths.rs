//! Data-directory and home-directory resolution.
//!
//! Resolution order for the data directory:
//! 1. `--data-dir <DIR>` command-line flag
//! 2. `ECHOFORGE_HOME` environment variable (non-empty)
//! 3. `~/.echoforge` (or `%USERPROFILE%\\.echoforge` on Windows)
//!
//! The source is reported with every effective setting (WP-036).

use crate::error::AppError;
use echoforge_core::CoreError;
use std::path::{Path, PathBuf};

/// Where an effective setting came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingSource {
    Default,
    Environment(String),
    CommandLine,
}

impl SettingSource {
    /// Short label used in human and JSON output.
    pub fn label(&self) -> String {
        match self {
            Self::Default => "default".to_string(),
            Self::Environment(name) => format!("env:{name}"),
            Self::CommandLine => "flag:--data-dir".to_string(),
        }
    }
}

/// Resolved data directory and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDir {
    pub path: PathBuf,
    pub source: SettingSource,
}

/// The current user's home directory. Used for default paths and for the
/// enrollment safety checks; never stored.
pub fn home_dir() -> Result<PathBuf, AppError> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or(AppError::Core(CoreError::NoHomeDirectory))
}

/// Resolve the data directory to an absolute path and record its source.
pub fn resolve_data_dir(flag: Option<&Path>) -> Result<DataDir, AppError> {
    let (raw, source) = if let Some(path) = flag {
        (path.to_path_buf(), SettingSource::CommandLine)
    } else if let Some(env_value) =
        std::env::var_os("ECHOFORGE_HOME").filter(|value| !value.is_empty())
    {
        (
            PathBuf::from(env_value),
            SettingSource::Environment("ECHOFORGE_HOME".to_string()),
        )
    } else {
        (home_dir()?.join(".echoforge"), SettingSource::Default)
    };

    let absolute = std::path::absolute(&raw).map_err(|err| AppError::DataDirUnavailable {
        path: raw.clone(),
        reason: err.to_string(),
    })?;

    Ok(DataDir {
        path: absolute,
        source,
    })
}

/// Path of the configuration file inside a data directory.
pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.toml")
}

/// Path of the SQLite database inside a data directory.
pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("echoforge.db")
}

/// Text form of a path for human and JSON output.
pub fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
