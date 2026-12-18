# Architecture

## Purpose and non-goals

ECHOFORGE is a local-first, explainable history and comparison engine for directories the user explicitly enrolls. Every historical view must be grounded in evidence that ECHOFORGE actually captured. It must never claim to reconstruct states it did not observe (WP-001).

Non-goals: system monitoring, backup of file contents, task management, antivirus, cloud analytics, keylogging, screenshot capture, clipboard capture, browser-history collection, credential/token collection, private-key collection, wholesale environment-variable capture, and executing scripts found in workspaces.

## Current build (M0–M1 plus backup create/verify from M9)

```
                 ┌───────────────────────────────────────────────┐
                 │ echoforge-cli (binary: echoforge)              │
                 │  Clap command tree · human render · JSON      │
                 │  exit codes · unavailable command errors      │
                 └───────────────────────┬───────────────────────┘
                                         │ calls
                 ┌───────────────────────▼───────────────────────┐
                 │ echoforge-app                                 │
                 │  init · config view · workspace operations    │
                 │  health · doctor · backup create/verify       │
                 │  data-dir resolution                          │
                 └───────────┬───────────────────────┬───────────┘
                             │ uses                  │ uses
             ┌───────────────▼───────────────┐   ┌───▼──────────────────────────┐
             │ echoforge-storage             │   │ echoforge-core               │
             │  SQLx + SQLite · migrations   │   │  IDs · UTC timestamps        │
             │  repositories · pragmas       │   │  path identity · safety      │
             │  integrity checks · read-only │   │  consent scope · config      │
             │  open · VACUUM INTO snapshots │   │  typed errors                │
             └───────────────┬───────────────┘   └──────────────────────────────┘
                             │
                    SQLite file in data dir
                    (WAL, foreign_keys ON, synchronous FULL)
```

- **echoforge-core** has no database, terminal or CLI code. It owns the domain vocabulary and invariants so a TUI or future GUI can reuse them without the CLI (WP-077).
- **echoforge-storage** owns SQL, migrations, transactions and pragmas. Every mutating statement is a single guarded statement or inside an explicit transaction.
- **echoforge-app** orchestrates. It returns typed data and errors, never prints. `init` is the only command that applies migrations. The backup module builds the manifest, streams SHA-256, publishes files atomically and verifies backups read-only.
- **echoforge-cli** parses arguments, renders human output or the versioned JSON envelope, and maps errors to exit codes.

Crates for later milestones (`echoforge-observer`, `echoforge-snapshot`, `echoforge-drift`, `echoforge-graph`, `echoforge-query`, `echoforge-tui`) are added when their vertical slice is implemented. Empty crates with fake handlers are not created.

## Command flow

### `init`
1. Resolve data directory: `--data-dir` > `ECHOFORGE_HOME` > `~/.echoforge`, then make absolute.
2. Create the data directory if missing (refuse if the path is a file).
3. If `config.toml` exists, parse and validate it; otherwise write defaults atomically (temp file + rename).
4. Validate configuration values again before opening the database.
5. Open SQLite (creating it if needed), apply embedded migrations, verify `data_model_version`, `PRAGMA foreign_keys = 1`, `PRAGMA journal_mode = wal`, and `PRAGMA quick_check = ok`.
6. Close the pool (WAL checkpoint on last close).

### `workspace add`
1. Require `--consent` (exit code 5 otherwise).
2. Validate the display name: trimmed, 1–64 non-control Unicode scalar values, unique under NFC + lower-case.
3. Resolve the directory: `metadata` (must be a directory), `std::path::absolute` for the display form, `canonicalize` for the resolved form.
4. Refuse unsafe roots: filesystem root; home directory; any ancestor of home; on Windows, UNC paths and any drive whose `GetDriveTypeW` is not `DRIVE_FIXED` (also rejects removable, remote, optical).
5. Compute the normalised identity key (forward slashes, collapsed separators, Unicode NFC, lower-case on Windows).
6. Check path and name duplicates for clear errors; insert in one statement; unique constraints remain the final race guard.
7. Store scope: filesystem events and metadata on by consent; content hashing off unless `--content-hash` is also given.

### `workspace pause` / `resume`
Domain state machine first (active ↔ paused); persistence uses `UPDATE ... WHERE id = ? AND status = ?` so a concurrent change returns a conflict instead of overwriting it. Resume clears `paused_at`. Pausing keeps all records.

### `workspace forget`
Requires `--confirm`. Inside one transaction: read the workspace record, count its exclusion rules, delete the workspace (exclusions cascade), commit. The enrolled directory is never opened for write and no file inside it is touched.

### `workspace list` / `show`
Deterministic order (`created_at`, then `id`). A reference resolves by exact ID, then exact case-insensitive name, then unique ID prefix starting with `ws_`. Not found is exit code 3; an ambiguous prefix lists all matching IDs and names.

### `health` and `doctor`
- `health` requires a working initialized store, uses `quick_check`, verifies pragmas and schema version, runs `foreign_key_check`, reports measured database file size and workspace counts. It states explicitly that no observer is running. Warnings do not fail the command; failures exit 1.
- `doctor` still runs when the config is invalid or missing and the database is missing. It checks the data directory, performs a short-lived write probe (created and immediately removed), validates config, and opens the database if present for full `integrity_check`, pragmas, schema, migrations, foreign keys and counts. Every failed check has a remediation hint. Doctor never deletes or repairs data automatically.

### `backup create` and `backup verify`
See ADR-0005 for the decision and alternatives.

1. `backup create` resolves the destination (`--output` made absolute, or `<data-dir>/backups/echoforge-backup-<UTC timestamp>-<8 hex>.db`) and refuses if either final file already exists (exit 4).
2. It creates the parent directory and hidden temporary paths in that same directory.
3. Storage runs `VACUUM INTO '<escaped temp path>'` on the live pool. SQLite writes a transactionally consistent, compacted snapshot including committed WAL content. The path is escaped as a SQLite string literal (single quotes doubled); the temporary file does not exist beforehand.
4. The snapshot is opened strictly read-only (`Database::open_read_only`) and inspected: `data_model_version`, applied migration count, full `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, and row counts for every non-internal table (quoted identifiers from `sqlite_master`).
5. The temporary database is synced with `sync_all`; its size and SHA-256 are computed by streaming 64 KiB chunks; the manifest (`schema_version: 1`, UTC `created_at`, tool version, data model version, integrity metadata) is serialized as pretty JSON and written to the temporary manifest with `create_new` and `sync_all`.
6. Publishing renames the database into place, then the manifest. If the second rename fails, the newly renamed database is removed. Any error removes both temporary files. An existing backup is never overwritten.
7. `backup verify <path>` accepts the database or manifest path, requires the database file, reads the manifest with a 1 MiB size limit, compares file size and SHA-256, and opens the database read-only to repeat the integrity, foreign-key, schema, migration and row-count checks against the manifest and this build's supported schema. It collects all failures into one typed error (`backup_verification_failed`, exit 1) and never writes to the backup.

## Durability, concurrency and locking

- SQLite `journal_mode = WAL` allows readers while one writer commits.
- `synchronous = FULL` makes a commit durable before the CLI reports success. Tradeoff: slower commits than `NORMAL` on some filesystems. Chosen deliberately for history integrity; measured benchmarks are a later milestone (WP-052).
- `foreign_keys = ON` is set on every connection via connect options, not by a one-off PRAGMA statement.
- `busy_timeout = 5s` lets a competing process wait instead of failing immediately.
- Writes use explicit transactions or optimistic guards. There is no background service in this build, so no lock file is needed yet; the observation service lifecycle and stale-lock diagnostics arrive with M2 (WP-093, WP-094).

## Configuration and data directory

- `config.toml` lives inside the data directory. Unknown keys and out-of-range values are rejected before anything else runs. Every effective setting reports its source (`flag:--data-dir`, `env:ECHOFORGE_HOME`, `config_file`, `default`).
- Observer-related values (`max_pending_events`, `reconcile_interval_secs`, `builtin_excludes_enabled`) are defined and validated in M1 so configuration format changes are deliberate; M2 consumes them.

## Error taxonomy and output contract

- Domain errors (`echoforge-core`), storage errors (`echoforge-storage`) and application errors (`echoforge-app`) are typed enums that preserve source errors. No `unwrap`/`expect` is used on runtime or user-controlled paths.
- Human output goes to stdout; errors and hints go to stderr.
- `--json` prints one JSON object to stdout, including errors, with `schema_version: 1`. Errors have `ok: false` and an `error` object with stable `code`, `message` and optional `hint`.
- Exit codes: 0 success, 1 failure (including backup verification failure and missing backup), 2 usage, 3 not found / ambiguous, 4 conflict / invalid state (including an existing backup destination), 5 consent / confirmation required, 6 unavailable command.
- Unavailable commands return exit 6 and change nothing. They are advertised in `--help` as `[unavailable: planned for ...]`.

See [CLI_REFERENCE.md](CLI_REFERENCE.md) for exact fields.

## Privacy boundaries

- No network dependency and no telemetry code. The workspace has no HTTP client crate.
- Enrollment reads directory metadata only to canonicalise and check the path. It does not read file contents or directory listings of the workspace.
- Paths and names are stored in the local database; they are shown back to the user and included in JSON workspace output. Logs at debug level do not include paths or file contents.
- `docs/PRIVACY.md` lists exactly what is stored; `docs/THREAT_MODEL.md` lists threats and residual risks.

## Testing strategy (M0–M1)

- **Core unit tests:** IDs, UTC timestamp parsing/formatting and local display, path identity normalisation, dangerous-root refusals, symlink resolution (Unix), name validation, lifecycle state machine.
- **Property tests (proptest):** path identity key idempotence, name validation predicate, name key idempotence.
- **Storage integration tests:** migrations and pragmas on a fresh database, idempotent reopen, CRUD round trip, unique violations mapped to duplicate errors, optimistic pause/resume guard, cascade and keep-other-workspaces on forget, corrupt-row detection.
- **Backup tests:** storage test for `VACUUM INTO` + read-only open (independent copy, read-only refuses writes, SQLite literal escaping); app unit tests for path resolution and the SHA-256 helper; CLI end-to-end tests for default and `--output` backups, manifest fields and on-disk match, verification by database and manifest path, no side files or byte changes from verification, refusal to overwrite, missing database, missing/invalid/future manifests, appended-byte size and hash mismatch, edited row counts, and human output.
- **CLI end-to-end tests:** run the compiled binary against temporary data directories and synthetic workspace directories for init idempotence, `--data-dir` precedence, consent gate, content-hash opt-in, unsafe roots, duplicates, reference resolution, lifecycle, forget leaving workspace files untouched, health, doctor on healthy/uninitialized/broken config, config sources, backup commands, and every unavailable command.
- **Fault cases covered now:** missing config, invalid config, missing database, uninitialized directory, missing/blocked paths, malformed stored data. Fault injection for observer interruption and storage failures belongs to M2+ (WP-068).

No test uses the owner's real workspace as fixture data; tests create synthetic directories under temporary folders.
