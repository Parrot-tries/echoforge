# Data model

Current data model version: **2** (`meta.data_model_version = '2'`). Schema migrations are embedded in `echoforge-storage/migrations/` and recorded by SQLx in `_sqlx_migrations` with checksums. This build embeds two migrations: `0001_initial.sql` (M1) and `0002_observation.sql` (M2).

## Conventions

- **Storage:** SQLite `STRICT` tables in `echoforge.db` inside the data directory. WAL journal, `synchronous=FULL`, `foreign_keys=ON`, `busy_timeout=5s`.
- **Timestamps:** stored as UTC RFC 3339 text with exactly millisecond precision and a trailing `Z`, for example `2026-12-18T04:30:30.123Z`. Human output converts to local time and shows the UTC offset. Ordering never depends on the local timezone.
- **IDs:** opaque text. Workspace IDs are `ws_` followed by 32 lowercase hexadecimal digits (UUID v4, generated once, never reused). Observer session IDs are `obs_` followed by 32 lowercase hexadecimal digits. References in the CLI may use the full ID, a unique prefix, or the unique display name.
- **Paths:** stored as UTF-8 text. Each workspace stores `display_path` (absolute path as enrolled), `canonical_path` (symlinks and junctions resolved, Windows verbatim prefix removed) and `path_key` (normalised identity key used for uniqueness). Non-UTF-8 paths are rejected at enrollment and skipped (recorded as inaccessible) during scanning. Event and indexed paths are workspace-relative with forward slashes and are accompanied by a normalised `path_key`.
- **Booleans:** stored as integer `0`/`1` with a `CHECK` constraint.

## Table `meta`

Key/value metadata.

| Column | Type | Notes |
| --- | --- | --- |
| `key` | TEXT PRIMARY KEY | `data_model_version` is the only key |
| `value` | TEXT NOT NULL | `'2'` for data model version 2 (migration `0002_observation.sql` updates it from `'1'`) |

## Table `workspaces`

One row per explicitly enrolled workspace. Created only by `workspace add` with `--consent`.

| Column | Type | Constraints | Meaning |
| --- | --- | --- | --- |
| `id` | TEXT | PRIMARY KEY, `ws_` + 32 hex | Stable workspace ID |
| `name` | TEXT | NOT NULL | Display name as entered (trimmed) |
| `name_key` | TEXT | NOT NULL, UNIQUE | Trimmed, NFC, lower-cased name for case-insensitive uniqueness |
| `display_path` | TEXT | NOT NULL | Absolute path chosen by the user (symlinks not resolved) |
| `canonical_path` | TEXT | NOT NULL | Resolved path with verbatim prefix removed |
| `path_key` | TEXT | NOT NULL, UNIQUE | Normalised identity key (forward slashes, collapsed separators, NFC, lower-case on Windows) |
| `status` | TEXT | NOT NULL, `CHECK IN ('active','paused')` | Lifecycle state |
| `consent_granted_at` | TEXT | NOT NULL | UTC timestamp when explicit consent was recorded |
| `observe_events` | INTEGER | NOT NULL, `CHECK IN (0,1)` | Filesystem event observation opt-in |
| `observe_metadata` | INTEGER | NOT NULL, `CHECK IN (0,1)` | File metadata observation opt-in |
| `content_hash` | INTEGER | NOT NULL, `CHECK IN (0,1)` | SHA-256 content fingerprint opt-in (default 0 / off) |
| `created_at` | TEXT | NOT NULL | UTC creation time |
| `updated_at` | TEXT | NOT NULL | UTC last change time |
| `paused_at` | TEXT | NULL | UTC pause time; non-null exactly when `status='paused'` (table `CHECK`) |

### Invariants

- `status = 'paused'` iff `paused_at IS NOT NULL`. A row without that relationship is rejected by SQLite.
- `path_key` and `name_key` are unique, so the same directory cannot be enrolled twice under different names, and two workspaces cannot share a name differing only by case or Unicode composition.
- Observation categories are explicit: `observe_events` is required for `observe start` (`scope_not_consented`, exit 5, otherwise); `observe_metadata` controls whether size and modification time are stored; `content_hash` controls whether SHA-256 content fingerprints are computed (off unless `--content-hash` was passed at enrollment).
- `active → paused` sets `paused_at` and `updated_at`. `paused → active` clears `paused_at` and sets `updated_at`. Pausing a paused workspace or resuming an active one is an error (exit code 4). A running observer checks workspace status about every 500 ms and stops with reason `workspace_paused` or `workspace_removed`.
- Workspace rows are deleted only by `workspace forget --confirm` in a transaction; every observation table and `workspace_excludes` cascade on delete.

## Table `workspace_excludes`

Per-workspace explicit exclusion rules. Applied before `.echoforgeignore` and built-in rules. Patterns are validated before insertion (forward slashes only; no `!` negation or `\`; max 256 characters; no empty, `.` or `..` segments). See [CLI_REFERENCE.md](CLI_REFERENCE.md) for the matching syntax.

| Column | Type | Notes |
| --- | --- | --- |
| `id` | INTEGER PRIMARY KEY AUTOINCREMENT | Internal ID |
| `workspace_id` | TEXT NOT NULL | References `workspaces(id)` with `ON DELETE CASCADE` |
| `pattern` | TEXT NOT NULL | Validated ignore pattern; unique per workspace |
| `created_at` | TEXT NOT NULL | UTC creation time |

Unique constraint: `(workspace_id, pattern)`. Index: `idx_workspace_excludes_workspace (workspace_id)`.

## Table `observer_sessions`

One row per `observe start` run (migration `0002_observation.sql`).

| Column | Type | Notes |
| --- | --- | --- |
| `session_id` | TEXT PRIMARY KEY | `obs_` + 32 hex |
| `workspace_id` | TEXT NOT NULL | References `workspaces(id)` `ON DELETE CASCADE` |
| `pid` | INTEGER NOT NULL, `CHECK (pid > 0)` | Process ID that held the observer lock |
| `status` | TEXT NOT NULL, `CHECK IN ('running','stopped','failed')` | Running is unique (partial index below) |
| `started_at`, `heartbeat_at` | TEXT NOT NULL | UTC start and last progress/heartbeat |
| `stopped_at` | TEXT NULL | Non-null exactly when `status <> 'running'` (table `CHECK`) |
| `stop_reason` | TEXT NULL | `stop_requested`, `interrupted`, `workspace_paused`, `workspace_removed`, `scope_not_consented`, `observer_error`, `stale_lock_cleared`, `stale_session_cleared`, ... |
| `queue_capacity` | INTEGER NOT NULL, `CHECK (>= 16)` | Configured `max_pending_events` used for this run |
| `events_recorded` | INTEGER NOT NULL `>= 0` | Events committed by this session (watcher batches and reconciliations) |
| `duplicates_suppressed` | INTEGER NOT NULL `>= 0` | Repeated identical notifications suppressed by the bounded deduper |
| `excluded_events` | INTEGER NOT NULL `>= 0` | Touched paths skipped because an ignore rule matched |
| `dropped_notifications` | INTEGER NOT NULL `>= 0` | Hints lost because the bounded queue was full or the watcher errored |
| `reconcile_count` | INTEGER NOT NULL `>= 0` | Reconciliations run by this session |
| `last_reconcile_completed_at` | TEXT NULL | UTC completion of the last reconciliation |

Indexes: `idx_one_running_observer UNIQUE ON observer_sessions(status) WHERE status = 'running'` (at most one live session), `idx_observer_sessions_started (started_at)`.

## Table `events`

Append-only change log. Events are normalized changes derived from watcher hints plus reconciliation scans; they are not a complete proof of every filesystem operation.

| Column | Type | Notes |
| --- | --- | --- |
| `event_order` | INTEGER PRIMARY KEY AUTOINCREMENT | Strict monotonic order within a workspace; tie-breaker when timestamps are equal |
| `workspace_id` | TEXT NOT NULL | References `workspaces(id)` `ON DELETE CASCADE` |
| `session_id` | TEXT NULL | References `observer_sessions(session_id)` `ON DELETE SET NULL` |
| `kind` | TEXT NOT NULL, `CHECK IN ('created','modified','deleted','renamed')` | Normalized change kind |
| `source` | TEXT NOT NULL, `CHECK IN ('watcher','reconciliation')` | Origin of the observation |
| `relative_path` | TEXT NOT NULL | Workspace-relative path (new path for a rename) |
| `path_key` | TEXT NOT NULL | Normalised identity key for `relative_path` |
| `previous_relative_path`, `previous_path_key` | TEXT NULL | Required together exactly when `kind = 'renamed'` (table `CHECK`) |
| `occurred_at` | TEXT NOT NULL | Hint time (UTC) or reconciliation time |
| `recorded_at` | TEXT NOT NULL | When ECHOFORGE committed the event (UTC) |
| `entry_type` | TEXT NULL, `CHECK IN ('file','dir','symlink','other')` | Coarse entry type |
| `size_bytes` | INTEGER NULL `>= 0` | Only when metadata consent is on; null otherwise |
| `modified_at_ns` | INTEGER NULL | Only when metadata consent is on; null otherwise |
| `content_sha256` | TEXT NULL | Streamed SHA-256 hex digest only when content-hash consent is on and the file was within the hash size limit |
| `metadata_captured` | INTEGER NOT NULL `CHECK IN (0,1)` | Whether size/mtime were captured for this event |

Indexes: `idx_events_workspace_order (workspace_id, event_order)`, `idx_events_workspace_path (workspace_id, path_key, event_order)`.

## Table `observed_files`

Last indexed filesystem state per workspace, updated from watcher batches and reconciliation scans in the same transaction as their events.

| Column | Type | Notes |
| --- | --- | --- |
| `workspace_id` | TEXT NOT NULL | References `workspaces(id)` `ON DELETE CASCADE` |
| `path_key` | TEXT NOT NULL | Primary key with `workspace_id` |
| `relative_path` | TEXT NOT NULL | Workspace-relative path |
| `entry_type` | TEXT NOT NULL, `CHECK IN ('file','dir','symlink','other')` | Coarse entry type; symlinks are recorded, never traversed |
| `size_bytes` | INTEGER NULL `>= 0` | Only when metadata consent is on; null otherwise |
| `modified_at_ns` | INTEGER NULL | Only when metadata consent is on; null otherwise |
| `content_sha256` | TEXT NULL | Only when content-hash consent is on |
| `metadata_captured` | INTEGER NOT NULL `CHECK IN (0,1)` | Whether metadata was captured |
| `first_observed_at`, `last_observed_at` | TEXT NOT NULL | UTC; `first_observed_at` is preserved across updates |

Index: `idx_observed_files_workspace (workspace_id)`.

## Table `observation_checkpoints`

One row per workspace that has been reconciled at least once.

| Column | Type | Notes |
| --- | --- | --- |
| `workspace_id` | TEXT PRIMARY KEY | References `workspaces(id)` `ON DELETE CASCADE` |
| `last_reconcile_started_at` | TEXT NOT NULL | UTC start |
| `last_reconcile_completed_at` | TEXT NULL | UTC completion; null while a reconcile has not completed |
| `last_reconcile_complete` | INTEGER NOT NULL `CHECK IN (0,1)` | False when limits or inaccessible/escaping paths made the scan incomplete |
| `last_reconcile_reason` | TEXT NOT NULL `CHECK IN ('startup','periodic','queue_overflow')` | Why the reconciliation ran |
| `reconcile_needed` | INTEGER NOT NULL `CHECK IN (0,1)` | Set by queue overflow, incomplete scans and startup gap; cleared by a complete scan |
| `last_scanned_entries` | INTEGER NOT NULL `>= 0` | Entries observed in the last scan |
| `last_changed_entries` | INTEGER NOT NULL `>= 0` | Events recorded by the last reconciliation |
| `last_event_order` | INTEGER NOT NULL `>= 0` | Highest event order accounted for by the observer |
| `updated_at` | TEXT NOT NULL | UTC last checkpoint update |

## Table `observation_gaps`

Explicitly recorded periods or scans where observation was incomplete. Gaps are never presented as unchanged state.

| Column | Type | Notes |
| --- | --- | --- |
| `id` | INTEGER PRIMARY KEY AUTOINCREMENT | Internal ID |
| `workspace_id` | TEXT NOT NULL | References `workspaces(id)` `ON DELETE CASCADE` |
| `session_id` | TEXT NULL | References `observer_sessions(session_id)` `ON DELETE SET NULL` |
| `reason` | TEXT NOT NULL, `CHECK IN ('queue_overflow','observer_restart','scan_incomplete')` | Kind of gap |
| `started_at` | TEXT NOT NULL | UTC start of the gap or scan |
| `ended_at` | TEXT NULL | UTC recovery time; null while open; `CHECK (ended_at IS NULL OR ended_at >= started_at)` |
| `dropped_count` | INTEGER NOT NULL `>= 0` | Hints lost for `queue_overflow` |
| `recovered_changes` | INTEGER NOT NULL `>= 0` | Changes recorded when reconciliation recovered the gap |
| `recovered_by_reconciliation` | INTEGER NOT NULL `CHECK IN (0,1)` | True when a reconciliation closed the gap |
| `detail` | TEXT NULL | Human-readable explanation (no file contents) |

Index: `idx_observation_gaps_workspace (workspace_id, ended_at)`.

A complete reconciliation recovers open gaps of all three reasons with the number of changes recorded by that scan. An incomplete scan inserts a new `scan_incomplete` gap and leaves existing open gaps open.

## Schema migrations

- Migrations are forward-only SQL files in `echoforge-storage/migrations/` and are embedded into the binary with `sqlx::migrate!`.
- `0001_initial.sql` creates `meta`, `workspaces` and `workspace_excludes`. `0002_observation.sql` updates `meta.data_model_version` to `'2'` and creates the observation tables above. `0001_initial.sql` is never edited.
- Only `echoforge init` applies migrations. Normal commands check that the applied migration count equals the binary's embedded count (2) and that the data model version is supported (2); otherwise they return `schema_out_of_date` with a hint to run `echoforge init`. An M1 store (data model version 1, one migration) must run `echoforge init` to upgrade to version 2.
- Never edit an applied migration. Add a new numbered migration and a forward migration test. Destructive migrations must require a backup and explicit confirmation before they are added (WP-038); none exist in v2.
- SQLx records checksums in `_sqlx_migrations` and refuses modified applied migrations.

## Backups

Backups do not add a table or change the data model version (still **2**).

- `echoforge backup create` writes `<name>.db`, a standalone SQLite file created by `VACUUM INTO`. It contains the same tables and rows as `echoforge.db` plus `_sqlx_migrations`, data model version `2`, and no WAL requirement. The backup file passes `PRAGMA integrity_check` and `PRAGMA foreign_key_check` on its own.
- Beside it is `<name>.db.manifest.json`, a separate JSON document (not stored inside the database, so the database hash is self-contained). Its fields are documented in [CLI_REFERENCE.md](CLI_REFERENCE.md#echoforge-backup-create---output-path).
- `integrity.row_counts` covers every table in `sqlite_master` where `type = 'table'` and the name does not start with `sqlite_`, sorted by name. In v2 that is `_sqlx_migrations`, `events`, `meta`, `observation_checkpoints`, `observation_gaps`, `observed_files`, `observer_sessions`, `workspace_excludes` and `workspaces`.
- A backup is valid only when both files are present and match. Verification is read-only; it never changes either file or the live database.
- Backups are versioned by the manifest `schema_version` (format) and the database `meta.data_model_version` (schema). A backup from a future data model version or a newer manifest schema is refused by `backup verify` in this build; this build expects data model version 2 and two applied migrations.

## Planned tables (not present yet)

Snapshots, snapshot entries, environment fingerprints, baselines, drift findings and graph projections arrive with their milestones (M4–M8). They will be added as new tables in new migrations; this document will be updated with each one. No empty placeholder tables exist.
