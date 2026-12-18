## Summary

<!-- What changed and why. Link the work package or issue if one exists. -->

## Tests run

<!-- Paste the commands and results. -->
- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] `cargo test --workspace`
- [ ] `cargo build --workspace`

## Docs updated

- [ ] `docs/CLI_REFERENCE.md` (if commands/flags/JSON/exit codes changed)
- [ ] `docs/DATA_MODEL.md` (if schema changed, with a new forward migration)
- [ ] `docs/PRIVACY.md` / `docs/THREAT_MODEL.md` (if data collection or boundaries changed)
- [ ] `BUILD_STATUS.md` (work package status and evidence)
- [ ] ADR added/updated for significant decisions

## Privacy and safety checklist

- [ ] No new collection category without a separate explicit opt-in, off by default.
- [ ] Tests use synthetic fixtures only; no real workspace, personal path, token or database committed.
- [ ] No workspace content is executed; no network/telemetry added by default.
- [ ] `workspace forget` still never touches workspace files.
- [ ] No unavailable command was replaced with a fake handler; implemented commands have real behavior and tests.
- [ ] No blanket lint suppressions; errors are typed and source errors preserved.

## Notes for reviewers

<!-- Known limitations, follow-ups, or screenshots of terminal output (redacted). -->
