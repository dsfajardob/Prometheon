//! Session breakpoints: where a session holds (`PUT /api/sessions/{id}/breakpoints`, kept on
//! the session and carried over to the next launch of its flow), the nodes held now
//! (`GET .../breakpoints/held`, also in "Needs you") and the person's decision on one
//! (`POST .../breakpoints/{bp_id}/resolve`). A hold lives as long as its run: the nodes held
//! now are kept in memory and their facts in the event log, so after a pause or a restart the
//! resumed run holds again under the same id; a stop, cancel or finish logs the hold as
//! released, and so does the driver when the hold's run ends on its own (a sibling failed, a
//! limit, a cancel of the run).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    num::NonZeroU32,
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
    NodeId, NodeKind, OutputKind, ProjectId, RunId, Session, SessionCheckpoint, SessionEvent,
    SessionId, SessionTimelineSpan, StoredEvent, TimelineSpanKind, TurnId, generate_prefixed_ulid,
    now_utc_ms,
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
pub struct HeldBreakpoints {
    now: Mutex<BTreeMap<BreakpointId, Held>>,
    /// Holds whose run ended under them (a sibling failed, a limit, a cancel of the run): the
    /// driver logs their release once it reads how the run ended. Locked after `now`.
    ended: Mutex<BTreeMap<BreakpointId, Ended>>,
}

/// A hold whose run ended under it, waiting for its release to be logged.
struct Ended {
    session_id: SessionId,
    run_id: RunId,
    node_id: NodeId,
    card_id: Option<CardId>,
}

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
                ..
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

/// Where a run holds: its turn, card, session round and attempt (the first attempt of those
/// that a pause, stop now or restart cut and the next one goes on with).
#[derive(Clone, Debug)]
pub struct HoldUnit<'a> {
    pub turn_id: &'a TurnId,
    pub card_id: Option<&'a CardId>,
    pub round: u32,
    pub attempt: NonZeroU32,
}

/// The attempt a hold of attempt `attempt` of the unit (`turn`, `card`) belongs to: an
/// attempt that runs on from one a pause, stop now or restart cut is that one's.
#[must_use]
pub fn hold_attempt(
    checkpoints: &[SessionCheckpoint],
    (turn, card): (&TurnId, Option<&CardId>),
    attempt: NonZeroU32,
) -> NonZeroU32 {
    let mut at = attempt;
    loop {
        let Some(before) = at.get().checked_sub(1).and_then(NonZeroU32::new) else {
            return at;
        };
        let cut = checkpoints.iter().any(|c| {
            (&c.turn_id == turn && c.card_id.as_ref() == card && c.attempt == before)
                && c.ended_by.is_some()
        });
        if !cut {
            return at;
        }
        at = before;
    }
}

/// Whether a person already decided at a hold of the card `card` in the same turn, round and
/// attempt as `unit`, in `events` (oldest first). A hold logged with no round or attempt
/// never counts.
fn card_decided(events: &[StoredEvent], unit: &HoldUnit<'_>, card: &CardId) -> bool {
    let mut of_card = BTreeSet::new();
    for event in events {
        match &event.payload {
            EventPayload::Session(SessionEvent::BreakpointReached {
                breakpoint_id,
                target: BreakpointTarget::Card { card_id },
                turn_id,
                round,
                attempt,
                ..
            }) => {
                let same = (card_id == card && turn_id.as_ref() == Some(unit.turn_id))
                    && (*round == Some(unit.round) && *attempt == Some(unit.attempt));
                if same {
                    of_card.insert(breakpoint_id);
                }
            }
            EventPayload::Session(SessionEvent::BreakpointResolved {
                breakpoint_id,
                action: Some(_),
                by: Actor::User,
                ..
            }) => {
                if of_card.contains(breakpoint_id) {
                    return true;
                }
            }
            EventPayload::Session(_) | EventPayload::Run(_) => {}
        }
    }
    false
}

/// Keeps what an override mark says when a later decision on the same agent changes nothing:
/// the overrides of `new` join those already there, never twice.
fn merge_audit(slot: &mut Option<RunOverrideAudit>, new: Option<&RunOverrideAudit>) {
    let Some(new) = new else {
        return;
    };
    match slot {
        Some(old) => {
            for kind in &new.overrides {
                if !old.overrides.contains(kind) {
                    old.overrides.push(*kind);
                }
            }
            old.by = new.by.clone();
            old.at_utc_ms = new.at_utc_ms;
        }
        None => *slot = Some(new.clone()),
    }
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
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ended(&self) -> MutexGuard<'_, BTreeMap<BreakpointId, Ended>> {
        self.ended.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The hold `id` of `all` (the locked holds) whose run ended under it: kept until the
    /// driver logs its release. One that already took a decision has nothing left to log.
    fn run_cut(&self, all: &mut BTreeMap<BreakpointId, Held>, id: &BreakpointId) {
        let Some(gone) = all.remove(id).filter(|h| h.decided.is_none()) else {
            return;
        };
        let ended = Ended {
            session_id: gone.state.session_id,
            run_id: gone.run_id,
            node_id: gone.state.node_id,
            card_id: gone.plan.card_id,
        };
        self.ended().insert(id.clone(), ended);
    }

    /// Whether a decision sent just before a pause waits for the resumed run of `plan`'s
    /// session, turn and card at a hold of `target`.
    fn decided_while_parked(&self, plan: &BreakpointPlan, target: &BreakpointTarget) -> bool {
        self.lock().values().any(|h| {
            h.decided.is_some()
                && (h.state.session_id == plan.session_id && h.state.turn_id == plan.turn_id)
                && (h.plan.card_id == plan.card_id && &h.state.target == target)
        })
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

    /// Takes the holds of `sid` that `ends` names (by run, node and card) out: those a pause
    /// kept, those whose run ended under them and, with `live_too`, those waiting now (their
    /// runs are being cut). Returns those left to log: a hold that took a decision just
    /// before a pause was logged as decided already and goes without a word.
    fn forget_session(
        &self,
        sid: &SessionId,
        live_too: bool,
        ends: &impl Fn(&RunId, &NodeId, Option<&CardId>) -> bool,
    ) -> Vec<(BreakpointId, RunId, NodeId)> {
        let mut all = self.lock();
        let gone: Vec<BreakpointId> = (all.iter())
            .filter(|(_, h)| &h.state.session_id == sid && (live_too || h.decide.is_none()))
            .filter(|(_, h)| ends(&h.run_id, &h.state.node_id, h.plan.card_id.as_ref()))
            .map(|(id, _)| id.clone())
            .collect();
        let mut taken: Vec<_> = (gone.into_iter())
            .filter_map(|id| {
                let held = all.remove(&id).filter(|h| h.decided.is_none())?;
                Some((id, held.run_id, held.state.node_id))
            })
            .collect();
        let mut ended = self.ended();
        let over: Vec<BreakpointId> = (ended.iter())
            .filter(|(_, e)| &e.session_id == sid)
            .filter(|(_, e)| ends(&e.run_id, &e.node_id, e.card_id.as_ref()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in over {
            if let Some(e) = ended.remove(&id) {
                taken.push((id, e.run_id, e.node_id));
            }
        }
        taken
    }

    /// The ids of `sid`'s holds this register still knows: held now, kept by a pause, or
    /// waiting for their run's end to be logged.
    fn known(&self, sid: &SessionId) -> BTreeSet<BreakpointId> {
        let all = self.lock();
        let now = (all.iter()).filter(|(_, h)| &h.state.session_id == sid);
        let ended = self.ended();
        let cut = (ended.iter()).filter(|(_, e)| &e.session_id == sid);
        (now.map(|(id, _)| id.clone()))
            .chain(cut.map(|(id, _)| id.clone()))
            .collect()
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

    /// The holds of `sid` the person decides at: a hold that took a decision just before a
    /// pause is no longer theirs to decide.
    fn of_session(&self, sid: &SessionId) -> Vec<HeldBreakpoint> {
        let held = self.lock();
        let open = (held.iter()).filter(|(_, h)| &h.state.session_id == sid && h.decided.is_none());
        open.map(|(id, h)| HeldBreakpoint {
            breakpoint_id: id.clone(),
            run_id: h.run_id.clone(),
            held: h.state.clone(),
        })
        .collect()
    }

    /// Whether `id` belongs to a hold waiting now, to one a pause kept for another card, or to
    /// one whose run ended under it (a new hold is logged anew).
    fn taken(&self, id: &BreakpointId, card: Option<&CardId>) -> bool {
        let all = self.lock();
        let held =
            (all.get(id)).is_some_and(|h| h.decide.is_some() || h.plan.card_id.as_ref() != card);
        held || self.ended().contains_key(id)
    }
}

/// Ends the wait of a hold: a pause keeps the hold for the resumed run (with a decision sent
/// just before the pause cut the wait), anything else takes it out; a hold still waiting
/// when its run ended is kept for the driver to log as released.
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
            (Some(_) | None, _) => self.holder.bp.held.run_cut(&mut all, &self.id),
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
    release_where(held, db, sid, release, |_, _, _| true).await;
}

/// Logs that the holds of the run `run_id` of `sid` ended with it, as the run's end was read:
/// a sibling failed, a time or token limit, or a cancel of the run cut it while a node held.
/// A stop, cancel or finish of the session logged them before; a stopping daemon never
/// comes here, so a restart takes its holds up again.
pub async fn release_run(
    held: &HeldBreakpoints,
    db: &WorkspaceDb,
    sid: &SessionId,
    run_id: &RunId,
) {
    let ended = (BreakpointRelease::RunEnded, Actor::System, true);
    release_where(held, db, sid, ended, |run, _, _| run == run_id).await;
}

/// [`release_holds`] of the holds that `ends` names by run, node and card.
async fn release_where(
    held: &HeldBreakpoints,
    db: &WorkspaceDb,
    sid: &SessionId,
    (release, by, live_too): (BreakpointRelease, Actor, bool),
    ends: impl Fn(&RunId, &NodeId, Option<&CardId>) -> bool + Send + Sync,
) {
    let taken = held.forget_session(sid, live_too, &ends);
    let mut gone: BTreeMap<BreakpointId, (RunId, NodeId)> = (taken.into_iter())
        .map(|(id, run, node)| (id, (run, node)))
        .collect();
    match db.event_store().breakpoint_events(sid).await {
        Ok(events) => {
            let still = held.known(sid);
            let card = |t: &BreakpointTarget| match t {
                BreakpointTarget::Card { card_id } => Some(card_id.clone()),
                BreakpointTarget::Node { .. } => None,
            };
            let open = unresolved(events)
                .into_iter()
                .filter(|u| !still.contains(&u.id))
                .filter(|u| ends(&u.run_id, &u.node_id, card(&u.target).as_ref()));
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
    /// The session round and the attempt (see [`HoldUnit`]) a hold is logged under.
    at: (u32, NonZeroU32),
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

/// Takes the card target out of `plan` when a person already decided at a hold of that card
/// in the plan's turn, unless the decision was sent just before a pause and waits for this
/// run to take it.
async fn drop_decided_card(
    held: &HeldBreakpoints,
    db: &WorkspaceDb,
    plan: &mut BreakpointPlan,
    unit: &HoldUnit<'_>,
) {
    let Some(card_id) = plan.card_id.clone() else {
        return;
    };
    let target = BreakpointTarget::Card {
        card_id: card_id.clone(),
    };
    if !plan.targets.contains(&target) || held.decided_while_parked(plan, &target) {
        return;
    }
    match db.event_store().breakpoint_events(&plan.session_id).await {
        Ok(events) if card_decided(&events, unit, &card_id) => {
            plan.targets.retain(|t| t != &target);
        }
        Ok(_) => {}
        Err(err) => {
            let sid = &plan.session_id;
            tracing::warn!(session = %sid, error = %err, "breakpoint decisions not read");
        }
    }
}

impl SessionBreakpoints {
    /// Where a step run of `session` over `nodes` holds, or `None` when it holds nowhere. A
    /// node skipped by hand gives an output of its own declared kind, else of the step's. A
    /// card a person already decided at in this turn, round and attempt is not held again by
    /// a later run of it (after a pause, stop now or restart), unless that decision waits for
    /// this run to take it; a new round or a retry holds there again.
    pub async fn for_step(
        session: &Session,
        unit: &HoldUnit<'_>,
        nodes: &[FlowNode],
        step_kind: Option<OutputKind>,
        (held, store): (&Arc<HeldBreakpoints>, &Arc<WorkspaceStore>),
    ) -> Option<Self> {
        let targets = session.breakpoints.clone().unwrap_or_default();
        let step_mode = session.step_mode == Some(true);
        let mut plan = BreakpointPlan {
            session_id: session.id.clone(),
            turn_id: Some(unit.turn_id.clone()),
            card_id: unit.card_id.cloned(),
            targets,
            step_mode,
            output_contracts: BTreeMap::new(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        };
        drop_decided_card(held, store.db(), &mut plan, unit).await;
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
        let at = (unit.round, unit.attempt);
        Some(Self {
            plan,
            at,
            held,
            store,
        })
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
            round: Some(self.bp.at.0),
            attempt: Some(self.bp.at.1),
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
    let ends = |_: &RunId, node: &NodeId, card: Option<&CardId>| ends(node, card);
    release_where(&state.session_drivers.held, store.db(), &sid, removed, ends).await;
    Ok(Json(crate::card_git::present_card_git(saved)))
}

async fn list_held(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<Vec<HeldBreakpoint>> {
    Json(state.session_drivers.held.of_session(&SessionId::new(id)))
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
            // A later decision that changes nothing keeps the mark of an earlier one.
            for agent in agents.filter(|a| a.agent_id.as_ref() == Some(&agent_id)) {
                merge_audit(&mut agent.override_audit, audit.as_ref());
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
        // A hold that took a decision just before a pause needs nobody.
        if h.decided.is_some() {
            return None;
        }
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
            reason: None,
            card_id: None,
            agent_id: None,
            harness_id: None,
            flow_id: None,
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

    use flow_contracts::{
        NodeId, OutputKind, SessionId, TurnId,
        session_runtime::{RunOverrideKind, SessionEvent},
    };
    use tempfile::TempDir;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn state(sid: &SessionId, target: &BreakpointTarget) -> HeldBreakpointState {
        HeldBreakpointState {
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
        }
    }

    fn plan(sid: &SessionId, card: Option<&str>, target: &BreakpointTarget) -> BreakpointPlan {
        BreakpointPlan {
            session_id: sid.clone(),
            turn_id: Some(TurnId::new("one")),
            card_id: card.map(CardId::new),
            targets: vec![target.clone()],
            step_mode: false,
            output_contracts: BTreeMap::new(),
            unrequired_outputs: BTreeSet::new(),
            pause_next: false,
        }
    }

    fn node_a() -> BreakpointTarget {
        BreakpointTarget::Node {
            node_id: NodeId::new("a"),
        }
    }

    async fn store() -> Result<(TempDir, WorkspaceDb), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = WorkspaceDb::connect(&dir.path().join("store.db")).await?;
        Ok((dir, db))
    }

    async fn log(db: &WorkspaceDb, sid: &SessionId, event: SessionEvent) -> TestResult {
        let run = Some(RunId::new("run_a"));
        db.event_store()
            .append(NewEvent::session(sid.clone(), run, event))
            .await?;
        Ok(())
    }

    fn reached(id: &BreakpointId, target: &BreakpointTarget) -> SessionEvent {
        SessionEvent::BreakpointReached {
            breakpoint_id: id.clone(),
            run_id: RunId::new("run_a"),
            node_id: NodeId::new("a"),
            target: target.clone(),
            turn_id: Some(TurnId::new("one")),
            round: Some(1),
            attempt: Some(NonZeroU32::MIN),
        }
    }

    fn decided(id: &BreakpointId) -> SessionEvent {
        SessionEvent::BreakpointResolved {
            breakpoint_id: id.clone(),
            run_id: RunId::new("run_a"),
            node_id: NodeId::new("a"),
            action: Some(BreakpointActionRequest::Run {
                brief: None,
                named_values: None,
            }),
            by: Actor::User,
            override_audit: None,
            released: None,
        }
    }

    /// The resolutions of `sid` in the log, as (id, released).
    async fn resolutions(
        db: &WorkspaceDb,
        sid: &SessionId,
    ) -> Result<Vec<(BreakpointId, Option<BreakpointRelease>)>, Box<dyn std::error::Error>> {
        let events = db.event_store().breakpoint_events(sid).await?;
        Ok((events.into_iter())
            .filter_map(|e| match e.payload {
                EventPayload::Session(SessionEvent::BreakpointResolved {
                    breakpoint_id,
                    released,
                    ..
                }) => Some((breakpoint_id, released)),
                EventPayload::Session(_) | EventPayload::Run(_) => None,
            })
            .collect())
    }

    #[test]
    fn a_decision_whose_wait_has_ended_keeps_the_hold() -> Result<(), String> {
        let sid = SessionId::new("ses_a");
        let target = node_a();
        let register = HeldBreakpoints::default();
        let id = BreakpointId::new("bkp_a");
        // The run's wait ended (a pause or a stop cut it) before the decision was sent.
        let (decide, decided) = oneshot::channel();
        drop(decided);
        let entry = Held {
            run_id: RunId::new("run_a"),
            state: state(&sid, &target),
            plan: plan(&sid, None, &target),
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

    #[tokio::test]
    async fn a_decision_sent_just_before_a_pause_is_resolved_once_and_never_listed() -> TestResult {
        let (_dir, db) = store().await?;
        let (sid, target, id) = (
            SessionId::new("ses_a"),
            node_a(),
            BreakpointId::new("bkp_a"),
        );
        log(&db, &sid, reached(&id, &target)).await?;
        log(&db, &sid, decided(&id)).await?;
        // The pause cut the wait after the decision was sent: the hold is kept with it.
        let register = HeldBreakpoints::default();
        let entry = Held {
            run_id: RunId::new("run_a"),
            state: state(&sid, &target),
            plan: plan(&sid, None, &target),
            decide: None,
            decided: Some(BreakpointDecision {
                action: BreakpointActionRequest::ContinueRemovingBreakpoint,
                by: Actor::User,
            }),
        };
        register.lock().insert(id.clone(), entry);
        assert!(register.of_session(&sid).is_empty());
        assert!(attention_items(&register, &[]).is_empty());
        let stop = (BreakpointRelease::Stopped, Actor::User, true);
        release_holds(&register, &db, &sid, stop).await;
        assert_eq!(resolutions(&db, &sid).await?, [(id, None)]);
        assert!(register.lock().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn a_hold_whose_run_ended_is_released_once_and_held_anew() -> TestResult {
        let (_dir, db) = store().await?;
        let (sid, target, id) = (
            SessionId::new("ses_a"),
            node_a(),
            BreakpointId::new("bkp_a"),
        );
        log(&db, &sid, reached(&id, &target)).await?;
        let register = HeldBreakpoints::default();
        let (decide, _waiting) = oneshot::channel();
        let entry = Held {
            run_id: RunId::new("run_a"),
            state: state(&sid, &target),
            plan: plan(&sid, None, &target),
            decide: Some(decide),
            decided: None,
        };
        register.lock().insert(id.clone(), entry);
        // A sibling failed and the run ended under the hold: nothing shows it, and a retry
        // never takes its id up while its release waits to be logged.
        {
            let mut all = register.lock();
            register.run_cut(&mut all, &id);
        }
        assert!(register.of_session(&sid).is_empty());
        assert!(register.taken(&id, None));
        let run_ended = (id.clone(), Some(BreakpointRelease::RunEnded));
        release_run(&register, &db, &sid, &RunId::new("run_a")).await;
        assert_eq!(
            resolutions(&db, &sid).await?,
            std::slice::from_ref(&run_ended)
        );
        // The session ending afterwards logs nothing more, and the hold is closed in the log:
        // the next run of the node logs a hold of its own.
        let finish = (BreakpointRelease::Finished, Actor::User, true);
        release_holds(&register, &db, &sid, finish).await;
        release_run(&register, &db, &sid, &RunId::new("run_a")).await;
        assert_eq!(resolutions(&db, &sid).await?, [run_ended]);
        let events = db.event_store().breakpoint_events(&sid).await?;
        assert!(unresolved(events).is_empty());
        Ok(())
    }

    #[test]
    fn a_later_decision_without_edits_keeps_the_override_mark() {
        let audit = |overrides: Vec<RunOverrideKind>, at| RunOverrideAudit {
            overrides,
            by: Actor::User,
            at_utc_ms: at,
        };
        let mut mark = None;
        merge_audit(
            &mut mark,
            Some(&audit(vec![RunOverrideKind::EditedBrief], 1)),
        );
        merge_audit(&mut mark, None);
        assert_eq!(mark, Some(audit(vec![RunOverrideKind::EditedBrief], 1)));
        let both = vec![RunOverrideKind::EditedBrief, RunOverrideKind::EditedInputs];
        merge_audit(&mut mark, Some(&audit(both.clone(), 2)));
        assert_eq!(mark, Some(audit(both, 2)));
    }

    /// Whether a run of the card `crd_1` in turn `turn`, round `round` and attempt `attempt`
    /// still holds at the card.
    async fn card_holds(
        register: &HeldBreakpoints,
        db: &WorkspaceDb,
        (turn, round, attempt): (&str, u32, u32),
    ) -> Result<bool, Box<dyn std::error::Error>> {
        let card = BreakpointTarget::Card {
            card_id: CardId::new("crd_1"),
        };
        let mut plan = plan(&SessionId::new("ses_a"), Some("crd_1"), &card);
        let (turn, card_id) = (TurnId::new(turn), CardId::new("crd_1"));
        plan.turn_id = Some(turn.clone());
        let unit = HoldUnit {
            turn_id: &turn,
            card_id: Some(&card_id),
            round,
            attempt: NonZeroU32::new(attempt).ok_or("attempt 0")?,
        };
        drop_decided_card(register, db, &mut plan, &unit).await;
        Ok(plan.targets.contains(&card))
    }

    #[tokio::test]
    async fn a_decided_card_holds_again_only_in_a_new_round_or_attempt() -> TestResult {
        let (_dir, db) = store().await?;
        let sid = SessionId::new("ses_a");
        let card = BreakpointTarget::Card {
            card_id: CardId::new("crd_1"),
        };
        let (id, register) = (BreakpointId::new("bkp_a"), HeldBreakpoints::default());
        // Held at the card in round 1, attempt 1, then paused: the resumed run holds again.
        log(&db, &sid, reached(&id, &card)).await?;
        assert!(card_holds(&register, &db, ("one", 1, 1)).await?);
        // Decided, then paused: the resumed run of that round and attempt runs straight on;
        // round 2 of the turn, a retry (attempt 2) and another turn hold there again.
        log(&db, &sid, decided(&id)).await?;
        let cases = [
            (("one", 1, 1), false),
            (("one", 2, 1), true),
            (("one", 1, 2), true),
            (("two", 1, 1), true),
        ];
        for (unit, holds) in cases {
            assert_eq!(card_holds(&register, &db, unit).await?, holds, "{unit:?}");
        }
        // A decision the pause kept for the resumed run to take keeps the card held, so the
        // run meets the hold and takes the decision.
        let entry = Held {
            run_id: RunId::new("run_a"),
            state: state(&sid, &card),
            plan: plan(&sid, Some("crd_1"), &card),
            decide: None,
            decided: Some(BreakpointDecision {
                action: BreakpointActionRequest::ContinueRemovingBreakpoint,
                by: Actor::User,
            }),
        };
        register.lock().insert(id, entry);
        assert!(card_holds(&register, &db, ("one", 1, 1)).await?);
        Ok(())
    }

    #[tokio::test]
    async fn a_card_decided_at_a_hold_logged_without_its_round_holds_again() -> TestResult {
        let (_dir, db) = store().await?;
        let sid = SessionId::new("ses_a");
        let card = BreakpointTarget::Card {
            card_id: CardId::new("crd_1"),
        };
        let id = BreakpointId::new("bkp_a");
        let mut old = reached(&id, &card);
        if let SessionEvent::BreakpointReached { round, attempt, .. } = &mut old {
            (*round, *attempt) = (None, None);
        }
        log(&db, &sid, old).await?;
        log(&db, &sid, decided(&id)).await?;
        let register = HeldBreakpoints::default();
        assert!(card_holds(&register, &db, ("one", 1, 1)).await?);
        Ok(())
    }

    #[test]
    fn an_attempt_after_a_pause_holds_as_the_one_it_goes_on_from() -> Result<(), String> {
        let (turn, card) = (TurnId::new("one"), CardId::new("crd_1"));
        let checkpoint = |attempt: u32, ended_by| -> Result<SessionCheckpoint, String> {
            Ok(SessionCheckpoint {
                session_id: SessionId::new("ses_a"),
                turn_id: turn.clone(),
                card_id: Some(card.clone()),
                attempt: NonZeroU32::new(attempt).ok_or("attempt 0")?,
                state: flow_contracts::CardExecutionState::Failed,
                run_id: None,
                output_validation: Vec::new(),
                error: None,
                verdict_approved: None,
                ended_by,
                round: Some(1),
                updated_at_utc_ms: 1,
            })
        };
        // 1 drained by a pause, 2 cut by stop now, 3 failed (a retry follows), 4.
        let cps = [
            checkpoint(1, Some(flow_contracts::AttemptEnd::Drained))?,
            checkpoint(2, Some(flow_contracts::AttemptEnd::StopNow))?,
            checkpoint(3, None)?,
        ];
        let at = |n: u32| -> Result<u32, String> {
            let n = NonZeroU32::new(n).ok_or("attempt 0")?;
            Ok(hold_attempt(&cps, (&turn, Some(&card)), n).get())
        };
        assert_eq!((at(1)?, at(2)?, at(3)?, at(4)?), (1, 1, 1, 4));
        // Another card's checkpoints never count.
        assert_eq!(
            hold_attempt(&cps, (&turn, None), NonZeroU32::MIN.saturating_add(1)).get(),
            2
        );
        Ok(())
    }
}
