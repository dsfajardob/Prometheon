//! `GET /api/attention` (FTR-ATTENTION): what waits for the person, what they should only know
//! and "What happened", as one [`AttentionSnapshot`].
//!
//! The daemon only reads facts: the sessions that have not ended and the gates that still hold
//! them from every known workspace (each store opened read-only, without its lock), the holds at
//! a breakpoint kept in memory, the triggers that could not start, the global agents and the
//! models their CLI no longer lists. [`derive_attention_snapshot`] decides every row, sentence,
//! button and the order. A GET: it writes nothing and starts nothing, and a workspace or a
//! catalog that cannot be read is left out with a warning while the rest still shows.

use axum::{Json, Router, extract::State, routing::get};
use flow_contracts::{
    AgentProfile, AttentionSnapshot, OpenGate, Session, session_runtime::HeldBreakpoint,
};
use flow_engine::attention::{
    AttentionSources, BlockedTriggerFact, RemovedModelFact, derive_attention_snapshot,
};

use crate::{
    catalog_routes::removed_model_facts, error::DaemonError, projects_db::WorkspaceListEntry,
    routes::AppState, sessions_db::gate_closed_by, triggers_service::blocked_trigger_facts,
    workspace_stores::WorkspaceLookup,
};

/// The attention route (nested under `/api`).
pub fn attention_router() -> Router<AppState> {
    Router::new().route("/attention", get(get_attention))
}

async fn get_attention(State(state): State<AppState>) -> Json<AttentionSnapshot> {
    Json(read_attention(&state).await)
}

/// The facts of one read, owned: one list per part of [`AttentionSources`] that is read.
#[derive(Default)]
struct Collected {
    sessions: Vec<Session>,
    gates: Vec<OpenGate>,
    breakpoints: Vec<HeldBreakpoint>,
    triggers: Vec<BlockedTriggerFact>,
    removed_models: Vec<RemovedModelFact>,
    agents: Vec<AgentProfile>,
}

impl Collected {
    /// Adds the facts of the workspace `entry`; one whose store is not open is left out.
    async fn read_workspace(
        &mut self,
        state: &AppState,
        entry: &WorkspaceListEntry,
    ) -> Result<(), DaemonError> {
        let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? else {
            return Ok(());
        };
        let db = store.db();
        let sessions = db
            .list_sessions_waiting(Some((&entry.id, &entry.name)))
            .await?;
        let gates = db.list_open_gates().await?;
        let triggers = blocked_trigger_facts(db, entry).await?;
        // A gate holds while its session was read and neither ended nor dropped what it asks.
        let holds = |g: &OpenGate| {
            let session = sessions.iter().find(|s| s.id == g.session_id);
            session.is_some_and(|s| gate_closed_by(s, g).is_none())
        };
        self.gates.extend(gates.into_iter().filter(holds));
        self.sessions.extend(sessions);
        self.triggers.extend(triggers);
        Ok(())
    }
}

/// Reads the facts of every known workspace and of the definition files and derives the
/// snapshot from them. Never fails: what cannot be read is left out with a warning.
pub(crate) async fn read_attention(state: &AppState) -> AttentionSnapshot {
    let mut facts = Collected::default();
    let entries = state.db.list_workspaces().await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "known workspaces unreadable; Needs you lists none");
        Vec::new()
    });
    for entry in &entries {
        if let Err(err) = facts.read_workspace(state, entry).await {
            tracing::warn!(workspace = %entry.root_path.display(), error = %err, "workspace unreadable; skipped in Needs you");
        }
    }
    facts.breakpoints = state.session_drivers.held.undecided();
    facts.agents = state.db.list_agents().await.unwrap_or_else(|err| {
        tracing::warn!(error = %err, "agents unreadable; skipping their items");
        Vec::new()
    });
    // A broken catalog.json must not hide the rest of "Needs you".
    match removed_model_facts(state, &facts.agents).await {
        Ok(removed) => facts.removed_models = removed,
        Err(err) => {
            tracing::warn!(error = ?err, "catalog unreadable; skipping removed-model items")
        }
    }
    derive_attention_snapshot(&AttentionSources {
        sessions: &facts.sessions,
        gates: &facts.gates,
        breakpoints: &facts.breakpoints,
        triggers: &facts.triggers,
        removed_models: &facts.removed_models,
        agents: &facts.agents,
        ..AttentionSources::default()
    })
}
