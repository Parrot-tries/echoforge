# Recovery guide

This guide covers the M0–M1 build. No backup/restore command exists yet (M9). Nothing here tells you to delete workspace files: ECHOFORGE never stores or edits anything inside enrolled workspaces.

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

## Manual backup and restore (until `backup create` exists in M9)

A consistent copy needs no active writer. The CLI holds connections only for the duration of a command, so after a command exits:

1. Copy `echoforge.db` **and** any existing `-wal` and `-shm` files together while no ECHOFORGE command is running. Copying only `echoforge.db` can miss committed data still in the WAL.
2. If `sqlite3` is available, `sqlite3 echoforge.db ".backup 'echoforge-backup.db'"` produces a single consistent file.
3. Store the backup wherever you protect other local data; it contains workspace paths and names.

Restore into an empty data directory (or a staging directory first):

```bash
cp -r /path/to/backup-dir ~/.echoforge-restore
ECHOFORGE_HOME=~/.echoforge-restore echoforge doctor
```

Check `doctor` before replacing a working store. Never overwrite the only working database without a copy of the old one.

## Removing all ECHOFORGE state

1. Forget workspaces individually if you want to state clearly that files were untouched:
   `echoforge workspace forget <id> --confirm` for each entry in `echoforge workspace list`.
2. Or remove the data directory itself (`~/.echoforge` by default). This deletes `config.toml`, the database and companions. It does not touch any enrolled workspace directory.

Note that SQLite may keep deleted bytes in free pages/WAL until the file is removed or vacuumed, so remove the database files if deletion must be complete.

## What the tests cover

- `init` idempotence and verification; invalid config leaves DB unchanged.
- `doctor` on uninitialized, healthy and broken-config stores; health succeeds again after config repair.
- `forget` leaves a marker file in the synthetic workspace intact.
- Corrupt stored timestamps are reported as `corrupt_data` instead of panicking.

Fault injection for mid-write interruption, disk-full and permission failures is planned for M11 (WP-068).
