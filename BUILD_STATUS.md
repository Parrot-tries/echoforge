# BUILD STATUS

Last updated: 2026-12-18. Status legend: **Done** (implemented and verified locally), **Partial**, **Not started**. "Verified" means the evidence is recorded in this file; nothing is marked complete without a passing command.

## Milestones

| Milestone | Scope | Status |
| --- | --- | --- |
| M0 | Repository inspection, architecture decisions, Rust workspace, CI | **Done** (local checks pass; CI workflow committed but not yet run on GitHub) |
| M1 | Domain types, SQLite, config, `init`, workspace enrollment and controls | **Done** |
| M2 | Filesystem observer, bounded queue, ignore rules, reconciliation | Not started |
| M3 | Timeline storage, ordering, pagination, filters, JSON | Not started |
| M4 | Snapshot capture and completeness reporting | Not started |
| M5 | Snapshot comparison and unknown/unobserved semantics | Not started |
| M6 | Allowlisted environment fingerprints | Not started |
| M7 | Explainable drift detection and baselines | Not started |
| M8 | Memory graph projection and bounded traversal | Not started |
| M9 | Search, health/doctor extensions, retention, export, backup/restore verification | Not started |
| M10 | Ratatui dashboard | Not started |
| M11 | Cross-platform hardening, fault injection, benchmarks, documentation | Not started |
| M12 | Release packaging, CI hardening, security review, public release | Not started |

## Available commands (this build)

| Command | Implementation | Tests |
| --- | --- | --- |
| `echoforge init` | Create/verify data dir, atomic default config, SQLite + embedded migrations, pragma/integrity verification | CLI, storage |
| `echoforge config show` | Effective settings with source per key | CLI |
| `echoforge workspace add <path> --name <name> --consent [--content-hash]` | Consent gate, name validation, canonical path + safety checks, duplicate checks, transactional insert | Core, storage, CLI |
| `echoforge workspace list` / `show` | Repository list/get with ID, unique ID prefix or name resolution | Storage, app, CLI |
| `echoforge workspace pause` / `resume` | Domain state machine + optimistic UPDATE guard | Core, storage, CLI |
| `echoforge workspace forget <id> --confirm` | Transaction deletes workspace and cascades exclusions; never touches workspace files | Storage, CLI |
| `echoforge health` | Read-only quick_check, pragmas, schema version, FK check, measured DB size, workspace counts; observer reported as not available | CLI |
| `echoforge doctor` | Works on missing/invalid config and missing database; full integrity check, FK check, migrations, write probe, remediation hints | CLI |

## Unavailable commands (honest stubs, exit code 6, no side effects)

`observe start|status|stop` (M2), `timeline` (M3), `snapshot create|compare` (M4–M5), `drift scan` (M6–M7), `graph explore` (M8), `search` (M9), `backup create|verify` (M9), `tui` (M10). An end-to-end test runs every one of them with `--json` against a non-existent data directory and asserts exit code 6, error code `unavailable`, a clear message, and that no data directory was created.

## Verification log — 2026-12-18

Environment: Windows 11 (win32), Rust `rustc 1.100.1 (20ddd0171 2026-11-25)` / `cargo 1.100.1`, host toolchain `stable-x86_64-pc-windows-gnu`, MinGW gcc 16.2.0.

| Check | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | Exit 0 |
| Lints | `cargo clippy --workspace --all-targets -- -D warnings` | Exit 0, no warnings |
| Tests | `cargo test --workspace` | Exit 0: **53 passed, 0 failed** — echoforge-core 28 (incl. 3 proptest), echoforge-storage 9, echoforge-app 3, echoforge-cli unit 2, CLI integration 11 |
| Release build | `cargo build --workspace --release` | Exit 0 in 6m11s (includes bundled SQLite C build); `target/release/echoforge.exe` is 12,305,052 bytes |

Real CLI demo with `ECHOFORGE_HOME` set to a temporary directory and the synthetic workspace `examples/synthetic-workspace`:

| Step | Exit code | Observed |
| --- | --- | --- |
| `echoforge init` | 0 | Created data dir, `config.toml`, `echoforge.db`, data model version 1 |
| `echoforge workspace add <synthetic> --name "Synthetic Demo" --consent` | 0 | Enrolled; scope: filesystem events, file metadata; content hashing off; UTC consent timestamp stored |
| `echoforge workspace list` | 0 | One workspace, status active, content hash off |
| `echoforge workspace show "Synthetic Demo"` | 0 | Display and canonical paths, local timestamps with UTC and +05:45 offset |
| `echoforge workspace pause` then `resume` | 0 / 0 | Status paused with `paused_at`, then active with `paused_at` cleared |
| `echoforge health` | 0 | `ECHOFORGE health: ok`; 8 ok, 0 warning, 0 failure, 1 skipped (observer: not available, planned M2); database 86,016 bytes measured; 1 active workspace |
| `echoforge doctor` | 0 | `ECHOFORGE doctor: ok`; 11 ok, 0 failure, 1 skipped; migrations 1 of 1; integrity_check ok; write probe created and removed |
| `echoforge observe status` | 6 | `error: \`observe status\` is not available in this build (planned for M2)`; hint "Nothing was changed"; nothing created |
| `echoforge workspace forget "Synthetic Demo"` (no `--confirm`) | 5 | Refused; records still present |
| `echoforge workspace forget "Synthetic Demo" --confirm` | 0 | Records deleted; `examples/synthetic-workspace` files (`README.md`, `config/app.toml`, `src/greeting.txt`) still present with original content |

Bugs found and fixed during bring-up (all caught by checks, none hidden):

1. Initial compile failed: `echoforge-core` used `chrono` but did not declare it; added the dependency. Root workspace warnings for unused `authors` field and unused `chrono` went away.
2. A config test assumed generated config values report source `default`; `init` writes all defaults explicitly, so `config_file` is correct. Test updated to verify both `config_file` and `default` sources (partial config).
3. Storage list test assumed insertion order when timestamps were equal; deterministic ordering is `(created_at, id)`. Fixture now sets distinct creation times.
4. Clippy found three test-only issues (`to_string()` on workspace ID, clone-to-slice); fixed.
5. Removed a `rust-toolchain.toml` pin that made rustup target the MSVC toolchain on this machine; CI installs the toolchain explicitly.

Not yet verified:

- GitHub Actions CI on ubuntu-latest / windows-latest / macos-latest (workflow exists; repository not pushed to a remote yet).
- Linux and macOS behavior locally (only Windows was run here).
- Real filesystem observation (does not exist yet — M2), snapshots, drift, graph, search, backup/restore, TUI.
- Docker/packaging and release checksums (M12).

## Known limitations (current build)

- Observation does not exist yet: ECHOFORGE records enrollments only; `health` and `doctor` state that no observer is running.
- `max_pending_events`, `reconcile_interval_secs` and `builtin_excludes_enabled` in config are defined and validated now; the observer consumes them in M2.
- Per-workspace configuration overrides are not implemented yet (config is global for the data directory).
- Windows is tested locally. Linux and macOS jobs exist in CI but are not yet verified here.
- On Unix, removable/network mounts are not classified (Windows uses `GetDriveTypeW` and UNC detection); root and home checks apply on all platforms.
- Paths must be valid UTF-8 for storage. Non-UTF-8 paths are rejected with an explicit error.
- `workspace add` accepts an explicit content-hash opt-in and stores the consent scope, but hashing/observing begins in M2+.
- No backup/restore command yet (M9). See docs/RECOVERY.md for manual recovery.
- No release binaries, packaging, benchmarks, or TUI yet.
- Release build is slow on this Windows GNU setup (6m11s, mostly bundled SQLite C compilation); dev/test builds are fast after the first compile. Benchmarks are not measured yet.

## How to continue (next agent)

1. Read `docs/ARCHITECTURE.md`, `docs/DATA_MODEL.md`, `BUILD_STATUS.md` and the M2 work packages (WP-004, WP-005, WP-009, WP-014–WP-016, WP-045–WP-048, WP-055, WP-095).
2. Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` to confirm the M0–M1 baseline is green (53 tests).
3. Add migration `0002_*.sql` for events/excludes/checkpoints (never edit `0001_initial.sql` after release; add a forward migration and a migration test), then implement `echoforge-observer` and `echoforge-query` as new workspace crates. Add `notify` behind a platform-neutral collector interface; treat OS notifications as hints; persist checkpoints and reconcile to recover from missed events.
4. Keep every unavailable command either implemented with real tests or marked unavailable; never replace a stub with a fake handler.
5. Respect the consent scope already stored per workspace: do not observe or hash when the corresponding flag is off.
