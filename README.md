# ECHOFORGE

**The Digital Environment Time Machine.**

_Observe. Understand. Travel._

ECHOFORGE is a local-first Rust application that records explicitly authorized workspace metadata and filesystem events, then makes that history searchable, comparable and explainable. It is a workspace history and environment-change explanation engine. It is **not** a system monitor, backup utility, task manager, antivirus or cloud analytics platform.

> **Status: pre-release (M0 and M1 complete; backup create/verify implemented early from M9).** The working build has `init`, explicit workspace enrollment controls (add, list, show, pause, resume, forget), `config show`, `health`, `doctor`, `backup create` and `backup verify`. Observation, timeline, snapshots, drift, graph, search and the TUI are clearly marked unavailable in the CLI and do nothing. See [BUILD_STATUS.md](BUILD_STATUS.md) and [docs/ROADMAP.md](docs/ROADMAP.md). No production release is claimed.

## Try it

```bash
cd echoforge
cargo build --release
target/release/echoforge init
target/release/echoforge workspace add ./examples/synthetic-workspace --name "Synthetic Demo" --consent
target/release/echoforge workspace list
target/release/echoforge health
target/release/echoforge doctor
target/release/echoforge backup create --output ./synthetic-backup.db
target/release/echoforge backup verify ./synthetic-backup.db
```

On Windows the binary is `target\release\echoforge.exe`. Use `--json` on any command for machine-readable output, or `--data-dir <DIR>` / `ECHOFORGE_HOME` to choose the data directory (default: `~/.echoforge`).

`examples/synthetic-workspace` is clearly labelled synthetic demo data. Never use your personal workspace as a test fixture.

## Privacy first

- **Explicit opt-in for every root.** `workspace add` refuses to run without `--consent`.
- **Safe defaults.** Enrollment records the workspace path, display name, consent timestamp and observation scope. No file contents are read. Content hashing is a separate opt-in (`--content-hash`) and off by default.
- **No surveillance.** No keylogging, screenshots, clipboard capture, browser history, credential or token collection, private-key collection, or wholesale environment-variable capture.
- **Local only.** No telemetry and no network code. Any future network capability must be opt-in and disabled by default.
- **Full control.** Pause, resume, forget. `workspace forget --confirm` deletes only ECHOFORGE's records; it never touches files inside the workspace.
- **Dangerous roots refused.** Filesystem roots, the home directory and its parents, network shares, and (on Windows) removable or non-fixed drives are rejected.
- **Honest about gaps.** ECHOFORGE cannot reconstruct states it never observed, and it says so.

Read [docs/PRIVACY.md](docs/PRIVACY.md) and [docs/THREAT_MODEL.md](docs/THREAT_MODEL.md) before enrolling anything.

## What works in this build

| Command | Status | Notes |
| --- | --- | --- |
| `echoforge init` | Available | Creates or verifies the data directory, typed `config.toml`, SQLite database and schema. Idempotent. |
| `echoforge config show` | Available | Effective values and the source of every setting (`flag`, `env`, `config_file`, `default`). |
| `echoforge workspace add <path> --name <name> --consent [--content-hash]` | Available | Validated, explicit enrollment. Refuses unsafe roots; rejects duplicate path or name. |
| `echoforge workspace list` / `show` | Available | Workspaces can be referenced by full ID, unique ID prefix or name. |
| `echoforge workspace pause` / `resume` | Available | Guarded lifecycle transitions; history is kept. |
| `echoforge workspace forget <id> --confirm` | Available | Removes ECHOFORGE records only; workspace files are never touched. |
| `echoforge health` | Available | Fast read-only checks; separates warnings from failures; states that no observer is running. |
| `echoforge doctor` | Available | Detailed diagnostics with remediation hints; still works when the config or database is broken. |
| `echoforge backup create [--output <path>]` | Available | Consistent SQLite snapshot (`VACUUM INTO`) plus a JSON manifest; verified before publishing; atomic writes; never overwrites. |
| `echoforge backup verify <path>` | Available | Read-only check of the manifest, SHA-256, file size, integrity check, foreign keys, schema version and row counts. Detects tampering or missing files. |
| `observe`, `timeline`, `snapshot`, `drift`, `graph`, `search`, `tui` | **Unavailable** | Listed in `--help` with `[unavailable: planned for ...]`. Exit code 6, clear message, no side effects. |

Full flags, examples, JSON schema and exit codes: [docs/CLI_REFERENCE.md](docs/CLI_REFERENCE.md).

## Architecture at a glance

```
echoforge (CLI, clap)  ──►  echoforge-app  ──►  echoforge-storage (SQLx + SQLite)
                                  │
                                  └──────────►  echoforge-core (domain, invariants, typed errors)
```

- **echoforge-core** — identifiers, UTC timestamps, workspace path identity, enrollment safety rules, consent scope, typed config, errors. No I/O beyond path canonicalisation.
- **echoforge-storage** — SQLite with SQLx, embedded migrations, WAL + `synchronous=FULL`, foreign keys, explicit transactions, repository for workspaces, read-only open and `VACUUM INTO` snapshot support for backups.
- **echoforge-app** — orchestration: init, enrollment, lifecycle, config view, health, doctor, and backup create/verify (manifest, streaming SHA-256, atomic publish). Returns typed data; no printing.
- **echoforge-cli** — Clap command tree, human rendering, versioned JSON envelope (`schema_version: 1`), stable exit codes.

Detailed design: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/DATA_MODEL.md](docs/DATA_MODEL.md), [docs/adr/](docs/adr/).

## Development checks

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace
```

CI (`.github/workflows/ci.yml`) runs these on Ubuntu, Windows and macOS. Locally, M0–M1 and backup create/verify were verified on Windows only; see [docs/PLATFORM_SUPPORT.md](docs/PLATFORM_SUPPORT.md).

## Documentation

- [Architecture](docs/ARCHITECTURE.md) · [Data model](docs/DATA_MODEL.md) · [CLI reference](docs/CLI_REFERENCE.md)
- [Privacy](docs/PRIVACY.md) · [Threat model](docs/THREAT_MODEL.md) · [Recovery guide](docs/RECOVERY.md)
- [Platform support](docs/PLATFORM_SUPPORT.md) · [Roadmap](docs/ROADMAP.md)
- [ADRs](docs/adr/) · [Contributing](CONTRIBUTING.md) · [Security policy](SECURITY.md)
- [Build status](BUILD_STATUS.md) · [License](LICENSE) (MIT)
