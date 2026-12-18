//! Session breakpoints: where a session holds (`PUT /api/sessions/{id}/breakpoints`, kept on
//! the session and carried over to the next launch of its flow), the nodes held now
//! (`GET .../breakpoints/held`, also in "Needs you") and the person's decision on one
//! (`POST .../breakpoints/{bp_id}/resolve`). A hold lives as long as its run: the nodes held
//! now are kept in memory and their facts in the event log, so after a restart the resumed
//! run holds again.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use async_trait::async_trait;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use flow_contracts::{
    AttentionItem, AttentionKind, CardId, EventStore, FlowId, FlowNode, NewEvent, NodeId, NodeKind,
    OutputKind, ProjectId, RunId, Session, SessionEvent, SessionId, SessionTimelineSpan,
    TimelineSpanKind, TurnId, generate_prefixed_ulid, now_utc_ms,
    session_runtime::{
        Actor, BreakpointActionRequest, BreakpointId, BreakpointTarget, HeldBreakpoint,
        HeldBreakpointState, RunOverrideAudit, SetBreakpointsRequest,
    },
};
use flow_engine::{
    coordinator::{BreakpointDecision, BreakpointHandler, RunBreakpoints},
    session_engine::{
        breakpoints::{BreakpointPlan, BreakpointResolution},
        lifecycle::is_ended,
    },
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::{
    db::WorkspaceDb,
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    session_driver::{contract_for, edit_session},
    sessions_routes::find_session_store_for_write,
    workspace_stores::WorkspaceStore,
};

/// The breakpoint routes (nested under `/api`).
pub fn breakpoints_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/breakpoints", put(set_breakpoints))
        .route("/sessions/{id}/breakpoints/held", get(list_held))
        .route("/sessions/{id}/breakpoints/{bp_id}/resolve", post(resolve))
}

/// The nodes held at a breakpoint now, across sessions.
#[derive(Default)]
pub struct HeldBreakpoints(Mutex<BTreeMap<BreakpointId, Held>>);

struct Held {
    run_id: RunId,
    state: HeldBreakpointState,
    /// The run's plan as it started: a decision is checked against it before it is sent.
    plan: BreakpointPlan,
    /// `None` while the session is paused: the hold waits for the resumed run to hold again.
    decide: Option<oneshot::Sender<BreakpointDecision>>,
}

impl HeldBreakpoints {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<BreakpointId, Held>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Takes a hold out of the nodes held now when its wait ends or its run is stopped; a pause
/// keeps it, waiting for the resumed run.
struct Forget<'a>(&'a Holder, BreakpointId);

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        let (drain, stop) = &self.0.cut;
        let mut held = self.0.bp.held.lock();
        match held.get_mut(&self.1) {
            Some(entry) if drain.is_cancelled() && !stop.is_cancelled() => entry.decide = None,
            Some(_) | None => drop(held.remove(&self.1)),
        }
    }
}

/// Where a session's step run holds, before its run id is known.
#[derive(Clone)]
pub struct SessionBreakpoints {
    plan: BreakpointPlan,
    held: Arc<HeldBreakpoints>,
    store: Arc<WorkspaceStore>,
}

impl fmt::Debug for SessionBreakpoints {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let plan = &self.plan;
        f.debug_struct("SessionBreakpoints")
            .field("plan", plan)
            .finish_non_exhaustive()
    }
}

impl SessionBreakpoints {
    /// Where a step run of `session` over `nodes` holds, or `None` when it holds nowhere. A
    /// node skipped by hand gives an output of its own declared kind, else of the step's.
    #[must_use]
    pub fn for_step(
        session: &Session,
        (turn_id, card_id): (&TurnId, Option<&CardId>),
        nodes: &[FlowNode],
        step_kind: Option<OutputKind>,
        (held, store): (&Arc<HeldBreakpoints>, &Arc<WorkspaceStore>),
    ) -> Option<Self> {
        let targets = session.breakpoints.clone().unwrap_or_default();
        let step_mode = session.step_mode == Some(true);
        if targets.is_empty() && !step_mode {
            return None;
        }
        let step_kind = step_kind.unwrap_or(OutputKind::Any);
        let output_contracts = (nodes.iter())
            .map(|n| {
                let kind = match &n.kind {
                    NodeKind::Agent {
                        required_output, ..
                    } => required_output.unwrap_or(step_kind),
                    NodeKind::Code { output_kind, .. } => *output_kind,
                    NodeKind::Start {}
                    | NodeKind::End {}
                    | NodeKind::Input { .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::LoopController { .. }
                    | NodeKind::Router { .. } => step_kind,
                };
                (n.id.clone(), contract_for(kind))
            })
            .collect();
        let plan = BreakpointPlan {
            session_id: session.id.clone(),
            turn_id: Some(turn_id.clone()),
            card_id: card_id.cloned(),
            targets,
            step_mode,
            output_contracts,
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        };
        let (held, store) = (Arc::clone(held), Arc::clone(store));
        Some(Self { plan, held, store })
    }

    /// The breakpoints of the run `run_id`.
    /// `cut` is the run's pause drain and stop: a pause keeps its holds, a stop ends them.
    #[must_use]
    pub fn for_run(
        &self,
        run_id: &RunId,
        cut: (CancellationToken, CancellationToken),
    ) -> RunBreakpoints {
        let run_id = run_id.clone();
        let holder = Holder {
            bp: self.clone(),
            run_id,
            cut,
        };
        RunBreakpoints {
            plan: self.plan.clone(),
            handler: Arc::new(holder),
        }
    }
}

struct Holder {
    bp: SessionBreakpoints,
    run_id: RunId,
    cut: (CancellationToken, CancellationToken),
}

#[async_trait]
impl BreakpointHandler for Holder {
    async fn breakpoint_hit(
        &self,
        held: &HeldBreakpointState,
        refusal: Option<&str>,
    ) -> BreakpointDecision {
        if let Some(refusal) = refusal {
            tracing::warn!(node = %held.node_id, refusal, "breakpoint decision refused; held again");
        }
        let card = self.bp.plan.card_id.as_ref();
        // The hold a pause kept for this node goes on under its id; else a new one is logged.
        let parked = self.bp.held.lock().iter().find_map(|(id, h)| {
            let same = (h.decide.is_none() && h.plan.card_id.as_ref() == card)
                && (h.state.session_id == held.session_id && h.state.node_id == held.node_id)
                && h.state.turn_id == held.turn_id;
            same.then(|| (id.clone(), h.state.held_at_utc_ms))
        });
        let mut state = held.clone();
        let id = match parked {
            Some((id, since)) => {
                state.held_at_utc_ms = since;
                id
            }
            None => self.reached(held).await,
        };
        let (decide, decided) = oneshot::channel();
        let entry = Held {
            run_id: self.run_id.clone(),
            state,
            plan: self.bp.plan.clone(),
            decide: Some(decide),
        };
        self.bp.held.lock().insert(id.clone(), entry);
        let _forget = Forget(self, id);
        match decided.await {
            Ok(decision) => decision,
            // Only a cancelled run takes the hold away; its wait ends with the run.
            Err(_) => std::future::pending().await,
        }
    }
}

impl Holder {
    /// Logs a new hold before it waits.
    async fn reached(&self, held: &HeldBreakpointState) -> BreakpointId {
        let id = BreakpointId::new(generate_prefixed_ulid("bkp"));
        let reached = SessionEvent::BreakpointReached {
            breakpoint_id: id.clone(),
            run_id: self.run_id.clone(),
            node_id: held.node_id.clone(),
            target: held.target.clone(),
            turn_id: held.turn_id.clone(),
        };
        let run = Some(self.run_id.clone());
        let event = NewEvent::session(held.session_id.clone(), run, reached);
        if let Err(err) = self.bp.store.db().event_store().append(event).await {
            tracing::warn!(node = %held.node_id, error = %err, "breakpoint hold not logged");
        }
        id
    }
}

async fn set_breakpoints(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SetBreakpointsRequest>,
) -> Result<Json<Session>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let snapshot = session.launch_snapshot.as_ref().map(|s| &s.flow);
    let nodes: BTreeSet<&NodeId> = (snapshot.iter())
        .flat_map(|f| {
            let code = f.code_nodes.iter().flatten().map(|c| &c.node_id);
            f.agents.iter().map(|a| &a.node_id).chain(code)
        })
        .collect();
    let unknown = req.breakpoints.iter().find(|t| match t {
        BreakpointTarget::Node { node_id } => !nodes.contains(node_id),
        BreakpointTarget::Card { card_id } => !session.cards.iter().any(|c| &c.id == card_id),
    });
    if let Some(target) = unknown {
        let detail = format!("{target:?} is not a step or a card of this session");
        return Err(Spec002ApiError::unprocessable(detail, Vec::new()));
    }
    let ended = Some(session.status).filter(|s| is_ended(*s));
    edit_session(store.db(), &sid, ended, |s| {
        s.breakpoints = Some(req.breakpoints.clone()).filter(|b| !b.is_empty());
        if let Some(on) = req.step_mode {
            s.step_mode = on.then_some(true);
        }
        Ok(true)
    })
    .await?;
    let saved = store.db().get_session(&sid, None).await?;
    saved
        .map(Json)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Session '{sid}' not found")))
}

async fn list_held(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<Vec<HeldBreakpoint>> {
    let sid = SessionId::new(id);
    let held = state.session_drivers.held.lock();
    let of_session = held.iter().filter(|(_, h)| h.state.session_id == sid);
    Json(
        of_session
            .map(|(id, h)| HeldBreakpoint {
                breakpoint_id: id.clone(),
                run_id: h.run_id.clone(),
                held: h.state.clone(),
            })
            .collect(),
    )
}

/// Checks the decision (secrets, then the node's output contract: a refused one answers 422
/// and the node stays held), records it and lets the node go on.
async fn resolve(
    State(state): State<AppState>,
    Path((id, bp_id)): Path<(String, String)>,
    Json(action): Json<BreakpointActionRequest>,
) -> Result<StatusCode, Spec002ApiError> {
    let (sid, bp_id) = (SessionId::new(id), BreakpointId::new(bp_id));
    // What the person typed reaches an agent's prompt or the step's output.
    ensure_no_secret(&action)?;
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let now = now_utc_ms();
    let (held, audit) = {
        let mut all = state.session_drivers.held.lock();
        let entry = all.get(&bp_id).filter(|h| h.state.session_id == sid);
        let Some(entry) = entry else {
            let detail = format!("Breakpoint '{bp_id}' is not held");
            return Err(Spec002ApiError::not_found(detail));
        };
        if entry.decide.is_none() {
            let detail = "The session is paused; resume it to decide at this breakpoint";
            return Err(Spec002ApiError::conflict(detail, Vec::new()));
        }
        let mut plan = entry.plan.clone();
        let resolved = plan.resolve(&entry.state, action.clone(), Actor::User, now);
        let audit = match resolved.map_err(|m| Spec002ApiError::unprocessable(m, Vec::new()))? {
            BreakpointResolution::Run { audit, .. } => audit,
            BreakpointResolution::Skip { audit, .. } => Some(audit),
        };
        (all.remove(&bp_id), audit)
    };
    let Some(held) = held else {
        return Err(Spec002ApiError::internal("breakpoint vanished while held"));
    };
    let resolved = SessionEvent::BreakpointResolved {
        breakpoint_id: bp_id,
        run_id: held.run_id.clone(),
        node_id: held.state.node_id.clone(),
        action: action.clone(),
        by: Actor::User,
        override_audit: audit.clone(),
    };
    let event = NewEvent::session(sid.clone(), Some(held.run_id.clone()), resolved);
    (store.db().event_store().append(event).await).map_err(DaemonError::from)?;
    let decision = BreakpointDecision {
        action: action.clone(),
        by: Actor::User,
    };
    // A run cut meanwhile has nothing left to go on with.
    if let Some(decide) = held.decide {
        let _ = decide.send(decision);
    }
    let ended = Some(session.status).filter(|s| is_ended(*s));
    record(store.db(), &held.state, &action, audit, (ended, now)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Keeps what a decision changed on the session: a breakpoint removed, and the hold on the
/// timeline, with the override mark also on the turn's agent.
async fn record(
    db: &WorkspaceDb,
    held: &HeldBreakpointState,
    action: &BreakpointActionRequest,
    audit: Option<RunOverrideAudit>,
    (ended, now): (Option<flow_contracts::SessionStatus>, i64),
) -> Result<(), DaemonError> {
    let removing = matches!(action, BreakpointActionRequest::ContinueRemovingBreakpoint);
    edit_session(db, &held.session_id, ended, |s| {
        if removing {
            (s.breakpoints.iter_mut()).for_each(|b| b.retain(|t| t != &held.target));
            s.step_mode = None;
        }
        let (agent_id, label) = node_agent(s, &held.node_id);
        let turn = (s.turns.iter_mut()).find(|t| Some(&t.id) == held.turn_id.as_ref());
        if let (Some(turn), Some(agent_id)) = (turn, agent_id) {
            let agents = turn.agents.iter_mut();
            for agent in agents.filter(|a| a.agent_id.as_ref() == Some(&agent_id)) {
                agent.override_audit.clone_from(&audit);
            }
        }
        s.timeline.push(SessionTimelineSpan {
            id: generate_prefixed_ulid("spn"),
            agent_name: label,
            turn_id: held.turn_id.clone(),
            card_code: card_code(s, &held.target),
            kind: TimelineSpanKind::GateWait,
            label: "Held at a breakpoint".to_owned(),
            start_utc_ms: held.held_at_utc_ms,
            end_utc_ms: now,
            override_audit: audit.clone(),
        });
        Ok(true)
    })
    .await
}

/// The agent of a node of the session's flow and its label.
fn node_agent(session: &Session, node: &NodeId) -> (Option<flow_contracts::AgentId>, String) {
    let flow = session.launch_snapshot.as_ref().map(|s| &s.flow);
    let agent = flow.and_then(|f| f.agents.iter().find(|a| &a.node_id == node));
    agent.map_or_else(
        || (None, node.to_string()),
        |a| (a.agent_id.clone(), a.label.clone()),
    )
}

fn card_code(session: &Session, target: &BreakpointTarget) -> Option<String> {
    let BreakpointTarget::Card { card_id } = target else {
        return None;
    };
    let card = session.cards.iter().find(|c| &c.id == card_id);
    card.map(|c| c.code.clone())
}

/// The "Needs you" items of the nodes held now, for the sessions listed.
pub fn attention_items(held: &HeldBreakpoints, sessions: &[Session]) -> Vec<AttentionItem> {
    let held = held.lock();
    let item = |(id, h): (&BreakpointId, &Held)| {
        let s = sessions.iter().find(|s| s.id == h.state.session_id);
        let s = s.filter(|s| !is_ended(s.status))?;
        let (_, label) = node_agent(s, &h.state.node_id);
        Some(AttentionItem {
            id: format!("att_bkp_{id}"),
            kind: AttentionKind::BreakpointReached,
            session_id: s.id.clone(),
            session_title: s.title.clone(),
            project_id: s.project_id.clone(),
            project_name: s.project_name.clone(),
            turn_id: h.state.turn_id.clone(),
            card_code: card_code(s, &h.state.target),
            sentence: format!("'{label}' holds at a breakpoint before it runs"),
            action_label: "Inspect".to_owned(),
            waiting_since_utc_ms: h.state.held_at_utc_ms,
            gate: None,
        })
    };
    held.iter().filter_map(item).collect()
}

/// The node breakpoints of the latest earlier session a person started of `project` and
/// `flow`, for a new launch of it to start with (cards belong to their session and are left
/// behind; a trigger's session has none to give).
///
/// # Errors
/// When the sessions cannot be read.
pub async fn carried_over(
    db: &WorkspaceDb,
    project: &ProjectId,
    flow: &FlowId,
) -> Result<Option<Vec<BreakpointTarget>>, DaemonError> {
    let sessions = db.list_sessions(None).await?;
    let same = sessions.into_iter().filter(|s| {
        s.project_id.as_ref() == Some(project)
            && s.flow_id.as_ref() == Some(flow)
            && s.trigger_attribution.is_none()
    });
    let last = same.max_by_key(|s| s.created_at_utc_ms);
    let nodes = last.and_then(|s| s.breakpoints).map(|targets| {
        let node = |t: &BreakpointTarget| matches!(t, BreakpointTarget::Node { .. });
        targets.into_iter().filter(node).collect::<Vec<_>>()
    });
    Ok(nodes.filter(|n| !n.is_empty()))
}
