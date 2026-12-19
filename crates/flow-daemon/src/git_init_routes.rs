#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Guided Git init of a linked folder: a preview that writes nothing, then an init that runs only
//! with `confirm: true` and writes the accepted `.gitignore` before the initial commit. The
//! folder-save routes share [`refuse_unless_writable`], [`preview_folder`] and [`init_folder`].

use std::path::Path;

use axum::{Json, Router, extract::State, routing::post};
use flow_contracts::{
    ContractError, FieldValidationError, FolderAccessMode, GitInitPreview, LinkedFolder,
};
use flow_engine::propose_gitignore;
use flow_git_cas::{confirm_git_init, preview_git_init, require_git_identity};
use serde::Deserialize;

use crate::{
    error::{DaemonError, Spec002ApiError},
    folder_probe::probe_existing_folder,
    projects_routes::{find_folder_across_workspaces, resolve_folder_write},
    routes::AppState,
    workspace_stores::WorkspaceSearch,
};

#[derive(Debug, Deserialize)]
struct GitInitRequest {
    folder_id: String,
    #[serde(default)]
    confirm: Option<bool>,
    /// The proposed `.gitignore` lines the user accepted; omitted accepts the whole proposal.
    #[serde(default)]
    gitignore: Option<Vec<String>>,
}

/// `POST /folders/git-init/preview` and `POST /folders/git-init` (nested under `/api`).
pub fn git_init_router() -> Router<AppState> {
    Router::new()
        .route("/folders/git-init/preview", post(preview_route))
        .route("/folders/git-init", post(init_route))
}

fn unprocessable(field: &str, code: &str, message: String) -> Spec002ApiError {
    Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: field.to_owned(),
            code: code.to_owned(),
            message,
        }],
    )
}

fn git_error(err: ContractError) -> Spec002ApiError {
    if let ContractError::InvalidInput(message) = err {
        return unprocessable("path", "git_init_refused", message);
    }
    DaemonError::Contract(err).into()
}

/// Refuses Git init in a ReadOnly folder or one the daemon cannot write.
pub(crate) fn refuse_unless_writable(folder: &LinkedFolder) -> Result<(), Spec002ApiError> {
    if folder.access != FolderAccessMode::ReadWrite || !folder.is_writable_on_disk {
        return Err(unprocessable(
            "access",
            "folder_not_writable",
            "Cannot initialize Git in a ReadOnly or unwritable folder".to_owned(),
        ));
    }
    Ok(())
}

/// The files Git init would commit, the ignored count and the `.gitignore` proposal; writes nothing.
pub(crate) async fn preview_folder(path: &Path) -> Result<GitInitPreview, Spec002ApiError> {
    preview_git_init(path, |paths| propose_gitignore(paths, ""))
        .await
        .map_err(git_error)
}

/// Initializes Git in `folder` with the accepted part of the `.gitignore` proposal (all of it when
/// `accepted` is `None`), then probes the folder again.
pub(crate) async fn init_folder(
    folder: &mut LinkedFolder,
    accepted: Option<&[String]>,
) -> Result<(), Spec002ApiError> {
    let mut lines = preview_folder(&folder.path)
        .await?
        .proposed_gitignore
        .unwrap_or_default();
    if let Some(accepted) = accepted {
        lines.retain(|line| accepted.contains(line));
    }
    confirm_git_init(&folder.path, &lines)
        .await
        .map_err(git_error)?;
    probe_existing_folder(folder, true).await;
    Ok(())
}

fn refuse_if_repo(folder: &LinkedFolder) -> Result<(), Spec002ApiError> {
    if folder.is_git_repo == Some(true) {
        return Err(unprocessable(
            "folder_id",
            "already_git_repo",
            format!("'{}' is already a Git repository", folder.path.display()),
        ));
    }
    Ok(())
}

async fn preview_route(
    State(state): State<AppState>,
    Json(req): Json<GitInitRequest>,
) -> Result<Json<GitInitPreview>, Spec002ApiError> {
    let mut folder = match find_folder_across_workspaces(&state, &req.folder_id, false).await? {
        WorkspaceSearch::Found((_, _, folder)) => folder,
        WorkspaceSearch::NotFound | WorkspaceSearch::Unavailable(_) => {
            return Err(Spec002ApiError::not_found(format!(
                "Folder '{}' not found",
                req.folder_id
            )));
        }
    };
    probe_existing_folder(&mut folder, false).await;
    refuse_unless_writable(&folder)?;
    refuse_if_repo(&folder)?;
    Ok(Json(preview_folder(&folder.path).await?))
}

async fn init_route(
    State(state): State<AppState>,
    Json(req): Json<GitInitRequest>,
) -> Result<Json<LinkedFolder>, Spec002ApiError> {
    if req.confirm != Some(true) {
        return Err(unprocessable(
            "confirm",
            "confirm_required",
            "Git init needs explicit confirmation (confirm: true)".to_owned(),
        ));
    }
    let (_, store, existing) = resolve_folder_write(&state, None, Some(&req.folder_id)).await?;
    let mut folder = existing
        .into_iter()
        .find(|f| f.id == req.folder_id)
        .ok_or_else(|| {
            Spec002ApiError::not_found(format!("Folder '{}' not found", req.folder_id))
        })?;
    probe_existing_folder(&mut folder, true).await;
    refuse_unless_writable(&folder)?;
    refuse_if_repo(&folder)?;
    // A missing identity gets its own code, so the UI can show the `git config` commands.
    if let Err(err) = require_git_identity(&folder.path).await {
        if let ContractError::InvalidInput(message) = err {
            return Err(unprocessable("identity", "missing_git_identity", message));
        }
        return Err(DaemonError::Contract(err).into());
    }
    init_folder(&mut folder, req.gitignore.as_deref()).await?;
    store.db().upsert_linked_folder(&folder).await?;
    Ok(Json(folder))
}
