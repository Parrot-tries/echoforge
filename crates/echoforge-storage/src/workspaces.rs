//! Workspace repository: SQL for enrollment records.
//!
//! Forgetting a workspace deletes its ECHOFORGE records (and cascades to
//! workspace exclusions). It never opens, deletes or modifies files inside
//! the enrolled directory.

use crate::db::Database;
use crate::error::StorageError;
use echoforge_core::{
    normalize_name_key, ObservationScope, Timestamp, Workspace, WorkspaceId, WorkspacePath,
    WorkspaceStatus,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqlitePool};
use std::path::{Path, PathBuf};

const SELECT_WORKSPACE: &str =
    "SELECT id, name, name_key, display_path, canonical_path, path_key, \
     status, consent_granted_at, observe_events, observe_metadata, content_hash, \
     created_at, updated_at, paused_at FROM workspaces";

/// Result of forgetting one workspace.
#[derive(Debug, Clone)]
pub struct ForgetOutcome {
    /// The workspace record that was removed.
    pub workspace: Workspace,
    /// Number of exclusion rules removed with it (cascade).
    pub exclusions_removed: i64,
}

/// Workspace persistence operations.
pub struct WorkspaceRepository<'a> {
    pool: &'a SqlitePool,
}

impl<'a> WorkspaceRepository<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { pool: db.pool() }
    }

    /// Insert a new workspace. Unique violations are mapped to
    /// [`StorageError::DuplicatePath`] or [`StorageError::DuplicateName`] with
    /// the existing workspace ID, so the CLI can explain the conflict.
    pub async fn insert(&self, workspace: &Workspace) -> Result<(), StorageError> {
        let result = sqlx::query(
            "INSERT INTO workspaces (id, name, name_key, display_path, canonical_path, path_key, \
             status, consent_granted_at, observe_events, observe_metadata, content_hash, \
             created_at, updated_at, paused_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        )
        .bind(workspace.id.as_str())
        .bind(&workspace.name)
        .bind(normalize_name_key(&workspace.name))
        .bind(path_text(workspace.path.display(), "display_path")?)
        .bind(path_text(workspace.path.canonical(), "canonical_path")?)
        .bind(workspace.path.identity_key())
        .bind(workspace.status.as_str())
        .bind(workspace.consent_granted_at.to_rfc3339())
        .bind(bool_to_int(workspace.scope.filesystem_events))
        .bind(bool_to_int(workspace.scope.metadata))
        .bind(bool_to_int(workspace.scope.content_hash))
        .bind(workspace.created_at.to_rfc3339())
        .bind(workspace.updated_at.to_rfc3339())
        .bind(workspace.paused_at.map(|time| time.to_rfc3339()))
        .execute(self.pool)
        .await;

        match result {
            Ok(_) => Ok(()),
            Err(err) => Err(self.map_insert_error(err, workspace).await),
        }
    }

    /// All workspaces, oldest enrollment first, with ID as a deterministic
    /// tie-breaker.
    pub async fn list(&self) -> Result<Vec<Workspace>, StorageError> {
        let query = format!("{SELECT_WORKSPACE} ORDER BY created_at ASC, id ASC");
        let rows = sqlx::query(&query).fetch_all(self.pool).await?;
        rows.into_iter().map(row_to_workspace).collect()
    }

    /// Find a workspace by its exact ID.
    pub async fn get(&self, id: &WorkspaceId) -> Result<Option<Workspace>, StorageError> {
        let query = format!("{SELECT_WORKSPACE} WHERE id = ?1");
        let row = sqlx::query(&query)
            .bind(id.as_str())
            .fetch_optional(self.pool)
            .await?;
        row.map(row_to_workspace).transpose()
    }

    /// Find a workspace by its normalised name key.
    pub async fn find_by_name_key(
        &self,
        name_key: &str,
    ) -> Result<Option<Workspace>, StorageError> {
        let query = format!("{SELECT_WORKSPACE} WHERE name_key = ?1");
        let row = sqlx::query(&query)
            .bind(name_key)
            .fetch_optional(self.pool)
            .await?;
        row.map(row_to_workspace).transpose()
    }

    /// Find a workspace by its path identity key.
    pub async fn find_by_path_key(
        &self,
        path_key: &str,
    ) -> Result<Option<Workspace>, StorageError> {
        let query = format!("{SELECT_WORKSPACE} WHERE path_key = ?1");
        let row = sqlx::query(&query)
            .bind(path_key)
            .fetch_optional(self.pool)
            .await?;
        row.map(row_to_workspace).transpose()
    }

    /// Persist a changed lifecycle state using an optimistic guard: the row is
    /// updated only if its current status equals `expected`. Returns `false`
    /// when another writer changed it first.
    pub async fn update_status(
        &self,
        workspace: &Workspace,
        expected: WorkspaceStatus,
    ) -> Result<bool, StorageError> {
        let result = sqlx::query(
            "UPDATE workspaces SET status = ?1, paused_at = ?2, updated_at = ?3 \
             WHERE id = ?4 AND status = ?5",
        )
        .bind(workspace.status.as_str())
        .bind(workspace.paused_at.map(|time| time.to_rfc3339()))
        .bind(workspace.updated_at.to_rfc3339())
        .bind(workspace.id.as_str())
        .bind(expected.as_str())
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Delete a workspace record and all ECHOFORGE records that belong to it
    /// inside one transaction. Files in the enrolled directory are untouched.
    /// Returns `None` when the workspace does not exist.
    pub async fn forget(&self, id: &WorkspaceId) -> Result<Option<ForgetOutcome>, StorageError> {
        let mut tx = self.pool.begin().await?;
        let query = format!("{SELECT_WORKSPACE} WHERE id = ?1");
        let row = sqlx::query(&query)
            .bind(id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
        let Some(row) = row else {
            tx.rollback().await?;
            return Ok(None);
        };
        let workspace = row_to_workspace(row)?;

        let count_row =
            sqlx::query("SELECT COUNT(*) AS n FROM workspace_excludes WHERE workspace_id = ?1")
                .bind(id.as_str())
                .fetch_one(&mut *tx)
                .await?;
        let exclusions_removed: i64 = count_row.try_get("n")?;

        sqlx::query("DELETE FROM workspaces WHERE id = ?1")
            .bind(id.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;

        Ok(Some(ForgetOutcome {
            workspace,
            exclusions_removed,
        }))
    }

    async fn map_insert_error(&self, err: sqlx::Error, workspace: &Workspace) -> StorageError {
        let unique_violation = match &err {
            sqlx::Error::Database(db_err) => db_err.is_unique_violation(),
            _ => false,
        };
        if unique_violation {
            if let Ok(Some(existing)) = self.find_by_path_key(workspace.path.identity_key()).await {
                return StorageError::DuplicatePath {
                    existing_id: existing.id.to_string(),
                    existing_name: existing.name,
                };
            }
            if let Ok(Some(existing)) = self
                .find_by_name_key(&normalize_name_key(&workspace.name))
                .await
            {
                return StorageError::DuplicateName {
                    name: workspace.name.clone(),
                    existing_id: existing.id.to_string(),
                };
            }
        }
        StorageError::Database(err)
    }
}

fn bool_to_int(value: bool) -> i64 {
    if value {
        1
    } else {
        0
    }
}

fn path_text(path: &Path, column: &'static str) -> Result<String, StorageError> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| StorageError::CorruptData {
            column,
            value: "<non-UTF-8 path>".to_string(),
        })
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

fn parse_timestamp_column(raw: &str, column: &'static str) -> Result<Timestamp, StorageError> {
    Timestamp::parse(raw).map_err(|_| StorageError::CorruptData {
        column,
        value: raw.to_string(),
    })
}

fn row_to_workspace(row: SqliteRow) -> Result<Workspace, StorageError> {
    let id_raw: String = row.try_get("id")?;
    let id = WorkspaceId::parse(&id_raw).map_err(|_| StorageError::CorruptData {
        column: "id",
        value: id_raw.clone(),
    })?;

    let status_raw: String = row.try_get("status")?;
    let status = WorkspaceStatus::parse(&status_raw).ok_or_else(|| StorageError::CorruptData {
        column: "status",
        value: status_raw.clone(),
    })?;

    let consent_raw: String = row.try_get("consent_granted_at")?;
    let created_raw: String = row.try_get("created_at")?;
    let updated_raw: String = row.try_get("updated_at")?;
    let paused_raw: Option<String> = row.try_get("paused_at")?;

    let scope = ObservationScope {
        filesystem_events: int_to_bool(row.try_get("observe_events")?, "observe_events")?,
        metadata: int_to_bool(row.try_get("observe_metadata")?, "observe_metadata")?,
        content_hash: int_to_bool(row.try_get("content_hash")?, "content_hash")?,
    };

    let display_path: String = row.try_get("display_path")?;
    let canonical_path: String = row.try_get("canonical_path")?;
    let path_key: String = row.try_get("path_key")?;
    let path = WorkspacePath::from_stored(
        PathBuf::from(display_path),
        PathBuf::from(canonical_path),
        path_key,
    );

    Ok(Workspace {
        id,
        name: row.try_get("name")?,
        path,
        status,
        scope,
        consent_granted_at: parse_timestamp_column(&consent_raw, "consent_granted_at")?,
        created_at: parse_timestamp_column(&created_raw, "created_at")?,
        updated_at: parse_timestamp_column(&updated_raw, "updated_at")?,
        paused_at: paused_raw
            .as_deref()
            .map(|raw| parse_timestamp_column(raw, "paused_at"))
            .transpose()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoforge_core::normalize_identity_key;
    use std::path::PathBuf;
    use tempfile::TempDir;

    async fn open_temp() -> (TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_and_migrate(&dir.path().join("test.db"))
            .await
            .unwrap();
        (dir, db)
    }

    fn sample_workspace(name: &str, synthetic_path: &str) -> Workspace {
        let path = WorkspacePath::from_stored(
            PathBuf::from(synthetic_path),
            PathBuf::from(synthetic_path),
            normalize_identity_key(synthetic_path, cfg!(windows)),
        );
        Workspace::enroll(
            WorkspaceId::generate(),
            name.to_string(),
            path,
            ObservationScope::default(),
            Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
        )
    }

    #[tokio::test]
    async fn insert_get_list_round_trip() {
        let (_dir, db) = open_temp().await;
        let repo = WorkspaceRepository::new(&db);
        let alpha = sample_workspace("Alpha", "/synthetic/alpha");
        let mut beta = sample_workspace("Beta", "/synthetic/beta");
        beta.created_at = Timestamp::parse("2026-12-18T00:01:00Z").unwrap();
        repo.insert(&alpha).await.unwrap();
        repo.insert(&beta).await.unwrap();

        let list = repo.list().await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, alpha.id);
        assert_eq!(list[1].id, beta.id);

        let fetched = repo.get(&alpha.id).await.unwrap().unwrap();
        assert_eq!(fetched, alpha);
        assert!(repo.get(&WorkspaceId::generate()).await.unwrap().is_none());
        assert_eq!(
            repo.find_by_name_key(&normalize_name_key("ALPHA"))
                .await
                .unwrap()
                .unwrap()
                .id,
            alpha.id
        );
        assert_eq!(
            repo.find_by_path_key(alpha.path.identity_key())
                .await
                .unwrap()
                .unwrap()
                .id,
            alpha.id
        );
        db.close().await;
    }

    #[tokio::test]
    async fn duplicate_path_and_name_are_explained() {
        let (_dir, db) = open_temp().await;
        let repo = WorkspaceRepository::new(&db);
        let first = sample_workspace("Alpha", "/synthetic/alpha");
        repo.insert(&first).await.unwrap();

        let same_path = sample_workspace("Different Name", "/synthetic/alpha");
        let err = repo.insert(&same_path).await.unwrap_err();
        let text = err.to_string();
        assert!(matches!(err, StorageError::DuplicatePath { .. }), "{text}");
        assert!(text.contains(&first.id.to_string()), "{text}");

        let same_name = sample_workspace("ALPHA", "/synthetic/other");
        let err = repo.insert(&same_name).await.unwrap_err();
        let text = err.to_string();
        assert!(matches!(err, StorageError::DuplicateName { .. }), "{text}");
        assert!(text.contains(&first.id.to_string()), "{text}");

        assert_eq!(repo.list().await.unwrap().len(), 1);
        db.close().await;
    }

    #[tokio::test]
    async fn pause_and_resume_use_optimistic_guard() {
        let (_dir, db) = open_temp().await;
        let repo = WorkspaceRepository::new(&db);
        let mut ws = sample_workspace("Alpha", "/synthetic/alpha");
        repo.insert(&ws).await.unwrap();

        let later = Timestamp::parse("2026-12-18T01:00:00Z").unwrap();
        ws.pause(later).unwrap();
        assert!(repo
            .update_status(&ws, WorkspaceStatus::Active)
            .await
            .unwrap());
        assert!(!repo
            .update_status(&ws, WorkspaceStatus::Active)
            .await
            .unwrap());
        let stored = repo.get(&ws.id).await.unwrap().unwrap();
        assert_eq!(stored.status, WorkspaceStatus::Paused);
        assert_eq!(stored.paused_at, Some(later));
        assert_eq!(stored.updated_at, later);

        ws.resume(later).unwrap();
        assert!(repo
            .update_status(&ws, WorkspaceStatus::Paused)
            .await
            .unwrap());
        let stored = repo.get(&ws.id).await.unwrap().unwrap();
        assert_eq!(stored.status, WorkspaceStatus::Active);
        assert!(stored.paused_at.is_none());
        db.close().await;
    }

    #[tokio::test]
    async fn forget_cascades_excludes_and_keeps_other_workspaces() {
        let (_dir, db) = open_temp().await;
        let repo = WorkspaceRepository::new(&db);
        let keep = sample_workspace("Keep", "/synthetic/keep");
        let drop_ws = sample_workspace("Drop", "/synthetic/drop");
        repo.insert(&keep).await.unwrap();
        repo.insert(&drop_ws).await.unwrap();
        sqlx::query(
            "INSERT INTO workspace_excludes (workspace_id, pattern, created_at) VALUES (?1, ?2, ?3)",
        )
        .bind(drop_ws.id.as_str())
        .bind("*.tmp")
        .bind("2026-12-18T00:00:00.000Z")
        .execute(db.pool())
        .await
        .unwrap();

        let outcome = repo.forget(&drop_ws.id).await.unwrap().unwrap();
        assert_eq!(outcome.workspace.id, drop_ws.id);
        assert_eq!(outcome.exclusions_removed, 1);
        assert!(repo.get(&drop_ws.id).await.unwrap().is_none());
        assert!(repo.forget(&drop_ws.id).await.unwrap().is_none());

        let excludes: i64 = sqlx::query("SELECT COUNT(*) AS n FROM workspace_excludes")
            .fetch_one(db.pool())
            .await
            .unwrap()
            .try_get("n")
            .unwrap();
        assert_eq!(excludes, 0);
        assert_eq!(repo.list().await.unwrap().len(), 1);
        db.close().await;
    }

    #[tokio::test]
    async fn corrupt_stored_timestamp_is_reported() {
        let (_dir, db) = open_temp().await;
        let repo = WorkspaceRepository::new(&db);
        let ws = sample_workspace("Alpha", "/synthetic/alpha");
        repo.insert(&ws).await.unwrap();
        sqlx::query("UPDATE workspaces SET created_at = 'not-a-time' WHERE id = ?1")
            .bind(ws.id.as_str())
            .execute(db.pool())
            .await
            .unwrap();

        let err = repo.get(&ws.id).await.unwrap_err();
        let text = err.to_string();
        assert!(matches!(err, StorageError::CorruptData { .. }), "{text}");
        assert!(text.contains("created_at"), "{text}");
        db.close().await;
    }
}
