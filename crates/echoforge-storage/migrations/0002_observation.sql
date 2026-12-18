-- ECHOFORGE schema version 2 (M2: observation index, events, checkpoints,
-- sessions and honestly recorded observation gaps).
-- Events are append-only hints plus reconciliation results. Ordering uses
-- wall-clock UTC timestamps and the monotonic event_order tie-breaker.

UPDATE meta SET value = '2' WHERE key = 'data_model_version';

CREATE TABLE observer_sessions (
    session_id TEXT PRIMARY KEY NOT NULL,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    pid INTEGER NOT NULL CHECK (pid > 0),
    status TEXT NOT NULL CHECK (status IN ('running', 'stopped', 'failed')),
    started_at TEXT NOT NULL,
    heartbeat_at TEXT NOT NULL,
    stopped_at TEXT,
    stop_reason TEXT,
    queue_capacity INTEGER NOT NULL CHECK (queue_capacity >= 16),
    events_recorded INTEGER NOT NULL DEFAULT 0 CHECK (events_recorded >= 0),
    duplicates_suppressed INTEGER NOT NULL DEFAULT 0 CHECK (duplicates_suppressed >= 0),
    excluded_events INTEGER NOT NULL DEFAULT 0 CHECK (excluded_events >= 0),
    dropped_notifications INTEGER NOT NULL DEFAULT 0 CHECK (dropped_notifications >= 0),
    reconcile_count INTEGER NOT NULL DEFAULT 0 CHECK (reconcile_count >= 0),
    last_reconcile_completed_at TEXT,
    CHECK (
        (status = 'running' AND stopped_at IS NULL)
        OR (status <> 'running' AND stopped_at IS NOT NULL)
    )
) STRICT;

CREATE UNIQUE INDEX idx_one_running_observer ON observer_sessions (status) WHERE status = 'running';
CREATE INDEX idx_observer_sessions_started ON observer_sessions (started_at);

CREATE TABLE events (
    event_order INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    session_id TEXT REFERENCES observer_sessions(session_id) ON DELETE SET NULL,
    kind TEXT NOT NULL CHECK (kind IN ('created', 'modified', 'deleted', 'renamed')),
    source TEXT NOT NULL CHECK (source IN ('watcher', 'reconciliation')),
    relative_path TEXT NOT NULL,
    path_key TEXT NOT NULL,
    previous_relative_path TEXT,
    previous_path_key TEXT,
    occurred_at TEXT NOT NULL,
    recorded_at TEXT NOT NULL,
    entry_type TEXT CHECK (entry_type IS NULL OR entry_type IN ('file', 'dir', 'symlink', 'other')),
    size_bytes INTEGER CHECK (size_bytes IS NULL OR size_bytes >= 0),
    modified_at_ns INTEGER,
    content_sha256 TEXT,
    metadata_captured INTEGER NOT NULL CHECK (metadata_captured IN (0, 1)),
    CHECK (
        (kind = 'renamed' AND previous_relative_path IS NOT NULL AND previous_path_key IS NOT NULL)
        OR (kind <> 'renamed' AND previous_relative_path IS NULL AND previous_path_key IS NULL)
    )
) STRICT;

CREATE INDEX idx_events_workspace_order ON events (workspace_id, event_order);
CREATE INDEX idx_events_workspace_path ON events (workspace_id, path_key, event_order);

CREATE TABLE observed_files (
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    path_key TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    entry_type TEXT NOT NULL CHECK (entry_type IN ('file', 'dir', 'symlink', 'other')),
    size_bytes INTEGER CHECK (size_bytes IS NULL OR size_bytes >= 0),
    modified_at_ns INTEGER,
    content_sha256 TEXT,
    metadata_captured INTEGER NOT NULL CHECK (metadata_captured IN (0, 1)),
    first_observed_at TEXT NOT NULL,
    last_observed_at TEXT NOT NULL,
    PRIMARY KEY (workspace_id, path_key)
) STRICT;

CREATE INDEX idx_observed_files_workspace ON observed_files (workspace_id);

CREATE TABLE observation_checkpoints (
    workspace_id TEXT PRIMARY KEY NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    last_reconcile_started_at TEXT NOT NULL,
    last_reconcile_completed_at TEXT,
    last_reconcile_complete INTEGER NOT NULL CHECK (last_reconcile_complete IN (0, 1)),
    last_reconcile_reason TEXT NOT NULL
        CHECK (last_reconcile_reason IN ('startup', 'periodic', 'queue_overflow')),
    reconcile_needed INTEGER NOT NULL CHECK (reconcile_needed IN (0, 1)),
    last_scanned_entries INTEGER NOT NULL CHECK (last_scanned_entries >= 0),
    last_changed_entries INTEGER NOT NULL CHECK (last_changed_entries >= 0),
    last_event_order INTEGER NOT NULL DEFAULT 0 CHECK (last_event_order >= 0),
    updated_at TEXT NOT NULL
) STRICT;

CREATE TABLE observation_gaps (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    session_id TEXT REFERENCES observer_sessions(session_id) ON DELETE SET NULL,
    reason TEXT NOT NULL CHECK (reason IN ('queue_overflow', 'observer_restart', 'scan_incomplete')),
    started_at TEXT NOT NULL,
    ended_at TEXT,
    dropped_count INTEGER NOT NULL DEFAULT 0 CHECK (dropped_count >= 0),
    recovered_changes INTEGER NOT NULL DEFAULT 0 CHECK (recovered_changes >= 0),
    recovered_by_reconciliation INTEGER NOT NULL CHECK (recovered_by_reconciliation IN (0, 1)),
    detail TEXT,
    CHECK (ended_at IS NULL OR ended_at >= started_at)
) STRICT;

CREATE INDEX idx_observation_gaps_workspace ON observation_gaps (workspace_id, ended_at);
