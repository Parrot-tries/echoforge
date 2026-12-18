//! Clap command tree for ECHOFORGE.
//!
//! Commands that are planned but not implemented in this milestone are still
//! listed so `--help` shows the intended surface, and their help text says
//! `[unavailable: planned for ...]`. They return an explicit "unavailable"
//! error (exit code 6) and never change any data.

use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

/// ECHOFORGE — The Digital Environment Time Machine.
#[derive(Debug, Parser)]
#[command(
    name = "echoforge",
    version,
    about = "ECHOFORGE — The Digital Environment Time Machine",
    long_about = "ECHOFORGE records explicitly authorized workspace metadata and filesystem events, then makes that history searchable, comparable and explainable.\n\nObserve. Understand. Travel.\n\nThis is a pre-release build: init, workspace enrollment controls, exclusions, the filesystem observer, config, health, doctor and backup are available. Commands marked [unavailable] are planned for later milestones and do nothing.",
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// ECHOFORGE data directory (default: $ECHOFORGE_HOME or ~/.echoforge)
    #[arg(long, global = true, value_name = "DIR")]
    pub data_dir: Option<PathBuf>,

    /// Print machine-readable JSON (schema_version 1) to stdout
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

/// Top-level commands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create or verify the data directory, default config and database (idempotent)
    Init,

    /// Show effective configuration values and their sources
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },

    /// Enroll and control observed workspaces
    Workspace {
        #[command(subcommand)]
        command: WorkspaceCommand,
    },

    /// Fast read-only health check
    Health,

    /// Detailed diagnostics (also works when the config or database is broken)
    Doctor,

    /// Observe filesystem events (foreground; stop with Ctrl+C or `observe stop`)
    Observe {
        #[command(subcommand)]
        command: ObserveCommand,
    },

    /// Query the event timeline [unavailable: planned for M3]
    Timeline(TimelineArgs),

    /// Create and compare snapshots [unavailable: planned for M4-M5]
    Snapshot {
        #[command(subcommand)]
        command: SnapshotCommand,
    },

    /// Scan allowlisted environment drift [unavailable: planned for M6-M7]
    Drift {
        #[command(subcommand)]
        command: DriftCommand,
    },

    /// Explore the memory graph [unavailable: planned for M8]
    Graph {
        #[command(subcommand)]
        command: GraphCommand,
    },

    /// Search recorded history [unavailable: planned for M9]
    Search(SearchArgs),

    /// Create and verify consistent database backups with a manifest
    Backup {
        #[command(subcommand)]
        command: BackupCommand,
    },

    /// Open the terminal dashboard [unavailable: planned for M10]
    Tui,
}

/// Configuration commands.
#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show each effective setting and its source
    Show,
}

/// Workspace commands.
#[derive(Debug, Subcommand)]
pub enum WorkspaceCommand {
    /// Enroll a directory (requires --consent)
    Add(WorkspaceAddArgs),

    /// List enrolled workspaces
    List,

    /// Show one workspace
    Show {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
    },

    /// Pause an active workspace (keeps its history)
    Pause {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
    },

    /// Resume a paused workspace
    Resume {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
    },

    /// Forget a workspace: delete ECHOFORGE records only (never touches workspace files)
    Forget {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
        /// Confirm deletion of ECHOFORGE records for this workspace
        #[arg(long)]
        confirm: bool,
    },

    /// Manage workspace exclusion rules (with read-only dry-run previews)
    Exclude {
        #[command(subcommand)]
        command: ExcludeCommand,
    },
}

/// Workspace exclusion commands.
#[derive(Debug, Subcommand)]
pub enum ExcludeCommand {
    /// List effective exclusions and their sources
    List {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
    },
    /// Add an exclusion rule (use --dry-run to preview without saving)
    Add {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
        /// Ignore pattern (forward slashes; trailing '/' = directories only)
        pattern: String,
        /// Scan read-only and show excluded items without saving the rule
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove an exclusion rule stored for the workspace
    Remove {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
        /// Stored ignore pattern to remove
        pattern: String,
    },
}

/// Arguments for `workspace add`.
#[derive(Debug, Args)]
pub struct WorkspaceAddArgs {
    /// Directory to enroll (specific project directory on a local fixed drive)
    pub path: PathBuf,

    /// Display name (1-64 characters, unique, case-insensitive)
    #[arg(long)]
    pub name: String,

    /// Confirm you are authorized to observe this workspace (required)
    #[arg(long)]
    pub consent: bool,

    /// Also opt in to SHA-256 content fingerprints (off by default)
    #[arg(long)]
    pub content_hash: bool,
}

/// Observation commands.
#[derive(Debug, Subcommand)]
pub enum ObserveCommand {
    /// Start observing a workspace in the foreground (stop with Ctrl+C or `observe stop`)
    Start {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
    },
    /// Show observer status (read-only)
    Status,
    /// Stop a running observer cooperatively, or clear a stale lock
    Stop,
}

/// Arguments for `timeline` (unavailable in this build).
#[derive(Debug, Args)]
pub struct TimelineArgs {
    /// Limit to one workspace (ID, unique ID prefix, or name)
    #[arg(long)]
    pub workspace: Option<String>,

    /// Maximum number of events to return
    #[arg(long, default_value_t = 50)]
    pub limit: u32,
}

/// Snapshot commands (unavailable in this build).
#[derive(Debug, Subcommand)]
pub enum SnapshotCommand {
    /// Create a snapshot of a workspace [unavailable: planned for M4]
    Create {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
    },
    /// Compare two snapshots [unavailable: planned for M5]
    Compare {
        /// First snapshot ID
        snapshot_a: String,
        /// Second snapshot ID
        snapshot_b: String,
    },
}

impl SnapshotCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Create { .. } => "snapshot create",
            Self::Compare { .. } => "snapshot compare",
        }
    }
}

/// Drift commands (unavailable in this build).
#[derive(Debug, Subcommand)]
pub enum DriftCommand {
    /// Scan a workspace for environment drift [unavailable: planned for M6-M7]
    Scan {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
    },
}

impl DriftCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Scan { .. } => "drift scan",
        }
    }
}

/// Graph commands (unavailable in this build).
#[derive(Debug, Subcommand)]
pub enum GraphCommand {
    /// Explore the memory graph around a workspace [unavailable: planned for M8]
    Explore {
        /// Workspace ID, unique ID prefix, or name
        workspace: String,
        /// Maximum traversal depth (bounded)
        #[arg(long, default_value_t = 2)]
        depth: u32,
        /// Maximum number of nodes to return (bounded)
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
}

impl GraphCommand {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Explore { .. } => "graph explore",
        }
    }
}

/// Arguments for `search` (unavailable in this build).
#[derive(Debug, Args)]
pub struct SearchArgs {
    /// Text to search for in recorded history
    pub query: String,

    /// Limit to one workspace (ID, unique ID prefix, or name)
    #[arg(long)]
    pub workspace: Option<String>,

    /// Maximum number of results
    #[arg(long, default_value_t = 50)]
    pub limit: u32,
}

/// Backup commands.
#[derive(Debug, Subcommand)]
pub enum BackupCommand {
    /// Create a consistent, verified SQLite backup with a manifest
    Create(BackupCreateArgs),
    /// Verify a backup and its manifest without modifying them
    Verify {
        /// Path to the backup database, or to its .manifest.json file
        path: PathBuf,
    },
}

/// Arguments for `backup create`.
#[derive(Debug, Args)]
pub struct BackupCreateArgs {
    /// Destination path for the backup database file (default: inside <data-dir>/backups; a .manifest.json file is written beside it)
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,
}
