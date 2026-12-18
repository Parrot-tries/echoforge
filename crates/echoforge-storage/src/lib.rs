//! SQLite persistence for ECHOFORGE (WP-037, WP-038).
//!
//! Storage owns the schema, migrations and SQL. It has no terminal or CLI
//! code. Every mutating operation runs in an explicit transaction or a single
//! guarded statement. Timestamps are stored in UTC.

pub mod db;
pub mod error;
pub mod observation;
pub mod workspaces;

pub use db::{database_size_bytes, Database, MIGRATOR};
pub use error::StorageError;
pub use observation::{
    CheckpointRow, EventRecord, EventRow, ExcludeRepository, ExcludeRule, NewObservationGap,
    ObservationGapRow, ObservationRepository, ObservedFileRow, ObserverSessionRow, SessionCounters,
};
pub use workspaces::{ForgetOutcome, WorkspaceRepository};
