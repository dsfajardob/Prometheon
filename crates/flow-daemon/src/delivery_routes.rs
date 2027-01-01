//! Git delivery routes (DELIVERY-05): deliver a session's work into its folders' target
//! branches, bring a target in after a conflict, tidy merged app branches, the delivery history
//! a folder's branches to pick a target from, and taking a delivery back (UNDO-02): its preview
//! (read-only Git) and the take-back itself. The writes are commands handed to the
//! session's driver ([`crate::session_driver::SessionDrivers::ask`]): no route does Git work or
//! edits the board.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{get, post},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, DeliverResponse, DeliveredCardHead, DeliveryDriver as _, DeliveryId,
    DeliveryRecord, DeliveryWaitInfo, FieldValidationError, FolderAccessMode, FolderDeliveryStatus,
    FolderLastDelivery, MergeOutcome, ProjectId, Session, SessionCommand, SessionDocumentItem,
    SessionId, TakeBackPreview, TakeBackRequest, WorkspacePaths, generate_prefixed_ulid,
};
use flow_engine::session_engine::delivery::DeliveryWait;

use crate::{
    error::Spec002ApiError,
    folder_probe::list_branches_readonly,
    routes::AppState,
    session_driver::{
        Answer, bring_target_refusal, delivered_change_sets, delivery_view, last_outcomes,
        session_folders, step_work, take_back_branch, undelivered_change_sets,
    },
    sessions_routes::{
        collect_session_docs, find_session_store, find_session_store_for_write,
        load_probed_project_folders,
    },
    subflow_driver::DELIVERED_BY_ITS_STEP,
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
        .route(
            "/sessions/{id}/deliveries/{delivery_id}/take-back/preview",
            post(preview_take_back),
        )
        .route(
            "/sessions/{id}/deliveries/{delivery_id}/take-back",
            post(take_back),
        )
        .route("/sessions/{id}/documents", get(list_documents))
        .route(
            "/projects/{id}/folders/{folder_id}/branches",
            get(list_branches),
        )
        .route("/sessions/{id}/delivery-status", get(delivery_status))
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

/// A session inside is never delivered, brought in, tidied or taken back on its own: 409.
fn refuse_inside(session: &Session) -> Result<(), Spec002ApiError> {
    match session.child_of {
        Some(_) => Err(refused(
            "session_id",
            "session_inside",
            DELIVERED_BY_ITS_STEP.to_owned(),
        )),
        None => Ok(()),
    }
}

pub(crate) fn unexpected() -> Spec002ApiError {
    Spec002ApiError::from(crate::error::DaemonError::Internal(
        "the session's driver gave another answer".to_owned(),
    ))
}

/// Delivers every folder of the session now (also "Try again"): one result per folder, a
/// folder that cannot be delivered, or whose step waits for its review, `Refused` with the
/// reason.
async fn deliver(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<DeliverResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    refuse_inside(&session)?;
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
/// adds a selected card that fixes the conflict when a step of the session takes cards. A
/// session that ended other than `Completed` answers 422 and nothing changes.
async fn bring_target(
    State(state): State<AppState>,
    AxumPath((id, folder_id)): AxumPath<(String, String)>,
) -> Result<Json<MergeOutcome>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    refuse_inside(&session)?;
    // Refused before any Git work: an ended session is never brought back to life.
    if let Some(why) = bring_target_refusal(session.status) {
        return Err(Spec002ApiError::unprocessable(why, Vec::new()));
    }
    let command = SessionCommand::BringTargetIn { folder_id };
    let answers = ask(&state, store, &sid, vec![command]).await?;
    match answers.into_iter().next() {
        Some(Answer::BroughtIn(outcome)) => Ok(Json(outcome)),
        Some(
            Answer::Delivered(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::Requeued(_)
            | Answer::TimingApplied
            | Answer::Settled(_)
            | Answer::CardChanged(_),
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
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    refuse_inside(&session)?;
    let command = SessionCommand::TidyBranches { folder_id };
    let answers = ask(&state, store, &sid, vec![command]).await?;
    match answers.into_iter().next() {
        Some(Answer::Tidied(deleted)) => Ok(Json(deleted)),
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::TakenBack(_)
            | Answer::Requeued(_)
            | Answer::TimingApplied
            | Answer::Settled(_)
            | Answer::CardChanged(_),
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

/// What taking the delivery back would do now, or why it cannot be taken back (`blocked`,
/// still 200: the preview only informs). 404 for a delivery the session does not have. A POST,
/// since it runs Git (read-only: nothing is written and no agent starts).
async fn preview_take_back(
    State(state): State<AppState>,
    AxumPath((id, delivery_id)): AxumPath<(String, String)>,
) -> Result<Json<TakeBackPreview>, Spec002ApiError> {
    let (sid, delivery_id) = (SessionId::new(id), DeliveryId::new(delivery_id));
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let db = store.db();
                let Some(session) = db.get_session(&sid, Some((&entry.id, &entry.name))).await?
                else {
                    return Ok(None);
                };
                Ok(Some((session, db.list_session_deliveries(&sid).await?)))
            }
        })
        .await?;
    let (session, records) = found.into_write_result(format!("Session '{sid}' not found"))?;
    let Some(record) = records.into_iter().find(|r| r.delivery_id == delivery_id) else {
        return Err(Spec002ApiError::not_found(format!(
            "Delivery '{delivery_id}' not found in session '{sid}'"
        )));
    };
    let req = TakeBackRequest {
        session_branch: take_back_branch(&session, &record, &sid),
        record,
        message: String::new(),
    };
    let delivery = state.run_manager.delivery_driver();
    let preview = delivery.preview_take_back(&req).await;
    Ok(Json(preview.map_err(crate::error::DaemonError::from)?))
}

/// Takes the delivery back through the session's driver ([`SessionCommand::TakeBack`]) and
/// answers its record, marked. The driver's refusals change nothing and answer 409 with their
/// code: `already_taken_back`, `changes_in_the_way`, `later_commits_conflict`,
/// `session_busy`, `take_back_refused`.
async fn take_back(
    State(state): State<AppState>,
    AxumPath((id, delivery_id)): AxumPath<(String, String)>,
) -> Result<Json<DeliveryRecord>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    refuse_inside(&session)?;
    let delivery_id = DeliveryId::new(delivery_id);
    let command = SessionCommand::TakeBack { delivery_id };
    let answers = ask(&state, store, &sid, vec![command]).await?;
    match answers.into_iter().next() {
        Some(Answer::TakenBack(Ok(record))) => Ok(Json(record)),
        Some(Answer::TakenBack(Err((code, why)))) => Err(refused("delivery_id", code, why)),
        Some(
            Answer::Delivered(_)
            | Answer::BroughtIn(_)
            | Answer::Tidied(_)
            | Answer::Committed
            | Answer::CardDeleted(_)
            | Answer::Requeued(_)
            | Answer::TimingApplied
            | Answer::Settled(_)
            | Answer::CardChanged(_),
        )
        | None => Err(unexpected()),
    }
}

/// A refusal of the session's driver: 409 naming `field` and the refusal `code`.
pub(crate) fn refused(field: &str, code: &str, why: String) -> Spec002ApiError {
    let field = FieldValidationError {
        field: field.to_owned(),
        code: code.to_owned(),
        message: why.clone(),
    };
    Spec002ApiError::conflict(why, vec![field])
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

/// What the delivery status bar shows for each writable Git folder of the session, built from
/// the store alone by the pure `delivery_status` (read-only: no lock, no Git, no driver), with
/// the change sets of steps without a card that wait for a delivery.
async fn delivery_status(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<FolderDeliveryStatus>>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let db = store.db();
                let project = Some((&entry.id, entry.name.as_str()));
                let Some(session) = db.get_session(&sid, project).await? else {
                    return Ok(None);
                };
                let records = db.list_session_deliveries(&sid).await?;
                let last = last_outcomes(db, &sid).await?;
                let steps = step_work(db, &sid).await?;
                let folders = session_folders(&store, &session).await?;
                let writable = (folders.into_iter()).filter(|f| {
                    f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true)
                });
                let status = writable.map(|folder| {
                    let view = delivery_view(&session, &records, &last, &steps, &folder.id, false);
                    let s = flow_engine::session_engine::delivery::delivery_status(&view);
                    let changes = undelivered_change_sets(&steps.0, &records, &folder.id);
                    let brought = delivered_change_sets(&steps.0, &records, &folder.id);
                    let kept = || {
                        (records.iter()).filter(|r| {
                            r.folder_id.as_deref() == Some(folder.id.as_str())
                                && r.taken_back.is_none()
                        })
                    };
                    let card_heads: Vec<DeliveredCardHead> = (s.delivered.iter())
                        .filter_map(|id| {
                            let brought =
                                kept().filter(|r| r.cards.iter().flatten().any(|c| c == id));
                            let record = brought.max_by_key(|r| r.delivered_at_utc_ms)?;
                            Some(DeliveredCardHead {
                                card_id: id.clone(),
                                delivered_head: record.delivered_head.clone(),
                            })
                        })
                        .collect();
                    let last_delivery =
                        kept()
                            .max_by_key(|r| r.delivered_at_utc_ms)
                            .map(|r| FolderLastDelivery {
                                target_branch: r.target_branch.clone(),
                                delivered_head: r.delivered_head.clone(),
                                delivered_at_utc_ms: r.delivered_at_utc_ms,
                            });
                    // The README's test command, offered only while the folder has none, and
                    // only in the plain shape a person reads whole before taking it.
                    let has_check =
                        (folder.check_command.as_deref()).is_some_and(|c| !c.trim().is_empty());
                    let check_offer = (session.check_offers.as_deref().into_iter().flatten())
                        .find(|o| !has_check && o.folder_id == folder.id)
                        .map(|o| o.check_command.clone())
                        .filter(|c| flow_engine::readme_check::offerable(c));
                    FolderDeliveryStatus {
                        folder_id: folder.id,
                        delivered: s.delivered,
                        undelivered: s.undelivered,
                        undelivered_change_sets: (!changes.is_empty()).then_some(changes),
                        delivered_change_sets: (!brought.is_empty()).then_some(brought),
                        waiting: s.waiting.map(|w| match w {
                            DeliveryWait::Conflict { files } => {
                                DeliveryWaitInfo::Conflict { files }
                            }
                            DeliveryWait::Refused { reason, files } => {
                                DeliveryWaitInfo::Refused { reason, files }
                            }
                            DeliveryWait::Due => DeliveryWaitInfo::Due,
                            DeliveryWait::RoundIntegration => DeliveryWaitInfo::RoundIntegration,
                            DeliveryWait::FinalTurn => DeliveryWaitInfo::FinalTurn,
                            DeliveryWait::You => DeliveryWaitInfo::You,
                            DeliveryWait::Review { turn_id } => {
                                DeliveryWaitInfo::Review { turn_id }
                            }
                        }),
                        unverified_by_integration: s.unverified_by_integration,
                        last_delivery,
                        card_heads: (!card_heads.is_empty()).then_some(card_heads),
                        check_offer,
                    }
                });
                Ok(Some(status.collect::<Vec<_>>()))
            }
        })
        .await?;
    Ok(Json(
        found.into_write_result(format!("Session '{sid}' not found"))?,
    ))
}
