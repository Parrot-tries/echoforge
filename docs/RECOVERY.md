# Recovery guide

This guide covers the M0–M2 build plus `backup create` and `backup verify` (early M9 slice). Restore is still manual; no automatic restore command exists yet. Nothing here tells you to delete workspace files: ECHOFORGE never stores or edits anything inside enrolled workspaces.

## Where state lives

Data directory (default `~/.echoforge`, `%USERPROFILE%\.echoforge` on Windows; override with `--data-dir` or `ECHOFORGE_HOME`):

```
config.toml          typed configuration
echoforge.db         SQLite database (enrollment records, schema)
echoforge.db-wal     write-ahead log (present while open or after an unclean exit)
echoforge.db-shm     shared-memory index for WAL
.echoforge-observer.lock   observer lock (session ID, workspace ID, PID, start time)
.echoforge-observer.stop   cooperative stop request (session ID, request time)
```

## Diagnose first

```bash
echoforge doctor
```

Doctor works even when the config or database is missing or invalid. It shows each check with a remediation hint and never changes application data.

## Common situations

### "ECHOFORGE is not initialized"

No data directory, `config.toml` or `echoforge.db` was found at the selected location.

```bash
echoforge init
```

If you expected existing data, check that `--data-dir` / `ECHOFORGE_HOME` points at the right directory.

### Config file is invalid

`doctor` shows the file path and the parser/validation message; normal commands exit with `invalid_config_file` and do not touch the database.

Options:

1. Fix the reported key in `config.toml`. Unknown keys are rejected; see the table in `docs/CLI_REFERENCE.md`.
2. Move the file aside and regenerate defaults:

   ```bash
   mv ~/.echoforge/config.toml ~/.echoforge/config.toml.broken
   echoforge init
   ```

   `init` writes a fresh default config. The database is not modified by this, so existing enrollment records remain.

`init` deliberately refuses to overwrite an existing invalid config.

### Database is corrupted or fails integrity checks

`health` / `doctor` report `PRAGMA integrity_check` or `PRAGMA quick_check` messages. Do not delete the file yet.

1. Copy the whole data directory (including `-wal` and `-shm`) to a safe place.
2. Try opening the copy with the `sqlite3` CLI if you have it: `sqlite3 echoforge.db "PRAGMA integrity_check;"`. SQLite may dump recoverable rows with `.recover`.
3. If you only need to continue and the lost history is acceptable, move the damaged database aside and initialize a fresh store in a new directory, then re-enroll workspaces manually:

   ```bash
   mkdir -p ~/.echoforge-fresh
   ECHOFORGE_HOME=~/.echoforge-fresh echoforge init
   ```

   With the default location: move `echoforge.db*` to `echoforge.db.damaged-YYYYMMDD/` and run `echoforge init`.
4. Workspace directories are untouched throughout.

### Schema is out of date after an upgrade

Normal commands refuse to run with `schema_out_of_date`; nothing is migrated silently. Apply pending forward migrations with:

```bash
echoforge init
```

`init` keeps existing records. An M1 store (data model version 1, one migration) is upgraded by `init` applying `0002_observation.sql` (data model version 2, two migrations). Destructive migrations are not present in v2; if a future release adds one it must require a backup and explicit confirmation first.

### Observer is running, stopped, or left a stale lock

Check the real state first (read-only):

```bash
echoforge observe status
echoforge health
```

- `running`: a live process owns `.echoforge-observer.lock`. Stop it cooperatively with `echoforge observe stop` (writes `.echoforge-observer.stop` and waits up to 10 seconds for the lock to be released). If it does not stop, `observe stop` exits 4 with `observer_stop_timeout` and leaves the lock in place; check the process and try again.
- `stale_lock`: the lock names a PID that is not running, or the lock file is unreadable. `observe start` refuses with `stale_observer_lock` and a hint. Run `echoforge observe stop` to remove the stale lock explicitly and mark any recorded running session failed. No process is running in this case.
- `not_running` with a session recorded as running: `observe stop` clears that stale session record.
- A running observer stops by itself within about half a second when its workspace is paused (`workspace pause`) or forgotten (`workspace forget --confirm`). The session records the stop reason (`workspace_paused`, `workspace_removed`, `stop_requested`, `interrupted`, `scope_not_consented`).
- After a crash or unclean exit, run `observe stop` to clear the stale lock, then `observe start <workspace>` again. The startup reconciliation compares the indexed state with a fresh scan, records an `observer_restart` gap from the prior stop (or checkpoint) to now, and recovers it when the scan is complete. Changes made while the observer was not running are recorded with source `reconciliation`.
- If a scan hits limits or inaccessible paths, it records a `scan_incomplete` gap and `reconcile_needed = 1`; deletions are not concluded from an incomplete scan. Add exclusions (preview with `workspace exclude add ... --dry-run`) or fix permissions, then restart or wait for the next periodic reconciliation.
- Queue overflow or watcher errors record a `queue_overflow` gap with the dropped count and trigger reconciliation. `observe status` shows gaps, open gaps and the latest gap.
- Do not delete the lock file by hand while a process may be running. `observe stop` is the supported recovery action.

### A workspace record points at a deleted or moved directory

Enrolled paths are stored as strings. `observe start` fails with `observer_io_error` if the directory is missing or not readable; a running observer stops with `workspace_removed` if the workspace record is forgotten. For a moved project, forget the old enrollment and enroll the new path:

```bash
echoforge workspace forget "Old Name" --confirm   # deletes ECHOFORGE records only
echoforge workspace add /new/path --name "Old Name" --consent
```

A duplicated location (same directory enrolled under another name) is refused; use `workspace list` to find the existing record.

## Backup and restore

### Create and verify a backup

```bash
echoforge backup create
# or choose the destination database path (a .manifest.json file is written beside it):
echoforge backup create --output /safe/place/echoforge-2026-12-18.db
echoforge backup verify /safe/place/echoforge-2026-12-18.db
```

- `backup create` writes a transactionally consistent SQLite snapshot using `VACUUM INTO`. It works while the CLI is open elsewhere and includes committed WAL content. By default the two files go in `<data-dir>/backups/` as `echoforge-backup-<UTC timestamp>-<8 hex>.db` and `.db.manifest.json`.
- Each backup is two files that belong together: the SQLite snapshot and its JSON manifest (manifest schema version, creation time, tool version, data model version, file size, SHA-256, SQLite check results, migration count and per-table row counts).
- Files are built at temporary paths in the destination directory, flushed to disk and renamed into place. Existing backups are never overwritten (exit 4, `backup_destination_exists`).
- `backup verify <path>` accepts the `.db` file or the `.manifest.json` file. It opens the database read-only and checks size, SHA-256, `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, schema/migration versions and row counts against the manifest. It detects a missing manifest, truncated or edited files, edited metadata and unsupported manifest versions. It changes nothing.
- Verification is an integrity check, not a signature: a person who edits both files and recomputes the hash and manifest can produce a backup that verifies. Keep backups in a location you trust.
- Backups contain the same sensitive enrollment data (workspace names and paths) as the live database and are not encrypted. Protect them like the data directory. Deleting the live data directory does not delete backups you wrote elsewhere; remove those separately when you want full deletion.

### Restore into a staging directory (manual)

Automatic restore is planned for M9; until then restore by hand into a new directory so the working store is never overwritten:

1. Verify the backup first: `echoforge backup verify <path>` must exit 0.
2. Create a fresh staging data directory and initialize its config and schema:

   ```bash
   mkdir -p ~/.echoforge-restore
   ECHOFORGE_HOME=~/.echoforge-restore echoforge init
   ```

3. Replace the staged database with the verified backup database (remove the old `-wal`/`-shm` files from the staging directory first):

   ```bash
   cp /safe/place/echoforge-2026-12-18.db ~/.echoforge-restore/echoforge.db
   ECHOFORGE_HOME=~/.echoforge-restore echoforge doctor
   ECHOFORGE_HOME=~/.echoforge-restore echoforge workspace list
   ```

4. Check `doctor` and the workspace list before switching over. Never overwrite the only working database without a backup of it. To use the restored store, point `--data-dir` or `ECHOFORGE_HOME` at it, or move it into place after keeping the old data directory as a copy.

Manual snapshot alternative: if `sqlite3` is available, `sqlite3 echoforge.db ".backup 'copy.db'"` also makes a consistent copy. Copying `echoforge.db` by hand together with `-wal` and `-shm` while no ECHOFORGE command runs is a last-resort fallback; prefer `backup create`.

## Removing all ECHOFORGE state

1. Forget workspaces individually if you want to state clearly that files were untouched:
   `echoforge workspace forget <id> --confirm` for each entry in `echoforge workspace list`.
2. Or remove the data directory itself (`~/.echoforge` by default). This deletes `config.toml`, the database and companions. It does not touch any enrolled workspace directory.

Note that SQLite may keep deleted bytes in free pages/WAL until the file is removed or vacuumed, so remove the database files if deletion must be complete.

## What the tests cover

- `init` idempotence and verification; invalid config leaves DB unchanged.
- `doctor` on uninitialized, healthy and broken-config stores; health succeeds again after config repair.
- `forget` leaves a marker file in the synthetic workspace intact.
- Backup create/verify: consistent snapshot with manifest, verify by database or manifest path, no sidecar files left by verify, default and `--output` destinations, temp-file cleanup, refusal to overwrite, missing database, missing/invalid manifest, edited manifest row counts, unsupported manifest version, size and SHA-256 mismatch, and original backup unchanged after failed checks.
- Corrupt stored timestamps are reported as `corrupt_data` instead of panicking.
- Observer lifecycle: live event recording and cooperative stop, pause stopping the observer, stale-lock reporting in status/health/doctor, refusal to start on a stale lock, explicit stale-lock cleanup with `observe stop`, restart-gap recovery, and no workspace file modification or deletion.
- Exclusions: dry-run preview with rule attribution and no persistence, add/list/remove, duplicate and invalid pattern errors, and `.echoforgeignore` left unchanged.
- Stored consent: metadata off stores no size/mtime; content hash opt-in stores only a streamed SHA-256; missing filesystem-event consent refuses observation.

Fault injection for mid-write interruption, disk-full and permission failures is planned for M11 (WP-068).
