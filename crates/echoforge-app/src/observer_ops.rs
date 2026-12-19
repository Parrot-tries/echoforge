//! Observer orchestration: start/run, status, cooperative stop, event
//! normalization, bounded batching, deduplication, gaps and reconciliation
//! checkpoints (M2: WP-004, WP-005, WP-006–WP-008, WP-014–WP-016, WP-045,
//! WP-047, WP-048, WP-055, WP-093–WP-095).
//!
//! `observe start` runs in the foreground until Ctrl+C, an `observe stop`
//! request, workspace pause or workspace removal. The agent never modifies or
//! deletes files inside an observed workspace; it only reads filesystem
//! metadata (and streams content hashes when the stored scope allows it).

use crate::context::App;
use crate::error::AppError;
use crate::exclude_ops::load_ignore_rules;
use crate::workspace_ops::get_workspace;
use echoforge_core::{normalize_identity_key, Timestamp, Workspace, WorkspaceId, WorkspaceStatus};
use echoforge_observer::platform::process_alive;
use echoforge_observer::{
    acquire_lock, diff_index, hash_file_within_limit, lock_path, read_lock, read_stop_request,
    release_lock, remove_stop_request, scan_workspace, signatures_differ, write_stop_request,
    CapturePolicy, DedupKey, Deduper, EntryType, EventCollector, EventKind, IgnoreRuleSet,
    IndexedEntry, NormalizedEvent, NotifyCollector, ObservedEntry, ObserverLock, RawEventKind,
    RawFsEvent, ScanLimit, ScanLimits, StopRequest, DEFAULT_DEDUP_WINDOW_MS,
    DEFAULT_MAX_HASH_FILE_BYTES, MAX_DEDUP_ENTRIES,
};
use echoforge_storage::{
    CheckpointRow, EventRecord, NewObservationGap, ObservationGapRow, ObservationRepository,
    ObservedFileRow, ObserverSessionRow, SessionCounters, WorkspaceRepository,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};
use uuid::Uuid;

/// Maximum raw hints drained per loop iteration.
pub const EVENT_BATCH_MAX: usize = 256;
/// Loop poll interval for hints and control files.
pub const POLL_INTERVAL_MS: u64 = 50;
/// How often the running observer re-checks workspace pause/removal.
pub const STATUS_CHECK_INTERVAL_MS: u64 = 500;
/// How often the session heartbeat is persisted.
pub const HEARTBEAT_INTERVAL_SECS: u64 = 2;
/// How long `observe stop` waits for cooperative shutdown.
pub const STOP_WAIT_SECS: u64 = 10;
const MAX_RELATIVE_PATH_CHARS: usize = 4096;

/// Inspection of the observer lock file (platform process check included).
#[derive(Debug, Clone)]
pub enum LockState {
    NotRunning,
    Running(ObserverLock),
    Stale(ObserverLock),
    Unreadable(String),
}

/// Inspect the data directory lock file without changing it.
pub fn inspect_lock(data_dir: &Path) -> LockState {
    match read_lock(data_dir) {
        Ok(None) => LockState::NotRunning,
        Ok(Some(lock)) => {
            if lock.pid != 0 && process_alive(lock.pid) {
                LockState::Running(lock)
            } else {
                LockState::Stale(lock)
            }
        }
        Err(err) => LockState::Unreadable(err.to_string()),
    }
}

/// Lock details included in status output.
#[derive(Debug, Clone, Serialize)]
pub struct LockView {
    pub session_id: String,
    pub workspace_id: String,
    pub pid: u32,
    pub started_at: Timestamp,
    pub process_alive: bool,
}

/// Observation facts for one workspace.
#[derive(Debug, Clone, Serialize)]
pub struct ObservationView {
    pub workspace_id: String,
    pub workspace_name: Option<String>,
    pub indexed_entries: i64,
    pub events: i64,
    pub gaps: i64,
    pub open_gaps: i64,
    pub checkpoint: Option<CheckpointRow>,
    pub latest_gap: Option<ObservationGapRow>,
}

/// Result of `observe status` (read-only).
#[derive(Debug, Clone, Serialize)]
pub struct ObserverStatusOutcome {
    pub state: &'static str,
    pub detail: String,
    pub lock: Option<LockView>,
    pub session: Option<ObserverSessionRow>,
    pub observation: Option<ObservationView>,
}

/// Result of `observe stop`.
#[derive(Debug, Clone, Serialize)]
pub struct StopOutcome {
    pub stopped: bool,
    pub stale_lock_removed: bool,
    pub session_id: Option<String>,
    pub workspace_id: Option<String>,
    pub final_status: Option<String>,
    pub detail: String,
}

/// Result of a foreground `observe start` run when it ends.
#[derive(Debug, Clone, Serialize)]
pub struct ObserverRunOutcome {
    pub session_id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub status: &'static str,
    pub stop_reason: String,
    pub started_at: Timestamp,
    pub stopped_at: Timestamp,
    pub events_recorded: i64,
    pub duplicates_suppressed: i64,
    pub excluded_events: i64,
    pub dropped_notifications: i64,
    pub reconcile_count: i64,
    pub indexed_entries: i64,
    pub gaps: i64,
    pub checkpoint: Option<CheckpointRow>,
}

fn lock_view(lock: &ObserverLock, alive: bool) -> LockView {
    LockView {
        session_id: lock.session_id.clone(),
        workspace_id: lock.workspace_id.clone(),
        pid: lock.pid,
        started_at: lock.started_at,
        process_alive: alive,
    }
}

/// Read-only observer status. Reports `running`, `not_running` or `stale_lock`.
pub async fn observer_status(app: &App) -> Result<ObserverStatusOutcome, AppError> {
    let repo = ObservationRepository::new(&app.db);
    let ws_repo = WorkspaceRepository::new(&app.db);
    let (state, lock, detail, workspace_ref, session) = match inspect_lock(&app.data_dir.path) {
        LockState::Running(lock) => {
            let session = repo.get_session(&lock.session_id).await?;
            let detail = match &session {
                Some(record) if record.status == "running" => format!(
                    "observer is running (pid {}, session {}, workspace {})",
                    lock.pid, lock.session_id, lock.workspace_id
                ),
                Some(record) => format!(
                    "observer lock is held by live pid {} (session {}); session record status is '{}'; run `echoforge observe stop` if this is unexpected",
                    lock.pid, lock.session_id, record.status
                ),
                None => format!(
                    "observer lock is held by live pid {} (session {}, workspace {}); no session record was found",
                    lock.pid, lock.session_id, lock.workspace_id
                ),
            };
            (
                "running",
                Some(lock_view(&lock, true)),
                detail,
                Some(lock.workspace_id.clone()),
                session,
            )
        }
        LockState::Stale(lock) => {
            let session = repo.get_session(&lock.session_id).await?;
            let detail = format!(
                "stale observer lock from pid {} (session {}); the process is not running. Run `echoforge observe stop` to clear it.",
                lock.pid, lock.session_id
            );
            (
                "stale_lock",
                Some(lock_view(&lock, false)),
                detail,
                Some(lock.workspace_id.clone()),
                session,
            )
        }
        LockState::Unreadable(reason) => {
            let latest = repo.latest_session().await?;
            (
                "stale_lock",
                None,
                format!(
                    "observer lock file is unreadable ({reason}); run `echoforge observe stop` to clear it"
                ),
                None,
                latest,
            )
        }
        LockState::NotRunning => {
            if let Some(session) = repo.running_session().await? {
                let detail = format!(
                    "no observer lock is present, but session {} is recorded as running; run `echoforge observe stop` to clean it up",
                    session.session_id
                );
                (
                    "not_running",
                    None,
                    detail,
                    Some(session.workspace_id.clone()),
                    Some(session),
                )
            } else {
                let latest = repo.latest_session().await?;
                let detail = match &latest {
                    Some(record) => format!(
                        "no observer is running (last session {} {})",
                        record.session_id, record.status
                    ),
                    None => "no observer is running".to_string(),
                };
                (
                    "not_running",
                    None,
                    detail,
                    latest.as_ref().map(|record| record.workspace_id.clone()),
                    latest,
                )
            }
        }
    };

    let observation = match workspace_ref {
        Some(workspace_id_text) => match WorkspaceId::parse(&workspace_id_text) {
            Ok(workspace_id) => {
                let workspace = ws_repo.get(&workspace_id).await?;
                Some(ObservationView {
                    workspace_id: workspace_id_text,
                    workspace_name: workspace.map(|item| item.name),
                    indexed_entries: repo.count_observed_entries(&workspace_id).await?,
                    events: repo.count_events(&workspace_id).await?,
                    gaps: repo.gap_count(&workspace_id).await?,
                    open_gaps: repo.open_gap_count(&workspace_id).await?,
                    checkpoint: repo.get_checkpoint(&workspace_id).await?,
                    latest_gap: repo.latest_gap(&workspace_id).await?,
                })
            }
            Err(_) => None,
        },
        None => None,
    };

    Ok(ObserverStatusOutcome {
        state,
        detail,
        lock,
        session,
        observation,
    })
}

/// Cooperatively stop a running observer, or clear a stale lock/session.
pub async fn stop_observer(app: &App) -> Result<StopOutcome, AppError> {
    let repo = ObservationRepository::new(&app.db);
    let now = Timestamp::now();
    match inspect_lock(&app.data_dir.path) {
        LockState::Running(lock) => {
            write_stop_request(
                &app.data_dir.path,
                &StopRequest {
                    session_id: lock.session_id.clone(),
                    requested_at: now,
                },
            )?;
            let deadline = Instant::now() + Duration::from_secs(STOP_WAIT_SECS);
            loop {
                let released = match read_lock(&app.data_dir.path) {
                    Ok(None) => true,
                    Ok(Some(current)) => current.session_id != lock.session_id,
                    Err(_) => false,
                };
                if released {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(AppError::ObserverStopTimeout {
                        session_id: lock.session_id,
                        waited_secs: STOP_WAIT_SECS,
                    });
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let session = repo.get_session(&lock.session_id).await?;
            Ok(StopOutcome {
                stopped: true,
                stale_lock_removed: false,
                session_id: Some(lock.session_id),
                workspace_id: Some(lock.workspace_id),
                final_status: session.map(|record| record.status),
                detail: "observer stopped cooperatively".to_string(),
            })
        }
        LockState::Stale(lock) => {
            let path = lock_path(&app.data_dir.path);
            remove_control_file(&path)?;
            let _ = remove_stop_request(&app.data_dir.path, &lock.session_id);
            if let Ok(workspace_id) = WorkspaceId::parse(&lock.workspace_id) {
                repo.mark_running_sessions_failed(Some(&workspace_id), now, "stale_lock_cleared")
                    .await?;
            } else {
                repo.mark_running_sessions_failed(None, now, "stale_lock_cleared")
                    .await?;
            }
            let session = repo.get_session(&lock.session_id).await?;
            Ok(StopOutcome {
                stopped: false,
                stale_lock_removed: true,
                session_id: Some(lock.session_id),
                workspace_id: Some(lock.workspace_id),
                final_status: session.map(|record| record.status),
                detail: format!(
                    "stale observer lock from pid {} was removed (the process was not running)",
                    lock.pid
                ),
            })
        }
        LockState::Unreadable(reason) => {
            let path = lock_path(&app.data_dir.path);
            remove_control_file(&path)?;
            Ok(StopOutcome {
                stopped: false,
                stale_lock_removed: true,
                session_id: None,
                workspace_id: None,
                final_status: None,
                detail: format!("unreadable observer lock file was removed ({reason})"),
            })
        }
        LockState::NotRunning => {
            if let Some(session) = repo.running_session().await? {
                repo.mark_running_sessions_failed(None, now, "observer_not_running_cleanup")
                    .await?;
                Ok(StopOutcome {
                    stopped: false,
                    stale_lock_removed: false,
                    session_id: Some(session.session_id),
                    workspace_id: Some(session.workspace_id),
                    final_status: Some("failed".to_string()),
                    detail:
                        "no observer process was running; cleared a stale running session record"
                            .to_string(),
                })
            } else {
                let mut detail = "no observer is running and no lock file is present".to_string();
                if let Ok(Some(request)) = read_stop_request(&app.data_dir.path) {
                    if remove_stop_request(&app.data_dir.path, &request.session_id).unwrap_or(false)
                    {
                        detail.push_str("; removed a stale stop request");
                    }
                }
                Ok(StopOutcome {
                    stopped: false,
                    stale_lock_removed: false,
                    session_id: None,
                    workspace_id: None,
                    final_status: None,
                    detail,
                })
            }
        }
    }
}

fn remove_control_file(path: &Path) -> Result<(), AppError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(AppError::Observer(
            echoforge_observer::ObserverError::ControlFile {
                path: path.to_path_buf(),
                source,
            },
        )),
    }
}

fn path_key(relative: &str) -> String {
    normalize_identity_key(relative, cfg!(windows))
}

fn io_error(path: &Path, source: std::io::Error) -> AppError {
    AppError::Observer(echoforge_observer::ObserverError::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// Start a foreground observer session and run it until it stops.
pub async fn run_observer(app: &App, reference: &str) -> Result<ObserverRunOutcome, AppError> {
    let workspace = get_workspace(app, reference).await?;
    if workspace.status == WorkspaceStatus::Paused {
        return Err(AppError::WorkspacePaused {
            workspace: workspace.name,
        });
    }
    if !workspace.scope.filesystem_events {
        return Err(AppError::ScopeNotConsented {
            workspace: workspace.name,
        });
    }
    let workspace_root = workspace.path.canonical().to_path_buf();
    let root_canon = std::fs::canonicalize(&workspace_root)
        .map_err(|source| io_error(&workspace_root, source))?;
    let root_metadata =
        std::fs::metadata(&root_canon).map_err(|source| io_error(&root_canon, source))?;
    if !root_metadata.is_dir() {
        return Err(io_error(
            &root_canon,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "workspace path is not a directory",
            ),
        ));
    }
    let data_canon =
        std::fs::canonicalize(&app.data_dir.path).unwrap_or_else(|_| app.data_dir.path.clone());
    if data_canon == root_canon {
        return Err(AppError::DataDirOverlapsWorkspace { path: root_canon });
    }

    match inspect_lock(&app.data_dir.path) {
        LockState::Running(lock) => {
            return Err(AppError::ObserverAlreadyRunning {
                pid: lock.pid,
                session_id: lock.session_id,
                workspace_id: lock.workspace_id,
            })
        }
        LockState::Stale(lock) => {
            return Err(AppError::StaleObserverLock {
                pid: lock.pid,
                session_id: lock.session_id,
            })
        }
        LockState::Unreadable(reason) => {
            return Err(AppError::Observer(
                echoforge_observer::ObserverError::LockFile { reason },
            ))
        }
        LockState::NotRunning => {}
    }

    let repo = ObservationRepository::new(&app.db);
    let prior_session = repo.latest_session().await?;
    let prior_checkpoint = repo.get_checkpoint(&workspace.id).await?;
    let session_id = format!("obs_{}", Uuid::new_v4().simple());
    let started_at = Timestamp::now();
    let lock = ObserverLock {
        session_id: session_id.clone(),
        workspace_id: workspace.id.to_string(),
        pid: std::process::id(),
        started_at,
    };
    if let Err(err) = acquire_lock(&app.data_dir.path, &lock) {
        return Err(match err {
            echoforge_observer::ObserverError::LockExists { .. } => {
                match inspect_lock(&app.data_dir.path) {
                    LockState::Running(existing) => AppError::ObserverAlreadyRunning {
                        pid: existing.pid,
                        session_id: existing.session_id,
                        workspace_id: existing.workspace_id,
                    },
                    LockState::Stale(existing) => AppError::StaleObserverLock {
                        pid: existing.pid,
                        session_id: existing.session_id,
                    },
                    _ => AppError::Observer(err),
                }
            }
            other => AppError::Observer(other),
        });
    }

    let queue_capacity = app.config.max_pending_events as usize;
    let mut collector = NotifyCollector::new();
    if let Err(err) = collector.watch(&root_canon, queue_capacity) {
        let _ = release_lock(&app.data_dir.path, &session_id);
        return Err(AppError::Observer(err));
    }

    // Clean a leftover stop request from an older session; it cannot target us.
    if let Ok(Some(existing)) = read_stop_request(&app.data_dir.path) {
        if existing.session_id != session_id {
            let _ = remove_stop_request(&app.data_dir.path, &existing.session_id);
        }
    }
    if let Err(err) = repo
        .mark_running_sessions_failed(None, started_at, "stale_session_cleared")
        .await
    {
        let _ = release_lock(&app.data_dir.path, &session_id);
        return Err(err.into());
    }
    let session_row = ObserverSessionRow {
        session_id: session_id.clone(),
        workspace_id: workspace.id.to_string(),
        pid: i64::from(std::process::id()),
        status: "running".to_string(),
        started_at,
        heartbeat_at: started_at,
        stopped_at: None,
        stop_reason: None,
        queue_capacity: i64::try_from(queue_capacity).unwrap_or(i64::MAX),
        events_recorded: 0,
        duplicates_suppressed: 0,
        excluded_events: 0,
        dropped_notifications: 0,
        reconcile_count: 0,
        last_reconcile_completed_at: None,
    };
    if let Err(err) = repo.insert_session(&session_row).await {
        let _ = release_lock(&app.data_dir.path, &session_id);
        return Err(err.into());
    }

    let result = run_session_inner(
        app,
        &workspace,
        &root_canon,
        &session_id,
        started_at,
        prior_session.as_ref(),
        prior_checkpoint.as_ref(),
        &mut collector,
    )
    .await;

    match result {
        Ok(outcome) => Ok(outcome),
        Err(err) => {
            drop(collector);
            let now = Timestamp::now();
            let counters = SessionCounters::default();
            let _ = repo
                .finish_session(&session_id, "failed", now, "observer_error", &counters)
                .await;
            let _ = remove_stop_request(&app.data_dir.path, &session_id);
            let _ = release_lock(&app.data_dir.path, &session_id);
            Err(err)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_session_inner(
    app: &App,
    workspace: &Workspace,
    root_canon: &Path,
    session_id: &str,
    started_at: Timestamp,
    prior_session: Option<&ObserverSessionRow>,
    prior_checkpoint: Option<&CheckpointRow>,
    collector: &mut NotifyCollector,
) -> Result<ObserverRunOutcome, AppError> {
    let repo = ObservationRepository::new(&app.db);
    let had_checkpoint = prior_checkpoint.is_some();
    let ws_repo = WorkspaceRepository::new(&app.db);
    let capture = CapturePolicy {
        metadata: workspace.scope.metadata,
        content_hash: workspace.scope.content_hash,
    };
    let mut counters = SessionCounters::default();

    // A restart after a completed checkpoint is a gap from the previous stop
    // to this start; the startup reconciliation recovers it when complete.
    if had_checkpoint {
        let started_gap_at = prior_session
            .and_then(|session| session.stopped_at)
            .or_else(|| {
                prior_checkpoint.and_then(|checkpoint| {
                    checkpoint
                        .last_reconcile_completed_at
                        .or(Some(checkpoint.last_reconcile_started_at))
                })
            })
            .unwrap_or(started_at);
        repo.insert_gap(&NewObservationGap {
            workspace_id: workspace.id.to_string(),
            session_id: prior_session.map(|session| session.session_id.clone()),
            reason: "observer_restart".to_string(),
            started_at: started_gap_at,
            ended_at: None,
            dropped_count: 0,
            recovered_changes: 0,
            recovered_by_reconciliation: false,
            detail: Some(
                "observer was not running between the previous session and this start; startup reconciliation ran"
                    .to_string(),
            ),
        })
        .await?;
    }

    let startup_rules = load_ignore_rules(app, workspace, None).await?;
    let startup = reconcile_once(
        app,
        workspace,
        session_id,
        &startup_rules.rules,
        capture,
        had_checkpoint,
        "startup",
    )
    .await?;
    counters.reconcile_count += 1;
    counters.events_recorded += startup.events;
    counters.last_reconcile_completed_at = Some(startup.completed_at);
    repo.update_session_progress(session_id, Timestamp::now(), &counters)
        .await?;

    let mut deduper = Deduper::new(
        Duration::from_millis(DEFAULT_DEDUP_WINDOW_MS),
        MAX_DEDUP_ENTRIES,
    );
    let mut last_reconcile_completed = Instant::now();
    let mut last_status_check = Instant::now();
    let mut last_heartbeat_persist = Instant::now();
    let mut last_dropped = collector.dropped_count();
    let mut reconcile_due = false;
    let mut overflow_pending = false;
    #[allow(unused_assignments)]
    let mut stop_reason: Option<&'static str> = None;
    let mut ctrl_c = Box::pin(tokio::signal::ctrl_c());

    loop {
        // Bounded queue overflow or watcher error: record a gap, request
        // reconciliation, and keep the queue bounded.
        let dropped_now = collector.dropped_count();
        if dropped_now > last_dropped {
            let delta = dropped_now - last_dropped;
            last_dropped = dropped_now;
            let delta_i64 = i64::try_from(delta).unwrap_or(i64::MAX);
            counters.dropped_notifications =
                counters.dropped_notifications.saturating_add(delta_i64);
            repo.insert_gap(&NewObservationGap {
                workspace_id: workspace.id.to_string(),
                session_id: Some(session_id.to_string()),
                reason: "queue_overflow".to_string(),
                started_at: Timestamp::now(),
                ended_at: None,
                dropped_count: delta_i64,
                recovered_changes: 0,
                recovered_by_reconciliation: false,
                detail: Some(
                    "event notifications were dropped by the bounded queue or watcher; reconciliation scheduled"
                        .to_string(),
                ),
            })
            .await?;
            repo.mark_reconcile_needed(&workspace.id, Timestamp::now())
                .await?;
            reconcile_due = true;
            overflow_pending = true;
        }

        // Pause, resume, forget and stored scope are checked while running.
        if last_status_check.elapsed() >= Duration::from_millis(STATUS_CHECK_INTERVAL_MS) {
            last_status_check = Instant::now();
            match ws_repo.get(&workspace.id).await? {
                None => {
                    stop_reason = Some("workspace_removed");
                    break;
                }
                Some(current) if current.status == WorkspaceStatus::Paused => {
                    stop_reason = Some("workspace_paused");
                    break;
                }
                Some(current) if !current.scope.filesystem_events => {
                    stop_reason = Some("scope_not_consented");
                    break;
                }
                Some(_) => {}
            }
        }

        if let Ok(Some(request)) = read_stop_request(&app.data_dir.path) {
            if request.session_id == session_id {
                stop_reason = Some("stop_requested");
                break;
            }
        }

        let raw_events = collector.poll(EVENT_BATCH_MAX);
        if !raw_events.is_empty() {
            let built = load_ignore_rules(app, workspace, None).await?;
            let indexed = repo.load_observed(&workspace.id).await?;
            let batch = process_raw_batch(
                &workspace.id,
                session_id,
                root_canon,
                &built.rules,
                capture,
                &raw_events,
                &indexed,
                &mut deduper,
                &mut counters,
            );
            if !batch.events.is_empty()
                || !batch.upserts.is_empty()
                || !batch.delete_keys.is_empty()
            {
                let orders = repo
                    .apply_state_changes(
                        &workspace.id,
                        &batch.events,
                        &batch.upserts,
                        &batch.delete_keys,
                    )
                    .await?;
                counters.events_recorded =
                    counters.events_recorded.saturating_add(orders.len() as i64);
                if let Some(last_order) = orders.last() {
                    repo.update_checkpoint_event_order(
                        &workspace.id,
                        *last_order,
                        Timestamp::now(),
                    )
                    .await?;
                }
            }
            repo.update_session_progress(session_id, Timestamp::now(), &counters)
                .await?;
            last_heartbeat_persist = Instant::now();
        }

        let periodic_due = last_reconcile_completed.elapsed()
            >= Duration::from_secs(u64::from(app.config.reconcile_interval_secs));
        if reconcile_due || periodic_due {
            let reason = if overflow_pending {
                "queue_overflow"
            } else {
                "periodic"
            };
            let built = load_ignore_rules(app, workspace, None).await?;
            let outcome = reconcile_once(
                app,
                workspace,
                session_id,
                &built.rules,
                capture,
                true,
                reason,
            )
            .await?;
            counters.reconcile_count += 1;
            counters.events_recorded = counters.events_recorded.saturating_add(outcome.events);
            counters.last_reconcile_completed_at = Some(outcome.completed_at);
            last_reconcile_completed = Instant::now();
            reconcile_due = false;
            if outcome.complete {
                overflow_pending = false;
            }
            let _ = outcome.limit_hit;
            repo.update_session_progress(session_id, Timestamp::now(), &counters)
                .await?;
            last_heartbeat_persist = Instant::now();
        } else if last_heartbeat_persist.elapsed() >= Duration::from_secs(HEARTBEAT_INTERVAL_SECS) {
            repo.update_session_progress(session_id, Timestamp::now(), &counters)
                .await?;
            last_heartbeat_persist = Instant::now();
        }

        tokio::select! {
            _ = &mut ctrl_c => {
                stop_reason = Some("interrupted");
                break;
            }
            _ = tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)) => {}
        }
    }

    let reason = stop_reason.unwrap_or("stopped");
    let stopped_at = Timestamp::now();
    let finish_result = repo
        .finish_session(session_id, "stopped", stopped_at, reason, &counters)
        .await;
    let _ = remove_stop_request(&app.data_dir.path, session_id);
    let _ = release_lock(&app.data_dir.path, session_id);
    finish_result?;

    let indexed_entries = repo
        .count_observed_entries(&workspace.id)
        .await
        .unwrap_or(0);
    let gaps = repo.gap_count(&workspace.id).await.unwrap_or(0);
    let checkpoint = repo.get_checkpoint(&workspace.id).await.unwrap_or(None);
    Ok(ObserverRunOutcome {
        session_id: session_id.to_string(),
        workspace_id: workspace.id.to_string(),
        workspace_name: workspace.name.clone(),
        status: "stopped",
        stop_reason: reason.to_string(),
        started_at,
        stopped_at,
        events_recorded: counters.events_recorded,
        duplicates_suppressed: counters.duplicates_suppressed,
        excluded_events: counters.excluded_events,
        dropped_notifications: counters.dropped_notifications,
        reconcile_count: counters.reconcile_count,
        indexed_entries,
        gaps,
        checkpoint,
    })
}

struct ReconcileOutcome {
    events: i64,
    complete: bool,
    limit_hit: Option<ScanLimit>,
    completed_at: Timestamp,
}

fn indexed_from_row(row: &ObservedFileRow) -> IndexedEntry {
    IndexedEntry {
        relative_path: row.relative_path.clone(),
        entry_type: EntryType::parse(&row.entry_type).unwrap_or(EntryType::Other),
        size_bytes: row.size_bytes.and_then(|value| u64::try_from(value).ok()),
        modified_at_ns: row.modified_at_ns,
        content_sha256: row.content_sha256.clone(),
        metadata_captured: row.metadata_captured,
    }
}

fn upsert_from_entry(entry: &ObservedEntry, now: Timestamp) -> ObservedFileRow {
    ObservedFileRow {
        path_key: entry.path_key.clone(),
        relative_path: entry.relative_path.clone(),
        entry_type: entry.entry_type.as_str().to_string(),
        size_bytes: entry.size_bytes.and_then(|value| i64::try_from(value).ok()),
        modified_at_ns: entry.modified_at_ns,
        content_sha256: entry.content_sha256.clone(),
        metadata_captured: entry.metadata_captured,
        first_observed_at: now,
        last_observed_at: now,
    }
}

#[allow(clippy::too_many_arguments)]
fn reconcile_event(
    workspace_id: &WorkspaceId,
    session_id: &str,
    kind: &str,
    relative_path: String,
    path_key: String,
    entry_type: Option<String>,
    size_bytes: Option<u64>,
    modified_at_ns: Option<i64>,
    content_sha256: Option<String>,
    metadata_captured: bool,
    now: Timestamp,
) -> EventRecord {
    EventRecord {
        workspace_id: workspace_id.to_string(),
        session_id: Some(session_id.to_string()),
        kind: kind.to_string(),
        source: "reconciliation".to_string(),
        relative_path,
        path_key,
        previous_relative_path: None,
        previous_path_key: None,
        occurred_at: now,
        recorded_at: now,
        entry_type,
        size_bytes: size_bytes.and_then(|value| i64::try_from(value).ok()),
        modified_at_ns,
        content_sha256,
        metadata_captured,
    }
}

async fn reconcile_once(
    app: &App,
    workspace: &Workspace,
    session_id: &str,
    rules: &IgnoreRuleSet,
    capture: CapturePolicy,
    record_events: bool,
    reason: &'static str,
) -> Result<ReconcileOutcome, AppError> {
    let repo = ObservationRepository::new(&app.db);
    let started_at = Timestamp::now();
    let existing_checkpoint = repo.get_checkpoint(&workspace.id).await?;
    let stored = repo.load_observed(&workspace.id).await?;
    let indexed: BTreeMap<String, IndexedEntry> = stored
        .iter()
        .map(|(key, row)| (key.clone(), indexed_from_row(row)))
        .collect();
    let scan = scan_workspace(
        workspace.path.canonical(),
        rules,
        capture,
        &ScanLimits::default(),
        false,
    )?;
    let diff = diff_index(&indexed, &scan, rules);
    let completed_at = Timestamp::now();

    let mut events: Vec<EventRecord> = Vec::new();
    if record_events {
        for entry in &diff.added {
            events.push(reconcile_event(
                &workspace.id,
                session_id,
                "created",
                entry.relative_path.clone(),
                entry.path_key.clone(),
                Some(entry.entry_type.as_str().to_string()),
                entry.size_bytes,
                entry.modified_at_ns,
                entry.content_sha256.clone(),
                entry.metadata_captured,
                completed_at,
            ));
        }
        for entry in &diff.modified {
            events.push(reconcile_event(
                &workspace.id,
                session_id,
                "modified",
                entry.relative_path.clone(),
                entry.path_key.clone(),
                Some(entry.entry_type.as_str().to_string()),
                entry.size_bytes,
                entry.modified_at_ns,
                entry.content_sha256.clone(),
                entry.metadata_captured,
                completed_at,
            ));
        }
        for deleted in &diff.deleted {
            let previous = &deleted.previous;
            events.push(reconcile_event(
                &workspace.id,
                session_id,
                "deleted",
                previous.relative_path.clone(),
                deleted.path_key.clone(),
                Some(previous.entry_type.as_str().to_string()),
                previous.size_bytes,
                previous.modified_at_ns,
                previous.content_sha256.clone(),
                previous.metadata_captured,
                completed_at,
            ));
        }
    }

    let upserts: Vec<ObservedFileRow> = scan
        .entries
        .values()
        .map(|entry| upsert_from_entry(entry, completed_at))
        .collect();
    let mut delete_keys: Vec<String> = diff.excluded_pruned.clone();
    delete_keys.extend(diff.deleted.iter().map(|deleted| deleted.path_key.clone()));
    let orders = repo
        .apply_state_changes(&workspace.id, &events, &upserts, &delete_keys)
        .await?;
    let recorded = orders.len() as i64;
    let previous_order = existing_checkpoint
        .as_ref()
        .map(|checkpoint| checkpoint.last_event_order)
        .unwrap_or(0);
    let last_event_order = orders
        .iter()
        .copied()
        .chain(std::iter::once(previous_order))
        .max()
        .unwrap_or(previous_order);
    let checkpoint = CheckpointRow {
        workspace_id: workspace.id.to_string(),
        last_reconcile_started_at: started_at,
        last_reconcile_completed_at: Some(completed_at),
        last_reconcile_complete: scan.complete,
        last_reconcile_reason: reason.to_string(),
        reconcile_needed: !scan.complete,
        last_scanned_entries: scan.scanned_entries.min(i64::MAX as u64) as i64,
        last_changed_entries: recorded,
        last_event_order,
        updated_at: completed_at,
    };
    repo.save_checkpoint(&checkpoint).await?;

    if scan.complete {
        for open_reason in ["observer_restart", "queue_overflow", "scan_incomplete"] {
            repo.recover_open_gaps(&workspace.id, open_reason, completed_at, recorded)
                .await?;
        }
    } else {
        let detail = match (scan.limit_hit, scan.inaccessible.len()) {
            (Some(limit), inaccessible) => format!(
                "scan stopped at limit '{}' with {} inaccessible path(s); deletions were not concluded",
                limit.as_str(),
                inaccessible
            ),
            (None, inaccessible) => format!(
                "{} inaccessible path(s); deletions were not concluded",
                inaccessible
            ),
        };
        repo.insert_gap(&NewObservationGap {
            workspace_id: workspace.id.to_string(),
            session_id: Some(session_id.to_string()),
            reason: "scan_incomplete".to_string(),
            started_at,
            ended_at: None,
            dropped_count: 0,
            recovered_changes: 0,
            recovered_by_reconciliation: false,
            detail: Some(detail),
        })
        .await?;
    }

    Ok(ReconcileOutcome {
        events: recorded,
        complete: scan.complete,
        limit_hit: scan.limit_hit,
        completed_at,
    })
}

/// Normalized event queue hints for one batch.
#[derive(Debug, Clone, Copy, Default)]
struct Hint {
    modified: bool,
}

#[derive(Debug, Clone, Copy)]
struct Touched {
    hint: Hint,
    observed_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CurrentState {
    Missing,
    Excluded,
    Inaccessible,
    Present(ObservedEntry),
}

#[derive(Debug)]
struct BatchResult {
    events: Vec<EventRecord>,
    upserts: Vec<ObservedFileRow>,
    delete_keys: Vec<String>,
}

fn relative_from_event(root: &Path, path: &Path) -> Option<String> {
    let relative = match path.strip_prefix(root) {
        Ok(relative) => relative.to_path_buf(),
        Err(_) => {
            // Windows canonical paths use a \\?\ prefix; a watcher may report
            // the same path without it (or the reverse). Compare textually
            // after removing that prefix.
            let root_text = root.to_string_lossy();
            let path_text = path.to_string_lossy();
            let root_clean = root_text.strip_prefix(r"\\?\").unwrap_or(&root_text);
            let path_clean = path_text.strip_prefix(r"\\?\").unwrap_or(&path_text);
            let root_trimmed = root_clean.trim_end_matches(['/', '\\']);
            let mut prefix = root_trimmed.to_string();
            if !prefix.ends_with('/') && !prefix.ends_with('\\') {
                prefix.push(std::path::MAIN_SEPARATOR);
            }
            let rest = path_clean.strip_prefix(&prefix)?;
            PathBuf::from(rest)
        }
    };
    let text = relative.to_string_lossy().replace('\\', "/");
    let trimmed = text.trim_matches('/');
    if trimmed.is_empty() || trimmed.chars().count() > MAX_RELATIVE_PATH_CHARS {
        return None;
    }
    if trimmed
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn inspect_current(
    root: &Path,
    relative: &str,
    rules: &IgnoreRuleSet,
    capture: CapturePolicy,
) -> CurrentState {
    let absolute = root.join(relative);
    let metadata = match std::fs::symlink_metadata(&absolute) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return CurrentState::Missing,
        Err(_) => return CurrentState::Inaccessible,
    };
    let file_type = metadata.file_type();
    let entry_type = if file_type.is_symlink() {
        EntryType::Symlink
    } else if file_type.is_dir() {
        EntryType::Dir
    } else if file_type.is_file() {
        EntryType::File
    } else {
        EntryType::Other
    };
    if rules
        .decide(relative, entry_type == EntryType::Dir)
        .is_some()
    {
        return CurrentState::Excluded;
    }
    let key = path_key(relative);
    if entry_type == EntryType::File {
        let mut size_bytes = None;
        let mut modified_at_ns = None;
        let mut content_sha256 = None;
        let mut metadata_captured = false;
        if capture.metadata {
            size_bytes = Some(metadata.len());
            modified_at_ns = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .and_then(|duration| i64::try_from(duration.as_nanos()).ok());
            metadata_captured = true;
        }
        if capture.content_hash {
            match hash_file_within_limit(&absolute, DEFAULT_MAX_HASH_FILE_BYTES) {
                Ok(Some(hash)) => content_sha256 = Some(hash),
                Ok(None) => {}
                Err(_) => return CurrentState::Inaccessible,
            }
        }
        CurrentState::Present(ObservedEntry {
            relative_path: relative.to_string(),
            path_key: key,
            entry_type,
            size_bytes,
            modified_at_ns,
            content_sha256,
            metadata_captured,
        })
    } else {
        CurrentState::Present(ObservedEntry {
            relative_path: relative.to_string(),
            path_key: key,
            entry_type,
            size_bytes: None,
            modified_at_ns: None,
            content_sha256: None,
            metadata_captured: false,
        })
    }
}

fn event_from_normalized(
    workspace_id: &WorkspaceId,
    session_id: &str,
    event: NormalizedEvent,
) -> EventRecord {
    let now = Timestamp::now();
    EventRecord {
        workspace_id: workspace_id.to_string(),
        session_id: Some(session_id.to_string()),
        kind: event.kind.as_str().to_string(),
        source: "watcher".to_string(),
        relative_path: event.relative_path,
        path_key: event.path_key,
        previous_relative_path: event.previous_relative_path,
        previous_path_key: event.previous_path_key,
        occurred_at: event.occurred_at,
        recorded_at: now,
        entry_type: event.entry_type.map(|kind| kind.as_str().to_string()),
        size_bytes: event.size_bytes.and_then(|value| i64::try_from(value).ok()),
        modified_at_ns: event.modified_at_ns,
        content_sha256: event.content_sha256,
        metadata_captured: event.metadata_captured,
    }
}

#[allow(clippy::too_many_arguments)]
fn accept_event(
    deduper: &mut Deduper,
    kind: EventKind,
    path_key: &str,
    previous_path_key: Option<String>,
    entry_type: Option<EntryType>,
    size_bytes: Option<u64>,
    modified_at_ns: Option<i64>,
    content_sha256: Option<&str>,
    counters: &mut SessionCounters,
) -> bool {
    let mut key = DedupKey::new(
        path_key,
        kind,
        entry_type,
        size_bytes,
        modified_at_ns,
        content_sha256.map(|hash| hash.to_string()),
    );
    if previous_path_key.is_some() {
        key = key.with_previous(previous_path_key);
    }
    if deduper.is_duplicate(&key, Instant::now()) {
        counters.duplicates_suppressed = counters.duplicates_suppressed.saturating_add(1);
        false
    } else {
        true
    }
}

fn touch_event(
    touched: &mut BTreeMap<String, Touched>,
    relative: String,
    raw: &RawFsEvent,
    modified: bool,
    pairs: &mut Vec<(String, String)>,
    old: Option<String>,
) {
    let entry = touched.entry(relative.clone()).or_insert(Touched {
        hint: Hint { modified: false },
        observed_at: raw.observed_at,
    });
    if modified {
        entry.hint.modified = true;
    }
    if let Some(old) = old {
        if old != relative {
            pairs.push((old, relative));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn process_raw_batch(
    workspace_id: &WorkspaceId,
    session_id: &str,
    root: &Path,
    rules: &IgnoreRuleSet,
    capture: CapturePolicy,
    raw_events: &[RawFsEvent],
    indexed_rows: &BTreeMap<String, ObservedFileRow>,
    deduper: &mut Deduper,
    counters: &mut SessionCounters,
) -> BatchResult {
    let mut result = BatchResult {
        events: Vec::new(),
        upserts: Vec::new(),
        delete_keys: Vec::new(),
    };
    let mut touched: BTreeMap<String, Touched> = BTreeMap::new();
    let mut rename_pairs: Vec<(String, String)> = Vec::new();

    for raw in raw_events {
        match raw.kind {
            RawEventKind::Renamed if raw.paths.len() >= 2 => {
                let old = relative_from_event(root, &raw.paths[0]);
                let new = relative_from_event(root, &raw.paths[1]);
                match (old, new) {
                    (Some(old), Some(new)) => {
                        let old_clone = old.clone();
                        touch_event(&mut touched, old, raw, false, &mut rename_pairs, None);
                        touch_event(
                            &mut touched,
                            new,
                            raw,
                            false,
                            &mut rename_pairs,
                            Some(old_clone),
                        );
                        for extra in raw.paths.iter().skip(2) {
                            if let Some(rel) = relative_from_event(root, extra) {
                                touch_event(&mut touched, rel, raw, true, &mut rename_pairs, None);
                            }
                        }
                    }
                    _ => {
                        for path in &raw.paths {
                            if let Some(rel) = relative_from_event(root, path) {
                                touch_event(&mut touched, rel, raw, true, &mut rename_pairs, None);
                            }
                        }
                    }
                }
            }
            RawEventKind::Created | RawEventKind::Removed => {
                for path in &raw.paths {
                    if let Some(rel) = relative_from_event(root, path) {
                        touch_event(&mut touched, rel, raw, false, &mut rename_pairs, None);
                    }
                }
            }
            RawEventKind::Modified | RawEventKind::Other => {
                for path in &raw.paths {
                    if let Some(rel) = relative_from_event(root, path) {
                        touch_event(&mut touched, rel, raw, true, &mut rename_pairs, None);
                    }
                }
            }
            RawEventKind::Renamed => {
                for path in &raw.paths {
                    if let Some(rel) = relative_from_event(root, path) {
                        touch_event(&mut touched, rel, raw, true, &mut rename_pairs, None);
                    }
                }
            }
        }
    }

    let mut current: BTreeMap<String, CurrentState> = BTreeMap::new();
    for relative in touched.keys() {
        current.insert(
            relative.clone(),
            inspect_current(root, relative, rules, capture),
        );
    }

    let mut handled: BTreeSet<String> = BTreeSet::new();

    // Rename detection: old path missing, new path present, and the indexed
    // state has the old path but not the new one.
    for (old_rel, new_rel) in &rename_pairs {
        if old_rel == new_rel || handled.contains(old_rel) || handled.contains(new_rel) {
            continue;
        }
        let old_key = path_key(old_rel);
        let new_key = path_key(new_rel);
        if indexed_rows.contains_key(&new_key) || rules.decide_unknown(old_rel).is_some() {
            continue;
        }
        let Some(previous) = indexed_rows.get(&old_key) else {
            continue;
        };
        if !matches!(current.get(old_rel), Some(CurrentState::Missing)) {
            continue;
        }
        let Some(CurrentState::Present(new_entry)) = current.get(new_rel) else {
            continue;
        };
        let touched_new = touched.get(new_rel);
        let observed_at = touched_new
            .map(|item| item.observed_at)
            .unwrap_or_else(Timestamp::now);
        if !accept_event(
            deduper,
            EventKind::Renamed,
            &new_key,
            Some(old_key.clone()),
            Some(new_entry.entry_type),
            new_entry.size_bytes,
            new_entry.modified_at_ns,
            new_entry.content_sha256.as_deref(),
            counters,
        ) {
            result.delete_keys.push(previous.path_key.clone());
            result
                .upserts
                .push(upsert_from_entry(new_entry, observed_at));
            handled.insert(old_rel.clone());
            handled.insert(new_rel.clone());
            continue;
        }
        let normalized = NormalizedEvent {
            kind: EventKind::Renamed,
            relative_path: new_rel.clone(),
            path_key: new_entry.path_key.clone(),
            previous_relative_path: Some(old_rel.clone()),
            previous_path_key: Some(old_key),
            occurred_at: observed_at,
            entry_type: Some(new_entry.entry_type),
            size_bytes: new_entry.size_bytes,
            modified_at_ns: new_entry.modified_at_ns,
            content_sha256: new_entry.content_sha256.clone(),
            metadata_captured: new_entry.metadata_captured,
        };
        result
            .events
            .push(event_from_normalized(workspace_id, session_id, normalized));
        result
            .upserts
            .push(upsert_from_entry(new_entry, observed_at));
        result.delete_keys.push(previous.path_key.clone());
        handled.insert(old_rel.clone());
        handled.insert(new_rel.clone());
    }

    for (relative, touched_item) in &touched {
        if handled.contains(relative) {
            continue;
        }
        let key = path_key(relative);
        match current.get(relative) {
            None | Some(CurrentState::Inaccessible) => {}
            Some(CurrentState::Excluded) => {
                counters.excluded_events = counters.excluded_events.saturating_add(1);
                if let Some(previous) = indexed_rows.get(&key) {
                    result.delete_keys.push(previous.path_key.clone());
                }
            }
            Some(CurrentState::Missing) => {
                if rules.decide_unknown(relative).is_some() {
                    counters.excluded_events = counters.excluded_events.saturating_add(1);
                    if let Some(previous) = indexed_rows.get(&key) {
                        result.delete_keys.push(previous.path_key.clone());
                    }
                    continue;
                }
                let Some(previous) = indexed_rows.get(&key) else {
                    continue;
                };
                let previous_sig = indexed_from_row(previous);
                let accepted = accept_event(
                    deduper,
                    EventKind::Deleted,
                    &key,
                    None,
                    Some(previous_sig.entry_type),
                    previous_sig.size_bytes,
                    previous_sig.modified_at_ns,
                    previous_sig.content_sha256.as_deref(),
                    counters,
                );
                result.delete_keys.push(previous.path_key.clone());
                if !accepted {
                    continue;
                }
                let normalized = NormalizedEvent {
                    kind: EventKind::Deleted,
                    relative_path: relative.clone(),
                    path_key: key.clone(),
                    previous_relative_path: None,
                    previous_path_key: None,
                    occurred_at: touched_item.observed_at,
                    entry_type: Some(previous_sig.entry_type),
                    size_bytes: previous_sig.size_bytes,
                    modified_at_ns: previous_sig.modified_at_ns,
                    content_sha256: previous_sig.content_sha256.clone(),
                    metadata_captured: previous_sig.metadata_captured,
                };
                result
                    .events
                    .push(event_from_normalized(workspace_id, session_id, normalized));
            }
            Some(CurrentState::Present(entry)) => {
                let new_sig = IndexedEntry::from(entry);
                match indexed_rows.get(&key) {
                    Some(previous) => {
                        let previous_sig = indexed_from_row(previous);
                        let changed = signatures_differ(&previous_sig, &new_sig);
                        let metadata_known =
                            previous_sig.metadata_captured && new_sig.metadata_captured;
                        let should_emit =
                            changed || (!metadata_known && touched_item.hint.modified);
                        if !should_emit {
                            continue;
                        }
                        let accepted = accept_event(
                            deduper,
                            EventKind::Modified,
                            &entry.path_key,
                            None,
                            Some(entry.entry_type),
                            entry.size_bytes,
                            entry.modified_at_ns,
                            entry.content_sha256.as_deref(),
                            counters,
                        );
                        if changed {
                            result
                                .upserts
                                .push(upsert_from_entry(entry, touched_item.observed_at));
                        }
                        if !accepted {
                            continue;
                        }
                        let normalized = NormalizedEvent {
                            kind: EventKind::Modified,
                            relative_path: entry.relative_path.clone(),
                            path_key: entry.path_key.clone(),
                            previous_relative_path: None,
                            previous_path_key: None,
                            occurred_at: touched_item.observed_at,
                            entry_type: Some(entry.entry_type),
                            size_bytes: entry.size_bytes,
                            modified_at_ns: entry.modified_at_ns,
                            content_sha256: entry.content_sha256.clone(),
                            metadata_captured: entry.metadata_captured,
                        };
                        result.events.push(event_from_normalized(
                            workspace_id,
                            session_id,
                            normalized,
                        ));
                        if !changed {
                            result
                                .upserts
                                .push(upsert_from_entry(entry, touched_item.observed_at));
                        }
                    }
                    None => {
                        let accepted = accept_event(
                            deduper,
                            EventKind::Created,
                            &entry.path_key,
                            None,
                            Some(entry.entry_type),
                            entry.size_bytes,
                            entry.modified_at_ns,
                            entry.content_sha256.as_deref(),
                            counters,
                        );
                        result
                            .upserts
                            .push(upsert_from_entry(entry, touched_item.observed_at));
                        if !accepted {
                            continue;
                        }
                        let normalized = NormalizedEvent {
                            kind: EventKind::Created,
                            relative_path: entry.relative_path.clone(),
                            path_key: entry.path_key.clone(),
                            previous_relative_path: None,
                            previous_path_key: None,
                            occurred_at: touched_item.observed_at,
                            entry_type: Some(entry.entry_type),
                            size_bytes: entry.size_bytes,
                            modified_at_ns: entry.modified_at_ns,
                            content_sha256: entry.content_sha256.clone(),
                            metadata_captured: entry.metadata_captured,
                        };
                        result.events.push(event_from_normalized(
                            workspace_id,
                            session_id,
                            normalized,
                        ));
                    }
                }
            }
        }
    }
    result
}

/// Path helper used in tests and diagnostics.
pub fn observer_lock_path(data_dir: &Path) -> PathBuf {
    lock_path(data_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::init::initialize;
    use crate::workspace_ops::{add_workspace, set_paused};

    fn rule_set(extra: &[&str]) -> IgnoreRuleSet {
        let patterns: Vec<String> = extra.iter().map(|item| item.to_string()).collect();
        IgnoreRuleSet::build(true, &patterns, None, None)
    }

    fn raw_event(kind: RawEventKind, path: PathBuf) -> RawFsEvent {
        RawFsEvent {
            kind,
            paths: vec![path],
            observed_at: Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
        }
    }

    fn sha256_hex(text: &str) -> String {
        use sha2::{Digest, Sha256};
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    #[test]
    fn metadata_and_hash_are_captured_only_when_the_scope_allows() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("a.txt"), "hello").unwrap();
        let workspace_id = WorkspaceId::generate();
        let rules = rule_set(&[]);
        let indexed = BTreeMap::new();

        // Metadata consent off, content hash off: no size, time or hash.
        let mut deduper = Deduper::default();
        let mut counters = SessionCounters::default();
        let batch = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            CapturePolicy {
                metadata: false,
                content_hash: false,
            },
            &[raw_event(RawEventKind::Created, root.join("a.txt"))],
            &indexed,
            &mut deduper,
            &mut counters,
        );
        assert_eq!(batch.events.len(), 1);
        let event = &batch.events[0];
        assert_eq!(event.kind, "created");
        assert_eq!(event.source, "watcher");
        assert!(!event.metadata_captured);
        assert_eq!(event.size_bytes, None);
        assert_eq!(event.modified_at_ns, None);
        assert_eq!(event.content_sha256, None);
        assert_eq!(batch.upserts.len(), 1);
        assert!(!batch.upserts[0].metadata_captured);

        // Metadata on, content hash off: metadata only.
        let mut deduper = Deduper::default();
        let mut counters = SessionCounters::default();
        let batch = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            CapturePolicy {
                metadata: true,
                content_hash: false,
            },
            &[raw_event(RawEventKind::Created, root.join("a.txt"))],
            &indexed,
            &mut deduper,
            &mut counters,
        );
        let event = &batch.events[0];
        assert!(event.metadata_captured);
        assert_eq!(event.size_bytes, Some(5));
        assert!(event.modified_at_ns.is_some());
        assert_eq!(event.content_sha256, None);

        // Content hash opt-in with metadata off: streamed SHA-256 only.
        let mut deduper = Deduper::default();
        let mut counters = SessionCounters::default();
        let batch = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            CapturePolicy {
                metadata: false,
                content_hash: true,
            },
            &[raw_event(RawEventKind::Created, root.join("a.txt"))],
            &indexed,
            &mut deduper,
            &mut counters,
        );
        let event = &batch.events[0];
        assert!(!event.metadata_captured);
        assert_eq!(event.size_bytes, None);
        assert_eq!(
            event.content_sha256.as_deref(),
            Some(sha256_hex("hello").as_str())
        );
        // The observer never changed the file.
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "hello"
        );
    }

    #[test]
    fn batch_handles_exclusions_rename_deletion_and_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("b.tmp"), "temp").unwrap();
        let workspace_id = WorkspaceId::generate();
        let rules = rule_set(&["*.tmp"]);
        let capture = CapturePolicy {
            metadata: true,
            content_hash: false,
        };
        let mut deduper = Deduper::default();
        let mut counters = SessionCounters::default();
        let batch = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            capture,
            &[raw_event(RawEventKind::Created, root.join("b.tmp"))],
            &BTreeMap::new(),
            &mut deduper,
            &mut counters,
        );
        assert!(batch.events.is_empty());
        assert!(batch.upserts.is_empty());
        assert_eq!(counters.excluded_events, 1);

        // Rename: old path indexed and missing, new path present.
        std::fs::write(root.join("old.txt"), "old").unwrap();
        let mut indexed = BTreeMap::new();
        let old_key = path_key("old.txt");
        let old_row = ObservedFileRow {
            path_key: old_key.clone(),
            relative_path: "old.txt".to_string(),
            entry_type: "file".to_string(),
            size_bytes: Some(3),
            modified_at_ns: Some(1),
            content_sha256: None,
            metadata_captured: true,
            first_observed_at: Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
            last_observed_at: Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
        };
        indexed.insert(old_key.clone(), old_row);
        std::fs::rename(root.join("old.txt"), root.join("new.txt")).unwrap();
        let mut rename_deduper = Deduper::default();
        let mut rename_counters = SessionCounters::default();
        let mut rename_event = raw_event(RawEventKind::Created, root.join("old.txt"));
        rename_event.kind = RawEventKind::Renamed;
        rename_event.paths = vec![root.join("old.txt"), root.join("new.txt")];
        let batch = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            capture,
            &[rename_event],
            &indexed,
            &mut rename_deduper,
            &mut rename_counters,
        );
        assert_eq!(batch.events.len(), 1, "{batch:?}");
        let event = &batch.events[0];
        assert_eq!(event.kind, "renamed");
        assert_eq!(event.relative_path, "new.txt");
        assert_eq!(event.previous_relative_path.as_deref(), Some("old.txt"));
        assert_eq!(event.previous_path_key.as_deref(), Some(old_key.as_str()));
        assert!(batch.delete_keys.contains(&old_key));
        assert_eq!(batch.upserts.len(), 1);
        assert_eq!(batch.upserts[0].relative_path, "new.txt");

        // Delete: indexed path missing from disk.
        std::fs::remove_file(root.join("old.txt")).ok();
        let gone_key = path_key("gone.txt");
        let mut deleted_index = BTreeMap::new();
        deleted_index.insert(
            gone_key.clone(),
            ObservedFileRow {
                path_key: gone_key.clone(),
                relative_path: "gone.txt".to_string(),
                entry_type: "file".to_string(),
                size_bytes: Some(4),
                modified_at_ns: Some(2),
                content_sha256: None,
                metadata_captured: true,
                first_observed_at: Timestamp::now(),
                last_observed_at: Timestamp::now(),
            },
        );
        let mut delete_deduper = Deduper::default();
        let mut delete_counters = SessionCounters::default();
        let batch = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            capture,
            &[raw_event(RawEventKind::Removed, root.join("gone.txt"))],
            &deleted_index,
            &mut delete_deduper,
            &mut delete_counters,
        );
        assert_eq!(batch.events.len(), 1);
        assert_eq!(batch.events[0].kind, "deleted");
        assert_eq!(batch.events[0].relative_path, "gone.txt");
        assert!(batch.delete_keys.contains(&gone_key));

        // Dedup: repeated identical modified hints with metadata off are
        // suppressed once inside the bounded window, and counted.
        std::fs::write(root.join("a.txt"), "abc").unwrap();
        let no_meta = CapturePolicy {
            metadata: false,
            content_hash: false,
        };
        let mut dedup = Deduper::new(Duration::from_secs(30), 16);
        let mut dedup_counters = SessionCounters::default();
        let first = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            no_meta,
            &[raw_event(RawEventKind::Created, root.join("a.txt"))],
            &BTreeMap::new(),
            &mut dedup,
            &mut dedup_counters,
        );
        assert_eq!(first.events.len(), 1);
        let mut state = BTreeMap::new();
        for row in &first.upserts {
            state.insert(row.path_key.clone(), row.clone());
        }
        let second = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            no_meta,
            &[raw_event(RawEventKind::Modified, root.join("a.txt"))],
            &state,
            &mut dedup,
            &mut dedup_counters,
        );
        assert_eq!(second.events.len(), 1);
        assert_eq!(second.events[0].kind, "modified");
        for row in &second.upserts {
            state.insert(row.path_key.clone(), row.clone());
        }
        let third = process_raw_batch(
            &workspace_id,
            "obs_test",
            &root,
            &rules,
            no_meta,
            &[raw_event(RawEventKind::Modified, root.join("a.txt"))],
            &state,
            &mut dedup,
            &mut dedup_counters,
        );
        assert!(third.events.is_empty());
        assert_eq!(dedup_counters.duplicates_suppressed, 1);
        assert_eq!(dedup.len(), 2);
    }

    #[tokio::test]
    async fn observation_refuses_paused_and_scope_without_filesystem_events() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("store");
        initialize(Some(&home)).await.unwrap();
        let project = temp.path().join("scope-ws");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("src/a.txt"), "a").unwrap();
        let app = App::open(Some(&home)).await.unwrap();
        let workspace = add_workspace(&app, &project, "Scope Alpha", true, false)
            .await
            .unwrap();

        // Simulate a stored scope that does not include filesystem events.
        sqlx::query("UPDATE workspaces SET observe_events = 0 WHERE id = ?1")
            .bind(workspace.id.as_str())
            .execute(app.db.pool())
            .await
            .unwrap();
        let err = run_observer(&app, "Scope Alpha").await.unwrap_err();
        assert!(matches!(err, AppError::ScopeNotConsented { .. }), "{err}");
        assert_eq!(err.code(), "scope_not_consented");
        assert_eq!(err.exit_code(), 5);
        assert!(err.hint().is_some());

        sqlx::query("UPDATE workspaces SET observe_events = 1 WHERE id = ?1")
            .bind(workspace.id.as_str())
            .execute(app.db.pool())
            .await
            .unwrap();
        set_paused(&app, "Scope Alpha", true).await.unwrap();
        let err = run_observer(&app, "Scope Alpha").await.unwrap_err();
        assert!(matches!(err, AppError::WorkspacePaused { .. }), "{err}");
        assert_eq!(err.code(), "workspace_paused");
        assert_eq!(err.exit_code(), 4);
        assert!(err.hint().unwrap().contains("resume"));
        assert_eq!(
            inspector_state(&app).await,
            "not_running",
            "refused starts must not leave a lock"
        );
        app.close().await;
    }

    async fn inspector_state(app: &App) -> &'static str {
        observer_status(app)
            .await
            .map(|outcome| outcome.state)
            .unwrap_or("unknown")
    }

    #[tokio::test]
    async fn running_observer_respects_stored_metadata_and_hash_scope() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("store");
        initialize(Some(&home)).await.unwrap();
        let project = temp.path().join("hash-ws");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("base.txt"), "base").unwrap();
        let app = App::open(Some(&home)).await.unwrap();
        let workspace = add_workspace(&app, &project, "Hash Alpha", true, true)
            .await
            .unwrap();
        // Stored scope: filesystem events on, metadata OFF, content hash ON.
        sqlx::query("UPDATE workspaces SET observe_metadata = 0, content_hash = 1 WHERE id = ?1")
            .bind(workspace.id.as_str())
            .execute(app.db.pool())
            .await
            .unwrap();

        let app_for_task = app.clone();
        let handle = tokio::spawn(async move { run_observer(&app_for_task, "Hash Alpha").await });
        let running_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = observer_status(&app).await.unwrap();
            // Also wait for the startup baseline scan to finish. If the file is
            // created while that scan is still running, the scan indexes it and
            // the watcher hint is recorded as `modified`, not `created`.
            let baseline_done = status
                .observation
                .as_ref()
                .map(|view| view.checkpoint.is_some())
                .unwrap_or(false);
            if status.state == "running" && baseline_done {
                break;
            }
            if Instant::now() >= running_deadline {
                panic!("observer did not start");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        std::fs::write(project.join("note.txt"), "hello").unwrap();
        let events_deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = observer_status(&app).await.unwrap();
            if status
                .observation
                .as_ref()
                .map(|view| view.events >= 1)
                .unwrap_or(false)
            {
                break;
            }
            if Instant::now() >= events_deadline {
                panic!("observer did not record the event");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let stop = stop_observer(&app).await.unwrap();
        assert!(stop.stopped);
        let outcome = handle.await.unwrap().unwrap();
        assert_eq!(outcome.stop_reason, "stop_requested");
        assert!(outcome.events_recorded >= 1);

        let repo = ObservationRepository::new(&app.db);
        let events = repo.list_events(&workspace.id).await.unwrap();
        let note = events
            .iter()
            .find(|event| event.relative_path == "note.txt" && event.kind == "created")
            .unwrap_or_else(|| panic!("created event for note.txt missing: {events:?}"));
        assert_eq!(note.source, "watcher");
        assert!(!note.metadata_captured);
        assert_eq!(note.size_bytes, None);
        assert_eq!(note.modified_at_ns, None);
        assert_eq!(
            note.content_sha256.as_deref(),
            Some(sha256_hex("hello").as_str())
        );
        let observed = repo.load_observed(&workspace.id).await.unwrap();
        let note_row = observed
            .values()
            .find(|row| row.relative_path == "note.txt")
            .expect("indexed note.txt missing");
        assert!(!note_row.metadata_captured);
        assert_eq!(note_row.size_bytes, None);
        assert_eq!(
            note_row.content_sha256.as_deref(),
            Some(sha256_hex("hello").as_str())
        );
        let base_row = observed
            .values()
            .find(|row| row.relative_path == "base.txt")
            .expect("indexed base.txt missing");
        assert!(!base_row.metadata_captured);
        assert_eq!(base_row.size_bytes, None);
        assert_eq!(
            base_row.content_sha256.as_deref(),
            Some(sha256_hex("base").as_str())
        );
        assert_eq!(
            std::fs::read_to_string(project.join("note.txt")).unwrap(),
            "hello"
        );
        app.close().await;
    }

    #[test]
    fn relative_paths_accept_plain_and_verbatim_prefixes() {
        let root = Path::new("/synthetic/root");
        assert_eq!(
            relative_from_event(root, Path::new("/synthetic/root/src/a.txt")).as_deref(),
            Some("src/a.txt")
        );
        assert!(relative_from_event(root, Path::new("/synthetic/other/a.txt")).is_none());
        assert!(relative_from_event(root, root).is_none());
        assert!(relative_from_event(root, Path::new("/synthetic/root/a/../b")).is_none());
    }
}
