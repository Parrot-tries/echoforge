//! Consistent SQLite backups with a sidecar JSON manifest (M9 slice, WP-040/041).
//!
//! Artifact layout: `<name>.db` holds a standalone SQLite snapshot created by
//! `VACUUM INTO` from the live database. `<name>.db.manifest.json` records the
//! manifest schema version, creation time, tool version, data model version
//! and integrity metadata (file size, SHA-256, SQLite check results, migration
//! count and per-table row counts). A backup is only valid when both files
//! match.
//!
//! Writes are atomic per file: the snapshot and manifest are built at hidden
//! temporary paths in the destination directory, synced, and then renamed to
//! their final names. Existing backups are never overwritten. Verification
//! opens the backup strictly read-only so it does not change it.

use crate::context::App;
use crate::error::AppError;
use crate::paths::path_text;
use echoforge_core::{Timestamp, DATA_MODEL_VERSION};
use echoforge_storage::{Database, StorageError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Version of the sidecar manifest format written and read by this build.
pub const BACKUP_MANIFEST_SCHEMA_VERSION: u32 = 1;

const MANIFEST_SUFFIX: &str = ".manifest.json";
const HASH_BUFFER_BYTES: usize = 64 * 1024;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

/// Integrity metadata recorded in the manifest and checked by verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupIntegrity {
    /// Size of the backup database file in bytes at backup time.
    pub size_bytes: u64,
    /// Lower-case hexadecimal SHA-256 of the backup database file.
    pub sha256: String,
    /// `PRAGMA integrity_check` result on the backup database (`"ok"`).
    pub integrity_check: String,
    /// Number of `PRAGMA foreign_key_check` violations (must be 0).
    pub foreign_key_violations: usize,
    /// Successfully applied migrations in the backup database.
    pub migrations_applied: i64,
    /// Row counts for every non-internal table, by table name.
    pub row_counts: BTreeMap<String, i64>,
}

/// Sidecar manifest written beside a backup database file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    /// Version of this manifest format.
    pub schema_version: u32,
    /// UTC creation time of the backup.
    pub created_at: Timestamp,
    /// Version of ECHOFORGE that created the backup.
    pub echoforge_version: String,
    /// ECHOFORGE data model version of the backup database.
    pub data_model_version: String,
    /// Integrity metadata for the backup database file.
    pub integrity: BackupIntegrity,
}

/// Result of `backup create`.
#[derive(Debug, Clone, Serialize)]
pub struct BackupCreateOutcome {
    pub database_path: String,
    pub manifest_path: String,
    pub manifest: BackupManifest,
}

/// Result of `backup verify`.
#[derive(Debug, Clone, Serialize)]
pub struct BackupVerifyOutcome {
    pub verified: bool,
    pub database_path: String,
    pub manifest_path: String,
    pub manifest: BackupManifest,
}

struct BackupDatabaseFacts {
    data_model_version: String,
    migrations_applied: i64,
    integrity_messages: Vec<String>,
    foreign_key_violations: Vec<String>,
    row_counts: BTreeMap<String, i64>,
}

/// Path of the manifest that belongs to `database_path`.
pub fn backup_manifest_path(database_path: &Path) -> PathBuf {
    let mut name = database_path.as_os_str().to_os_string();
    name.push(MANIFEST_SUFFIX);
    PathBuf::from(name)
}

/// Accept either the backup database path or its manifest path and return
/// `(database_path, manifest_path)`.
pub fn resolve_backup_paths(input: &Path) -> (PathBuf, PathBuf) {
    if let Some(text) = input.to_str() {
        if let Some(stem) = text.strip_suffix(MANIFEST_SUFFIX) {
            if !stem.is_empty() {
                let database = PathBuf::from(stem);
                let manifest = backup_manifest_path(&database);
                return (database, manifest);
            }
        }
    }
    let manifest = backup_manifest_path(input);
    (input.to_path_buf(), manifest)
}

fn default_backup_path(app: &App) -> PathBuf {
    let randomness = uuid::Uuid::new_v4().simple().to_string();
    let suffix = &randomness[..8];
    app.data_dir.path.join("backups").join(format!(
        "echoforge-backup-{}-{}.db",
        Timestamp::now().compact_utc(),
        suffix
    ))
}

fn io_error(context: String, source: std::io::Error) -> AppError {
    AppError::Io { context, source }
}

fn sync_file(path: &Path) -> Result<(), AppError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|source| io_error(format!("opening {} to sync", path.display()), source))?;
    file.sync_all()
        .map_err(|source| io_error(format!("syncing {}", path.display()), source))
}

fn write_new_file_synced(path: &Path, contents: &[u8]) -> Result<(), AppError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|source| {
            io_error(
                format!("creating temporary manifest {}", path.display()),
                source,
            )
        })?;
    file.write_all(contents).map_err(|source| {
        io_error(
            format!("writing temporary manifest {}", path.display()),
            source,
        )
    })?;
    file.sync_all().map_err(|source| {
        io_error(
            format!("syncing temporary manifest {}", path.display()),
            source,
        )
    })
}

/// Stream a file through SHA-256 with a fixed-size buffer. Returns
/// `(size_bytes, lower-case hex digest)`.
fn sha256_file(path: &Path) -> Result<(u64, String), AppError> {
    let mut file = File::open(path)
        .map_err(|source| io_error(format!("opening {} for hashing", path.display()), source))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; HASH_BUFFER_BYTES];
    let mut total: u64 = 0;
    loop {
        let read = file.read(&mut buffer).map_err(|source| {
            io_error(format!("reading {} for hashing", path.display()), source)
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    let digest = hasher.finalize();
    let hex = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok((total, hex))
}

fn integrity_is_ok(messages: &[String]) -> bool {
    messages.len() == 1 && messages[0] == "ok"
}

fn row_counts_text(counts: &BTreeMap<String, i64>) -> String {
    if counts.is_empty() {
        return "(none)".to_string();
    }
    counts
        .iter()
        .map(|(table, count)| format!("{table}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

async fn table_row_counts(pool: &SqlitePool) -> Result<BTreeMap<String, i64>, StorageError> {
    let rows = sqlx::query(
        "SELECT name FROM sqlite_master \
         WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .fetch_all(pool)
    .await?;
    let mut counts = BTreeMap::new();
    for row in rows {
        let name: String = row.try_get("name")?;
        let quoted = format!("\"{}\"", name.replace('"', "\"\""));
        let sql = format!("SELECT COUNT(*) AS n FROM {quoted}");
        let count_row = sqlx::query(&sql).fetch_one(pool).await?;
        let count: i64 = count_row.try_get("n")?;
        counts.insert(name, count);
    }
    Ok(counts)
}

async fn inspect_open_database(db: &Database) -> Result<BackupDatabaseFacts, AppError> {
    let data_model_version = db.data_model_version().await?;
    let migrations_applied = db.applied_migration_count().await?;
    let integrity_messages = db.integrity_check().await?;
    let foreign_key_violations = db.foreign_key_check().await?;
    let row_counts = table_row_counts(db.pool()).await?;
    Ok(BackupDatabaseFacts {
        data_model_version,
        migrations_applied,
        integrity_messages,
        foreign_key_violations,
        row_counts,
    })
}

async fn inspect_backup_database(path: &Path) -> Result<BackupDatabaseFacts, AppError> {
    let db = Database::open_read_only(path).await?;
    let facts = inspect_open_database(&db).await;
    db.close().await;
    facts
}

fn read_manifest(path: &Path) -> Result<BackupManifest, String> {
    if !path.is_file() {
        return Err(format!("manifest file not found: {}", path.display()));
    }
    let metadata = fs::metadata(path)
        .map_err(|err| format!("cannot read manifest metadata {}: {err}", path.display()))?;
    if metadata.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "manifest {} is {} bytes, larger than the {} byte limit",
            path.display(),
            metadata.len(),
            MAX_MANIFEST_BYTES
        ));
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("cannot read manifest {}: {err}", path.display()))?;
    let manifest: BackupManifest = serde_json::from_str(&raw)
        .map_err(|err| format!("manifest {} is not valid: {err}", path.display()))?;
    if manifest.schema_version != BACKUP_MANIFEST_SCHEMA_VERSION {
        return Err(format!(
            "unsupported manifest schema version {} in {} (this build supports {})",
            manifest.schema_version,
            path.display(),
            BACKUP_MANIFEST_SCHEMA_VERSION
        ));
    }
    Ok(manifest)
}

/// Create a consistent backup of the open store. Refuses to overwrite an
/// existing backup. Verifies the snapshot before publishing it, writes the
/// database and manifest atomically, and returns the manifest.
pub async fn create_backup(
    app: &App,
    output: Option<&Path>,
) -> Result<BackupCreateOutcome, AppError> {
    let final_db = match output {
        Some(path) => {
            if path.as_os_str().is_empty() {
                return Err(AppError::Io {
                    context: "resolving backup destination".to_string(),
                    source: std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "the output path is empty",
                    ),
                });
            }
            std::path::absolute(path).map_err(|source| {
                io_error(
                    format!("resolving backup destination {}", path.display()),
                    source,
                )
            })?
        }
        None => default_backup_path(app),
    };
    let manifest_path = backup_manifest_path(&final_db);
    if final_db.exists() || manifest_path.exists() {
        return Err(AppError::BackupDestinationExists { path: final_db });
    }
    let parent = final_db.parent().ok_or_else(|| AppError::Io {
        context: format!("resolving backup destination {}", final_db.display()),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the destination has no parent directory",
        ),
    })?;
    fs::create_dir_all(parent).map_err(|source| {
        io_error(
            format!("creating backup directory {}", parent.display()),
            source,
        )
    })?;

    let token = format!("{}-{}", std::process::id(), uuid::Uuid::new_v4().simple());
    let temp_db = parent.join(format!(".echoforge-backup-{token}.db.tmp"));
    let temp_manifest = parent.join(format!(".echoforge-backup-{token}.manifest.tmp"));

    let result = build_backup(app, &final_db, &manifest_path, &temp_db, &temp_manifest).await;
    if result.is_err() {
        let _ = fs::remove_file(&temp_db);
        let _ = fs::remove_file(&temp_manifest);
    }
    result
}

async fn build_backup(
    app: &App,
    final_db: &Path,
    manifest_path: &Path,
    temp_db: &Path,
    temp_manifest: &Path,
) -> Result<BackupCreateOutcome, AppError> {
    app.db.vacuum_into(temp_db).await?;

    let facts = inspect_backup_database(temp_db).await?;
    if !integrity_is_ok(&facts.integrity_messages) {
        return Err(AppError::BackupVerificationFailed {
            details: format!(
                "new backup failed PRAGMA integrity_check: {}",
                facts.integrity_messages.join("; ")
            ),
        });
    }
    if !facts.foreign_key_violations.is_empty() {
        return Err(AppError::BackupVerificationFailed {
            details: format!(
                "new backup failed PRAGMA foreign_key_check: {}",
                facts.foreign_key_violations.join("; ")
            ),
        });
    }
    let supported = DATA_MODEL_VERSION.to_string();
    if facts.data_model_version != supported {
        return Err(AppError::BackupVerificationFailed {
            details: format!(
                "new backup has data model version '{}'; this build supports {supported}",
                facts.data_model_version
            ),
        });
    }
    let expected_migrations = Database::available_migration_count() as i64;
    if facts.migrations_applied != expected_migrations {
        return Err(AppError::BackupVerificationFailed {
            details: format!(
                "new backup has {} applied migration(s); this build expects {expected_migrations}",
                facts.migrations_applied
            ),
        });
    }

    sync_file(temp_db)?;
    let (size_bytes, sha256) = sha256_file(temp_db)?;
    let manifest = BackupManifest {
        schema_version: BACKUP_MANIFEST_SCHEMA_VERSION,
        created_at: Timestamp::now(),
        echoforge_version: env!("CARGO_PKG_VERSION").to_string(),
        data_model_version: facts.data_model_version,
        integrity: BackupIntegrity {
            size_bytes,
            sha256,
            integrity_check: "ok".to_string(),
            foreign_key_violations: facts.foreign_key_violations.len(),
            migrations_applied: facts.migrations_applied,
            row_counts: facts.row_counts,
        },
    };
    let mut manifest_json =
        serde_json::to_string_pretty(&manifest).map_err(|err| AppError::Internal {
            message: format!("could not serialize backup manifest: {err}"),
        })?;
    manifest_json.push('\n');
    write_new_file_synced(temp_manifest, manifest_json.as_bytes())?;

    // Publish the database first, then its manifest. A backup without both
    // files does not verify, so a crash between the two renames cannot be
    // mistaken for a complete backup.
    fs::rename(temp_db, final_db).map_err(|source| {
        io_error(
            format!("publishing backup database {}", final_db.display()),
            source,
        )
    })?;
    if let Err(source) = fs::rename(temp_manifest, manifest_path) {
        let _ = fs::remove_file(final_db);
        return Err(io_error(
            format!("publishing backup manifest {}", manifest_path.display()),
            source,
        ));
    }

    Ok(BackupCreateOutcome {
        database_path: path_text(final_db),
        manifest_path: path_text(manifest_path),
        manifest,
    })
}

/// Verify a backup against its manifest and inspect the backup database
/// read-only. Accepts the database path or the manifest path. Returns typed
/// failure reasons; never modifies either file.
pub async fn verify_backup(input: &Path) -> Result<BackupVerifyOutcome, AppError> {
    if input.as_os_str().is_empty() {
        return Err(AppError::BackupNotFound {
            path: input.to_path_buf(),
        });
    }
    let absolute_input = std::path::absolute(input)
        .map_err(|source| io_error(format!("resolving backup path {}", input.display()), source))?;
    let (db_path, manifest_path) = resolve_backup_paths(&absolute_input);
    if !db_path.is_file() {
        return Err(AppError::BackupNotFound { path: db_path });
    }

    let mut reasons: Vec<String> = Vec::new();
    let manifest = match read_manifest(&manifest_path) {
        Ok(manifest) => Some(manifest),
        Err(reason) => {
            reasons.push(reason);
            None
        }
    };

    let (actual_size, actual_sha256) = sha256_file(&db_path)?;
    if let Some(manifest) = &manifest {
        if actual_size != manifest.integrity.size_bytes {
            reasons.push(format!(
                "size mismatch: backup file has {actual_size} bytes, manifest says {} bytes",
                manifest.integrity.size_bytes
            ));
        }
        if actual_sha256 != manifest.integrity.sha256 {
            reasons.push(format!(
                "sha256 mismatch: backup file hash is {actual_sha256}, manifest says {}",
                manifest.integrity.sha256
            ));
        }
        if manifest.integrity.integrity_check != "ok" {
            reasons.push(format!(
                "manifest integrity_check is '{}', expected 'ok'",
                manifest.integrity.integrity_check
            ));
        }
        if manifest.integrity.foreign_key_violations != 0 {
            reasons.push(format!(
                "manifest foreign_key_violations is {}, expected 0",
                manifest.integrity.foreign_key_violations
            ));
        }
    }

    match inspect_backup_database(&db_path).await {
        Ok(facts) => {
            if !integrity_is_ok(&facts.integrity_messages) {
                reasons.push(format!(
                    "PRAGMA integrity_check on backup reported: {}",
                    facts.integrity_messages.join("; ")
                ));
            }
            if !facts.foreign_key_violations.is_empty() {
                reasons.push(format!(
                    "PRAGMA foreign_key_check found {} violation(s): {}",
                    facts.foreign_key_violations.len(),
                    facts.foreign_key_violations.join("; ")
                ));
            }
            let supported = DATA_MODEL_VERSION.to_string();
            if facts.data_model_version != supported {
                reasons.push(format!(
                    "backup data model version '{}' is not supported by this build (supports {supported})",
                    facts.data_model_version
                ));
            }
            let expected_migrations = Database::available_migration_count() as i64;
            if facts.migrations_applied != expected_migrations {
                reasons.push(format!(
                    "backup has {} applied migration(s); this build expects {expected_migrations}",
                    facts.migrations_applied
                ));
            }
            if let Some(manifest) = &manifest {
                if facts.data_model_version != manifest.data_model_version {
                    reasons.push(format!(
                        "data model version mismatch: database has '{}', manifest says '{}'",
                        facts.data_model_version, manifest.data_model_version
                    ));
                }
                if facts.migrations_applied != manifest.integrity.migrations_applied {
                    reasons.push(format!(
                        "migrations_applied mismatch: database has {}, manifest says {}",
                        facts.migrations_applied, manifest.integrity.migrations_applied
                    ));
                }
                if facts.row_counts != manifest.integrity.row_counts {
                    reasons.push(format!(
                        "row counts mismatch: database has {}, manifest says {}",
                        row_counts_text(&facts.row_counts),
                        row_counts_text(&manifest.integrity.row_counts)
                    ));
                }
            }
        }
        Err(err) => reasons.push(format!("could not inspect backup database: {err}")),
    }

    match (manifest, reasons.is_empty()) {
        (Some(manifest), true) => Ok(BackupVerifyOutcome {
            verified: true,
            database_path: path_text(&db_path),
            manifest_path: path_text(&manifest_path),
            manifest,
        }),
        (_, false) => Err(AppError::BackupVerificationFailed {
            details: reasons.join("; "),
        }),
        (None, true) => Err(AppError::BackupVerificationFailed {
            details: "manifest could not be read".to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_paths_resolve_from_database_or_manifest() {
        let db = Path::new("folder").join("copy.db");
        let manifest = Path::new("folder").join("copy.db.manifest.json");
        assert_eq!(resolve_backup_paths(&db), (db.clone(), manifest.clone()));
        assert_eq!(resolve_backup_paths(&manifest), (db, manifest));
        let bare = Path::new("copy");
        assert_eq!(
            resolve_backup_paths(bare),
            (bare.to_path_buf(), PathBuf::from("copy.manifest.json"))
        );
    }

    #[test]
    fn sha256_file_matches_known_digest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc.bin");
        fs::write(&path, b"abc").unwrap();
        let (size, digest) = sha256_file(&path).unwrap();
        assert_eq!(size, 3);
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
