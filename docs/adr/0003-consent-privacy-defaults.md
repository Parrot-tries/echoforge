# ADR-0003: Explicit consent, minimal scope and privacy defaults

- Status: Accepted (M1)
- Date: 2026-12-18

## Context

ECHOFORGE observes development workspaces. The product rules forbid keylogging, screenshots, clipboard capture, browser history, credential/token/private-key collection, wholesale environment capture, telemetry and network dependence by default. Enrollment must be an informed, explicit opt-in per root and per observation category, and destructive controls must state their consequences.

## Decision

1. **`workspace add` requires `--consent`.** Without it the command exits with code 5 and error `consent_required`, explains what consent enables and what remains off, and creates no records. There is no silent or config-driven auto-enrollment.
2. **Observation categories are explicit fields on the workspace record:** `filesystem_events`, `metadata`, `content_hash`. Consent enables events and metadata. Content hashing is a separate `--content-hash` flag because SHA-256 fingerprints of small files can identify content; it defaults to off and is stored as consent for M2+ where hashing runs. ECHOFORGE never stores file contents.
3. **No surveillance surface:** the codebase contains no keyboard hook, screen capture, clipboard read, browser-history reader, credential store access, or environment dump. The only environment reads in M1 are `ECHOFORGE_HOME` (data directory), `ECHOFORGE_LOG` (log filter) and the home-directory variable (default path and safety check); none are persisted.
4. **No network:** no HTTP client or server dependency is present. Future network features must be opt-in and disabled by default (documented in PRIVACY.md and THREAT_MODEL.md).
5. **Never execute workspace content:** no shell invocation, no script or manifest execution anywhere. Future dependency inventory (M6) must parse manifests as data only.
6. **Forget never touches workspace files.** `workspace forget --confirm` runs one transaction that deletes only ECHOFORGE rows (cascading exclusions). The CLI states this and tests assert a marker file inside the synthetic workspace is unchanged.
7. **Visible controls with understandable consequences:** pause/resume/forget/list/show/config show/health/doctor. Each prints what it did and what it did not do. Health/doctor explicitly report that no observer is running.
8. **Minimal logs:** stderr tracing at `warn` by default; no path, value or content logging at normal levels; JSON on stdout is separate from logs on stderr.
9. **Synthetic fixtures only:** tests and the bundled demo workspace are synthetic and labelled; no personal workspace is used as test data.

## Alternatives considered

- **Auto-enroll a default project directory:** convenient but violates explicit opt-in. Rejected.
- **Single `--consent` covering content hashing too:** blurs the line between metadata and content-derived fingerprints. Rejected; hashing stays a separate flag.
- **Telemetry or crash uploads:** forbidden by default and unnecessary; no network crate added. Rejected.
- **Deleting the workspace directory on forget:** explicitly forbidden. Rejected.

## Consequences

- Users must pass an extra flag to enroll; scripts do the same. This is deliberate friction.
- A future feature that collects a new category of data must add a new explicit consent field/flag, update PRIVACY.md and THREAT_MODEL.md, and add tests that it is off by default.
- The `content_hash` consent flag currently records intent without hashing; M2+ must honour the flag and must not hash when it is off. This is tracked in BUILD_STATUS.md and ROADMAP.md so the gap is not hidden.
