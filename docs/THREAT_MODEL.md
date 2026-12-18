# Threat model

Scope: ECHOFORGE M0–M1 plus `backup create` / `backup verify` (early M9 slice) as built in this repository (local CLI, SQLite data directory, explicit workspace enrollment). Later milestones add observation, snapshots and graph features; this document will be extended with them.

## Assets

1. **Workspace contents and secrets** — files inside and outside enrolled roots.
2. **User privacy** — which directories exist, their names and paths, consent scope, activity history.
3. **ECHOFORGE history integrity** — enrollment records, and later timeline/snapshots; a corrupted history must not silently appear valid.
4. **User machine** — no code execution from workspace contents, no privilege escalation, no unexpected writes.
5. **Supply chain** — Cargo dependencies compiled into the binary.

## Trust boundaries and actors

- **Local user** — trusted to choose roots and confirm destructive actions; commands require explicit `--consent` and `--confirm`.
- **Malicious or accidental workspace contents** — untrusted data; must never be executed or parsed as instructions.
- **Other local processes/users** — partially trusted; rely on OS file permissions for the data directory. SQLite uses WAL and a 5s busy timeout.
- **Network attackers** — no network surface exists in M1 (no network crate, no listeners).
- **Dependency maintainers** — supply-chain boundary via Cargo.lock.

## Threats and mitigations

| Threat | Mitigation in M1 | Residual risk |
| --- | --- | --- |
| Silently enrolling a whole drive, home directory or network share | `workspace add` requires `--consent`; refuses filesystem roots, the home directory and any ancestor of home; rejects UNC paths and non-fixed drives on Windows via `GetDriveTypeW` | Unix network/removable mounts are not classified; users can still explicitly enroll a very large directory outside home |
| Symlink or junction escape to another location | The enrolled root is canonicalised; display and canonical forms are stored separately and shown when they differ; files inside the workspace are not scanned in M1 | On Unix, mount points inside a workspace are not classified; traversal rules are defined with M2 observation |
| Path traversal through crafted names | Paths come from the OS and must be valid UTF-8; identity keys normalise separators; no path is joined from workspace data in M1 | Future features must keep validating canonical containment |
| TOCTOU: root directory changes between validation and use | M1 stores the canonical identity; it does not re-validate containment while reading files (no file reads yet) | M2 must re-check canonical paths against the enrolled root and handle replaced directories |
| Collecting secrets or content | No file contents, hashes, environment variables, credentials or clipboard are collected; content hashing is a separate opt-in; config rejects unknown keys; logs exclude paths/values | Future hash opt-in must keep streaming and never store content; paths themselves can be sensitive |
| Malicious workspace files executing code | ECHOFORGE never runs scripts, manifests, hooks or commands found in workspaces; no shell invocation exists in the codebase | Future manifest parsing must use data-only parsers without executing anything |
| Destroying workspace files on forget | `forget` only deletes database rows inside one transaction; CLI states files were not touched; tests assert a marker file survives | SQLite deleted pages may persist in the database file; workspace files unaffected |
| Silent data loss on migration | Migrations are embedded, checksummed by SQLx, applied only by `init`; normal commands refuse out-of-date schemas; no destructive migration exists | Future destructive migrations must add backup + confirmation before merging |
| Database tampering or corruption treated as valid | `STRICT` tables, `CHECK` constraints, foreign keys ON, `integrity_check`/`quick_check`, `foreign_key_check`, schema version check, corrupt-row parsing errors | Local attackers with write access to the data directory can still alter it; no cryptographic signing of history in M1 |
| Misleading health/doctor | Missing config/database are explicit failures with remediation; no observer is reported as `not_available` rather than "running" | — |
| Leaking data in logs or errors | No content/value logging; error messages contain user-supplied paths only; no telemetry | Issue reports could contain private paths; SECURITY.md and issue templates warn users |
| Resource exhaustion in later observation | Config bounds `max_pending_events` and `reconcile_interval_secs` validated now; no observer exists yet | Bounded queue, backpressure, scan duration and graph limits must be implemented and tested in M2–M8 (WP-047) |
| Supply-chain compromise | Minimal dependency set, committed `Cargo.lock`, MIT-licensed crates, no build scripts authored by this project; CI uses read-only token | No `cargo-audit`/`cargo-deny` gate yet; planned for M12 (WP-061) |
| Concurrent writers corrupting state | SQLite WAL, busy timeout, optimistic status guard `WHERE status = expected`, explicit transactions | Multi-process write throughput is limited; no service lock until M2 |
| Restoring a corrupted, truncated or edited backup | `backup create` uses SQLite `VACUUM INTO` for a consistent snapshot, verifies it before publishing, and writes a sidecar manifest with file size, SHA-256, SQLite integrity results, schema/migration version and row counts; `backup verify` opens the database read-only and checks all of these, collecting every failure (exit 1 `backup_verification_failed`) | Backups are not signed. An attacker who edits both files and recomputes the hash and manifest can produce a backup that verifies; verification proves consistency with the manifest, not origin. Manifest values are untrusted input (size limit 1 MiB, typed parsing) |
| Half-written or overwritten backup files | Snapshot and manifest are built at temporary paths in the destination directory, flushed with `sync_all`, and renamed into place; existing backups are refused (exit 4); temporary files are removed on error; a missing manifest makes the backup fail verification | Power loss during rename is handled per file; a crash between the database and manifest renames leaves an incomplete backup that fails verification until a new backup is made |
| Backup leaks sensitive enrollment data | Backups contain the same workspace names, paths and consent scope as the live store; default location is inside the data directory; manifest contains only counts, hashes, versions and timestamps, no paths | Backups are not encrypted. Users who copy backups elsewhere must protect them. Deleting the live data directory does not remove backups written to other locations |
| Secrets in configuration | Config contains only non-sensitive settings; unknown keys rejected | Config file permissions rely on OS defaults; document guidance to restrict the data directory |

## Out of scope for M1

- Encrypting the local database at rest.
- Multi-user access control and teams.
- Remote/network operation.
- Tamper-evident audit logs or digital signatures on history or backups.
- Full file-content backup of workspaces (ECHOFORGE backs up only its own SQLite store).
- Backup encryption at rest and automatic restore.
- Sandboxing the ECHOFORGE process itself beyond the OS account boundary.

## Verification notes

- Unsafe-root refusals and duplicate handling are covered by core unit tests and CLI end-to-end tests.
- Forgetting leaves synthetic workspace files intact in the end-to-end test.
- Doctor reports failures without modifying data (write probe is created and removed; config/database are only read).
- Backup tests check manifest contents, read-only verification (no `-wal`/`-shm` side files, bytes unchanged), tampered database size/hash, edited manifest row counts, invalid and future-version manifests, missing manifest/database, and refusal to overwrite.
- Every unavailable command is tested to exit 6 without creating a data directory.

Report security issues privately as described in [../SECURITY.md](../SECURITY.md). Do not include private paths, tokens or database files in public issues.
