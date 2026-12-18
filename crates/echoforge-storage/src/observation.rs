//! Observation persistence (mesh: events, indexed files, checkpoints,
//! sessions, gaps and workspace exclusion rules) for migration 0002.

use crate::db::Database;
use crate::error::StorageError;
use echoforge_core::{Timestamp, WorkspaceId};
use serde::Serialize;
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};
use std::collections::BTreeMap;

/// Input for one event row.
#[derive(Debug, Clone)]
pub struct EventRecord {
    pub workspace_id: String,
    pub session_id: Option<String>,
    pub kind: String,
    pub source: String,
    pub relative_path: String,
    pub path_key: String,
    pub previous_relative_path: Option<String>,
    pub previous_path_key: Option<String>,
    pub occurred_at: Timestamp,
    pub recorded_at: Timestamp,
    pub entry_type: Option<String>,
    pub size_bytes: Option<i64>,
    pub modified_at_ns: Option<i64>,
    pub content_sha256: Option<String>,
    pub metadata_captured: bool,
}

/// Persisted event row (append-only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EventRow {
    pub event_order: i64,
    pub workspace_id: String,
    pub session_id: Option<String>,
    pub kind: String,
    pub source: String,
    pub relative_path: String,
    pub path_key: String,
    pub previous_relative_path: Option<String>,
    pub previous_path_key: Option<String>,
    pub occurred_at: Timestamp,
    pub recorded_at: Timestamp,
    pub entry_type: Option<String>,
    pub size_bytes: Option<i64>,
    pub modified_at_ns: Option<i64>,
    pub content_sha256: Option<String>,
    pub metadata_captured: bool,
}

/// One row of the last-indexed filesystem state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedFileRow {
    pub path_key: String,
    pub relative_path: String,
    pub entry_type: String,
    pub size_bytes: Option<i64>,
    pub modified_at_ns: Option<i64>,
    pub content_sha256: Option<String>,
    pub metadata_captured: bool,
    pub first_observed_at: Timestamp,
    pub last_observed_at: Timestamp,
}

/// Reconciliation checkpoint for one workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckpointRow {
    pub workspace_id: String,
    pub last_reconcile_started_at: Timestamp,
    pub last_reconcile_completed_at: Option<Timestamp>,
    pub last_reconcile_complete: bool,
    pub last_reconcile_reason: String,
    pub reconcile_needed: bool,
    pub last_scanned_entries: i64,
    pub last_changed_entries: i64,
    pub last_event_order: i64,
    pub updated_at: Timestamp,
}

/// Mutable observer session state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObserverSessionRow {
    pub session_id: String,
    pub workspace_id: String,
    pub pid: i64,
    pub status: String,
    pub started_at: Timestamp,
    pub heartbeat_at: Timestamp,
    pub stopped_at: Option<Timestamp>,
    pub stop_reason: Option<String>,
    pub queue_capacity: i64,
    pub events_recorded: i64,
    pub duplicates_suppressed: i64,
    pub excluded_events: i64,
    pub dropped_notifications: i64,
    pub reconcile_count: i64,
    pub last_reconcile_completed_at: Option<Timestamp>,
}

/// Cumulative session counters updated by the observer loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionCounters {
    pub events_recorded: i64,
    pub duplicates_suppressed: i64,
    pub excluded_events: i64,
    pub dropped_notifications: i64,
    pub reconcile_count: i64,
    pub last_reconcile_completed_at: Option<Timestamp>,
}

/// Input for one recorded observation gap.
#[derive(Debug, Clone)]
pub struct NewObservationGap {
    pub workspace_id: String,
    pub session_id: Option<String>,
    pub reason: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub dropped_count: i64,
    pub recovered_changes: i64,
    pub recovered_by_reconciliation: bool,
    pub detail: Option<String>,
}

/// Persisted observation gap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObservationGapRow {
    pub id: i64,
    pub workspace_id: String,
    pub session_id: Option<String>,
    pub reason: String,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    pub dropped_count: i64,
    pub recovered_changes: i64,
    pub recovered_by_reconciliation: bool,
    pub detail: Option<String>,
}

/// Explicit per-workspace exclusion rule stored in `workspace_excludes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExcludeRule {
    pub pattern: String,
    pub created_at: Timestamp,
}

fn bool_to_int(value: bool) -> i64 {
    if value {
        1
    } else {
        0
    }
}

fn int_to_bool(value: i64, column: &'static str) -> Result<bool, StorageError> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(StorageError::CorruptData {
            column,
            value: other.to_string(),
        }),
    }
}

fn ts(raw: &str, column: &'static str) -> Result<Timestamp, StorageError> {
    Timestamp::parse(raw).map_err(|_| StorageError::CorruptData {
        column,
        value: raw.to_string(),
    })
}

fn opt_ts(raw: Option<String>, column: &'static str) -> Result<Option<Timestamp>, StorageError> {
    raw.as_deref().map(|value| ts(value, column)).transpose()
}

fn row_to_event(row: SqliteRow) -> Result<EventRow, StorageError> {
    let occurred: String = row.try_get("occurred_at")?;
    let recorded: String = row.try_get("recorded_at")?;
    Ok(EventRow {
        event_order: row.try_get("event_order")?,
        workspace_id: row.try_get("workspace_id")?,
        session_id: row.try_get("session_id")?,
        kind: row.try_get("kind")?,
        source: row.try_get("source")?,
        relative_path: row.try_get("relative_path")?,
        path_key: row.try_get("path_key")?,
        previous_relative_path: row.try_get("previous_relative_path")?,
        previous_path_key: row.try_get("previous_path_key")?,
        occurred_at: ts(&occurred, "occurred_at")?,
        recorded_at: ts(&recorded, "recorded_at")?,
        entry_type: row.try_get("entry_type")?,
        size_bytes: row.try_get("size_bytes")?,
        modified_at_ns: row.try_get("modified_at_ns")?,
        content_sha256: row.try_get("content_sha256")?,
        metadata_captured: int_to_bool(row.try_get("metadata_captured")?, "metadata_captured")?,
    })
}

fn row_to_observed(row: SqliteRow) -> Result<ObservedFileRow, StorageError> {
    let first: String = row.try_get("first_observed_at")?;
    let last: String = row.try_get("last_observed_at")?;
    Ok(ObservedFileRow {
        path_key: row.try_get("path_key")?,
        relative_path: row.try_get("relative_path")?,
        entry_type: row.try_get("entry_type")?,
        size_bytes: row.try_get("size_bytes")?,
        modified_at_ns: row.try_get("modified_at_ns")?,
        content_sha256: row.try_get("content_sha256")?,
        metadata_captured: int_to_bool(row.try_get("metadata_captured")?, "metadata_captured")?,
        first_observed_at: ts(&first, "first_observed_at")?,
        last_observed_at: ts(&last, "last_observed_at")?,
    })
}

fn row_to_checkpoint(row: SqliteRow) -> Result<CheckpointRow, StorageError> {
    let started: String = row.try_get("last_reconcile_started_at")?;
    let completed: Option<String> = row.try_get("last_reconcile_completed_at")?;
    let updated: String = row.try_get("updated_at")?;
    Ok(CheckpointRow {
        workspace_id: row.try_get("workspace_id")?,
        last_reconcile_started_at: ts(&started, "last_reconcile_started_at")?,
        last_reconcile_completed_at: opt_ts(completed, "last_reconcile_completed_at")?,
        last_reconcile_complete: int_to_bool(
            row.try_get("last_reconcile_complete")?,
            "last_reconcile_complete",
        )?,
        last_reconcile_reason: row.try_get("last_reconcile_reason")?,
        reconcile_needed: int_to_bool(row.try_get("reconcile_needed")?, "reconcile_needed")?,
        last_scanned_entries: row.try_get("last_scanned_entries")?,
        last_changed_entries: row.try_get("last_changed_entries")?,
        last_event_order: row.try_get("last_event_order")?,
        updated_at: ts(&updated, "updated_at")?,
    })
}

fn row_to_session(row: SqliteRow) -> Result<ObserverSessionRow, StorageError> {
    let started: String = row.try_get("started_at")?;
    let heartbeat: String = row.try_get("heartbeat_at")?;
    let stopped: Option<String> = row.try_get("stopped_at")?;
    let last_reconcile: Option<String> = row.try_get("last_reconcile_completed_at")?;
    Ok(ObserverSessionRow {
        session_id: row.try_get("session_id")?,
        workspace_id: row.try_get("workspace_id")?,
        pid: row.try_get("pid")?,
        status: row.try_get("status")?,
        started_at: ts(&started, "started_at")?,
        heartbeat_at: ts(&heartbeat, "heartbeat_at")?,
        stopped_at: opt_ts(stopped, "stopped_at")?,
        stop_reason: row.try_get("stop_reason")?,
        queue_capacity: row.try_get("queue_capacity")?,
        events_recorded: row.try_get("events_recorded")?,
        duplicates_suppressed: row.try_get("duplicates_suppressed")?,
        excluded_events: row.try_get("excluded_events")?,
        dropped_notifications: row.try_get("dropped_notifications")?,
        reconcile_count: row.try_get("reconcile_count")?,
        last_reconcile_completed_at: opt_ts(last_reconcile, "last_reconcile_completed_at")?,
    })
}

fn row_to_gap(row: SqliteRow) -> Result<ObservationGapRow, StorageError> {
    let started: String = row.try_get("started_at")?;
    let ended: Option<String> = row.try_get("ended_at")?;
    Ok(ObservationGapRow {
        id: row.try_get("id")?,
        workspace_id: row.try_get("workspace_id")?,
        session_id: row.try_get("session_id")?,
        reason: row.try_get("reason")?,
        started_at: ts(&started, "started_at")?,
        ended_at: opt_ts(ended, "ended_at")?,
        dropped_count: row.try_get("dropped_count")?,
        recovered_changes: row.try_get("recovered_changes")?,
        recovered_by_reconciliation: int_to_bool(
            row.try_get("recovered_by_reconciliation")?,
            "recovered_by_reconciliation",
        )?,
        detail: row.try_get("detail")?,
    })
}

const SELECT_SESSION: &str = "SELECT session_id, workspace_id, pid, status, started_at, heartbeat_at, \
    stopped_at, stop_reason, queue_capacity, events_recorded, duplicates_suppressed, excluded_events, \
    dropped_notifications, reconcile_count, last_reconcile_completed_at FROM observer_sessions";

const SELECT_CHECKPOINT: &str = "SELECT workspace_id, last_reconcile_started_at, \
    last_reconcile_completed_at, last_reconcile_complete, last_reconcile_reason, reconcile_needed, \
    last_scanned_entries, last_changed_entries, last_event_order, updated_at FROM observation_checkpoints";

const SELECT_GAP: &str = "SELECT id, workspace_id, session_id, reason, started_at, ended_at, \
    dropped_count, recovered_changes, recovered_by_reconciliation, detail FROM observation_gaps";

/// SQL for all M2 observation tables.
pub struct ObservationRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> ObservationRepository<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { pool: db.pool() }
    }

    /// Insert events, upsert indexed files and delete removed index rows in
    /// one transaction. Returns the assigned `event_order` values.
    pub async fn apply_state_changes(
        &self,
        workspace_id: &WorkspaceId,
        events: &[EventRecord],
        upserts: &[ObservedFileRow],
        delete_path_keys: &[String],
    ) -> Result<Vec<i64>, StorageError> {
        let mut tx = self.pool.begin().await?;
        let mut orders = Vec::with_capacity(events.len());
        for event in events {
            let result = sqlx::query(
                "INSERT INTO events (workspace_id, session_id, kind, source, relative_path, path_key, \
                 previous_relative_path, previous_path_key, occurred_at, recorded_at, entry_type, \
                 size_bytes, modified_at_ns, content_sha256, metadata_captured) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )
            .bind(event.workspace_id.as_str())
            .bind(event.session_id.as_deref())
            .bind(&event.kind)
            .bind(&event.source)
            .bind(&event.relative_path)
            .bind(&event.path_key)
            .bind(event.previous_relative_path.as_deref())
            .bind(event.previous_path_key.as_deref())
            .bind(event.occurred_at.to_rfc3339())
            .bind(event.recorded_at.to_rfc3339())
            .bind(event.entry_type.as_deref())
            .bind(event.size_bytes)
            .bind(event.modified_at_ns)
            .bind(event.content_sha256.as_deref())
            .bind(bool_to_int(event.metadata_captured))
            .execute(&mut *tx)
            .await?;
            orders.push(result.last_insert_rowid());
        }
        for row in upserts {
            sqlx::query(
                "INSERT INTO observed_files (workspace_id, path_key, relative_path, entry_type, size_bytes, \
                 modified_at_ns, content_sha256, metadata_captured, first_observed_at, last_observed_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
                 ON CONFLICT(workspace_id, path_key) DO UPDATE SET \
                 relative_path = excluded.relative_path, entry_type = excluded.entry_type, \
                 size_bytes = excluded.size_bytes, modified_at_ns = excluded.modified_at_ns, \
                 content_sha256 = excluded.content_sha256, metadata_captured = excluded.metadata_captured, \
                 last_observed_at = excluded.last_observed_at",
            )
            .bind(workspace_id.as_str())
            .bind(&row.path_key)
            .bind(&row.relative_path)
            .bind(&row.entry_type)
            .bind(row.size_bytes)
            .bind(row.modified_at_ns)
            .bind(row.content_sha256.as_deref())
            .bind(bool_to_int(row.metadata_captured))
            .bind(row.first_observed_at.to_rfc3339())
            .bind(row.last_observed_at.to_rfc3339())
            .execute(&mut *tx)
            .await?;
        }
        for key in delete_path_keys {
            sqlx::query("DELETE FROM observed_files WHERE workspace_id = ?1 AND path_key = ?2")
                .bind(workspace_id.as_str())
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(orders)
    }

    pub async fn load_observed(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<BTreeMap<String, ObservedFileRow>, StorageError> {
        let rows = sqlx::query(
            "SELECT path_key, relative_path, entry_type, size_bytes, modified_at_ns, content_sha256, \
             metadata_captured, first_observed_at, last_observed_at FROM observed_files \
             WHERE workspace_id = ?1 ORDER BY path_key ASC",
        )
        .bind(workspace_id.as_str())
        .fetch_all(self.pool)
        .await?;
        let mut map = BTreeMap::new();
        for row in rows {
            let parsed = row_to_observed(row)?;
            map.insert(parsed.path_key.clone(), parsed);
        }
        Ok(map)
    }

    pub async fn get_checkpoint(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Option<CheckpointRow>, StorageError> {
        let query = format!("{SELECT_CHECKPOINT} WHERE workspace_id = ?1");
        let row = sqlx::query(&query)
            .bind(workspace_id.as_str())
            .fetch_optional(self.pool)
            .await?;
        row.map(row_to_checkpoint).transpose()
    }

    pub async fn save_checkpoint(&self, row: &CheckpointRow) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO observation_checkpoints (workspace_id, last_reconcile_started_at, \
             last_reconcile_completed_at, last_reconcile_complete, last_reconcile_reason, \
             reconcile_needed, last_scanned_entries, last_changed_entries, last_event_order, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
             ON CONFLICT(workspace_id) DO UPDATE SET \
             last_reconcile_started_at = excluded.last_reconcile_started_at, \
             last_reconcile_completed_at = excluded.last_reconcile_completed_at, \
             last_reconcile_complete = excluded.last_reconcile_complete, \
             last_reconcile_reason = excluded.last_reconcile_reason, \
             reconcile_needed = excluded.reconcile_needed, \
             last_scanned_entries = excluded.last_scanned_entries, \
             last_changed_entries = excluded.last_changed_entries, \
             last_event_order = excluded.last_event_order, updated_at = excluded.updated_at",
        )
        .bind(&row.workspace_id)
        .bind(row.last_reconcile_started_at.to_rfc3339())
        .bind(row.last_reconcile_completed_at.map(|value| value.to_rfc3339()))
        .bind(bool_to_int(row.last_reconcile_complete))
        .bind(&row.last_reconcile_reason)
        .bind(bool_to_int(row.reconcile_needed))
        .bind(row.last_scanned_entries)
        .bind(row.last_changed_entries)
        .bind(row.last_event_order)
        .bind(row.updated_at.to_rfc3339())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    pub async fn mark_reconcile_needed(
        &self,
        workspace_id: &WorkspaceId,
        now: Timestamp,
    ) -> Result<u64, StorageError> {
        let result = sqlx::query(
            "UPDATE observation_checkpoints SET reconcile_needed = 1, updated_at = ?2 \
             WHERE workspace_id = ?1",
        )
        .bind(workspace_id.as_str())
        .bind(now.to_rfc3339())
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn update_checkpoint_event_order(
        &self,
        workspace_id: &WorkspaceId,
        event_order: i64,
        now: Timestamp,
    ) -> Result<(), StorageError> {
        sqlx::query(
            "UPDATE observation_checkpoints SET last_event_order = MAX(last_event_order, ?2), \
             updated_at = ?3 WHERE workspace_id = ?1",
        )
        .bind(workspace_id.as_str())
        .bind(event_order)
        .bind(now.to_rfc3339())
        .execute(self.pool)
        .await?;
        Ok(())
    }

    pub async fn insert_session(&self, session: &ObserverSessionRow) -> Result<(), StorageError> {
        sqlx::query(
            "INSERT INTO observer_sessions (session_id, workspace_id, pid, status, started_at, \
             heartbeat_at, stopped_at, stop_reason, queue_capacity, events_recorded, duplicates_suppressed, \
             excluded_events, dropped_notifications, reconcile_count, last_reconcile_completed_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        )
        .bind(&session.session_id)
        .bind(&session.workspace_id)
        .bind(session.pid)
        .bind(&session.status)
        .bind(session.started_at.to_rfc3339())
        .bind(session.heartbeat_at.to_rfc3339())
        .bind(session.stopped_at.map(|value| value.to_rfc3339()))
        .bind(session.stop_reason.as_deref())
        .bind(session.queue_capacity)
        .bind(session.events_recorded)
        .bind(session.duplicates_suppressed)
        .bind(session.excluded_events)
        .bind(session.dropped_notifications)
        .bind(session.reconcile_count)
        .bind(session.last_reconcile_completed_at.map(|value| value.to_rfc3339()))
        .execute(self.pool)
        .await?;
        Ok(())
    }

    pub async fn update_session_progress(
        &self,
        session_id: &str,
        heartbeat_at: Timestamp,
        counters: &SessionCounters,
    ) -> Result<u64, StorageError> {
        let result = sqlx::query(
            "UPDATE observer_sessions SET heartbeat_at = ?2, events_recorded = ?3, \
             duplicates_suppressed = ?4, excluded_events = ?5, dropped_notifications = ?6, \
             reconcile_count = ?7, last_reconcile_completed_at = ?8 \
             WHERE session_id = ?1 AND status = 'running'",
        )
        .bind(session_id)
        .bind(heartbeat_at.to_rfc3339())
        .bind(counters.events_recorded)
        .bind(counters.duplicates_suppressed)
        .bind(counters.excluded_events)
        .bind(counters.dropped_notifications)
        .bind(counters.reconcile_count)
        .bind(
            counters
                .last_reconcile_completed_at
                .map(|value| value.to_rfc3339()),
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn finish_session(
        &self,
        session_id: &str,
        status: &str,
        stopped_at: Timestamp,
        stop_reason: &str,
        counters: &SessionCounters,
    ) -> Result<u64, StorageError> {
        let result = sqlx::query(
            "UPDATE observer_sessions SET status = ?2, stopped_at = ?3, stop_reason = ?4, \
             heartbeat_at = ?3, events_recorded = ?5, duplicates_suppressed = ?6, \
             excluded_events = ?7, dropped_notifications = ?8, reconcile_count = ?9, \
             last_reconcile_completed_at = ?10 WHERE session_id = ?1",
        )
        .bind(session_id)
        .bind(status)
        .bind(stopped_at.to_rfc3339())
        .bind(stop_reason)
        .bind(counters.events_recorded)
        .bind(counters.duplicates_suppressed)
        .bind(counters.excluded_events)
        .bind(counters.dropped_notifications)
        .bind(counters.reconcile_count)
        .bind(
            counters
                .last_reconcile_completed_at
                .map(|value| value.to_rfc3339()),
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn mark_running_sessions_failed(
        &self,
        workspace_id: Option<&WorkspaceId>,
        stopped_at: Timestamp,
        reason: &str,
    ) -> Result<u64, StorageError> {
        let result = match workspace_id {
            Some(id) => {
                sqlx::query(
                    "UPDATE observer_sessions SET status = 'failed', stopped_at = ?2, \
                     stop_reason = ?3, heartbeat_at = ?2 WHERE status = 'running' AND workspace_id = ?1",
                )
                .bind(id.as_str())
                .bind(stopped_at.to_rfc3339())
                .bind(reason)
                .execute(self.pool)
                .await?
            }
            None => {
                sqlx::query(
                    "UPDATE observer_sessions SET status = 'failed', stopped_at = ?1, \
                     stop_reason = ?2, heartbeat_at = ?1 WHERE status = 'running'",
                )
                .bind(stopped_at.to_rfc3339())
                .bind(reason)
                .execute(self.pool)
                .await?
            }
        };
        Ok(result.rows_affected())
    }

    pub async fn running_session(&self) -> Result<Option<ObserverSessionRow>, StorageError> {
        let query = format!("{SELECT_SESSION} WHERE status = 'running' LIMIT 1");
        let row = sqlx::query(&query).fetch_optional(self.pool).await?;
        row.map(row_to_session).transpose()
    }

    pub async fn latest_session(&self) -> Result<Option<ObserverSessionRow>, StorageError> {
        let query = format!("{SELECT_SESSION} ORDER BY started_at DESC, session_id DESC LIMIT 1");
        let row = sqlx::query(&query).fetch_optional(self.pool).await?;
        row.map(row_to_session).transpose()
    }

    pub async fn get_session(
        &self,
        session_id: &str,
    ) -> Result<Option<ObserverSessionRow>, StorageError> {
        let query = format!("{SELECT_SESSION} WHERE session_id = ?1");
        let row = sqlx::query(&query)
            .bind(session_id)
            .fetch_optional(self.pool)
            .await?;
        row.map(row_to_session).transpose()
    }

    pub async fn insert_gap(&self, gap: &NewObservationGap) -> Result<i64, StorageError> {
        let result = sqlx::query(
            "INSERT INTO observation_gaps (workspace_id, session_id, reason, started_at, ended_at, \
             dropped_count, recovered_changes, recovered_by_reconciliation, detail) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(&gap.workspace_id)
        .bind(gap.session_id.as_deref())
        .bind(&gap.reason)
        .bind(gap.started_at.to_rfc3339())
        .bind(gap.ended_at.map(|value| value.to_rfc3339()))
        .bind(gap.dropped_count)
        .bind(gap.recovered_changes)
        .bind(bool_to_int(gap.recovered_by_reconciliation))
        .bind(gap.detail.as_deref())
        .execute(self.pool)
        .await?;
        Ok(result.last_insert_rowid())
    }

    pub async fn recover_gap(
        &self,
        gap_id: i64,
        ended_at: Timestamp,
        recovered_changes: i64,
    ) -> Result<bool, StorageError> {
        let result = sqlx::query(
            "UPDATE observation_gaps SET ended_at = ?2, recovered_changes = recovered_changes + ?3, \
             recovered_by_reconciliation = 1 WHERE id = ?1 AND ended_at IS NULL",
        )
        .bind(gap_id)
        .bind(ended_at.to_rfc3339())
        .bind(recovered_changes)
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    pub async fn recover_open_gaps(
        &self,
        workspace_id: &WorkspaceId,
        reason: &str,
        ended_at: Timestamp,
        recovered_changes: i64,
    ) -> Result<u64, StorageError> {
        let result = sqlx::query(
            "UPDATE observation_gaps SET ended_at = ?3, recovered_changes = recovered_changes + ?4, \
             recovered_by_reconciliation = 1 WHERE workspace_id = ?1 AND reason = ?2 AND ended_at IS NULL",
        )
        .bind(workspace_id.as_str())
        .bind(reason)
        .bind(ended_at.to_rfc3339())
        .bind(recovered_changes)
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn open_gap_count(&self, workspace_id: &WorkspaceId) -> Result<i64, StorageError> {
        let row = sqlx::query(
            "SELECT COUNT(*) AS n FROM observation_gaps WHERE workspace_id = ?1 AND ended_at IS NULL",
        )
        .bind(workspace_id.as_str())
        .fetch_one(self.pool)
        .await?;
        Ok(row.try_get("n")?)
    }

    pub async fn gap_count(&self, workspace_id: &WorkspaceId) -> Result<i64, StorageError> {
        let row = sqlx::query("SELECT COUNT(*) AS n FROM observation_gaps WHERE workspace_id = ?1")
            .bind(workspace_id.as_str())
            .fetch_one(self.pool)
            .await?;
        Ok(row.try_get("n")?)
    }

    pub async fn latest_gap(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Option<ObservationGapRow>, StorageError> {
        let query = format!("{SELECT_GAP} WHERE workspace_id = ?1 ORDER BY id DESC LIMIT 1");
        let row = sqlx::query(&query)
            .bind(workspace_id.as_str())
            .fetch_optional(self.pool)
            .await?;
        row.map(row_to_gap).transpose()
    }

    pub async fn count_events(&self, workspace_id: &WorkspaceId) -> Result<i64, StorageError> {
        let row = sqlx::query("SELECT COUNT(*) AS n FROM events WHERE workspace_id = ?1")
            .bind(workspace_id.as_str())
            .fetch_one(self.pool)
            .await?;
        Ok(row.try_get("n")?)
    }

    pub async fn count_observed_entries(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<i64, StorageError> {
        let row = sqlx::query("SELECT COUNT(*) AS n FROM observed_files WHERE workspace_id = ?1")
            .bind(workspace_id.as_str())
            .fetch_one(self.pool)
            .await?;
        Ok(row.try_get("n")?)
    }

    /// All events for one workspace in monotonic `event_order`.
    pub async fn list_events(
        &self,
        workspace_id: &WorkspaceId,
    ) -> Result<Vec<EventRow>, StorageError> {
        let rows = sqlx::query(
            "SELECT event_order, workspace_id, session_id, kind, source, relative_path, path_key, \
             previous_relative_path, previous_path_key, occurred_at, recorded_at, entry_type, \
             size_bytes, modified_at_ns, content_sha256, metadata_captured FROM events \
             WHERE workspace_id = ?1 ORDER BY event_order ASC",
        )
        .bind(workspace_id.as_str())
        .fetch_all(self.pool)
        .await?;
        rows.into_iter().map(row_to_event).collect()
    }
}

/// Explicit workspace exclusion rule persistence (`workspace_excludes`).
pub struct ExcludeRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> ExcludeRepository<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { pool: db.pool() }
    }

    pub async fn list(&self, workspace_id: &WorkspaceId) -> Result<Vec<ExcludeRule>, StorageError> {
        let rows = sqlx::query(
            "SELECT pattern, created_at FROM workspace_excludes WHERE workspace_id = ?1 \
             ORDER BY created_at ASC, id ASC",
        )
        .bind(workspace_id.as_str())
        .fetch_all(self.pool)
        .await?;
        let mut rules = Vec::with_capacity(rows.len());
        for row in rows {
            let created: String = row.try_get("created_at")?;
            rules.push(ExcludeRule {
                pattern: row.try_get("pattern")?,
                created_at: ts(&created, "created_at")?,
            });
        }
        Ok(rules)
    }

    pub async fn add(
        &self,
        workspace_id: &WorkspaceId,
        pattern: &str,
        now: Timestamp,
    ) -> Result<(), StorageError> {
        let result = sqlx::query(
            "INSERT INTO workspace_excludes (workspace_id, pattern, created_at) VALUES (?1, ?2, ?3)",
        )
        .bind(workspace_id.as_str())
        .bind(pattern)
        .bind(now.to_rfc3339())
        .execute(self.pool)
        .await;
        match result {
            Ok(_) => Ok(()),
            Err(err) => {
                let unique = match &err {
                    sqlx::Error::Database(db_err) => db_err.is_unique_violation(),
                    _ => false,
                };
                if unique {
                    Err(StorageError::DuplicateExcludeRule {
                        pattern: pattern.to_string(),
                    })
                } else {
                    Err(StorageError::Database(err))
                }
            }
        }
    }

    pub async fn remove(
        &self,
        workspace_id: &WorkspaceId,
        pattern: &str,
    ) -> Result<bool, StorageError> {
        let result =
            sqlx::query("DELETE FROM workspace_excludes WHERE workspace_id = ?1 AND pattern = ?2")
                .bind(workspace_id.as_str())
                .bind(pattern)
                .execute(self.pool)
                .await?;
        Ok(result.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WorkspaceRepository;
    use echoforge_core::{normalize_identity_key, ObservationScope, Workspace, WorkspacePath};
    use std::path::PathBuf;

    async fn open_temp() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_and_migrate(&dir.path().join("test.db"))
            .await
            .unwrap();
        (dir, db)
    }

    async fn workspace(db: &Database, name: &str, synthetic_path: &str) -> Workspace {
        let path = WorkspacePath::from_stored(
            PathBuf::from(synthetic_path),
            PathBuf::from(synthetic_path),
            normalize_identity_key(synthetic_path, cfg!(windows)),
        );
        let ws = Workspace::enroll(
            WorkspaceId::generate(),
            name.to_string(),
            path,
            ObservationScope::default(),
            Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
        );
        WorkspaceRepository::new(db).insert(&ws).await.unwrap();
        ws
    }

    fn now(raw: &str) -> Timestamp {
        Timestamp::parse(raw).unwrap()
    }

    fn sample_event(ws: &Workspace, kind: &str, rel: &str) -> EventRecord {
        EventRecord {
            workspace_id: ws.id.to_string(),
            session_id: None,
            kind: kind.to_string(),
            source: "reconciliation".to_string(),
            relative_path: rel.to_string(),
            path_key: normalize_identity_key(rel, cfg!(windows)),
            previous_relative_path: None,
            previous_path_key: None,
            occurred_at: now("2026-12-18T01:00:00Z"),
            recorded_at: now("2026-12-18T01:00:01Z"),
            entry_type: Some("file".to_string()),
            size_bytes: Some(3),
            modified_at_ns: Some(10),
            content_sha256: None,
            metadata_captured: true,
        }
    }

    #[tokio::test]
    async fn migration_0002_adds_observation_tables_and_version_2() {
        let (_dir, db) = open_temp().await;
        assert_eq!(db.data_model_version().await.unwrap(), "2");
        assert_eq!(
            db.applied_migration_count().await.unwrap() as usize,
            Database::available_migration_count()
        );
        for table in [
            "observer_sessions",
            "events",
            "observed_files",
            "observation_checkpoints",
            "observation_gaps",
        ] {
            let row = sqlx::query(
                "SELECT COUNT(*) AS n FROM sqlite_master WHERE type = 'table' AND name = ?1",
            )
            .bind(table)
            .fetch_one(db.pool())
            .await
            .unwrap();
            let count: i64 = row.try_get("n").unwrap();
            assert_eq!(count, 1, "missing table {table}");
        }
        assert_eq!(db.integrity_check().await.unwrap(), vec!["ok"]);
        db.close().await;
    }

    #[tokio::test]
    async fn events_state_checkpoint_and_gaps_round_trip() {
        let (_dir, db) = open_temp().await;
        let ws = workspace(&db, "Alpha", "/synthetic/alpha").await;
        let repo = ObservationRepository::new(&db);
        let session = ObserverSessionRow {
            session_id: "obs_00000000000000000000000000000001".to_string(),
            workspace_id: ws.id.to_string(),
            pid: 42,
            status: "running".to_string(),
            started_at: now("2026-12-18T01:00:00Z"),
            heartbeat_at: now("2026-12-18T01:00:00Z"),
            stopped_at: None,
            stop_reason: None,
            queue_capacity: 4096,
            events_recorded: 0,
            duplicates_suppressed: 0,
            excluded_events: 0,
            dropped_notifications: 0,
            reconcile_count: 0,
            last_reconcile_completed_at: None,
        };
        repo.insert_session(&session).await.unwrap();
        assert_eq!(
            repo.running_session().await.unwrap().unwrap().session_id,
            session.session_id
        );
        // A second running session is refused by the partial unique index.
        let mut second = session.clone();
        second.session_id = "obs_00000000000000000000000000000002".to_string();
        assert!(repo.insert_session(&second).await.is_err());

        let mut event = sample_event(&ws, "created", "src/a.txt");
        event.session_id = Some(session.session_id.clone());
        let upsert = ObservedFileRow {
            path_key: event.path_key.clone(),
            relative_path: event.relative_path.clone(),
            entry_type: "file".to_string(),
            size_bytes: Some(3),
            modified_at_ns: Some(10),
            content_sha256: None,
            metadata_captured: true,
            first_observed_at: now("2026-12-18T01:00:00Z"),
            last_observed_at: now("2026-12-18T01:00:00Z"),
        };
        let orders = repo
            .apply_state_changes(&ws.id, &[event.clone()], &[upsert], &[])
            .await
            .unwrap();
        assert_eq!(orders.len(), 1);
        assert!(orders[0] > 0);
        let events = repo.list_events(&ws.id).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "created");
        assert_eq!(events[0].source, "reconciliation");
        assert_eq!(repo.load_observed(&ws.id).await.unwrap().len(), 1);
        assert_eq!(repo.count_events(&ws.id).await.unwrap(), 1);

        let checkpoint = CheckpointRow {
            workspace_id: ws.id.to_string(),
            last_reconcile_started_at: now("2026-12-18T01:00:00Z"),
            last_reconcile_completed_at: Some(now("2026-12-18T01:00:01Z")),
            last_reconcile_complete: true,
            last_reconcile_reason: "startup".to_string(),
            reconcile_needed: false,
            last_scanned_entries: 1,
            last_changed_entries: 0,
            last_event_order: orders[0],
            updated_at: now("2026-12-18T01:00:01Z"),
        };
        repo.save_checkpoint(&checkpoint).await.unwrap();
        assert_eq!(
            repo.get_checkpoint(&ws.id).await.unwrap().unwrap(),
            checkpoint
        );
        repo.mark_reconcile_needed(&ws.id, now("2026-12-18T01:00:02Z"))
            .await
            .unwrap();
        assert!(
            repo.get_checkpoint(&ws.id)
                .await
                .unwrap()
                .unwrap()
                .reconcile_needed
        );
        repo.update_checkpoint_event_order(&ws.id, orders[0] + 5, now("2026-12-18T01:00:03Z"))
            .await
            .unwrap();
        assert_eq!(
            repo.get_checkpoint(&ws.id)
                .await
                .unwrap()
                .unwrap()
                .last_event_order,
            orders[0] + 5
        );

        let gap_id = repo
            .insert_gap(&NewObservationGap {
                workspace_id: ws.id.to_string(),
                session_id: Some(session.session_id.clone()),
                reason: "queue_overflow".to_string(),
                started_at: now("2026-12-18T01:00:04Z"),
                ended_at: None,
                dropped_count: 7,
                recovered_changes: 0,
                recovered_by_reconciliation: false,
                detail: Some("queue full".to_string()),
            })
            .await
            .unwrap();
        assert_eq!(repo.open_gap_count(&ws.id).await.unwrap(), 1);
        assert!(repo
            .recover_gap(gap_id, now("2026-12-18T01:00:05Z"), 2)
            .await
            .unwrap());
        let gap = repo.latest_gap(&ws.id).await.unwrap().unwrap();
        assert!(gap.recovered_by_reconciliation);
        assert_eq!(gap.recovered_changes, 2);
        assert_eq!(repo.open_gap_count(&ws.id).await.unwrap(), 0);
        assert_eq!(repo.gap_count(&ws.id).await.unwrap(), 1);

        let counters = SessionCounters {
            events_recorded: 1,
            duplicates_suppressed: 2,
            excluded_events: 3,
            dropped_notifications: 7,
            reconcile_count: 1,
            last_reconcile_completed_at: Some(now("2026-12-18T01:00:05Z")),
        };
        repo.update_session_progress(&session.session_id, now("2026-12-18T01:00:06Z"), &counters)
            .await
            .unwrap();
        assert!(
            repo.finish_session(
                &session.session_id,
                "stopped",
                now("2026-12-18T01:00:07Z"),
                "stop_requested",
                &counters
            )
            .await
            .unwrap()
                == 1
        );
        let finished = repo
            .get_session(&session.session_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(finished.status, "stopped");
        assert_eq!(finished.events_recorded, 1);
        assert_eq!(finished.stop_reason.as_deref(), Some("stop_requested"));
        assert!(repo.running_session().await.unwrap().is_none());
        db.close().await;
    }

    #[tokio::test]
    async fn forgetting_workspace_cascades_observation_rows_and_removes_rules() {
        let (_dir, db) = open_temp().await;
        let ws = workspace(&db, "Alpha", "/synthetic/alpha").await;
        let repo = ObservationRepository::new(&db);
        let excludes = ExcludeRepository::new(&db);
        excludes
            .add(&ws.id, "*.tmp", now("2026-12-18T00:00:01Z"))
            .await
            .unwrap();
        let err = excludes
            .add(&ws.id, "*.tmp", now("2026-12-18T00:00:02Z"))
            .await
            .unwrap_err();
        assert!(
            matches!(err, StorageError::DuplicateExcludeRule { .. }),
            "{err}"
        );
        assert_eq!(excludes.list(&ws.id).await.unwrap().len(), 1);
        let session = ObserverSessionRow {
            session_id: "obs_00000000000000000000000000000003".to_string(),
            workspace_id: ws.id.to_string(),
            pid: 42,
            status: "running".to_string(),
            started_at: now("2026-12-18T01:00:00Z"),
            heartbeat_at: now("2026-12-18T01:00:00Z"),
            stopped_at: None,
            stop_reason: None,
            queue_capacity: 64,
            events_recorded: 0,
            duplicates_suppressed: 0,
            excluded_events: 0,
            dropped_notifications: 0,
            reconcile_count: 0,
            last_reconcile_completed_at: None,
        };
        repo.insert_session(&session).await.unwrap();
        let mut event = sample_event(&ws, "created", "a.txt");
        event.session_id = Some(session.session_id.clone());
        repo.apply_state_changes(&ws.id, &[event], &[], &[])
            .await
            .unwrap();
        repo.insert_gap(&NewObservationGap {
            workspace_id: ws.id.to_string(),
            session_id: Some(session.session_id.clone()),
            reason: "scan_incomplete".to_string(),
            started_at: now("2026-12-18T01:00:00Z"),
            ended_at: None,
            dropped_count: 0,
            recovered_changes: 0,
            recovered_by_reconciliation: false,
            detail: None,
        })
        .await
        .unwrap();

        let outcome = WorkspaceRepository::new(&db)
            .forget(&ws.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.exclusions_removed, 1);
        assert_eq!(repo.count_events(&ws.id).await.unwrap(), 0);
        assert!(repo.load_observed(&ws.id).await.unwrap().is_empty());
        assert!(repo.latest_session().await.unwrap().is_none());
        assert_eq!(repo.gap_count(&ws.id).await.unwrap(), 0);
        assert!(excludes.list(&ws.id).await.unwrap().is_empty());
        db.close().await;
    }

    #[tokio::test]
    async fn exclude_rules_add_list_remove() {
        let (_dir, db) = open_temp().await;
        let ws = workspace(&db, "Alpha", "/synthetic/alpha").await;
        let excludes = ExcludeRepository::new(&db);
        assert!(excludes.list(&ws.id).await.unwrap().is_empty());
        excludes
            .add(&ws.id, "*.log", now("2026-12-18T00:00:01Z"))
            .await
            .unwrap();
        excludes
            .add(&ws.id, "tmp/", now("2026-12-18T00:00:02Z"))
            .await
            .unwrap();
        let list = excludes.list(&ws.id).await.unwrap();
        assert_eq!(
            list.iter()
                .map(|rule| rule.pattern.as_str())
                .collect::<Vec<_>>(),
            ["*.log", "tmp/"]
        );
        assert!(excludes.remove(&ws.id, "*.log").await.unwrap());
        assert!(!excludes.remove(&ws.id, "*.log").await.unwrap());
        assert_eq!(excludes.list(&ws.id).await.unwrap().len(), 1);
        db.close().await;
    }
}
