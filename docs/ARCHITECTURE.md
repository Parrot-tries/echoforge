# Architecture

## Purpose and non-goals

ECHOFORGE is a local-first, explainable history and comparison engine for directories the user explicitly enrolls. Every historical view must be grounded in evidence that ECHOFORGE actually captured. It must never claim to reconstruct states it did not observe (WP-001).

Non-goals: system monitoring, backup of file contents, task management, antivirus, cloud analytics, keylogging, screenshot capture, clipboard capture, browser-history collection, credential/token collection, private-key collection, wholesale environment-variable capture, and executing scripts found in workspaces.

## Current build (M0–M2 plus backup create/verify from M9)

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
                 │  exclusions + dry-run · observer loop/lifecycle│
                 │  health · doctor · backup create/verify       │
                 └───────┬───────────────┬───────────────┬───────┘
                         │ uses          │ uses          │ uses
        ┌────────────────▼──────┐  ┌─────▼─────────────┐  ┌▼─────────────────────────────┐
        │ echoforge-storage     │  │ echoforge-observer│  │ echoforge-core               │
        │  SQLx + SQLite        │  │  collector trait  │  │  IDs · UTC timestamps        │
        │  migrations 0001/0002 │  │  notify + memory  │  │  path identity · safety      │
        │  repositories         │  │  ignore rules     │  │  consent scope · config      │
        │  pragmas · integrity  │  │  scan · reconcile │  │  typed errors                │
        │  read-only · VACUUM   │  │  dedup · lock     │  │                              │
        └───────────┬───────────┘  └───────────────────┘  └──────────────────────────────┘
                    │
           SQLite file in data dir
           (WAL, foreign_keys ON, synchronous FULL)
```

- **echoforge-core** has no database, terminal or CLI code. It owns the domain vocabulary and invariants so a TUI or future GUI can reuse them without the CLI (WP-077).
- **echoforge-storage** owns SQL, migrations, transactions and pragmas. Every mutating statement is a single guarded statement or inside an explicit transaction. Migration `0002_observation.sql` adds sessions, events, indexed state, checkpoints and gaps.
- **echoforge-observer** is platform-neutral and has no database access. It owns the `EventCollector` trait, the `notify`-backed `NotifyCollector`, a deterministic `MemoryCollector`, ignore rules with attribution, bounded scanning, reconciliation diffing, streaming SHA-256, deduplication, lock/stop files and process liveness.
- **echoforge-app** orchestrates. It returns typed data and errors, never prints. `init` is the only command that applies migrations. The observer module runs the foreground session loop, persists events/state/checkpoints/gaps, enforces consent and lifecycle, and reconciles. The backup module builds the manifest, streams SHA-256, publishes files atomically and verifies backups read-only.
- **echoforge-cli** parses arguments, renders human output or the versioned JSON envelope, and maps errors to exit codes.

Crates for later milestones (`echoforge-snapshot`, `echoforge-drift`, `echoforge-graph`, `echoforge-query`, `echoforge-tui`) are added when their vertical slice is implemented. Empty crates with fake handlers are not created.

## Command flow

### `init`
1. Resolve data directory: `--data-dir` > `ECHOFORGE_HOME` > `~/.echoforge`, then make absolute.
2. Create the data directory if missing (refuse if the path is a file).
3. If `config.toml` exists, parse and validate it; otherwise write defaults atomically (temp file + rename).
4. Validate configuration values again before opening the database.
5. Open SQLite (creating it if needed), apply embedded migrations (`0001_initial.sql`, `0002_observation.sql`), verify `data_model_version` (2), `PRAGMA foreign_keys = 1`, `PRAGMA journal_mode = wal`, and `PRAGMA quick_check = ok`.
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
Domain state machine first (active ↔ paused); persistence uses `UPDATE ... WHERE id = ? AND status = ?` so a concurrent change returns a conflict instead of overwriting it. Resume clears `paused_at`. Pausing keeps all records. A running observer checks workspace status about every 500 ms and stops with reason `workspace_paused` (or `workspace_removed` if the row was forgotten).

### `workspace forget`
Requires `--confirm`. Inside one transaction: read the workspace record, count its exclusion rules, delete the workspace (exclusions, sessions, events, indexed state, checkpoints and gaps cascade), commit. The enrolled directory is never opened for write and no file inside it is touched.

### `workspace list` / `show`
Deterministic order (`created_at`, then `id`). A reference resolves by exact ID, then exact case-insensitive name, then unique ID prefix starting with `ws_`. Not found is exit code 3; an ambiguous prefix lists all matching IDs and names.

### `workspace exclude list|add|remove`
- Effective rules combine stored `workspace_excludes` (`workspace`), the read-only workspace file `.echoforgeignore` (`ignore_file`), built-in generated-directory names when `builtin_excludes_enabled` (`builtin`), and internal exclusions (`internal`) for `.echoforgeignore` and for the ECHOFORGE data directory when it is strictly inside the workspace.
- `.echoforgeignore` is read with a 64 KiB limit and at most 512 rules; invalid lines are skipped with warnings. ECHOFORGE never writes it.
- `add` validates the pattern (forward slashes; no `!`, `\`, `.`/`..` segments; max 256 characters; trailing `/` = directories only; leading `/` or internal slash = root-anchored; otherwise one component at any depth; `*`, `**`, `?`). `--dry-run` scans the workspace read-only with metadata and hashing off, lists excluded items with type and deciding rule, and persists nothing. Apply stores the rule; duplicates exit 4.
- `remove` deletes one stored rule; a missing rule exits 3.
- The running observer reloads rules per batch and before each reconciliation. Newly excluded indexed paths are pruned silently without deletion events.

### `observe start|status|stop`
See ADR-0006 for the decision and alternatives.

1. `observe start <workspace>` resolves the workspace and checks preconditions before touching the lock: active status (`workspace_paused`, exit 4), stored `filesystem_events` consent (`scope_not_consented`, exit 5), readable workspace directory, data directory not equal to the workspace root (`data_dir_overlaps_workspace`, exit 4), and no live or stale lock (`observer_already_running` / `stale_observer_lock`, exit 4).
2. It creates `.echoforge-observer.lock` atomically (`create_new`) with session ID, workspace ID, PID and UTC start. Liveness is checked with `OpenProcess`/`GetExitCodeProcess` on Windows and `kill(pid, 0)` on Unix. It starts the `notify` collector with a bounded channel of `max_pending_events`; the callback only calls `try_send` and counts drops. It inserts a `running` session row (partial unique index allows one running session) and clears any stale running session record.
3. Startup reconciliation: if a checkpoint exists, it first inserts an `observer_restart` gap from the prior session stop (or checkpoint) to now. With no checkpoint, the scan is a baseline: indexed state is written without events. With a checkpoint, the scan diffs indexed state against the scan and records `created`/`modified`/`deleted` events (source `reconciliation`; deletions only when the scan is complete), prunes newly excluded indexed paths silently, saves the checkpoint, and recovers open gaps when complete. An incomplete scan records a `scan_incomplete` gap and `reconcile_needed = 1`.
4. Loop (about 50 ms poll): check dropped-hint count (record `queue_overflow` gap, mark `reconcile_needed`, schedule reconciliation); every ~500 ms check workspace pause/removal/scope; check the stop request file; drain at most 256 hints, reload rules, inspect current state, normalize/dedup and commit events + indexed state in one transaction; run periodic or requested reconciliation; persist heartbeat/counters about every 2 seconds.
5. On stop request, Ctrl+C, pause, removal or scope loss: mark the session `stopped` with the reason, remove the stop file, release the lock, and return a summary. On an unexpected error: mark the session `failed` and release the lock.
6. `observe status` is read-only and reports `running`, `not_running` or `stale_lock`, lock/session details and observation counts, checkpoint and latest gap. `observe stop` writes `.echoforge-observer.stop` atomically and waits up to 10 seconds for lock release (`observer_stop_timeout`, exit 4), or explicitly clears a stale/unreadable lock and stale running session records.

### `health` and `doctor`
- `health` requires a working initialized store, uses `quick_check`, verifies pragmas and schema version, runs `foreign_key_check`, reports measured database file size and workspace counts, and reports the real observer state (`running`, `not_running` or `stale_lock`) from the lock file and session records. A stale lock is a warning with a remediation hint. Warnings do not fail the command; failures exit 1.
- `doctor` still runs when the config is invalid or missing and the database is missing. It checks the data directory, performs a short-lived write probe (created and immediately removed), validates config, opens the database if present for full `integrity_check`, pragmas, schema, migrations, foreign keys and counts, and inspects the observer lock (warning for stale/unreadable lock). Every failed check has a remediation hint. Doctor never deletes or repairs data automatically.

### `backup create` and `backup verify`
See ADR-0005 for the decision and alternatives.

1. `backup create` resolves the destination (`--output` made absolute, or `<data-dir>/backups/echoforge-backup-<UTC timestamp>-<8 hex>.db`) and refuses if either final file already exists (exit 4).
2. It creates the parent directory and hidden temporary paths in that same directory.
3. Storage runs `VACUUM INTO '<escaped temp path>'` on the live pool. SQLite writes a transactionally consistent, compacted snapshot including committed WAL content. The path is escaped as a SQLite string literal (single quotes doubled); the temporary file does not exist beforehand.
4. The snapshot is opened strictly read-only (`Database::open_read_only`) and inspected: `data_model_version` (2), applied migration count (2), full `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, and row counts for every non-internal table (quoted identifiers from `sqlite_master`).
5. The temporary database is synced with `sync_all`; its size and SHA-256 are computed by streaming 64 KiB chunks; the manifest (`schema_version: 1`, UTC `created_at`, tool version, data model version, integrity metadata) is serialized as pretty JSON and written to the temporary manifest with `create_new` and `sync_all`.
6. Publishing renames the database into place, then the manifest. If the second rename fails, the newly renamed database is removed. Any error removes both temporary files. An existing backup is never overwritten.
7. `backup verify <path>` accepts the database or manifest path, requires the database file, reads the manifest with a 1 MiB size limit, compares file size and SHA-256, and opens the database read-only to repeat the integrity, foreign-key, schema, migration and row-count checks against the manifest and this build's supported schema. It collects all failures into one typed error (`backup_verification_failed`, exit 1) and never writes to the backup.

## Durability, concurrency and locking

- SQLite `journal_mode = WAL` allows readers while one writer commits.
- `synchronous = FULL` makes a commit durable before the CLI reports success. Tradeoff: slower commits than `NORMAL` on some filesystems. Chosen deliberately for history integrity; measured benchmarks are a later milestone (WP-052).
- `foreign_keys = ON` is set on every connection via connect options, not by a one-off PRAGMA statement.
- `busy_timeout = 5s` lets a competing process wait instead of failing immediately.
- Writes use explicit transactions or optimistic guards. Events and indexed-state changes for a batch or reconciliation are committed in one transaction.
- One observer per data directory is enforced by `.echoforge-observer.lock` (atomic `create_new`). A dead owner is reported as `stale_lock`; only `observe stop` clears it. Cooperative stop uses `.echoforge-observer.stop` (temp file + rename). A crash leaves a stale lock and running session; `observe stop` clears them, and the next start reconciles from the checkpoint and records an `observer_restart` gap.
- The observer never writes inside an enrolled workspace. If the data directory is inside a subdirectory of the workspace, that directory is excluded internally; if the data directory equals the workspace root, observation is refused.

## Configuration and data directory

- `config.toml` lives inside the data directory. Unknown keys and out-of-range values are rejected before anything else runs. Every effective setting reports its source (`flag:--data-dir`, `env:ECHOFORGE_HOME`, `config_file`, `default`).
- The observer consumes `max_pending_events` (bounded hint queue), `reconcile_interval_secs` (periodic reconciliation) and `builtin_excludes_enabled` (built-in generated-directory rules).

## Error taxonomy and output contract

- Domain errors (`echoforge-core`), storage errors (`echoforge-storage`), observer errors (`echoforge-observer`) and application errors (`echoforge-app`) are typed enums that preserve source errors. No `unwrap`/`expect` is used on runtime or user-controlled paths.
- Human output goes to stdout; errors and hints go to stderr.
- `--json` prints one JSON object to stdout, including errors, with `schema_version: 1`. Errors have `ok: false` and an `error` object with stable `code`, `message` and optional `hint`.
- Exit codes: 0 success, 1 failure (including backup verification failure, missing backup, invalid pattern, observer I/O), 2 usage, 3 not found / ambiguous / missing exclusion rule, 4 conflict / invalid state (duplicate, paused workspace, observer already running, stale lock, stop timeout, overlapping data dir, existing backup destination), 5 consent / confirmation / scope not consented, 6 unavailable command.
- Unavailable commands return exit 6 and change nothing. They are advertised in `--help` as `[unavailable: planned for ...]`.

See [CLI_REFERENCE.md](CLI_REFERENCE.md) for exact fields.

## Privacy boundaries

- No network dependency and no telemetry code. The workspace has no HTTP client crate.
- Enrollment reads directory metadata only to canonicalise and check the path. It does not read file contents or directory listings of the workspace.
- Observation runs only on explicit `observe start` for an active, consented workspace. It reads directory listings and entry metadata; size and modification time are stored only when the stored metadata scope is true. Content hashing is a separate opt-in: it streams SHA-256 and stores only the digest, never file contents. `.echoforgeignore` is read-only.
- Paths, names, events and indexed state are stored in the local database; they are shown back to the user and included in JSON output. Logs at debug level do not include paths or file contents.
- `docs/PRIVACY.md` lists exactly what is stored; `docs/THREAT_MODEL.md` lists threats and residual risks.

## Testing strategy (M0–M2)

- **Core unit tests:** IDs, UTC timestamp parsing/formatting and local display, path identity normalisation, dangerous-root refusals, symlink resolution (Unix), name validation, lifecycle state machine.
- **Property tests (proptest):** path identity key idempotence, name validation predicate, name key idempotence, ignore-rule decisions never panic for arbitrary paths.
- **Storage integration tests:** migrations and pragmas on a fresh database, idempotent reopen, CRUD round trip, unique violations mapped to duplicate errors, optimistic pause/resume guard, cascade and keep-other-workspaces on forget, corrupt-row detection; observation tables, partial unique running-session index, event/state/checkpoint/gap round trips, gap recovery, exclusion rules and cascade on forget.
- **Observer unit tests:** bounded memory collector and drop counts, `notify` watcher on a synthetic directory, ignore validation/attribution/ancestor rules/ignore-file bounds, glob matching, scan consent (metadata off, hash opt-in, large-file skip), symlink non-traversal (Unix), scan limits, reconciliation diff (added/modified/deleted/prune, no deletions on incomplete scan), lock exclusivity and stop request round trip, platform liveness.
- **App tests:** backup path resolution and SHA-256 helper; workspace resolution; metadata/hash capture only under stored scope; exclusion/rename/deletion/dedup batch behavior; refused observation for paused workspace and missing filesystem-event consent; a live observer run with metadata off and content hash on verifying stored events and indexed state.
- **CLI end-to-end tests:** run the compiled binary against temporary data directories and synthetic workspace directories for init idempotence, `--data-dir` precedence, consent gate, content-hash opt-in, unsafe roots, duplicates, reference resolution, lifecycle, forget leaving workspace files untouched, health, doctor on healthy/uninitialized/broken config, config sources, backup commands, exclusion dry-run/add/list/remove with rule attribution and no persistence on dry-run, live observer event recording and cooperative stop, pause stopping the observer, stale lock reporting/refusal/cleanup, restart-gap recovery, and every unavailable command.
- **Fault cases covered now:** missing config, invalid config, missing database, uninitialized directory, missing/blocked paths, malformed stored data, stale lock from a dead PID, unreadable lock, incomplete scans, queue overflow accounting (collector), restart gaps. Broader fault injection for storage failures belongs to M11 (WP-068).

No test uses the owner's real workspace as fixture data; tests create synthetic directories under temporary folders.
