//! Session breakpoints: where a session holds (`PUT /api/sessions/{id}/breakpoints`, kept on
//! the session and carried over to the next launch of its flow), the nodes held now
//! (`GET .../breakpoints/held`, also in "Needs you") and the person's decision on one
//! (`POST .../breakpoints/{bp_id}/resolve`). A hold lives as long as its run: the nodes held
//! now are kept in memory and their facts in the event log, so after a pause or a restart the
//! resumed run holds again under the same id; a stop, cancel or finish logs the hold as
//! released.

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
    AttentionItem, AttentionKind, CardId, EventPayload, EventStore, FlowId, FlowNode, NewEvent,
    NodeId, NodeKind, OutputKind, ProjectId, RunId, Session, SessionEvent, SessionId,
    SessionTimelineSpan, StoredEvent, TimelineSpanKind, TurnId, generate_prefixed_ulid, now_utc_ms,
    session_runtime::{
        Actor, BreakpointActionRequest, BreakpointId, BreakpointRelease, BreakpointTarget,
        HeldBreakpoint, HeldBreakpointState, RunOverrideAudit, SetBreakpointsRequest,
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
    /// A decision sent just before a pause cut the wait: the resumed run's hold takes it.
    decided: Option<BreakpointDecision>,
}

/// What a decision sent to a hold leaves to record.
struct Decided {
    run_id: RunId,
    state: HeldBreakpointState,
    audit: Option<RunOverrideAudit>,
}

/// A hold of the event log that no decision or release followed.
struct Unresolved {
    id: BreakpointId,
    held_at_utc_ms: i64,
    run_id: RunId,
    node_id: NodeId,
    target: BreakpointTarget,
    turn_id: Option<TurnId>,
}

/// The holds of `events` (oldest first) that nothing resolved, oldest first.
fn unresolved(events: Vec<StoredEvent>) -> Vec<Unresolved> {
    let mut open: Vec<Unresolved> = Vec::new();
    for event in events {
        match event.payload {
            EventPayload::Session(SessionEvent::BreakpointReached {
                breakpoint_id,
                run_id,
                node_id,
                target,
                turn_id,
            }) => open.push(Unresolved {
                id: breakpoint_id,
                held_at_utc_ms: event.ts_utc_ms,
                run_id,
                node_id,
                target,
                turn_id,
            }),
            EventPayload::Session(SessionEvent::BreakpointResolved { breakpoint_id, .. }) => {
                open.retain(|u| u.id != breakpoint_id);
            }
            EventPayload::Session(_) | EventPayload::Run(_) => {}
        }
    }
    open
}

/// Whether a plan of `targets` and `step_mode` for the card `card` holds `node`.
fn holds(
    targets: &[BreakpointTarget],
    step_mode: bool,
    card: Option<&CardId>,
    node: &NodeId,
) -> bool {
    let node_id = node.clone();
    let card = card.map(|c| BreakpointTarget::Card { card_id: c.clone() });
    step_mode
        || targets.contains(&BreakpointTarget::Node { node_id })
        || card.is_some_and(|c| targets.contains(&c))
}

impl HeldBreakpoints {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<BreakpointId, Held>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Checks the person's decision on the hold `bp_id` of `sid` against its run's plan,
    /// sends it and takes the hold out. A hold whose wait has ended (a pause, or its run was
    /// cut) is kept and answers 409.
    fn decide(
        &self,
        sid: &SessionId,
        bp_id: &BreakpointId,
        action: &BreakpointActionRequest,
        now: i64,
    ) -> Result<Decided, Spec002ApiError> {
        let mut all = self.lock();
        let entry = all.get_mut(bp_id).filter(|h| &h.state.session_id == sid);
        let Some(entry) = entry else {
            let detail = format!("Breakpoint '{bp_id}' is not held");
            return Err(Spec002ApiError::not_found(detail));
        };
        let waiting = || {
            let detail = "The session is paused; resume it to decide at this breakpoint";
            Spec002ApiError::conflict(detail, Vec::new())
        };
        if (entry.decide.as_ref()).is_none_or(oneshot::Sender::is_closed) {
            return Err(waiting());
        }
        let mut plan = entry.plan.clone();
        let resolved = plan.resolve(&entry.state, action.clone(), Actor::User, now);
        let audit = match resolved.map_err(|m| Spec002ApiError::unprocessable(m, Vec::new()))? {
            BreakpointResolution::Run { audit, .. } => audit,
            BreakpointResolution::Skip { audit, .. } => Some(audit),
        };
        let decision = BreakpointDecision {
            action: action.clone(),
            by: Actor::User,
        };
        if !(entry.decide.take()).is_some_and(|d| d.send(decision).is_ok()) {
            // The wait ended meanwhile; the hold stays for the run that holds again.
            return Err(waiting());
        }
        let held = all.remove(bp_id);
        let held =
            held.ok_or_else(|| Spec002ApiError::internal("breakpoint vanished while held"))?;
        Ok(Decided {
            run_id: held.run_id,
            state: held.state,
            audit,
        })
    }

    /// Takes the holds of `sid` that `ends` names (by node and card) out: those a pause kept
    /// and, with `live_too`, those waiting now (their runs are being cut). Returns them.
    fn forget_session(
        &self,
        sid: &SessionId,
        live_too: bool,
        ends: &impl Fn(&NodeId, Option<&CardId>) -> bool,
    ) -> Vec<(BreakpointId, RunId, NodeId)> {
        let mut all = self.lock();
        let gone: Vec<BreakpointId> = (all.iter())
            .filter(|(_, h)| &h.state.session_id == sid && (live_too || h.decide.is_none()))
            .filter(|(_, h)| ends(&h.state.node_id, h.plan.card_id.as_ref()))
            .map(|(id, _)| id.clone())
            .collect();
        let taken = gone.into_iter().filter_map(|id| {
            let held = all.remove(&id)?;
            Some((id, held.run_id, held.state.node_id))
        });
        taken.collect()
    }

    /// Drops the holds a pause kept for `plan`'s session, turn and card at nodes the plan no
    /// longer holds (a breakpoint or step mode removed meanwhile).
    fn drop_parked(&self, plan: &BreakpointPlan) {
        let card = plan.card_id.as_ref();
        self.lock().retain(|_, h| {
            let same = h.decide.is_none()
                && h.state.session_id == plan.session_id
                && h.state.turn_id == plan.turn_id
                && h.plan.card_id.as_ref() == card;
            !same || holds(&plan.targets, plan.step_mode, card, &h.state.node_id)
        });
    }

    /// The hold a pause kept for `held` of the card `card`: its id and since when it holds,
    /// or the decision it was sent just before the pause (the hold is then taken out).
    fn parked(
        &self,
        card: Option<&CardId>,
        held: &HeldBreakpointState,
    ) -> Option<Result<(BreakpointId, i64), BreakpointDecision>> {
        let mut all = self.lock();
        let id = all.iter().find_map(|(id, h)| {
            let same = (h.decide.is_none() && h.plan.card_id.as_ref() == card)
                && (h.state.session_id == held.session_id && h.state.node_id == held.node_id)
                && h.state.turn_id == held.turn_id;
            same.then(|| id.clone())
        })?;
        let entry = all.get_mut(&id)?;
        if let Some(decision) = entry.decided.take() {
            all.remove(&id);
            return Some(Err(decision));
        }
        Some(Ok((id, entry.state.held_at_utc_ms)))
    }

    /// Whether `id` belongs to a hold waiting now, or to one a pause kept for another card.
    fn taken(&self, id: &BreakpointId, card: Option<&CardId>) -> bool {
        let all = self.lock();
        all.get(id)
            .is_some_and(|h| h.decide.is_some() || h.plan.card_id.as_ref() != card)
    }
}

/// Ends the wait of a hold: a pause keeps the hold for the resumed run (with a decision sent
/// just before the pause cut the wait), anything else takes it out.
struct Waiting<'a> {
    holder: &'a Holder,
    id: BreakpointId,
    state: HeldBreakpointState,
    decided: oneshot::Receiver<BreakpointDecision>,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let (drain, stop) = &self.holder.cut;
        let paused = drain.is_cancelled() && !stop.is_cancelled();
        let mut all = self.holder.bp.held.lock();
        let unread = self.decided.try_recv().ok();
        match (all.get_mut(&self.id), unread) {
            (Some(entry), _) if paused => entry.decide = None,
            (None, Some(decision)) if paused => {
                let entry = Held {
                    run_id: self.holder.run_id.clone(),
                    state: self.state.clone(),
                    plan: self.holder.bp.plan.clone(),
                    decide: None,
                    decided: Some(decision),
                };
                all.insert(self.id.clone(), entry);
            }
            (Some(_) | None, _) => drop(all.remove(&self.id)),
        }
    }
}

/// Logs that the holds of `sid` ended without a decision because of `release`, and takes
/// them out: the holds a pause kept, those the event log left open (a restart forgot
/// them) and, with `live_too`, those waiting now (their runs are being cut).
pub async fn release_holds(
    held: &HeldBreakpoints,
    db: &WorkspaceDb,
    sid: &SessionId,
    release: (BreakpointRelease, Actor, bool),
) {
    release_where(held, db, sid, release, |_, _| true).await;
}

/// [`release_holds`] of the holds that `ends` names by node and card.
async fn release_where(
    held: &HeldBreakpoints,
    db: &WorkspaceDb,
    sid: &SessionId,
    (release, by, live_too): (BreakpointRelease, Actor, bool),
    ends: impl Fn(&NodeId, Option<&CardId>) -> bool + Send + Sync,
) {
    let taken = held.forget_session(sid, live_too, &ends);
    let mut gone: BTreeMap<BreakpointId, (RunId, NodeId)> = (taken.into_iter())
        .map(|(id, run, node)| (id, (run, node)))
        .collect();
    match db.event_store().breakpoint_events(sid).await {
        Ok(events) => {
            let still: BTreeSet<BreakpointId> = (held.lock().iter())
                .filter(|(_, h)| &h.state.session_id == sid)
                .map(|(id, _)| id.clone())
                .collect();
            let card = |t: &BreakpointTarget| match t {
                BreakpointTarget::Card { card_id } => Some(card_id.clone()),
                BreakpointTarget::Node { .. } => None,
            };
            let open = unresolved(events)
                .into_iter()
                .filter(|u| !still.contains(&u.id) && ends(&u.node_id, card(&u.target).as_ref()));
            for open in open {
                gone.entry(open.id).or_insert((open.run_id, open.node_id));
            }
        }
        Err(err) => tracing::warn!(session = %sid, error = %err, "breakpoint holds not read"),
    }
    for (breakpoint_id, (run_id, node_id)) in gone {
        let resolved = SessionEvent::BreakpointResolved {
            breakpoint_id,
            run_id: run_id.clone(),
            node_id,
            action: None,
            by: by.clone(),
            override_audit: None,
            released: Some(release),
        };
        let event = NewEvent::session(sid.clone(), Some(run_id), resolved);
        if let Err(err) = db.event_store().append(event).await {
            tracing::warn!(session = %sid, error = %err, "breakpoint release not logged");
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
        let mut plan = BreakpointPlan {
            session_id: session.id.clone(),
            turn_id: Some(turn_id.clone()),
            card_id: card_id.cloned(),
            targets,
            step_mode,
            output_contracts: BTreeMap::new(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        };
        held.drop_parked(&plan);
        if plan.targets.is_empty() && !step_mode {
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
        plan.output_contracts = output_contracts;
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
        // The hold a pause or a restart kept for this node goes on under its id; else a new
        // one is logged. A refused decision was logged as resolved: it holds anew.
        let kept = match self.bp.held.parked(card, held) {
            Some(Err(decision)) => return decision,
            Some(Ok(kept)) => Some(kept),
            None if refusal.is_none() => self.logged(held).await,
            None => None,
        };
        let mut state = held.clone();
        let id = match kept {
            Some((id, since)) => {
                state.held_at_utc_ms = since;
                id
            }
            None => self.reached(held).await,
        };
        let (decide, decided) = oneshot::channel();
        let entry = Held {
            run_id: self.run_id.clone(),
            state: state.clone(),
            plan: self.bp.plan.clone(),
            decide: Some(decide),
            decided: None,
        };
        self.bp.held.lock().insert(id.clone(), entry);
        let mut wait = Waiting {
            holder: self,
            id,
            state,
            decided,
        };
        match (&mut wait.decided).await {
            Ok(decision) => decision,
            // Only a cancelled run takes the hold away; its wait ends with the run.
            Err(_) => std::future::pending().await,
        }
    }
}

impl Holder {
    /// The latest hold of this node that the event log left open (a restart forgot it), with
    /// since when it holds.
    async fn logged(&self, held: &HeldBreakpointState) -> Option<(BreakpointId, i64)> {
        let store = self.bp.store.db().event_store();
        let events = match store.breakpoint_events(&held.session_id).await {
            Ok(events) => events,
            Err(err) => {
                tracing::warn!(node = %held.node_id, error = %err, "breakpoint holds not read");
                return None;
            }
        };
        let card = self.bp.plan.card_id.as_ref();
        let open = unresolved(events).into_iter().rev().find(|u| {
            (u.node_id == held.node_id && u.turn_id == held.turn_id && u.target == held.target)
                && !self.bp.held.taken(&u.id, card)
        })?;
        Some((open.id, open.held_at_utc_ms))
    }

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
    let saved =
        saved.ok_or_else(|| Spec002ApiError::not_found(format!("Session '{sid}' not found")))?;
    // A hold a pause kept where the session no longer holds is closed, never taken up again.
    let (targets, step_mode) = (
        saved.breakpoints.clone().unwrap_or_default(),
        saved.step_mode,
    );
    let ends = |node: &NodeId, card: Option<&CardId>| {
        !holds(&targets, step_mode == Some(true), card, node)
    };
    let removed = (BreakpointRelease::Removed, Actor::User, false);
    release_where(&state.session_drivers.held, store.db(), &sid, removed, ends).await;
    Ok(Json(saved))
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
/// and the node stays held), lets the node go on and records it.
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
    let held = (state.session_drivers.held).decide(&sid, &bp_id, &action, now)?;
    let resolved = SessionEvent::BreakpointResolved {
        breakpoint_id: bp_id,
        run_id: held.run_id.clone(),
        node_id: held.state.node_id.clone(),
        action: Some(action.clone()),
        by: Actor::User,
        override_audit: held.audit.clone(),
        released: None,
    };
    let event = NewEvent::session(sid.clone(), Some(held.run_id.clone()), resolved);
    if let Err(err) = store.db().event_store().append(event).await {
        // The decision has already taken effect.
        tracing::warn!(session = %sid, error = %err, "breakpoint decision not logged");
    }
    let ended = Some(session.status).filter(|s| is_ended(*s));
    record(store.db(), &held.state, &action, held.audit, (ended, now)).await?;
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
            trigger_id: None,
            breakpoint_id: Some(id.clone()),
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use flow_contracts::{NodeId, OutputKind, SessionId, TurnId};

    use super::*;

    #[test]
    fn a_decision_whose_wait_has_ended_keeps_the_hold() -> Result<(), String> {
        let sid = SessionId::new("ses_a");
        let target = BreakpointTarget::Node {
            node_id: NodeId::new("a"),
        };
        let state = HeldBreakpointState {
            session_id: sid.clone(),
            target: target.clone(),
            node_id: NodeId::new("a"),
            turn_id: Some(TurnId::new("one")),
            brief: String::new(),
            named_values: BTreeMap::new(),
            resolved_prompt: String::new(),
            expected_output_kind: OutputKind::Any,
            can_manual_replace: false,
            held_at_utc_ms: 1,
        };
        let plan = BreakpointPlan {
            session_id: sid.clone(),
            turn_id: Some(TurnId::new("one")),
            card_id: None,
            targets: vec![target],
            step_mode: false,
            output_contracts: BTreeMap::new(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        };
        let register = HeldBreakpoints::default();
        let id = BreakpointId::new("bkp_a");
        // The run's wait ended (a pause or a stop cut it) before the decision was sent.
        let (decide, decided) = oneshot::channel();
        drop(decided);
        let entry = Held {
            run_id: RunId::new("run_a"),
            state,
            plan,
            decide: Some(decide),
            decided: None,
        };
        register.lock().insert(id.clone(), entry);
        let run = BreakpointActionRequest::Run {
            brief: None,
            named_values: None,
        };
        let refused = register.decide(&sid, &id, &run, 2).err();
        assert_eq!(refused.map(|e| e.0.status), Some(409));
        assert!(register.lock().contains_key(&id));
        Ok(())
    }
}
