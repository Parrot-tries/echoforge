//! SQLite connection setup, pragmas, migrations and read-only diagnostics.

use crate::error::StorageError;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Row, SqlitePool};
use std::path::Path;
use std::time::Duration;

/// Embedded, versioned migrations. Applied only by `init` (and tests).
pub static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// A handle to the ECHOFORGE SQLite database.
///
/// Durability choices (documented in docs/ARCHITECTURE.md and ADR-0001):
/// * `journal_mode = WAL` allows one writer with concurrent readers.
/// * `synchronous = FULL` makes a committed transaction durable before the
///   CLI reports success. This is slower than `NORMAL` on some filesystems
///   and is chosen deliberately for a history tool.
/// * `foreign_keys = ON` is set on every connection.
/// * `busy_timeout = 5s` lets a second process wait briefly instead of
///   failing immediately with SQLITE_BUSY.
#[derive(Debug, Clone)]
pub struct Database {
    pool: SqlitePool,
}

fn connect_options(path: &Path) -> SqliteConnectOptions {
    SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Full)
        .busy_timeout(Duration::from_secs(5))
}

impl Database {
    /// Connect to an existing database file without running migrations or
    /// creating the file. Used by read-only diagnostics and normal commands.
    pub async fn open_existing(path: &Path) -> Result<Self, StorageError> {
        if !path.is_file() {
            return Err(StorageError::DatabaseMissing {
                path: path.to_path_buf(),
            });
        }
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(connect_options(path))
            .await?;
        Ok(Self { pool })
    }

    /// Open (creating the file if needed) and apply all pending migrations.
    /// Used by `echoforge init`; the database is verified after migrating.
    pub async fn open_and_migrate(path: &Path) -> Result<Self, StorageError> {
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(connect_options(path))
            .await?;
        MIGRATOR.run(&pool).await?;
        let db = Self { pool };
        db.verify_schema_version().await?;
        Ok(db)
    }

    /// Underlying pool for repositories and diagnostics.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Close all pooled connections. WAL checkpoints happen on last close.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Number of embedded migrations in this build.
    pub fn available_migration_count() -> usize {
        MIGRATOR.migrations.len()
    }

    /// Number of successfully applied migrations in this database.
    pub async fn applied_migration_count(&self) -> Result<i64, StorageError> {
        let row = sqlx::query("SELECT COUNT(*) AS n FROM _sqlx_migrations WHERE success = 1")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<i64, _>("n")?)
    }

    /// True when there are failed (dirty) migration rows.
    pub async fn has_failed_migrations(&self) -> Result<bool, StorageError> {
        let row = sqlx::query("SELECT COUNT(*) AS n FROM _sqlx_migrations WHERE success = 0")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<i64, _>("n")? > 0)
    }

    /// The stored data model version (`meta.data_model_version`).
    pub async fn data_model_version(&self) -> Result<String, StorageError> {
        let row = sqlx::query("SELECT value FROM meta WHERE key = 'data_model_version'")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<String, _>("value")?)
    }

    /// Verify that the data model version is supported by this build.
    pub async fn verify_schema_version(&self) -> Result<(), StorageError> {
        let version = match self.data_model_version().await {
            Ok(version) => version,
            Err(StorageError::Database(sqlx::Error::RowNotFound)) => {
                return Err(StorageError::SchemaUnsupported(
                    "meta.data_model_version is missing".to_string(),
                ));
            }
            Err(StorageError::Database(sqlx::Error::Database(db_err)))
                if db_err.code().as_deref() == Some("1")
                    || db_err.message().contains("no such table") =>
            {
                return Err(StorageError::SchemaUnsupported(
                    "the database has no ECHOFORGE schema".to_string(),
                ));
            }
            Err(other) => return Err(other),
        };
        let supported = echoforge_core::DATA_MODEL_VERSION.to_string();
        if version != supported {
            return Err(StorageError::SchemaUnsupported(format!(
                "data model version {version}; this build supports {supported}"
            )));
        }
        Ok(())
    }

    /// Effective `PRAGMA foreign_keys` value (1 = on).
    pub async fn pragma_foreign_keys(&self) -> Result<i64, StorageError> {
        let row = sqlx::query("PRAGMA foreign_keys")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<i64, _>(0)?)
    }

    /// Effective `PRAGMA journal_mode` value (for example `wal`).
    pub async fn pragma_journal_mode(&self) -> Result<String, StorageError> {
        let row = sqlx::query("PRAGMA journal_mode")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.try_get::<String, _>(0)?)
    }

    /// Full SQLite integrity check. Returns `["ok"]` on success.
    pub async fn integrity_check(&self) -> Result<Vec<String>, StorageError> {
        let rows = sqlx::query("PRAGMA integrity_check")
            .fetch_all(&self.pool)
            .await?;
        let mut messages = Vec::with_capacity(rows.len());
        for row in rows {
            messages.push(row.try_get::<String, _>(0)?);
        }
        Ok(messages)
    }

    /// Faster integrity check used by `health`. Returns `["ok"]` on success.
    pub async fn quick_check(&self) -> Result<Vec<String>, StorageError> {
        let rows = sqlx::query("PRAGMA quick_check")
            .fetch_all(&self.pool)
            .await?;
        let mut messages = Vec::with_capacity(rows.len());
        for row in rows {
            messages.push(row.try_get::<String, _>(0)?);
        }
        Ok(messages)
    }

    /// Foreign key violations as readable descriptions. Empty is good.
    pub async fn foreign_key_check(&self) -> Result<Vec<String>, StorageError> {
        let rows = sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&self.pool)
            .await?;
        let mut violations = Vec::with_capacity(rows.len());
        for row in rows {
            let table = row.try_get::<String, _>("table")?;
            let rowid = row.try_get::<Option<i64>, _>("rowid")?.unwrap_or(0);
            let parent = row.try_get::<String, _>("parent")?;
            let fkid = row.try_get::<i64, _>("fkid")?;
            violations.push(format!(
                "table {table} rowid {rowid} references missing {parent} row (fk {fkid})"
            ));
        }
        Ok(violations)
    }

    /// Read a value from `meta`; `None` when the key is absent.
    pub async fn meta_value(&self, key: &str) -> Result<Option<String>, StorageError> {
        let row = sqlx::query("SELECT value FROM meta WHERE key = ?1")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(row) => Ok(Some(row.try_get::<String, _>("value")?)),
            None => Ok(None),
        }
    }
}

/// Size in bytes of the database file plus its `-wal` and `-shm` companions.
/// Returns `None` when the main file does not exist.
pub fn database_size_bytes(path: &Path) -> Option<u64> {
    let main = std::fs::metadata(path).ok()?;
    let mut total = main.len();
    for suffix in ["-wal", "-shm"] {
        let mut companion = path.as_os_str().to_os_string();
        companion.push(suffix);
        if let Ok(meta) = std::fs::metadata(std::path::PathBuf::from(companion)) {
            total += meta.len();
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrations_apply_with_expected_pragmas_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("echoforge.db");
        let db = Database::open_and_migrate(&db_path).await.unwrap();

        assert_eq!(db.pragma_foreign_keys().await.unwrap(), 1);
        assert_eq!(db.pragma_journal_mode().await.unwrap(), "wal");
        assert_eq!(db.data_model_version().await.unwrap(), "1");
        assert_eq!(
            db.applied_migration_count().await.unwrap() as usize,
            Database::available_migration_count()
        );
        assert!(!db.has_failed_migrations().await.unwrap());
        assert_eq!(db.integrity_check().await.unwrap(), vec!["ok"]);
        assert_eq!(db.quick_check().await.unwrap(), vec!["ok"]);
        assert!(db.foreign_key_check().await.unwrap().is_empty());
        db.verify_schema_version().await.unwrap();
        db.close().await;
    }

    #[tokio::test]
    async fn reopening_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("echoforge.db");
        let db = Database::open_and_migrate(&db_path).await.unwrap();
        db.close().await;

        let db = Database::open_existing(&db_path).await.unwrap();
        assert_eq!(
            db.applied_migration_count().await.unwrap() as usize,
            Database::available_migration_count()
        );
        db.close().await;

        let db = Database::open_and_migrate(&db_path).await.unwrap();
        assert_eq!(db.data_model_version().await.unwrap(), "1");
        db.close().await;
    }

    #[tokio::test]
    async fn open_existing_reports_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let err = Database::open_existing(&dir.path().join("missing.db"))
            .await
            .unwrap_err();
        assert!(matches!(err, StorageError::DatabaseMissing { .. }), "{err}");
    }

    #[test]
    fn database_size_includes_companions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("size.db");
        assert!(database_size_bytes(&path).is_none());
        std::fs::write(&path, b"12345").unwrap();
        std::fs::write(dir.path().join("size.db-wal"), b"123").unwrap();
        assert_eq!(database_size_bytes(&path), Some(8));
    }
}
