# Roadmap

This roadmap separates the MVP, a stable release and later ideas. Current status is tracked in [../BUILD_STATUS.md](../BUILD_STATUS.md). ECHOFORGE is pre-release and no command or crate is labelled production-ready until its milestone is complete with tests and documentation.

## MVP (M0–M9)

| Milestone | Deliverable | Status |
| --- | --- | --- |
| M0 | Repository inspection, ADRs, Rust workspace, CI | Complete locally (fmt/clippy/tests/release build pass on Windows; CI workflow ready, see BUILD_STATUS.md) |
| M1 | Core domain, SQLite storage, typed config, `init`, workspace enrollment and controls | Complete locally (all tests pass; CLI demo verified on synthetic workspace) |
| M2 | Filesystem observer with `notify` behind a collector interface, bounded queue, ignore rules with dry-run and rule attribution, reconciliation | Complete locally (all tests pass; live observer, pause stop, stale lock and restart-gap flows verified on Windows; see BUILD_STATUS.md) |
| M3 | Timeline storage, ordering, pagination, filters and JSON (event normalization and dedup delivered in M2) | Planned |
| M4 | Immutable snapshot records, best-effort capture with explicit completeness and errors | Planned |
| M5 | Snapshot comparison distinguishing added/removed/metadata-changed/content-changed and unknown/unobserved | Planned |
| M6 | Allowlisted environment fingerprints (tool versions, declared dependencies, nominated config metadata, redaction) | Planned |
| M7 | Explainable drift detection against baselines with confidence and accepted-baseline history | Planned |
| M8 | Typed memory graph projection and bounded traversal/visualization data | Planned |
| M9 | Local search and query grammar, retention with preview, export/import, backup create/verify/restore verification, storage observability | **Partial** — `backup create` / `backup verify` (consistent SQLite snapshot, manifest, atomic publish, read-only integrity verification) are implemented and tested; search, query grammar, retention, export/import, restore automation and storage observability are not started |

## Stable release (M10–M11)

- M10: Ratatui terminal dashboard (overview, timeline, drift, workspace selector; responsive, accessible, keyboard operable).
- M11: Cross-platform hardening on Windows/Linux/macOS, fault injection, property/fuzz tests, published benchmarks with hardware and method, completed documentation and synthetic demo recording.

## Public release (M12)

- Packaging, release checksums, CI release workflow, dependency/license/security review, public release review.
- No release binaries or release date are promised yet.

## Later / experimental (not blocking the first release)

- More memory-graph layout options; richer impact associations (still evidence-based, not causal claims).
- Notification modes in CLI/TUI (quiet, summary, immediate; local only).
- Optional local API bound to localhost with explicit opt-in and authentication.
- Baseline re-activation and per-workspace configuration overrides.

## Principles that constrain the roadmap

- Never claim to reconstruct unobserved state; report gaps, partial scans, inaccessible paths and uncertainty honestly.
- No keylogging, screenshots, clipboard capture, browser history, credentials/tokens/private keys, wholesale environment-variable capture, or telemetry/network dependency by default.
- Never execute scripts or commands found inside enrolled workspace files.
- Forgetting indexed history must never delete or modify original workspace files.
- Do not build a web frontend or add a second language unless the owner explicitly changes scope.
- Every command is implemented and tested or clearly marked unavailable; no decorative fake handlers.
