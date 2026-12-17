#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The session driver: the imperative shell around the pure session engine
//! (`flow_engine::session_engine`). One Tokio task per active session rebuilds the engine
//! state from the workspace store, carries out what [`decide`] asks, runs each step slice
//! through [`RunManager`] (the `FlowCoordinator` + invocation runner path), and records every
//! step as session events (committed before broadcast) and `session_checkpoints` rows.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    num::NonZeroU32,
    sync::{Arc, Mutex, PoisonError},
};

use flow_contracts::{
    Actor, CardExecutionState, EventFilter, EventPayload, EventStore, FindingSeverity,
    FlowEngineBackend, FlowGraph, FlowNode, FlowTurnDef, FlowValue, NewEvent, NodeId, NodeKind,
    OutputCheckContext, OutputCheckResult, OutputContract, OutputEvidence, OutputFinding,
    OutputKind, OutputValidationRecord, RunDetailsResponse, RunId, RunStatus, Session, SessionCard,
    SessionCheckpoint, SessionEvent, SessionId, SessionNodeOverride, SessionStatus, SessionTurn,
    StepId, TurnAgentExecution, TurnId, TurnOutputRecord, TurnStatus, generate_prefixed_ulid,
    now_utc_ms,
};
use flow_engine::{
    TurnRoundFlowEngine, output_check_for,
    session_engine::{
        decide::{EngineCommand, HoldReason, decide},
        slice_compiler::{EntryInputs, compile_turn_slice},
        state::{EngineCard, EngineEvent, PlannedTurn, SessionState, UnitKey, UnitPhase, apply},
    },
};
use tokio::{sync::oneshot, task::JoinSet};

use crate::{
    error::DaemonError,
    run_manager::{RunLaunch, RunManager},
    sessions_db::{apply_turn_status_transition, compute_session_status, make_turn_activity_item},
    workspace_stores::WorkspaceStore,
};

type RunResult = Result<RunDetailsResponse, String>;

/// The sessions whose driver task is alive. The flag asks a live driver to go over its
/// session once more before it stops, so a wake-up is never lost.
#[derive(Clone, Default)]
pub struct SessionDrivers {
    active: Arc<Mutex<HashMap<SessionId, bool>>>,
}

impl SessionDrivers {
    /// Starts the driver of `session_id` unless one is alive (idempotent). Returns once a new
    /// driver has done everything it can do without waiting for a run.
    pub async fn ensure(
        &self,
        store: Arc<WorkspaceStore>,
        runs: Arc<RunManager>,
        session_id: SessionId,
    ) {
        {
            let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(again) = active.get_mut(&session_id) {
                *again = true;
                return;
            }
            active.insert(session_id.clone(), false);
        }
        let (ready_tx, ready_rx) = oneshot::channel();
        let drivers = self.clone();
        tokio::spawn(async move {
            let mut ready = Some(ready_tx);
            loop {
                if let Err(err) = drive(&store, &runs, &session_id, &mut ready).await {
                    tracing::warn!(session = %session_id, error = %err, "session driver stopped");
                }
                if let Some(tx) = ready.take() {
                    let _ = tx.send(());
                }
                if !drivers.go_again(&session_id) {
                    break;
                }
            }
        });
        let _ = ready_rx.await;
    }

    fn go_again(&self, session_id: &SessionId) -> bool {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        match active.get_mut(session_id) {
            Some(again) if *again => {
                *again = false;
                true
            }
            Some(_) | None => {
                active.remove(session_id);
                false
            }
        }
    }
}

struct Driver<'a> {
    store: &'a Arc<WorkspaceStore>,
    runs: &'a Arc<RunManager>,
    sid: &'a SessionId,
    graph: FlowGraph,
    overrides: Vec<SessionNodeOverride>,
    state: SessionState,
    entry: EntryInputs,
    running: JoinSet<(UnitKey, RunResult)>,
    results: BTreeMap<UnitKey, RunResult>,
    records: BTreeMap<UnitKey, Vec<OutputValidationRecord>>,
    run_ids: BTreeMap<UnitKey, RunId>,
    repairing: BTreeSet<UnitKey>,
    finished: bool,
}

/// One pass over a session: runs until nothing can start and no run is left to wait for.
async fn drive(
    store: &Arc<WorkspaceStore>,
    runs: &Arc<RunManager>,
    sid: &SessionId,
    ready: &mut Option<oneshot::Sender<()>>,
) -> Result<(), DaemonError> {
    let Some(mut d) = Driver::rebuild(store, runs, sid).await? else {
        return Ok(());
    };
    loop {
        d.sync_cards().await?;
        let mut progressed = false;
        for command in decide(&d.state) {
            progressed |= d.exec(command).await?;
        }
        if progressed {
            continue;
        }
        if let Some(tx) = ready.take() {
            let _ = tx.send(());
        }
        let Some(joined) = d.running.join_next().await else {
            return Ok(());
        };
        let (key, result) = joined.map_err(|err| DaemonError::Internal(err.to_string()))?;
        d.finish_run(key, result).await?;
    }
}

impl<'a> Driver<'a> {
    /// The engine state as the store has it: turn statuses, cards, the round count of the event
    /// log and the latest checkpoint of each unit. A checkpoint left `running` by a stopped
    /// daemon counts as failed; a `pending` one is a retry asked for.
    async fn rebuild(
        store: &'a Arc<WorkspaceStore>,
        runs: &'a Arc<RunManager>,
        sid: &'a SessionId,
    ) -> Result<Option<Self>, DaemonError> {
        let db = store.db();
        let Some(session) = db.get_session(sid, None).await? else {
            return Ok(None);
        };
        let Some(snapshot) = session.launch_snapshot.clone() else {
            return Ok(None);
        };
        let mut graph = TurnRoundFlowEngine.compile_config_to_graph(&snapshot.flow)?;
        let named = snapshot.named_inputs.unwrap_or_default();
        for node in &mut graph.nodes {
            if let (NodeKind::Input { value }, Some(text)) =
                (&mut node.kind, named.get(node.id.as_str()))
                && matches!(value, FlowValue::Text(_))
            {
                *value = FlowValue::Text(text.clone());
            }
        }
        let mut steps = snapshot.flow.turns.clone();
        steps.sort_by_key(|s| s.order_index);
        let mut turns = session.turns.clone();
        turns.sort_by_key(|t| t.order_index);
        let planned = turns
            .iter()
            .zip(steps)
            .filter(|(t, _)| t.status != TurnStatus::Skipped)
            .map(|(t, step)| PlannedTurn {
                turn_id: t.id.clone(),
                step,
            })
            .collect();
        let max_rounds = snapshot
            .max_rounds
            .or_else(|| snapshot.flow.settings.as_ref().and_then(|s| s.max_rounds))
            .unwrap_or(NonZeroU32::MIN);
        let mut state = SessionState::new(planned, max_rounds);
        let filter = EventFilter {
            session_id: Some(sid.clone()),
            run_id: None,
        };
        let mut finished = false;
        for event in db.event_store().replay(&filter, 0, u32::MAX).await? {
            match event.payload {
                EventPayload::Session(SessionEvent::RoundStarted { round }) => {
                    state.round = state.round.max(round);
                }
                EventPayload::Session(SessionEvent::SessionFinished { .. }) => finished = true,
                EventPayload::Session(_) | EventPayload::Run(_) => {}
            }
        }
        for turn in session
            .turns
            .iter()
            .filter(|t| t.status == TurnStatus::Done)
        {
            if let Some(planned) = state.turn(&turn.id) {
                let output = planned.step.output_name.clone();
                state.completed.insert(turn.id.clone(), state.round);
                state.outputs.extend(output);
            }
        }
        state.cards = session.cards.iter().map(engine_card).collect();
        let mut d = Self {
            store,
            runs,
            sid,
            graph,
            overrides: snapshot.node_overrides.unwrap_or_default(),
            state,
            entry: EntryInputs::new(),
            running: JoinSet::new(),
            results: BTreeMap::new(),
            records: BTreeMap::new(),
            run_ids: BTreeMap::new(),
            repairing: BTreeSet::new(),
            finished,
        };
        for cp in db.list_checkpoints(sid).await? {
            let (attempt, phase) = match cp.state {
                CardExecutionState::Succeeded | CardExecutionState::Skipped => {
                    (cp.attempt, UnitPhase::Succeeded)
                }
                CardExecutionState::Failed | CardExecutionState::Running => {
                    (cp.attempt, UnitPhase::Failed)
                }
                CardExecutionState::Pending => (
                    NonZeroU32::new(cp.attempt.get().saturating_sub(1)).unwrap_or(NonZeroU32::MIN),
                    UnitPhase::Retry,
                ),
            };
            if phase == UnitPhase::Succeeded
                && let Some(run_id) = &cp.run_id
                && let Ok(Some(details)) = runs.get_run_details(run_id).await
            {
                d.keep_outputs(&details);
            }
            let unit = flow_engine::session_engine::state::Unit {
                attempt,
                round: d.state.round,
                checks: 1,
                phase,
            };
            d.state.units.insert((cp.turn_id, cp.card_id), unit);
        }
        Ok(Some(d))
    }

    /// Carries out one command; `true` when the engine state moved on.
    async fn exec(&mut self, command: EngineCommand) -> Result<bool, DaemonError> {
        match command {
            EngineCommand::StartRound { round } => {
                self.apply(EngineEvent::RoundStarted { round })?;
                self.event(SessionEvent::RoundStarted { round }, None)
                    .await?;
                self.edit(|s| s.current_round = round).await?;
            }
            EngineCommand::StartTurn {
                key,
                step_id,
                round,
            } => {
                self.apply(EngineEvent::TurnStarted { key: key.clone() })?;
                let turn_id = key.turn_id.clone();
                let event = SessionEvent::TurnStarted {
                    turn_id: turn_id.clone(),
                    step_id,
                    round,
                };
                self.event(event, None).await?;
                self.edit_turn(&turn_id, |t, now| {
                    apply_turn_status_transition(t, TurnStatus::Running, now);
                })
                .await?;
                self.start_run(&key).await?;
            }
            EngineCommand::CheckOutput { key, check_attempt } => {
                self.check(key, check_attempt).await?;
            }
            EngineCommand::RepairOutput { key, message } => {
                if !self.repairing.insert(key.clone()) {
                    return Ok(false);
                }
                let text = format!("Asked for a repair: {message}");
                self.edit_turn(&key.turn_id, |t, now| {
                    t.activity.push(make_turn_activity_item(text, now));
                })
                .await?;
                self.start_run(&key).await?;
            }
            EngineCommand::CompleteTurn { turn_id } => {
                self.apply(EngineEvent::TurnCompleted {
                    turn_id: turn_id.clone(),
                })?;
                let status = TurnStatus::Done;
                let event = SessionEvent::TurnFinished {
                    turn_id: turn_id.clone(),
                    status,
                };
                self.event(event, None).await?;
                self.edit_turn(&turn_id, |t, now| {
                    apply_turn_status_transition(t, status, now);
                })
                .await?;
            }
            EngineCommand::MoveCard { card_id, to } => {
                let from = self.state.cards.iter().find(|c| c.id == card_id);
                let Some(from) = from.map(|c| c.column) else {
                    return Ok(false);
                };
                self.apply(EngineEvent::CardMoved {
                    card_id: card_id.clone(),
                    to,
                })?;
                let by = Actor::System;
                let event = SessionEvent::CardMoved {
                    card_id: card_id.clone(),
                    from,
                    to,
                    by,
                };
                self.event(event, None).await?;
                self.edit(|s| {
                    for card in s.cards.iter_mut().filter(|c| c.id == card_id) {
                        card.column = to;
                    }
                })
                .await?;
            }
            EngineCommand::Hold { turn_id, reason } => {
                let (status, text) = match reason {
                    HoldReason::Failed => (TurnStatus::Failed, "The turn failed; retry it".into()),
                    HoldReason::MissingOutputs(names) => (
                        TurnStatus::WaitingForYou,
                        format!("Waiting for outputs: {}", names.join(", ")),
                    ),
                    HoldReason::BlockedCards(codes) => (
                        TurnStatus::WaitingForYou,
                        format!("Cards waiting on their dependencies: {}", codes.join(", ")),
                    ),
                    HoldReason::RoundLimit => (
                        TurnStatus::WaitingForYou,
                        "Cards are left but every round is used".to_owned(),
                    ),
                };
                if let Some(turn_id) = turn_id {
                    self.hold(&turn_id, status, text).await?;
                }
                return Ok(false);
            }
            EngineCommand::FinishSession => {
                if !self.finished {
                    self.finished = true;
                    let status = SessionStatus::Completed;
                    self.event(SessionEvent::SessionFinished { status }, None)
                        .await?;
                }
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Compiles the unit's step slice and starts it as a run; a slice that does not compile or
    /// start ends the attempt at once with the reason.
    async fn start_run(&mut self, key: &UnitKey) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        let launched = match compile_turn_slice(&self.graph, &step, &self.overrides, &self.entry) {
            Ok(mut slice) => {
                // The slice is checked as a flow of its own: only its step, with the steps
                // before it already done.
                if let Some(meta) = slice.graph.ui_meta.as_mut() {
                    meta.turns.retain(|t| t.id == step.id);
                    for turn in &mut meta.turns {
                        turn.requires = None;
                    }
                }
                let root = self.store.paths().workspace_root.clone();
                let launch = RunLaunch::Graph {
                    flow: slice.graph,
                    workspace_root: Some(root),
                };
                let started = self.runs.start_run(launch).await;
                started.map_err(|err| DaemonError::from(err).to_string())
            }
            Err(err) => Err(format!("The step could not be prepared: {err:?}")),
        };
        let key = key.clone();
        let Ok(started) = launched else {
            let reason = launched.err().unwrap_or_default();
            self.running.spawn(async move { (key, Err(reason)) });
            return Ok(());
        };
        let run_id = started.run_id;
        self.run_ids.insert(key.clone(), run_id.clone());
        let event = SessionEvent::StepRunStarted {
            turn_id: key.turn_id.clone(),
            run_id: run_id.clone(),
        };
        self.event(event, Some(run_id.clone())).await?;
        self.checkpoint(&key, CardExecutionState::Running, None)
            .await?;
        let runs = Arc::clone(self.runs);
        self.running
            .spawn(async move { (key, wait_for_run(&runs, &run_id).await) });
        Ok(())
    }

    async fn finish_run(&mut self, key: UnitKey, result: RunResult) -> Result<(), DaemonError> {
        self.repairing.remove(&key);
        self.apply(EngineEvent::RunFinished { key: key.clone() })?;
        if let Ok(details) = &result {
            let run_id = details.summary.run_id.clone();
            let event = SessionEvent::StepRunFinished {
                turn_id: key.turn_id.clone(),
                run_id: run_id.clone(),
                status: details.summary.status,
            };
            self.event(event, Some(run_id)).await?;
            self.keep_outputs(details);
        }
        self.results.insert(key, result);
        Ok(())
    }

    /// Checks the step's output against its declared kind, records the result and, when it
    /// passed, adds the output and the agents' work to the turn.
    async fn check(&mut self, key: UnitKey, attempt: NonZeroU32) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        let kind = step.output_kind.unwrap_or(OutputKind::Any);
        let result = self.results.remove(&key);
        let step_nodes = self.step_nodes(&step.id);
        let fallback = step_nodes
            .first()
            .map_or_else(|| NodeId::from(step.id.as_str()), |n| n.id.clone());
        let (node_id, value, record) = match &result {
            Some(Ok(details)) if details.summary.status == RunStatus::Succeeded => {
                let (node_id, value) =
                    step_output(&step_nodes, details).unwrap_or((fallback, None));
                let found = output_check_for(kind).check(&OutputCheckContext {
                    contract: contract_for(kind),
                    value: value.clone(),
                    evidence: OutputEvidence::default(),
                });
                let record = OutputValidationRecord {
                    expected_kind: kind,
                    delivered_kind: value.as_ref().map(|_| kind),
                    passed: found.passed(),
                    errors: found.findings,
                    attempt,
                };
                (node_id, value, record)
            }
            Some(Ok(_)) | Some(Err(_)) | None => {
                let reason = match &result {
                    Some(Err(reason)) => reason.clone(),
                    Some(Ok(_)) | None => "The step's run did not succeed".to_owned(),
                };
                // A run that did not succeed gets no repair attempt.
                let attempt = attempt.max(NonZeroU32::MIN.saturating_add(1));
                (fallback, None, failed_record(kind, reason, attempt))
            }
        };
        self.apply(EngineEvent::OutputChecked {
            key: key.clone(),
            record: record.clone(),
        })?;
        let turn_id = key.turn_id.clone();
        if let (Some(value), Some(name)) = (&value, &step.output_name) {
            let event = SessionEvent::OutputSubmitted {
                turn_id: turn_id.clone(),
                node_id: node_id.clone(),
                output_name: name.clone(),
                kind,
                value: value.clone(),
            };
            self.event(event, None).await?;
        }
        let checked = OutputCheckResult {
            findings: record.errors.clone(),
        };
        let event = SessionEvent::OutputChecked {
            turn_id: turn_id.clone(),
            node_id,
            result: checked,
        };
        self.event(event, None).await?;
        let errors: Vec<_> = record.errors.iter().map(|f| f.message.clone()).collect();
        self.records.entry(key.clone()).or_default().push(record);
        let phase = self.state.current_unit(&turn_id, key.card_id.as_ref());
        let (state, error) = match phase.map(|u| &u.phase) {
            Some(UnitPhase::Succeeded) => (CardExecutionState::Succeeded, None),
            Some(UnitPhase::Failed) => (CardExecutionState::Failed, Some(errors.join("; "))),
            Some(_) | None => (CardExecutionState::Running, None),
        };
        self.checkpoint(&key, state, error).await?;
        let (Some(Ok(details)), CardExecutionState::Succeeded) = (&result, state) else {
            return Ok(());
        };
        let card_code = key.card_id.as_ref().and_then(|id| {
            let card = self.state.cards.iter().find(|c| &c.id == id);
            card.map(|c| c.code.clone())
        });
        let label = step.output_name.clone().unwrap_or(step.title.clone());
        let executions: Vec<TurnAgentExecution> = step_nodes
            .iter()
            .filter_map(|n| agent_execution(n, details))
            .collect();
        self.edit_turn(&turn_id, |t, now| {
            if let Some(value) = &value {
                t.outputs.push(TurnOutputRecord {
                    id: generate_prefixed_ulid("out"),
                    label,
                    kind,
                    summary: summarize(value),
                    card_code,
                    branch_or_path: None,
                    status_badge: None,
                    asset_hash: None,
                    created_at_utc_ms: now,
                });
            }
            for exec in executions {
                match t.agents.iter_mut().find(|a| a.agent_id == exec.agent_id) {
                    Some(agent) => {
                        agent.status = exec.status;
                        agent.tokens = exec.tokens;
                    }
                    None => t.agents.push(exec),
                }
            }
        })
        .await
    }

    async fn hold(
        &mut self,
        turn_id: &TurnId,
        status: TurnStatus,
        text: String,
    ) -> Result<(), DaemonError> {
        let Some(session) = self.store.db().get_session(self.sid, None).await? else {
            return Ok(());
        };
        let current = session.turns.iter().find(|t| &t.id == turn_id);
        if current.is_none_or(|t| t.status == status) {
            return Ok(());
        }
        if status == TurnStatus::Failed {
            let event = SessionEvent::TurnFinished {
                turn_id: turn_id.clone(),
                status,
            };
            self.event(event, None).await?;
        }
        self.edit_turn(turn_id, |t, now| {
            apply_turn_status_transition(t, status, now);
            t.activity.push(make_turn_activity_item(text, now));
        })
        .await
    }

    /// Cards put on the board since the driver last looked join the engine state.
    async fn sync_cards(&mut self) -> Result<(), DaemonError> {
        let Some(session) = self.store.db().get_session(self.sid, None).await? else {
            return Ok(());
        };
        for card in &session.cards {
            if !self.state.cards.iter().any(|c| c.id == card.id) {
                let card = engine_card(card);
                self.apply(EngineEvent::CardAdded { card })?;
            }
        }
        Ok(())
    }

    fn apply(&mut self, event: EngineEvent) -> Result<(), DaemonError> {
        self.state = apply(self.state.clone(), &event)
            .map_err(|err| DaemonError::Internal(format!("session engine refused {err:?}")))?;
        Ok(())
    }

    fn step(&self, turn_id: &TurnId) -> Result<FlowTurnDef, DaemonError> {
        let turn = self.state.turn(turn_id);
        let step = turn.map(|t| t.step.clone());
        step.ok_or_else(|| DaemonError::NotFound(format!("Turn '{turn_id}' has no step")))
    }

    fn step_nodes(&self, step_id: &StepId) -> Vec<FlowNode> {
        let in_step =
            |n: &&FlowNode| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(step_id);
        self.graph.nodes.iter().filter(in_step).cloned().collect()
    }

    fn keep_outputs(&mut self, details: &RunDetailsResponse) {
        for node in &details.nodes {
            for (port, value) in &node.outputs {
                self.entry
                    .insert((node.node_id.clone(), port.clone()), value.clone());
            }
        }
    }

    async fn event(&self, event: SessionEvent, run: Option<RunId>) -> Result<(), DaemonError> {
        let new = NewEvent::session(self.sid.clone(), run, event);
        self.store.db().event_store().append(new).await?;
        Ok(())
    }

    async fn checkpoint(
        &self,
        key: &UnitKey,
        state: CardExecutionState,
        error: Option<String>,
    ) -> Result<(), DaemonError> {
        let cp = SessionCheckpoint {
            session_id: self.sid.clone(),
            turn_id: key.turn_id.clone(),
            card_id: key.card_id.clone(),
            attempt: key.attempt,
            state,
            run_id: self.run_ids.get(key).cloned(),
            output_validation: self.records.get(key).cloned().unwrap_or_default(),
            error,
            updated_at_utc_ms: now_utc_ms(),
        };
        self.store.db().save_checkpoint(&cp).await
    }

    async fn edit(&self, change: impl FnOnce(&mut Session)) -> Result<(), DaemonError> {
        let db = self.store.db();
        let Some(mut session) = db.get_session(self.sid, None).await? else {
            return Ok(());
        };
        change(&mut session);
        session.status = compute_session_status(&session.turns, &session.cards);
        let active = session.turns.iter().find(|t| {
            matches!(
                t.status,
                TurnStatus::Pending | TurnStatus::Running | TurnStatus::WaitingForYou
            )
        });
        session.active_turn_id = active.map(|t| t.id.clone());
        session.updated_at_utc_ms = now_utc_ms();
        db.update_session(&session).await?;
        Ok(())
    }

    async fn edit_turn(
        &self,
        turn_id: &TurnId,
        change: impl FnOnce(&mut SessionTurn, i64),
    ) -> Result<(), DaemonError> {
        self.edit(|s| {
            if let Some(turn) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
                change(turn, now_utc_ms());
            }
        })
        .await
    }
}

fn engine_card(card: &SessionCard) -> EngineCard {
    EngineCard {
        id: card.id.clone(),
        code: card.code.clone(),
        depends_on_codes: card.depends_on_codes.clone(),
        column: card.column,
        selected: true,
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

/// The last node of the step that handed out a value, with its first output.
fn step_output(
    step_nodes: &[FlowNode],
    details: &RunDetailsResponse,
) -> Option<(NodeId, Option<FlowValue>)> {
    let ids: BTreeSet<&NodeId> = step_nodes.iter().map(|n| &n.id).collect();
    let node = details
        .nodes
        .iter()
        .rev()
        .find(|n| ids.contains(&n.node_id) && !n.outputs.is_empty())?;
    Some((node.node_id.clone(), node.outputs.values().next().cloned()))
}

fn agent_execution(node: &FlowNode, details: &RunDetailsResponse) -> Option<TurnAgentExecution> {
    let NodeKind::Agent { agent_id, .. } = &node.kind else {
        return None;
    };
    let snapshot = details.nodes.iter().find(|s| s.node_id == node.id)?;
    Some(TurnAgentExecution {
        agent_id: agent_id.clone(),
        agent_name: node.label.clone(),
        agent_role: "Agent".to_owned(),
        model_label: String::new(),
        status: TurnStatus::Done,
        duration_ms: 0,
        tokens: snapshot.token_usage,
        cached_tokens: 0,
        note: None,
        consult_targets: Vec::new(),
        incomplete_metrics: false,
    })
}

/// The plainest contract of a step's declared output kind.
fn contract_for(kind: OutputKind) -> OutputContract {
    match kind {
        OutputKind::Any => OutputContract::Any,
        OutputKind::Text => OutputContract::Text {
            expected_files: Vec::new(),
        },
        OutputKind::Code => OutputContract::Code {
            check_command: None,
        },
        OutputKind::Data => OutputContract::Data {
            json_schema: None,
            fields: None,
        },
        OutputKind::Verdict => OutputContract::Verdict,
        OutputKind::Asset => OutputContract::Asset {
            accepted_mimes: Vec::new(),
        },
        OutputKind::Cards => OutputContract::Cards {
            placeholder_note: None,
        },
    }
}

fn failed_record(kind: OutputKind, message: String, attempt: NonZeroU32) -> OutputValidationRecord {
    OutputValidationRecord {
        expected_kind: kind,
        delivered_kind: None,
        passed: false,
        errors: vec![OutputFinding {
            severity: FindingSeverity::Error,
            message,
            path: None,
        }],
        attempt,
    }
}

fn summarize(value: &FlowValue) -> String {
    let text = match value {
        FlowValue::Text(text) => text.clone(),
        FlowValue::Json(json) => json.to_string(),
        other @ (FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip) => {
            format!("{other:?}")
        }
    };
    text.chars().take(280).collect()
}
