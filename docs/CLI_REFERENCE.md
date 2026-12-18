# CLI reference

Binary name: `echoforge` (Windows: `echoforge.exe`). This reference describes the M0–M1 build. Commands marked **unavailable** are listed in `--help` with `[unavailable: planned for ...]`, return exit code 6, print a clear message, and change nothing.

## Global options

| Option | Meaning |
| --- | --- |
| `--data-dir <DIR>` | Use this data directory. Overrides `ECHOFORGE_HOME` and the default. |
| `--json` | Print one machine-readable JSON object to stdout (`schema_version: 1`). Errors are JSON too. |
| `-h`, `--help` | Show help. Works on every subcommand. |
| `-V`, `--version` | Show the version. |

Environment variables:

| Variable | Meaning |
| --- | --- |
| `ECHOFORGE_HOME` | Data directory when `--data-dir` is not given (ignored when empty). |
| `ECHOFORGE_LOG` | Tracing filter for stderr logs, for example `info` or `echoforge=debug`. Default `warn`. Logs never contain file contents or config values. |

Data directory resolution order: `--data-dir` → `ECHOFORGE_HOME` → `~/.echoforge` (`%USERPROFILE%\.echoforge` on Windows). The source is shown by `config show` and `init --json` (`data_dir_source`).

Workspace references (wherever `<workspace>` is accepted): exact workspace ID (`ws_` + 32 hex), or exact display name (case-insensitive, Unicode NFC), or a unique ID prefix starting with `ws_`. An ambiguous prefix lists every match; unknown references exit with code 3.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Failure: invalid input, configuration error, storage/I/O error, failed verification or diagnostics |
| 2 | Usage error from the argument parser |
| 3 | Workspace reference not found or ambiguous |
| 4 | Conflict or invalid state: duplicate workspace, pause/resume of a workspace already in that state, concurrent change |
| 5 | Explicit consent (`--consent`) or confirmation (`--confirm`) required |
| 6 | Command not available in this build |

## JSON output contract (`schema_version: 1`)

Success:

```json
{
  "schema_version": 1,
  "ok": true,
  "command": "workspace.list",
  "data": { "workspaces": [] }
}
```

Error (stdout, exit code non-zero):

```json
{
  "schema_version": 1,
  "ok": false,
  "error": {
    "code": "consent_required",
    "message": "enrollment requires explicit consent",
    "hint": "Re-run with --consent to confirm you are authorized to observe this workspace. Consent enables filesystem events and file metadata; content hashing stays off unless you also pass --content-hash."
  }
}
```

Rules: JSON goes to stdout, one object per invocation, pretty-printed. Logs and human diagnostics go to stderr. JSON field names and error codes are stable within schema version 1; new optional fields may be added. Do not parse human output. Timestamps are UTC RFC 3339 with millisecond precision and trailing `Z`. Workspace objects have this shape:

```json
{
  "id": "ws_0123456789abcdef0123456789abcdef",
  "name": "Synthetic Demo",
  "path": {
    "display": "C:\\work\\synthetic-demo",
    "canonical": "C:\\work\\synthetic-demo"
  },
  "status": "active",
  "scope": { "filesystem_events": true, "metadata": true, "content_hash": false },
  "consent_granted_at": "2026-12-18T04:30:30.123Z",
  "created_at": "2026-12-18T04:30:30.123Z",
  "updated_at": "2026-12-18T04:30:30.123Z",
  "paused_at": null
}
```

## Commands

### `echoforge init`

Create or verify the data directory, default `config.toml`, SQLite database and schema. Idempotent and non-destructive: an existing valid config is kept and re-validated; an existing database has pending forward migrations applied and is verified (foreign keys, WAL, quick check, data model version). Nothing inside any workspace is touched.

```bash
echoforge init
echoforge --data-dir /path/to/store init --json
```

`--json` data: `data_dir`, `data_dir_source`, `config_file`, `config_created`, `database_path`, `database_created`, `data_model_version`.

If `config.toml` exists but is invalid, `init` refuses with `invalid_config_file` and leaves both the file and the database unchanged.

### `echoforge config show`

Show each effective setting, its value, and its source.

```bash
echoforge config show
```

Human output is a table with columns `SETTING`, `VALUE`, `SOURCE`. Sources: `flag:--data-dir`, `env:ECHOFORGE_HOME`, `config_file` (key explicitly present in `config.toml`), `default`.

`--json` data: `data_dir`, `data_dir_source`, `config_file`, `entries` (`[{ "key", "value", "source" }]`).

Configuration keys and defaults (unknown keys and out-of-range values are rejected):

| Key | Default | Allowed |
| --- | --- | --- |
| `config_version` | `1` | `1` only |
| `log_level` | `"warn"` | `error`, `warn`, `info`, `debug`, `trace` |
| `max_pending_events` | `4096` | 16–1,000,000 (consumed by the observer in M2) |
| `reconcile_interval_secs` | `300` | 10–86,400 (consumed in M2) |
| `builtin_excludes_enabled` | `true` | boolean (consumed in M2) |

### `echoforge workspace add <path> --name <name> --consent [--content-hash]`

Enroll a directory for observation. Requires `--consent`; without it the command exits 5 and creates nothing.

```bash
echoforge workspace add ./examples/synthetic-workspace --name "Synthetic Demo" --consent
echoforge workspace add ./project --name "Project" --consent --content-hash
```

- `--name` is trimmed and must be 1–64 non-control Unicode characters. Names are unique case-insensitively within the data directory.
- The path must be an existing directory and valid UTF-8. It is rejected if it is a filesystem root, the home directory, an ancestor of the home directory, a UNC path, or (on Windows) not on a local fixed drive. Enrollment refuses relative-to-home shortcuts only through these checks; a normal project directory inside home is allowed.
- `--content-hash` is a separate opt-in that records consent for SHA-256 content fingerprints (hashing starts with observation in M2). Off by default.
- The same directory cannot be enrolled twice (`duplicate_workspace_path`, exit 4). Duplicate names return `duplicate_workspace_name` (exit 4).

`--json` data: `{ "workspace": { ... } }`.

Human output shows ID, name, path (and resolved path when different), status, observation scope, consent timestamp, and a privacy note.

### `echoforge workspace list`

List enrolled workspaces in enrollment order with columns `ID`, `NAME`, `STATUS`, `CONTENT HASH`, `PATH`. Empty list prints next-step guidance.

`--json` data: `{ "workspaces": [ ... ] }`.

### `echoforge workspace show <workspace>`

Show one workspace: status (with pause time when paused), display and canonical path, observation scope, consent/created/updated timestamps in local time with UTC in parentheses.

`--json` data: `{ "workspace": { ... } }`.

### `echoforge workspace pause <workspace>` / `echoforge workspace resume <workspace>`

Pause an active workspace or resume a paused one. History is kept. Pausing a paused workspace or resuming an active one exits 4 with `invalid_workspace_transition`. A concurrent change returns `conflict` (exit 4).

`--json` data: `{ "workspace": { ... } }`.

### `echoforge workspace forget <workspace> --confirm`

Delete ECHOFORGE's records for a workspace in one transaction (exclusions cascade). Without `--confirm` exits 5 with `confirmation_required`. **Never modifies or deletes files inside the workspace.** Run `workspace pause` first if you want observation (M2+) to stop before forgetting.

`--json` data: `{ "forgotten": { ...workspace... }, "exclusions_removed": 0 }`.

### `echoforge health`

Fast, read-only check of an initialized store. Reports configuration, `PRAGMA quick_check`, foreign keys, journal mode, data model version, foreign-key integrity, measured database file size, workspace counts, and explicitly reports that no observer is running (`observer.status = "not_available"`, check status `skipped`). Warnings do not fail; failures exit 1.

`--json` data: `status` (`ok`/`warning`/`failure`), `data_dir`, `database_path`, `database_size_bytes`, `data_model_version`, `checks` (`[{ "name", "status", "detail", "remediation"? }]`), `summary` (`ok`, `warning`, `failure`, `skipped` counts), `workspaces` (`total`, `active`, `paused`, `exclusion_rules`), `observer` (`status`, `detail`).

### `echoforge doctor`

Detailed diagnostics that still run when the setup is broken. Checks: data directory, write probe (created and removed), configuration parse/validation, database open, full `PRAGMA integrity_check`, pragmas, data model version, migration history, failed migrations, `foreign_key_check`, workspace record counts, observer (skipped). Every failed check includes a remediation hint. Doctor never repairs or deletes data. Exit 1 if any check fails, else 0 (`warning` is possible).

`--json` data: `status`, `data_dir`, `data_dir_source`, `config_file`, `database_path`, `checks`, `summary`, `workspaces` (or `null` when the database could not be queried).

## Unavailable commands

These commands parse their documented arguments, then return exit code 6 with error code `unavailable`, a message such as ``` `timeline` is not available in this build (planned for M3) ```, a hint that nothing was changed, and no side effects (they do not even require an initialized data directory).

| Command | Planned milestone |
| --- | --- |
| `observe start <workspace>`, `observe status`, `observe stop` | M2 |
| `timeline [--workspace <workspace>] [--limit <n>]` | M3 |
| `snapshot create <workspace>`, `snapshot compare <snapshot-a> <snapshot-b>` | M4–M5 |
| `drift scan <workspace>` | M6–M7 |
| `graph explore <workspace> [--depth <n>] [--limit <n>]` | M8 |
| `search <query> [--workspace <workspace>] [--limit <n>]` | M9 |
| `backup create`, `backup verify <path>` | M9 |
| `tui` | M10 |

## Error codes

| Code | Typical cause |
| --- | --- |
| `unsafe_root`, `path_missing`, `path_not_directory`, `path_inaccessible`, `non_utf8_path` | Enrollment path refused or unusable |
| `invalid_workspace_name`, `invalid_workspace_id` | Bad input |
| `consent_required` | `workspace add` without `--consent` |
| `confirmation_required` | `workspace forget` without `--confirm` |
| `duplicate_workspace_path`, `duplicate_workspace_name` | Already enrolled |
| `invalid_workspace_transition` | Pause/resume in wrong state |
| `workspace_not_found`, `ambiguous_workspace` | Reference resolution |
| `not_initialized` | Data directory/config/database missing; run `echoforge init` |
| `invalid_config_file` | `config.toml` failed parsing/validation |
| `schema_out_of_date` | Migrations pending or unsupported data model version |
| `storage_error`, `corrupt_data`, `migration_error` | SQLite or stored-data problem |
| `verification_failed` | `init` post-migration verification failed |
| `unavailable` | Command not implemented in this build |

## Local demo (synthetic data)

```bash
cargo build --release
target/release/echoforge init
target/release/echoforge workspace add examples/synthetic-workspace --name "Synthetic Demo" --consent
target/release/echoforge workspace list
target/release/echoforge workspace show "Synthetic Demo"
target/release/echoforge workspace pause "Synthetic Demo"
target/release/echoforge workspace resume "Synthetic Demo"
target/release/echoforge health
target/release/echoforge doctor
# Removes ECHOFORGE records only; the synthetic files stay on disk:
target/release/echoforge workspace forget "Synthetic Demo" --confirm
```
