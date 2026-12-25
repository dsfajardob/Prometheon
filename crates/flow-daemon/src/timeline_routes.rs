#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! FTR-TIMELINE read routes: the turn line, the session timeline, a card's timeline and the
//! replay of a session. Each is computed from the workspace store's rows on every request,
//! with nothing cached; the store is opened read-only and no route starts a process or writes.

use std::collections::{BTreeMap, BTreeSet};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::get,
};
use flow_contracts::{
    AgentId, CardId, CardTimelineResponse, EventFilter, EventStore as _, NodeId, Session,
    SessionId, SessionReplayResponse, SessionTimelineResponse, StoredEvent, TurnLineResponse,
    now_utc_ms,
};
use flow_engine::{
    TimelineSources, project_card_timeline, project_replay, project_session_timeline,
    project_turn_line,
};

use crate::{
    error::{DaemonError, Spec002ApiError},
    invocations_routes::{InvocationScope, read_invocations},
    routes::AppState,
    session_export::find_session_ro,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

const EVENT_PAGE: u32 = 1000;

pub fn timeline_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/turn-line", get(get_turn_line))
        .route("/sessions/{id}/timeline", get(get_session_timeline))
        .route("/sessions/{id}/replay", get(get_session_replay))
        .route("/cards/{id}/timeline", get(get_card_timeline))
}

/// Every stored event of the session, oldest first.
async fn session_events(
    store: &WorkspaceStore,
    sid: &SessionId,
) -> Result<Vec<StoredEvent>, DaemonError> {
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let (mut out, mut since) = (Vec::new(), 0_u64);
    loop {
        let page = store
            .db()
            .event_store()
            .replay(&filter, since, EVENT_PAGE)
            .await?;
        let full = page.len() == usize::try_from(EVENT_PAGE).unwrap_or(usize::MAX);
        let Some(last) = page.last() else { break };
        since = last.seq;
        out.extend(page);
        if !full {
            break;
        }
    }
    Ok(out)
}

/// The names of a session's lanes: node id to agent name (and code node label), agent id to
/// agent name, and the nodes that run code.
struct SessionNames {
    nodes: BTreeMap<NodeId, String>,
    agents: BTreeMap<AgentId, String>,
    code_nodes: BTreeSet<NodeId>,
}

fn session_names(session: &Session) -> SessionNames {
    let flow = session.launch_snapshot.as_ref().map(|l| &l.flow);
    let mut names = SessionNames {
        nodes: BTreeMap::new(),
        agents: BTreeMap::new(),
        code_nodes: BTreeSet::new(),
    };
    for binding in flow.iter().flat_map(|f| &f.agents) {
        names
            .nodes
            .insert(binding.node_id.clone(), binding.label.clone());
        if let Some(agent_id) = &binding.agent_id {
            names.agents.insert(agent_id.clone(), binding.label.clone());
        }
    }
    for code in flow.iter().flat_map(|f| f.code_nodes.iter().flatten()) {
        names.nodes.insert(code.node_id.clone(), code.label.clone());
        names.code_nodes.insert(code.node_id.clone());
    }
    for agent in session.turns.iter().flat_map(|t| &t.agents) {
        if let Some(agent_id) = &agent.agent_id {
            (names.agents.entry(agent_id.clone())).or_insert_with(|| agent.agent_name.clone());
        }
    }
    names
}

async fn get_turn_line(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<TurnLineResponse>> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_ro(&state, &sid).await?;
    let events = session_events(&store, &sid).await?;
    let names = session_names(&session).nodes;
    let live = session.active_turn_id.as_ref();
    Ok(Json(project_turn_line(
        &session.turns,
        &events,
        live,
        names,
    )))
}

pub(crate) async fn get_session_timeline(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<SessionTimelineResponse>> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_ro(&state, &sid).await?;
    let events = session_events(&store, &sid).await?;
    let invocations = read_invocations(store.db(), InvocationScope::Session, sid.as_str()).await?;
    let names = session_names(&session);
    let sources = TimelineSources {
        events: &events,
        invocations: &invocations,
        stored_spans: &session.timeline,
        node_names: &names.nodes,
        agent_names: &names.agents,
        code_nodes: &names.code_nodes,
        now_utc_ms: now_utc_ms(),
    };
    Ok(Json(project_session_timeline(&sources)))
}

pub(crate) async fn get_session_replay(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<SessionReplayResponse>> {
    let sid = SessionId::new(id);
    let (store, _) = find_session_ro(&state, &sid).await?;
    let events = session_events(&store, &sid).await?;
    let rounds = store.db().list_session_rounds(&sid).await?;
    Ok(Json(project_replay(&events, &rounds)))
}

async fn get_card_timeline(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<CardTimelineResponse>> {
    let cid = CardId::new(id);
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let cid = cid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                let sessions = store.db().list_sessions(project).await?;
                Ok((sessions.into_iter())
                    .find(|s| s.cards.iter().any(|c| c.id == cid))
                    .map(|s| (store, s)))
            }
        })
        .await?;
    let (store, session) = found.into_write_result(format!("Card '{cid}' not found"))?;
    let events = session_events(&store, &session.id).await?;
    let invocations =
        read_invocations(store.db(), InvocationScope::Session, session.id.as_str()).await?;
    let names = session_names(&session);
    Ok(Json(project_card_timeline(
        &cid,
        &events,
        &invocations,
        &names.agents,
    )))
}
