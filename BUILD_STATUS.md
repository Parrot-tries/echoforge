# BUILD STATUS

Last updated: 2026-12-18. Status legend: **Done** (implemented and verified locally), **Partial**, **Not started**. "Verified" means the evidence is recorded in this file; nothing is marked complete without a passing command.

## Milestones

| Milestone | Scope | Status |
| --- | --- | --- |
| M0 | Repository inspection, architecture decisions, Rust workspace, CI | **Done** (local checks pass; GitHub Actions CI passes on ubuntu-latest, windows-latest and macos-latest) |
| M1 | Domain types, SQLite, config, `init`, workspace enrollment and controls | **Done** |
| M2 | Filesystem observer, bounded queue, ignore rules with dry-run, reconciliation with checkpoints | **Done** (local checks and release demo pass on Windows; Linux/macOS observer behavior not yet run here) |
| M3 | Timeline storage, ordering, pagination, filters, JSON | Not started (event normalization and dedup were delivered in M2) |
| M4 | Snapshot capture and completeness reporting | Not started |
| M5 | Snapshot comparison and unknown/unobserved semantics | Not started |
| M6 | Allowlisted environment fingerprints | Not started |
| M7 | Explainable drift detection and baselines | Not started |
| M8 | Memory graph projection and bounded traversal | Not started |
| M9 | Search, health/doctor extensions, retention, export, backup/restore verification | **Partial** — `backup create` / `backup verify` implemented and tested (consistent SQLite snapshot, manifest, atomic publish, read-only integrity verification); search, query grammar, retention, export/import, restore automation and storage observability are not started |
| M10 | Ratatui dashboard | Not started |
| M11 | Cross-platform hardening, fault injection, benchmarks, documentation | Not started |
| M12 | Release packaging, CI hardening, security review, public release | Not started |

## Available commands (this build)

| Command | Implementation | Tests |
| --- | --- | --- |
| `echoforge init` | Create/verify data dir, atomic default config, SQLite + embedded migrations (`0001`, `0002`), pragma/integrity verification; upgrades M1 stores to data model version 2 | CLI, storage |
| `echoforge config show` | Effective settings with source per key | CLI |
| `echoforge workspace add <path> --name <name> --consent [--content-hash]` | Consent gate, name validation, canonical path + safety checks, duplicate checks, transactional insert | Core, storage, CLI |
| `echoforge workspace list` / `show` | Repository list/get with ID, unique ID prefix or name resolution | Storage, app, CLI |
| `echoforge workspace pause` / `resume` | Domain state machine + optimistic UPDATE guard; a running observer stops on pause | Core, storage, CLI |
| `echoforge workspace forget <id> --confirm` | Transaction deletes workspace and cascades exclusions and all observation rows; never touches workspace files | Storage, CLI |
| `echoforge workspace exclude list <workspace>` | Stored workspace rules, read-only `.echoforgeignore` rules, built-in directory rules, internal exclusions and warnings | Observer, CLI |
| `echoforge workspace exclude add <workspace> <pattern> [--dry-run]` | Pattern validation; dry-run scans read-only with metadata/hash off, lists excluded items with deciding rule, persists nothing; apply stores rule (duplicate exit 4, invalid exit 1) | Observer, app, CLI |
| `echoforge workspace exclude remove <workspace> <pattern>` | Removes one stored rule; missing rule exits 3 | Storage, CLI |
| `echoforge observe start <workspace>` | Foreground observer: `notify` behind `EventCollector`, bounded non-blocking queue with counted drops, normalization/dedup, bounded scans, consent-gated metadata/hash, reconciliation checkpoints, gaps, lock/stop files, pause/removal/scope checks | Observer, storage, app, CLI |
| `echoforge observe status` | Read-only `running` / `not_running` / `stale_lock`, lock/session details, observation counts, checkpoint and latest gap | App, CLI |
| `echoforge observe stop` | Cooperative stop via stop file (10 s wait), or explicit stale/unreadable lock and stale session cleanup | Observer, app, CLI |
| `echoforge health` | Read-only quick_check, pragmas, schema version, FK check, measured DB size, workspace counts; real observer state (`running`/`not_running`/`stale_lock`), stale lock is a warning | CLI |
| `echoforge doctor` | Works on missing/invalid config and missing database; full integrity check, FK check, migrations, write probe, observer lock check, remediation hints | CLI |
| `echoforge backup create [--output <path>]` | `VACUUM INTO` consistent snapshot; verified before publish (integrity_check, FK check, data model version 2, 2 migrations, row counts); sidecar JSON manifest; atomic temp files + `sync_all` + rename; refuses overwrite | Storage, app, CLI |
| `echoforge backup verify <path>` | Accepts `.db` or `.manifest.json`; opens read-only; checks manifest, size, SHA-256, integrity, FK, data model version 2, migration count 2 and row counts; collects all failures | App, CLI |

## Unavailable commands (honest stubs, exit code 6, no side effects)

`timeline` (M3), `snapshot create|compare` (M4–M5), `drift scan` (M6–M7), `graph explore` (M8), `search` (M9), `tui` (M10). `observe start|status|stop`, `workspace exclude list|add|remove`, `backup create` and `backup verify` are implemented and were removed from this list. An end-to-end test runs every remaining unavailable command with `--json` against a non-existent data directory and asserts exit code 6, error code `unavailable`, a clear message, and that no data directory was created.

## Verification log — M2 (2026-12-18)

Environment: Windows 11 (win32), Rust `rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1`, host toolchain `stable-x86_64-pc-windows-gnu`, MinGW gcc 16.2.0.

| Check | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | Exit 0 |
| Lints | `cargo clippy --workspace --all-targets -- -D warnings` | Exit 0, no warnings |
| Tests | `cargo test --workspace` | Exit 0: **91 passed, 0 failed** — echoforge-core 28 (incl. 3 proptest), echoforge-observer 20 (incl. 1 proptest), echoforge-storage 15, echoforge-app 10, echoforge-cli unit 2, CLI integration 16 |
| Release build | `cargo build --workspace --release` | Exit 0 in 3m39s (incremental after dependency build); `target/release/echoforge.exe` rebuilt with observer and exclusion commands |

Real release-binary demo with `--data-dir` set to a temporary store and a temporary copy of `examples/synthetic-workspace` (plus synthetic `scratch.tmp` and `node_modules/pkg/index.js`); the demo directory was removed afterwards:

| Step | Exit code | Observed |
| --- | --- | --- |
| `echoforge init` | 0 | Created store; data model version 2 |
| `echoforge workspace add <copy> --name "Synthetic Demo" --consent` | 0 | Enrolled; scope: filesystem events, file metadata; content hashing off |
| `echoforge workspace exclude add "Synthetic Demo" "*.tmp" --dry-run` | 0 | `dry_run: true`, `persisted: false`, `scan_complete: true`, `scanned_entries: 5`, `would_exclude_total: 2`; listed `scratch.tmp` with `workspace` rule `*.tmp` and `node_modules` with `builtin` rule `node_modules/`; no rule saved |
| `echoforge workspace exclude add "Synthetic Demo" "*.tmp"` then `exclude list` | 0 / 0 | Rule stored; list showed `*.tmp`, `builtin_excludes_enabled: true`, `.echoforgeignore` absent (`exists: false`) |
| `echoforge observe start "Synthetic Demo"` (background) | running | `observe status` showed `state: running`, lock pid 23368, startup checkpoint complete, `indexed_entries: 5` |
| Create `demo-new.txt` in the workspace copy | — | `observe status` showed `events: 1`, `indexed_entries: 6`, session `events_recorded: 1` |
| `echoforge observe stop` | 0 | Cooperative stop; foreground `observe start` exited 0 with `status: stopped`, `stop_reason: stop_requested`, `events_recorded: 1`, `duplicates_suppressed: 0`, `reconcile_count: 1`, `indexed_entries: 6`, `gaps: 0`; lock and stop files removed |
| `echoforge health` | 0 | `status: ok`; observer check ok; data model version 2 |
| `echoforge backup create` | 0 | Backup written (122,880 bytes, SHA-256 `aa285a5e82d715acb572ee72f729b6f40801f5c07d04d9f991ff23f24e683779`); manifest data model version 2, 2 migrations; rows: `_sqlx_migrations=2, events=1, observation_checkpoints=1, observation_gaps=0, observed_files=6, observer_sessions=1, workspaces=1` |
| `echoforge backup verify <backup.db>` | 0 | `verified: true` |
| Workspace files after demo | — | `demo-new.txt` and `scratch.tmp` intact; ECHOFORGE did not modify or delete workspace files |

Automated test coverage added for M2:

- **Observer crate (20 tests):** bounded memory collector and drop counts; `notify` watcher reports a synthetic file; ignore pattern validation/normalisation, glob matching, rule attribution for workspace/ignore_file/builtin/internal, directory-only rules and descendants, bounded read-only `.echoforgeignore` reader, proptest decision safety; scan consent (metadata off, hash opt-in with known SHA-256, large-file skip), scan limits (entries/depth), symlink non-traversal (Unix), reconciliation diff (added/modified/deleted/prune; no deletions on incomplete scan; metadata-off unknown); lock exclusivity and owner-only release; stop request round trip; platform liveness for current PID and zero.
- **Storage (15 tests, 4 new):** migration 0002 creates all observation tables and data model version 2; event/state/checkpoint/session/gap round trips; partial unique index allows only one running session; gap recovery; exclusion rule add/list/remove and duplicate error; forgetting a workspace cascades all observation rows and removes rules.
- **App (10 tests, 5 new):** metadata and hash captured only under stored scope; exclusions/rename/deletion/dedup batch behavior; refused observation for paused workspace (`workspace_paused`, exit 4) and missing filesystem-event consent (`scope_not_consented`, exit 5) with no lock left; live observer run with stored metadata off and content hash on verifying stored events and indexed state; relative path handling for plain and Windows verbatim prefixes.
- **CLI end-to-end (16 tests, 3 new):** exclusion dry-run with rule attribution and no persistence, human dry-run output, add/list/remove, duplicate/invalid/missing errors, `.echoforgeignore` and workspace files unchanged; live observer start/status/duplicate-start refusal/created and modified events/cooperative stop/final JSON/status after stop/stop again no-op; pause stopping the observer, start refusal while paused, stale lock reporting in status/health/doctor, start refusal on stale lock, explicit stale-lock cleanup, and restart-gap recovery. Existing init/health/doctor/backup/unavailable tests updated for data model version 2, two migrations, real observer states and removal of `observe` from the unavailable list.

Defects found and fixed during M2 (all from checks, none hidden):

1. Observer events used source `"observer"` while migration `0002` allows `'watcher'`/`'reconciliation'`; the live observer failed with a CHECK constraint error. Fixed to `"watcher"` and covered by the live CLI and app tests.
2. Rename detection pushed no `(old, new)` pair because the helper ignored an equal old path; a rename produced separate deleted and created events. Fixed the pair construction; app test asserts one `renamed` event with previous path.
3. A CLI test observed `state: running` before the startup checkpoint was written and failed on a null checkpoint; the test now waits for the startup checkpoint. The failed test had left an observer child running; it was stopped and the test rerun.
4. Clippy found two library issues (`format!` on a string, manual modulo) and test-style issues (`assert_eq!` with literal bools, `>= x + 1`); all fixed.
5. Internal exclusion `.echoforgeignore` was attributed to `builtin` instead of `internal`; fixed and asserted in the dry-run test.

Not yet verified for M2:

- Linux and macOS observer behavior locally (only Windows was run on this machine). The Unix `kill(pid, 0)` liveness path and Unix symlink scan test run on the Linux and macOS CI jobs and pass there.
- CI on ubuntu-latest / windows-latest / macos-latest: passing (fmt, clippy with `-D warnings`, `cargo test --workspace`, release build). On Linux and macOS the workspace runs 93 tests instead of 91 because two Unix-only tests are compiled in (core 29, observer 21). A test fix on 2026-12-19 changed one duplicate-path test to use a single path spelling, because the earlier version relied on Windows case-insensitive paths.
- Live end-to-end queue overflow and watcher-error paths (collector drop counting and storage gap/recovery are unit-tested; the app loop's overflow branch is not driven by an end-to-end test).
- Live end-to-end incomplete-scan reconciliation and `scan_incomplete` gap recovery (scan limits and diff semantics are unit-tested; storage gap recovery is tested).
- Ctrl+C stop, `observer_stop_timeout`, and `workspace_removed` stop in a live CLI run (pause stop, cooperative stop and stale lock are tested end-to-end).
- Upgrade of an actual M1 database file through `echoforge init` (migration 0002 is tested on a fresh database; SQLx applies pending migrations in order).
- Large-workspace performance, scan duration limits in real time, and backup timing under concurrent observer writes (no benchmark yet).

## Earlier verification (M0, M1, backup slice)

- M0/M1: fmt, clippy, 59 tests and release build passed on Windows; CLI demo covered init, enrollment, pause/resume, health, doctor, forget leaving synthetic files intact.
- Backup slice: `backup create` / `backup verify` verified with 59 tests and a release demo covering default and `--output` backups, manifest fields, read-only verification, tamper detection, overwrite refusal and missing files. Those tests now run against data model version 2 and two migrations.

## Known limitations (current build)

- The observer runs in the foreground only (`observe start`); there is no background daemon or service. Closing the terminal or crashing leaves a stale lock and running session; `observe status` reports `stale_lock`, `observe stop` clears it, and the next start reconciles and records an `observer_restart` gap.
- A stale lock is never cleared automatically by `observe start`; this is deliberate to avoid two observers. PID reuse can make a dead owner appear alive; `observe stop` then waits and may time out (exit 4).
- `observe stop` waits up to 10 seconds; a hung observer causes `observer_stop_timeout` and leaves the lock in place.
- An incomplete scan (entry/depth/duration limit or inaccessible/escaping path) records a `scan_incomplete` gap, sets `reconcile_needed = 1`, and never concludes deletions. Repeated inaccessible paths can keep the checkpoint incomplete until fixed.
- Content hashing is opt-in at enrollment (`--content-hash`); there is no command yet to change the stored scope after enrollment. Hashing skips files larger than 64 MiB (counted in scan output).
- Without metadata consent, change detection relies on hints and cannot compare size/mtime; repeated identical modified hints are deduplicated and counted.
- The data directory must not equal the workspace root (`data_dir_overlaps_workspace`); a data directory strictly inside the workspace is excluded internally.
- Per-workspace configuration overrides are not implemented yet (config is global for the data directory).
- Windows is tested locally. Linux and macOS are covered by CI only; no interactive Linux or macOS run was done here.
- On Unix, removable/network mounts are not classified (Windows uses `GetDriveTypeW` and UNC detection); root and home checks apply on all platforms.
- Paths must be valid UTF-8 for storage. Non-UTF-8 paths are rejected at enrollment and skipped as inaccessible during scanning.
- `backup create` and `backup verify` exist, but automatic restore is not implemented yet (M9). Restore is manual and documented in docs/RECOVERY.md (verify first, restore into a staging directory).
- A backup is two sibling files: `<name>.db` and `<name>.db.manifest.json`. Moving or copying a lone `.db` file makes verification fail (missing manifest). Backups are not encrypted and not digitally signed. Default backup location is `<data-dir>/backups/`.
- Old backups are never pruned automatically; delete them yourself. Forgetting a workspace in the live store does not remove it from earlier backups.
- `backup verify` deliberately rejects backups with a newer manifest schema version or unsupported data model version or migration count; this build expects data model version 2 and two migrations.
- No release binaries, packaging, benchmarks, or TUI yet.

## How to continue (next agent)

1. Read `docs/ARCHITECTURE.md`, `docs/DATA_MODEL.md`, `docs/adr/0006-filesystem-observer-and-reconciliation.md`, `BUILD_STATUS.md` and the M3 work packages.
2. Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` to confirm the baseline is green (91 tests, including M2 observer/exclusion coverage).
3. M3: build timeline queries over the existing `events` table (`event_order` ordering, pagination, workspace/kind/path/time filters, JSON output) and replace the `timeline` unavailable stub only when implemented and tested. Keep `snapshot`, `drift`, `graph`, `search`, `tui` as honest exit-6 stubs until their milestones.
4. Keep every unavailable command either implemented with real tests or marked unavailable; never replace a stub with a fake handler.
5. Respect the stored consent scope: do not observe or hash when the corresponding flag is off. Keep the observer read-only toward workspaces.
6. For restore (WP-041 in M9): verify the backup first with `backup verify`, restore into a new staging directory instead of replacing live state directly, and never rely on a lone database file without its manifest. Keep the manifest `schema_version` forward-compatible when adding fields.
