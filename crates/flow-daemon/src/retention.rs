//! Archive, the delete preview, Recently Deleted and its 7-day purge (EPC-018 FTR-RETENTION).
//!
//! A deleted project is the removed mark of the known-workspaces list (its purge forgets it,
//! adding its folder again clears it); a deleted session its store's mark (step 65); a deleted
//! flow or agent the definition trash. Only a session's purge keeps its usage as day totals. A
//! purge never touches the person's folders; of the app's undelivered branches it deletes only
//! those chosen at the delete (`SoftDeleteRequest`), each a (folder, branch) pair of the
//! preview's, kept with the deleted item and deleted in that folder only. The delete preview runs Git, so it is a POST; it changes nothing.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, AgentId, ArchiveFlowRequest, ChosenBranch, DeleteImpactCounts,
    DeleteImpactPreview, DeliveryDriver as _, FieldValidationError, ProjectId, PurgeRequest,
    RetentionDeletedItem, RetentionItemKind as Kind, Session, SessionId, SoftDeleteRequest,
    UndeliveredBranch, VersionedEntityKind, meeting_branch_name, session_branch_name,
    session_short_hash,
};
use flow_engine::{
    retention_rules::{SOFT_DELETE_RETENTION_MS, is_soft_delete_expired},
    session_engine::lifecycle::is_ended,
};

use crate::{
    definition_history::lock_definition_writes,
    definition_trash,
    error::Spec002ApiError,
    projects_db::WorkspaceListEntry,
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
        delete_branches: None,
        folder: None,
    };
    let chosen = |names: Vec<ChosenBranch>| (!names.is_empty()).then_some(names);
    let mut items = Vec::new();
    for (entry, at) in state.db.list_removed_workspace_marks().await? {
        let names = state.db.removed_delete_branches(&entry.id).await?;
        let mut one = item(Kind::Project, entry.id.as_str(), entry.name, None, at);
        one.delete_branches = chosen(names);
        one.folder = Some(entry.root_path.clone());
        items.push(one);
    }
    for entry in state.db.list_workspaces().await? {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            for (sid, title, at) in store.db().list_deleted_sessions().await? {
                let pid = Some(entry.id.clone());
                let mut one = item(Kind::Session, sid.as_str(), title, pid, at);
                one.delete_branches = chosen(store.db().purge_branches(&sid).await?);
                items.push(one);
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
        used_by_flows: None,
    };
    let missing = || format!("No {kind:?} '{id}' here").to_lowercase();
    match kind {
        Kind::Flow => {
            let fid = flow_contracts::FlowId::new(&id);
            let flow = state.db.get_flow(&fid).await?;
            flow.ok_or_else(|| Spec002ApiError::not_found(missing()))?;
            preview.removed.flows = 1;
            let users = crate::flow_tree_routes::flow_used_by(&state, &fid).await?;
            let names: Vec<String> = users.into_iter().map(|f| f.name).collect();
            preview.used_by_flows = (!names.is_empty()).then_some(names);
        }
        Kind::Agent => {
            let found = find_agent_location(&state, &AgentId::new(&id), false).await?;
            found.into_write_result(missing())?;
            preview.removed.agents = 1;
        }
        Kind::Project => {
            let pid = ProjectId::new(&id);
            let mut entry = state.db.get_workspace(&pid).await?;
            if entry.is_none() {
                // A deleted project: what deleting its records would remove.
                let removed = state.db.list_removed_workspaces().await?;
                entry = removed.into_iter().find(|e| e.id == pid);
            }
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
/// `whole_project`, every session of the project, and its runs too).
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
    let found = app_branches(state, store, project_id, sessions, whole_project);
    preview.undelivered_branches = found.await?;
    Ok(())
}

/// `message` as a 422 on `delete_branches`.
fn refuse_branches(message: String) -> Spec002ApiError {
    let field = FieldValidationError {
        field: "delete_branches".to_owned(),
        code: "not_a_listed_branch".to_owned(),
        message: message.clone(),
    };
    Spec002ApiError::unprocessable(message, vec![field])
}

/// The branches a soft delete's `body` (a [`SoftDeleteRequest`], `null` or empty) chose for its
/// purge.
pub(crate) fn parse_chosen(body: &[u8]) -> Result<Vec<ChosenBranch>, Spec002ApiError> {
    if body.trim_ascii().is_empty() {
        return Ok(Vec::new());
    }
    let request: Option<SoftDeleteRequest> = serde_json::from_slice(body)
        .map_err(|err| refuse_branches(format!("Invalid body: {err}")))?;
    Ok(request.and_then(|r| r.delete_branches).unwrap_or_default())
}

/// Whether `branch` is the choice `chosen`: the same name in the same folder.
fn is_choice(branch: &UndeliveredBranch, chosen: &ChosenBranch) -> bool {
    branch.branch == chosen.branch && branch.folder == chosen.folder
}

/// Refuses (422) a pair of `chosen` that `listed` does not hold.
pub(crate) fn refuse_unlisted(
    chosen: &[ChosenBranch],
    listed: &[UndeliveredBranch],
) -> Result<(), Spec002ApiError> {
    match chosen
        .iter()
        .find(|one| !listed.iter().any(|b| is_choice(b, one)))
    {
        Some(other) => Err(refuse_branches(format!(
            "'{}' in '{}' is not one of the branches this delete can remove.",
            other.branch,
            other.folder.display()
        ))),
        None => Ok(()),
    }
}

/// Checks that each of `chosen` is a branch the delete preview lists for `sessions` (with
/// `whole_project`, the project's). Reads Git only when names are given.
pub(crate) async fn check_chosen(
    state: &AppState,
    store: &WorkspaceStore,
    project_id: Option<&ProjectId>,
    sessions: &[Session],
    whole_project: bool,
    chosen: &[ChosenBranch],
) -> Result<(), Spec002ApiError> {
    if chosen.is_empty() {
        return Ok(());
    }
    let listed = app_branches(state, store, project_id, sessions, whole_project).await?;
    refuse_unlisted(chosen, &listed)
}

/// Deletes those of `found` that are `chosen`, each in its own folder only; a branch Git refuses
/// (checked out, busy) stays.
async fn delete_chosen(state: &AppState, found: Vec<UndeliveredBranch>, chosen: &[ChosenBranch]) {
    let mut by_folder: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    let picked = |b: &UndeliveredBranch| chosen.iter().any(|c| is_choice(b, c));
    for branch in found.into_iter().filter(picked) {
        by_folder
            .entry(branch.folder)
            .or_default()
            .push(branch.branch);
    }
    let driver = state.run_manager.delivery_driver();
    for (folder, names) in by_folder {
        if let Err(err) = driver.delete_app_branches(&folder, &names).await {
            tracing::warn!(error = %err, "chosen branches not deleted");
        }
    }
}

/// The app's branches in the project's Git folders with work their delivery target does not
/// reach, of `sessions` only: their session and card branches and the branch names recorded on
/// them, and with `whole_project` the result branches of the store's runs. Never another
/// project's branch in the same repository.
async fn app_branches(
    state: &AppState,
    store: &WorkspaceStore,
    project_id: Option<&ProjectId>,
    sessions: &[Session],
    whole_project: bool,
) -> Result<Vec<UndeliveredBranch>, Spec002ApiError> {
    let card = |s: &Session| format!("{APP_BRANCH_PREFIX}card-{}-", session_short_hash(&s.id));
    // The meeting branch a fix card merges after a squash is the session's too.
    let meeting = |s: &Session| meeting_branch_name(&session_branch_name(&s.id));
    let all = |s: &Session| [Some(session_branch_name(&s.id)), Some(card(s)), meeting(s)];
    let prefixes: Vec<String> = sessions.iter().flat_map(all).flatten().collect();
    let bindings: Vec<_> = (sessions.iter())
        .flat_map(|s| s.folder_bindings.iter().flatten())
        .collect();
    let mut exact: BTreeSet<String> = (bindings.iter())
        .filter_map(|b| b.session_branch.clone())
        .collect();
    if whole_project {
        exact.extend(store.db().list_run_result_branches().await?);
    }
    let own = |name: &str| exact.contains(name) || prefixes.iter().any(|p| name.starts_with(p));
    let driver = state.run_manager.delivery_driver();
    let mut found = Vec::new();
    let folders = load_probed_project_folders(store, project_id, 0).await?;
    for folder in folders.iter().filter(|f| f.is_git_repo == Some(true)) {
        // The target a session launched with, else the folder's own.
        let bound = bindings.iter().find(|b| b.folder_id == folder.id);
        let bound = bound.and_then(|b| b.target_branch.clone());
        let fallback = (folder.default_target_branch.clone()).or_else(|| folder.git_branch.clone());
        let Some(target) = bound.or(fallback) else {
            continue;
        };
        let read = driver.undelivered_branches(&folder.path, &target, APP_BRANCH_PREFIX);
        let branches = read.await.unwrap_or_else(|err| {
            tracing::warn!(error = %err, "undelivered branches not read");
            Vec::new()
        });
        found.extend(branches.into_iter().filter(|b| own(&b.branch)));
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
                if !store.db().set_project_archived(at).await? {
                    let why = format!(
                        "Project '{}' cannot be archived yet: it has no saved settings. Edit the \
                         project once, then archive it.",
                        entry.name
                    );
                    return Err(Spec002ApiError::conflict(why, Vec::new()));
                }
                true
            }
            None => false,
        },
        Kind::Session => {
            let sid = SessionId::new(&id);
            let found = find_session_store(&state, &sid, true).await?;
            let (entry, _) = found.into_write_result(format!("Session '{id}' not found"))?;
            let store = open_project_store_for_write(&state, &entry.root_path).await?;
            if req.archived {
                let tree = store.db().session_tree(&sid, None).await?;
                if let Some(live) = tree.iter().find(|s| !is_ended(s.status)) {
                    let why = format!(
                        "Session '{}' has not ended yet. Stop it or let it finish, then archive \
                         it.",
                        live.title
                    );
                    return Err(Spec002ApiError::conflict(why, Vec::new()));
                }
            }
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
    recover(state, target, false, false).await
}

/// The body (a [`PurgeRequest`], `null` or empty) may ask a project's purge to delete its
/// records too; only the person does, in Recently Deleted.
async fn purge(
    State(state): State<AppState>,
    target: Target,
    body: axum::body::Bytes,
) -> Result<Response, Spec002ApiError> {
    let invalid =
        |why: String| Spec002ApiError::unprocessable(format!("Invalid body: {why}"), Vec::new());
    let records = if body.trim_ascii().is_empty() {
        false
    } else {
        // Only an object (or `null`): serde would read a struct from an array too.
        let value: serde_json::Value =
            serde_json::from_slice(&body).map_err(|err| invalid(err.to_string()))?;
        if !(value.is_object() || value.is_null()) {
            return Err(invalid("it must be a JSON object".to_owned()));
        }
        let request: Option<PurgeRequest> =
            serde_json::from_value(value).map_err(|err| invalid(err.to_string()))?;
        request.and_then(|r| r.delete_records).unwrap_or(false)
    };
    if records && target.0.0 != Kind::Project {
        let why = "Only a project has records to delete with its purge.";
        return Err(Spec002ApiError::unprocessable(why, Vec::new()));
    }
    recover(state, target, true, records).await
}

/// Puts a deleted thing back as it was, forgetting the branches chosen at its delete, or with
/// `purge` purges it for good at once with those branches. A purged project's entry goes, and
/// with it its share of the consumption dashboard; its folder stays, and its records
/// (`.prometheon`) too unless `delete_records`.
async fn recover(
    state: AppState,
    AxumPath((kind, id)): Target,
    purge: bool,
    delete_records: bool,
) -> Result<Response, Spec002ApiError> {
    let done = match kind {
        Kind::Flow | Kind::Agent => {
            let path = AxumPath((format!("{kind:?}").to_lowercase(), id));
            return if purge {
                (definition_trash::purge_deleted_item_handler(State(state), path).await)
                    .map(IntoResponse::into_response)
            } else {
                definition_trash::restore_deleted_item_handler(State(state), path).await
            };
        }
        Kind::Project if !purge => {
            (state.db.restore_removed_workspace(&ProjectId::new(&id))).await?
        }
        Kind::Project => {
            let removed = state.db.list_removed_workspace_marks().await?;
            let Some((entry, _)) = removed.into_iter().find(|(e, _)| e.id.as_str() == id) else {
                return answer(false, kind, &id);
            };
            // Checked before anything goes, so a refusal (409) changes nothing.
            let records = if delete_records {
                crate::project_records::prepare(&state, &entry).await?
            } else {
                None
            };
            if let Some(records) = records {
                // The chosen branches are read from the store before it goes, and deleted
                // after Git has forgotten the worktrees that were inside the records.
                let branches = chosen_project_branches(&state, &entry).await?;
                state.workspaces.evict(&entry.root_path).await;
                crate::project_records::delete(&state, &entry, records).await?;
                // A retry after a delete that failed midway has no store left to read them
                // from: the pairs ticked at the delete go as they are (only the app's
                // branches, never one in use).
                let chosen = state.db.removed_delete_branches(&entry.id).await?;
                let found = branches.map_or_else(
                    || {
                        (chosen.iter())
                            .map(|c| UndeliveredBranch {
                                folder: c.folder.clone(),
                                branch: c.branch.clone(),
                                undelivered_commits: 0,
                            })
                            .collect()
                    },
                    |(found, _)| found,
                );
                if !chosen.is_empty() {
                    // A retry pruned only the root: Git first forgets, in each ticked branch's
                    // folder, the worktrees that were inside the records.
                    let folders: BTreeSet<&Path> =
                        chosen.iter().map(|c| c.folder.as_path()).collect();
                    for folder in folders {
                        let prune = ["worktree", "prune"];
                        let _ = crate::session_driver::git_text(folder, &prune).await;
                    }
                    delete_chosen(&state, found, &chosen).await;
                    state.db.set_removed_delete_branches(&entry.id, &[]).await?;
                }
            } else {
                delete_removed_project_branches(&state, &entry).await?;
                state.workspaces.evict(&entry.root_path).await;
            }
            // Only once the records are gone: a failed delete keeps the project for a retry.
            state.db.forget_removed_workspace(&entry.id).await?
        }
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
            if purge {
                purge_with_branches(&state, &store, &sid).await?
            } else {
                let back = store.db().set_session_mark(&sid, true, None).await?;
                store.db().set_purge_branches(&sid, &[]).await?;
                back
            }
        }
    };
    answer(done, kind, &id)
}

/// Deletes the branches chosen at the removal of the project `entry`, then forgets the choice.
/// A store that cannot be opened keeps them, and the choice, for a later purge.
pub(crate) async fn delete_removed_project_branches(
    state: &AppState,
    entry: &WorkspaceListEntry,
) -> Result<(), Spec002ApiError> {
    if let Some((found, chosen)) = chosen_project_branches(state, entry).await? {
        delete_chosen(state, found, &chosen).await;
        state.db.set_removed_delete_branches(&entry.id, &[]).await?;
    }
    Ok(())
}

/// The branches found for the removed project `entry` and those chosen at its removal; `None`
/// when none was chosen or its store cannot be opened.
async fn chosen_project_branches(
    state: &AppState,
    entry: &WorkspaceListEntry,
) -> Result<Option<(Vec<UndeliveredBranch>, Vec<ChosenBranch>)>, Spec002ApiError> {
    let chosen = state.db.removed_delete_branches(&entry.id).await?;
    if chosen.is_empty() {
        return Ok(None);
    }
    let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? else {
        return Ok(None);
    };
    let sessions = store.db().list_sessions(None).await?;
    let found = app_branches(state, &store, Some(&entry.id), &sessions, true).await?;
    Ok(Some((found, chosen)))
}

/// Purges the deleted session `sid` ([`purge_session`]) with the branches chosen at its delete.
async fn purge_with_branches(
    state: &AppState,
    store: &WorkspaceStore,
    sid: &SessionId,
) -> Result<bool, Spec002ApiError> {
    let chosen = store.db().purge_branches(sid).await?;
    if !chosen.is_empty() {
        let tree = store.db().session_tree_with_deleted(sid).await?;
        let pid = tree.first().and_then(|s| s.project_id.clone());
        let found = app_branches(state, store, pid.as_ref(), &tree, false).await?;
        delete_chosen(state, found, &chosen).await;
    }
    purge_session(state, store, sid).await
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
/// usage kept as day totals, the branches chosen at their delete deleted) and trashed flows and
/// agents. A removed project leaves the list and its chosen branches go; its entry stays for
/// the consumption dashboard until the person purges it. Folders stay, and a project's records
/// too: this purge never deletes them (`PurgeRequest::delete_records`). Run by the daemon at
/// start and daily, never by a GET; idempotent. Returns how many it purged.
pub async fn purge_expired(state: &AppState, now: i64) -> usize {
    let mut purged = 0_usize;
    for (entry, at) in state
        .db
        .list_removed_workspace_marks()
        .await
        .unwrap_or_default()
    {
        if is_soft_delete_expired(at, now)
            && let Err(err) = delete_removed_project_branches(state, &entry).await
        {
            tracing::warn!(project = %entry.id, error = %err.0.detail, "branches not deleted");
        }
    }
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
            match Box::pin(purge_with_branches(state, &store, sid)).await {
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
