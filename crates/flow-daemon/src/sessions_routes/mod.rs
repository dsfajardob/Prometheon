//! HTTP routes for SPEC-003 sessions, turns, board cards, control lifecycle, pagination, and templates.

mod cards;
mod control;
mod failures;
mod launch;
mod new_branch;
mod pagination;
mod steps;
mod templates;
mod turns;

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{delete, get, patch, post},
};
use flow_contracts::{
    AgentId, AgentProfile, FieldValidationError, LinkedFolder, ProjectId, Session, SessionId,
    SessionStatus,
};

use crate::{
    agent_configs::preconfigured_agent_profiles,
    error::{DaemonError, Spec002ApiError},
    folder_probe::probe_existing_folder,
    projects_db::WorkspaceListEntry,
    projects_routes::{
        default_workspace_record, list_agents_for_scope, open_project_store_for_write,
    },
    routes::AppState,
    sessions_db::{compute_session_status, keeps_ended_status},
    workspace_stores::{WorkspaceSearch, WorkspaceStore},
};

pub(crate) use cards::{
    CardDraftsApply, MAX_CARD_COMMENT_CHARS, RequestedCardsError, add_requested_card_drafts,
    add_session_card, apply_card_drafts, card_refused, card_round_limit, card_routing,
    cards_step_session_eligible, check_card_text, locked_code, owner_routes, return_card_from_chat,
    update_session_card_once,
};
pub(crate) use control::{
    open_gates_state, pause_inside, pause_session_as_coordinator, pause_with_parent, purge_session,
    resume_with_parent, stop_inside, stop_session_now_as, stop_with_parent, wake_driver,
};
pub(crate) use failures::card_failures;
pub(crate) use launch::{
    ChildLaunch, attached_by_person, create_session_as, data_url_mime, decode_attachments,
    launch_session, load_launch_flow, preflight_session,
};
pub(crate) use templates::{collect_session_docs, validate_session_template_config};
pub(crate) use turns::{answer_locked_spec, locked_spec_waits};

use cards::{
    add_card_dependency, create_session_card, delete_session_card, get_session_routes,
    remove_card_dependency, requeue_taken_back_cards, retry_card_merge, return_session_card,
    sync_turn_cards, update_session_card,
};
use control::{
    cancel_session, compare_two_sessions, delete_session, finish_session, get_session,
    get_session_plan, get_session_rounds, pause_session, resume_session, start_round_now,
    stop_rounds, stop_session_now, update_session, update_session_yolo,
};
use launch::{LAUNCH_BODY_LIMIT, create_session, list_sessions};
use pagination::{list_events_page, list_runs_page};
use templates::{
    copy_session_to_project, export_session_template, import_session_template,
    list_session_templates, revise_session_spec,
};
use turns::{
    create_session_turn, delete_session_turn, get_session_turn, go_on_anyway, retry_session_turn,
    retry_with_comment, revise_checked_step, update_session_turn,
};

/// Builds the sub-router for SPEC-003 sessions, personalized turns and board cards (nested
/// under `/api`).
pub fn sessions_router() -> Router<AppState> {
    Router::new()
        .route("/session-templates", get(list_session_templates))
        .route("/session-templates/import", post(import_session_template))
        .route(
            "/session-templates/{id}/export",
            get(export_session_template),
        )
        .route(
            "/sessions",
            get(list_sessions)
                .merge(post(create_session).layer(DefaultBodyLimit::max(LAUNCH_BODY_LIMIT))),
        )
        .route("/sessions/preflight", post(preflight_session))
        .route("/runs", get(list_runs_page))
        .route("/events", get(list_events_page))
        .route("/sessions/compare", get(compare_two_sessions))
        .route(
            "/sessions/{id}",
            get(get_session)
                .patch(update_session)
                .delete(delete_session),
        )
        .route("/sessions/{id}/yolo", patch(update_session_yolo))
        .route("/sessions/{id}/turns", post(create_session_turn))
        .route(
            "/sessions/{id}/turns/{turn_id}",
            get(get_session_turn)
                .patch(update_session_turn)
                .delete(delete_session_turn),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/retry",
            post(retry_session_turn),
        )
        .route(
            "/sessions/{id}/steps/{step_id}",
            patch(steps::update_session_step),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/go-on-anyway",
            post(go_on_anyway),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/retry-with-comment",
            post(retry_with_comment),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/revise",
            post(revise_checked_step),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/sync-cards",
            post(sync_turn_cards),
        )
        .route("/sessions/{id}/cards", post(create_session_card))
        .route(
            "/sessions/{id}/cards/requeue-taken-back",
            post(requeue_taken_back_cards),
        )
        .route(
            "/sessions/{id}/cards/{card_id}",
            patch(update_session_card).delete(delete_session_card),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/return",
            post(return_session_card),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/retry-merge",
            post(retry_card_merge),
        )
        .route("/sessions/{id}/plan", get(get_session_plan))
        .route("/sessions/{id}/rounds", get(get_session_rounds))
        .route("/sessions/{id}/rounds/start-now", post(start_round_now))
        .route("/sessions/{id}/rounds/stop", post(stop_rounds))
        .route("/sessions/{id}/routes", get(get_session_routes))
        .route(
            "/sessions/{id}/cards/{card_id}/dependencies",
            post(add_card_dependency),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/dependencies/{depends_on_code}",
            delete(remove_card_dependency),
        )
        .route(
            "/sessions/{id}/copy-to-project",
            post(copy_session_to_project),
        )
        .route("/sessions/{id}/spec/revise", post(revise_session_spec))
        .route("/sessions/{id}/pause", post(pause_session))
        .route("/sessions/{id}/stop-now", post(stop_session_now))
        .route("/sessions/{id}/resume", post(resume_session))
        .route("/sessions/{id}/cancel", post(cancel_session))
        .route("/sessions/{id}/finish", post(finish_session))
        .merge(crate::gates_routes::gates_router())
        .merge(crate::breakpoints_routes::breakpoints_router())
}

/// Recomputes the session's status after a route write. A status the driver set when it
/// ended the session is kept unless the write changed a turn's status (the user reopens).
pub(super) fn recompute_status_preserving_explicit_pause(
    session: &mut Session,
    turn_status_changed: bool,
) {
    if !turn_status_changed && keeps_ended_status(session) {
        return;
    }
    let computed = compute_session_status(&session.turns, &session.cards);
    let explicit_pause_active = !turn_status_changed
        && session.status == SessionStatus::Paused
        && computed == SessionStatus::Running;
    if !explicit_pause_active {
        session.status = computed;
    }
}

pub(crate) async fn load_agents_vec_for_scope(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Vec<AgentProfile>, Spec002ApiError> {
    let mut by_id: BTreeMap<AgentId, AgentProfile> = preconfigured_agent_profiles()
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();
    for agent in list_agents_for_scope(state, project_id).await? {
        by_id.insert(agent.id.clone(), agent);
    }
    Ok(by_id.into_values().collect())
}

pub(super) async fn load_agents_by_name_lower(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<HashMap<String, AgentProfile>, Spec002ApiError> {
    let agents = list_agents_for_scope(state, project_id).await?;
    Ok(agents
        .into_iter()
        .map(|agent| (agent.name.trim().to_lowercase(), agent))
        .collect())
}

pub(crate) async fn find_session_store(
    state: &AppState,
    session_id: &SessionId,
    for_write: bool,
) -> Result<WorkspaceSearch<(WorkspaceListEntry, Session)>, Spec002ApiError> {
    state
        .workspaces
        .search(&state.db, for_write, |entry, store| async move {
            Ok(store
                .db()
                .get_session(session_id, Some((&entry.id, &entry.name)))
                .await?
                .map(|s| (entry, s)))
        })
        .await
}

pub(crate) async fn find_session_store_for_write(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(Arc<WorkspaceStore>, Session), Spec002ApiError> {
    let (entry, session) = find_session_store(state, session_id, true)
        .await?
        .into_write_result(format!("Session '{session_id}' not found"))?;
    let store = open_project_store_for_write(state, &entry.root_path).await?;
    // Opening the store for writing may have changed the session (interrupted work fails),
    // so the version a write is checked against is read from the writable store.
    let project = Some((&entry.id, entry.name.as_str()));
    let reread = store.db().get_session(session_id, project).await?;
    Ok((store, reread.unwrap_or(session)))
}

/// How many times in all a request tries its session write when each one meets another write:
/// enough for a few dozen writers of one session at once (each round lands one of them).
pub(super) const SESSION_WRITE_TRIES: usize = 32;

/// Writes `session` over the version `read`: `Ok(None)` when another write came first since
/// (the caller reads the session again and redoes its change), 404 when it is gone.
pub(super) async fn write_session(
    store: &WorkspaceStore,
    session: &Session,
    read: i64,
) -> Result<Option<Session>, Spec002ApiError> {
    match store.db().update_session(session, read).await {
        Err(DaemonError::Conflict { .. }) => Ok(None),
        written => written?.map(Some).ok_or_else(|| {
            Spec002ApiError::not_found(format!("Session '{}' not found", session.id))
        }),
    }
}

/// The sessions a request's change is tried on: the one it read first, then, each time its own
/// write met another write ([`write_session`] answered `Ok(None)`), the session read again, at
/// most [`SESSION_WRITE_TRIES`] in all. Past that, 409: the session kept changing. Every other
/// answer of a try, a refusal too, ends the request as it is.
pub(super) struct SessionTries<'a> {
    store: &'a WorkspaceStore,
    first: Option<Session>,
    id: SessionId,
    /// The project it was read in, as `find_session_store_for_write` names it.
    project: Option<(ProjectId, String)>,
    left: usize,
}

impl<'a> SessionTries<'a> {
    pub(super) fn new(store: &'a WorkspaceStore, first: Session) -> Self {
        let project = (first.project_id.clone()).map(|id| (id, first.project_name.clone()));
        Self {
            store,
            id: first.id.clone(),
            first: Some(first),
            project,
            left: SESSION_WRITE_TRIES,
        }
    }

    pub(super) async fn next(&mut self) -> Result<Session, Spec002ApiError> {
        let Some(left) = self.left.checked_sub(1) else {
            let why = "The session kept changing; try again";
            let field = field_err("updated_at_utc_ms", "session_kept_changing", why);
            return Err(Spec002ApiError::conflict(why, vec![field]));
        };
        self.left = left;
        if let Some(first) = self.first.take() {
            return Ok(first);
        }
        // A random wait, longer after each lost round, so writers that met do not meet again.
        let tried = u64::try_from(SESSION_WRITE_TRIES - left).unwrap_or(1);
        let wait = std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), tried);
        tokio::time::sleep(std::time::Duration::from_millis(wait % (tried * 2))).await;
        let named = (self.project.as_ref()).map(|(id, name)| (id, name.as_str()));
        let again = self.store.db().get_session(&self.id, named).await?;
        again.ok_or_else(|| Spec002ApiError::not_found(format!("Session '{}' not found", self.id)))
    }
}

pub(super) async fn probe_linked_folders(mut folders: Vec<LinkedFolder>) -> Vec<LinkedFolder> {
    for folder in &mut folders {
        probe_existing_folder(folder, false).await;
    }
    folders
}

pub(crate) async fn load_probed_project_folders(
    store: &WorkspaceStore,
    project_id: Option<&ProjectId>,
    fallback_ts: i64,
) -> Result<Vec<LinkedFolder>, Spec002ApiError> {
    let folders = match store.db().get_workspace_project().await? {
        Some(record) => record.linked_folders,
        None => project_id.map_or_default(|pid| {
            default_workspace_record(&store.paths().workspace_root, fallback_ts, pid).linked_folders
        }),
    };
    Ok(probe_linked_folders(folders).await)
}

pub(super) fn trim_opt(raw: Option<String>) -> Option<String> {
    raw.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

pub(super) fn field_err(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> FieldValidationError {
    FieldValidationError {
        field: field.into(),
        code: code.to_owned(),
        message: message.into(),
    }
}

pub(super) fn unprocessable_field(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> Spec002ApiError {
    let msg = message.into();
    Spec002ApiError::unprocessable(msg.clone(), vec![field_err(field, code, msg)])
}

pub(super) fn conflict_field(
    field: impl Into<String>,
    code: &str,
    message: impl Into<String>,
) -> Spec002ApiError {
    let msg = message.into();
    Spec002ApiError::conflict(msg.clone(), vec![field_err(field, code, msg)])
}
