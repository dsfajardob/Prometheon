#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Git delivery routes (DELIVERY-05): deliver a session's work into its folders' target
//! branches, bring a target in after a conflict, tidy merged app branches, the delivery history
//! and a folder's branches to pick a target from. The writes are commands handed to the
//! session's driver ([`crate::session_driver::SessionDrivers::ask`]): no route does Git work or
//! edits the board.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{get, post},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, DeliverResponse, DeliveryId, DeliveryRecord, MergeOutcome, ProjectId,
    SessionCommand, SessionDocumentItem, SessionId, WorkspacePaths, generate_prefixed_ulid,
};

use crate::{
    error::Spec002ApiError,
    folder_probe::list_branches_readonly,
    routes::AppState,
    session_driver::{Answer, bring_target_refusal, session_folders},
    sessions_routes::{
        collect_session_docs, find_session_store, find_session_store_for_write,
        load_probed_project_folders,
    },
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

pub fn delivery_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/deliver", post(deliver))
        .route(
            "/sessions/{id}/folders/{folder_id}/bring-target",
            post(bring_target),
        )
        .route("/sessions/{id}/folders/{folder_id}/tidy", post(tidy))
        .route("/sessions/{id}/deliveries", get(list_deliveries))
        .route("/sessions/{id}/documents", get(list_documents))
        .route(
            "/projects/{id}/folders/{folder_id}/branches",
            get(list_branches),
        )
}

/// Hands `commands` to the session's driver and waits for its answers.
async fn ask(
    state: &AppState,
    store: Arc<WorkspaceStore>,
    sid: &SessionId,
    commands: Vec<SessionCommand>,
) -> Result<Vec<Answer>, Spec002ApiError> {
    let runs = Arc::clone(&state.run_manager);
    let drivers = &state.session_drivers;
    drivers.ask(store, runs, sid.clone(), commands).await
}

pub(crate) fn unexpected() -> Spec002ApiError {
    Spec002ApiError::from(crate::error::DaemonError::Internal(
        "the session's driver gave another answer".to_owned(),
    ))
}

/// Delivers every folder of the session now (also "Try again"): one result per folder, a
/// folder that cannot be delivered `Refused` with the reason.
async fn deliver(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<DeliverResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let folders = session_folders(&store, &session).await?;
    let commands = (folders.into_iter())
        .map(|f| SessionCommand::Deliver {
            delivery_id: DeliveryId::new(generate_prefixed_ulid("dlv")),
            folder_id: f.id,
        })
        .collect();
    let answers = ask(&state, store, &sid, commands).await?;
    let mut results = Vec::with_capacity(answers.len());
    for answer in answers {
        let Answer::Delivered(result) = answer else {
            return Err(unexpected());
        };
        results.push(result);
    }
    Ok(Json(DeliverResponse { results }))
}

/// Merges the folder's target into the session branch; the driver then delivers again, or
/// adds a selected card that fixes the conflict. A session that ended other than `Completed`
/// answers 422 and nothing changes.
async fn bring_target(
    State(state): State<AppState>,
    AxumPath((id, folder_id)): AxumPath<(String, String)>,
) -> Result<Json<MergeOutcome>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    // Refused before any Git work: an ended session is never brought back to life.
    if let Some(why) = bring_target_refusal(session.status) {
        return Err(Spec002ApiError::unprocessable(why, Vec::new()));
    }
    let command = SessionCommand::BringTargetIn { folder_id };
    let answers = ask(&state, store, &sid, vec![command]).await?;
    match answers.into_iter().next() {
        Some(Answer::BroughtIn(outcome)) => Ok(Json(outcome)),
        Some(
            Answer::Delivered(_) | Answer::Tidied(_) | Answer::Committed | Answer::CardDeleted(_),
        )
        | None => Err(unexpected()),
    }
}

/// Deletes the session's app branches of the folder that are proven merged into its target.
async fn tidy(
    State(state): State<AppState>,
    AxumPath((id, folder_id)): AxumPath<(String, String)>,
) -> Result<Json<Vec<String>>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, _) = find_session_store_for_write(&state, &sid).await?;
    let command = SessionCommand::TidyBranches { folder_id };
    let answers = ask(&state, store, &sid, vec![command]).await?;
    match answers.into_iter().next() {
        Some(Answer::Tidied(deleted)) => Ok(Json(deleted)),
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Committed
            | Answer::CardDeleted(_),
        )
        | None => Err(unexpected()),
    }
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

/// The session's documents, cards and reports that can be copied to the project. Read-only.
async fn list_documents(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<SessionDocumentItem>>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = find_session_store(&state, &sid, false).await?;
    let (entry, session) = found.into_write_result(format!("Session '{sid}' not found"))?;
    let docs = collect_session_docs(&WorkspacePaths::of(&entry.root_path), &session).await?;
    Ok(Json(docs.into_values().map(|(item, _)| item).collect()))
}
