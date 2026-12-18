//! ECHOFORGE application layer.
//!
//! The application layer coordinates the core domain and the SQLite storage
//! layer. It returns typed, serialisable results and errors; it never prints
//! to the terminal, so the CLI and a future TUI or GUI can share it.

pub mod backup;
pub mod config_view;
pub mod context;
pub mod diagnostics;
pub mod error;
pub mod exclude_ops;
pub mod init;
pub mod observer_ops;
pub mod paths;
pub mod workspace_ops;

pub use context::App;
pub use error::AppError;
