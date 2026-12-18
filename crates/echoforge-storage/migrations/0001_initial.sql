-- ECHOFORGE schema version 1 (M1: workspace enrollment and consent scope).
-- Timestamps are UTC RFC 3339 strings with a trailing Z.
-- STRICT tables reject values of the wrong type.
-- Foreign keys are enabled per connection and verified by the storage layer.

CREATE TABLE meta (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

INSERT INTO meta (key, value) VALUES ('data_model_version', '1');

CREATE TABLE workspaces (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE,
    display_path TEXT NOT NULL,
    canonical_path TEXT NOT NULL,
    path_key TEXT NOT NULL UNIQUE,
    status TEXT NOT NULL CHECK (status IN ('active', 'paused')),
    consent_granted_at TEXT NOT NULL,
    observe_events INTEGER NOT NULL CHECK (observe_events IN (0, 1)),
    observe_metadata INTEGER NOT NULL CHECK (observe_metadata IN (0, 1)),
    content_hash INTEGER NOT NULL CHECK (content_hash IN (0, 1)),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    paused_at TEXT,
    CHECK (
        (status = 'paused' AND paused_at IS NOT NULL)
        OR (status = 'active' AND paused_at IS NULL)
    )
) STRICT;

CREATE TABLE workspace_excludes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    pattern TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (workspace_id, pattern)
) STRICT;

CREATE INDEX idx_workspace_excludes_workspace ON workspace_excludes (workspace_id);
