# ADR-0004: CLI output contract, exit codes and honest unavailable commands

- Status: Accepted (M1)
- Date: 2026-12-18

## Context

ECHOFORGE needs predictable commands for humans and automation, and the build order spans many milestones. Some commands from the required command direction are not implemented yet. They must be clearly marked unavailable rather than silently missing or faked.

## Decision

1. **Predictable tree with Clap derive.** Global flags `--data-dir <DIR>` and `--json` may appear before or after the subcommand. Every unimplemented command from the command direction exists in the tree, its help text is prefixed/marked `[unavailable: planned for Mx]`, and nested subcommands document arguments they will accept.
2. **Unavailable commands are real errors, not placeholders.** They return `AppError::Unavailable { command, milestone }`: exit code 6, message `` `<command>` is not available in this build (planned for Mx) ``, error code `unavailable`, hint that nothing was changed. Dispatch returns before opening or creating any data directory. An end-to-end test runs every unavailable command and asserts exit 6 and that no data directory was created.
3. **Human output on stdout; errors and hints on stderr.** Human workspace output always shows local timestamps with UTC offset and UTC instant for stored records.
4. **Versioned JSON envelope** printed to stdout for `--json`, one pretty-printed object:
   - success: `{ "schema_version": 1, "ok": true, "command": "<name>", "data": ... }`
   - error: `{ "schema_version": 1, "ok": false, "error": { "code", "message", "hint" } }`
   - `schema_version` is bumped only for breaking changes; new optional fields may be added within version 1. Debug formatting is never a public interface.
5. **Stable exit codes:** 0 success; 1 failure (input/config/storage/I/O/verification); 2 usage; 3 reference not found/ambiguous; 4 conflict/invalid state; 5 consent or confirmation required; 6 unavailable.
6. **Read diagnostics are honest:** health and doctor include checks for observer/queue/reconciliation only when they exist. In M1 the observer check is explicitly `skipped` with detail that observation is planned for M2 and `observer.status = "not_available"`; they never imply something is watching.

## Alternatives considered

- **Omit unimplemented commands from Clap until ready:** simpler, but users cannot discover the planned surface and the required command direction would appear missing. Rejected; explicit unavailable stubs are more honest and testable.
- **Exit 0 for unavailable with a message:** would let scripts believe an operation succeeded. Rejected.
- **One exit code for all errors:** less useful for automation and confirmation flows. Rejected.
- **Flattened JSON data without envelope:** harder to detect schema version and command; envelope kept. Rejected.
- **Print JSON errors only to stderr:** scripts capturing stdout would lose the structured error. Errors in JSON mode go to stdout; logs stay on stderr. Rejected alternative.

## Consequences

- Every new command must choose a command name string, exit code mapping, JSON data shape, and tests; these are documented in docs/CLI_REFERENCE.md.
- Unavailable stubs add a little code each, but they cannot rot silently: tests fail if one is removed or faked.
- Error code strings become a compatibility surface; changing one requires a schema-version decision.
