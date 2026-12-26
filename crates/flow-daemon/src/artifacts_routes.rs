#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `GET /api/artifacts` (filtered listing) and `GET /api/artifacts/{id}/content` (sandboxed
//! download). Both read every known workspace store read-only and change nothing.

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use flow_contracts::{ArtifactFilter, ArtifactRecord, AssetStore};
use flow_engine::artifact_rules::{is_safe_inline_mime, validate_artifact_filter};

use crate::{
    artifacts_db::StoredArtifact,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};
use std::sync::Arc;

pub fn artifacts_router() -> Router<AppState> {
    Router::new()
        .route("/artifacts", get(list_artifacts))
        .route("/artifacts/{id}/content", get(artifact_content))
}

async fn open_workspace_stores(state: &AppState) -> Result<Vec<Arc<WorkspaceStore>>, DaemonError> {
    let mut stores = Vec::new();
    for entry in state
        .db
        .list_workspaces()
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?
    {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            stores.push(store);
        }
    }
    Ok(stores)
}

async fn list_artifacts(
    State(state): State<AppState>,
    Query(filter): Query<ArtifactFilter>,
) -> Result<Json<Vec<ArtifactRecord>>, Spec002ApiError> {
    validate_artifact_filter(&filter).map_err(|err| {
        Spec002ApiError::new(StatusCode::BAD_REQUEST, err.message.clone(), vec![err])
    })?;
    let mut out = Vec::new();
    for store in open_workspace_stores(&state).await? {
        out.extend(store.db().list_artifacts(&filter).await?);
    }
    Ok(Json(out))
}

fn attachment_filename(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        "artifact".to_owned()
    } else {
        safe
    }
}

/// `?download=1` forces `Content-Disposition: attachment`, so a cross-origin Download link
/// saves the file instead of opening it in the app's window.
#[derive(Debug, Default, serde::Deserialize)]
struct ContentQuery {
    #[serde(default)]
    download: Option<String>,
}

async fn artifact_content(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ContentQuery>,
) -> Result<Response, Spec002ApiError> {
    let force_download = query.download.as_deref() == Some("1");
    for store in open_workspace_stores(&state).await? {
        let Some(StoredArtifact {
            record,
            content_text,
            offloaded,
        }) = store.db().get_artifact(&id).await?
        else {
            continue;
        };
        let body = if offloaded {
            let path = store
                .asset_store()
                .blob_path(&record.blake3_hash)
                .map_err(DaemonError::Contract)?;
            tokio::fs::read(path).await.map_err(DaemonError::from)?
        } else {
            content_text.into_bytes()
        };
        let content_type = HeaderValue::from_str(&record.mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream"));
        let disposition = if !force_download && is_safe_inline_mime(&record.mime) {
            "inline".to_owned()
        } else {
            format!(
                "attachment; filename=\"{}\"",
                attachment_filename(&record.name)
            )
        };
        let disposition =
            HeaderValue::from_str(&disposition).unwrap_or(HeaderValue::from_static("attachment"));
        return Ok((
            [
                (header::CONTENT_TYPE, content_type),
                (
                    header::CONTENT_SECURITY_POLICY,
                    HeaderValue::from_static("sandbox"),
                ),
                (
                    header::X_CONTENT_TYPE_OPTIONS,
                    HeaderValue::from_static("nosniff"),
                ),
                // As the asset content routes: the desktop app's dev page loads it from the
                // daemon's port, and no other site may.
                (
                    HeaderName::from_static("cross-origin-resource-policy"),
                    HeaderValue::from_static("same-site"),
                ),
                (header::CONTENT_DISPOSITION, disposition),
            ],
            body,
        )
            .into_response());
    }
    Err(Spec002ApiError::not_found(format!(
        "Artifact '{id}' not found"
    )))
}
