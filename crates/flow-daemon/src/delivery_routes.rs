#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Git delivery routes (DELIVERY-05): deliver a session's work into its folders' target
//! branches, bring a target in after a conflict, the delivery history and a folder's branches
//! to pick a target from. The Git work and the events are the session driver's
//! ([`crate::session_driver::deliver_session`], [`crate::session_driver::bring_target_in`]).

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{get, post},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, DeliveryOutcome, DeliveryRecord, MergeOutcome, ProjectId, SessionId,
};

use crate::{
    error::Spec002ApiError,
    folder_probe::list_branches_readonly,
    routes::AppState,
    session_driver::{bring_target_in, deliver_session},
    sessions_routes::{find_session_store_for_write, load_probed_project_folders, wake_driver},
    workspace_stores::WorkspaceLookup,
};

pub fn delivery_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/deliver", post(deliver))
        .route(
            "/sessions/{id}/folders/{folder_id}/bring-target",
            post(bring_target),
        )
        .route("/sessions/{id}/deliveries", get(list_deliveries))
        .route(
            "/projects/{id}/folders/{folder_id}/branches",
            get(list_branches),
        )
}

/// Delivers every folder of the session now (also "Try again"): one outcome per folder id.
async fn deliver(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<BTreeMap<String, DeliveryOutcome>>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, _) = find_session_store_for_write(&state, &sid).await?;
    let control = state.session_drivers.control(&sid);
    let runs = &state.run_manager;
    Ok(Json(
        deliver_session(&store, runs, &control, &sid, None).await?,
    ))
}

/// Merges the folder's target into the session branch; a conflict adds a selected fix card,
/// which the woken driver runs.
async fn bring_target(
    State(state): State<AppState>,
    AxumPath((id, folder_id)): AxumPath<(String, String)>,
) -> Result<Json<MergeOutcome>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, _) = find_session_store_for_write(&state, &sid).await?;
    let control = state.session_drivers.control(&sid);
    let runs = &state.run_manager;
    let outcome = bring_target_in(&store, runs, &control, &sid, &folder_id).await?;
    wake_driver(&state, &store, &sid).await;
    Ok(Json(outcome))
}

/// The session's deliveries, oldest first. Read-only.
async fn list_deliveries(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<DeliveryRecord>>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let db = store.db();
                if db
                    .get_session(&sid, Some((&entry.id, &entry.name)))
                    .await?
                    .is_none()
                {
                    return Ok(None);
                }
                Ok(Some(db.list_session_deliveries(&sid).await?))
            }
        })
        .await?;
    Ok(Json(
        found.into_write_result(format!("Session '{sid}' not found"))?,
    ))
}

/// The local branches of one of the project's folders, without the app's own: the choices for
/// its target branch. Read from the repository's files; starts no process.
async fn list_branches(
    State(state): State<AppState>,
    AxumPath((id, folder_id)): AxumPath<(String, String)>,
) -> Result<Json<Vec<String>>, Spec002ApiError> {
    let pid = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&pid).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{pid}' not found"
        )));
    };
    let folders = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => {
            load_probed_project_folders(&store, Some(&pid), entry.updated_at_utc_ms).await?
        }
        WorkspaceLookup::Unavailable(reason) => return Err(reason.into_api_error()),
        WorkspaceLookup::Outdated(_) | WorkspaceLookup::Uninitialized(_) => Vec::new(),
    };
    let Some(folder) = folders.into_iter().find(|f| f.id == folder_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Folder '{folder_id}' not found in project '{pid}'"
        )));
    };
    let branches = list_branches_readonly(&folder.path).into_iter();
    Ok(Json(
        branches
            .filter(|b| !b.starts_with(APP_BRANCH_PREFIX))
            .collect(),
    ))
}
