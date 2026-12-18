//! Workspace exclusion rules and dry-run previews (WP-009).
//!
//! Effective ignore rules combine, in priority order: explicit workspace
//! rules (this module and the `workspace exclude` commands), the read-only
//! workspace file `.echoforgeignore`, safe built-in generated-directory names
//! (config toggle `builtin_excludes_enabled`), and internal exclusions for
//! `.echoforgeignore` and the ECHOFORGE data directory when it is inside the
//! workspace. Dry-run never writes anything and never reads file content.

use crate::context::App;
use crate::error::AppError;
use crate::workspace_ops::get_workspace;
use echoforge_core::{Timestamp, Workspace};
use echoforge_observer::ignore::{read_ignore_file, IgnoreFileContent};
use echoforge_observer::{
    scan_workspace, validate_pattern, CapturePolicy, ExcludedItem, IgnoreRuleSet, ScanLimits,
};
use echoforge_storage::{ExcludeRepository, ExcludeRule, StorageError};
use serde::Serialize;
use std::path::Path;

/// Relative path of the ECHOFORGE data directory when it lives strictly
/// inside the workspace. The data directory is excluded from observation so
/// the stored history never observes its own database files.
pub fn internal_data_dir(workspace: &Workspace, data_dir: &Path) -> Option<String> {
    let workspace_root = workspace.path.canonical();
    let workspace_canon =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let data_canon = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    if data_canon == workspace_canon {
        return None;
    }
    let relative = data_canon.strip_prefix(&workspace_canon).ok()?;
    let text = relative.to_string_lossy().replace('\\', "/");
    let trimmed = text.trim_matches('/').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Effective rules plus the raw ignore-file read result.
#[derive(Debug, Clone)]
pub struct BuiltRules {
    pub rules: IgnoreRuleSet,
    pub ignore_file: IgnoreFileContent,
    pub warnings: Vec<String>,
    pub internal_dir: Option<String>,
}

/// Load stored rules, `.echoforgeignore`, built-ins and internal exclusions.
/// When `extra` is given it is appended after stored workspace rules (used by
/// dry-run to preview a candidate rule with correct priority).
pub async fn load_ignore_rules(
    app: &App,
    workspace: &Workspace,
    extra: Option<&str>,
) -> Result<BuiltRules, AppError> {
    let stored = ExcludeRepository::new(&app.db).list(&workspace.id).await?;
    let mut patterns: Vec<String> = stored.iter().map(|rule| rule.pattern.clone()).collect();
    if let Some(extra) = extra {
        patterns.push(extra.to_string());
    }
    let ignore_file = read_ignore_file(workspace.path.canonical());
    let internal_dir = internal_data_dir(workspace, &app.data_dir.path);
    let rules = IgnoreRuleSet::build(
        app.config.builtin_excludes_enabled,
        &patterns,
        ignore_file.raw.as_deref(),
        internal_dir.clone(),
    );
    let mut warnings = ignore_file.warnings.clone();
    warnings.extend(rules.warnings().iter().cloned());
    Ok(BuiltRules {
        rules,
        ignore_file,
        warnings,
        internal_dir,
    })
}

/// Summary of the read-only `.echoforgeignore` file.
#[derive(Debug, Clone, Serialize)]
pub struct IgnoreFileSummary {
    pub exists: bool,
    pub rules: Vec<String>,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

/// Result of `workspace exclude list`.
#[derive(Debug, Clone, Serialize)]
pub struct ExcludeListOutcome {
    pub workspace_id: String,
    pub workspace_name: String,
    pub workspace_rules: Vec<ExcludeRule>,
    pub ignore_file: IgnoreFileSummary,
    pub builtin_excludes_enabled: bool,
    pub builtin_rules: Vec<String>,
    pub internal_exclusions: Vec<String>,
    pub warnings: Vec<String>,
}

/// Preview shown by a dry-run add.
#[derive(Debug, Clone, Serialize)]
pub struct ExcludeDryRunOutcome {
    pub workspace_id: String,
    pub workspace_name: String,
    pub pattern: String,
    pub would_exclude: Vec<ExcludedItem>,
    pub would_exclude_total: u64,
    pub excluded_list_truncated: bool,
    pub scanned_entries: u64,
    pub scan_complete: bool,
    pub limit_hit: Option<String>,
    pub inaccessible_count: usize,
    pub hash_skipped_large: u64,
    pub warnings: Vec<String>,
}

/// Result of `workspace exclude add` (with or without `--dry-run`).
#[derive(Debug, Clone, Serialize)]
pub struct ExcludeAddOutcome {
    pub workspace_id: String,
    pub workspace_name: String,
    pub pattern: String,
    pub dry_run: bool,
    pub persisted: bool,
    pub created_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<ExcludeDryRunOutcome>,
}

/// Result of `workspace exclude remove`.
#[derive(Debug, Clone, Serialize)]
pub struct ExcludeRemoveOutcome {
    pub workspace_id: String,
    pub workspace_name: String,
    pub pattern: String,
    pub removed: bool,
}

/// List effective exclusions and where each comes from.
pub async fn list_excludes(app: &App, reference: &str) -> Result<ExcludeListOutcome, AppError> {
    let workspace = get_workspace(app, reference).await?;
    let stored = ExcludeRepository::new(&app.db).list(&workspace.id).await?;
    let built = load_ignore_rules(app, &workspace, None).await?;
    let mut internal_exclusions = vec![echoforge_observer::IGNORE_FILE_NAME.to_string()];
    if let Some(dir) = &built.internal_dir {
        internal_exclusions.push(format!("{dir}/"));
    }
    Ok(ExcludeListOutcome {
        workspace_id: workspace.id.to_string(),
        workspace_name: workspace.name,
        workspace_rules: stored,
        ignore_file: IgnoreFileSummary {
            exists: built.ignore_file.exists,
            rules: built.rules.ignore_file_rules().to_vec(),
            truncated: built.ignore_file.truncated,
            warnings: built.ignore_file.warnings.clone(),
        },
        builtin_excludes_enabled: app.config.builtin_excludes_enabled,
        builtin_rules: built.rules.builtin_patterns().to_vec(),
        internal_exclusions,
        warnings: built.warnings,
    })
}

/// Add an exclusion rule, or preview its effect with `dry_run = true`.
///
/// Dry-run scans the workspace read-only with metadata and content hashing
/// off, shows excluded items with the deciding rule, and persists nothing.
pub async fn add_exclude(
    app: &App,
    reference: &str,
    raw_pattern: &str,
    dry_run: bool,
) -> Result<ExcludeAddOutcome, AppError> {
    let workspace = get_workspace(app, reference).await?;
    let pattern =
        validate_pattern(raw_pattern).map_err(|reason| AppError::InvalidExcludePattern {
            pattern: raw_pattern.trim().to_string(),
            reason,
        })?;
    let stored = ExcludeRepository::new(&app.db).list(&workspace.id).await?;
    if stored.iter().any(|rule| rule.pattern == pattern) {
        return Err(AppError::DuplicateExcludeRule { pattern });
    }
    if dry_run {
        let built = load_ignore_rules(app, &workspace, Some(&pattern)).await?;
        let scan = scan_workspace(
            workspace.path.canonical(),
            &built.rules,
            CapturePolicy {
                metadata: false,
                content_hash: false,
            },
            &ScanLimits::default(),
            true,
        )?;
        let preview = ExcludeDryRunOutcome {
            workspace_id: workspace.id.to_string(),
            workspace_name: workspace.name.clone(),
            pattern: pattern.clone(),
            would_exclude: scan.excluded_items,
            would_exclude_total: scan.excluded_count,
            excluded_list_truncated: scan.excluded_items_truncated,
            scanned_entries: scan.scanned_entries,
            scan_complete: scan.complete,
            limit_hit: scan.limit_hit.map(|limit| limit.as_str().to_string()),
            inaccessible_count: scan.inaccessible.len(),
            hash_skipped_large: scan.hash_skipped_large,
            warnings: built.warnings,
        };
        return Ok(ExcludeAddOutcome {
            workspace_id: workspace.id.to_string(),
            workspace_name: workspace.name,
            pattern,
            dry_run: true,
            persisted: false,
            created_at: None,
            preview: Some(preview),
        });
    }
    let now = Timestamp::now();
    match ExcludeRepository::new(&app.db)
        .add(&workspace.id, &pattern, now)
        .await
    {
        Ok(()) => {}
        Err(StorageError::DuplicateExcludeRule { .. }) => {
            return Err(AppError::DuplicateExcludeRule { pattern })
        }
        Err(other) => return Err(other.into()),
    }
    Ok(ExcludeAddOutcome {
        workspace_id: workspace.id.to_string(),
        workspace_name: workspace.name,
        pattern,
        dry_run: false,
        persisted: true,
        created_at: Some(now),
        preview: None,
    })
}

/// Remove one stored workspace exclusion rule.
pub async fn remove_exclude(
    app: &App,
    reference: &str,
    raw_pattern: &str,
) -> Result<ExcludeRemoveOutcome, AppError> {
    let workspace = get_workspace(app, reference).await?;
    let pattern =
        validate_pattern(raw_pattern).map_err(|reason| AppError::InvalidExcludePattern {
            pattern: raw_pattern.trim().to_string(),
            reason,
        })?;
    let removed = ExcludeRepository::new(&app.db)
        .remove(&workspace.id, &pattern)
        .await?;
    if !removed {
        return Err(AppError::ExcludeRuleNotFound {
            workspace: workspace.name,
            pattern,
        });
    }
    Ok(ExcludeRemoveOutcome {
        workspace_id: workspace.id.to_string(),
        workspace_name: workspace.name,
        pattern,
        removed: true,
    })
}
