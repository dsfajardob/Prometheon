//! `GET /api/git/identity` and `POST /api/git/identity/read` (IDENTITY-02): the global Git
//! commit identity and, with `?project_id=`, the identity of each of that project's linked Git
//! folders, from the in-memory cache. The POST reads them all again.

use std::path::PathBuf;

use axum::{
    Json, Router,
    extract::{Query, State},
    routing::{get, post},
};
use flow_contracts::{GitIdentityReading, LinkedFolder, ProjectId};
use flow_engine::differs_from_global;
use serde::{Deserialize, Serialize};

use crate::{
    error::Spec002ApiError, routes::AppState, sessions_routes::load_probed_project_folders,
    workspace_stores::WorkspaceLookup,
};

#[derive(Debug, Default, Deserialize)]
pub struct IdentityQuery {
    #[serde(default)]
    pub project_id: Option<String>,
}

/// One linked Git folder: who Git commits as there and where that came from.
#[derive(Debug, Serialize)]
pub struct FolderIdentity {
    pub folder_id: String,
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading: Option<GitIdentityReading>,
    pub differs_from_global: bool,
    /// The last reading, kept because Git could not be read again.
    pub stale: bool,
}

#[derive(Debug, Serialize)]
pub struct IdentityOverview {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub global: Option<GitIdentityReading>,
    pub stale: bool,
    pub folders: Vec<FolderIdentity>,
}

pub fn git_identity_router() -> Router<AppState> {
    Router::new()
        .route("/git/identity", get(get_identity))
        .route("/git/identity/read", post(read_identity))
}

/// The project's linked folders that are Git repositories, read without writing its store.
async fn git_folders(
    state: &AppState,
    project_id: Option<String>,
) -> Result<Vec<LinkedFolder>, Spec002ApiError> {
    let Some(pid) = project_id.map(ProjectId::new) else {
        return Ok(Vec::new());
    };
    let entry = state
        .db
        .get_workspace(&pid)
        .await?
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{pid}' not found")))?;
    let folders = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => {
            load_probed_project_folders(&store, Some(&pid), entry.updated_at_utc_ms).await?
        }
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Outdated(_)
        | WorkspaceLookup::Uninitialized(_) => Vec::new(),
    };
    Ok(folders
        .into_iter()
        .filter(|f| f.is_git_repo == Some(true))
        .collect())
}

async fn overview(
    state: &AppState,
    query: IdentityQuery,
    force: bool,
) -> Result<Json<IdentityOverview>, Spec002ApiError> {
    let folders = git_folders(state, query.project_id).await?;
    let cache = &state.git_identity;
    let global = cache.read(None, force).await;
    let mut out = Vec::with_capacity(folders.len());
    for folder in folders {
        let read = cache.read(Some(&folder.path), force).await;
        out.push(FolderIdentity {
            differs_from_global: differs_from_global(
                read.reading.as_ref().map(|r| &r.identity),
                global.reading.as_ref().map(|r| &r.identity),
            ),
            folder_id: folder.id,
            path: folder.path,
            reading: read.reading,
            stale: read.stale,
        });
    }
    Ok(Json(IdentityOverview {
        global: global.reading,
        stale: global.stale,
        folders: out,
    }))
}

async fn get_identity(
    State(state): State<AppState>,
    Query(query): Query<IdentityQuery>,
) -> Result<Json<IdentityOverview>, Spec002ApiError> {
    overview(&state, query, false).await
}

async fn read_identity(
    State(state): State<AppState>,
    Query(query): Query<IdentityQuery>,
) -> Result<Json<IdentityOverview>, Spec002ApiError> {
    overview(&state, query, true).await
}
