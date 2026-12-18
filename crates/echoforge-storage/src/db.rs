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

/// Quote a value as a SQLite string literal. SQLite string literals escape a
/// single quote by doubling it; there is no backslash escape.
fn sqlite_string_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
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

    /// Open an existing SQLite file strictly read-only: no journal changes, no
    /// migrations and no writes. Used to verify backups without modifying them.
    pub async fn open_read_only(path: &Path) -> Result<Self, StorageError> {
        if !path.is_file() {
            return Err(StorageError::DatabaseMissing {
                path: path.to_path_buf(),
            });
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await?;
        Ok(Self { pool })
    }

    /// Write a transactionally consistent snapshot of the live database to a
    /// new file using SQLite `VACUUM INTO`. The snapshot includes committed WAL
    /// content and is compacted. The destination must not exist. The caller is
    /// responsible for verifying and publishing the file.
    pub async fn vacuum_into(&self, destination: &Path) -> Result<(), StorageError> {
        if destination.exists() {
            return Err(StorageError::BackupTargetExists {
                path: destination.to_path_buf(),
            });
        }
        let destination_text = destination
            .to_str()
            .ok_or_else(|| StorageError::NonUtf8Path {
                path: destination.to_path_buf(),
            })?;
        let sql = format!("VACUUM INTO {}", sqlite_string_literal(destination_text));
        sqlx::query(&sql).execute(&self.pool).await?;
        Ok(())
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
        assert_eq!(db.data_model_version().await.unwrap(), "2");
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
        assert_eq!(db.data_model_version().await.unwrap(), "2");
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

    #[tokio::test]
    async fn vacuum_into_creates_independent_read_only_copy() {
        let dir = tempfile::tempdir().unwrap();
        let live_path = dir.path().join("live.db");
        let backup_path = dir.path().join("backup dir's copy.db");
        let db = Database::open_and_migrate(&live_path).await.unwrap();
        sqlx::query("INSERT INTO meta (key, value) VALUES ('test_marker', 'present') ")
            .execute(db.pool())
            .await
            .unwrap();

        db.vacuum_into(&backup_path).await.unwrap();
        assert!(backup_path.is_file());

        let backup = Database::open_read_only(&backup_path).await.unwrap();
        assert_eq!(backup.data_model_version().await.unwrap(), "2");
        assert_eq!(
            backup.applied_migration_count().await.unwrap() as usize,
            Database::available_migration_count()
        );
        assert_eq!(backup.integrity_check().await.unwrap(), vec!["ok"]);
        assert!(backup.foreign_key_check().await.unwrap().is_empty());
        assert_eq!(
            backup.meta_value("test_marker").await.unwrap(),
            Some("present".to_string())
        );

        // The read-only handle refuses writes.
        let write = sqlx::query("DELETE FROM meta WHERE key = 'data_model_version'")
            .execute(backup.pool())
            .await;
        assert!(write.is_err(), "read-only backup accepted a write");
        backup.close().await;

        // The snapshot is independent of later writes to the live database.
        sqlx::query("DELETE FROM meta WHERE key = 'test_marker'")
            .execute(db.pool())
            .await
            .unwrap();
        let backup = Database::open_read_only(&backup_path).await.unwrap();
        assert_eq!(
            backup.meta_value("test_marker").await.unwrap(),
            Some("present".to_string())
        );
        backup.close().await;

        let err = db.vacuum_into(&backup_path).await.unwrap_err();
        assert!(
            matches!(err, StorageError::BackupTargetExists { .. }),
            "{err}"
        );
        db.close().await;
    }

    #[test]
    fn sqlite_string_literal_escapes_quotes() {
        assert_eq!(sqlite_string_literal("plain"), "'plain'");
        assert_eq!(sqlite_string_literal("it's"), "'it''s'");
        assert_eq!(
            sqlite_string_literal(r"C:\backups\it's.db"),
            r"'C:\backups\it''s.db'"
        );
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
