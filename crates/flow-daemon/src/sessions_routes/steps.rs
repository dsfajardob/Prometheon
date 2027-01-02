//! Changing a step of a session before it runs (`PATCH /api/sessions/{id}/steps/{step_id}`).

use std::collections::{BTreeMap, BTreeSet};

use crate::error::DaemonError;
use axum::{
    Json,
    extract::{Path as AxumPath, State},
};
use flow_contracts::{
    ActivityLevel, AgentId, AgentProfile, HarnessDescriptor, HarnessId, NodeId, Session, SessionId,
    StepId, UpdateSessionStepRequest, now_utc_ms,
};
use flow_engine::{
    flow_validation::ValidationContext,
    session_engine::step_edit::{StepEditError, edit_session_step, new_launch_problems},
};

use crate::{
    error::Spec002ApiError, routes::AppState, secret_scan::ensure_no_secret,
    sessions_db::make_activity_item_at, workspace_stores::WorkspaceStore,
};

use super::{SessionTries, control::with_stopped_by, field_err, find_session_store_for_write};

fn refused(err: StepEditError) -> Spec002ApiError {
    match err {
        StepEditError::NotFound(why) => Spec002ApiError::not_found(why),
        StepEditError::Locked(lock) => {
            let why = lock.reason();
            let field = field_err("step", "step_locked", &why);
            Spec002ApiError::conflict(why, vec![field])
        }
        StepEditError::Invalid(fields) => {
            let why = fields.first().map_or_else(
                || "The step change is not valid".to_owned(),
                |f| f.message.clone(),
            );
            Spec002ApiError::unprocessable(why, fields)
        }
    }
}

/// What a launch checks a flow against, as the daemon knows it now: the agents (the app's and
/// the session's project's), the CLI descriptors and which CLIs are installed. Read only.
struct LaunchFacts {
    agents: BTreeMap<AgentId, AgentProfile>,
    harnesses: BTreeMap<HarnessId, HarnessDescriptor>,
    installed: BTreeSet<HarnessId>,
    none_off: BTreeSet<NodeId>,
}

impl LaunchFacts {
    async fn read(
        state: &AppState,
        store: &WorkspaceStore,
        session: &Session,
    ) -> Result<Self, Spec002ApiError> {
        let database = |err: String| Spec002ApiError::from(DaemonError::Database(err));
        let mut agents: BTreeMap<AgentId, AgentProfile> = (state.db.list_agents().await)
            .map_err(|e| database(e.to_string()))?
            .into_iter()
            .map(|a| (a.id.clone(), a))
            .collect();
        if let Some(project) = &session.project_id {
            let own = store.db().list_project_agents(project).await?;
            agents.extend(own.into_iter().map(|a| (a.id.clone(), a)));
        }
        let harnesses = (state.harness_registry.descriptors().into_iter())
            .map(|d| (d.harness_id.clone(), d))
            .collect();
        let installed = (state.detection_cache.get().await.into_iter())
            .filter(|d| d.installed)
            .map(|d| d.harness_id)
            .collect();
        Ok(Self {
            agents,
            harnesses,
            installed,
            none_off: BTreeSet::new(),
        })
    }

    fn ctx(&self) -> ValidationContext<'_> {
        ValidationContext {
            agents: &self.agents,
            harnesses: &self.harnesses,
            installed_harnesses: &self.installed,
            disabled_nodes: &self.none_off,
        }
    }
}

/// Changes a step of the session that has not started: its output, its talking turns, what it
/// takes, its handoffs and the talk lines between its agents, in the flow as the session launched
/// it. The pure rules refuse a step that started (409) and a change that is not valid, that
/// leaves a flow that does not compile or that a launch would refuse (422). The session is read,
/// checked and written, with a line on the turn saying what changed, under the lock its driver
/// starts a step under: a step starts on the flow before the change or after it, never between.
/// The live driver, told before the lock is let go, reads the changed flow before it starts
/// anything; its runs and step checkers go on. The answer does not wait for it.
pub(super) async fn update_session_step(
    State(state): State<AppState>,
    AxumPath((id, step_raw)): AxumPath<(String, String)>,
    Json(req): Json<UpdateSessionStepRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let session_id = SessionId::new(id);
    let step_id = StepId::from(step_raw);
    ensure_no_secret(&req)
        .map_err(|e| Spec002ApiError::unprocessable("The step change holds a secret", vec![e]))?;
    let control = state.session_drivers.control(&session_id);
    let held = control.lock().await;
    let (store, session) = find_session_store_for_write(&state, &session_id).await?;
    let facts = LaunchFacts::read(&state, &store, &session).await?;
    let mut tries = SessionTries::new(&store, session);
    let saved = loop {
        let session = tries.next().await?;
        let read = session.updated_at_utc_ms;
        let edit = edit_session_step(&session, &step_id, &req).map_err(refused)?;
        let problems = new_launch_problems(&session, &edit.session, &facts.ctx());
        if !problems.is_empty() {
            return Err(refused(StepEditError::Invalid(problems)));
        }
        let mut next = edit.session;
        let now = now_utc_ms();
        if let Some(turn) = next.turns.iter_mut().find(|t| t.id == edit.turn_id) {
            let text = format!("Changed before it ran: {}", edit.changed.join(", "));
            turn.activity
                .push(make_activity_item_at(ActivityLevel::Info, text, now));
        }
        next.updated_at_utc_ms = now;
        // The flow as launched is its own column: it is written with the session, or not at all.
        match store.db().update_session_and_snapshot(&next, read).await {
            Err(DaemonError::Conflict { .. }) => {}
            Ok(Some(saved)) => break saved,
            Ok(None) => {
                return Err(Spec002ApiError::not_found(format!(
                    "Session '{session_id}' not found"
                )));
            }
            Err(err) => return Err(err.into()),
        }
    };
    state.session_drivers.reload_steps(&session_id);
    drop(held);
    Ok(Json(with_stopped_by(&store, saved).await?))
}
