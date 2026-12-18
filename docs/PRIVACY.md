# Privacy policy (product design)

ECHOFORGE is local-first. It is built to observe as little as possible, only in directories the user explicitly enrolls, and to tell the user exactly what it stores.

## What ECHOFORGE stores today (M2)

Stored in the local data directory (`~/.echoforge` by default):

| Data | Purpose |
| --- | --- |
| Workspace display name | Human-readable label chosen by the user |
| Display path and resolved canonical path | Show which directory was enrolled and detect duplicates |
| Normalised path identity key | Uniqueness comparison inside the database |
| Workspace status (`active` / `paused`) and pause time | Enrollment lifecycle |
| Consent timestamp | Evidence that explicit `--consent` was given |
| Observation scope booleans | Records whether filesystem events, metadata and content hashing were opted into |
| Workspace exclusion rules (`workspace_excludes`) | Patterns you add with `workspace exclude add` |
| Observation events (`events`) | Normalized changes (`created`, `modified`, `deleted`, `renamed`) with workspace-relative paths, UTC timestamps, entry type, and metadata only when consented (size, modification time) plus SHA-256 only when content hashing was opted in |
| Indexed filesystem state (`observed_files`) | Last observed entry type, path, and consented metadata/hash per workspace path; used for reconciliation |
| Observation checkpoints (`observation_checkpoints`) | Last reconciliation times, completeness, reason, counts and event order |
| Observation gaps (`observation_gaps`) | Explicit records of queue overflow, observer restart and incomplete scans, with dropped counts and recovery counts |
| Observer sessions (`observer_sessions`) | Session ID, workspace ID, process ID, status, start/heartbeat/stop times, stop reason and counters (events, duplicates, excluded events, dropped hints, reconciliations) |
| Observer control files in the data directory | `.echoforge-observer.lock` (session ID, workspace ID, PID, start time) and `.echoforge-observer.stop` (session ID, request time) |
| Data model version and migration checksums | Safe forward migrations |
| Configuration (`config.toml`) | Typed settings (log level, queue bound, reconciliation interval, built-in excludes switch) |
| Backups, only when you run `backup create` | Full copy of the SQLite database (same workspace names, paths, status, consent records and observation history) plus a JSON manifest with only metadata: manifest schema version, creation time, tool version, data model version, file size, SHA-256, SQLite check results, migration count and per-table row counts (no paths or names) |

`workspace add` reads directory metadata and canonicalises the path. It does **not** list or read file contents. `workspace exclude add --dry-run` lists directory entries and entry types read-only, with metadata and content hashing off, and saves nothing. `observe start` reads directory listings and entry metadata only for an active workspace whose stored scope includes filesystem events. Size and modification time are stored only when the stored metadata scope is true. Content hashing runs only when the stored `content_hash` scope is true; it streams SHA-256 fingerprints and never stores file contents. ECHOFORGE reads `.echoforgeignore` from the workspace root (bounded to 64 KiB and 512 rules) and never writes it. If the data directory is inside a subdirectory of the workspace, that directory is excluded from observation; if it equals the workspace root, observation is refused.

## What ECHOFORGE never collects

- No keylogging or keystroke capture.
- No screenshots or screen recording.
- No clipboard capture.
- No browser history.
- No credentials, passwords, tokens, cookies, private keys or certificates.
- No wholesale environment-variable capture. Environment variables are never persisted; the only environment inputs are `ECHOFORGE_HOME` and the home-directory variable used to resolve default paths, and those are not stored in the database.
- No telemetry, analytics, crash reporting or remote logging. The build contains no network client.
- No file contents are stored. Content hashing, when opted in, stores SHA-256 fingerprints only.

## Where data lives

- Data directory: `--data-dir <DIR>`, else `ECHOFORGE_HOME`, else `~/.echoforge` (`%USERPROFILE%\.echoforge` on Windows).
- Inside it: `config.toml`, `echoforge.db` and SQLite companions (`-wal`, `-shm`), `backups/` when you run `backup create` with the default destination, and observer control files (`.echoforge-observer.lock`, `.echoforge-observer.stop`) while observation runs or after an unclean exit.
- `backup create --output <PATH>` writes the backup database and its `.manifest.json` where you choose. `backup verify` opens the backup read-only and writes nothing.
- ECHOFORGE writes nowhere else. It never writes into an enrolled workspace. Tests use temporary directories.

## User controls and consequences

| Control | Effect |
| --- | --- |
| `workspace add ... --consent` | Required explicit opt-in for the root before any record is created. Without it the command fails. |
| `--content-hash` | Additional, separate opt-in for SHA-256 content fingerprints during observation. Off by default. |
| `workspace pause <id>` | Marks the workspace paused; a running observer stops within about half a second with reason `workspace_paused`. Existing records stay. |
| `workspace resume <id>` | Re-enables a paused workspace. |
| `workspace exclude add ... --dry-run` | Read-only preview of excluded items and their deciding rule; persists nothing. |
| `workspace exclude add/remove` | Add or remove stored workspace exclusion rules. |
| `observe start <workspace>` / `observe stop` | Start observation in the foreground, or stop it cooperatively (or clear a stale lock). `observe status` is read-only. |
| `workspace forget <id> --confirm` | Deletes ECHOFORGE records for that workspace in one transaction, including its observation history (cascades). A running observer stops within about half a second. Files inside the workspace are never modified or deleted. |
| Manual data-directory deletion | Removes all local ECHOFORGE state; workspace files are unaffected. |
| `echoforge doctor` / `health` | Read-only checks (doctor creates and removes a tiny probe file in the data directory). |
| `backup create` / `backup verify` | Optional local SQLite backup and read-only integrity verification. Backups are not automatic and not encrypted; keep them wherever you protect other local data. |
| Delete backups | Remove `backups/` in the data directory and any `--output` files you made. Deleting the live data directory does not remove backups stored elsewhere. |

A path or name can itself be sensitive (for example, a project name). Choose display names and roots with that in mind. ECHOFORGE shows them back to you in `workspace list`, `workspace show`, and JSON output because that is the purpose of an enrollment list.

## Logging

- Logging goes to stderr and is off at `warn` level by default; set `ECHOFORGE_LOG` to change the filter.
- ECHOFORGE does not log file contents, configuration values, environment values or workspace paths at normal levels.
- Error messages include paths the user supplied so they can fix the problem. Do not paste raw diagnostics into public issue reports before removing private paths.

## Network

There is no network capability in this build. Any future network feature (for example, an opt-in local API or CI integration) must be disabled by default, bound to localhost unless explicitly exposed, and documented before release.

## Retention and deletion

No retention pruning exists yet (planned M9, WP-039); records stay until forgotten or the data directory is deleted. `workspace forget` deletes enrollment records and cascades to exclusions, observer sessions, events, indexed state, checkpoints and gaps. SQLite WAL and freelist pages may retain deleted bytes until checkpointed/vacuumed; treat the database file as sensitive until securely removed from the storage medium. Backups are point-in-time copies: forgetting a workspace in the live store does not remove it from backups you made earlier. Delete those backup files if the data must be gone.

## Children and sensitive locations

Do not enroll home directories, system directories or directories containing secrets you do not want their paths recorded. ECHOFORGE refuses home directories, their parents, filesystem roots, network shares and (on Windows) non-fixed drives, but it cannot know what a project directory contains.
