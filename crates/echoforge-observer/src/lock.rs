//! Observer control files: lock and cooperative stop request (WP-093).
//!
//! The lock file is created atomically with `create_new`. It records the
//! process ID and session ID, so a duplicate start can detect a live owner and
//! a stale lock can be diagnosed instead of silently overwritten.

use crate::error::ObserverError;
use echoforge_core::Timestamp;
use serde::{Deserialize, Serialize};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const LOCK_FILE_NAME: &str = ".echoforge-observer.lock";
pub const STOP_FILE_NAME: &str = ".echoforge-observer.stop";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObserverLock {
    pub session_id: String,
    pub workspace_id: String,
    pub pid: u32,
    pub started_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopRequest {
    pub session_id: String,
    pub requested_at: Timestamp,
}

pub fn lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LOCK_FILE_NAME)
}

pub fn stop_path(data_dir: &Path) -> PathBuf {
    data_dir.join(STOP_FILE_NAME)
}

pub fn read_lock(data_dir: &Path) -> Result<Option<ObserverLock>, ObserverError> {
    let path = lock_path(data_dir);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(ObserverError::LockFile {
                reason: format!("cannot read {}: {err}", path.display()),
            })
        }
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|err| ObserverError::LockFile {
            reason: format!("{} is not valid JSON: {err}", path.display()),
        })
}

pub fn acquire_lock(data_dir: &Path, lock: &ObserverLock) -> Result<(), ObserverError> {
    let path = lock_path(data_dir);
    let text = serde_json::to_string_pretty(lock).map_err(|err| ObserverError::LockFile {
        reason: format!("could not serialize lock: {err}"),
    })?;
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(ObserverError::LockExists { path })
        }
        Err(err) => {
            return Err(ObserverError::ControlFile { path, source: err });
        }
    };
    file.write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|source| ObserverError::ControlFile { path, source })
}

/// Remove the lock file when it belongs to `session_id`.
pub fn release_lock(data_dir: &Path, session_id: &str) -> Result<bool, ObserverError> {
    let path = lock_path(data_dir);
    match read_lock(data_dir) {
        Ok(Some(lock)) if lock.session_id == session_id => match std::fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(ObserverError::ControlFile { path, source }),
        },
        Ok(Some(_)) => Ok(false),
        Ok(None) => Ok(false),
        Err(_) => {
            // An unreadable lock cannot belong to a known live session; leave
            // it for `observe stop` to clear explicitly.
            Ok(false)
        }
    }
}

/// Atomically write a stop request (temp file in the same directory + rename).
pub fn write_stop_request(data_dir: &Path, request: &StopRequest) -> Result<(), ObserverError> {
    let final_path = stop_path(data_dir);
    let temp_path = data_dir.join(format!(
        ".echoforge-stop-{}-{}.tmp",
        std::process::id(),
        request.requested_at.compact_utc()
    ));
    let text = serde_json::to_string_pretty(request).map_err(|err| ObserverError::LockFile {
        reason: format!("could not serialize stop request: {err}"),
    })?;
    let write = || -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp_path, &final_path)
    };
    write().map_err(|source| {
        let _ = std::fs::remove_file(&temp_path);
        ObserverError::ControlFile {
            path: final_path,
            source,
        }
    })
}

pub fn read_stop_request(data_dir: &Path) -> Result<Option<StopRequest>, ObserverError> {
    let path = stop_path(data_dir);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => return Err(ObserverError::ControlFile { path, source }),
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|err| ObserverError::LockFile {
            reason: format!("{} is not valid JSON: {err}", path.display()),
        })
}

/// Remove the stop request if it matches `session_id`.
pub fn remove_stop_request(data_dir: &Path, session_id: &str) -> Result<bool, ObserverError> {
    match read_stop_request(data_dir) {
        Ok(Some(request)) if request.session_id == session_id => {
            let path = stop_path(data_dir);
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(true),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(source) => Err(ObserverError::ControlFile { path, source }),
            }
        }
        Ok(None) => Ok(false),
        Ok(Some(_)) => Ok(false),
        Err(_) => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ObserverLock {
        ObserverLock {
            session_id: "obs_00000000000000000000000000000001".to_string(),
            workspace_id: "ws_00000000000000000000000000000001".to_string(),
            pid: 1234,
            started_at: Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
        }
    }

    #[test]
    fn lock_is_exclusive_and_only_its_owner_releases_it() {
        let dir = tempfile::tempdir().unwrap();
        let lock = sample();
        acquire_lock(dir.path(), &lock).unwrap();
        assert_eq!(read_lock(dir.path()).unwrap(), Some(lock.clone()));
        let err = acquire_lock(dir.path(), &lock).unwrap_err();
        assert!(matches!(err, ObserverError::LockExists { .. }), "{err}");
        assert!(!release_lock(dir.path(), "obs_other").unwrap());
        assert!(read_lock(dir.path()).unwrap().is_some());
        assert!(release_lock(dir.path(), &lock.session_id).unwrap());
        assert!(read_lock(dir.path()).unwrap().is_none());
    }

    #[test]
    fn stop_request_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let request = StopRequest {
            session_id: "obs_1".to_string(),
            requested_at: Timestamp::parse("2026-12-18T00:01:00Z").unwrap(),
        };
        assert!(read_stop_request(dir.path()).unwrap().is_none());
        write_stop_request(dir.path(), &request).unwrap();
        assert_eq!(
            read_stop_request(dir.path()).unwrap(),
            Some(request.clone())
        );
        assert!(!remove_stop_request(dir.path(), "obs_other").unwrap());
        assert!(remove_stop_request(dir.path(), &request.session_id).unwrap());
        assert!(read_stop_request(dir.path()).unwrap().is_none());
    }
}
