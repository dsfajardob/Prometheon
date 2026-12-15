//! An agent's picture: one image file beside its definition, never a blob store (hard
//! constraint 8). The routes of this file are merged into the API router by
//! `routes::build_router`.

use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path as AxumPath, State},
    http::{StatusCode, header},
    response::IntoResponse,
    routing::get,
};
use flow_contracts::{AgentId, AgentProfile, FieldValidationError, WorkspacePaths, now_utc_ms};
use tokio::io::AsyncWriteExt;

use crate::{
    agent_configs::{persist_global_agent_profile_file_first, validate_safe_agent_id},
    error::Spec002ApiError,
    projects_db::WorkspaceListEntry,
    projects_routes::{find_agent_location, open_project_store_for_write},
    routes::AppState,
    workspace_stores::WorkspaceSearch,
};

/// Maximum accepted avatar image size (256 KiB).
pub const MAX_AVATAR_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AvatarFormat {
    Png,
    Jpeg,
    Webp,
}

const ALL_FORMATS: [AvatarFormat; 3] = [AvatarFormat::Png, AvatarFormat::Jpeg, AvatarFormat::Webp];

impl AvatarFormat {
    const fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    const fn content_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }

    fn detect(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else {
            None
        }
    }

    fn from_file_name(name: &str) -> Option<Self> {
        match Path::new(name).extension().and_then(|ext| ext.to_str()) {
            Some("png") => Some(Self::Png),
            Some("jpg") => Some(Self::Jpeg),
            Some("webp") => Some(Self::Webp),
            _ => None,
        }
    }
}

/// The sub-router of the avatar routes (nested under `/api`).
pub fn avatar_router() -> Router<AppState> {
    Router::new().route(
        "/agents/{id}/avatar",
        get(get_agent_avatar)
            .post(upload_agent_avatar)
            .delete(delete_agent_avatar),
    )
}

fn avatar_path(
    data_dir: &Path,
    workspace_root: Option<&Path>,
    agent_id: &AgentId,
    format: AvatarFormat,
) -> std::io::Result<PathBuf> {
    let safe_id = validate_safe_agent_id(agent_id)?;
    let ext = format.ext();
    match workspace_root {
        Some(root) => WorkspacePaths::of(root)
            .agent_avatar_file(agent_id, ext)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, safe_id)),
        None => Ok(data_dir
            .join("agents")
            .join(format!("{safe_id}.avatar.{ext}"))),
    }
}

async fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("avatar");
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::new_v4()));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .await?;
    file.write_all(bytes).await?;
    file.sync_all().await?;
    drop(file);
    if let Err(err) = tokio::fs::rename(&tmp, path).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(err);
    }
    Ok(())
}

async fn remove_avatar_files_except(
    data_dir: &Path,
    workspace_root: Option<&Path>,
    agent_id: &AgentId,
    keep: Option<AvatarFormat>,
) -> std::io::Result<()> {
    for fmt in ALL_FORMATS {
        if keep == Some(fmt) {
            continue;
        }
        let path = avatar_path(data_dir, workspace_root, agent_id, fmt)?;
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Removes any avatar image file stored beside the agent's definition (global or project).
pub(crate) async fn remove_agent_avatar_files(
    data_dir: &Path,
    workspace_root: Option<&Path>,
    agent_id: &AgentId,
) -> std::io::Result<()> {
    remove_avatar_files_except(data_dir, workspace_root, agent_id, None).await
}

async fn persist_avatar_metadata(
    state: &AppState,
    entry_opt: Option<&WorkspaceListEntry>,
    updated: &AgentProfile,
) -> Result<AgentProfile, Spec002ApiError> {
    let missing = || Spec002ApiError::not_found(format!("Agent '{}' not found", updated.id));
    match entry_opt {
        Some(entry) => {
            let store = open_project_store_for_write(state, &entry.root_path).await?;
            store.db().update_agent(updated).await?.ok_or_else(missing)
        }
        None => {
            if let Some(Some(hash)) = state.db.list_agent_hashes().await?.get(updated.id.as_str()) {
                state
                    .db
                    .update_agent_with_hash(updated, hash)
                    .await?
                    .ok_or_else(missing)
            } else {
                persist_global_agent_profile_file_first(
                    &state.db,
                    &state.data_dir,
                    updated,
                    state.harness_registry.as_ref(),
                    true,
                )
                .await
            }
        }
    }
}

fn avatar_field_error(status: StatusCode, code: &str, message: String) -> Spec002ApiError {
    Spec002ApiError::new(
        status,
        message.clone(),
        vec![FieldValidationError {
            field: "avatar".to_owned(),
            code: code.to_owned(),
            message,
        }],
    )
}

async fn upload_agent_avatar(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Body,
) -> Result<Json<AgentProfile>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let bytes = to_bytes(body, MAX_AVATAR_BYTES).await.map_err(|_| {
        avatar_field_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!("Avatar image must be at most {MAX_AVATAR_BYTES} bytes."),
        )
    })?;
    let Some(format) = AvatarFormat::detect(&bytes) else {
        return Err(avatar_field_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported_image",
            "Avatar must be a valid PNG, JPEG, or WebP image.".to_owned(),
        ));
    };

    let ws_root = entry_opt.as_ref().map(|e| e.root_path.as_path());
    let dest = avatar_path(&state.data_dir, ws_root, &existing.id, format).map_err(|err| {
        Spec002ApiError::internal(format!("Failed to resolve avatar path: {err}"))
    })?;
    atomic_write_bytes(&dest, &bytes)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to write avatar file: {err}")))?;
    remove_avatar_files_except(&state.data_dir, ws_root, &existing.id, Some(format))
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to clean up avatar: {err}")))?;

    let mut ui_meta = existing.ui_meta.unwrap_or_default();
    ui_meta.avatar_file = Some(format!("{}.avatar.{}", existing.id.as_str(), format.ext()));
    let updated = AgentProfile {
        ui_meta: Some(ui_meta),
        updated_at_utc_ms: now_utc_ms().max(existing.updated_at_utc_ms.saturating_add(1)),
        ..existing
    };
    Ok(Json(
        persist_avatar_metadata(&state, entry_opt.as_ref(), &updated).await?,
    ))
}

async fn get_agent_avatar(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<impl IntoResponse, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let WorkspaceSearch::Found((entry_opt, agent)) =
        find_agent_location(&state, &agent_id, false).await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    let ws_root = entry_opt.as_ref().map(|e| e.root_path.as_path());
    let formats: &[AvatarFormat] = match agent
        .ui_meta
        .as_ref()
        .and_then(|m| m.avatar_file.as_deref())
        .and_then(AvatarFormat::from_file_name)
    {
        Some(AvatarFormat::Png) => &[AvatarFormat::Png],
        Some(AvatarFormat::Jpeg) => &[AvatarFormat::Jpeg],
        Some(AvatarFormat::Webp) => &[AvatarFormat::Webp],
        None => &ALL_FORMATS,
    };
    for &fmt in formats {
        let Ok(path) = avatar_path(&state.data_dir, ws_root, &agent.id, fmt) else {
            continue;
        };
        match tokio::fs::read(&path).await {
            Ok(bytes) => {
                return Ok((
                    StatusCode::OK,
                    [
                        (header::CONTENT_TYPE, fmt.content_type()),
                        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    ],
                    bytes,
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(Spec002ApiError::internal(format!(
                    "Failed to read avatar: {err}"
                )));
            }
        }
    }
    Err(Spec002ApiError::not_found(format!(
        "Avatar for agent '{agent_id}' not found"
    )))
}

async fn delete_agent_avatar(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let ws_root = entry_opt.as_ref().map(|e| e.root_path.as_path());
    remove_agent_avatar_files(&state.data_dir, ws_root, &existing.id)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to delete avatar: {err}")))?;

    if let Some(mut ui_meta) = existing.ui_meta.clone()
        && ui_meta.avatar_file.is_some()
    {
        ui_meta.avatar_file = None;
        let updated = AgentProfile {
            ui_meta: Some(ui_meta),
            updated_at_utc_ms: now_utc_ms().max(existing.updated_at_utc_ms.saturating_add(1)),
            ..existing
        };
        let _ = persist_avatar_metadata(&state, entry_opt.as_ref(), &updated).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
