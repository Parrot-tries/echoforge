# ADR-0001: Rust workspace, SQLite with SQLx, and explicit durability

- Status: Accepted (M0)
- Date: 2026-12-18

## Context

ECHOFORGE must be a Rust-only local-first application with a modular architecture, typed errors, bounded resources, transactional persistence and honest cross-platform behavior. The first milestone needs a buildable workspace and a persistence layer for enrollment records that later milestones (events, snapshots, graph) can extend without rewriting the foundation.

## Decision

1. **Cargo workspace** with focused crates. M0–M1 create `echoforge-core`, `echoforge-storage`, `echoforge-app` and `echoforge-cli`. Crates for later milestones (`echoforge-observer`, `echoforge-snapshot`, `echoforge-drift`, `echoforge-graph`, `echoforge-query`, `echoforge-tui`) are added when their vertical slice is implemented; no empty placeholder crates or fake handlers are shipped.
2. **Dependency direction is one way:** cli → app → storage/core; core depends on no internal crate and performs no database/terminal work. Domain rules stay reusable for a future TUI or GUI.
3. **Tokio** is the async runtime, used by SQLx and the CLI entry point. App functions are async and runtime-agnostic above that.
4. **SQLx 0.8 + SQLite** (bundled) with runtime-checked queries (no compile-time `DATABASE_URL` requirement). Schema migrations are embedded with `sqlx::migrate!` from `echoforge-storage/migrations/`, are forward-only and checksummed in `_sqlx_migrations`.
5. **Durability pragmas per connection:** `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`, `busy_timeout=5s`. `init` verifies foreign keys, WAL and `quick_check` after migrating. **Only `init` applies migrations**; other commands refuse to run when the applied migration count differs from the binary or the data model version is unsupported.
6. **Typed errors with `thiserror`** in each layer; source errors are preserved. No `unwrap`/`expect` on runtime or user-controlled paths.
7. **Versioned JSON output** (`schema_version: 1`) and stable exit codes so automation does not parse human text.
8. **Minimal dependencies:** no HTTP client or network crate; logging via `tracing` to stderr only.

## Alternatives considered

- **Single crate with modules:** simpler at first, but weakens the privacy/architecture boundary and makes later TUI reuse and bounded-crate testing harder. Rejected.
- **SQLite with `sqlx::query!` compile-time checks:** requires a live `DATABASE_URL`/offline cache at build time; runtime queries with unit/integration tests keep builds reproducible. Rejected.
- **`rusqlite` synchronous access:** simpler, but the roadmap includes an async observer and worker-style tasks; SQLx + Tokio fits later concurrency and is a mature, reviewed stack. Rejected.
- **`synchronous=NORMAL` for speed:** can lose the most recent commit after power loss. For a history/integrity tool we prefer durable commits; benchmarks may revisit this only with measurements and documentation. Rejected for now.
- **Auto-migrate in every command:** convenient but risks silent schema changes and destructive migrations. Migrations stay explicit in `init`. Rejected.
- **Embedded database alternatives (sled, redb):** less mature SQL tooling and indexed query patterns for timeline/diff queries planned in M3/M5. SQLite + SQLx is the safer, well-understood choice.

## Consequences

- Writes are slower than `synchronous=NORMAL` on some filesystems; acceptable for enrollment and planned metadata batches.
- Normal commands fail with `schema_out_of_date` after an upgrade until `init` is run; this is deliberate and surfaces in `health`/`doctor`.
- `cargo` builds pull SQLx + bundled SQLite and need a C compiler; MinGW gcc works locally, GitHub runners provide one.
- The workspace has no `rust-toolchain.toml` pin because a bare `stable` channel selects the host default (MSVC on Windows) and can fail without MSVC tools; CI installs the toolchain with `dtolnay/rust-toolchain@stable` per runner, and local developers use their default toolchain.
- Later crates can be added without changing the direction of dependencies.
