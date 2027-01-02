use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    BrowseDirectoryResponse, CheckDirectoryRequest, CheckDirectoryResponse, CreateDirectoryRequest,
    FieldValidationError, FsDirectoryEntry, FsFileEntry, FsShortcut,
};
use serde::Deserialize;

use crate::{
    error::Spec002ApiError,
    folder_probe::{
        detect_git_branch_in_dir, detect_git_repo_readonly, init_empty_git_repo,
        inspect_folder_for_field, inspect_folder_readonly_for_field, is_path_writable_readonly,
    },
    routes::AppState,
};

const MAX_DIRECTORY_ENTRIES: usize = 500;

#[derive(Debug, Deserialize)]
struct BrowseDirectoryQuery {
    path: Option<String>,
    include_hidden: Option<bool>,
    /// Also list the folder's files (a file picker).
    include_files: Option<bool>,
}

/// Builds the sub-router for host filesystem folder browsing (nested under `/api`).
pub fn fs_browse_router() -> Router<AppState> {
    Router::new()
        .route("/fs/browse", get(browse_directory))
        .route("/fs/check", post(check_directory))
        .route("/fs/mkdir", post(create_directory))
}

/// The user's home folder, as the platform knows it.
fn home_directory(state: &AppState) -> Option<PathBuf> {
    state.platform().services().home_dir()
}

fn default_browse_path(home: Option<PathBuf>) -> Result<PathBuf, Spec002ApiError> {
    if let Some(home) = home
        && home.exists()
    {
        return Ok(home);
    }

    std::env::current_dir().map_err(|err| {
        Spec002ApiError::unprocessable(
            "Unable to determine a default directory",
            vec![FieldValidationError {
                field: "path".to_owned(),
                code: "invalid_directory".to_owned(),
                message: format!("Cannot resolve default directory: {err}"),
            }],
        )
    })
}

async fn collect_shortcuts(home: Option<PathBuf>) -> Vec<FsShortcut> {
    let mut candidates: Vec<(&str, PathBuf)> = Vec::with_capacity(5);
    if let Some(home) = home {
        candidates.push(("Home", home.clone()));
        candidates.push(("Documents", home.join("Documents")));
        candidates.push(("Desktop", home.join("Desktop")));
        candidates.push(("Projects", home.join("Projects")));
    }
    if let Ok(workspace) = std::env::current_dir() {
        candidates.push(("Workspace", workspace));
    }

    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut shortcuts = Vec::new();

    for (label, candidate) in candidates {
        let Ok(canonical) = tokio::fs::canonicalize(&candidate).await else {
            continue;
        };
        let Ok(meta) = tokio::fs::metadata(&canonical).await else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        if seen_paths.insert(canonical.clone()) {
            shortcuts.push(FsShortcut {
                label: label.to_owned(),
                path: canonical,
            });
        }
    }

    shortcuts
}

async fn browse_directory_impl(
    target_path: &Path,
    include_hidden: bool,
    include_files: bool,
    home: Option<PathBuf>,
) -> Result<BrowseDirectoryResponse, Spec002ApiError> {
    let inspected = inspect_folder_readonly_for_field(target_path, "path")
        .await
        .map_err(|err| Spec002ApiError::unprocessable("Invalid directory path", vec![err]))?;

    let current_path = inspected.canonical_path;
    let parent_path = current_path
        .parent()
        .filter(|parent| *parent != current_path.as_path())
        .map(Path::to_path_buf);

    let is_writable_on_disk = inspected.is_writable_on_disk;
    let git_branch = inspected.git_branch;
    let shortcuts = collect_shortcuts(home).await;

    let mut read_dir = tokio::fs::read_dir(&current_path).await.map_err(|err| {
        Spec002ApiError::unprocessable(
            "Unable to read directory entries",
            vec![FieldValidationError {
                field: "path".to_owned(),
                code: "invalid_directory".to_owned(),
                message: format!("Cannot read directory '{}': {err}", current_path.display()),
            }],
        )
    })?;

    let mut entries = Vec::new();
    let mut files = Vec::new();
    while let Ok(Some(entry)) = read_dir.next_entry().await {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_hidden = name.starts_with('.');
        if is_hidden && !include_hidden {
            continue;
        }

        let entry_path = entry.path();
        let Ok(meta) = tokio::fs::metadata(&entry_path).await else {
            continue;
        };
        if meta.is_file() && include_files {
            files.push(FsFileEntry {
                name,
                path: entry_path,
                is_hidden,
            });
            continue;
        }
        if !meta.is_dir() {
            continue;
        }

        let entry_writable = is_path_writable_readonly(&entry_path, &meta);
        let entry_branch = detect_git_branch_in_dir(&entry_path).await;

        entries.push(FsDirectoryEntry {
            name,
            path: entry_path,
            is_writable_on_disk: entry_writable,
            git_branch: entry_branch,
            is_hidden,
        });
    }

    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    entries.truncate(MAX_DIRECTORY_ENTRIES);
    files.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    files.truncate(MAX_DIRECTORY_ENTRIES);

    Ok(BrowseDirectoryResponse {
        current_path,
        parent_path,
        is_writable_on_disk,
        git_branch,
        shortcuts,
        entries,
        files: include_files.then_some(files),
    })
}

async fn browse_directory(
    State(state): State<AppState>,
    Query(query): Query<BrowseDirectoryQuery>,
) -> Result<Json<BrowseDirectoryResponse>, Spec002ApiError> {
    let home = home_directory(&state);
    let target_path = match query
        .path
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => PathBuf::from(raw),
        None => default_browse_path(home.clone())?,
    };

    let hidden = query.include_hidden.unwrap_or(false);
    let with_files = query.include_files.unwrap_or(false);
    let response = browse_directory_impl(&target_path, hidden, with_files, home).await?;
    Ok(Json(response))
}

async fn check_directory(
    Json(req): Json<CheckDirectoryRequest>,
) -> Result<Json<CheckDirectoryResponse>, Spec002ApiError> {
    let inspected = inspect_folder_for_field(&req.path, "path")
        .await
        .map_err(|err| Spec002ApiError::unprocessable("Invalid directory path", vec![err]))?;

    Ok(Json(CheckDirectoryResponse {
        canonical_path: inspected.canonical_path,
        is_writable_on_disk: inspected.is_writable_on_disk,
        git_branch: inspected.git_branch,
    }))
}

fn validate_new_directory_name(raw_name: &str) -> Result<String, FieldValidationError> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err(FieldValidationError {
            field: "name".to_owned(),
            code: "required".to_owned(),
            message: "Directory name is required".to_owned(),
        });
    }

    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(FieldValidationError {
            field: "name".to_owned(),
            code: "invalid_directory_name".to_owned(),
            message: "Directory name must be a single valid folder name without path separators"
                .to_owned(),
        });
    }

    Ok(trimmed.to_owned())
}

async fn create_directory(
    State(state): State<AppState>,
    Json(req): Json<CreateDirectoryRequest>,
) -> Result<(StatusCode, Json<BrowseDirectoryResponse>), Spec002ApiError> {
    let mut errors = Vec::new();

    let validated_name = match validate_new_directory_name(&req.name) {
        Ok(name) => Some(name),
        Err(err) => {
            errors.push(err);
            None
        }
    };

    let parent_inspected = match inspect_folder_for_field(&req.parent_path, "parent_path").await {
        Ok(inspected) => {
            if !inspected.is_writable_on_disk {
                errors.push(FieldValidationError {
                    field: "parent_path".to_owned(),
                    code: "folder_not_writable".to_owned(),
                    message: format!(
                        "Parent directory '{}' is not writable on disk",
                        inspected.canonical_path.display()
                    ),
                });
            }
            Some(inspected)
        }
        Err(err) => {
            errors.push(err);
            None
        }
    };

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Directory creation validation failed",
            errors,
        ));
    }

    let (Some(dir_name), Some(parent)) = (validated_name, parent_inspected) else {
        return Err(Spec002ApiError::internal(
            "Directory validation did not produce expected values",
        ));
    };

    let target_dir = parent.canonical_path.join(&dir_name);
    if let Ok(existing_meta) = tokio::fs::symlink_metadata(&target_dir).await
        && !existing_meta.is_dir()
    {
        return Err(Spec002ApiError::conflict(
            format!("A non-directory file named '{dir_name}' already exists"),
            vec![FieldValidationError {
                field: "name".to_owned(),
                code: "already_exists".to_owned(),
                message: format!(
                    "Path '{}' already exists and is not a directory",
                    target_dir.display()
                ),
            }],
        ));
    }

    if let Err(err) = tokio::fs::create_dir_all(&target_dir).await {
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(Spec002ApiError::conflict(
                format!("Path '{}' already exists", target_dir.display()),
                vec![FieldValidationError {
                    field: "name".to_owned(),
                    code: "already_exists".to_owned(),
                    message: format!("Cannot create directory '{}': {err}", target_dir.display()),
                }],
            ));
        }
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            return Err(Spec002ApiError::unprocessable(
                "Parent directory is not writable",
                vec![FieldValidationError {
                    field: "parent_path".to_owned(),
                    code: "folder_not_writable".to_owned(),
                    message: format!("Cannot create directory '{}': {err}", target_dir.display()),
                }],
            ));
        }
        return Err(Spec002ApiError::internal(format!(
            "Failed to create directory '{}': {err}",
            target_dir.display()
        )));
    }

    if req.init_git == Some(true) && !detect_git_repo_readonly(&parent.canonical_path) {
        let _ = init_empty_git_repo(&target_dir, state.workspaces.identity_env()).await;
    }

    let response = browse_directory_impl(&target_dir, false, false, home_directory(&state)).await?;
    Ok((StatusCode::CREATED, Json(response)))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use crate::folder_probe::parse_git_head_content;

    use super::*;

    #[test]
    fn parse_git_head_extracts_branch_and_detached_hash() {
        assert_eq!(
            parse_git_head_content("ref: refs/heads/main\n"),
            Some("main".to_owned())
        );
        assert_eq!(
            parse_git_head_content("ref: refs/heads/feat/spec-003\n"),
            Some("feat/spec-003".to_owned())
        );
        assert_eq!(
            parse_git_head_content("a1b2c3d4e5f67890\n"),
            Some("a1b2c3d".to_owned())
        );
        assert_eq!(parse_git_head_content("   \n"), None);
    }

    #[test]
    fn validate_new_directory_name_rejects_invalid_names() {
        assert_eq!(
            validate_new_directory_name("  my-project  "),
            Ok("my-project".to_owned())
        );
        for bad in ["", "   ", ".", "..", "a/b", "a\\b", "bad\0name"] {
            assert!(
                validate_new_directory_name(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[tokio::test]
    async fn detect_git_branch_fast_handles_dot_git_dir_and_worktree_file()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;

        let repo_dir = tmp.path().join("repo");
        tokio::fs::create_dir_all(repo_dir.join(".git")).await?;
        tokio::fs::write(repo_dir.join(".git/HEAD"), "ref: refs/heads/feat/neon\n").await?;
        assert_eq!(
            detect_git_branch_in_dir(&repo_dir).await,
            Some("feat/neon".to_owned())
        );

        let worktree_gitdir = tmp.path().join("real-gitdir");
        tokio::fs::create_dir_all(&worktree_gitdir).await?;
        tokio::fs::write(worktree_gitdir.join("HEAD"), "deadbeefcafebabe\n").await?;

        let wt_dir = tmp.path().join("worktree");
        tokio::fs::create_dir_all(&wt_dir).await?;
        tokio::fs::write(
            wt_dir.join(".git"),
            format!("gitdir: {}\n", worktree_gitdir.display()),
        )
        .await?;
        assert_eq!(
            detect_git_branch_in_dir(&wt_dir).await,
            Some("deadbee".to_owned())
        );

        let plain_dir = tmp.path().join("plain");
        tokio::fs::create_dir_all(&plain_dir).await?;
        assert_eq!(detect_git_branch_in_dir(&plain_dir).await, None);

        Ok(())
    }
}
