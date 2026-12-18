# Data model

Current data model version: **1** (`meta.data_model_version = '1'`). Schema migrations are embedded in `echoforge-storage/migrations/` and recorded by SQLx in `_sqlx_migrations` with checksums.

## Conventions

- **Storage:** SQLite `STRICT` tables in `echoforge.db` inside the data directory. WAL journal, `synchronous=FULL`, `foreign_keys=ON`, `busy_timeout=5s`.
- **Timestamps:** stored as UTC RFC 3339 text with exactly millisecond precision and a trailing `Z`, for example `2026-12-18T04:30:30.123Z`. Human output converts to local time and shows the UTC offset. Ordering never depends on the local timezone.
- **IDs:** opaque text. Workspace IDs are `ws_` followed by 32 lowercase hexadecimal digits (UUID v4, generated once, never reused). References in the CLI may use the full ID, a unique prefix, or the unique display name.
- **Paths:** stored as UTF-8 text. Each workspace stores `display_path` (absolute path as enrolled), `canonical_path` (symlinks and junctions resolved, Windows verbatim prefix removed) and `path_key` (normalised identity key used for uniqueness). Non-UTF-8 paths are rejected at enrollment.
- **Booleans:** stored as integer `0`/`1` with a `CHECK` constraint.

## Table `meta`

Key/value metadata.

| Column | Type | Notes |
| --- | --- | --- |
| `key` | TEXT PRIMARY KEY | `data_model_version` is the only key in v1 |
| `value` | TEXT NOT NULL | `'1'` for data model version 1 |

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
- Observation categories are explicit: filesystem events and metadata are enabled by enrollment consent; content hashing requires the separate `--content-hash` opt-in.
- `active → paused` sets `paused_at` and `updated_at`. `paused → active` clears `paused_at` and sets `updated_at`. Pausing a paused workspace or resuming an active one is an error (exit code 4).
- Workspace rows are deleted only by `workspace forget --confirm` in a transaction, after which `workspace_excludes` rows cascade.

## Table `workspace_excludes`

Per-workspace exclusion patterns. Created here for M2's ignore rules; the M1 CLI does not yet add patterns (the table is exercised by storage tests through cascade deletion).

| Column | Type | Notes |
| --- | --- | --- |
| `id` | INTEGER PRIMARY KEY AUTOINCREMENT | Internal ID |
| `workspace_id` | TEXT NOT NULL | References `workspaces(id)` with `ON DELETE CASCADE` |
| `pattern` | TEXT NOT NULL | Exclusion pattern (interpretation defined in M2, WP-009) |
| `created_at` | TEXT NOT NULL | UTC creation time |

Unique constraint: `(workspace_id, pattern)`. Index: `idx_workspace_excludes_workspace (workspace_id)`.

## Schema migrations

- Migrations are forward-only SQL files in `echoforge-storage/migrations/` and are embedded into the binary with `sqlx::migrate!`.
- `0001_initial.sql` creates everything above. It is the only migration in this build.
- Only `echoforge init` applies migrations. Normal commands check that the applied migration count equals the binary's embedded count and that the data model version is supported; otherwise they return `schema_out_of_date` with a hint to run `echoforge init`.
- Never edit an applied migration. Add a new numbered migration and a forward migration test. Destructive migrations must require a backup and explicit confirmation before they are added (WP-038); none exist in v1.
- SQLx records checksums in `_sqlx_migrations` and refuses modified applied migrations.

## Backups

Backups do not add a table or change the data model version (still **1**).

- `echoforge backup create` writes `<name>.db`, a standalone SQLite file created by `VACUUM INTO`. It contains the same tables and rows as `echoforge.db` plus `_sqlx_migrations`, data model version `1`, and no WAL requirement. The backup file passes `PRAGMA integrity_check` and `PRAGMA foreign_key_check` on its own.
- Beside it is `<name>.db.manifest.json`, a separate JSON document (not stored inside the database, so the database hash is self-contained). Its fields are documented in [CLI_REFERENCE.md](CLI_REFERENCE.md#echoforge-backup-create---output-path).
- `integrity.row_counts` covers every table in `sqlite_master` where `type = 'table'` and the name does not start with `sqlite_`, sorted by name. In v1 that is `_sqlx_migrations`, `meta`, `workspaces` and `workspace_excludes`.
- A backup is valid only when both files are present and match. Verification is read-only; it never changes either file or the live database.
- Backups are versioned by the manifest `schema_version` (format) and the database `meta.data_model_version` (schema). A backup from a future data model version or a newer manifest schema is refused by `backup verify` in this build.

## Planned tables (not present yet)

Events, snapshots, snapshot entries, environment fingerprints, baselines, drift findings, checkpoints and graph projections arrive with their milestones (M2–M9). They will be added as new tables in new migrations; this document will be updated with each one. No empty placeholder tables exist in v1.
