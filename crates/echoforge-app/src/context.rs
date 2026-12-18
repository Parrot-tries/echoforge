//! An opened ECHOFORGE data directory: config plus database.

use crate::error::AppError;
use crate::paths::{config_path, db_path, resolve_data_dir, DataDir};
use echoforge_core::Config;
use echoforge_storage::{Database, StorageError};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// An initialized data directory opened for a command.
///
/// Opening verifies that the config and database exist, the config is valid,
/// all embedded migrations are applied and the data model version is
/// supported. `open` never migrates; `init` is the only command that applies
/// migrations, so schema changes are never silent (WP-038).
#[derive(Debug, Clone)]
pub struct App {
    pub data_dir: DataDir,
    pub config: Config,
    pub config_explicit_keys: BTreeSet<String>,
    pub config_file: PathBuf,
    pub db: Database,
    pub db_file: PathBuf,
}

impl App {
    /// Resolve the data directory and open it.
    pub async fn open(flag: Option<&Path>) -> Result<Self, AppError> {
        let data_dir = resolve_data_dir(flag)?;
        Self::open_data_dir(data_dir).await
    }

    /// Open an already resolved data directory.
    pub async fn open_data_dir(data_dir: DataDir) -> Result<Self, AppError> {
        let dir = &data_dir.path;
        let cfg_path = config_path(dir);
        let db_file = db_path(dir);

        if !dir.is_dir() || !cfg_path.is_file() || !db_file.is_file() {
            return Err(AppError::NotInitialized {
                data_dir: dir.clone(),
            });
        }

        let raw = std::fs::read_to_string(&cfg_path).map_err(|source| AppError::ConfigRead {
            path: cfg_path.clone(),
            source,
        })?;
        let (config, explicit) =
            Config::from_toml_str(&raw).map_err(|err| AppError::InvalidConfigFile {
                path: cfg_path.clone(),
                message: err.to_string(),
            })?;

        let db = Database::open_existing(&db_file).await?;

        let applied = db.applied_migration_count().await?;
        let expected = Database::available_migration_count() as i64;
        let failed = db.has_failed_migrations().await?;
        if failed || applied != expected {
            return Err(AppError::SchemaOutOfDate {
                detail: format!(
                    "database has {applied} of {expected} migration(s) applied; failed migrations: {failed}"
                ),
            });
        }
        db.verify_schema_version().await.map_err(|err| match err {
            StorageError::SchemaUnsupported(detail) => AppError::SchemaOutOfDate { detail },
            other => AppError::Storage(other),
        })?;

        Ok(Self {
            data_dir,
            config,
            config_explicit_keys: explicit,
            config_file: cfg_path,
            db,
            db_file,
        })
    }

    /// Close pooled database connections (flushes WAL on last close).
    pub async fn close(&self) {
        self.db.close().await;
    }
}
