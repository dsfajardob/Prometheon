#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Archive, the delete preview, Recently Deleted and its 7-day purge (EPC-018 FTR-RETENTION).
//!
//! A deleted project is the removed mark of the known-workspaces list (its purge forgets it,
//! adding its folder again clears it); a deleted session its store's mark (step 65); a deleted
//! flow or agent the definition trash. Only a session's purge keeps its usage as day totals. A
//! purge never touches the person's folders, and deletes the app's undelivered branches only on
//! opt-in. The delete preview runs Git, so it is a POST; it changes nothing.

use std::path::Path;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, AgentId, ArchiveFlowRequest, DeleteImpactCounts, DeleteImpactPreview,
    DeliveryDriver as _, ProjectId, RetentionDeletedItem, RetentionItemKind as Kind, Session,
    SessionId, UndeliveredBranch, VersionedEntityKind, session_branch_name, session_short_hash,
};
use flow_engine::retention_rules::{SOFT_DELETE_RETENTION_MS, is_soft_delete_expired};
use serde::Deserialize;

use crate::{
    definition_history::lock_definition_writes,
    definition_trash,
    error::Spec002ApiError,
    projects_routes::{find_agent_location, open_project_store_for_write},
    routes::AppState,
    sessions_routes::{find_session_store, load_probed_project_folders, purge_session},
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

pub fn retention_router() -> Router<AppState> {
    Router::new()
        .route("/retention/recently-deleted", get(recently_deleted))
        .route("/retention/delete-preview/{kind}/{id}", post(preview))
        .route("/retention/archive/{kind}/{id}", post(archive))
        .route("/retention/restore/{kind}/{id}", post(restore))
        .route("/retention/purge/{kind}/{id}", delete(purge))
}

type Target = AxumPath<(Kind, String)>;

#[derive(Debug, Deserialize)]
struct PurgeQuery {
    /// `true`: the app's branches with undelivered work go too.
    #[serde(default)]
    delete_branches: bool,
}

/// 204 when `done`, else 404.
fn answer(done: bool, kind: Kind, id: &str) -> Result<Response, Spec002ApiError> {
    let gone = || format!("No {kind:?} '{id}' here").to_lowercase();
    done.then(|| StatusCode::NO_CONTENT.into_response())
        .ok_or_else(|| Spec002ApiError::not_found(gone()))
}

/// Everything deleted that can still be restored, the newest first. Reads only.
async fn recently_deleted(
    State(state): State<AppState>,
) -> Result<Json<Vec<RetentionDeletedItem>>, Spec002ApiError> {
    let item = |kind, id: &str, name, project_id, at: i64| RetentionDeletedItem {
        kind,
        id: id.to_owned(),
        name,
        project_id,
        deleted_at_utc_ms: at,
        restorable_until_utc_ms: at.saturating_add(SOFT_DELETE_RETENTION_MS),
    };
    let mut items = Vec::new();
    for (entry, at) in state.db.list_removed_workspace_marks().await? {
        items.push(item(Kind::Project, entry.id.as_str(), entry.name, None, at));
    }
    for entry in state.db.list_workspaces().await? {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            for (sid, title, at) in store.db().list_deleted_sessions().await? {
                let pid = Some(entry.id.clone());
                items.push(item(Kind::Session, sid.as_str(), title, pid, at));
            }
        }
    }
    for gone in definition_trash::list_deleted_items(&state.data_dir) {
        let kind = match gone.kind {
            VersionedEntityKind::Agent => Kind::Agent,
            VersionedEntityKind::Flow => Kind::Flow,
        };
        let at = gone.deleted_at_utc_ms;
        items.push(item(kind, &gone.id, gone.name, None, at));
    }
    let now = state.triggers.now_utc_ms();
    items.retain(|i| !is_soft_delete_expired(i.deleted_at_utc_ms, now));
    items.sort_by(|a, b| (b.deleted_at_utc_ms.cmp(&a.deleted_at_utc_ms)).then(a.id.cmp(&b.id)));
    Ok(Json(items))
}

/// What deleting `kind` `id` would remove and keep. Changes nothing.
async fn preview(
    State(state): State<AppState>,
    AxumPath((kind, id)): Target,
) -> Result<Json<DeleteImpactPreview>, Spec002ApiError> {
    let now = state.triggers.now_utc_ms();
    let mut preview = DeleteImpactPreview {
        removed: DeleteImpactCounts::default(),
        kept_folders: Vec::new(),
        kept_delivered_commits: 0,
        undelivered_branches: Vec::new(),
        restorable_until_utc_ms: now.saturating_add(SOFT_DELETE_RETENTION_MS),
    };
    let missing = || format!("No {kind:?} '{id}' here").to_lowercase();
    match kind {
        Kind::Flow => {
            let flow = state.db.get_flow(&flow_contracts::FlowId::new(&id)).await?;
            flow.ok_or_else(|| Spec002ApiError::not_found(missing()))?;
            preview.removed.flows = 1;
        }
        Kind::Agent => {
            let found = find_agent_location(&state, &AgentId::new(&id), false).await?;
            found.into_write_result(missing())?;
            preview.removed.agents = 1;
        }
        Kind::Project => {
            let pid = ProjectId::new(&id);
            let entry = state.db.get_workspace(&pid).await?;
            let entry = entry.ok_or_else(|| Spec002ApiError::not_found(missing()))?;
            preview.kept_folders.push(entry.root_path.clone());
            if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
                let agents = store.db().list_project_agents(&pid).await?;
                preview.removed.agents = u32::try_from(agents.len()).unwrap_or(u32::MAX);
                let sessions = store.db().list_sessions(None).await?;
                fill(&state, &store, Some(&pid), &sessions, true, &mut preview).await?;
            }
        }
        Kind::Session => {
            let sid = SessionId::new(&id);
            let found = find_session_store(&state, &sid, false).await?;
            let (entry, _) = found.into_write_result(missing())?;
            if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
                let tree = store.db().session_tree(&sid, None).await?;
                fill(&state, &store, Some(&entry.id), &tree, false, &mut preview).await?;
            }
        }
    }
    Ok(Json(preview))
}

/// The counts, folders, delivered commits and undelivered branches of `sessions` (with
/// `whole_project`, of every app branch of the project's folders).
async fn fill(
    state: &AppState,
    store: &WorkspaceStore,
    project_id: Option<&ProjectId>,
    sessions: &[Session],
    whole_project: bool,
    preview: &mut DeleteImpactPreview,
) -> Result<(), Spec002ApiError> {
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let ids: Vec<SessionId> = sessions.iter().map(|s| s.id.clone()).collect();
    let removed = &mut preview.removed;
    removed.sessions = count(sessions.len());
    removed.cards = count(sessions.iter().map(|s| s.cards.len()).sum());
    removed.assets = count(sessions.iter().map(|s| s.assets.len()).sum());
    let only = (!whole_project).then_some(ids.as_slice());
    removed.runs = store.db().count_session_runs(only).await?;
    let folders = load_probed_project_folders(store, project_id, 0).await?;
    preview.kept_folders = folders.iter().map(|f| f.path.clone()).collect();
    for sid in &ids {
        for done in store.db().list_session_deliveries(sid).await? {
            let range = format!("{}..{}", done.previous_head, done.delivered_head);
            let args = ["rev-list", "--count", range.as_str()];
            if done.taken_back.is_none()
                && let Ok(n) = crate::session_driver::git_text(&done.repo, &args).await
            {
                preview.kept_delivered_commits += n.trim().parse::<u32>().unwrap_or(0);
            }
        }
    }
    let found = app_branches(state, store, project_id, sessions, whole_project, false);
    preview.undelivered_branches = found.await?;
    Ok(())
}

/// The app's branches in the project's Git folders with work their delivery target does not
/// reach: those of `sessions`, or with `whole_project` every one. With `delete` they are
/// deleted (a purge's opt-in) and the ones deleted are returned.
async fn app_branches(
    state: &AppState,
    store: &WorkspaceStore,
    project_id: Option<&ProjectId>,
    sessions: &[Session],
    whole_project: bool,
    delete: bool,
) -> Result<Vec<UndeliveredBranch>, Spec002ApiError> {
    let card = |s: &Session| format!("{APP_BRANCH_PREFIX}card-{}-", session_short_hash(&s.id));
    let prefixes: Vec<String> = if whole_project {
        vec![APP_BRANCH_PREFIX.to_owned()]
    } else {
        let both = |s: &Session| [session_branch_name(&s.id), card(s)];
        sessions.iter().flat_map(both).collect()
    };
    let driver = state.run_manager.delivery_driver();
    let mut found = Vec::new();
    let folders = load_probed_project_folders(store, project_id, 0).await?;
    let bindings: Vec<_> = (sessions.iter())
        .flat_map(|s| s.folder_bindings.iter().flatten())
        .collect();
    for folder in folders.iter().filter(|f| f.is_git_repo == Some(true)) {
        // The target a session launched with, else the folder's own.
        let bound = bindings.iter().find(|b| b.folder_id == folder.id);
        let bound = bound.and_then(|b| b.target_branch.clone());
        let own = (folder.default_target_branch.clone()).or_else(|| folder.git_branch.clone());
        let Some(target) = bound.or(own) else {
            continue;
        };
        for prefix in &prefixes {
            let read = driver.undelivered_branches(&folder.path, &target, prefix);
            let branches = read.await.unwrap_or_else(|err| {
                tracing::warn!(error = %err, "undelivered branches not read");
                Vec::new()
            });
            if delete && !branches.is_empty() {
                let names: Vec<String> = branches.iter().map(|b| b.branch.clone()).collect();
                if let Err(err) = driver.delete_app_branches(&folder.path, &names).await {
                    tracing::warn!(error = %err, "undelivered branches not deleted");
                }
            }
            found.extend(branches);
        }
    }
    Ok(found)
}

/// Archives (`true`) or brings back `kind` `id`: lists leave it out unless asked with
/// `include_archived=true`; search finds it with its mark.
async fn archive(
    State(state): State<AppState>,
    AxumPath((kind, id)): Target,
    Json(req): Json<ArchiveFlowRequest>,
) -> Result<Response, Spec002ApiError> {
    let at = req.archived.then(|| state.triggers.now_utc_ms());
    let done = match kind {
        Kind::Flow => {
            let flow = crate::flow_tree_routes::archive_flow(State(state), AxumPath(id), Json(req));
            return Ok(flow.await.into_response());
        }
        Kind::Project => match state.db.get_workspace(&ProjectId::new(&id)).await? {
            Some(entry) => {
                let store = open_project_store_for_write(&state, &entry.root_path).await?;
                store.db().set_project_archived(at).await?
            }
            None => false,
        },
        Kind::Session => {
            let sid = SessionId::new(&id);
            let found = find_session_store(&state, &sid, true).await?;
            let (entry, _) = found.into_write_result(format!("Session '{id}' not found"))?;
            let store = open_project_store_for_write(&state, &entry.root_path).await?;
            store.db().set_session_mark(&sid, false, at).await?
        }
        Kind::Agent => {
            // `ui_meta.archived` is the record; `archived_at_utc_ms` reads the `updated_at`
            // moved with it.
            let _write_guard = lock_definition_writes().await;
            let found = find_agent_location(&state, &AgentId::new(&id), true).await?;
            let (entry, mut agent) = found.into_write_result(format!("Agent '{id}' not found"))?;
            agent.ui_meta.get_or_insert_with(Default::default).archived = req.archived;
            agent.updated_at_utc_ms = state.triggers.now_utc_ms();
            let saved = match entry {
                None => state.db.update_agent_app_state(&agent).await?,
                Some(entry) => {
                    let store = open_project_store_for_write(&state, &entry.root_path).await?;
                    store.db().update_agent(&agent).await?
                }
            };
            saved.is_some()
        }
    };
    answer(done, kind, &id)
}

async fn restore(
    State(state): State<AppState>,
    target: Target,
) -> Result<Response, Spec002ApiError> {
    recover(state, target, None).await
}

async fn purge(
    State(state): State<AppState>,
    target: Target,
    Query(query): Query<PurgeQuery>,
) -> Result<Response, Spec002ApiError> {
    recover(state, target, Some(query.delete_branches)).await
}

/// Puts a deleted thing back as it was (`purge: None`), or purges it for good at once; with
/// `Some(true)` its undelivered app branches go too. A purged project's entry goes, and with it
/// its share of the consumption dashboard; its folder and store stay.
async fn recover(
    state: AppState,
    AxumPath((kind, id)): Target,
    purge: Option<bool>,
) -> Result<Response, Spec002ApiError> {
    let done = match kind {
        Kind::Flow | Kind::Agent => {
            let path = AxumPath((format!("{kind:?}").to_lowercase(), id));
            return match purge {
                None => definition_trash::restore_deleted_item_handler(State(state), path).await,
                Some(_) => (definition_trash::purge_deleted_item_handler(State(state), path).await)
                    .map(IntoResponse::into_response),
            };
        }
        Kind::Project => match purge {
            None => (state.db.restore_removed_workspace(&ProjectId::new(&id))).await?,
            Some(opt_in) => {
                let removed = state.db.list_removed_workspace_marks().await?;
                let Some((entry, _)) = removed.into_iter().find(|(e, _)| e.id.as_str() == id)
                else {
                    return answer(false, kind, &id);
                };
                let lookup = state.workspaces.lookup(&entry.root_path).await?;
                if let (true, WorkspaceLookup::Open(store)) = (opt_in, lookup) {
                    app_branches(&state, &store, Some(&entry.id), &[], true, true).await?;
                }
                state.workspaces.evict(&entry.root_path).await;
                state.db.forget_removed_workspace(&entry.id).await?
            }
        },
        Kind::Session => {
            let sid = SessionId::new(&id);
            let mut found = None;
            for entry in state.db.list_workspaces().await? {
                if let WorkspaceLookup::Open(store) =
                    state.workspaces.lookup(&entry.root_path).await?
                    && (store.db().list_deleted_sessions().await?)
                        .iter()
                        .any(|(one, ..)| *one == sid)
                {
                    found = Some(open_project_store_for_write(&state, &entry.root_path).await?);
                    break;
                }
            }
            let Some(store) = found else {
                return answer(false, kind, &id);
            };
            if purge == Some(true) {
                let tree = store.db().session_tree_with_deleted(&sid).await?;
                let pid = tree.first().and_then(|s| s.project_id.clone());
                app_branches(&state, &store, pid.as_ref(), &tree, false, true).await?;
            }
            match purge {
                None => store.db().set_session_mark(&sid, true, None).await?,
                Some(_) => purge_session(&state, &store, &sid).await?,
            }
        }
    };
    answer(done, kind, &id)
}

/// When the project of the workspace at `root` was archived, read without a lock.
pub(crate) async fn project_archived_at(state: &AppState, root: &Path) -> Option<i64> {
    if let Ok(WorkspaceLookup::Open(store)) = state.workspaces.lookup(root).await {
        store.db().project_archived_at().await.ok().flatten()
    } else {
        None
    }
}

/// Purges what waited more than 7 days in Recently Deleted at `now`: deleted sessions (their
/// usage kept as day totals) and trashed flows and agents. A removed project only leaves the
/// list: its entry stays for the consumption dashboard until the person purges it. Branches and
/// folders stay. Run by the daemon at start and daily, never by a GET; idempotent. Returns how
/// many it purged.
pub async fn purge_expired(state: &AppState, now: i64) -> usize {
    let mut purged = 0_usize;
    for entry in state.db.list_workspaces().await.unwrap_or_default() {
        let Ok(WorkspaceLookup::Open(read)) = state.workspaces.lookup(&entry.root_path).await
        else {
            continue;
        };
        let deleted = read.db().list_deleted_sessions().await.unwrap_or_default();
        let expired = deleted
            .iter()
            .filter(|(.., at)| is_soft_delete_expired(*at, now));
        let expired: Vec<&SessionId> = expired.map(|(sid, ..)| sid).collect();
        if expired.is_empty() {
            continue;
        }
        let Ok(store) = state.workspaces.open(&entry.root_path).await else {
            continue;
        };
        for sid in expired {
            match Box::pin(purge_session(state, &store, sid)).await {
                Ok(done) => purged += usize::from(done),
                Err(err) => tracing::warn!(session = %sid, error = %err.0.detail, "not purged"),
            }
        }
    }
    match definition_trash::sweep_expired_trash(&state.data_dir, now).await {
        Ok(removed) => purged += removed,
        Err(err) => tracing::warn!(error = %err, "trashed definitions not purged"),
    }
    purged
}
