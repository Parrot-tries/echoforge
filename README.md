<div align="center">

<img src="docs/assets/hero.png" alt="ECHOFORGE hero illustration: a calm workspace with a glass hourglass and documents" width="880">

# ECHOFORGE

**The Digital Environment Time Machine.**

_Observe. Understand. Travel._

[![CI](https://github.com/Parrot-tries/echoforge/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Parrot-tries/echoforge/actions/workflows/ci.yml)
[![Rust](https://img.shields.io/badge/Rust-stable-orange?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Local-first](https://img.shields.io/badge/local--first-no%20telemetry-2f6fbe)](#privacy-first)
[![Tests](https://img.shields.io/badge/tests-91%20passing-brightgreen)](#development-checks)
[![SQLite](https://img.shields.io/badge/storage-SQLite-1f4f8f?logo=sqlite&logoColor=white)](docs/DATA_MODEL.md)
[![License: MIT](https://img.shields.io/badge/license-MIT-8a6d3b)](LICENSE)
[![Status](https://img.shields.io/badge/status-pre--release-fbf7ee?labelColor=8a6d3b)](#what-works-in-this-build)

[Landing page](https://parrot-tries.github.io/echoforge/) · [Portfolio case study](https://parrot-tries.github.io/#project-echoforge) · [Releases](https://github.com/Parrot-tries/echoforge/releases) · [CLI reference](docs/CLI_REFERENCE.md) · [Privacy](docs/PRIVACY.md) · [Threat model](docs/THREAT_MODEL.md)

</div>

ECHOFORGE is a local-first Rust application that records explicitly authorized workspace metadata and filesystem events. It is designed to make that history searchable, comparable and explainable; in this pre-release build, timeline, snapshot comparison, search and the TUI are not available yet. It is a workspace history and environment-change explanation engine. It is **not** a system monitor, backup utility, task manager, antivirus or cloud analytics platform.

> **Status: pre-release (M0, M1 and M2 complete; `backup create` / `backup verify` implemented early from M9).** The working build has `init`, explicit workspace enrollment controls (add, list, show, pause, resume, forget), exclusion rules with dry-run, the filesystem observer (`observe start`, `status`, `stop`), `config show`, `health`, `doctor`, `backup create` and `backup verify`. Timeline, snapshots, drift, graph, search and the TUI are clearly marked unavailable in the CLI and do nothing. See [BUILD_STATUS.md](BUILD_STATUS.md) and [docs/ROADMAP.md](docs/ROADMAP.md). No production release is claimed.

## At a glance

| | |
| --- | --- |
| Language | Rust (edition 2021), five-crate workspace |
| Interface | Command line (`echoforge`), human-readable or `--json` |
| Storage | SQLite via SQLx, WAL and `synchronous=FULL`, embedded migrations |
| Network | None: no telemetry, no cloud calls, no network code |
| Platforms | CI on Ubuntu, Windows and macOS; feature work verified locally on Windows (see [docs/PLATFORM_SUPPORT.md](docs/PLATFORM_SUPPORT.md)) |
| Status | Pre-release: M0–M2 plus `backup create` and `backup verify` |
| License | MIT |

## Contents

- [At a glance](#at-a-glance) · [Quick start](#quick-start) · [Privacy first](#privacy-first) · [What works in this build](#what-works-in-this-build)
- [How it works](#how-it-works) · [Architecture at a glance](#architecture-at-a-glance) · [Repository map](#repository-map) · [Development checks](#development-checks) · [Documentation](#documentation)

## Quick start

Requires a stable Rust toolchain (edition 2021; built and tested with Rust 1.100). Run from the repository root:

```bash
cargo build --release
target/release/echoforge init
target/release/echoforge workspace add ./examples/synthetic-workspace --name "Synthetic Demo" --consent
target/release/echoforge workspace exclude add "Synthetic Demo" "*.tmp" --dry-run
target/release/echoforge workspace exclude add "Synthetic Demo" "*.tmp"
target/release/echoforge observe start "Synthetic Demo"        # foreground; Ctrl+C or another terminal: observe stop
target/release/echoforge health
target/release/echoforge backup create --output ./synthetic-backup.db
target/release/echoforge backup verify ./synthetic-backup.db
```

On Windows the binary is `target\release\echoforge.exe`. Use `--json` on any command for machine-readable output, or `--data-dir <DIR>` / `ECHOFORGE_HOME` to choose the data directory (default: `~/.echoforge`).

`examples/synthetic-workspace` is clearly labelled synthetic demo data. Never use your personal workspace as a test fixture.

## Privacy first

- **Explicit opt-in for every root.** `workspace add` refuses to run without `--consent`.
- **Safe defaults.** Enrollment records the workspace path, display name, consent timestamp and observation scope. No file contents are read. Content hashing is a separate opt-in (`--content-hash`) and off by default.
- **Consent scope is enforced while running.** `observe start` refuses a paused workspace or a stored scope without filesystem events. With metadata consent off, size and modification time stay null. With content hashing off, ECHOFORGE never reads file content; with it on, it streams SHA-256 fingerprints and never stores content.
- **No surveillance.** No keylogging, screenshots, clipboard capture, browser history, credential or token collection, private-key collection, or wholesale environment-variable capture.
- **Local only.** No telemetry and no network code. Any future network capability must be opt-in and disabled by default.
- **Full control.** Pause, resume, forget. A running observer stops within about half a second when its workspace is paused or removed. `workspace forget --confirm` deletes only ECHOFORGE's records; it never touches files inside the workspace.
- **Dangerous roots refused.** Filesystem roots, the home directory and its parents, network shares, and (on Windows) removable or non-fixed drives are rejected.
- **Honest about gaps.** ECHOFORGE cannot reconstruct states it never observed. Queue overflow, restarts and incomplete scans are recorded as gaps; dropped hints trigger reconciliation; an incomplete scan never concludes deletions.

Read [docs/PRIVACY.md](docs/PRIVACY.md) and [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md) before enrolling anything.

## What works in this build

| Command | Status | Notes |
| --- | --- | --- |
| `echoforge init` | Available | Creates or verifies the data directory, typed `config.toml`, SQLite database and schema. Idempotent; applies forward migrations (`0001`, `0002`). |
| `echoforge config show` | Available | Effective values and the source of every setting (`flag`, `env`, `config_file`, `default`). |
| `echoforge workspace add <path> --name <name> --consent [--content-hash]` | Available | Validated, explicit enrollment. Refuses unsafe roots; rejects duplicate path or name. |
| `echoforge workspace list` / `show` | Available | Workspaces can be referenced by full ID, unique ID prefix or name. |
| `echoforge workspace pause` / `resume` | Available | Guarded lifecycle transitions; history is kept. Pausing a running workspace stops its observer. |
| `echoforge workspace forget <id> --confirm` | Available | Removes ECHOFORGE records only (observation rows cascade); workspace files are never touched. |
| `echoforge workspace exclude list <workspace>` | Available | Lists stored rules, read-only `.echoforgeignore` rules, built-in directory rules and internal exclusions, with warnings. |
| `echoforge workspace exclude add <workspace> <pattern> [--dry-run]` | Available | `--dry-run` scans read-only with metadata and hashing off, shows excluded items with the deciding rule, and saves nothing. Apply validates and stores the rule. |
| `echoforge workspace exclude remove <workspace> <pattern>` | Available | Removes one stored workspace rule (missing rule exits 3). |
| `echoforge observe start <workspace>` | Available | Foreground observer: platform-neutral collector behind `notify`, bounded queue, normalization, dedup, reconciliation checkpoints, gaps, lock and cooperative stop. Stops on Ctrl+C, `observe stop`, workspace pause or removal. |
| `echoforge observe status` | Available | Read-only: `running`, `not_running` or `stale_lock`, lock/session details and observation counts/checkpoint/latest gap. |
| `echoforge observe stop` | Available | Cooperative stop of a running observer, or explicit cleanup of a stale lock or stale running session. |
| `echoforge health` | Available | Fast read-only checks; separates warnings from failures; reports real observer state (`running`/`not_running`/`stale_lock`). |
| `echoforge doctor` | Available | Detailed diagnostics with remediation hints; still works when the config or database is broken. |
| `echoforge backup create [--output <path>]` | Available | Consistent SQLite snapshot (`VACUUM INTO`) plus a JSON manifest; verified before publishing; atomic writes; never overwrites. Data model version 2. |
| `echoforge backup verify <path>` | Available | Read-only check of the manifest, SHA-256, file size, integrity check, foreign keys, schema version and row counts. Detects tampering or missing files. |
| `timeline`, `snapshot`, `drift`, `graph`, `search`, `tui` | **Unavailable** | Listed in `--help` with `[unavailable: planned for ...]`. Exit code 6, clear message, no side effects. |

Full flags, examples, JSON schema and exit codes: [docs/CLI_REFERENCE.md](docs/CLI_REFERENCE.md).

## How it works

<p align="center">
  <img src="docs/assets/consent-flow.svg" alt="Consent → Observe → Reconcile → Verify flow" width="920">
</p>

1. **Enroll** a workspace with explicit `--consent`. Unsafe roots are refused.
2. **Observe** filesystem changes with a bounded queue and clear ignore rules.
3. **Reconcile** watched changes with bounded scans and checkpoints. Incomplete scans are gaps, not deletions.
4. **Verify** your history with `health`, `doctor`, `backup create` and `backup verify`.

## Architecture at a glance

<p align="center">
  <img src="docs/assets/architecture.svg" alt="ECHOFORGE architecture: CLI, app, core, storage, observer and local SQLite" width="920">
</p>

```
echoforge-cli (clap) ──► echoforge-app ──► echoforge-storage (SQLx + SQLite)
                              │       └──► echoforge-core (domain, invariants, typed errors)
                              └──────────► echoforge-observer (collector, ignore rules, scan/reconcile, lock, dedup)
```

- **echoforge-core** — identifiers, UTC timestamps, workspace path identity, enrollment safety rules, consent scope, typed config, errors. No I/O beyond path canonicalisation.
- **echoforge-storage** — SQLite with SQLx, embedded migrations (`0001_initial.sql`, `0002_observation.sql`), WAL + `synchronous=FULL`, foreign keys, explicit transactions, repositories for workspaces, observation state/events/checkpoints/gaps/sessions and exclusion rules, read-only open and `VACUUM INTO` snapshot support.
- **echoforge-observer** — platform-neutral collector trait with a `notify` watcher and deterministic memory collector, bounded non-blocking queue with drop counts, ignore rules with attribution and bounded `.echoforgeignore` reader, event normalization/dedup, bounded workspace scanning with symlink/escape protection and consent-gated metadata/hash capture, reconciliation diffing, lock and stop control files, process liveness check.
- **echoforge-app** — orchestration: init, enrollment, lifecycle, exclusions/dry-run, observer session loop and lifecycle, config view, health, doctor, and backup create/verify. Returns typed data; no printing.
- **echoforge-cli** — Clap command tree, human rendering, versioned JSON envelope (`schema_version: 1`), stable exit codes.

Detailed design: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/DATA_MODEL.md](docs/DATA_MODEL.md), [docs/adr/](docs/adr/) (see ADR-0006 for the observer and reconciliation design).

## Repository map

```text
crates/
  echoforge-core/        domain types, invariants, typed errors
  echoforge-observer/    collector, ignore rules, scan and reconcile, lock
  echoforge-storage/     SQLite via SQLx, migrations, repositories
  echoforge-app/         orchestration for every command
  echoforge-cli/         clap tree, rendering, versioned JSON, exit codes
docs/
  adr/                   ADR-0001 to ADR-0006
  assets/                architecture and consent-flow diagrams, hero image
examples/
  synthetic-workspace/   labelled demo data for the Quick start walkthrough
```

## Development checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
```

CI (`.github/workflows/ci.yml`) runs these on Ubuntu, Windows and macOS. Locally, M0–M2 and backup create/verify were verified on Windows only; see [docs/PLATFORM_SUPPORT.md](docs/PLATFORM_SUPPORT.md).

## Documentation

- [Architecture](docs/ARCHITECTURE.md) · [Data model](docs/DATA_MODEL.md) · [CLI reference](docs/CLI_REFERENCE.md)
- [Privacy](docs/PRIVACY.md) · [Threat model](docs/THREAT_MODEL.md) · [Recovery guide](docs/RECOVERY.md)
- [Platform support](docs/PLATFORM_SUPPORT.md) · [Roadmap](docs/ROADMAP.md)
- [ADRs](docs/adr/) · [Contributing](CONTRIBUTING.md) · [Security policy](SECURITY.md)
- [Build status](BUILD_STATUS.md)

## License

MIT. See [LICENSE](LICENSE).
