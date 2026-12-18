//! Human-readable rendering for ECHOFORGE command output.
//!
//! JSON output is produced in `main.rs`; this module only formats text for
//! people. Timestamps are shown in local time with the UTC offset, plus the
//! UTC instant for stored records.

use echoforge_app::backup::{BackupCreateOutcome, BackupManifest, BackupVerifyOutcome};
use echoforge_app::config_view::{value_text, ConfigEntry};
use echoforge_app::diagnostics::{Check, CheckStatus, DoctorReport, HealthReport};
use echoforge_app::exclude_ops::{ExcludeAddOutcome, ExcludeListOutcome, ExcludeRemoveOutcome};
use echoforge_app::init::InitOutcome;
use echoforge_app::observer_ops::{ObserverRunOutcome, ObserverStatusOutcome, StopOutcome};
use echoforge_core::Workspace;
use echoforge_storage::ForgetOutcome;
use std::collections::BTreeMap;
use std::path::Path;

/// Render `echoforge init` output.
pub fn init(outcome: &InitOutcome) -> String {
    let config_state = if outcome.config_created {
        "created"
    } else {
        "existing, verified"
    };
    let database_state = if outcome.database_created {
        "created"
    } else {
        "existing, verified"
    };
    format!(
        "ECHOFORGE data directory ready.\n\n  \
         Data directory : {} ({})\n  \
         Config file    : {} ({config_state})\n  \
         Database       : {} ({database_state}, data model version {})\n\n\
         Next steps:\n  \
         1. Enroll a workspace you are authorized to observe:\n       \
            echoforge workspace add <path> --name <name> --consent\n  \
         2. Inspect enrolled workspaces:\n       \
            echoforge workspace list\n  \
         3. Check local health:\n       \
            echoforge health\n",
        outcome.data_dir,
        outcome.data_dir_source,
        outcome.config_file,
        outcome.database_path,
        outcome.data_model_version,
    )
}

/// Render `echoforge config show` output.
pub fn config_show(entries: &[ConfigEntry], config_file: &Path, data_dir: &Path) -> String {
    let mut out = String::from("Effective configuration\n\n");
    out.push_str(&format!(
        "  Data directory : {}\n  Config file    : {}\n\n",
        data_dir.display(),
        config_file.display()
    ));
    let rows: Vec<Vec<String>> = entries
        .iter()
        .map(|entry| {
            vec![
                entry.key.to_string(),
                value_text(&entry.value),
                entry.source.clone(),
            ]
        })
        .collect();
    out.push_str(&render_table(&["SETTING", "VALUE", "SOURCE"], &rows));
    out.push_str(
        "\nSources: flag:--data-dir, env:ECHOFORGE_HOME, config_file (explicit in config.toml), default.\n",
    );
    out
}

/// Render the result of `workspace add`.
pub fn workspace_add(workspace: &Workspace) -> String {
    let resolved = if workspace.path.displays_differ() {
        format!(
            "  Resolved path : {} (symlinks resolved)\n",
            workspace.path.canonical().display()
        )
    } else {
        String::new()
    };
    format!(
        "Workspace enrolled.\n\n  \
         ID            : {}\n  \
         Name          : {}\n  \
         Path          : {}\n{resolved}  \
         Status        : {}\n  \
         Observation   : {}\n  \
         Consent given : {}\n\n\
         ECHOFORGE stores this enrollment record only. It does not collect file contents,\n\
         keystrokes, clipboard data, browser history, credentials or environment variables.\n",
        workspace.id,
        workspace.name,
        workspace.path.display().display(),
        workspace.status.as_str(),
        workspace.scope.summary(),
        workspace.consent_granted_at.display_local_with_utc(),
    )
}

/// Render `workspace list` output.
pub fn workspace_list(workspaces: &[Workspace]) -> String {
    if workspaces.is_empty() {
        return "No workspaces enrolled.\n\nEnroll one with:\n  echoforge workspace add <path> --name <name> --consent\n"
            .to_string();
    }
    let rows: Vec<Vec<String>> = workspaces
        .iter()
        .map(|workspace| {
            vec![
                workspace.id.to_string(),
                workspace.name.clone(),
                workspace.status.as_str().to_string(),
                if workspace.scope.content_hash {
                    "on".to_string()
                } else {
                    "off".to_string()
                },
                workspace.path.display().display().to_string(),
            ]
        })
        .collect();
    let mut out = render_table(&["ID", "NAME", "STATUS", "CONTENT HASH", "PATH"], &rows);
    out.push_str(&format!("\n{} workspace(s) enrolled.\n", workspaces.len()));
    out
}

/// Render `workspace show` output.
pub fn workspace_show(workspace: &Workspace) -> String {
    let mut out = format!("Workspace {}\n\n", workspace.id);
    out.push_str(&format!("  ID              : {}\n", workspace.id));
    out.push_str(&format!("  Name            : {}\n", workspace.name));
    out.push_str(&format!("  Status          : {}\n", status_line(workspace)));
    out.push_str(&format!(
        "  Path            : {}\n",
        workspace.path.display().display()
    ));
    out.push_str(&format!(
        "  Canonical path  : {}\n",
        workspace.path.canonical().display()
    ));
    out.push_str(&format!(
        "  Observation     : {}\n",
        workspace.scope.summary()
    ));
    out.push_str(&format!(
        "  Consent granted : {}\n",
        workspace.consent_granted_at.display_local_with_utc()
    ));
    out.push_str(&format!(
        "  Created         : {}\n",
        workspace.created_at.display_local_with_utc()
    ));
    out.push_str(&format!(
        "  Updated         : {}\n",
        workspace.updated_at.display_local_with_utc()
    ));
    out
}

/// Render the result of `workspace pause` or `workspace resume`.
pub fn workspace_status(workspace: &Workspace, action: &str) -> String {
    format!(
        "Workspace {action}.\n\n  ID     : {}\n  Name   : {}\n  Status : {}\n",
        workspace.id,
        workspace.name,
        status_line(workspace)
    )
}

fn status_line(workspace: &Workspace) -> String {
    match workspace.paused_at {
        Some(paused_at) => format!(
            "{} (since {})",
            workspace.status.as_str(),
            paused_at.display_local_with_utc()
        ),
        None => workspace.status.as_str().to_string(),
    }
}

/// Render the result of `workspace forget`.
pub fn workspace_forgotten(outcome: &ForgetOutcome) -> String {
    format!(
        "Workspace forgotten.\n\n  \
         ID              : {}\n  \
         Name            : {}\n  \
         Path            : {}\n  \
         Exclusion rules : {} removed\n\n\
         ECHOFORGE deleted its own records for this workspace. Files inside the workspace\n\
         were not modified or deleted.\n",
        outcome.workspace.id,
        outcome.workspace.name,
        outcome.workspace.path.display().display(),
        outcome.exclusions_removed,
    )
}

/// Render `echoforge health`.
pub fn health(report: &HealthReport) -> String {
    let mut out = format!("ECHOFORGE health: {}\n\n", report.status);
    out.push_str(&format!("  Data directory : {}\n", report.data_dir));
    out.push_str(&format!("  Database       : {}\n", report.database_path));
    if let Some(size) = report.database_size_bytes {
        out.push_str(&format!("  Database size  : {size} byte(s) (measured)\n"));
    }
    if let Some(counts) = report.workspaces {
        out.push_str(&format!(
            "  Workspaces     : {} total ({} active, {} paused), {} exclusion rule(s)\n",
            counts.total, counts.active, counts.paused, counts.exclusion_rules
        ));
    }
    out.push_str(&format!(
        "  Observer       : {} ({})\n\nChecks:\n",
        report.observer.status, report.observer.detail
    ));
    out.push_str(&render_checks(&report.checks));
    out.push_str(&format!(
        "\nSummary: {} ok, {} warning, {} failure, {} skipped\n",
        report.summary.ok, report.summary.warning, report.summary.failure, report.summary.skipped
    ));
    out
}

/// Render `echoforge doctor`.
pub fn doctor(report: &DoctorReport) -> String {
    let mut out = format!(
        "ECHOFORGE doctor: {}\n\n  \
         Data directory : {} ({})\n  \
         Config file    : {}\n  \
         Database       : {}\n\nChecks:\n",
        report.status,
        report.data_dir,
        report.data_dir_source,
        report.config_file,
        report.database_path,
    );
    out.push_str(&render_checks(&report.checks));
    out.push_str(&format!(
        "\nSummary: {} ok, {} warning, {} failure, {} skipped\n",
        report.summary.ok, report.summary.warning, report.summary.failure, report.summary.skipped
    ));
    out
}

/// Render `observe status`.
pub fn observe_status(outcome: &ObserverStatusOutcome) -> String {
    let mut out = format!(
        "Observer: {}\n\n  Detail : {}\n",
        outcome.state, outcome.detail
    );
    if let Some(lock) = &outcome.lock {
        out.push_str(&format!(
            "  Lock   : pid {} (process alive: {}), session {}, workspace {}\n",
            lock.pid, lock.process_alive, lock.session_id, lock.workspace_id
        ));
    }
    if let Some(session) = &outcome.session {
        out.push_str(&format!(
            "\n  Session          : {} ({})\n  Started          : {}\n  Heartbeat        : {}\n  Stopped          : {}\n  Stop reason      : {}\n  Events recorded  : {}\n  Duplicates       : {}\n  Excluded events  : {}\n  Dropped hints    : {}\n  Reconciliations   : {}\n",
            session.session_id,
            session.status,
            session.started_at.display_local_with_utc(),
            session.heartbeat_at.display_local_with_utc(),
            session
                .stopped_at
                .map(|value| value.display_local_with_utc())
                .unwrap_or_else(|| "-".to_string()),
            session.stop_reason.as_deref().unwrap_or("-"),
            session.events_recorded,
            session.duplicates_suppressed,
            session.excluded_events,
            session.dropped_notifications,
            session.reconcile_count,
        ));
    }
    if let Some(observation) = &outcome.observation {
        out.push_str(&format!(
            "\n  Workspace        : {} ({})\n  Indexed entries  : {}\n  Events           : {}\n  Gaps             : {} ({} open)\n",
            observation.workspace_name.as_deref().unwrap_or("unknown"),
            observation.workspace_id,
            observation.indexed_entries,
            observation.events,
            observation.gaps,
            observation.open_gaps,
        ));
        if let Some(checkpoint) = &observation.checkpoint {
            out.push_str(&format!(
                "  Last checkpoint  : {} (complete: {}, needed: {})\n",
                checkpoint.last_reconcile_reason,
                checkpoint.last_reconcile_complete,
                checkpoint.reconcile_needed
            ));
        }
        if let Some(gap) = &observation.latest_gap {
            out.push_str(&format!(
                "  Latest gap       : {} (dropped {}, recovered: {})\n",
                gap.reason, gap.dropped_count, gap.recovered_by_reconciliation
            ));
        }
    }
    out
}

/// Render `observe start` when the foreground session has ended.
pub fn observe_start(outcome: &ObserverRunOutcome) -> String {
    format!(
        "Observer stopped.\n\n  \
         Session           : {}\n  \
         Workspace         : {} ({})\n  \
         Stop reason       : {}\n  \
         Started (UTC)     : {}\n  \
         Stopped           : {}\n  \
         Events recorded   : {}\n  \
         Duplicates        : {}\n  \
         Excluded events   : {}\n  \
         Dropped hints     : {}\n  \
         Reconciliations    : {}\n  \
         Indexed entries   : {}\n  \
         Gaps recorded     : {}\n\n\
         ECHOFORGE read the workspace only. It did not modify or delete workspace files.\n",
        outcome.session_id,
        outcome.workspace_name,
        outcome.workspace_id,
        outcome.stop_reason,
        outcome.started_at.display_local_with_utc(),
        outcome.stopped_at.display_local_with_utc(),
        outcome.events_recorded,
        outcome.duplicates_suppressed,
        outcome.excluded_events,
        outcome.dropped_notifications,
        outcome.reconcile_count,
        outcome.indexed_entries,
        outcome.gaps,
    )
}

/// Render `observe stop`.
pub fn observe_stop(outcome: &StopOutcome) -> String {
    let headline = if outcome.stopped {
        "Observer stopped."
    } else if outcome.stale_lock_removed {
        "Stale observer lock removed."
    } else {
        "No observer was running."
    };
    format!(
        "{headline}\n\n  Detail : {}\n  Session: {}\n  Status : {}\n",
        outcome.detail,
        outcome.session_id.as_deref().unwrap_or("-"),
        outcome.final_status.as_deref().unwrap_or("-"),
    )
}

/// Render `workspace exclude list`.
pub fn exclude_list(outcome: &ExcludeListOutcome) -> String {
    let mut out = format!(
        "Exclusions for workspace {} ({})\n\nWorkspace rules:\n",
        outcome.workspace_name, outcome.workspace_id
    );
    if outcome.workspace_rules.is_empty() {
        out.push_str("  (none)\n");
    } else {
        let rows: Vec<Vec<String>> = outcome
            .workspace_rules
            .iter()
            .map(|rule| {
                vec![
                    rule.pattern.clone(),
                    rule.created_at.display_local_with_utc(),
                ]
            })
            .collect();
        out.push_str(&render_table(&["PATTERN", "CREATED"], &rows));
    }
    out.push_str(&format!(
        "\n.echoforgeignore (read-only): {} file, {} rule(s), truncated: {}\n",
        if outcome.ignore_file.exists {
            "found\n  \""
        } else {
            "no"
        },
        outcome.ignore_file.rules.len(),
        outcome.ignore_file.truncated
    ));
    for rule in &outcome.ignore_file.rules {
        out.push_str(&format!("  {rule}\n"));
    }
    out.push_str(&format!(
        "\nBuilt-in generated-directory rules: {}\n",
        if outcome.builtin_excludes_enabled {
            "enabled"
        } else {
            "disabled"
        }
    ));
    if !outcome.builtin_rules.is_empty() {
        out.push_str(&format!("  {}\n", outcome.builtin_rules.join(", ")));
    }
    out.push_str(&format!(
        "\nInternal exclusions: {}\n",
        outcome.internal_exclusions.join(", ")
    ));
    if !outcome.warnings.is_empty() {
        out.push_str("\nWarnings:\n");
        for warning in &outcome.warnings {
            out.push_str(&format!("  - {warning}\n"));
        }
    }
    out
}

/// Render `workspace exclude add` (including dry-run previews).
pub fn exclude_add(outcome: &ExcludeAddOutcome) -> String {
    if let Some(preview) = &outcome.preview {
        let mut out = format!(
            "Dry run for pattern '{}' on workspace {} ({}).\nNo rule was saved; nothing was changed.\n\n",
            outcome.pattern, outcome.workspace_name, outcome.workspace_id
        );
        out.push_str(&format!(
            "Scanned entries : {}\nExcluded items  : {} (listed: {})\nScan complete   : {}\nInaccessible    : {}\nLarge files not hashed: {}\n",
            preview.scanned_entries,
            preview.would_exclude_total,
            preview.would_exclude.len(),
            preview.scan_complete,
            preview.inaccessible_count,
            preview.hash_skipped_large
        ));
        if let Some(limit) = &preview.limit_hit {
            out.push_str(&format!("Scan limit hit  : {limit}\n"));
        }
        if preview.would_exclude.is_empty() {
            out.push_str("\nNo items would be excluded.\n");
        } else {
            out.push_str("\nExcluded items:\n");
            let rows: Vec<Vec<String>> = preview
                .would_exclude
                .iter()
                .map(|item| {
                    vec![
                        item.relative_path.clone(),
                        format!("{:?}", item.entry_type).to_lowercase(),
                        format!(
                            "{} rule '{}'",
                            item.excluded_by.source.as_str(),
                            item.excluded_by.pattern
                        ),
                    ]
                })
                .collect();
            out.push_str(&render_table(&["PATH", "TYPE", "EXCLUDED BY"], &rows));
            if preview.excluded_list_truncated {
                out.push_str("  (list truncated; total count is shown above)\n");
            }
        }
        if !preview.warnings.is_empty() {
            out.push_str("\nWarnings:\n");
            for warning in &preview.warnings {
                out.push_str(&format!("  - {warning}\n"));
            }
        }
        return out;
    }
    format!(
        "Exclusion rule added.\n\n  Workspace : {} ({})\n  Pattern   : {}\n  Saved     : {}\n\nThe runner reloads exclusion rules while observing; the next reconciliation prunes newly excluded paths from the index without recording deletions.\n",
        outcome.workspace_name,
        outcome.workspace_id,
        outcome.pattern,
        outcome.persisted
    )
}

/// Render `workspace exclude remove`.
pub fn exclude_remove(outcome: &ExcludeRemoveOutcome) -> String {
    format!(
        "Exclusion rule removed.\n\n  Workspace : {} ({})\n  Pattern   : {}\n  Removed   : {}\n",
        outcome.workspace_name, outcome.workspace_id, outcome.pattern, outcome.removed
    )
}

/// Render the result of `backup create`.
pub fn backup_create(outcome: &BackupCreateOutcome) -> String {
    let manifest = &outcome.manifest;
    format!(
        "Backup created and verified.\n\n  \
         Database : {} ({} byte(s))\n  \
         Manifest : {}\n{}\n\n\
         Restore is not automated in this build. Verify again any time with:\n  \
         echoforge backup verify <path-to-backup-db>\n",
        outcome.database_path,
        manifest.integrity.size_bytes,
        outcome.manifest_path,
        manifest_lines(manifest),
    )
}

/// Render the result of `backup verify`.
pub fn backup_verify(outcome: &BackupVerifyOutcome) -> String {
    let manifest = &outcome.manifest;
    format!(
        "Backup verified: OK\n\n  \
         Database : {}\n  \
         Manifest : {}\n{}\n\n\
         The backup matches its manifest. Verification does not prove who created it.\n",
        outcome.database_path,
        outcome.manifest_path,
        manifest_lines(manifest),
    )
}

fn manifest_lines(manifest: &BackupManifest) -> String {
    format!(
        "  Created  : {}\n  \
         Tool     : echoforge {}\n  \
         Schema   : manifest version {}, data model version {}, {} migration(s) applied\n  \
         SHA-256  : {}\n  \
         Size     : {} byte(s)\n  \
         Integrity: {} (foreign key violations: {})\n  \
         Rows     : {}",
        manifest.created_at.display_local_with_utc(),
        manifest.echoforge_version,
        manifest.schema_version,
        manifest.data_model_version,
        manifest.integrity.migrations_applied,
        manifest.integrity.sha256,
        manifest.integrity.size_bytes,
        manifest.integrity.integrity_check,
        manifest.integrity.foreign_key_violations,
        row_counts_text(&manifest.integrity.row_counts),
    )
}

fn row_counts_text(counts: &BTreeMap<String, i64>) -> String {
    if counts.is_empty() {
        return "(none)".to_string();
    }
    counts
        .iter()
        .map(|(table, count)| format!("{table}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_checks(checks: &[Check]) -> String {
    let mut out = String::new();
    for check in checks {
        let label = match check.status {
            CheckStatus::Ok => "OK",
            CheckStatus::Warning => "WARN",
            CheckStatus::Failure => "FAIL",
            CheckStatus::Skipped => "SKIP",
        };
        out.push_str(&format!("  [{label:4}] {}: {}\n", check.name, check.detail));
        if let Some(remediation) = &check.remediation {
            out.push_str(&format!("         fix: {remediation}\n"));
        }
    }
    out
}

fn render_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let column_count = headers.len();
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|header| header.chars().count())
        .collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate().take(column_count) {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let header_cells: Vec<String> = headers.iter().map(|header| (*header).to_string()).collect();
    let mut out = String::new();
    push_row(&mut out, &header_cells, &widths);
    for row in rows {
        push_row(&mut out, row, &widths);
    }
    out
}

fn push_row(out: &mut String, cells: &[String], widths: &[usize]) {
    let last = cells.len().saturating_sub(1);
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            out.push_str("  ");
        }
        if index == last {
            out.push_str(cell);
        } else {
            out.push_str(&pad(cell, widths[index]));
        }
    }
    out.push('\n');
}

fn pad(text: &str, width: usize) -> String {
    let length = text.chars().count();
    if length >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - length))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_aligns_columns_and_omits_trailing_spaces() {
        let headers = ["A", "LONG_HEADER"];
        let rows = vec![vec!["x".to_string(), "y".to_string()]];
        let rendered = render_table(&headers, &rows);
        assert_eq!(rendered, "A  LONG_HEADER\nx  y\n");
    }

    #[test]
    fn empty_workspace_list_has_a_next_step() {
        let text = workspace_list(&[]);
        assert!(text.contains("No workspaces enrolled."));
        assert!(text.contains("workspace add"));
    }
}
