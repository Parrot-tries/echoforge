# Threat model

Scope: ECHOFORGE M0–M2 plus `backup create` / `backup verify` (early M9 slice) as built in this repository (local CLI, SQLite data directory, explicit workspace enrollment, foreground filesystem observer). Later milestones add timeline queries, snapshots and graph features; this document will be extended with them.

## Assets

1. **Workspace contents and secrets** — files inside and outside enrolled roots.
2. **User privacy** — which directories exist, their names and paths, consent scope, activity history.
3. **ECHOFORGE history integrity** — enrollment records, observation events, indexed state, checkpoints, gaps and later timeline/snapshots; a corrupted or incomplete history must not silently appear valid.
4. **User machine** — no code execution from workspace contents, no privilege escalation, no unexpected writes.
5. **Supply chain** — Cargo dependencies compiled into the binary.

## Trust boundaries and actors

- **Local user** — trusted to choose roots and confirm destructive actions; commands require explicit `--consent` and `--confirm`.
- **Malicious or accidental workspace contents** — untrusted data; must never be executed or parsed as instructions.
- **Other local processes/users** — partially trusted; rely on OS file permissions for the data directory. SQLite uses WAL and a 5s busy timeout.
- **Network attackers** — no network surface exists in M2 (no network crate, no listeners).
- **Dependency maintainers** — supply-chain boundary via Cargo.lock.

## Threats and mitigations

| Threat | Mitigation in M1 | Residual risk |
| --- | --- | --- |
| Silently enrolling a whole drive, home directory or network share | `workspace add` requires `--consent`; refuses filesystem roots, the home directory and any ancestor of home; rejects UNC paths and non-fixed drives on Windows via `GetDriveTypeW` | Unix network/removable mounts are not classified; users can still explicitly enroll a very large directory outside home |
| Symlink or junction escape to another location | The enrolled root is canonicalised; display and canonical forms are stored separately and shown when they differ. During observation and scanning, symlinks are recorded as `symlink` entries and never traversed; every directory is canonical-checked against the canonical workspace root, and directories resolving outside the root are skipped and recorded as inaccessible (making the scan incomplete) | On Unix, mount points inside a workspace are not classified; a directory replaced by a mount point after the check is not detected |
| Path traversal through crafted names | Paths come from the OS and must be valid UTF-8; identity keys normalise separators; no path is joined from workspace data in M1 | Future features must keep validating canonical containment |
| TOCTOU: root directory changes between validation and use | The workspace root is canonicalised at start; each scanned directory is canonical-checked before traversal; missing/inaccessible entries are recorded and make the scan incomplete; watcher hints are verified by inspecting current state and comparing with indexed state | A path can still change between inspection and commit; events describe observed state at inspection time, and reconciliation corrects drift later |
| Collecting secrets or content | No file contents, environment variables, credentials or clipboard are collected. Metadata (size, modification time) is stored only when the stored metadata scope is true. Content hashing is a separate opt-in (`--content-hash`): it streams SHA-256 with a 64 KiB buffer, skips files over 64 MiB, and stores only the digest. Config rejects unknown keys; logs exclude paths/values. `.echoforgeignore` is read-only and bounded (64 KiB, 512 rules) | Paths and names themselves can be sensitive; SHA-256 of small files can identify known content; backups contain the same history and are not encrypted |
| Malicious workspace files executing code | ECHOFORGE never runs scripts, manifests, hooks or commands found in workspaces; no shell invocation exists in the codebase | Future manifest parsing must use data-only parsers without executing anything |
| Destroying workspace files on forget | `forget` only deletes database rows inside one transaction; CLI states files were not touched; tests assert a marker file survives | SQLite deleted pages may persist in the database file; workspace files unaffected |
| Silent data loss on migration | Migrations are embedded, checksummed by SQLx, applied only by `init`; normal commands refuse out-of-date schemas; no destructive migration exists | Future destructive migrations must add backup + confirmation before merging |
| Database tampering or corruption treated as valid | `STRICT` tables, `CHECK` constraints, foreign keys ON, `integrity_check`/`quick_check`, `foreign_key_check`, schema version check, corrupt-row parsing errors | Local attackers with write access to the data directory can still alter it; no cryptographic signing of history in M1 |
| Misleading health/doctor | Missing config/database are explicit failures with remediation; observer state is read from the lock file and session records (`running`, `not_running`, `stale_lock`) with a warning and remediation for stale locks; gaps and incomplete scans are recorded explicitly | A live PID check is best effort; PID reuse could make a stale lock look live until `observe stop` is attempted |
| Leaking data in logs or errors | No content/value logging; error messages contain user-supplied paths only; no telemetry | Issue reports could contain private paths; SECURITY.md and issue templates warn users |
| Resource exhaustion during observation | Bounded hint queue (`max_pending_events`, non-blocking `try_send`, counted drops); at most 256 hints drained per iteration; scans bounded to 50,000 entries, depth 64 and 30 s; hash files limited to 64 MiB with a 64 KiB buffer; ignore file limited to 64 KiB and 512 rules; patterns limited to 256 characters; deduper bounded to 1024 entries; event batches bounded | A very large workspace can hit scan limits; it is recorded as an incomplete scan and no deletions are concluded. Graph limits remain for M8 |
| Supply-chain compromise | Minimal dependency set, committed `Cargo.lock`, MIT-licensed crates, no build scripts authored by this project; CI uses read-only token | No `cargo-audit`/`cargo-deny` gate yet; planned for M12 (WP-061) |
| Concurrent writers corrupting state | SQLite WAL, busy timeout, optimistic status guard `WHERE status = expected`, explicit transactions; events and indexed-state changes commit in one transaction; one observer per data directory enforced by an atomic lock file and a partial unique index on running sessions | Multi-process write throughput is limited; a lock file on a filesystem without reliable atomic create/rename is not supported |
| Dropped or missed filesystem hints presented as complete history | OS hints are treated as hints; queue overflow and watcher errors are counted, recorded as `queue_overflow` gaps, and trigger reconciliation; startup after a checkpoint records an `observer_restart` gap; incomplete scans record `scan_incomplete` gaps and never conclude deletions; complete reconciliations recover open gaps with recovered change counts | Changes that happen and revert entirely between observations can be missed; ECHOFORGE reports gaps and reconciliation results, not a guarantee of every intermediate state |
| Stale lock blocks observation or hides a running observer | Lock records PID and session ID; liveness checked via `OpenProcess`/`GetExitCodeProcess` (Windows) or `kill(pid, 0)` (Unix); `observe status`, `health` and `doctor` report `stale_lock`; `observe start` refuses with a hint; only `observe stop` clears it explicitly | PID reuse can make a dead owner appear alive; a live but hung observer causes `observe stop` to time out (exit 4) and leaves the lock in place |
| Malicious or malformed ignore patterns | Patterns validated (length, control characters, no `!`, `\`, `.`/`..` segments); invalid stored or `.echoforgeignore` lines are skipped with warnings; `.echoforgeignore` read-only and bounded; glob matching uses memoised matching and rejects overlong paths | A user-supplied pattern can still exclude more than intended; dry-run preview and rule attribution make this visible before saving |
| Observer records its own data directory | If the data directory is strictly inside the workspace, it is excluded internally; if it equals the workspace root, `observe start` refuses with `data_dir_overlaps_workspace` (exit 4) | A data directory moved into the workspace while an observer runs is not re-checked until restart |
| Observation continues after consent is withdrawn or workspace is paused/forgotten | `observe start` requires an active workspace and stored filesystem-event consent; the running loop checks workspace status and scope about every 500 ms and stops with `workspace_paused`, `workspace_removed` or `scope_not_consented`; `workspace forget` cascades observation rows | A stop takes up to about half a second; hints already queued are not processed after the stop check breaks the loop |
| Restoring a corrupted, truncated or edited backup | `backup create` uses SQLite `VACUUM INTO` for a consistent snapshot, verifies it before publishing, and writes a sidecar manifest with file size, SHA-256, SQLite integrity results, schema/migration version and row counts; `backup verify` opens the database read-only and checks all of these, collecting every failure (exit 1 `backup_verification_failed`) | Backups are not signed. An attacker who edits both files and recomputes the hash and manifest can produce a backup that verifies; verification proves consistency with the manifest, not origin. Manifest values are untrusted input (size limit 1 MiB, typed parsing) |
| Half-written or overwritten backup files | Snapshot and manifest are built at temporary paths in the destination directory, flushed with `sync_all`, and renamed into place; existing backups are refused (exit 4); temporary files are removed on error; a missing manifest makes the backup fail verification | Power loss during rename is handled per file; a crash between the database and manifest renames leaves an incomplete backup that fails verification until a new backup is made |
| Backup leaks sensitive enrollment data | Backups contain the same workspace names, paths and consent scope as the live store; default location is inside the data directory; manifest contains only counts, hashes, versions and timestamps, no paths | Backups are not encrypted. Users who copy backups elsewhere must protect them. Deleting the live data directory does not remove backups written to other locations |
| Secrets in configuration | Config contains only non-sensitive settings; unknown keys rejected | Config file permissions rely on OS defaults; document guidance to restrict the data directory |

## Out of scope for M2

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
- Observer tests cover bounded queue drops, ignore rule attribution and validation, scan limits, symlink non-traversal (Unix), metadata/hash consent (including a live run with metadata off and content hash on), rename/delete/dedup batches, lock exclusivity, stale-lock reporting/refusal/cleanup, pause stopping the observer, restart-gap recovery, and that workspace files are never modified or deleted.
- Exclusion tests cover read-only dry-run with rule attribution and no persistence, add/list/remove, duplicate and invalid patterns, and an unchanged `.echoforgeignore`.

Report security issues privately as described in [../SECURITY.md](../SECURITY.md). Do not include private paths, tokens or database files in public issues.
