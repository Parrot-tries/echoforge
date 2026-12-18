# ADR-0005: Consistent SQLite backups, sidecar manifest and read-only verification

- Status: Accepted (implemented in the early M9 backup slice, WP-040/WP-041)
- Date: 2026-12-18

## Context

Users need a backup of the ECHOFORGE store that is safe to take while the store is in use, can be checked for corruption or tampering before a restore, and never risks overwriting an existing backup or leaving a half-written file at a final name. The SQLite database runs in WAL mode with `synchronous=FULL`, so a plain file copy can miss committed data still in the WAL. Restore automation and staging restore checks are still planned and are out of scope for this slice; `backup create` and `backup verify` must not pretend that restore exists.

## Decision

1. **Snapshot mechanism: SQLite `VACUUM INTO`.** Storage exposes `Database::vacuum_into(destination)` which refuses an existing destination and runs `VACUUM INTO '<escaped literal>'` on the live pool. SQLite writes a transactionally consistent, compacted snapshot that includes committed WAL content and can run while another connection keeps using the store. The destination path is escaped by doubling single quotes; it is not interpolated raw. `VACUUM INTO` exists since SQLite 3.27; the bundled SQLite in `libsqlite3-sys` is newer.
2. **Artifact: two files that belong together.** `<name>.db` is the SQLite snapshot; `<name>.db.manifest.json` is a pretty-printed JSON manifest (manifest `schema_version: 1`) with `created_at` (UTC), `echoforge_version`, `data_model_version` and `integrity` (`size_bytes`, `sha256`, `integrity_check`, `foreign_key_violations`, `migrations_applied`, `row_counts`). Default name: `<data-dir>/backups/echoforge-backup-<YYYYMMDDTHHMMSSZ>-<8 hex>.db`. `--output <PATH>` selects the database path; the manifest always sits beside it. `backup verify` accepts either path.
3. **Verify before publishing.** The temporary snapshot is opened strictly read-only (`Database::open_read_only`), then checked for `PRAGMA integrity_check = ok`, no `PRAGMA foreign_key_check` violations, supported data model version, expected migration count, and per-table row counts. The temporary database is synced with `sync_all`; size and SHA-256 are computed by streaming 64 KiB chunks. Only then is the manifest serialized and synced at a temporary path.
4. **Atomic publish, never overwrite.** Both files are written at hidden temporary paths in the destination directory and renamed into place, database first then manifest. If the manifest rename fails, the newly renamed database is removed. All error paths remove temporary files. If either final file already exists, the command returns `backup_destination_exists` (exit 4) and changes nothing. A crash between the two renames leaves a database without a manifest, which fails verification instead of passing as complete.
5. **Read-only verification.** `backup verify` never needs an initialized store, reads the manifest with a 1 MiB limit, compares file size and SHA-256, and opens the backup database read-only so no `-wal`/`-shm` side files or byte changes are created. It checks database integrity, foreign keys, data model version, migration count and row counts against the manifest and this build's supported schema. Every failed check is collected; failure is `backup_verification_failed` (exit 1); a missing database is `backup_not_found`.
6. **Honest limits.** Verification proves the files match and the database passes SQLite checks. It is not a digital signature and does not prove origin: editing both files and recomputing hash and manifest can pass. Backups are not encrypted and contain the same enrollment data as the live store.

## Alternatives considered

- **Copy `echoforge.db`, `-wal` and `-shm` files by hand.** Rejected as the primary mechanism: requires stopping writers, is easy to get wrong, and does not produce a single self-contained file. Still documented as a manual fallback.
- **SQLite online backup API via a new dependency (`rusqlite` backup).** The project already uses SQLx and its bundled SQLite; `VACUUM INTO` gives a consistent, compacted copy with no new connection stack and no second SQLite build. Rejected for now.
- **Embed the manifest as a table inside the backup database.** Rejected: a file hash cannot cover the manifest that is written into the file, and the manifest would change the database's table list and row counts. A sidecar keeps the snapshot an unmodified copy of the schema and makes the hash check straightforward.
- **Single archive file (zip/tar) containing database and manifest.** Adds an archive dependency and parsing surface for a small benefit; two sibling files with a fixed naming rule are simpler and easy to inspect. Rejected for this slice.
- **Overwrite an existing backup path.** Rejected: backups are recovery material. Refusing with exit 4 avoids destroying the last good copy with a mistyped `--output`.
- **Verify with `PRAGMA quick_check` only.** Rejected for backups: full `integrity_check` is affordable for this local store and is the stronger claim.

## Consequences

- A backup is only valid together with its `.manifest.json` file. Copy or move both files. A lone database copy fails verification ("manifest file not found").
- Verification refuses backups from a future data model version, future manifest schema version, or a build with a different migration count; this is deliberate until forward-compatible verification rules exist.
- Temporary files use the same directory as the destination, so the final rename stays on one filesystem. On Windows and Unix `std::fs::rename` publishes each file atomically; the multi-file pair is not a single atomic transaction, which is why the two-rename order matters and why verification requires both files.
- Two processes creating a backup at the exact same default path are prevented by the timestamp-plus-random name; with an explicit `--output` the existence check prevents overwrite in normal use, though a tiny race window between check and rename remains. Windows prevents overwrite on rename; on Unix a concurrent creator at the same explicit path is the only residual race.
- The manifest and database are forward-compatible inputs for the planned restore feature (M9/WP-041): restore should verify first and stage into a new directory instead of replacing live state directly.
- Tests cover storage snapshot/read-only behavior, hashing and path rules, manifest generation and matching, tamper detection, refusal to overwrite and missing-file handling.
