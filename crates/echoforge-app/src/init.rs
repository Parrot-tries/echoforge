//! `echoforge init`: create or verify the data directory, config and database.
//!
//! `init` is idempotent and non-destructive:
//! * An existing valid config is kept and re-validated.
//! * An existing database is opened, pending forward migrations are applied
//!   and integrity/pragma checks are verified.
//! * Nothing inside any workspace is read, written or deleted.

use crate::error::AppError;
use crate::paths::{config_path, db_path, path_text, resolve_data_dir};
use echoforge_core::{Config, DATA_MODEL_VERSION};
use echoforge_storage::Database;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Result of a successful `init`.
#[derive(Debug, Clone, Serialize)]
pub struct InitOutcome {
    pub data_dir: String,
    pub data_dir_source: String,
    pub config_file: String,
    pub config_created: bool,
    pub database_path: String,
    pub database_created: bool,
    pub data_model_version: u32,
}

/// Initialize or verify the data directory selected by `--data-dir`,
/// `ECHOFORGE_HOME` or the default location.
pub async fn initialize(flag: Option<&Path>) -> Result<InitOutcome, AppError> {
    let data_dir = resolve_data_dir(flag)?;
    let dir = &data_dir.path;

    match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(AppError::DataDirUnavailable {
                path: dir.clone(),
                reason: "the path exists but is not a directory".to_string(),
            });
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(dir).map_err(|err| AppError::DataDirUnavailable {
                path: dir.clone(),
                reason: err.to_string(),
            })?;
        }
        Err(err) => {
            return Err(AppError::DataDirUnavailable {
                path: dir.clone(),
                reason: err.to_string(),
            });
        }
    }

    let cfg_path = config_path(dir);
    let (config, config_created) = if cfg_path.is_file() {
        let raw = std::fs::read_to_string(&cfg_path).map_err(|source| AppError::ConfigRead {
            path: cfg_path.clone(),
            source,
        })?;
        let (config, _) =
            Config::from_toml_str(&raw).map_err(|err| AppError::InvalidConfigFile {
                path: cfg_path.clone(),
                message: err.to_string(),
            })?;
        (config, false)
    } else {
        let config = Config::default();
        write_config_atomic(&cfg_path, &config.to_toml_string())?;
        (config, true)
    };

    // Validate again explicitly before opening the database: invalid values
    // must be rejected before any observer or future background task starts.
    config
        .validate()
        .map_err(|err| AppError::InvalidConfigFile {
            path: cfg_path.clone(),
            message: err.to_string(),
        })?;

    let db_file = db_path(dir);
    let database_created = !db_file.is_file();
    let db = Database::open_and_migrate(&db_file).await?;

    let foreign_keys = db.pragma_foreign_keys().await?;
    if foreign_keys != 1 {
        db.close().await;
        return Err(AppError::Verification {
            detail: "PRAGMA foreign_keys is not enabled after opening the database".to_string(),
        });
    }
    let journal_mode = db.pragma_journal_mode().await?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        db.close().await;
        return Err(AppError::Verification {
            detail: format!("PRAGMA journal_mode is '{journal_mode}', expected 'wal'"),
        });
    }
    let integrity = db.quick_check().await?;
    if integrity != ["ok"] {
        db.close().await;
        return Err(AppError::Verification {
            detail: format!("database quick_check reported: {}", integrity.join("; ")),
        });
    }
    let model_version = db
        .data_model_version()
        .await
        .map_err(|err| AppError::Verification {
            detail: format!("could not read data model version: {err}"),
        })?;
    if model_version != DATA_MODEL_VERSION.to_string() {
        db.close().await;
        return Err(AppError::Verification {
            detail: format!(
                "data model version '{model_version}' is not supported by this build (supports {DATA_MODEL_VERSION})"
            ),
        });
    }
    db.close().await;

    Ok(InitOutcome {
        data_dir: path_text(dir),
        data_dir_source: data_dir.source.label(),
        config_file: path_text(&cfg_path),
        config_created,
        database_path: path_text(&db_file),
        database_created,
        data_model_version: DATA_MODEL_VERSION,
    })
}

/// Write the default config atomically (temp file in the same directory,
/// then rename) so an interrupted init cannot leave a half-written config.
fn write_config_atomic(path: &Path, contents: &str) -> Result<(), AppError> {
    let directory = path.parent().ok_or_else(|| AppError::ConfigWrite {
        path: path.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "configuration path has no parent directory",
        ),
    })?;
    let temp_path: PathBuf = directory.join(format!(".config.toml.tmp-{}", std::process::id()));
    std::fs::write(&temp_path, contents).map_err(|source| AppError::ConfigWrite {
        path: temp_path.clone(),
        source,
    })?;
    if let Err(source) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(AppError::ConfigWrite {
            path: path.to_path_buf(),
            source,
        });
    }
    Ok(())
}
