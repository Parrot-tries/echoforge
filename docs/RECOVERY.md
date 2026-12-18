# Recovery guide

This guide covers the M0–M1 build plus `backup create` and `backup verify` (early M9 slice). Restore is still manual; no automatic restore command exists yet. Nothing here tells you to delete workspace files: ECHOFORGE never stores or edits anything inside enrolled workspaces.

## Where state lives

Data directory (default `~/.echoforge`, `%USERPROFILE%\.echoforge` on Windows; override with `--data-dir` or `ECHOFORGE_HOME`):

```
config.toml          typed configuration
echoforge.db         SQLite database (enrollment records, schema)
echoforge.db-wal     write-ahead log (present while open or after an unclean exit)
echoforge.db-shm     shared-memory index for WAL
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

`init` keeps existing records. Destructive migrations are not present in v1; if a future release adds one it must require a backup and explicit confirmation first.

### A workspace record points at a deleted or moved directory

Enrolled paths are stored as strings; M1 does not scan them. For a moved project, forget the old enrollment and enroll the new path:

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

Fault injection for mid-write interruption, disk-full and permission failures is planned for M11 (WP-068).
