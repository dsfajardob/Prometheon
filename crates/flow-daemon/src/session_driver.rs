//! The session driver: one Tokio task per active session carries out what the pure engine
//! ([`decide`]) asks, runs each step slice through [`RunManager`] (FlowCoordinator and the
//! invocation runner) and records events (stored before broadcast) and checkpoints.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    num::NonZeroU32,
    sync::{Arc, Mutex, PoisonError},
};

use flow_contracts::{
    Actor, ArtifactFilter, AssetKind, CardExecutionState as Cp, EventFilter, EventPayload,
    EventStore, FindingSeverity, FlowEngineBackend, FlowGraph, FlowTurnDef, FlowValue, NewEvent,
    NodeId, NodeKind, OutputCheckContext, OutputContract, OutputEvidence, OutputFinding,
    OutputKind, OutputValidationRecord, RunDetailsResponse, RunId, RunStatus, Session,
    SessionAssetRecord, SessionCard, SessionCheckpoint, SessionEvent, SessionId,
    SessionNodeOverride, SessionStatus, SessionTurn, TokenUsage, TurnId, TurnOutputRecord,
    TurnStatus, generate_prefixed_ulid, now_utc_ms,
    session_runtime::{GateId, OpenGate},
};
use flow_engine::{
    TurnRoundFlowEngine, bypass_disabled_nodes, output_check_for,
    session_engine::{
        decide::{EngineCommand, HoldReason, decide},
        lifecycle::{Lifecycle, LifecycleRequest, transition},
        restore::{checkpoint_unit, logged_rounds},
        slice_compiler::{EntryInputs, compile_turn_slice},
        state::{
            EngineCard, EngineEvent, PlannedTurn, SessionState, UnitKey, UnitPhase, read_verdict,
        },
    },
};
use tokio::{sync::oneshot, task::JoinSet};

use crate::{
    agent_executor::SessionRunContext,
    error::DaemonError,
    run_manager::{RunLaunch, RunManager},
    sessions_db::{
        apply_turn_status_transition, compute_session_status, finished_by_user,
        make_turn_activity_item,
    },
    sessions_routes::{apply_card_drafts, load_probed_project_folders},
    trial_runs::extract_value_and_cards,
    workspace_stores::WorkspaceStore,
};

type RunResult = Result<RunDetailsResponse, String>;

/// The sessions whose driver task is alive. The flag asks a live driver to go over its
/// session once more before it stops, so a wake-up is never lost.
#[derive(Clone, Default)]
pub struct SessionDrivers {
    active: Arc<Mutex<HashMap<SessionId, bool>>>,
    controls: Arc<Mutex<HashMap<SessionId, Arc<tokio::sync::Mutex<()>>>>>,
}

impl SessionDrivers {
    /// Starts the driver of `sid` unless one is alive (idempotent). Returns once a new driver
    /// has done everything it can do without waiting for a run.
    pub async fn ensure(&self, store: Arc<WorkspaceStore>, runs: Arc<RunManager>, sid: SessionId) {
        // Checked and claimed under one lock: two wakes never start two drivers.
        match self.lock().entry(sid.clone()) {
            Entry::Occupied(mut again) => {
                *again.get_mut() = true;
                return;
            }
            Entry::Vacant(slot) => {
                slot.insert(false);
            }
        }
        let (ready_tx, ready_rx) = oneshot::channel();
        let drivers = self.clone();
        let control = self.control(&sid);
        tokio::spawn(async move {
            // A driver that panics or is dropped frees its slot, so the next wake starts anew.
            let mut slot = Slot {
                drivers: drivers.clone(),
                sid: Some(sid.clone()),
            };
            let mut ready = Some(ready_tx);
            loop {
                if let Err(err) = drive(&store, &runs, &sid, &control, &mut ready).await {
                    tracing::warn!(session = %sid, error = %err, "session driver stopped");
                }
                ready.take().map(|tx| tx.send(()));
                let mut active = drivers.lock();
                if active.get(&sid) != Some(&true) {
                    active.remove(&sid);
                    slot.sid = None;
                    break;
                }
                active.insert(sid.clone(), false);
            }
        });
        let _ = ready_rx.await;
    }

    /// Whether a driver task is alive for `sid`: it settles a pause or a finish itself.
    pub fn driving(&self, sid: &SessionId) -> bool {
        self.lock().contains_key(sid)
    }

    /// The lock under which a route records a pause or an end and a driver starts a run: no
    /// run starts after either, and a stop misses none.
    pub fn control(&self, sid: &SessionId) -> Arc<tokio::sync::Mutex<()>> {
        let mut controls = self.controls.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(controls.entry(sid.clone()).or_default())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, bool>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Frees a driver's entry when its task ends without doing so itself.
struct Slot {
    drivers: SessionDrivers,
    sid: Option<SessionId>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(sid) = self.sid.take() {
            self.drivers.lock().remove(&sid);
        }
    }
}

struct Driver {
    store: Arc<WorkspaceStore>,
    runs: Arc<RunManager>,
    sid: SessionId,
    graph: FlowGraph,
    overrides: Vec<SessionNodeOverride>,
    state: SessionState,
    entry: EntryInputs,
    running: JoinSet<(UnitKey, RunResult)>,
    records: BTreeMap<UnitKey, Vec<OutputValidationRecord>>,
    run_ids: BTreeMap<UnitKey, RunId>,
    /// Runs started and not yet finished.
    live: BTreeSet<RunId>,
    repairing: BTreeSet<UnitKey>,
    finished: bool,
    /// How the session ended when it stopped before its work was done.
    ended: Option<SessionStatus>,
    /// The unit whose finished run is being recorded.
    finishing: Option<UnitKey>,
    control: Arc<tokio::sync::Mutex<()>>,
}

/// Why a session starts nothing more.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Halt {
    /// The runs going finish and are recorded; their units run again on resume.
    Paused,
    /// Finished by the user: the runs going finish, then the turns not done are skipped.
    Finishing,
    /// Cancelled or stopped: nothing more is recorded.
    Ended,
}

/// One pass over a session: runs until nothing can start and no run is left to wait for.
async fn drive(
    store: &Arc<WorkspaceStore>,
    runs: &Arc<RunManager>,
    sid: &SessionId,
    control: &Arc<tokio::sync::Mutex<()>>,
    ready: &mut Option<oneshot::Sender<()>>,
) -> Result<(), DaemonError> {
    let Some(mut d) = Driver::rebuild(store, runs, sid, control).await? else {
        return Ok(());
    };
    let passed = d.pass(ready).await;
    if let Err(err) = &passed {
        let finishing = d.finishing.take();
        d.stop_runs(&err.to_string(), finishing).await;
    }
    passed
}

impl Driver {
    async fn pass(&mut self, ready: &mut Option<oneshot::Sender<()>>) -> Result<(), DaemonError> {
        loop {
            // A paused or ended session starts nothing: the runs going finish (or were cut),
            // and a paused one still records what they finished.
            let halt = self.sync().await?;
            let allowed = |c: &EngineCommand| match halt {
                None => true,
                Some(Halt::Paused) => settles(c),
                Some(Halt::Finishing) => settles(c) && !matches!(c, EngineCommand::Hold { .. }),
                Some(Halt::Ended) => false,
            };
            let mut progressed = false;
            for command in decide(&self.state).into_iter().filter(allowed) {
                progressed |= self.exec(command).await?;
            }
            if progressed {
                continue;
            }
            // Every run joined so far is recorded and its turn settled: a pausing session
            // with no run left to wait for pauses only now.
            self.drained().await?;
            ready.take().map(|tx| tx.send(()));
            let Some(joined) = self.running.join_next().await else {
                return self.wrap_up().await;
            };
            let (key, result) = joined.map_err(|err| DaemonError::Internal(err.to_string()))?;
            self.finishing = Some(key.clone());
            let turn_id = key.turn_id.clone();
            if !self.cut(&key, &result).await? {
                self.finish_run(key.clone(), result).await?;
                // Paused before its output passed: the unit runs again once resumed.
                let unit = self.state.current_unit(&key.turn_id, key.card_id.as_ref());
                let open = unit
                    .is_some_and(|u| !matches!(u.phase, UnitPhase::Succeeded | UnitPhase::Failed));
                if open && self.sync().await? == Some(Halt::Paused) {
                    self.requeue(&key, "Paused before its output was checked", true)
                        .await?;
                }
            }
            self.finishing = None;
            self.done_again(&turn_id).await?;
        }
    }

    /// A run that came back cancelled while the session is paused or has ended was cut, not
    /// failed: its cut nodes are logged and, in a paused session, the unit runs again as its
    /// next attempt once the session resumes. `false` when the run was not cut.
    async fn cut(&mut self, key: &UnitKey, result: &RunResult) -> Result<bool, DaemonError> {
        let cancelled = matches!(result, Ok(d) if d.summary.status == RunStatus::Cancelled);
        let session = self.store.db().get_session(&self.sid, None).await?;
        let Some(session) = session.filter(|_| cancelled) else {
            return Ok(false);
        };
        let Some(halt) = self.halt(&session) else {
            return Ok(false);
        };
        let paused = halt == Halt::Paused;
        let finished = halt == Halt::Finishing;
        self.repairing.remove(key);
        let run_id = self.run_ids.get(key).cloned();
        if let Some(run_id) = &run_id {
            self.live.remove(run_id);
        }
        let cuts = self.store.db().list_cut_runs(&self.sid).await?;
        let cuts: Vec<_> = (cuts.into_iter())
            .filter(|c| Some(&c.run_id) == run_id.as_ref())
            .collect();
        let text = match (paused, cuts.is_empty()) {
            (true, false) => "Cut by stop now; it runs again when the session resumes",
            (true, true) => {
                "Paused before the step finished; it runs again when the session resumes"
            }
            // A pause drained it, then the user finished the session.
            (false, true) if finished => "Stopped by the pause before the session was finished",
            (false, _) => "Cut: the session ended before it finished",
        };
        for cut in cuts {
            let event = SessionEvent::RunCut {
                run_id: cut.run_id.clone(),
                node_id: Some(cut.node_id),
                reason: cut.cut_reason,
            };
            self.event(event, Some(cut.run_id)).await?;
        }
        self.requeue(key, text, paused).await?;
        Ok(true)
    }

    /// Ends the unit's attempt as cut and, `again`, asks for its next one, which starts once
    /// the session resumes; its turn waits again.
    async fn requeue(&mut self, key: &UnitKey, text: &str, again: bool) -> Result<(), DaemonError> {
        self.checkpoint(key, Cp::Failed, Some(text.to_owned()))
            .await?;
        let next = UnitKey {
            attempt: key.attempt.saturating_add(1),
            ..key.clone()
        };
        if again {
            self.checkpoint(&next, Cp::Pending, None).await?;
        }
        self.edit_turn(&key.turn_id, |t, now| {
            if t.status == TurnStatus::Running {
                apply_turn_status_transition(t, TurnStatus::Pending, now);
            }
            t.activity
                .push(make_turn_activity_item(text.to_owned(), now));
        })
        .await
    }

    /// While the session is pausing, each run that finishes is one fewer to wait for; the
    /// last one pauses it.
    async fn drained(&mut self) -> Result<(), DaemonError> {
        let left = u32::try_from(self.running.len()).unwrap_or(u32::MAX);
        let mut paused = None;
        self.try_edit(|s| {
            if s.status != SessionStatus::Pausing {
                return Ok(false);
            }
            let current = Lifecycle {
                status: s.status,
                pause_reason: s.pause_reason.clone(),
                finishing_runs: left.saturating_add(1),
            };
            let next = transition(&current, &LifecycleRequest::RunDrained, &self.state)
                .map_err(|err| DaemonError::Internal(format!("{err:?}")))?;
            s.status = next.status;
            s.finishing_runs_count =
                (next.status == SessionStatus::Pausing).then_some(next.finishing_runs);
            paused = next
                .pause_reason
                .filter(|_| next.status == SessionStatus::Paused);
            Ok(true)
        })
        .await?;
        match paused {
            Some(reason) => {
                self.event(SessionEvent::SessionPaused { reason }, None)
                    .await
            }
            None => Ok(()),
        }
    }

    /// Once the last run of a session the user finished is recorded, its turns not done are
    /// skipped.
    async fn wrap_up(&mut self) -> Result<(), DaemonError> {
        let planned: BTreeSet<_> = self.state.turns.iter().map(|t| t.turn_id.clone()).collect();
        self.try_edit(|s| {
            if !finished_by_user(s) {
                return Ok(false);
            }
            let now = now_utc_ms();
            let open = |t: &&mut SessionTurn| {
                planned.contains(&t.id)
                    && !matches!(t.status, TurnStatus::Done | TurnStatus::Skipped)
            };
            let mut skipped = false;
            for turn in s.turns.iter_mut().filter(open) {
                apply_turn_status_transition(turn, TurnStatus::Skipped, now);
                let text = "Skipped: the session was finished".to_owned();
                turn.activity.push(make_turn_activity_item(text, now));
                skipped = true;
            }
            Ok(skipped)
        })
        .await
    }

    /// Ends a failed pass without leaving runs going: cancels the live ones, waits for every
    /// unit, records each (and `finishing`, the one being recorded) as failed and fails their
    /// turns, so each shows Retry (best effort; a rebuild fails what is left `running`).
    async fn stop_runs(&mut self, reason: &str, finishing: Option<UnitKey>) {
        for run_id in std::mem::take(&mut self.live) {
            let _ = self.runs.cancel_run(&run_id).await;
        }
        let text = format!("Interrupted: {reason}");
        let mut stopped: Vec<UnitKey> = finishing.into_iter().collect();
        while let Some(joined) = self.running.join_next().await {
            stopped.extend(joined.ok().map(|(key, _)| key));
        }
        let mut turns = BTreeSet::new();
        for key in stopped {
            let _ = self.checkpoint(&key, Cp::Failed, Some(text.clone())).await;
            turns.insert(key.turn_id);
        }
        for turn_id in turns {
            let status = TurnStatus::Failed;
            let _ = self
                .edit_turn(&turn_id, |t, now| {
                    apply_turn_status_transition(t, status, now);
                    t.activity.push(make_turn_activity_item(text.clone(), now));
                })
                .await;
            let event = SessionEvent::TurnFinished { turn_id, status };
            let _ = self.event(event, None).await;
        }
    }
}

impl Driver {
    /// The engine state as the store has it: turn statuses, cards, the rounds of the event log
    /// and the latest checkpoint of each unit. A checkpoint left `running` by a stopped daemon
    /// counts as failed; a `pending` one is a retry asked for.
    async fn rebuild(
        store: &Arc<WorkspaceStore>,
        runs: &Arc<RunManager>,
        sid: &SessionId,
        control: &Arc<tokio::sync::Mutex<()>>,
    ) -> Result<Option<Self>, DaemonError> {
        let db = store.db();
        let Some(session) = db.get_session(sid, None).await? else {
            return Ok(None);
        };
        let Some(snap) = session.launch_snapshot else {
            return Ok(None);
        };
        let overrides = snap.node_overrides.unwrap_or_default();
        // Nodes off for this session never run: their downstream is handed what they would
        // have been handed. The set START froze at launch is exact (the flow's own off flags
        // are already in it, less the nodes the session turned back on); older snapshots
        // fall back to the session's own switches on top of the flow's flags.
        let mut compiled = TurnRoundFlowEngine.compile_config_to_graph(&snap.flow)?;
        let off: BTreeSet<NodeId> = match snap.disabled_node_ids {
            Some(exact) => {
                compiled.nodes.iter_mut().for_each(clear_off_flags);
                exact.into_iter().collect()
            }
            None => (overrides.iter())
                .filter(|o| o.changes.enabled == Some(false))
                .map(|o| o.node_id.clone())
                .collect(),
        };
        let mut graph = bypass_disabled_nodes(&compiled, &off);
        // Launch values of text inputs, keyed by the Input node's id.
        let named = snap.named_inputs.unwrap_or_default();
        for node in &mut graph.nodes {
            if let (NodeKind::Input { value }, Some(text)) =
                (&mut node.kind, named.get(node.id.as_str()))
                && matches!(value, FlowValue::Text(_))
            {
                *value = FlowValue::Text(text.clone());
            }
        }
        // Each turn runs the step it was launched for, found by the step's id. A session
        // launched before turns named their step (no turn names one) pairs them by position.
        let steps = &snap.flow.turns;
        let by_position = session.turns.iter().all(|t| t.step_id.is_none());
        let mut ordered: Vec<&FlowTurnDef> = steps.iter().collect();
        ordered.sort_by_key(|s| s.order_index);
        let mut turns: Vec<&SessionTurn> = session.turns.iter().collect();
        turns.sort_by_key(|t| t.order_index);
        let mut planned = Vec::new();
        for (index, turn) in turns.into_iter().enumerate() {
            let step = match &turn.step_id {
                Some(id) => steps.iter().find(|s| &s.id == id),
                None => ordered.get(index).copied().filter(|_| by_position),
            };
            match step {
                None => {
                    tracing::warn!(session = %sid, turn = %turn.id, "the turn runs no flow step; skipped")
                }
                Some(_) if turn.status == TurnStatus::Skipped => {}
                Some(step) => planned.push(PlannedTurn {
                    turn_id: turn.id.clone(),
                    step: step.clone(),
                }),
            }
        }
        let flow_rounds = snap.flow.settings.as_ref().and_then(|s| s.max_rounds);
        let max_rounds = snap.max_rounds.or(flow_rounds).unwrap_or(NonZeroU32::MIN);
        let mut state = SessionState::new(planned, max_rounds);
        // The output of a step that no turn runs (skipped, or its turn removed) counts as
        // delivered (absent but satisfied): it never blocks a later step that requires it.
        let runs_step = |id| state.turns.iter().any(|t| &t.step.id == id);
        let absent: Vec<_> = steps.iter().filter(|s| !runs_step(&s.id)).collect();
        let delivered = absent.into_iter().filter_map(|s| s.output_name.clone());
        state.outputs.extend(delivered.collect::<Vec<_>>());
        let filter = EventFilter {
            session_id: Some(sid.clone()),
            run_id: None,
        };
        let log: Vec<_> = (db.event_store().replay(&filter, 0, u32::MAX).await?)
            .into_iter()
            .filter_map(|e| match e.payload {
                EventPayload::Session(event) => Some(event),
                EventPayload::Run(_) => None,
            })
            .collect();
        let logged = logged_rounds(&log);
        state.round = logged.round;
        // A turn completes in the round its log says; one a person marked done, in this one.
        for turn in session
            .turns
            .iter()
            .filter(|t| t.status == TurnStatus::Done)
        {
            let output = state.turn(&turn.id).map(|p| p.step.output_name.clone());
            if let Some(output) = output {
                let round = logged.completed.get(&turn.id).copied();
                state
                    .completed
                    .insert(turn.id.clone(), round.unwrap_or(state.round));
                state.outputs.extend(output);
            }
        }
        state.cards = session.cards.iter().map(engine_card).collect();
        // Each gate comes back in the round it opened in, with its decisions, before the
        // checkpoints: a send back's next attempt is already one of them (a pending one).
        let mut opened_in = BTreeMap::new();
        let mut round = 0;
        for event in &log {
            if let SessionEvent::RoundStarted { round: r } = event {
                round = *r;
            } else if let SessionEvent::GateOpened { gate_id, .. } = event {
                opened_in.insert(gate_id.clone(), round);
            }
        }
        let decisions = db.list_gate_decisions(sid).await?;
        // A gate closed because its turn or session went away is not one the engine waits on.
        let gates = db.list_gates(Some(sid)).await?.into_iter();
        for (mut gate, _) in gates.filter(|(g, _)| g.closed_note.is_none()) {
            state.round = opened_in
                .get(&gate.gate_id)
                .copied()
                .unwrap_or(logged.round);
            gate.version = NonZeroU32::MIN;
            let gate_id = gate.gate_id.clone();
            let decided = decisions.iter().filter(|d| d.gate_id == gate_id);
            let events = decided.map(|d| EngineEvent::GateDecided {
                gate_id: gate_id.clone(),
                version: d.version,
                decision: d.decision.clone(),
            });
            for event in std::iter::once(EngineEvent::GateOpened { gate }).chain(events) {
                match flow_engine::session_engine::state::apply(state.clone(), &event) {
                    Ok(next) => state = next,
                    Err(err) => tracing::warn!(session = %sid, ?err, "a stored gate was left out"),
                }
            }
        }
        state.round = logged.round;
        let mut entry = EntryInputs::new();
        let mut reawait = Vec::new();
        for (seq, mut cp) in (0u64..).zip(db.list_checkpoints(sid).await?) {
            if let (Cp::Succeeded, Some(run_id)) = (cp.state, &cp.run_id)
                && let Ok(Some(details)) = runs.get_run_details(run_id).await
            {
                keep_outputs(&mut entry, &details);
            }
            if let (Cp::Succeeded, Some(approved)) = (cp.state, cp.verdict_approved) {
                let key = UnitKey {
                    turn_id: cp.turn_id.clone(),
                    card_id: cp.card_id.clone(),
                    attempt: cp.attempt,
                };
                state.verdicts.insert(key, approved);
            }
            // A run still going is awaited again; one that is gone failed the attempt.
            if cp.state == Cp::Running {
                match cp.run_id.clone() {
                    Some(run_id) if run_is_live(runs, &run_id).await => {
                        let key = UnitKey {
                            turn_id: cp.turn_id.clone(),
                            card_id: cp.card_id.clone(),
                            attempt: cp.attempt,
                        };
                        reawait.push((key, run_id, cp.output_validation.clone()));
                    }
                    Some(_) | None => {
                        cp.state = Cp::Failed;
                        cp.error = Some("Interrupted: its run is no longer running".to_owned());
                        cp.updated_at_utc_ms = now_utc_ms();
                        db.save_checkpoint(&cp).await?;
                    }
                }
            }
            let unit = checkpoint_unit(&cp, seq);
            state.units.insert((cp.turn_id, cp.card_id), unit);
        }
        let mut driver = Self {
            store: Arc::clone(store),
            runs: Arc::clone(runs),
            sid: sid.clone(),
            graph,
            overrides,
            state,
            entry,
            running: JoinSet::new(),
            records: BTreeMap::new(),
            run_ids: BTreeMap::new(),
            live: BTreeSet::new(),
            repairing: BTreeSet::new(),
            finished: logged.ended.is_some(),
            ended: logged.ended.filter(|s| *s != SessionStatus::Completed),
            finishing: None,
            control: Arc::clone(control),
        };
        for (key, run_id, records) in reawait {
            driver.records.insert(key.clone(), records);
            driver.await_run(key, run_id);
        }
        Ok(Some(driver))
    }

    fn await_run(&mut self, key: UnitKey, run_id: RunId) {
        self.run_ids.insert(key.clone(), run_id.clone());
        self.live.insert(run_id.clone());
        let runs = Arc::clone(&self.runs);
        self.running
            .spawn(async move { (key, wait_for_run(&runs, &run_id).await) });
    }

    /// Carries out one command; `true` when the engine state moved on.
    async fn exec(&mut self, command: EngineCommand) -> Result<bool, DaemonError> {
        match command {
            EngineCommand::StartRound { round } => {
                self.apply(EngineEvent::RoundStarted { round })?;
                self.edit(|s| {
                    s.current_round = round;
                    settle_running(s);
                })
                .await?;
                self.event(SessionEvent::RoundStarted { round }, None)
                    .await?;
            }
            EngineCommand::StartTurn {
                key,
                step_id,
                round,
            } => {
                let Some(_starting) = self.may_start().await? else {
                    return Ok(false);
                };
                self.apply(EngineEvent::TurnStarted { key: key.clone() })?;
                let turn_id = key.turn_id.clone();
                let event = SessionEvent::TurnStarted {
                    turn_id: turn_id.clone(),
                    step_id,
                    round,
                };
                self.edit_turn(&turn_id, |t, now| {
                    apply_turn_status_transition(t, TurnStatus::Running, now)
                })
                .await?;
                self.event(event, None).await?;
                self.start_run(key, None).await?;
            }
            // The driver checks an output as soon as its run ends (`finish_run`).
            EngineCommand::CheckOutput { .. } => return Ok(false),
            EngineCommand::RepairOutput { key, message } => {
                let Some(_starting) = self.may_start().await? else {
                    return Ok(false);
                };
                if !self.repairing.insert(key.clone()) {
                    return Ok(false);
                }
                let text = format!("Asked for a repair: {message}");
                self.edit_turn(&key.turn_id, |t, now| {
                    t.activity.push(make_turn_activity_item(text.clone(), now))
                })
                .await?;
                self.start_run(key, Some(message)).await?;
            }
            EngineCommand::CompleteTurn { turn_id } => {
                self.apply(EngineEvent::TurnCompleted {
                    turn_id: turn_id.clone(),
                })?;
                let status = TurnStatus::Done;
                self.edit_turn(&turn_id, |t, now| {
                    apply_turn_status_transition(t, status, now)
                })
                .await?;
                self.event(SessionEvent::TurnFinished { turn_id, status }, None)
                    .await?;
            }
            EngineCommand::MoveCard { card_id, to } => {
                let Some(from) = self
                    .state
                    .cards
                    .iter()
                    .find(|c| c.id == card_id)
                    .map(|c| c.column)
                else {
                    return Ok(false);
                };
                self.apply(EngineEvent::CardMoved {
                    card_id: card_id.clone(),
                    to,
                })?;
                let event = SessionEvent::CardMoved {
                    card_id: card_id.clone(),
                    from,
                    to,
                    by: Actor::System,
                };
                self.edit(|s| {
                    s.cards
                        .iter_mut()
                        .filter(|c| c.id == card_id)
                        .for_each(|c| c.column = to)
                })
                .await?;
                self.event(event, None).await?;
            }
            EngineCommand::Hold { turn_id, reason } => {
                if let Some(turn_id) = turn_id {
                    self.hold(&turn_id, reason).await?;
                }
                return Ok(false);
            }
            EngineCommand::OpenGate { turn_id, kind } => {
                let step = self.step(&turn_id)?;
                let prompt = step.gate.and_then(|g| g.prompt).unwrap_or_else(|| {
                    format!("Decide on '{}' before the session goes on", step.title)
                });
                let gate = OpenGate {
                    gate_id: GateId::new(generate_prefixed_ulid("gat")),
                    session_id: self.sid.clone(),
                    kind,
                    version: NonZeroU32::MIN,
                    prompt: prompt.clone(),
                    turn_id: Some(turn_id.clone()),
                    card_id: None,
                    node_id: None,
                    opened_at_utc_ms: now_utc_ms(),
                    closed_note: None,
                };
                self.store.db().open_gate(&gate).await?;
                let gate_id = gate.gate_id.clone();
                self.apply(EngineEvent::GateOpened { gate })?;
                self.edit_turn(&turn_id, |t, now| {
                    if t.status != TurnStatus::WaitingForYou {
                        apply_turn_status_transition(t, TurnStatus::WaitingForYou, now);
                    }
                    t.activity
                        .push(make_turn_activity_item(prompt.clone(), now));
                })
                .await?;
                let event = SessionEvent::GateOpened {
                    gate_id,
                    kind,
                    turn_id: Some(turn_id),
                    card_id: None,
                    prompt,
                };
                self.event(event, None).await?;
            }
            EngineCommand::EndSession { status } => {
                if !std::mem::replace(&mut self.finished, true) {
                    self.ended = Some(status);
                    // Stopped at a gate: the turn that waited for the decision waits no more.
                    let stopped = status == SessionStatus::Stopped;
                    self.edit(|s| {
                        settle_running(s);
                        let now = now_utc_ms();
                        let waiting = s
                            .turns
                            .iter_mut()
                            .filter(|t| stopped && t.status == TurnStatus::WaitingForYou);
                        waiting.for_each(|t| {
                            apply_turn_status_transition(t, TurnStatus::Pending, now)
                        });
                    })
                    .await?;
                    self.event(SessionEvent::SessionFinished { status }, None)
                        .await?;
                    // Stop here does not wait for the runs going: they are cut.
                    for run_id in &self.live {
                        let _ = self.runs.cancel_run(run_id).await;
                    }
                }
                return Ok(false);
            }
            EngineCommand::FinishSession => {
                if !std::mem::replace(&mut self.finished, true) {
                    let status = SessionStatus::Completed;
                    self.ended = Some(status);
                    let done: Vec<TurnId> = self.state.completed.keys().cloned().collect();
                    self.edit(|s| {
                        let now = now_utc_ms();
                        let running = s
                            .turns
                            .iter_mut()
                            .filter(|t| t.status == TurnStatus::Running);
                        for t in running.filter(|t| done.contains(&t.id)) {
                            apply_turn_status_transition(t, TurnStatus::Done, now);
                        }
                    })
                    .await?;
                    self.event(SessionEvent::SessionFinished { status }, None)
                        .await?;
                }
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Compiles the unit's step slice and starts it as a run with the session's brief, the
    /// unit's card and any repair asked for; a slice that does not compile or start ends the
    /// attempt at once with the reason.
    async fn start_run(&mut self, key: UnitKey, repair: Option<String>) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        let session = self.store.db().get_session(&self.sid, None).await?;
        let (brief, cards) = session.map(|s| (s.brief, s.cards)).unwrap_or_default();
        let card = cards
            .into_iter()
            .find(|c| Some(&c.id) == key.card_id.as_ref());
        let context = SessionRunContext {
            session_id: self.sid.clone(),
            turn_id: key.turn_id.clone(),
            brief,
            card,
            repair,
        };
        let started = match compile_turn_slice(&self.graph, &step, &self.overrides, &self.entry) {
            Ok(mut slice) => {
                // The slice is checked as a flow of its own: only its step, earlier ones done.
                if let Some(meta) = slice.graph.ui_meta.as_mut() {
                    meta.turns.retain(|t| t.id == step.id);
                    meta.turns.iter_mut().for_each(|t| t.requires = None);
                }
                let root = Some(self.store.paths().workspace_root.clone());
                let launch = RunLaunch::Graph {
                    flow: slice.graph,
                    workspace_root: root,
                    session: Some(context),
                };
                self.runs
                    .start_run(launch)
                    .await
                    .map_err(|e| DaemonError::from(e).to_string())
            }
            Err(err) => Err(format!("The step could not be prepared: {err:?}")),
        };
        let run_id = match started {
            Ok(started) => started.run_id,
            Err(reason) => {
                self.running.spawn(async move { (key, Err(reason)) });
                return Ok(());
            }
        };
        let event = SessionEvent::StepRunStarted {
            turn_id: key.turn_id.clone(),
            run_id: run_id.clone(),
        };
        self.await_run(key.clone(), run_id.clone());
        self.checkpoint(&key, Cp::Running, None).await?;
        self.event(event, Some(run_id)).await
    }

    /// Records the end of a run and checks the step's output against its declared kind; a
    /// passing output is added to the turn.
    async fn finish_run(&mut self, key: UnitKey, result: RunResult) -> Result<(), DaemonError> {
        self.repairing.remove(&key);
        if let Some(run_id) = self.run_ids.get(&key) {
            self.live.remove(run_id);
        }
        self.apply(EngineEvent::RunFinished { key: key.clone() })?;
        let step = self.step(&key.turn_id)?;
        let kind = step.output_kind.unwrap_or(OutputKind::Any);
        let unit = self.state.current_unit(&key.turn_id, key.card_id.as_ref());
        let mut attempt = NonZeroU32::MIN.saturating_add(unit.map_or(0, |u| u.checks));
        let in_step = |id: &NodeId| {
            let node = self.graph.nodes.iter().find(|n| &n.id == id);
            node.and_then(|n| n.ui_meta.as_ref())
                .and_then(|m| m.turn_id.as_ref())
                == Some(&step.id)
        };
        if let Ok(details) = &result {
            let (run_id, status) = (details.summary.run_id.clone(), details.summary.status);
            let turn_id = key.turn_id.clone();
            let event = SessionEvent::StepRunFinished {
                turn_id,
                run_id: run_id.clone(),
                status,
            };
            keep_outputs(&mut self.entry, details);
            self.record_usage_and_assets(&key, details).await?;
            self.event(event, Some(run_id)).await?;
        }
        let ok = result
            .as_ref()
            .ok()
            .filter(|d| d.summary.status == RunStatus::Succeeded);
        let out = ok.and_then(|d| {
            d.nodes
                .iter()
                .rev()
                .find(|n| in_step(&n.node_id) && !n.outputs.is_empty())
        });
        let value = out.and_then(|n| n.outputs.values().next().cloned());
        let node_id = out.map_or_else(|| NodeId::from(step.id.as_str()), |n| n.node_id.clone());
        let contract = contract_for(kind);
        // A Cards step's cards are read from its output and checked as evidence.
        let drafts = out
            .filter(|_| kind == OutputKind::Cards)
            .map(|n| extract_value_and_cards(kind, &n.outputs).1)
            .unwrap_or_default();
        let evidence = OutputEvidence {
            card_drafts: drafts.clone(),
            ..OutputEvidence::default()
        };
        let context = OutputCheckContext {
            contract,
            value: value.clone(),
            evidence,
        };
        let mut found = output_check_for(kind).check(&context);
        let mut verdict = None;
        if ok.is_some() && found.passed() && kind == OutputKind::Verdict {
            match read_verdict(value.as_ref()) {
                Ok(approved) => verdict = Some(approved),
                Err(finding) => found.findings.push(finding),
            }
        }
        if ok.is_some()
            && found.passed()
            && kind == OutputKind::Cards
            && let Err(message) = self.put_cards_on_board(&key.turn_id, drafts).await
        {
            found.findings.push(OutputFinding {
                severity: FindingSeverity::Error,
                message,
                path: None,
            });
        }
        if ok.is_none() {
            let reason = result.as_ref().err().cloned();
            let message = reason.unwrap_or_else(|| "The step's run did not succeed".to_owned());
            found.findings = vec![OutputFinding {
                severity: FindingSeverity::Error,
                message,
                path: None,
            }];
            // A run that did not succeed gets no repair attempt.
            attempt = attempt.max(NonZeroU32::MIN.saturating_add(1));
        }
        let (passed, errors) = (found.passed(), found.findings.clone());
        let delivered_kind = value.as_ref().map(|_| kind);
        let record = OutputValidationRecord {
            expected_kind: kind,
            delivered_kind,
            passed,
            errors,
            attempt,
        };
        self.apply(EngineEvent::OutputChecked {
            key: key.clone(),
            record: record.clone(),
        })?;
        if let Some(approved) = verdict
            && self.state.succeeded(&key.turn_id, key.card_id.as_ref())
        {
            self.give_verdict(&key, approved).await?;
        }
        let turn_id = key.turn_id.clone();
        let checked = SessionEvent::OutputChecked {
            turn_id: turn_id.clone(),
            node_id,
            result: found,
        };
        let messages: Vec<_> = record.errors.iter().map(|f| f.message.clone()).collect();
        self.records.entry(key.clone()).or_default().push(record);
        let phase = self
            .state
            .current_unit(&turn_id, key.card_id.as_ref())
            .map(|u| &u.phase);
        let state = match phase {
            Some(UnitPhase::Succeeded) => Cp::Succeeded,
            Some(UnitPhase::Failed) => Cp::Failed,
            Some(_) | None => Cp::Running,
        };
        self.checkpoint(
            &key,
            state,
            (state == Cp::Failed).then(|| messages.join("; ")),
        )
        .await?;
        let (Some(value), Cp::Succeeded) = (value, state) else {
            return self.event(checked, None).await;
        };
        let card = key
            .card_id
            .as_ref()
            .and_then(|id| self.state.cards.iter().find(|c| &c.id == id));
        let card_code = card.map(|c| c.code.clone());
        let label = step.output_name.clone().unwrap_or(step.title.clone());
        let card_code = &card_code;
        self.edit_turn(&turn_id, |t, now| {
            let text = if let FlowValue::Text(text) = &value {
                text.clone()
            } else {
                format!("{value:?}")
            };
            let summary = text.chars().take(280).collect();
            let id = generate_prefixed_ulid("out");
            t.outputs.push(TurnOutputRecord {
                id,
                label: label.clone(),
                kind,
                summary,
                card_code: card_code.clone(),
                branch_or_path: None,
                status_badge: None,
                asset_hash: None,
                created_at_utc_ms: now,
            });
        })
        .await?;
        self.event(checked, None).await
    }

    /// Records what a reviewing attempt that passed its check decided. A rejection sends the
    /// card back (for a whole-step review, every card it covered), which counts on the card.
    async fn give_verdict(&mut self, key: &UnitKey, approved: bool) -> Result<(), DaemonError> {
        self.apply(EngineEvent::VerdictGiven {
            key: key.clone(),
            approved,
        })?;
        if approved {
            return Ok(());
        }
        let sent_back: Vec<_> = match &key.card_id {
            Some(card_id) => vec![card_id.clone()],
            None => {
                let review = self.state.turn(&key.turn_id);
                let covered =
                    |c: &&EngineCard| review.is_some_and(|r| self.state.covered(r, &c.id));
                let cards = self.state.open_cards().filter(covered);
                cards.map(|c| c.id.clone()).collect()
            }
        };
        self.edit(|s| {
            let cards = s.cards.iter_mut().filter(|c| sent_back.contains(&c.id));
            cards.for_each(|c| c.sent_back_count = c.sent_back_count.saturating_add(1));
        })
        .await
    }

    /// Puts the cards a Cards step delivered on the board the way a card sync does; the
    /// per-card steps after it then run over them.
    async fn put_cards_on_board(
        &self,
        turn_id: &TurnId,
        drafts: Vec<flow_contracts::StructuredCardDraft>,
    ) -> Result<(), String> {
        let db = self.store.db();
        let session = db.get_session(&self.sid, None).await;
        let project = session.ok().flatten().and_then(|s| s.project_id);
        let now = now_utc_ms();
        let folders = load_probed_project_folders(&self.store, project.as_ref(), now).await;
        let folders = folders.map_err(|e| e.0.detail)?;
        let mut refused = None;
        let edited = self
            .try_edit(|s| {
                let Some(idx) = s.turns.iter().position(|t| &t.id == turn_id) else {
                    return Ok(false);
                };
                let author = "Agent";
                let put = apply_card_drafts(s, idx, drafts.clone(), author, &folders, now);
                refused = put.err().map(|e| e.0.detail);
                Ok(refused.is_none())
            })
            .await;
        edited.map_err(|e| e.to_string())?;
        refused.map_or(Ok(()), Err)
    }

    /// Adds what the run's nodes of this step spent to the turn and to each of its agents, and
    /// the files they produced (asset outputs and the turn's artifacts) to the session's assets.
    async fn record_usage_and_assets(
        &self,
        key: &UnitKey,
        details: &RunDetailsResponse,
    ) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        let agent_of = |id: &NodeId| {
            let node = self.graph.nodes.iter().find(|n| &n.id == id);
            node.filter(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id))
                .map(|n| match &n.kind {
                    NodeKind::Agent { agent_id, .. } => agent_id.clone(),
                    NodeKind::Start {}
                    | NodeKind::End {}
                    | NodeKind::Input { .. }
                    | NodeKind::Code { .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::LoopController { .. }
                    | NodeKind::Router { .. } => None,
                })
        };
        let spent: Vec<_> = (details.nodes.iter())
            .filter_map(|n| Some((agent_of(&n.node_id)?, n.token_usage)))
            .collect();
        let now = now_utc_ms();
        let mut assets: Vec<SessionAssetRecord> = (details.nodes.iter())
            .filter(|n| agent_of(&n.node_id).is_some())
            .flat_map(|n| n.outputs.values())
            .filter_map(|v| match v {
                FlowValue::Asset(h) => Some(SessionAssetRecord {
                    id: h.hash.to_string(),
                    filename: h.filename.clone(),
                    kind: h.kind,
                    mime: h.mime.clone(),
                    size_bytes: h.size_bytes,
                    turn_id: Some(key.turn_id.clone()),
                    producer_agent: h.producer_node.to_string(),
                    blake3_hash: Some(h.hash.clone()),
                    preview_url_or_path: None,
                    created_at_utc_ms: now,
                }),
                FlowValue::Text(_)
                | FlowValue::Json(_)
                | FlowValue::Workspace(_)
                | FlowValue::Skip => None,
            })
            .collect();
        let filter = ArtifactFilter {
            session_id: Some(self.sid.clone()),
            turn_id: Some(key.turn_id.clone()),
            ..ArtifactFilter::default()
        };
        let artifacts = self.store.db().list_artifacts(&filter).await?;
        assets.extend(artifacts.into_iter().map(|a| SessionAssetRecord {
            id: a.id,
            filename: a.name,
            kind: asset_kind(&a.mime),
            mime: a.mime,
            size_bytes: a.size_bytes,
            turn_id: Some(a.turn_id),
            producer_agent: a.producer,
            blake3_hash: Some(a.blake3_hash).filter(|h| !h.as_str().is_empty()),
            preview_url_or_path: Some(a.relative_path),
            created_at_utc_ms: a.created_at_utc_ms,
        }));
        let turn_id = &key.turn_id;
        self.edit(|s| {
            for asset in &assets {
                if !s.assets.iter().any(|a| a.id == asset.id) {
                    s.assets.push(asset.clone());
                }
            }
            let Some(turn) = s.turns.iter_mut().find(|t| &t.id == turn_id) else {
                return;
            };
            for (agent_id, used) in spent.iter().cloned() {
                add_tokens(&mut turn.tokens, used);
                let agent = turn.agents.iter_mut().find(|a| a.agent_id == agent_id);
                if let Some(agent) = agent.filter(|_| agent_id.is_some()) {
                    add_tokens(&mut agent.tokens, used);
                }
            }
        })
        .await
    }

    /// A turn already completed this round that a newly unblocked card re-entered goes Done
    /// again once every unit of it this round has passed.
    async fn done_again(&mut self, turn_id: &TurnId) -> Result<(), DaemonError> {
        let completed = self
            .state
            .turn(turn_id)
            .is_some_and(|t| self.state.is_completed(t));
        let round = self.state.round;
        let units = self
            .state
            .units
            .iter()
            .filter(|((t, _), u)| t == turn_id && u.round == round);
        if !completed
            || !units
                .into_iter()
                .all(|(_, u)| u.phase == UnitPhase::Succeeded)
        {
            return Ok(());
        }
        let session = self.store.db().get_session(&self.sid, None).await?;
        let turns = session.map(|s| s.turns).unwrap_or_default();
        if !turns
            .iter()
            .any(|t| &t.id == turn_id && t.status == TurnStatus::Running)
        {
            return Ok(());
        }
        let status = TurnStatus::Done;
        self.edit_turn(turn_id, |t, now| {
            apply_turn_status_transition(t, status, now)
        })
        .await?;
        let turn_id = turn_id.clone();
        self.event(SessionEvent::TurnFinished { turn_id, status }, None)
            .await
    }

    /// Shows once why the turn cannot go on: a failed turn waits for a retry.
    async fn hold(&mut self, turn_id: &TurnId, reason: HoldReason) -> Result<(), DaemonError> {
        let failed = reason == HoldReason::Failed;
        let status = if failed {
            TurnStatus::Failed
        } else {
            TurnStatus::WaitingForYou
        };
        let text = format!("On hold: {reason:?}");
        let session = self.store.db().get_session(&self.sid, None).await?;
        let turns = session.map(|s| s.turns).unwrap_or_default();
        if turns
            .iter()
            .find(|t| &t.id == turn_id)
            .is_none_or(|t| t.status == status)
        {
            return Ok(());
        }
        self.edit_turn(turn_id, |t, now| {
            apply_turn_status_transition(t, status, now);
            t.activity.push(make_turn_activity_item(text.clone(), now));
        })
        .await?;
        // A failed turn has finished; any other hold only waits, and says what for.
        let turn_id = turn_id.clone();
        let event = if failed {
            SessionEvent::TurnFinished { turn_id, status }
        } else {
            SessionEvent::TurnHeld {
                turn_id: Some(turn_id),
                reason: Some(text),
            }
        };
        self.event(event, None).await
    }

    /// Holds the session's control lock while the session goes on, so a run started under it
    /// is one the routes see; `None` when it is halted.
    async fn may_start(&mut self) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, DaemonError> {
        let guard = Arc::clone(&self.control).lock_owned().await;
        let session = self.store.db().get_session(&self.sid, None).await?;
        let halt = session.and_then(|s| self.halt(&s));
        Ok(halt.is_none().then_some(guard))
    }

    /// Why the session starts nothing more; an end the user asked for holds from here on.
    fn halt(&mut self, session: &Session) -> Option<Halt> {
        let halt = if session.pause_reason.is_some() {
            Halt::Paused
        } else if finished_by_user(session) {
            Halt::Finishing
        } else if matches!(
            session.status,
            SessionStatus::Cancelled | SessionStatus::Stopped
        ) {
            Halt::Ended
        } else {
            return None;
        };
        if halt != Halt::Paused {
            self.finished = true;
            self.ended.get_or_insert(session.status);
        }
        Some(halt)
    }

    /// Cards put on the board since the driver last looked join the engine state. Answers
    /// why the session is halted, `None` when it goes on.
    async fn sync(&mut self) -> Result<Option<Halt>, DaemonError> {
        let Some(session) = self.store.db().get_session(&self.sid, None).await? else {
            return Ok(None);
        };
        for card in &session.cards {
            if !self.state.cards.iter().any(|c| c.id == card.id) {
                self.apply(EngineEvent::CardAdded {
                    card: engine_card(card),
                })?;
            }
        }
        Ok(self.halt(&session))
    }

    fn step(&self, turn_id: &TurnId) -> Result<FlowTurnDef, DaemonError> {
        let step = self.state.turn(turn_id).map(|t| t.step.clone());
        step.ok_or_else(|| DaemonError::NotFound(format!("Turn '{turn_id}'")))
    }

    fn apply(&mut self, event: EngineEvent) -> Result<(), DaemonError> {
        let next = flow_engine::session_engine::state::apply(self.state.clone(), &event);
        self.state =
            next.map_err(|err| DaemonError::Internal(format!("session engine refused {err:?}")))?;
        Ok(())
    }

    async fn event(&self, event: SessionEvent, run: Option<RunId>) -> Result<(), DaemonError> {
        let new = NewEvent::session(self.sid.clone(), run, event);
        self.store.db().event_store().append(new).await?;
        Ok(())
    }

    async fn checkpoint(
        &self,
        key: &UnitKey,
        state: Cp,
        error: Option<String>,
    ) -> Result<(), DaemonError> {
        self.store
            .db()
            .save_checkpoint(&SessionCheckpoint {
                session_id: self.sid.clone(),
                turn_id: key.turn_id.clone(),
                card_id: key.card_id.clone(),
                attempt: key.attempt,
                state,
                run_id: self.run_ids.get(key).cloned(),
                output_validation: self.records.get(key).cloned().unwrap_or_default(),
                error,
                verdict_approved: self.state.verdicts.get(key).copied(),
                round: (self
                    .state
                    .units
                    .get(&(key.turn_id.clone(), key.card_id.clone())))
                .map(|u| u.round),
                updated_at_utc_ms: now_utc_ms(),
            })
            .await
    }

    async fn edit(&self, mut change: impl FnMut(&mut Session)) -> Result<(), DaemonError> {
        self.try_edit(|s| {
            change(s);
            Ok(true)
        })
        .await
    }

    /// Reads the session, applies `change` and writes it back unless `change` answers `false`;
    /// a write that lost the race against another one is read and applied again.
    async fn try_edit(
        &self,
        mut change: impl FnMut(&mut Session) -> Result<bool, DaemonError>,
    ) -> Result<(), DaemonError> {
        let db = self.store.db();
        for _ in 0..EDIT_TRIES {
            let Some(mut session) = db.get_session(&self.sid, None).await? else {
                return Ok(());
            };
            let read = session.updated_at_utc_ms;
            if !change(&mut session)? {
                return Ok(());
            }
            let computed = compute_session_status(&session.turns, &session.cards);
            // A pause or a cancel the user asked for holds until they resume.
            let held = session.pause_reason.is_some()
                || session.status == SessionStatus::Cancelled
                || finished_by_user(&session);
            session.status = match self.ended {
                Some(ended) => ended,
                None if held => session.status,
                None => computed,
            };
            let active = [
                TurnStatus::Pending,
                TurnStatus::Running,
                TurnStatus::WaitingForYou,
            ];
            let next = session.turns.iter().find(|t| active.contains(&t.status));
            session.active_turn_id = next.map(|t| t.id.clone());
            session.updated_at_utc_ms = now_utc_ms();
            match db.update_session(&session, read).await {
                Err(DaemonError::Conflict { .. }) => {}
                written => return written.map(drop),
            }
        }
        Err(DaemonError::Internal(format!(
            "Session '{}' kept changing during a write",
            self.sid
        )))
    }

    async fn edit_turn(
        &self,
        turn_id: &TurnId,
        mut change: impl FnMut(&mut SessionTurn, i64),
    ) -> Result<(), DaemonError> {
        self.edit(|s| {
            if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
                change(t, now_utc_ms());
            }
        })
        .await
    }
}

const EDIT_TRIES: usize = 16;

/// Whether a command only records work already done, which a pausing session still does.
const fn settles(command: &EngineCommand) -> bool {
    match command {
        EngineCommand::CheckOutput { .. }
        | EngineCommand::CompleteTurn { .. }
        | EngineCommand::MoveCard { .. }
        | EngineCommand::Hold { .. } => true,
        EngineCommand::StartRound { .. }
        | EngineCommand::StartTurn { .. }
        | EngineCommand::RepairOutput { .. }
        | EngineCommand::OpenGate { .. }
        | EngineCommand::FinishSession
        | EngineCommand::EndSession { .. } => false,
    }
}

/// Between rounds nothing runs: a turn still marked running (a review that sent its cards
/// back) waits again.
fn settle_running(session: &mut Session) {
    let now = now_utc_ms();
    let running = session
        .turns
        .iter_mut()
        .filter(|t| t.status == TurnStatus::Running);
    running.for_each(|t| apply_turn_status_transition(t, TurnStatus::Pending, now));
}

/// Clears a node's own off flags: the launch snapshot's set decides which nodes are off.
fn clear_off_flags(node: &mut flow_contracts::FlowNode) {
    if let Some(meta) = node.ui_meta.as_mut() {
        meta.enabled = None;
        if let Some(patch) = meta.override_patch.as_mut() {
            patch.enabled = None;
        }
    }
    if let NodeKind::Agent {
        overrides: Some(ov),
        ..
    } = &mut node.kind
    {
        ov.enabled = None;
    }
}

async fn run_is_live(runs: &RunManager, run_id: &RunId) -> bool {
    let sub = runs.subscribe_run(run_id).await;
    matches!(sub, Ok(Some(s)) if s.done_rx.is_some())
}

fn engine_card(card: &SessionCard) -> EngineCard {
    let (id, code, depends_on_codes) = (
        card.id.clone(),
        card.code.clone(),
        card.depends_on_codes.clone(),
    );
    EngineCard {
        id,
        code,
        depends_on_codes,
        column: card.column,
        selected: true,
    }
}

fn add_tokens(total: &mut TokenUsage, used: TokenUsage) {
    total.input_tokens = total.input_tokens.saturating_add(used.input_tokens);
    total.output_tokens = total.output_tokens.saturating_add(used.output_tokens);
}

fn asset_kind(mime: &str) -> AssetKind {
    match mime.split('/').next() {
        Some("text") => AssetKind::Text,
        Some("image") => AssetKind::Image,
        Some("video") => AssetKind::Video,
        _ => AssetKind::Binary,
    }
}

fn keep_outputs(entry: &mut EntryInputs, details: &RunDetailsResponse) {
    for node in &details.nodes {
        for (port, value) in &node.outputs {
            entry.insert((node.node_id.clone(), port.clone()), value.clone());
        }
    }
}

async fn wait_for_run(runs: &RunManager, run_id: &RunId) -> RunResult {
    if let Ok(Some(sub)) = runs.subscribe_run(run_id).await
        && let Some(mut done) = sub.done_rx
    {
        let _ = done.wait_for(|finished| *finished).await;
    }
    match runs.get_run_details(run_id).await {
        Ok(Some(details)) => Ok(details),
        Ok(None) => Err(format!("Run '{run_id}' is gone")),
        Err(err) => Err(err.to_string()),
    }
}

/// The plainest contract of a step's declared output kind (`OutputKind::Text` is `text`).
fn contract_for(kind: OutputKind) -> OutputContract {
    let tag = format!("{kind:?}").to_lowercase();
    let plain = serde_json::json!({"kind": tag, "expected_files": [], "accepted_mimes": []});
    serde_json::from_value(plain).unwrap_or(OutputContract::Any)
}
