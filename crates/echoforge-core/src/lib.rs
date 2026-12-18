//! ECHOFORGE core domain.
//!
//! This crate holds the vocabulary the rest of ECHOFORGE shares: identifiers,
//! UTC timestamps, workspace path identity, workspace enrollment invariants,
//! consent scope, configuration, and typed errors. It performs no database,
//! terminal or command-line work, so another frontend (TUI, future GUI) can
//! use the same rules without depending on the CLI.
//!
//! Privacy note: nothing in this crate reads file contents or the process
//! environment except for path canonicalisation that the caller requests.

pub mod config;
pub mod error;
pub mod ids;
pub mod path;
pub mod time;
pub mod workspace;

pub use config::{Config, LogLevel, CONFIG_VERSION, DATA_MODEL_VERSION};
pub use error::CoreError;
pub use ids::WorkspaceId;
pub use path::{normalize_identity_key, WorkspacePath};
pub use time::Timestamp;
pub use workspace::{
    normalize_name_key, validate_workspace_name, ObservationScope, Workspace, WorkspaceStatus,
    MAX_WORKSPACE_NAME_CHARS,
};
