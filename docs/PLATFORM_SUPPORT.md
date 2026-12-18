# Platform support matrix

This build is pre-release (M0–M2). Support claims reflect what was actually verified.

| Platform | Status in M0–M2 | Notes |
| --- | --- | --- |
| Windows 10/11 (x86_64, GNU toolchain) | **Tested locally** | All checks (fmt, clippy, tests, build) were run on Windows with `stable-x86_64-pc-windows-gnu` and MinGW gcc. Drive classification uses `GetDriveTypeW`; UNC paths are refused. Observer uses the `notify` ReadDirectoryChangesW backend and `OpenProcess`/`GetExitCodeProcess` for lock-owner liveness. |
| Windows (x86_64, MSVC toolchain) | Not verified | Code is portable Rust; needs a machine with MSVC build tools. CI includes `windows-latest`. |
| Linux (x86_64) | CI configured, **not verified here** | Root and home checks apply. Removable/network mount classification is not implemented on Unix yet. CI runs fmt, clippy, tests and build on `ubuntu-latest`. |
| macOS (x86_64 / arm64) | CI configured, **not verified here** | Same Unix limitations as Linux. CI runs fmt, clippy, tests and build on `macos-latest`. |
| WSL | Not verified | Treated as Linux; store data on a Linux filesystem for correct SQLite WAL behavior. |

## Platform-specific behavior

- **Data directory default:** `%USERPROFILE%\.echoforge` on Windows, `$HOME/.echoforge` on Unix-like systems (M1). Future releases may prefer OS application-data directories; the CLI flag and `ECHOFORGE_HOME` already override the default.
- **Path case sensitivity:** identity keys lower-case on Windows (case-insensitive by default) and preserve case on Unix. Unicode NFC is applied everywhere.
- **Verbatim prefixes:** Windows `\\?\` and `\\?\UNC\` prefixes are stripped for display/storage after canonicalisation; the identity key also strips them.
- **Dangerous roots:**
  - All platforms: filesystem root; home directory; any ancestor of home; non-UTF-8 paths.
  - Windows only: UNC paths; drives other than `DRIVE_FIXED` (removable, remote, optical, unknown) via `GetDriveTypeW`.
  - Unix: network mounts and removable media are not classified in M1; root and home checks still apply.
- **Symlinks and junctions:** the enrolled root is canonicalised on all platforms (Windows junctions are resolved by `canonicalize`). During observation and scanning, symlinks are recorded as `symlink` entries and never traversed; directories are canonical-checked against the canonical workspace root, and escaping directories are skipped and recorded as inaccessible. A Unix symlink test runs on Unix CI; on Windows symlink/junction creation needs extra privileges and is not part of the test suite yet.
- **Observer notifications:** `notify` is used behind the platform-neutral `EventCollector` trait. OS hints are treated as hints only; state is verified by inspection and reconciliation. Queue overflow and watcher errors are counted and recorded as gaps.
- **Observer lock liveness:** Windows uses `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` and `GetExitCodeProcess`; Unix uses `kill(pid, 0)` with `EPERM` treated as alive. A dead owner is reported as `stale_lock` and cleared only by `observe stop`.
- **Observer control files:** `.echoforge-observer.lock` (atomic `create_new`) and `.echoforge-observer.stop` (temp file + rename) live in the data directory on all platforms. The data directory must be on a local filesystem with working rename and file locking semantics.
- **Text/filenames:** paths must be valid UTF-8. Non-UTF-8 paths are rejected with `non_utf8_path` (documented limitation; planned improvement is an explicit non-UTF-8 strategy).
- **SQLite:** bundled SQLite via SQLx; WAL mode requires a local filesystem that supports shared-memory mapping. Network filesystems and some sync folders may not support WAL; use a local data directory.

## Release gate

Before claiming cross-platform support in a release, CI must pass on all three runners and observation behavior (including platform event collectors, process liveness and reconciliation) must be tested on each platform. Locally, M2 was verified on Windows only; Linux and macOS observer behavior is not yet run here. See `BUILD_STATUS.md` for current verification evidence.
