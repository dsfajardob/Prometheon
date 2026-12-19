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
//! edits the board. A session's documents are listed and copied to the project here too
//! (DOCUMENTS-04): read from its private storage, written into a folder all or nothing.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, post},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, CopySessionDocsRequest, CopySessionDocsResponse, DeliverResponse,
    DeliveryId, DeliveryRecord, FolderAccessMode, FolderLinkStatus, MergeOutcome, ProjectId,
    SessionCommand, SessionDocumentItem, SessionId, WorkspacePaths, generate_prefixed_ulid,
};

use crate::{
    error::Spec002ApiError,
    folder_probe::list_branches_readonly,
    routes::AppState,
    session_driver::{Answer, bring_target_refusal, session_folders},
    session_storage::{CopyOutcome, SessionStorage, normalize_rel},
    sessions_routes::{
        find_session_store, find_session_store_for_write, load_probed_project_folders,
        unprocessable_field,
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
        .route("/sessions/{id}/copy-to-project", post(copy_to_project))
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

fn unexpected() -> Spec002ApiError {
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
        Some(Answer::Delivered(_) | Answer::Tidied(_)) | None => Err(unexpected()),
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
        Some(Answer::Delivered(_) | Answer::BroughtIn(_)) | None => Err(unexpected()),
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
    let (entry, session) = (find_session_store(&state, &sid, false).await?)
        .into_write_result(format!("Session '{sid}' not found"))?;
    let storage = SessionStorage::of(&WorkspacePaths::of(&entry.root_path), &sid)
        .map_err(Spec002ApiError::bad_request)?;
    let docs = storage.documents(&session).await;
    let docs = docs.map_err(|why| Spec002ApiError::unprocessable(why, Vec::new()))?;
    Ok(Json(docs.into_values().map(|d| d.item).collect()))
}

/// Copies the chosen documents into one of the project's writable folders, uncommitted and
/// all or nothing. When files exist there and `confirm_overwrite` does not list exactly them,
/// answers 409 with them and writes nothing.
async fn copy_to_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CopySessionDocsRequest>,
) -> Result<(StatusCode, Json<CopySessionDocsResponse>), Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let (pid, at) = (session.project_id.as_ref(), session.updated_at_utc_ms);
    let folders = load_probed_project_folders(&store, pid, at).await?;
    let field = |code: &str, why: String| unprocessable_field("folder_id", code, why);
    let fid = req.folder_id.trim();
    if fid.is_empty() {
        return Err(field("required", "Target folder_id is required".to_owned()));
    }
    let Some(folder) = folders.iter().find(|f| f.id == fid) else {
        let why = format!("Folder '{fid}' does not belong to this project");
        return Err(field("folder_not_found", why));
    };
    if folder.link_status == Some(FolderLinkStatus::NotFound) {
        let why = format!("Target folder '{}' does not exist on disk", folder.label);
        return Err(field("folder_not_found", why));
    }
    if folder.access != FolderAccessMode::ReadWrite
        || folder.link_status == Some(FolderLinkStatus::NotWritable)
    {
        let why = format!(
            "Target folder '{}' is read-only or not writable",
            folder.label
        );
        return Err(field("folder_not_writable", why));
    }
    let bad_path =
        |name: String, why: String| unprocessable_field(name, "invalid_relative_path", why);
    let subdir = match req.target_subdir.as_deref().map(str::trim) {
        None | Some("") => Some("docs".to_owned()),
        Some(".") => None,
        Some(raw) => Some(normalize_rel(raw).ok_or_else(|| {
            let why = "target_subdir must be '.' or a safe relative path".to_owned();
            bad_path("target_subdir".to_owned(), why)
        })?),
    };
    // Every document when the request names none.
    let mut chosen = req.relative_paths.as_ref().map(|_| Vec::new());
    for (idx, raw) in req.relative_paths.iter().flatten().enumerate() {
        let rel = normalize_rel(raw).ok_or_else(|| {
            let why = format!("Relative path '{raw}' is unsafe or invalid");
            bad_path(format!("relative_paths.{idx}"), why)
        })?;
        chosen.iter_mut().for_each(|c| c.push(rel.clone()));
    }
    let storage = SessionStorage::of(store.paths(), &sid).map_err(Spec002ApiError::bad_request)?;
    let refused = |why: String| field("copy_refused", why);
    let docs = storage.documents(&session).await.map_err(refused)?;
    let files: Vec<(String, Vec<u8>)> = (docs.into_iter())
        .filter(|(rel, _)| chosen.as_ref().is_none_or(|c| c.contains(rel)))
        .map(|(rel, doc)| match &subdir {
            Some(dir) => (format!("{dir}/{rel}"), doc.bytes),
            None => (rel, doc.bytes),
        })
        .collect();
    let confirmed = req.confirm_overwrite.unwrap_or_default();
    let copied = storage
        .copy_to_folder(&folder.path, &files, &confirmed)
        .await;
    let folder_id = folder.id.clone();
    Ok(match copied.map_err(refused)? {
        CopyOutcome::Written(written_paths) => (
            StatusCode::OK,
            Json(CopySessionDocsResponse {
                folder_id,
                written_paths,
                existing_paths: None,
            }),
        ),
        CopyOutcome::Existing(existing) => (
            StatusCode::CONFLICT,
            Json(CopySessionDocsResponse {
                folder_id,
                written_paths: Vec::new(),
                existing_paths: Some(existing),
            }),
        ),
    })
}
