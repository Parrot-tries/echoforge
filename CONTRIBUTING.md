# Contributing to ECHOFORGE

ECHOFORGE is pre-release. Contributions should keep it local-first, privacy-preserving, honest about evidence, and tested.

## Development setup

Requirements: a recent stable Rust toolchain (tested with 1.100.1) with `rustfmt` and `clippy`, and a C compiler for bundled SQLite (MinGW gcc on Windows GNU toolchain; build-essential on Linux; Xcode command line tools on macOS).

```bash
cargo install --path crates/echoforge-cli   # or: cargo build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --workspace --release
```

There is no `rust-toolchain.toml`; use the default toolchain for your platform. CI installs stable with rustfmt and clippy on Ubuntu, Windows and macOS.

## Ground rules

1. **Never fake a handler.** A command is either implemented with real behavior and tests, or it returns the explicit `Unavailable` error (exit 6) and its help says `[unavailable: planned for Mx]`. Decorative buttons, fake terminal output and invented metrics are not accepted.
2. **Never claim more than was observed.** Historical output must be grounded in stored evidence; gaps and unobserved states are distinct from unchanged states. Unsupported claims about reconstruction are bugs.
3. **Privacy by default.** No keylogging, screenshots, clipboard capture, browser history, credential/token/private-key collection, wholesale environment capture, network calls or telemetry. New observation categories need a separate explicit opt-in, documentation updates and tests that they are off by default.
4. **Never execute workspace content** (scripts, hooks, manifests, package manager commands). Parse data only.
5. **Forget never touches workspace files.** Any change to `workspace forget` must keep the marker-file test passing.
6. **Typed errors, no panics.** Avoid `unwrap`/`expect` on runtime or user-controlled paths. Preserve source errors; messages must not include secrets or file contents.
7. **Synthetic fixtures only.** Never use a real personal workspace, home directory contents, tokens or personal paths as test data or in issues/PRs.
8. **Migrations are forward-only.** Never edit an applied migration; add a new numbered migration and a forward migration test. Destructive migrations need a backup and explicit confirmation before merging.
9. **Docs track behavior.** Update `docs/CLI_REFERENCE.md`, `docs/DATA_MODEL.md`, `docs/PRIVACY.md`, `docs/THREAT_MODEL.md` and `BUILD_STATUS.md` when behavior changes. Add an ADR for significant decisions.
10. **Quality gates:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --workspace`. Do not suppress warnings with blanket `allow`; explain any unavoidable, narrow exception.

## Tests expected for changes

- Domain rules: unit tests plus property tests where a pure transformation is involved.
- Storage: integration tests against a temporary SQLite file covering constraints, transactions and error mapping.
- CLI: end-to-end tests running `env!("CARGO_BIN_EXE_echoforge")` against temporary `ECHOFORGE_HOME` directories. Cover success, failure paths, exit codes and JSON error codes.
- Fault behavior: permission errors, malformed config, missing/corrupt data.

## Commits and pull requests

- Small, focused commits; imperative subject ("add workspace pause guard"); explain the why in the body.
- PR template asks for summary, tests run, docs updated, privacy review and confirmation that no unavailable command was replaced by a fake handler.
- Do not commit a database, logs from a real run, or private paths.
- Versioning follows semantic versioning for public releases; the project is 0.x pre-release and nothing is labelled production-ready yet.

## Security

Do not open public issues for vulnerabilities. Follow [SECURITY.md](SECURITY.md). Remove private paths, tokens and personal data from any shared diagnostic output.

## Code of conduct

Be respectful, precise and evidence-driven. Review comments should point to behavior, tests or documented requirements.
