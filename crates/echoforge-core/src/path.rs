//! Workspace path identity (WP-006, WP-002).
//!
//! A workspace path keeps two views that are never mixed:
//!
//! * `display` — the absolute path the user asked to enroll (symlinks not
//!   resolved), shown back to the user in their own spelling.
//! * `canonical` — the resolved directory after symlinks and junctions are
//!   followed and Windows verbatim prefixes are removed.
//! * `identity_key` — a normalised key used only for comparisons and the
//!   database uniqueness constraint: forward slashes, collapsed separators,
//!   Unicode NFC, and case-folded on case-insensitive platforms (Windows).
//!
//! Enrollment refuses dangerous roots: a filesystem root, the user's home
//! directory, any parent of the home directory, UNC shares, and (on Windows)
//! any drive that is not a fixed local drive. Enrollment never scans anything;
//! it only stores this record after explicit consent from the user.

use crate::error::CoreError;
use serde::Serialize;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// Validated identity of an existing workspace directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspacePath {
    display: PathBuf,
    canonical: PathBuf,
    #[serde(skip_serializing)]
    identity_key: String,
}

impl WorkspacePath {
    /// Validate and enroll an existing directory.
    ///
    /// `home` is the current user's home directory. It is used only for the
    /// safety checks; it is never stored.
    pub fn from_existing(input: &Path, home: &Path) -> Result<Self, CoreError> {
        if input.as_os_str().is_empty() {
            return Err(CoreError::PathMissing {
                path: input.to_path_buf(),
            });
        }

        let metadata = match std::fs::metadata(input) {
            Ok(metadata) => metadata,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(CoreError::PathMissing {
                    path: input.to_path_buf(),
                });
            }
            Err(err) => {
                return Err(CoreError::PathInaccessible {
                    path: input.to_path_buf(),
                    reason: err.to_string(),
                });
            }
        };
        if !metadata.is_dir() {
            return Err(CoreError::PathNotDirectory {
                path: input.to_path_buf(),
            });
        }

        let absolute_raw =
            std::path::absolute(input).map_err(|err| CoreError::PathInaccessible {
                path: input.to_path_buf(),
                reason: err.to_string(),
            })?;
        let absolute = strip_verbatim(&absolute_raw);
        let absolute_text = absolute
            .to_str()
            .ok_or_else(|| CoreError::NonUtf8Path(input.display().to_string()))?
            .to_string();

        let canonical_raw = std::fs::canonicalize(input).map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                CoreError::PathMissing {
                    path: input.to_path_buf(),
                }
            } else {
                CoreError::PathInaccessible {
                    path: input.to_path_buf(),
                    reason: err.to_string(),
                }
            }
        })?;
        let canonical = strip_verbatim(&canonical_raw);
        let canonical_text = canonical
            .to_str()
            .ok_or_else(|| CoreError::NonUtf8Path(input.display().to_string()))?
            .to_string();

        if is_filesystem_root(&canonical) {
            return Err(CoreError::UnsafeRoot {
                path: canonical,
                reason: "it is a filesystem root; enroll a specific project directory".to_string(),
            });
        }

        let case_insensitive = cfg!(windows);
        let identity_key = normalize_identity_key(&canonical_text, case_insensitive);
        if let Some(home_key) = home_identity_key(home, case_insensitive) {
            if identity_key == home_key {
                return Err(CoreError::UnsafeRoot {
                    path: canonical,
                    reason: "it is the home directory; enroll a specific project directory instead"
                        .to_string(),
                });
            }
            if home_key.starts_with(&format!("{identity_key}/")) {
                return Err(CoreError::UnsafeRoot {
                    path: canonical,
                    reason:
                        "it contains the home directory; enroll a specific project directory instead"
                            .to_string(),
                });
            }
        }

        check_platform_drive(&canonical)?;

        Ok(Self {
            display: PathBuf::from(absolute_text),
            canonical,
            identity_key,
        })
    }

    /// Rebuild a path from stored columns. Used only by the storage layer.
    pub fn from_stored(display: PathBuf, canonical: PathBuf, identity_key: String) -> Self {
        Self {
            display,
            canonical,
            identity_key,
        }
    }

    /// The absolute path as given by the user (symlinks not resolved).
    pub fn display(&self) -> &Path {
        &self.display
    }

    /// The resolved directory path with platform verbatim prefixes removed.
    pub fn canonical(&self) -> &Path {
        &self.canonical
    }

    /// The normalised key used for equality and uniqueness checks.
    pub fn identity_key(&self) -> &str {
        &self.identity_key
    }

    /// True when the display form and resolved form differ textually.
    pub fn displays_differ(&self) -> bool {
        self.display != self.canonical
    }
}

/// True when `path` has no parent: `/` on Unix, `C:\` on Windows.
pub fn is_filesystem_root(path: &Path) -> bool {
    path.parent().is_none()
}

/// Normalise a path string into a comparison key.
///
/// Rules: strip Windows verbatim prefixes, unify separators to `/`, collapse
/// repeated separators while keeping rooted and UNC prefixes, lower-case when
/// `case_insensitive`, then apply Unicode NFC. The function is idempotent.
pub fn normalize_identity_key(raw: &str, case_insensitive: bool) -> String {
    let stripped: String = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    };

    let unified = stripped.replace('\\', "/");
    let unc = unified.starts_with("//");
    let rooted = unified.starts_with('/');
    let parts: Vec<&str> = unified.split('/').filter(|part| !part.is_empty()).collect();
    let mut joined = parts.join("/");
    if unc {
        joined = format!("//{joined}");
    } else if rooted {
        joined = format!("/{joined}");
    }

    let cased = if case_insensitive {
        joined.to_lowercase()
    } else {
        joined
    };
    cased.nfc().collect()
}

fn home_identity_key(home: &Path, case_insensitive: bool) -> Option<String> {
    let resolved = match std::fs::canonicalize(home) {
        Ok(path) => strip_verbatim(&path),
        Err(_) => home.to_path_buf(),
    };
    resolved
        .to_str()
        .map(|text| normalize_identity_key(text, case_insensitive))
}

fn strip_verbatim(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(text) = path.to_str() {
            if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = text.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn check_platform_drive(canonical: &Path) -> Result<(), CoreError> {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_CDROM: u32 = 5;

    let text = canonical.to_string_lossy();
    if text.starts_with(r"\\") {
        return Err(CoreError::UnsafeRoot {
            path: canonical.to_path_buf(),
            reason: "it is on a network share (UNC path); enroll a local fixed drive directory"
                .to_string(),
        });
    }
    let bytes = text.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || bytes[2] != b'\\' {
        return Err(CoreError::UnsafeRoot {
            path: canonical.to_path_buf(),
            reason: "it is not on a local fixed drive".to_string(),
        });
    }
    let root: Vec<u16> = format!("{}\\", &text[..2])
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `root` is a valid NUL-terminated UTF-16 string that lives for the
    // duration of the call; GetDriveTypeW only reads it.
    let drive_type = unsafe { GetDriveTypeW(root.as_ptr()) };
    match drive_type {
        DRIVE_FIXED => Ok(()),
        DRIVE_REMOVABLE => Err(CoreError::UnsafeRoot {
            path: canonical.to_path_buf(),
            reason: "it is on a removable drive; enroll a local fixed drive directory".to_string(),
        }),
        DRIVE_REMOTE => Err(CoreError::UnsafeRoot {
            path: canonical.to_path_buf(),
            reason: "it is on a network drive; enroll a local fixed drive directory".to_string(),
        }),
        DRIVE_CDROM => Err(CoreError::UnsafeRoot {
            path: canonical.to_path_buf(),
            reason: "it is on an optical drive; enroll a local fixed drive directory".to_string(),
        }),
        other => Err(CoreError::UnsafeRoot {
            path: canonical.to_path_buf(),
            reason: format!(
                "its drive type ({other}) is not a fixed local drive; enroll a local fixed drive directory"
            ),
        }),
    }
}

#[cfg(not(windows))]
fn check_platform_drive(_canonical: &Path) -> Result<(), CoreError> {
    // Network mounts and removable media are not classified on this platform
    // yet. Root and home checks still apply. See docs/PLATFORM_SUPPORT.md.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn test_home() -> PathBuf {
        if cfg!(windows) {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_default()
        } else {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
        }
    }

    #[test]
    fn identity_key_normalises_separators_case_and_unicode() {
        assert_eq!(normalize_identity_key(r"C:\Work\App\", true), "c:/work/app");
        assert_eq!(normalize_identity_key("C:/Work//App", true), "c:/work/app");
        assert_eq!(normalize_identity_key("C:/Work/App", false), "C:/Work/App");
        assert_eq!(
            normalize_identity_key(r"\\?\C:\Work\App", true),
            "c:/work/app"
        );
        assert_eq!(
            normalize_identity_key(r"\\?\UNC\server\share\dir", true),
            "//server/share/dir"
        );
        assert_eq!(
            normalize_identity_key(r"\\server\share\dir", true),
            "//server/share/dir"
        );
        assert_eq!(normalize_identity_key("/home/user/", false), "/home/user");
        assert_eq!(normalize_identity_key("/", false), "/");
    }

    #[test]
    fn identity_key_applies_unicode_nfc() {
        let decomposed = "cafe\u{301}";
        let composed = "caf\u{e9}";
        assert_eq!(
            normalize_identity_key(decomposed, true),
            normalize_identity_key(composed, true)
        );
        assert_eq!(normalize_identity_key(decomposed, false), "caf\u{e9}");
    }

    #[test]
    fn enrolls_existing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let home = test_home();
        let path = WorkspacePath::from_existing(dir.path(), &home).unwrap();
        assert_eq!(path.display(), dir.path());
        let canonical = std::fs::canonicalize(dir.path()).unwrap();
        let expected_canonical = strip_verbatim(&canonical);
        assert_eq!(path.canonical(), expected_canonical.as_path());
        assert_eq!(
            path.identity_key(),
            normalize_identity_key(path.canonical().to_str().unwrap(), cfg!(windows))
        );
    }

    #[test]
    fn rejects_missing_and_file_paths() {
        let dir = tempfile::tempdir().unwrap();
        let home = test_home();
        let missing = dir.path().join("does-not-exist");
        let err = WorkspacePath::from_existing(&missing, &home).unwrap_err();
        assert!(matches!(err, CoreError::PathMissing { .. }), "{err}");

        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let err = WorkspacePath::from_existing(file.path(), &home).unwrap_err();
        assert!(matches!(err, CoreError::PathNotDirectory { .. }), "{err}");
    }

    #[test]
    fn rejects_filesystem_root() {
        #[cfg(windows)]
        let root = PathBuf::from(r"C:\");
        #[cfg(not(windows))]
        let root = PathBuf::from("/");
        if !root.exists() {
            return;
        }
        let err = WorkspacePath::from_existing(&root, &test_home()).unwrap_err();
        let text = err.to_string();
        assert!(matches!(err, CoreError::UnsafeRoot { .. }), "{text}");
        assert!(text.contains("filesystem root"), "{text}");
    }

    #[test]
    fn rejects_home_directory_and_its_parents() {
        let home = test_home();
        if !home.is_dir() {
            return;
        }
        let err = WorkspacePath::from_existing(&home, &home).unwrap_err();
        let text = err.to_string();
        assert!(matches!(err, CoreError::UnsafeRoot { .. }), "{text}");
        assert!(text.contains("home directory"), "{text}");

        if let Some(parent) = home.parent().filter(|parent| parent.parent().is_some()) {
            if parent.is_dir() {
                let err = WorkspacePath::from_existing(parent, &home).unwrap_err();
                let text = err.to_string();
                assert!(matches!(err, CoreError::UnsafeRoot { .. }), "{text}");
                assert!(text.contains("home directory"), "{text}");
            }
        }
    }

    #[test]
    fn allows_a_subdirectory_of_home() {
        let home = test_home();
        if !home.is_dir() {
            return;
        }
        let dir = tempfile::Builder::new()
            .prefix("echoforge-path-test-")
            .tempdir()
            .unwrap();
        // A temp directory is not required to be inside home; the point is
        // that enrolling a normal directory under home is not blocked.
        let nested = home.join(format!(".echoforge-path-test-{}", std::process::id()));
        let _ = std::fs::remove_dir(&nested);
        if std::fs::create_dir(&nested).is_ok() {
            let result = WorkspacePath::from_existing(&nested, &home);
            let _ = std::fs::remove_dir(&nested);
            assert!(result.is_ok(), "{result:?}");
        }
        drop(dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_root_resolves_to_target() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real");
        let link = dir.path().join("link");
        std::fs::create_dir(&target).unwrap();
        symlink(&target, &link).unwrap();
        let path = WorkspacePath::from_existing(&link, &test_home()).unwrap();
        assert_eq!(
            path.canonical(),
            strip_verbatim(&std::fs::canonicalize(&target).unwrap()).as_path()
        );
        assert_eq!(path.display(), link.as_path());
        assert!(path.displays_differ());
    }

    proptest! {
        #[test]
        fn identity_key_is_idempotent(raw in ".*", case_insensitive in any::<bool>()) {
            let once = normalize_identity_key(&raw, case_insensitive);
            let twice = normalize_identity_key(&once, case_insensitive);
            prop_assert_eq!(once, twice);
        }
    }
}
