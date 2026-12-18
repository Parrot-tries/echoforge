//! Health and doctor diagnostics (WP-051).
//!
//! * `health` requires a working, initialized data directory. It performs
//!   quick, read-only checks and reports warning conditions separately from
//!   fatal failures.
//! * `doctor` is the troubleshooting command. It still runs when the config
//!   file is missing or invalid, and reports each check with a concrete
//!   remediation. It never modifies application data; the only write is a
//!   short-lived write-probe file that is removed immediately.
//!
//! Neither command inspects file contents or logs secret values.

use crate::context::App;
use crate::error::AppError;
use crate::paths::{config_path, db_path, path_text, resolve_data_dir};
use echoforge_core::{Config, DATA_MODEL_VERSION};
use echoforge_storage::{database_size_bytes, Database, StorageError};
use serde::Serialize;
use sqlx::Row;
use std::path::Path;

/// Outcome of one diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Ok,
    Warning,
    Failure,
    Skipped,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warning => "warning",
            Self::Failure => "failure",
            Self::Skipped => "skipped",
        }
    }
}

/// One diagnostic check with a remediation hint where useful.
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: CheckStatus,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

/// Counts of checks by outcome.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct CheckSummary {
    pub ok: usize,
    pub warning: usize,
    pub failure: usize,
    pub skipped: usize,
}

/// Aggregate counts of ECHOFORGE records (no paths or names).
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct WorkspaceCounts {
    pub total: i64,
    pub active: i64,
    pub paused: i64,
    pub exclusion_rules: i64,
}

/// Observer status as read from the lock file and session records.
/// `running`, `not_running`, `stale_lock` or `unknown` (read error).
#[derive(Debug, Clone, Serialize)]
pub struct ObserverStatus {
    pub status: &'static str,
    pub detail: String,
}

/// Result of `echoforge health`.
#[derive(Debug, Clone, Serialize)]
pub struct HealthReport {
    pub status: &'static str,
    pub data_dir: String,
    pub database_path: String,
    pub database_size_bytes: Option<u64>,
    pub data_model_version: Option<String>,
    pub checks: Vec<Check>,
    pub summary: CheckSummary,
    pub workspaces: Option<WorkspaceCounts>,
    pub observer: ObserverStatus,
}

/// Result of `echoforge doctor`.
#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub status: &'static str,
    pub data_dir: String,
    pub data_dir_source: String,
    pub config_file: String,
    pub database_path: String,
    pub checks: Vec<Check>,
    pub summary: CheckSummary,
    pub workspaces: Option<WorkspaceCounts>,
}

fn check_ok(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        status: CheckStatus::Ok,
        detail: detail.into(),
        remediation: None,
    }
}

fn check_warning(
    name: &'static str,
    detail: impl Into<String>,
    remediation: impl Into<String>,
) -> Check {
    Check {
        name,
        status: CheckStatus::Warning,
        detail: detail.into(),
        remediation: Some(remediation.into()),
    }
}

fn check_failure(
    name: &'static str,
    detail: impl Into<String>,
    remediation: impl Into<String>,
) -> Check {
    Check {
        name,
        status: CheckStatus::Failure,
        detail: detail.into(),
        remediation: Some(remediation.into()),
    }
}

fn check_skipped(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        status: CheckStatus::Skipped,
        detail: detail.into(),
        remediation: None,
    }
}

fn summarize(checks: &[Check]) -> CheckSummary {
    let mut summary = CheckSummary::default();
    for check in checks {
        match check.status {
            CheckStatus::Ok => summary.ok += 1,
            CheckStatus::Warning => summary.warning += 1,
            CheckStatus::Failure => summary.failure += 1,
            CheckStatus::Skipped => summary.skipped += 1,
        }
    }
    summary
}

fn overall_status(summary: &CheckSummary) -> &'static str {
    if summary.failure > 0 {
        "failure"
    } else if summary.warning > 0 {
        "warning"
    } else {
        "ok"
    }
}

fn bounded_join(messages: &[String], limit: usize) -> String {
    let mut text = messages
        .iter()
        .take(limit)
        .cloned()
        .collect::<Vec<_>>()
        .join("; ");
    if messages.len() > limit {
        text.push_str(&format!("; ... {} more", messages.len() - limit));
    }
    text
}

async fn workspace_counts(db: &Database) -> Result<WorkspaceCounts, StorageError> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS total, \
         COALESCE(SUM(CASE WHEN status = 'active' THEN 1 ELSE 0 END), 0) AS active, \
         COALESCE(SUM(CASE WHEN status = 'paused' THEN 1 ELSE 0 END), 0) AS paused \
         FROM workspaces",
    )
    .fetch_one(db.pool())
    .await?;
    let excludes_row = sqlx::query("SELECT COUNT(*) AS n FROM workspace_excludes")
        .fetch_one(db.pool())
        .await?;
    Ok(WorkspaceCounts {
        total: row.try_get("total")?,
        active: row.try_get("active")?,
        paused: row.try_get("paused")?,
        exclusion_rules: excludes_row.try_get("n")?,
    })
}

async fn observer_status(app: &App) -> ObserverStatus {
    match crate::observer_ops::observer_status(app).await {
        Ok(outcome) => ObserverStatus {
            status: outcome.state,
            detail: outcome.detail,
        },
        Err(err) => ObserverStatus {
            status: "unknown",
            detail: format!("could not read observer state: {err}"),
        },
    }
}

/// Run the fast, read-only health checks against an opened data directory.
pub async fn run_health(app: &App) -> Result<HealthReport, AppError> {
    let mut checks = Vec::new();

    checks.push(check_ok(
        "configuration",
        format!(
            "configuration file parsed and validated: {}",
            path_text(&app.config_file)
        ),
    ));

    match app.db.quick_check().await {
        Ok(messages) if messages == ["ok"] => {
            checks.push(check_ok(
                "database_quick_check",
                "PRAGMA quick_check returned ok",
            ));
        }
        Ok(messages) => checks.push(check_failure(
            "database_quick_check",
            format!(
                "PRAGMA quick_check reported problems: {}",
                bounded_join(&messages, 5)
            ),
            "Run `echoforge doctor` for a full integrity check and see docs/RECOVERY.md.",
        )),
        Err(err) => checks.push(check_failure(
            "database_quick_check",
            format!("PRAGMA quick_check failed: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match app.db.pragma_foreign_keys().await {
        Ok(1) => checks.push(check_ok("foreign_keys", "PRAGMA foreign_keys is on (1)")),
        Ok(other) => checks.push(check_failure(
            "foreign_keys",
            format!("PRAGMA foreign_keys is {other}; expected 1"),
            "This build enables foreign keys on every connection; report this as a bug.",
        )),
        Err(err) => checks.push(check_failure(
            "foreign_keys",
            format!("could not read PRAGMA foreign_keys: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match app.db.pragma_journal_mode().await {
        Ok(mode) if mode.eq_ignore_ascii_case("wal") => {
            checks.push(check_ok("journal_mode", "PRAGMA journal_mode is wal"));
        }
        Ok(mode) => checks.push(check_warning(
            "journal_mode",
            format!("PRAGMA journal_mode is '{mode}', expected 'wal'"),
            "The next write through ECHOFORGE enables WAL; if this persists, run `echoforge doctor`.",
        )),
        Err(err) => checks.push(check_failure(
            "journal_mode",
            format!("could not read PRAGMA journal_mode: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match app.db.data_model_version().await {
        Ok(version) if version == DATA_MODEL_VERSION.to_string() => {
            checks.push(check_ok(
                "data_model_version",
                format!("data model version {version} is supported"),
            ));
        }
        Ok(version) => checks.push(check_failure(
            "data_model_version",
            format!(
                "data model version {version} is not supported by this build (supports {DATA_MODEL_VERSION})"
            ),
            "Use a matching ECHOFORGE release or a newer build; do not downgrade a database in place.",
        )),
        Err(err) => checks.push(check_failure(
            "data_model_version",
            format!("could not read data model version: {err}"),
            "Run `echoforge doctor` and see docs/RECOVERY.md.",
        )),
    }

    match app.db.foreign_key_check().await {
        Ok(violations) if violations.is_empty() => checks.push(check_ok(
            "foreign_key_integrity",
            "PRAGMA foreign_key_check found no violations",
        )),
        Ok(violations) => checks.push(check_failure(
            "foreign_key_integrity",
            format!(
                "PRAGMA foreign_key_check found {} violation(s): {}",
                violations.len(),
                bounded_join(&violations, 5)
            ),
            "Restore from a backup (docs/RECOVERY.md); this indicates corrupted references.",
        )),
        Err(err) => checks.push(check_failure(
            "foreign_key_integrity",
            format!("PRAGMA foreign_key_check failed: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match database_size_bytes(&app.db_file) {
        Some(size) => checks.push(check_ok(
            "storage_use",
            format!(
                "{size} byte(s) in the database files at measurement time; future growth is not estimated"
            ),
        )),
        None => checks.push(check_warning(
            "storage_use",
            "database file size could not be measured",
            "Run `echoforge doctor` and see docs/RECOVERY.md.",
        )),
    }

    let workspaces = match workspace_counts(&app.db).await {
        Ok(counts) => {
            checks.push(check_ok(
                "workspace_records",
                format!(
                    "{} workspace(s): {} active, {} paused; {} exclusion rule(s)",
                    counts.total, counts.active, counts.paused, counts.exclusion_rules
                ),
            ));
            Some(counts)
        }
        Err(err) => {
            checks.push(check_failure(
                "workspace_records",
                format!("could not count workspace records: {err}"),
                "Run `echoforge doctor` and see docs/RECOVERY.md.",
            ));
            None
        }
    };

    let observer = observer_status(app).await;
    match observer.status {
        "stale_lock" => checks.push(check_warning(
            "observer",
            observer.detail.clone(),
            "Run `echoforge observe stop` to clear the stale lock file.",
        )),
        _ => checks.push(check_ok("observer", observer.detail.clone())),
    }

    let summary = summarize(&checks);
    let status = overall_status(&summary);
    Ok(HealthReport {
        status,
        data_dir: path_text(&app.data_dir.path),
        database_path: path_text(&app.db_file),
        database_size_bytes: database_size_bytes(&app.db_file),
        data_model_version: app.db.data_model_version().await.ok(),
        checks,
        summary,
        workspaces,
        observer,
    })
}

/// Run detailed diagnostics. Works even when the config or database is broken.
pub async fn run_doctor(flag: Option<&Path>) -> Result<DoctorReport, AppError> {
    let data_dir = resolve_data_dir(flag)?;
    let dir = &data_dir.path;
    let cfg_path = config_path(dir);
    let db_file = db_path(dir);
    let mut checks = Vec::new();

    // Data directory and a short-lived write probe.
    let directory_usable = match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {
            checks.push(check_ok(
                "data_directory",
                format!("data directory exists: {}", path_text(dir)),
            ));
            true
        }
        Ok(_) => {
            checks.push(check_failure(
                "data_directory",
                format!("path exists but is not a directory: {}", path_text(dir)),
                "Choose a different --data-dir path or remove the conflicting file.",
            ));
            false
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            checks.push(check_failure(
                "data_directory",
                format!("data directory does not exist: {}", path_text(dir)),
                "Run `echoforge init` to create the data directory, default config and database.",
            ));
            false
        }
        Err(err) => {
            checks.push(check_failure(
                "data_directory",
                format!("data directory is not accessible: {err}"),
                "Check permissions for the data directory or choose another --data-dir.",
            ));
            false
        }
    };

    if directory_usable {
        checks.push(probe_writable(dir));
    } else {
        checks.push(check_skipped(
            "data_directory_writable",
            "write probe skipped because the data directory is not usable",
        ));
    }

    // Configuration: read and validate even if the directory is missing.
    if !cfg_path.is_file() {
        checks.push(check_failure(
            "configuration",
            format!("configuration file not found: {}", path_text(&cfg_path)),
            "Run `echoforge init` to create the data directory and default configuration.",
        ));
    } else {
        let config_result: Result<Config, String> = match std::fs::read_to_string(&cfg_path) {
            Ok(raw) => Config::from_toml_str(&raw)
                .map(|(config, _)| config)
                .map_err(|err| err.to_string()),
            Err(err) => Err(format!("could not read the file: {err}")),
        };
        match config_result {
            Ok(_) => checks.push(check_ok(
                "configuration",
                format!(
                    "configuration file parsed and validated: {}",
                    path_text(&cfg_path)
                ),
            )),
            Err(message) => checks.push(check_failure(
                "configuration",
                format!("{}: {message}", path_text(&cfg_path)),
                format!(
                    "Fix the reported setting in {} or move the file aside and run `echoforge init` to regenerate defaults. Existing database history is not touched.",
                    path_text(&cfg_path)
                ),
            )),
        }
    }

    // Database checks when the file exists. A broken database is reported,
    // never deleted or overwritten by doctor.
    let mut workspaces = None;
    if !db_file.is_file() {
        checks.push(check_failure(
            "database",
            format!("database file not found: {}", path_text(&db_file)),
            "Run `echoforge init` to create the database. No history exists in this data directory yet.",
        ));
    } else {
        match Database::open_existing(&db_file).await {
            Ok(db) => {
                database_checks(&db, &mut checks, &mut workspaces).await;
                db.close().await;
            }
            Err(err) => checks.push(check_failure(
                "database",
                format!("cannot open database: {err}"),
                "See docs/RECOVERY.md. If the file is corrupt, move it aside and run `echoforge init` for a fresh store; keep the old file in case you need to recover it.",
            )),
        }
    }

    match crate::observer_ops::inspect_lock(dir) {
        crate::observer_ops::LockState::Running(lock) => checks.push(check_ok(
            "observer",
            format!(
                "observer is running (pid {}, session {}, workspace {})",
                lock.pid, lock.session_id, lock.workspace_id
            ),
        )),
        crate::observer_ops::LockState::Stale(lock) => checks.push(check_warning(
            "observer",
            format!(
                "stale observer lock from pid {} (session {}); the process is not running",
                lock.pid, lock.session_id
            ),
            "Run `echoforge observe stop` to clear the stale lock file.",
        )),
        crate::observer_ops::LockState::Unreadable(reason) => checks.push(check_warning(
            "observer",
            format!("observer lock file is unreadable: {reason}"),
            "Run `echoforge observe stop` to clear the observer lock file.",
        )),
        crate::observer_ops::LockState::NotRunning => checks.push(check_ok(
            "observer",
            "no observer is running and no observer lock is present",
        )),
    }

    let summary = summarize(&checks);
    let status = overall_status(&summary);
    Ok(DoctorReport {
        status,
        data_dir: path_text(dir),
        data_dir_source: data_dir.source.label(),
        config_file: path_text(&cfg_path),
        database_path: path_text(&db_file),
        checks,
        summary,
        workspaces,
    })
}

/// Create and remove a uniquely named probe file to test directory writes.
fn probe_writable(dir: &Path) -> Check {
    let probe_path = dir.join(format!(
        ".echoforge-doctor-probe-{}-{}",
        std::process::id(),
        TimestampTag::new()
    ));
    let opened = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path);
    match opened {
        Ok(mut file) => {
            let write_result = std::io::Write::write_all(&mut file, b"echoforge doctor probe");
            drop(file);
            let remove_result = std::fs::remove_file(&probe_path);
            match (write_result, remove_result) {
                (Ok(()), Ok(())) => check_ok(
                    "data_directory_writable",
                    "write probe created, written and removed",
                ),
                (Ok(()), Err(err)) => check_warning(
                    "data_directory_writable",
                    format!(
                        "write probe succeeded but could not be removed: {err} ({})",
                        path_text(&probe_path)
                    ),
                    "Delete the leftover .echoforge-doctor-probe file manually.",
                ),
                (Err(err), _) => check_failure(
                    "data_directory_writable",
                    format!("cannot write a probe file in the data directory: {err}"),
                    "Check folder permissions and free space, or choose another --data-dir.",
                ),
            }
        }
        Err(err) => check_failure(
            "data_directory_writable",
            format!("cannot create a file in the data directory: {err}"),
            "Check folder permissions or choose another --data-dir.",
        ),
    }
}

/// A cheap unique tag for probe filenames without adding a dependency.
struct TimestampTag(u128);

impl TimestampTag {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        Self(nanos)
    }
}

impl std::fmt::Display for TimestampTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

async fn database_checks(
    db: &Database,
    checks: &mut Vec<Check>,
    workspaces: &mut Option<WorkspaceCounts>,
) {
    match db.integrity_check().await {
        Ok(messages) if messages == ["ok"] => checks.push(check_ok(
            "database_integrity",
            "PRAGMA integrity_check returned ok",
        )),
        Ok(messages) => checks.push(check_failure(
            "database_integrity",
            format!(
                "PRAGMA integrity_check reported problems: {}",
                bounded_join(&messages, 5)
            ),
            "Restore from a backup (docs/RECOVERY.md). Keep the damaged file for inspection; initialize a fresh store in another --data-dir if needed.",
        )),
        Err(err) => checks.push(check_failure(
            "database_integrity",
            format!("PRAGMA integrity_check failed: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match db.pragma_foreign_keys().await {
        Ok(1) => checks.push(check_ok("foreign_keys", "PRAGMA foreign_keys is on (1)")),
        Ok(other) => checks.push(check_failure(
            "foreign_keys",
            format!("PRAGMA foreign_keys is {other}; expected 1"),
            "This build enables foreign keys on every connection; report this as a bug.",
        )),
        Err(err) => checks.push(check_failure(
            "foreign_keys",
            format!("could not read PRAGMA foreign_keys: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match db.pragma_journal_mode().await {
        Ok(mode) if mode.eq_ignore_ascii_case("wal") => {
            checks.push(check_ok("journal_mode", "PRAGMA journal_mode is wal"));
        }
        Ok(mode) => checks.push(check_failure(
            "journal_mode",
            format!("PRAGMA journal_mode is '{mode}', expected 'wal'"),
            "The next write through ECHOFORGE enables WAL; if this persists, check that the data directory is on a local filesystem that supports WAL.",
        )),
        Err(err) => checks.push(check_failure(
            "journal_mode",
            format!("could not read PRAGMA journal_mode: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match db.data_model_version().await {
        Ok(version) if version == DATA_MODEL_VERSION.to_string() => {
            checks.push(check_ok(
                "data_model_version",
                format!("data model version {version} is supported"),
            ));
        }
        Ok(version) => checks.push(check_failure(
            "data_model_version",
            format!(
                "data model version {version} is not supported by this build (supports {DATA_MODEL_VERSION})"
            ),
            "Use a matching ECHOFORGE release; do not downgrade a database in place.",
        )),
        Err(err) => checks.push(check_failure(
            "data_model_version",
            format!("could not read data model version: {err}"),
            "The database may not be an ECHOFORGE database or may be damaged. See docs/RECOVERY.md.",
        )),
    }

    let expected = Database::available_migration_count();
    match db.applied_migration_count().await {
        Ok(applied) if applied as usize == expected => checks.push(check_ok(
            "migrations",
            format!("{applied} migration(s) applied; this build has {expected}"),
        )),
        Ok(applied) => checks.push(check_failure(
            "migrations",
            format!("{applied} of {expected} migration(s) applied"),
            "Run `echoforge init` to apply pending migrations. Existing history is kept.",
        )),
        Err(err) => checks.push(check_failure(
            "migrations",
            format!("could not read migration history: {err}"),
            "The database may not be an ECHOFORGE database or may be damaged. See docs/RECOVERY.md.",
        )),
    }

    match db.has_failed_migrations().await {
        Ok(false) => checks.push(check_ok(
            "migration_failures",
            "no failed migrations recorded",
        )),
        Ok(true) => checks.push(check_failure(
            "migration_failures",
            "one or more migrations are recorded as failed",
            "See docs/RECOVERY.md. Do not delete the database if you may need to recover history.",
        )),
        Err(err) => checks.push(check_failure(
            "migration_failures",
            format!("could not read migration status: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match db.foreign_key_check().await {
        Ok(violations) if violations.is_empty() => checks.push(check_ok(
            "foreign_key_integrity",
            "PRAGMA foreign_key_check found no violations",
        )),
        Ok(violations) => checks.push(check_failure(
            "foreign_key_integrity",
            format!(
                "PRAGMA foreign_key_check found {} violation(s): {}",
                violations.len(),
                bounded_join(&violations, 5)
            ),
            "Restore from a backup (docs/RECOVERY.md); this indicates corrupted references.",
        )),
        Err(err) => checks.push(check_failure(
            "foreign_key_integrity",
            format!("PRAGMA foreign_key_check failed: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }

    match workspace_counts(db).await {
        Ok(counts) => {
            checks.push(check_ok(
                "workspace_records",
                format!(
                    "{} workspace(s): {} active, {} paused; {} exclusion rule(s)",
                    counts.total, counts.active, counts.paused, counts.exclusion_rules
                ),
            ));
            *workspaces = Some(counts);
        }
        Err(err) => checks.push(check_failure(
            "workspace_records",
            format!("cannot count workspace records: {err}"),
            "See docs/RECOVERY.md.",
        )),
    }
}
