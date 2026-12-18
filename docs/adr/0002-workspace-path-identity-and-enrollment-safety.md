# ADR-0002: Workspace path identity and enrollment safety

- Status: Accepted (M1)
- Date: 2026-12-18

## Context

Workspace enrollment must be explicit, refuse dangerous roots, and represent paths in a way that is stable across case, Unicode and symlink differences. Errors here could enroll an entire filesystem, follow a junction outside the intended root, or create duplicate records for the same directory.

## Decision

1. **Three stored views of a path:**
   - `display_path`: `std::path::absolute(input)` with Windows verbatim prefix removed — the user's absolute spelling, symlinks not resolved.
   - `canonical_path`: `std::fs::canonicalize(input)` with Windows verbatim prefix removed — symlinks/junctions resolved.
   - `path_key`: normalised identity key — verbatim prefixes stripped, separators unified to `/`, repeated separators collapsed while keeping rooted/UNC markers, Unicode NFC, lower-cased on Windows. Unique in the database.
2. **UTF-8 only for storage.** Non-UTF-8 paths are rejected with `non_utf8_path` rather than lossy-converted.
3. **Safety checks at enrollment:**
   - Must exist and be a directory.
   - Refuse filesystem roots (`parent().is_none()`).
   - Refuse the home directory and any ancestor of home (compared via normalised identity keys). Subdirectories of home are allowed, because project folders normally live there.
   - Refuse UNC paths (`\\server\share` / `\\?\UNC\...`).
   - On Windows, call `GetDriveTypeW` on the drive root and accept only `DRIVE_FIXED` (3); removable, remote, optical and unknown types are refused.
   - On Unix, the root and home checks apply; mount classification is not implemented yet and is documented as a limitation.
4. **Home directory source:** `USERPROFILE` on Windows, `HOME` elsewhere. It is used only for checks/defaults and is never stored.
5. **Identity key function is pure and idempotent**, covered by property tests; Windows drive classification sits behind a `#[cfg(windows)]` function and a no-op Unix counterpart (narrow platform module, WP-054).
6. **Enrollment does not scan.** Only path metadata and canonicalisation happen. The workspace is never listed or modified.

## Alternatives considered

- **Store only the canonical path:** loses the user's original spelling (symlinked project paths, case) and makes error messages confusing. Rejected.
- **Store only the display path and compare strings:** fails on Windows case differences, Unicode normalisation differences and `\\?\` prefixes. Rejected.
- **Refuse all descendants of home:** would block the common case of `~/code/project`; refused only equal/ancestor paths. Rejected.
- **Lossy UTF-8 conversion:** would silently merge distinct Unix paths. Rejected.
- **Best-effort drive detection with fallback to allow:** fail-open would violate the safety constraint. We fail closed on unknown Windows drive types. Rejected.
- **Interactive confirmation instead of `--consent`:** not scriptable or testable; explicit flag with clear message is auditable and deterministic. Rejected.

## Consequences

- A symlinked root displays both the user's path and the resolved path when they differ.
- Changing the directory behind a symlink after enrollment does not change the stored canonical identity; M2 observation must re-check canonical containment against the enrolled root and handle replaced directories (residual TOCTOU risk).
- Unix network/removable mount detection remains a documented gap; the roadmap requires platform hardening before a stable release.
- Junctions on Windows are resolved by `canonicalize`, but tests for junction creation are not included because they require privileges.
