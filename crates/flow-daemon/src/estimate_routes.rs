//! Estimates on request (FTR-ESTIMATE): `GET /api/sessions/{id}/estimate` answers a session's
//! cards still to do, computed now, with what each card's runs took so far, and
//! `GET /api/flows/{id}/pre-run-estimate?project_id=` answers one card of each size before a
//! session of the flow has cards. Both only read: the workspace store through its read-only
//! open (no lock, no schema upgrade, no `.prometheon/` created), the agents from the app's
//! index and that store, prices and size defaults from the harness definition files.

use std::{collections::BTreeMap, num::NonZeroU32, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, FlowId, HarnessId, ProjectId, SessionId,
    session_runtime::{PreRunEstimateResponse, SessionEstimateResponse},
};
use flow_engine::session_engine::estimates::{CardContext, estimate_session, pre_run_estimate};
use serde::Deserialize;

use crate::{
    error::{DaemonError, Spec002ApiError},
    flow_configs::{load_flow_config_document, load_flow_template_config_document},
    routes::AppState,
    session_estimates::{
        flow_card_agent, load_actuals, load_history, model_price, session_estimate,
    },
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

/// The estimate routes (nested under `/api`).
pub fn estimate_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/estimate", get(session_estimate_route))
        .route("/flows/{id}/pre-run-estimate", get(pre_run_estimate_route))
}

/// The CLI and model of each agent with a CLI: the app's, with those of the project whose store
/// is given on top. Read only.
async fn agent_clis(
    state: &AppState,
    project: Option<(&WorkspaceStore, &ProjectId)>,
) -> Result<BTreeMap<AgentId, (HarnessId, String)>, Spec002ApiError> {
    let mut agents: Vec<AgentProfile> = state.db.list_agents().await?;
    if let Some((store, pid)) = project {
        agents.extend(store.db().list_project_agents(pid).await?);
    }
    let cli = |p: AgentProfile| match p.runtime {
        AgentRuntimeConfig::CliHarness {
            provider, model, ..
        } => Some((p.id, (provider, model))),
        AgentRuntimeConfig::CustomProgram { .. } => None,
    };
    Ok(agents.into_iter().filter_map(cli).collect())
}

fn harnesses(clis: &BTreeMap<AgentId, (HarnessId, String)>) -> BTreeMap<AgentId, HarnessId> {
    (clis.iter())
        .map(|(a, (h, _))| (a.clone(), h.clone()))
        .collect()
}

async fn session_estimate_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionEstimateResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                let session = store.db().get_session(&sid, project).await?;
                Ok(session.map(|s| (entry, store, s)))
            }
        })
        .await?;
    let (entry, store, session) = found.into_write_result(format!("Session '{sid}' not found"))?;
    let clis = agent_clis(&state, Some((&store, &entry.id))).await?;
    let pool = store.db().pool();
    let history = load_history(pool).await.map_err(DaemonError::from)?;
    let registry = state.harness_registry.as_ref();
    let now = flow_contracts::now_utc_ms();
    let estimate = session_estimate(&session, &history, &harnesses(&clis), registry, now)
        .unwrap_or_else(|| estimate_session(&[], &BTreeMap::new(), NonZeroU32::MIN, now));
    let actuals = load_actuals(pool, &session, registry)
        .await
        .map_err(DaemonError::from)?;
    Ok(Json(SessionEstimateResponse { estimate, actuals }))
}

#[derive(Debug, Deserialize)]
struct PreRunQuery {
    project_id: Option<String>,
}

/// The project's store when it can be read as it is (no store yet, or one that would need an
/// upgrade, gives none).
async fn readable_store(
    state: &AppState,
    pid: &ProjectId,
) -> Result<Option<Arc<WorkspaceStore>>, Spec002ApiError> {
    let Some(entry) = state.db.get_workspace(pid).await? else {
        return Ok(None);
    };
    Ok(match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => Some(store),
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_) => None,
    })
}

async fn pre_run_estimate_route(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<PreRunQuery>,
) -> Result<Json<PreRunEstimateResponse>, Spec002ApiError> {
    let flow_id = FlowId::new(id);
    let flow = match state.db.get_flow(&flow_id).await? {
        Some(graph) => load_flow_config_document(&state.data_dir, &graph).await?,
        None => match load_flow_template_config_document(&state.data_dir, &flow_id).await {
            Err(DaemonError::NotFound(_)) => {
                return Err(Spec002ApiError::not_found(format!(
                    "Flow '{flow_id}' not found"
                )));
            }
            other => other?,
        },
    }
    .config;
    let pid = (query.project_id)
        .filter(|p| !p.trim().is_empty())
        .map(ProjectId::new);
    let store = match &pid {
        Some(pid) => readable_store(&state, pid).await?,
        None => None,
    };
    let (clis, history) = match (&store, &pid) {
        (Some(store), Some(pid)) => (
            agent_clis(&state, Some((store, pid))).await?,
            (load_history(store.db().pool()).await).map_err(DaemonError::from)?,
        ),
        (Some(_) | None, _) => (agent_clis(&state, None).await?, Vec::new()),
    };
    let Some(agent) = flow_card_agent(&flow, &harnesses(&clis)) else {
        return Ok(Json(PreRunEstimateResponse { sizes: Vec::new() }));
    };
    let profile_model = (agent.agent_id.as_ref())
        .and_then(|a| clis.get(a))
        .map(|(_, m)| m.clone());
    let model = (agent.model.clone())
        .or(profile_model)
        .filter(|m| !m.trim().is_empty());
    let registry = state.harness_registry.as_ref();
    let defaults =
        (agent.harness_id.as_ref()).and_then(|h| Some((h, registry.estimate_defaults(h)?)));
    let context = CardContext {
        session_id: None,
        project_id: pid.as_ref(),
        flow_id: Some(&flow_id),
        agent_id: agent.agent_id.as_ref(),
        model: model.as_deref(),
        size: flow_contracts::CardSize::S,
        defaults: defaults.as_ref().map(|(h, d)| (*h, d)),
        price: model_price(registry, agent.harness_id.as_ref(), model.as_deref()),
    };
    Ok(Json(pre_run_estimate(&context, &history)))
}
