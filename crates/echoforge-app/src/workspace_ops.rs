//! Workspace enrollment and lifecycle operations (WP-002, WP-003).
//!
//! Every command here operates only on ECHOFORGE's database. The enrolled
//! directory is inspected for canonicalisation and safety checks at
//! enrollment and is never modified.

use crate::context::App;
use crate::error::AppError;
use crate::paths::home_dir;
use echoforge_core::{
    normalize_name_key, validate_workspace_name, ObservationScope, Timestamp, Workspace,
    WorkspaceId, WorkspacePath,
};
use echoforge_storage::{ForgetOutcome, StorageError, WorkspaceRepository};
use std::path::Path;

/// Resolve a workspace reference.
///
/// Resolution order:
/// 1. exact workspace ID (`ws_` + 32 hex)
/// 2. exact display name (trimmed, Unicode NFC, case-insensitive)
/// 3. unambiguous ID prefix (must start with `ws_`)
///
/// Not found is exit code 3; an ambiguous prefix lists every match.
pub fn resolve_workspace(list: &[Workspace], reference: &str) -> Result<Workspace, AppError> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err(AppError::WorkspaceNotFound {
            reference: reference.to_string(),
        });
    }

    if let Ok(id) = WorkspaceId::parse(reference) {
        if let Some(workspace) = list.iter().find(|workspace| workspace.id == id) {
            return Ok(workspace.clone());
        }
    }

    let name_key = normalize_name_key(reference);
    if let Some(workspace) = list
        .iter()
        .find(|workspace| normalize_name_key(&workspace.name) == name_key)
    {
        return Ok(workspace.clone());
    }

    if reference.starts_with("ws_") {
        let lowered = reference.to_ascii_lowercase();
        let matches: Vec<&Workspace> = list
            .iter()
            .filter(|workspace| workspace.id.as_str().starts_with(&lowered))
            .collect();
        match matches.len() {
            0 => {}
            1 => return Ok(matches[0].clone()),
            _ => {
                let description = matches
                    .iter()
                    .map(|workspace| format!("{} ({})", workspace.id, workspace.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(AppError::AmbiguousWorkspace {
                    reference: reference.to_string(),
                    matches: description,
                });
            }
        }
    }

    Err(AppError::WorkspaceNotFound {
        reference: reference.to_string(),
    })
}

/// Enroll a directory. Requires explicit consent; content hashing is a
/// separate opt-in.
pub async fn add_workspace(
    app: &App,
    path: &Path,
    name: &str,
    consent: bool,
    content_hash_opt_in: bool,
) -> Result<Workspace, AppError> {
    if !consent {
        return Err(AppError::ConsentRequired);
    }
    let name = validate_workspace_name(name)?;
    let home = home_dir()?;
    let workspace_path = WorkspacePath::from_existing(path, &home)?;

    let repo = WorkspaceRepository::new(&app.db);
    if let Some(existing) = repo.find_by_path_key(workspace_path.identity_key()).await? {
        return Err(AppError::Storage(StorageError::DuplicatePath {
            existing_id: existing.id.to_string(),
            existing_name: existing.name,
        }));
    }
    if let Some(existing) = repo.find_by_name_key(&normalize_name_key(&name)).await? {
        return Err(AppError::Storage(StorageError::DuplicateName {
            name,
            existing_id: existing.id.to_string(),
        }));
    }

    let workspace = Workspace::enroll(
        WorkspaceId::generate(),
        name,
        workspace_path,
        ObservationScope::enrolled(content_hash_opt_in),
        Timestamp::now(),
    );
    repo.insert(&workspace).await?;
    Ok(workspace)
}

/// List all enrolled workspaces (oldest enrollment first).
pub async fn list_workspaces(app: &App) -> Result<Vec<Workspace>, AppError> {
    let repo = WorkspaceRepository::new(&app.db);
    Ok(repo.list().await?)
}

/// Resolve a reference and return the workspace record.
pub async fn get_workspace(app: &App, reference: &str) -> Result<Workspace, AppError> {
    let list = list_workspaces(app).await?;
    resolve_workspace(&list, reference)
}

/// Pause (`pause = true`) or resume a workspace.
pub async fn set_paused(app: &App, reference: &str, pause: bool) -> Result<Workspace, AppError> {
    let repo = WorkspaceRepository::new(&app.db);
    let mut workspace = get_workspace(app, reference).await?;
    let expected = workspace.status;
    let now = Timestamp::now();
    if pause {
        workspace.pause(now)?;
    } else {
        workspace.resume(now)?;
    }
    if !repo.update_status(&workspace, expected).await? {
        return Err(AppError::Conflict);
    }
    Ok(workspace)
}

/// Forget a workspace: remove its ECHOFORGE records only.
///
/// Requires `confirm = true` (the CLI's `--confirm` flag). Files inside the
/// enrolled directory are never touched.
pub async fn forget_workspace(
    app: &App,
    reference: &str,
    confirm: bool,
) -> Result<ForgetOutcome, AppError> {
    if !confirm {
        return Err(AppError::ConfirmationRequired {
            action: "forget a workspace",
        });
    }
    let workspace = get_workspace(app, reference).await?;
    let repo = WorkspaceRepository::new(&app.db);
    repo.forget(&workspace.id)
        .await?
        .ok_or_else(|| AppError::WorkspaceNotFound {
            reference: reference.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use echoforge_core::WorkspaceStatus;
    use std::path::PathBuf;

    fn workspace(name: &str, synthetic_path: &str) -> Workspace {
        let path = WorkspacePath::from_stored(
            PathBuf::from(synthetic_path),
            PathBuf::from(synthetic_path),
            synthetic_path.to_lowercase(),
        );
        Workspace::enroll(
            WorkspaceId::generate(),
            name.to_string(),
            path,
            ObservationScope::default(),
            Timestamp::parse("2026-12-18T00:00:00Z").unwrap(),
        )
    }

    #[test]
    fn resolves_by_full_id_name_and_unique_prefix() {
        let alpha = workspace("Alpha", "/synthetic/alpha");
        let beta = workspace("Beta", "/synthetic/beta");
        let list = vec![alpha.clone(), beta.clone()];

        assert_eq!(
            resolve_workspace(&list, alpha.id.as_ref()).unwrap().id,
            alpha.id
        );
        assert_eq!(resolve_workspace(&list, "  ALPHA ").unwrap().id, alpha.id);
        assert_eq!(
            resolve_workspace(&list, "Beta").unwrap().id,
            beta.id,
            "name lookup is case-insensitive"
        );

        let common = alpha
            .id
            .as_str()
            .chars()
            .zip(beta.id.as_str().chars())
            .take_while(|(a, b)| a == b)
            .count();
        let prefix = &alpha.id.as_str()[..=common];
        assert!(prefix.len() > "ws_".len());
        assert_eq!(resolve_workspace(&list, prefix).unwrap().id, alpha.id);
    }

    #[test]
    fn ambiguous_prefix_lists_matches_and_unknown_is_not_found() {
        let alpha = workspace("Alpha", "/synthetic/alpha");
        let beta = workspace("Beta", "/synthetic/beta");
        let list = vec![alpha.clone(), beta.clone()];

        let err = resolve_workspace(&list, "ws_").unwrap_err();
        let text = err.to_string();
        assert!(matches!(err, AppError::AmbiguousWorkspace { .. }), "{text}");
        assert!(
            text.contains(alpha.id.as_str()) && text.contains(beta.id.as_str()),
            "{text}"
        );

        let err = resolve_workspace(&list, "gamma").unwrap_err();
        assert!(matches!(err, AppError::WorkspaceNotFound { .. }), "{err}");
        assert_eq!(err.exit_code(), 3);

        let err = resolve_workspace(&list, "   ").unwrap_err();
        assert!(matches!(err, AppError::WorkspaceNotFound { .. }), "{err}");
    }

    #[test]
    fn resolved_workspace_keeps_its_status_and_scope() {
        let alpha = workspace("Alpha", "/synthetic/alpha");
        assert_eq!(alpha.status, WorkspaceStatus::Active);
        let resolved = resolve_workspace(std::slice::from_ref(&alpha), alpha.id.as_ref()).unwrap();
        assert_eq!(resolved, alpha);
        assert_eq!(resolved.scope, ObservationScope::default());
    }
}
