#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `POST /api/assets?project_id=<id>[&name=<file name>]`: a picture the person pastes or picks
//! (a screenshot, an agent's picture), stored in that project's workspace CAS (hard
//! constraint 8). Only PNG, JPEG and WebP are taken, known by their first bytes and never by a
//! name or a content type; SVG is refused because it can carry script. `GET /api/assets/{hash}`
//! serves it back sandboxed.

use std::path::Path;

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Query, State},
    http::StatusCode,
    routing::post,
};
use flow_contracts::{AssetHandle, AssetStore, FieldValidationError, NodeId, ProjectId};
use flow_engine::{asset_probe::probe_file_type, session_engine::change_sets::is_direction_mark};
use serde::{Deserialize, Serialize};

use crate::{
    error::{DaemonError, Spec002ApiError},
    projects_routes::open_project_store_for_write,
    routes::AppState,
    secret_scan::ensure_no_secret,
};

/// The largest picture an upload takes (10 MiB): a full-screen screenshot fits.
pub const MAX_ASSET_UPLOAD_BYTES: u64 = 10 * 1024 * 1024;

/// The producer an uploaded picture is recorded under.
const UPLOAD_PRODUCER: &str = "upload";

/// The pictures an upload may be, by the type its first bytes name.
const UPLOAD_MIMES: [&str; 3] = ["image/png", "image/jpeg", "image/webp"];

#[derive(Debug, Deserialize, Serialize)]
struct UploadQuery {
    /// Optional here so that a request without one answers the JSON error shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

/// The sub-router of the upload route (nested under `/api`).
pub fn asset_upload_router() -> Router<AppState> {
    Router::new().route("/assets", post(upload_asset))
}

fn refused(status: StatusCode, code: &str, message: String) -> Spec002ApiError {
    let field = FieldValidationError {
        field: "file".to_owned(),
        code: code.to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::new(status, message, vec![field])
}

async fn upload_asset(
    State(state): State<AppState>,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> Result<(StatusCode, Json<AssetHandle>), Spec002ApiError> {
    ensure_no_secret(&query)?;
    let Some(project_id) = query.project_id.filter(|id| !id.trim().is_empty()) else {
        let message = "Say which project the picture is for (project_id).".to_owned();
        let field = FieldValidationError {
            field: "project_id".to_owned(),
            code: "missing_project_id".to_owned(),
            message: message.clone(),
        };
        return Err(Spec002ApiError::new(
            StatusCode::BAD_REQUEST,
            message,
            vec![field],
        ));
    };
    let project_id = ProjectId::new(project_id);
    let entry = (state.db.get_workspace(&project_id).await?)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{project_id}' not found")))?;
    let cap = usize::try_from(MAX_ASSET_UPLOAD_BYTES).unwrap_or(usize::MAX);
    let bytes = to_bytes(body, cap).await.map_err(|_| {
        let mib = MAX_ASSET_UPLOAD_BYTES / (1024 * 1024);
        let message = format!("The picture is larger than {mib} MB.");
        refused(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", message)
    })?;
    let probed = probe_file_type(&bytes)
        .filter(|p| UPLOAD_MIMES.contains(&p.mime))
        .ok_or_else(|| {
            let message = "Upload a PNG, JPEG or WebP picture.".to_owned();
            refused(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unsupported_picture",
                message,
            )
        })?;
    let usual = probed.extensions.first().copied().unwrap_or("img");
    // A direction mark could show the name reversed (`gnp.exe` drawn as `exe.png`): it goes.
    let label = (query.name.as_deref())
        .and_then(|name| Path::new(name).file_name())
        .and_then(|name| name.to_str())
        .map(|name| {
            name.chars()
                .filter(|c| !is_direction_mark(*c))
                .collect::<String>()
        })
        .filter(|name| !name.trim().is_empty() && !name.chars().any(char::is_control))
        .unwrap_or_else(|| format!("pasted.{usual}"));

    let store = open_project_store_for_write(&state, &entry.root_path).await?;
    let producer = NodeId::new(UPLOAD_PRODUCER);
    let handle = (store.asset_store())
        .put_bytes(&bytes, &label, probed.kind, probed.mime, &producer)
        .await
        .map_err(DaemonError::Contract)?;
    Ok((StatusCode::CREATED, Json(handle)))
}
