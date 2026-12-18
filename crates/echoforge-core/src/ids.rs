//! Stable identifiers.
//!
//! Workspace IDs are generated once at enrollment and never reused. They are
//! prefixed (`ws_`) so a raw string cannot be mistaken for another kind of
//! record later. The CLI accepts the full ID, an unambiguous prefix, or a
//! workspace name.

use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

const WORKSPACE_PREFIX: &str = "ws_";
const HEX_LEN: usize = 32;

/// A stable workspace identifier: `ws_` plus 32 lowercase hexadecimal digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WorkspaceId(String);

impl WorkspaceId {
    /// Generate a fresh random workspace ID (UUID v4, 122 random bits).
    pub fn generate() -> Self {
        Self(format!("{WORKSPACE_PREFIX}{}", Uuid::new_v4().simple()))
    }

    /// Parse and normalise a workspace ID. Uppercase hex digits are accepted
    /// and stored lowercase; surrounding whitespace is ignored.
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        let normalized = raw.trim().to_ascii_lowercase();
        let valid = normalized
            .strip_prefix(WORKSPACE_PREFIX)
            .map(|rest| rest.len() == HEX_LEN && rest.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .unwrap_or(false);
        if valid {
            Ok(Self(normalized))
        } else {
            Err(CoreError::InvalidWorkspaceId(raw.to_string()))
        }
    }

    /// The canonical string form, including the `ws_` prefix.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A short display form for dense tables. Never used for persistence.
    pub fn short(&self) -> &str {
        let body = self.0.strip_prefix(WORKSPACE_PREFIX).unwrap_or(&self.0);
        &body[..body.len().min(8)]
    }
}

impl fmt::Display for WorkspaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for WorkspaceId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ids_parse_and_round_trip() {
        let id = WorkspaceId::generate();
        assert!(id.as_str().starts_with("ws_"));
        assert_eq!(id.as_str().len(), 3 + 32);
        assert_eq!(WorkspaceId::parse(id.as_str()).unwrap(), id);
    }

    #[test]
    fn parse_is_case_insensitive_and_trims() {
        let id = WorkspaceId::parse("  WS_0123456789ABCDEF0123456789ABCDEF  ").unwrap();
        assert_eq!(id.as_str(), "ws_0123456789abcdef0123456789abcdef");
    }

    #[test]
    fn parse_rejects_bad_ids() {
        for bad in [
            "",
            "ws_",
            "ws_1234",
            "xx_0123456789abcdef0123456789abcdef",
            "ws_0123456789abcdef0123456789abcdeg",
            "ws_0123456789abcdef0123456789abcdef0",
        ] {
            let err = WorkspaceId::parse(bad).unwrap_err();
            assert!(err.to_string().contains("invalid workspace id"), "{err}");
        }
    }
}
