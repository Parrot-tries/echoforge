# CLI reference

Binary name: `echoforge` (Windows: `echoforge.exe`). This reference describes the M0–M2 build plus `backup create` / `backup verify` from M9. Commands marked **unavailable** are listed in `--help` with `[unavailable: planned for ...]`, return exit code 6, print a clear message, and change nothing.

## Global options

| Option | Meaning |
| --- | --- |
| `--data-dir <DIR>` | Use this data directory. Overrides `ECHOFORGE_HOME` and the default. |
| `--json` | Print one machine-readable JSON object to stdout (`schema_version: 1`). Errors are JSON too. |
| `-h`, `--help` | Show help. Works on every subcommand. |
| `-V`, `--version` | Show the version. |

Environment variables:

| Variable | Meaning |
| --- | --- |
| `ECHOFORGE_HOME` | Data directory when `--data-dir` is not given (ignored when empty). |
| `ECHOFORGE_LOG` | Tracing filter for stderr logs, for example `info` or `echoforge=debug`. Default `warn`. Logs never contain file contents or config values. |

Data directory resolution order: `--data-dir` → `ECHOFORGE_HOME` → `~/.echoforge` (`%USERPROFILE%\.echoforge` on Windows). The source is shown by `config show` and `init --json` (`data_dir_source`).

Workspace references (wherever `<workspace>` is accepted): exact workspace ID (`ws_` + 32 hex), or exact display name (case-insensitive, Unicode NFC), or a unique ID prefix starting with `ws_`. An ambiguous prefix lists every match; unknown references exit with code 3.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Failure: invalid input or pattern, configuration error, storage/I/O error, failed verification or diagnostics |
| 2 | Usage error from the argument parser |
| 3 | Workspace reference not found or ambiguous; exclusion rule not found |
| 4 | Conflict or invalid state: duplicate workspace or exclusion rule, pause/resume of a workspace already in that state, concurrent change, backup destination already exists, workspace paused, observer already running, stale observer lock, observer stop timeout, data directory equals workspace root |
| 5 | Explicit consent (`--consent`) or confirmation (`--confirm`) required; stored scope does not consent to filesystem events |
| 6 | Command not available in this build |

## JSON output contract (`schema_version: 1`)

Success:

```json
{
  "schema_version": 1,
  "ok": true,
  "command": "workspace.list",
  "data": { "workspaces": [] }
}
```

Error (stdout, exit code non-zero):

```json
{
  "schema_version": 1,
  "ok": false,
  "error": {
    "code": "consent_required",
    "message": "enrollment requires explicit consent",
    "hint": "Re-run with --consent to confirm you are authorized to observe this workspace. Consent enables filesystem events and file metadata; content hashing stays off unless you also pass --content-hash."
  }
}
```

Rules: JSON goes to stdout, one object per invocation, pretty-printed. Logs and human diagnostics go to stderr. JSON field names and error codes are stable within schema version 1; new optional fields may be added. Do not parse human output. Timestamps are UTC RFC 3339 with millisecond precision and trailing `Z`. Workspace objects have this shape:

```json
{
  "id": "ws_0123456789abcdef0123456789abcdef",
  "name": "Synthetic Demo",
  "path": {
    "display": "C:\\work\\synthetic-demo",
    "canonical": "C:\\work\\synthetic-demo"
  },
  "status": "active",
  "scope": { "filesystem_events": true, "metadata": true, "content_hash": false },
  "consent_granted_at": "2026-12-18T04:30:30.123Z",
  "created_at": "2026-12-18T04:30:30.123Z",
  "updated_at": "2026-12-18T04:30:30.123Z",
  "paused_at": null
}
```

## Commands

### `echoforge init`

Create or verify the data directory, default `config.toml`, SQLite database and schema. Idempotent and non-destructive: an existing valid config is kept and re-validated; an existing database has pending forward migrations applied (`0001_initial.sql`, then `0002_observation.sql` for an M1 store) and is verified (foreign keys, WAL, quick check, data model version 2). Nothing inside any workspace is touched.

```bash
echoforge init
echoforge --data-dir /path/to/store init --json
```

`--json` data: `data_dir`, `data_dir_source`, `config_file`, `config_created`, `database_path`, `database_created`, `data_model_version` (`2`).

If `config.toml` exists but is invalid, `init` refuses with `invalid_config_file` and leaves both the file and the database unchanged.

### `echoforge config show`

Show each effective setting, its value, and its source.

```bash
echoforge config show
```

Human output is a table with columns `SETTING`, `VALUE`, `SOURCE`. Sources: `flag:--data-dir`, `env:ECHOFORGE_HOME`, `config_file` (key explicitly present in `config.toml`), `default`.

`--json` data: `data_dir`, `data_dir_source`, `config_file`, `entries` (`[{ "key", "value", "source" }]`).

Configuration keys and defaults (unknown keys and out-of-range values are rejected):

| Key | Default | Allowed |
| --- | --- | --- |
| `config_version` | `1` | `1` only |
| `log_level` | `"warn"` | `error`, `warn`, `info`, `debug`, `trace` |
| `max_pending_events` | `4096` | 16–1,000,000; bound of the observer's pending-hint queue |
| `reconcile_interval_secs` | `300` | 10–86,400; periodic reconciliation interval |
| `builtin_excludes_enabled` | `true` | boolean; built-in generated-directory exclusions |

### `echoforge workspace add <path> --name <name> --consent [--content-hash]`

Enroll a directory for observation. Requires `--consent`; without it the command exits 5 and creates nothing.

```bash
echoforge workspace add ./examples/synthetic-workspace --name "Synthetic Demo" --consent
echoforge workspace add ./project --name "Project" --consent --content-hash
```

- `--name` is trimmed and must be 1–64 non-control Unicode characters. Names are unique case-insensitively within the data directory.
- The path must be an existing directory and valid UTF-8. It is rejected if it is a filesystem root, the home directory, an ancestor of the home directory, a UNC path, or (on Windows) not on a local fixed drive. Enrollment refuses relative-to-home shortcuts only through these checks; a normal project directory inside home is allowed.
- `--content-hash` is a separate opt-in that records consent for streaming SHA-256 content fingerprints during observation. Off by default.
- The same directory cannot be enrolled twice (`duplicate_workspace_path`, exit 4). Duplicate names return `duplicate_workspace_name` (exit 4).

`--json` data: `{ "workspace": { ... } }`.

Human output shows ID, name, path (and resolved path when different), status, observation scope, consent timestamp, and a privacy note.

### `echoforge workspace list`

List enrolled workspaces in enrollment order with columns `ID`, `NAME`, `STATUS`, `CONTENT HASH`, `PATH`. Empty list prints next-step guidance.

`--json` data: `{ "workspaces": [ ... ] }`.

### `echoforge workspace show <workspace>`

Show one workspace: status (with pause time when paused), display and canonical path, observation scope, consent/created/updated timestamps in local time with UTC in parentheses.

`--json` data: `{ "workspace": { ... } }`.

### `echoforge workspace pause <workspace>` / `echoforge workspace resume <workspace>`

Pause an active workspace or resume a paused one. History is kept. A running observer stops about every 500 ms when its workspace becomes paused (final stop reason `workspace_paused`). Pausing a paused workspace or resuming an active one exits 4 with `invalid_workspace_transition`. A concurrent change returns `conflict` (exit 4).

`--json` data: `{ "workspace": { ... } }`.

### `echoforge workspace forget <workspace> --confirm`

Delete ECHOFORGE's records for a workspace in one transaction; exclusions, sessions, events, indexed state, checkpoints and gaps cascade. Without `--confirm` exits 5 with `confirmation_required`. **Never modifies or deletes files inside the workspace.** Run `workspace pause` first if you want observation to stop before forgetting; if an observer is still running when the workspace row disappears, it stops within about half a second with reason `workspace_removed`.

`--json` data: `{ "forgotten": { ...workspace... }, "exclusions_removed": 0 }`.

### `echoforge workspace exclude list <workspace>`

Read-only listing of effective exclusions and their sources:

- **Workspace rules:** explicit patterns saved in `workspace_excludes` (pattern and UTC creation time).
- **`.echoforgeignore` (read-only):** read from the workspace root, limited to 64 KiB and 512 rules. Missing files are fine. `#` comments and blank lines are skipped. ECHOFORGE never writes this file.
- **Built-in rules:** when `builtin_excludes_enabled` is true: `.git/`, `.hg/`, `.svn/`, `node_modules/`, `target/`, `dist/`, `build/`, `.next/`, `.nuxt/`, `.venv/`, `venv/`, `__pycache__/`, `.pytest_cache/`, `.mypy_cache/`, `.tox/`, `.cache/`, `coverage/`.
- **Internal exclusions:** `.echoforgeignore` itself, and the ECHOFORGE data directory when it lies strictly inside the workspace (reported as a workspace-relative directory pattern).
- **Warnings:** invalid stored or ignore-file patterns are skipped and reported; one bad line never disables the other rules.

Rule priority and matching: stored workspace rules first, then `.echoforgeignore`, then built-ins, then internal exclusions. For each path, its ancestor directories are checked too, and the first matching rule attributes the exclusion. Syntax: forward slashes; `*` matches inside one segment, `**` matches across segments, `?` matches one non-slash character; a trailing `/` matches directories only; a leading `/` or any internal slash anchors to the workspace root; otherwise the pattern matches one name at any depth. `!` negation, `\` and `.`/`..` segments are rejected; patterns are limited to 256 characters. Hidden files are not excluded automatically (except internal exclusions).

`--json` data: `{ "exclusions": { "workspace_id", "workspace_name", "workspace_rules": [{ "pattern", "created_at" }], "ignore_file": { "exists", "rules", "truncated", "warnings" }, "builtin_excludes_enabled", "builtin_rules", "internal_exclusions", "warnings" } }`.

### `echoforge workspace exclude add <workspace> <pattern> [--dry-run]`

Validate a pattern and either preview or store it.

- `--dry-run`: scans the workspace **read-only** with metadata and content hashing off; lists excluded items with relative path, entry type and deciding rule (`source`/`pattern`); persists nothing and changes no file (including `.echoforgeignore`). The candidate pattern is evaluated with the other effective rules; items excluded by existing rules or built-ins are also listed with their own attribution. Scans are bounded (50,000 entries, depth 64, duration 30 s); the preview reports `scan_complete`, `limit_hit`, `inaccessible_count` and whether the listing was truncated (first 200 items).
- Without `--dry-run`: validates and stores the rule in `workspace_excludes`. A duplicate rule exits 4 with `duplicate_exclude_rule`. A running observer reloads rules per batch and reconciliation; newly excluded indexed paths are pruned silently without deletion events.
- Invalid patterns exit 1 with `invalid_exclude_pattern` and a hint.

`--json` data: `{ "exclusion": { "workspace_id", "workspace_name", "pattern", "dry_run", "persisted", "created_at": null|string, "preview"?: { "workspace_id", "workspace_name", "pattern", "would_exclude": [{ "relative_path", "entry_type", "excluded_by": { "source", "pattern" } }], "would_exclude_total", "excluded_list_truncated", "scanned_entries", "scan_complete", "limit_hit", "inaccessible_count", "hash_skipped_large", "warnings" } } }`. `created_at` is null and `persisted` false for dry-run; `preview` is omitted when a rule is stored.

### `echoforge workspace exclude remove <workspace> <pattern>`

Remove one stored workspace exclusion rule. A missing rule exits 3 with `exclude_rule_not_found`. Ignore-file and built-in rules cannot be removed here.

`--json` data: `{ "exclusion": { "workspace_id", "workspace_name", "pattern", "removed": true } }`.

### `echoforge observe start <workspace>`

Start the filesystem observer in the foreground until Ctrl+C, an `observe stop` request, workspace pause or workspace removal. Requires an initialized store and an active workspace whose stored scope includes filesystem events.

- **Preconditions and exit codes:** unknown workspace 3; paused workspace 4 (`workspace_paused`, hint to resume); stored `filesystem_events` consent false 5 (`scope_not_consented`); workspace directory missing/unreadable or not a directory 1 (`observer_io_error`); data directory equal to the workspace root 4 (`data_dir_overlaps_workspace`); another live observer 4 (`observer_already_running`); lock from a dead process 4 (`stale_observer_lock`, hint to run `observe stop`). Refused starts leave no lock.
- **Consent:** metadata (size, modification time) is stored only when the stored `metadata` scope is true; otherwise `metadata_captured` is 0 and size/mtime stay null. Content hashing (streamed SHA-256, files up to 64 MiB) runs only when the stored `content_hash` scope is true; file contents are never stored. Hashes are opt-in at enrollment (`--content-hash`).
- **Collection:** `notify` hints go through a bounded queue of `max_pending_events` entries; the watcher callback never blocks. Hints are normalized into `created`, `modified`, `deleted` and `renamed` by inspecting current state and comparing with the indexed state. Repeated identical notifications inside 250 ms (bounded to 1024 entries) are suppressed and counted. If the queue overflows or the watcher errors, a `queue_overflow` gap with the dropped count is recorded and reconciliation is scheduled immediately.
- **Scanning and ignore rules:** startup and periodic scans apply the effective ignore rules (workspace rules, `.echoforgeignore`, built-ins, internal exclusions), never follow symlinks, skip directories whose canonical path escapes the workspace root, and are bounded (50,000 entries, depth 64, 30 s). Inaccessible or escaping paths are recorded and make the scan incomplete.
- **Reconciliation:** the first start (no checkpoint) performs a baseline scan and indexes state without events. Later scans diff indexed state against the scan: added → `created`, changed → `modified`, missing → `deleted` only when the scan is complete, newly excluded indexed paths → silent prune (no deletion event); source `reconciliation`. Periodic reconciliation uses `reconcile_interval_secs`. A startup after a previous checkpoint records an `observer_restart` gap from the prior stop (or checkpoint) to now, recovered by the startup reconciliation. A complete reconciliation recovers open `observer_restart`, `queue_overflow` and `scan_incomplete` gaps with the recovered change count; an incomplete scan records a `scan_incomplete` gap and `reconcile_needed = 1`. Events and indexed state are committed atomically.
- **Lock and stop files:** one lock file `.echoforge-observer.lock` in the data directory (JSON session ID, workspace ID, PID, UTC start) is created atomically; a running observer writes a heartbeat about every 2 seconds. Cooperative stop uses `.echoforge-observer.stop` (JSON session ID and UTC time). Session rows record events, duplicates, excluded events, dropped hints, reconciliation count and stop reason.
- When the session ends normally (stop request, Ctrl+C, pause, removal), it marks the session `stopped`, removes the stop file, releases the lock and prints a summary. On an unexpected error it marks the session `failed` and releases its lock.

`--json` data: `{ "observer": { "session_id", "workspace_id", "workspace_name", "status": "stopped", "stop_reason", "started_at", "stopped_at", "events_recorded", "duplicates_suppressed", "excluded_events", "dropped_notifications", "reconcile_count", "indexed_entries", "gaps", "checkpoint": { ... } | null } }`.

### `echoforge observe status`

Read-only observer status; does not require a lock to exist.

- `state`: `running` (lock owner PID is alive), `not_running` (no lock), or `stale_lock` (lock names a dead PID or the lock file is unreadable; run `observe stop` to clear it).
- `lock`: lock details with `process_alive`, or null.
- `session`: the lock's session, else a recorded running session, else the latest session, or null.
- `observation`: counts and checkpoint for that workspace: `indexed_entries`, `events`, `gaps`, `open_gaps`, `checkpoint`, `latest_gap`. Null when no workspace is associated.

`--json` data: `{ "observer": { "state", "detail", "lock": { "session_id", "workspace_id", "pid", "started_at", "process_alive" } | null, "session": { ... } | null, "observation": { ... } | null } }`.

### `echoforge observe stop`

- If a live observer owns the lock: writes `.echoforge-observer.stop`, waits up to 10 seconds for the owner to remove the lock, and reports `stopped: true` with the final session status. If the owner does not stop, exits 4 with `observer_stop_timeout` and leaves the lock in place.
- If the lock is stale (dead PID) or unreadable: removes the lock file explicitly, removes a leftover stop request for that session, marks any recorded running session failed, and reports `stopped: false, stale_lock_removed: true`. No process is running in this case.
- If no lock exists but a session is recorded as running: clears that stale session record.
- If nothing is running: reports `stopped: false, stale_lock_removed: false` and removes a leftover stale stop request when present.

Never touches workspace files and never deletes observation history.

`--json` data: `{ "observer": { "stopped", "stale_lock_removed", "session_id": string|null, "workspace_id": string|null, "final_status": string|null, "detail" } }`.

### `echoforge health`

Fast, read-only check of an initialized store. Reports configuration, `PRAGMA quick_check`, foreign keys, journal mode, data model version (2), foreign-key integrity, measured database file size, workspace counts, and the real observer state from the lock file and session records: `observer.status` is `running`, `not_running` or `stale_lock` (or `unknown` on a read error). A stale lock adds a warning with a remediation hint; warnings do not fail; failures exit 1.

`--json` data: `status` (`ok`/`warning`/`failure`), `data_dir`, `database_path`, `database_size_bytes`, `data_model_version` (`"2"`), `checks` (`[{ "name", "status", "detail", "remediation"? }]`), `summary` (`ok`, `warning`, `failure`, `skipped` counts), `workspaces` (`total`, `active`, `paused`, `exclusion_rules`), `observer` (`status`, `detail`).

### `echoforge doctor`

Detailed diagnostics that still run when the setup is broken. Checks: data directory, write probe (created and removed), configuration parse/validation, database open, full `PRAGMA integrity_check`, pragmas, data model version, migration history (2 of 2), failed migrations, `foreign_key_check`, workspace record counts, and observer lock state (`ok` when no observer is running or one is running; `warning` with a remediation hint for a stale or unreadable lock). Every failed check includes a remediation hint. Doctor never repairs or deletes data. Exit 1 if any check fails, else 0 (`warning` is possible).

`--json` data: `status`, `data_dir`, `data_dir_source`, `config_file`, `database_path`, `checks`, `summary`, `workspaces` (or `null` when the database could not be queried).

### `echoforge backup create [--output <PATH>]`

Create one consistent SQLite backup of the live store and a manifest that describes it. Requires an initialized data directory; it records no workspace files. Stop active observers before a backup if you need the snapshot to reflect a quiet filesystem, though `VACUUM INTO` is safe while the store is in use.

- **Consistent snapshot:** SQLite `VACUUM INTO` writes a transactionally consistent, compacted copy of the database, including committed WAL content. It runs online, so another process can keep using the store.
- **Manifest:** a sidecar JSON file named `<backup-db>.manifest.json` is written next to the database. Fields: `schema_version` (manifest format version, currently `1`), `created_at` (UTC), `echoforge_version`, `data_model_version` (`"2"`), and `integrity` (`size_bytes`, `sha256`, `integrity_check`, `foreign_key_violations`, `migrations_applied` = 2, `row_counts` for every non-internal table: `_sqlx_migrations`, `events`, `meta`, `observation_checkpoints`, `observation_gaps`, `observed_files`, `observer_sessions`, `workspace_excludes`, `workspaces`).
- **Verified before publishing:** the new snapshot is checked read-only with `PRAGMA integrity_check = ok`, `PRAGMA foreign_key_check` (no violations), the supported data model version, the expected migration count, and per-table row counts. Its size and SHA-256 are computed by streaming the file.
- **Atomic writes:** the snapshot and manifest are built at hidden temporary paths in the destination directory, flushed with `sync_all`, and renamed into place (database first, manifest second). A crash between renames leaves an incomplete backup that fails verification, never a partial file at the final name. Temporary files are removed on error.
- **Never overwrites:** if the destination database or manifest already exists the command exits 4 with `backup_destination_exists` and changes nothing. Default path: `<data-dir>/backups/echoforge-backup-<YYYYMMDDTHHMMSSZ>-<8 hex>.db` (UTC timestamp plus random suffix); missing parent directories for `--output` are created.
- **Not a restore command:** restore automation is planned for M9; use `backup verify` first. See [RECOVERY.md](RECOVERY.md).

```bash
echoforge backup create
echoforge backup create --output /safe/place/echoforge-2026-12-18.db --json
```

`--json` data: `{ "backup": { "database_path", "manifest_path", "manifest": { ... } } }`.

### `echoforge backup verify <path>`

Verify a backup without modifying it. `<path>` may be the backup database file or its `.manifest.json` file. Does not require an initialized data directory. The backup database is opened read-only, so verification creates no `-wal`/`-shm` files and changes no bytes.

Checks (all failures are collected and reported together):

1. Manifest exists, is valid JSON, is within 1 MiB, and has a supported `schema_version`.
2. Backup file size and SHA-256 match the manifest (streamed hash).
3. `PRAGMA integrity_check` returns `ok`.
4. `PRAGMA foreign_key_check` finds no violations.
5. Database data model version equals the manifest value and is supported by this build (2); applied migrations equal the manifest value and this build's migration count (2).
6. Per-table row counts equal the manifest `row_counts`.
7. Manifest records `integrity_check = "ok"` and `foreign_key_violations = 0`.

Exit 0 on success. On failure, exit 1 with error code `backup_verification_failed` and the reasons in the message. A missing backup database exits 1 with `backup_not_found`. Verification proves that the two files match and the database passes SQLite integrity checks; it is **not** a digital signature and does not prove who created the backup.

```bash
echoforge backup verify /safe/place/echoforge-2026-12-18.db
echoforge backup verify /safe/place/echoforge-2026-12-18.db.manifest.json --json
```

`--json` data: `{ "backup": { "verified": true, "database_path", "manifest_path", "manifest": { ... } } }`.

## Unavailable commands

These commands parse their documented arguments, then return exit code 6 with error code `unavailable`, a message such as ``` `timeline` is not available in this build (planned for M3) ```, a hint that nothing was changed, and no side effects (they do not even require an initialized data directory).

| Command | Planned milestone |
| --- | --- |
| `timeline [--workspace <workspace>] [--limit <n>]` | M3 |
| `snapshot create <workspace>`, `snapshot compare <snapshot-a> <snapshot-b>` | M4–M5 |
| `drift scan <workspace>` | M6–M7 |
| `graph explore <workspace> [--depth <n>] [--limit <n>]` | M8 |
| `search <query> [--workspace <workspace>] [--limit <n>]` | M9 |
| `tui` | M10 |

`observe start|status|stop` and `workspace exclude list|add|remove` are implemented and are not in this list.

## Error codes

| Code | Typical cause |
| --- | --- |
| `unsafe_root`, `path_missing`, `path_not_directory`, `path_inaccessible`, `non_utf8_path` | Enrollment path refused or unusable |
| `invalid_workspace_name`, `invalid_workspace_id` | Bad input |
| `consent_required` | `workspace add` without `--consent` |
| `confirmation_required` | `workspace forget` without `--confirm` |
| `scope_not_consented` | `observe start` when stored `filesystem_events` is false (exit 5) |
| `duplicate_workspace_path`, `duplicate_workspace_name`, `duplicate_exclude_rule` | Already enrolled / rule exists (exit 4) |
| `invalid_exclude_pattern` | Pattern rejected (empty, `!`, `\`, `..`, too long) (exit 1) |
| `exclude_rule_not_found` | `workspace exclude remove` pattern not stored (exit 3) |
| `invalid_workspace_transition` | Pause/resume in wrong state |
| `workspace_paused` | `observe start` on a paused workspace (exit 4) |
| `observer_already_running`, `stale_observer_lock`, `observer_stop_timeout`, `data_dir_overlaps_workspace` | Observer lifecycle conflicts (exit 4) |
| `observer_lock_error`, `observer_io_error` | Observer control-file or filesystem I/O problem |
| `workspace_not_found`, `ambiguous_workspace` | Reference resolution |
| `not_initialized` | Data directory/config/database missing; run `echoforge init` |
| `invalid_config_file` | `config.toml` failed parsing/validation |
| `schema_out_of_date` | Migrations pending or unsupported data model version; run `echoforge init` |
| `storage_error`, `corrupt_data`, `migration_error` | SQLite or stored-data problem |
| `verification_failed` | `init` post-migration verification failed |
| `backup_destination_exists` | `backup create` target database or manifest already exists (exit 4) |
| `backup_not_found` | `backup verify` path does not point to an existing backup database (exit 1) |
| `backup_verification_failed` | Backup is missing its manifest, is modified or is corrupt; message lists every failed check (exit 1) |
| `unavailable` | Command not implemented in this build |

## Local demo (synthetic data)

```bash
cargo build --release
target/release/echoforge init
target/release/echoforge workspace add examples/synthetic-workspace --name "Synthetic Demo" --consent
target/release/echoforge workspace exclude add "Synthetic Demo" "*.tmp" --dry-run
target/release/echoforge workspace exclude add "Synthetic Demo" "*.tmp"
target/release/echoforge workspace exclude list "Synthetic Demo"
# Foreground observer; in a second terminal run `observe status` and `observe stop`:
target/release/echoforge observe start "Synthetic Demo"
target/release/echoforge observe status
target/release/echoforge health
target/release/echoforge backup create --output ./synthetic-backup.db
target/release/echoforge backup verify ./synthetic-backup.db
# Removes ECHOFORGE records only; the synthetic files stay on disk:
target/release/echoforge workspace forget "Synthetic Demo" --confirm
```
