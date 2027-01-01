//! Rebuilding a live [`Driver`] from stored session state, event log, gates, and checkpoints.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::Arc,
};

use flow_contracts::{
    AgentId, AttemptEnd, BoardColumn, BreakRule, CardExecutionState as Cp, CardId, CardKind,
    CardMoveReason, EventFilter, EventPayload, EventStore, FlowGraph, FlowSettings, FlowTurnDef,
    GateDecision, GateDecisionRecord, GateId, GateKind, NewEvent, OpenGate, OutputContract,
    OutputValidationRecord, RunId, Session, SessionCheckpoint, SessionEvent, SessionId,
    SessionLaunchSnapshot, SessionStatus, SessionTurn, StepId, TurnId, TurnStatus, now_utc_ms,
};
use flow_engine::session_engine::{
    card_loop::{card_loop, loop_outcome},
    decide::CardsAtOnce,
    delivery::{fix_cards_to_select, restore_reopen, select_fix_card},
    restore::{checkpoint_unit, logged_rounds},
    rounds::round_plan,
    run_graph::{session_run_graph, turn_steps},
    slice_compiler::EntryInputs,
    state::{EngineEvent, PlannedTurn, SessionState, UnitKey, UnitPhase},
};
use futures_util::future::BoxFuture;
use tokio::task::JoinSet;

use crate::{
    card_git::CardCommitsCache,
    db::WorkspaceDb,
    error::DaemonError,
    run_manager::RunManager,
    sessions_db::gate_closed_by,
    workspace_stores::{ORPHANED_RUN_REASON, WorkspaceStore},
};

use super::{
    CardRun, DriveContext, Driver, RUN_GONE, Told, UnitBranch, UnitSlot,
    cards::{engine_card, regression_cards_to_select, stored_round},
    pass::kept_attempts,
    run_lifecycle::{keep_outputs, step_needs_agent_contracts, wait_for_run},
    spec_check::{SessionQuestionRuns, session_question_runs},
};

type ReawaitEntry = (
    UnitKey,
    RunId,
    Vec<OutputValidationRecord>,
    (Option<String>, Option<BTreeMap<String, String>>),
);

struct ReplayedLog {
    settings: Option<FlowSettings>,
    seen: u64,
    reopened_at: Option<i64>,
    log: Vec<SessionEvent>,
    turn_progress: BTreeMap<TurnId, (u32, u32)>,
    opened_in: BTreeMap<GateId, u32>,
    spent_gates: BTreeMap<GateId, String>,
    fix_notes: BTreeMap<CardId, String>,
    /// The re-tests the log still owes (W7-RETEST), folded with each event's card.
    retest_owed: BTreeMap<(CardId, String), flow_engine::session_engine::retest::RetestEntry>,
}

struct ReplayedCheckpoints {
    entry: EntryInputs,
    reawait: Vec<ReawaitEntry>,
    latest: BTreeMap<UnitSlot, SessionCheckpoint>,
    previous: BTreeMap<UnitSlot, SessionCheckpoint>,
}

fn try_apply_state(state: &mut SessionState, event: &EngineEvent) -> Result<(), String> {
    let next = flow_engine::session_engine::state::apply(state.clone(), event)
        .map_err(|err| format!("{err:?}"))?;
    *state = next;
    Ok(())
}

/// The step `turn` runs: the flow's, with "Wait for me" on the turn asking the person before it
/// starts in every round, unless the step declares a gate of its own (the launch ticks it for
/// those). A step that waits in the flow waits whatever the tick says.
fn planned_step(turn: &SessionTurn, step: &FlowTurnDef) -> FlowTurnDef {
    let mut step = step.clone();
    if turn.human_gate && step.gate.is_none() {
        step.wait_for_me = Some(true);
    }
    step
}

fn build_initial_state(
    sid: &SessionId,
    session: &Session,
    snap: &SessionLaunchSnapshot,
    graph: &FlowGraph,
) -> (SessionState, Vec<BreakRule>) {
    // Each turn runs the step it was launched for (`turn_steps`), as the run graph holds
    // it: an entry for a node that is off narrows what stands in for it, its checker's too.
    let steps = graph
        .ui_meta
        .as_ref()
        .map_or(&snap.flow.turns, |m| &m.turns);
    let mut planned = Vec::new();
    for (turn, step) in turn_steps(&session.turns, steps) {
        match step {
            None => {
                tracing::warn!(session = %sid, turn = %turn.id, "the turn runs no flow step; skipped");
            }
            Some(_) if turn.status == TurnStatus::Skipped => {}
            Some(step) => planned.push(PlannedTurn {
                turn_id: turn.id.clone(),
                step: planned_step(turn, step),
            }),
        }
    }
    // The start's repeat replaces the flow's whole; a flow that repeats counts its rounds
    // from it only.
    let (repeat, max_rounds) = flow_engine::session_engine::rounds::planned_rounds(
        &snap.flow,
        snap.max_rounds,
        snap.repeat.as_ref(),
    );
    let rules = repeat.and_then(|r| r.rules.clone()).unwrap_or_default();
    let mut state = SessionState::new(planned, max_rounds);
    state.repeat = repeat.map(round_plan);
    state.set_integration_from_graph(graph);
    // The snapshot was taken out of `session` by the caller: read the launch default from it.
    state.cards_at_once = CardsAtOnce {
        chosen: session.max_parallel_cards,
        launch_default: snap.default_max_parallel_cards,
    };
    // The output of a step that no turn runs (skipped, or its turn removed) counts as
    // delivered (absent but satisfied): it never blocks a later step that requires it.
    let delivered: Vec<_> = steps
        .iter()
        .filter(|s| !state.turns.iter().any(|t| t.step.id == s.id))
        .filter_map(|s| s.output_name.clone())
        .collect();
    state.outputs.extend(delivered);
    (state, rules)
}

async fn replay_session_log(
    db: &WorkspaceDb,
    sid: &SessionId,
    session: &Session,
) -> Result<ReplayedLog, DaemonError> {
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    // The one full read of the log in a pass: the settings in force come from it too.
    let (mut settings, mut seen, mut log) = (None, 0, Vec::new());
    // The card each event was logged for (a per-card run's start names its card).
    let mut scopes = Vec::new();
    let mut reopened_at = None;
    for stored in db.event_store().replay(&filter, 0, u32::MAX).await? {
        seen = stored.seq;
        if let EventPayload::Session(event) = stored.payload {
            if let SessionEvent::SessionStarted { settings: s, .. }
            | SessionEvent::SettingsChanged { settings: s, .. } = &event
            {
                settings = Some(s.clone());
            } else if let SessionEvent::SessionReopened { .. } = &event {
                reopened_at = Some(stored.ts_utc_ms);
            } else if let SessionEvent::SessionFinished { .. } = &event {
                reopened_at = None;
            }
            log.push(event);
            scopes.push(stored.card_id);
        }
    }

    let (mut logged_skips, mut turn_progress) = (BTreeSet::new(), BTreeMap::new());
    let mut opened_in = BTreeMap::new();
    let mut card_gates_seen: BTreeMap<(u32, &CardId), Vec<GateId>> = BTreeMap::new();
    let mut spent_gates: BTreeMap<GateId, String> = BTreeMap::new();
    let mut fix_notes: BTreeMap<CardId, String> = BTreeMap::new();
    let mut round = 0;

    for (event, scope) in log.iter().zip(&scopes) {
        if let SessionEvent::TurnSkipped { turn_id, .. } = event {
            logged_skips.insert(turn_id);
        } else if let SessionEvent::RoundStarted { round: r } = event {
            round = *r;
            turn_progress.clear();
            fix_notes.clear();
        } else if let SessionEvent::TurnProgress {
            turn_id,
            done,
            total,
        } = event
        {
            turn_progress.insert(turn_id.clone(), (*done, *total));
        } else if let SessionEvent::GateOpened {
            gate_id,
            kind,
            card_id,
            ..
        } = event
        {
            opened_in.insert(gate_id.clone(), round);
            if *kind == GateKind::ApproveCard
                && let Some(card_id) = card_id
            {
                card_gates_seen
                    .entry((round, card_id))
                    .or_default()
                    .push(gate_id.clone());
            }
        } else if let SessionEvent::CardMoved {
            card_id,
            reason: Some(CardMoveReason::SentBackToFix),
            comment,
            ..
        } = event
        {
            let note = comment.as_deref().unwrap_or_default();
            if let Some(gates) = card_gates_seen.remove(&(round, card_id)) {
                for gate_id in gates {
                    spent_gates.insert(gate_id, note.to_owned());
                }
            }
            if !note.is_empty() {
                fix_notes.insert(card_id.clone(), note.to_owned());
            }
        } else if let SessionEvent::CardMoved { card_id, .. } = event {
            fix_notes.remove(card_id);
        } else if let SessionEvent::CardRunsAgain { card_id, note, .. } = event {
            // The card runs again, its next run told why.
            if !note.is_empty() {
                fix_notes.insert(card_id.clone(), note.clone());
            }
        } else if let SessionEvent::StepRunStarted { .. } = event
            && let Some(card_id) = scope
        {
            // The run it was for started: the note was handed on.
            fix_notes.remove(card_id);
        }
    }

    for turn in session
        .turns
        .iter()
        .filter(|t| t.status == TurnStatus::Skipped && !logged_skips.contains(&t.id))
    {
        let reason = turn
            .activity
            .last()
            .map_or_else(|| "Skipped".into(), |a| a.text.clone());
        seen = db
            .event_store()
            .append(NewEvent::session(
                sid.clone(),
                None,
                mk_skip_ev(turn, reason),
            ))
            .await?
            .seq;
    }

    let scoped = log.iter().zip(scopes.iter().map(Option::as_ref));
    let retest_owed = flow_engine::session_engine::retest::retest_owed(scoped);
    Ok(ReplayedLog {
        settings,
        seen,
        reopened_at,
        log,
        turn_progress,
        opened_in,
        spent_gates,
        fix_notes,
        retest_owed,
    })
}

async fn restore_gates_and_cards(
    db: &WorkspaceDb,
    sid: &SessionId,
    session: &Session,
    state: &mut SessionState,
    replayed: &mut ReplayedLog,
    logged_round: u32,
) -> Result<(Vec<SessionCheckpoint>, Vec<GateDecisionRecord>), DaemonError> {
    state.cards = session.cards.iter().map(engine_card).collect();
    let mut linked = BTreeMap::new();
    for card in &session.cards {
        if card.kind == Some(CardKind::Integration) && card.round > 0 {
            linked.insert(card.round, card.id.clone());
        }
    }
    for event in &replayed.log {
        if let SessionEvent::IntegrationCardAdded { card_id, round, .. } = event {
            linked.insert(*round, card_id.clone());
        }
    }
    for (round, card_id) in linked {
        let _ = try_apply_state(
            state,
            &EngineEvent::IntegrationCardLinked { round, card_id },
        );
    }

    // Read checkpoints before gate decisions: `decide_gate` commits a send-back's pending
    // next attempts and its decision together, so no retry is seen without its decision.
    let checkpoints = db.list_checkpoints(sid).await?;
    let decisions = db.list_gate_decisions(sid).await?;
    // A gate closed because its turn, card or session went away is not one the engine waits on.
    let gates = db.list_gates(Some(sid)).await?.into_iter();
    for (mut gate, _) in gates.filter(|(g, open)| {
        g.closed_note.is_none() && (!*open || gate_closed_by(session, g).is_none())
    }) {
        // A gate with no logged opening never passes this round's step: round 0.
        state.round = replayed.opened_in.get(&gate.gate_id).copied().unwrap_or(0);
        gate.version = NonZeroU32::MIN;
        let gate_id = gate.gate_id.clone();
        let decided = decisions.iter().filter(|d| d.gate_id == gate_id);
        let events = decided.map(|d| EngineEvent::GateDecided {
            gate_id: gate_id.clone(),
            version: d.version,
            decision: d.decision.clone(),
        });
        for event in std::iter::once(EngineEvent::GateOpened { gate }).chain(events) {
            if let Err(err) = try_apply_state(state, &event) {
                tracing::warn!(session = %sid, err, "a stored gate was left out");
            }
        }
    }

    // An approval spent by a merge refusal (`SentBackToFix`) no longer approves the card
    // and carries its rework reason to the rework through `feedback`; the stored `Approve`
    // row in `session_gate_decisions` stays untouched.
    for g in &mut state.gates {
        if g.decision == Some(GateDecision::Approve)
            && let Some(note) = replayed.spent_gates.get(&g.gate.gate_id)
        {
            if let Some(card_id) = &g.gate.card_id {
                replayed.fix_notes.remove(card_id);
            }
            g.decision = Some(GateDecision::SendBack { note: note.clone() });
        }
    }

    // A conflict-fix card goes on selected, whatever a selection before it chose.
    for card_id in fix_cards_to_select(&replayed.log) {
        match select_fix_card(state.clone(), &card_id) {
            Ok(next) => *state = next,
            Err(err) => tracing::warn!(session = %sid, ?err, "a fix card was left out"),
        }
    }

    // A regression card goes on selected, whatever a selection before it chose, keeping
    // the column currently stored on the session.
    for card_id in regression_cards_to_select(&replayed.log) {
        let stored_col = session
            .cards
            .iter()
            .find(|c| c.id == card_id)
            .map(|c| c.column);
        let became = EngineEvent::CardBecameRegression {
            card_id: card_id.clone(),
        };
        if let Err(err) = try_apply_state(state, &became) {
            tracing::warn!(session = %sid, err, "a regression card was left out");
            continue;
        }
        if let Some(to) = stored_col.filter(|c| *c != BoardColumn::Backlog) {
            let _ = try_apply_state(state, &EngineEvent::CardMoved { card_id, to });
        }
    }
    state.round = logged_round;
    Ok((checkpoints, decisions))
}

async fn replay_checkpoints(
    store: &WorkspaceStore,
    runs: &RunManager,
    sid: &SessionId,
    graph: &FlowGraph,
    checkpoints: Vec<SessionCheckpoint>,
    state: &mut SessionState,
    question_runs: &SessionQuestionRuns,
) -> Result<ReplayedCheckpoints, DaemonError> {
    let db = store.db();
    let mut entry = EntryInputs::new();
    let mut reawait = Vec::new();
    let mut latest: BTreeMap<UnitSlot, SessionCheckpoint> = BTreeMap::new();
    // The attempt before the latest one of each unit: the run a paused session's restart
    // already asked again for.
    let mut previous: BTreeMap<UnitSlot, SessionCheckpoint> = BTreeMap::new();
    let mut latest_run: BTreeMap<UnitSlot, RunId> = BTreeMap::new();
    let mut contracts_of: Option<BTreeMap<AgentId, OutputContract>> = None;
    let empty_contracts = BTreeMap::new();
    let kept = kept_attempts(&checkpoints);

    for (seq, mut cp) in (0u64..).zip(checkpoints) {
        let slot = (cp.turn_id.clone(), cp.card_id.clone());
        if let Some(run_id) = &cp.run_id {
            latest_run.insert(slot.clone(), run_id.clone());
        }
        let slot_run_asked = latest_run
            .get(&slot)
            .is_some_and(|r| question_runs.has_pending(&slot.0, slot.1.as_ref(), r));
        if let (Cp::Succeeded, Some(run_id)) = (cp.state, &cp.run_id)
            && usize::try_from(seq).is_ok_and(|at| kept.contains(&at))
            && let Ok(Some(details)) = runs.get_run_details(run_id).await
        {
            let step = state.turn(&cp.turn_id).map(|t| &t.step);
            if contracts_of.is_none() && step_needs_agent_contracts(graph, step) {
                let root = &store.paths().workspace_root;
                contracts_of = Some(
                    Box::pin(runs.agent_contracts(root))
                        .await
                        .unwrap_or_default(),
                );
            }
            let contracts = contracts_of.as_ref().unwrap_or(&empty_contracts);
            keep_outputs(&mut entry, graph, step, contracts, &details);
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
            match cp.run_id.as_ref() {
                Some(run_id) if run_is_live(runs, run_id).await => {
                    let key = UnitKey {
                        turn_id: cp.turn_id.clone(),
                        card_id: cp.card_id.clone(),
                        attempt: cp.attempt,
                    };
                    let base = (cp.base_sha.clone(), cp.folder_bases.clone());
                    reawait.push((key, run_id.clone(), cp.output_validation.clone(), base));
                }
                Some(_) | None => {
                    cp.state = Cp::Failed;
                    if !slot_run_asked {
                        cp.error = Some(RUN_GONE.to_owned());
                        cp.ended_by = Some(AttemptEnd::Shutdown);
                    }
                    cp.updated_at_utc_ms = now_utc_ms();
                    db.save_checkpoint(&cp).await?;
                }
            }
        }
        let asked = cp.state != Cp::Running && slot_run_asked;
        let unit = checkpoint_unit(&cp, seq, asked);
        state.units.insert(slot.clone(), unit);
        if let Some(before) = latest.insert(slot.clone(), cp) {
            previous.insert(slot, before);
        }
    }

    for (slot, cp) in &latest {
        let needs_pending = cp.state != Cp::Pending
            && cp.state != Cp::Running
            && latest_run
                .get(slot)
                .is_some_and(|r| question_runs.has_pending(&slot.0, slot.1.as_ref(), r));
        if needs_pending {
            db.save_checkpoint(&SessionCheckpoint {
                session_id: sid.clone(),
                turn_id: slot.0.clone(),
                card_id: slot.1.clone(),
                attempt: cp.attempt.saturating_add(1),
                state: Cp::Pending,
                run_id: None,
                output_validation: Vec::new(),
                error: None,
                failure: None,
                verdict_approved: None,
                ended_by: None,
                round: cp.round,
                base_sha: None,
                folder_bases: None,
                updated_at_utc_ms: now_utc_ms(),
            })
            .await?;
        }
    }

    Ok(ReplayedCheckpoints {
        entry,
        reawait,
        latest,
        previous,
    })
}

fn build_merge_repairs(
    state: &SessionState,
    fix_notes: BTreeMap<CardId, String>,
) -> BTreeMap<UnitSlot, String> {
    let mut merge_repairs = BTreeMap::new();
    for (card_id, note) in fix_notes {
        let first = state
            .turns
            .iter()
            .filter(|t| t.per_card())
            .filter_map(|t| {
                let slot = (t.turn_id.clone(), Some(card_id.clone()));
                let unit = state.units.get(&slot)?;
                (unit.round == state.round && unit.phase == UnitPhase::Retry)
                    .then_some((t.step.order_index, slot))
            })
            .min_by_key(|(order, _)| *order);
        if let Some((_, slot)) = first {
            merge_repairs.insert(slot, note);
        }
    }
    merge_repairs
}

impl Driver {
    /// Reads the session's flow again after a person changed a step that has not started
    /// (`PATCH /api/sessions/{id}/steps/{step_id}`): the run graph and the step each turn runs,
    /// under the control lock the route wrote the change under. Nothing else this pass knows
    /// changes: no run, step checker or verdict is dropped or started twice.
    pub(super) async fn reload_steps(&mut self) -> Result<(), DaemonError> {
        let _control = Arc::clone(&self.control).lock_owned().await;
        self.asks.take_reload();
        let Some(mut session) = self.store.db().get_session(&self.sid, None).await? else {
            return Ok(());
        };
        let Some(snap) = session.launch_snapshot.take() else {
            return Ok(());
        };
        let graph = session_run_graph(&snap)?;
        let steps = graph
            .ui_meta
            .as_ref()
            .map_or(&snap.flow.turns, |m| &m.turns);
        for (turn, step) in turn_steps(&session.turns, steps) {
            let planned = self.state.turns.iter_mut().find(|t| t.turn_id == turn.id);
            if let (Some(step), Some(planned)) = (step, planned) {
                planned.step = planned_step(turn, step);
            }
        }
        self.graph = Arc::new(graph);
        Ok(())
    }

    /// [`Self::rebuild`], built and boxed in its own frame as [`Self::start_run_boxed`]: built
    /// in [`drive`], whose frame stays on the stack under every pass (the take-back path's among
    /// them), its 26 KB future would be kept there.
    pub(super) fn rebuild_boxed<'a>(
        store: &'a Arc<WorkspaceStore>,
        ctx: DriveContext<'a>,
        sid: &'a SessionId,
        control: &'a Arc<tokio::sync::Mutex<()>>,
    ) -> BoxFuture<'a, Result<Option<Self>, DaemonError>> {
        Box::pin(Self::rebuild(store, ctx, sid, control))
    }

    /// The engine state as the store has it: turn statuses, cards, the rounds of the event log
    /// and the latest checkpoint of each unit. A checkpoint left `running` by a stopped daemon
    /// counts as failed; a `pending` one is a retry asked for.
    pub(super) async fn rebuild(
        store: &Arc<WorkspaceStore>,
        ctx: DriveContext<'_>,
        sid: &SessionId,
        control: &Arc<tokio::sync::Mutex<()>>,
    ) -> Result<Option<Self>, DaemonError> {
        let DriveContext {
            runs,
            held,
            asks,
            platform,
        } = ctx;
        let db = store.db();
        let Some(mut session) = db.get_session(sid, None).await? else {
            return Ok(None);
        };
        let Some(snap) = session.launch_snapshot.take() else {
            return Ok(None);
        };
        // Nodes off for this session never run: their downstream is handed what they would
        // have been handed. Card planning builds the same graph (`session_run_graph`).
        let graph = session_run_graph(&snap)?;
        let (mut state, rules) = build_initial_state(sid, &session, &snap, &graph);
        let overrides = snap.node_overrides.unwrap_or_default();
        let art_direction = snap.art_direction.filter(|a| !a.is_empty());

        let mut replayed = replay_session_log(db, sid, &session).await?;
        // A session reopened after it finished (`SessionReopened`) has not ended.
        let logged = logged_rounds(&replayed.log);
        state.round = logged.round;
        (state.ended_round, state.stop_after) = (logged.ended_round, logged.stop_after);
        state.failed_in_a_row = logged.failed_in_a_row;
        // A turn completes in the round its log says; one a person marked done, in this one.
        for turn in session
            .turns
            .iter()
            .filter(|t| t.status == TurnStatus::Done)
        {
            if let Some(output) = state.turn(&turn.id).map(|p| p.step.output_name.clone()) {
                let round = logged.completed.get(&turn.id).copied();
                state
                    .completed
                    .insert(turn.id.clone(), round.unwrap_or(state.round));
                state.outputs.extend(output);
            }
        }

        let (checkpoints, decisions) =
            restore_gates_and_cards(db, sid, &session, &mut state, &mut replayed, logged.round)
                .await?;
        // A reopened session waits for its selection gate in the round it was given, as the
        // live path left it.
        let mut state = restore_reopen(state, &replayed.log);
        let question_runs = session_question_runs(db, sid).await?;
        let cp_data = replay_checkpoints(
            store,
            runs,
            sid,
            &graph,
            checkpoints,
            &mut state,
            &question_runs,
        )
        .await?;
        let merge_repairs = build_merge_repairs(&state, replayed.fix_notes);

        let mut driver = Self {
            store: Arc::clone(store),
            runs: Arc::clone(runs),
            sid: sid.clone(),
            graph: Arc::new(graph),
            overrides,
            art_direction,
            state,
            entry: cp_data.entry,
            running: JoinSet::new(),
            records: BTreeMap::new(),
            run_ids: BTreeMap::new(),
            live: BTreeSet::new(),
            repairing: BTreeSet::new(),
            finished: logged.ended.is_some(),
            ended: logged.ended.filter(|s| *s != SessionStatus::Completed),
            finishing: None,
            control: Arc::clone(control),
            resume: BTreeMap::new(),
            picks_up: BTreeMap::new(),
            settings: replayed.settings,
            seen: replayed.seen,
            // A block YOLO set holds until a pass of YOLO finds the session can go on.
            blocked: session.blocked_by.clone().filter(|b| !b.is_empty()),
            node_clis: None,
            limit_held: false,
            gone: BTreeSet::new(),
            held: Arc::clone(held),
            branches: BTreeMap::new(),
            folder_branches: BTreeMap::new(),
            merge_held: false,
            replan: false,
            merge_repairs,
            card_notes: BTreeMap::new(),
            merged_pairs: BTreeMap::new(),
            retest_sendbacks: Vec::new(),
            retest_owed: std::mem::take(&mut replayed.retest_owed),
            first_bases: BTreeMap::new(),
            asks: Arc::clone(asks),
            reopened_at: replayed.reopened_at,
            phases: BTreeMap::new(),
            checking: JoinSet::new(),
            card_commits: CardCommitsCache::new(),
            card_git_dirty: true,
            returned_runs: BTreeSet::new(),
            card_runs: BTreeMap::new(),
            rounds: None,
            starts: Vec::new(),
            turn_progress: replayed.turn_progress,
            wake_at: None,
            rules,
            stop: None,
            // An end its flow made that was written before its spread was (a crash, a rebuild)
            // still reaches the sessions inside; a cancel or a finish spreads from its route.
            ends_tree: logged.ended.is_some_and(|s| s != SessionStatus::Cancelled)
                && session.finished_by_user_at_utc_ms.is_none(),
            platform: Arc::clone(platform),
            status: Some(session.status),
            told: Told::default(),
        };

        Box::pin(driver.reconcile_reawait_and_card_state(&session, &replayed.log, cp_data.reawait))
            .await?;
        driver
            .reconcile_dangling_loops_and_integration(&cp_data.latest)
            .await?;
        driver
            .reconcile_interrupted_and_failed_attempts(
                &cp_data.latest,
                &cp_data.previous,
                &decisions,
                &question_runs,
            )
            .await?;
        // A re-test runs inside one pass: a Board line that still says it runs was cut (the
        // daemon stopped meanwhile). The log still owes it, so it runs again before the card
        // lands.
        let stale = |c: &flow_contracts::SessionCard| {
            (c.retest.as_ref()).is_some_and(|r| r.state == flow_contracts::CardRetestState::Running)
        };
        if session.cards.iter().any(stale) {
            driver
                .edit(|s| {
                    for c in &mut s.cards {
                        if stale(c) {
                            c.retest = None;
                        }
                    }
                })
                .await?;
        }
        Ok(Some(driver))
    }

    async fn reconcile_reawait_and_card_state(
        &mut self,
        session: &Session,
        log: &[SessionEvent],
        reawait: Vec<ReawaitEntry>,
    ) -> Result<(), DaemonError> {
        // What waited when the pass began was told about by the pass that saw it come.
        let (gates, asked) = Told::waiting(&self.state, &self.gone);
        self.told = Told {
            gates: gates.into_iter().map(|(id, _)| id).collect(),
            asked,
        };
        // A finish the user asked for before the session was reopened (the reopening stopped
        // before it cleared the mark) holds no more.
        if self.stale_finish(session.finished_by_user_at_utc_ms) {
            self.edit(|s| s.finished_by_user_at_utc_ms = None).await?;
        }
        for (key, run_id, records, base) in reawait {
            let at = self.unit_card_id(&key).map_or((1, false), |id| {
                stored_round(log, &session.cards, &id, &run_id)
            });
            self.records.insert(key.clone(), records);
            let (branch, others) = Box::pin(self.restored_branch(session, &key, base)).await;
            if let Some(branch) = branch {
                self.branches.insert(key.clone(), branch);
            }
            self.folder_branches.insert(key.clone(), others);
            self.await_run_from(key, run_id, at);
        }
        // Cards put back from Done on the Backlog in this round wait for the next round
        // (`Self::pick_up_requeued`), as they do while the driver lives.
        let mut moved_this_round = BTreeMap::new();
        let mut returned = BTreeSet::new();
        for event in log {
            if let SessionEvent::CardMoved {
                card_id,
                from,
                reason,
                ..
            } = event
            {
                moved_this_round.insert(card_id, *from);
                if *reason == Some(CardMoveReason::Returned) {
                    returned.insert(card_id);
                }
            } else if let SessionEvent::RoundStarted { .. } = event {
                moved_this_round.clear();
                returned.clear();
            }
        }
        for card in &mut self.state.cards {
            if card.column == BoardColumn::Backlog
                && moved_this_round.get(&card.id) == Some(&BoardColumn::Done)
            {
                card.column = BoardColumn::Done;
            }
        }
        for card_id in returned {
            if let Err(err) = self.apply(EngineEvent::CardReturned {
                card_id: card_id.clone(),
            }) {
                tracing::warn!(session = %self.sid, error = %err, "a returned card was left out");
            }
        }
        self.recover_take_backs().await;
        self.recover_deliveries().await;
        Ok(())
    }

    async fn reconcile_dangling_loops_and_integration(
        &mut self,
        latest: &BTreeMap<UnitSlot, SessionCheckpoint>,
    ) -> Result<(), DaemonError> {
        // A card whose loop ended while the daemon stopped before its leaving move makes it now.
        let last = self.state.card_line().last().map(|t| t.turn_id.clone());
        for cp in latest
            .values()
            .filter(|cp| cp.state == Cp::Succeeded && Some(&cp.turn_id) == last.as_ref())
        {
            let card = self
                .state
                .cards
                .iter()
                .find(|c| Some(&c.id) == cp.card_id.as_ref());
            let in_loop = card
                .is_some_and(|c| matches!(c.column, BoardColumn::InProgress | BoardColumn::ToTest));
            if !in_loop || cp.round != Some(self.state.round) {
                continue;
            }
            let key = UnitKey {
                turn_id: cp.turn_id.clone(),
                card_id: cp.card_id.clone(),
                attempt: cp.attempt,
            };
            let details = match &cp.run_id {
                Some(run_id) => self.runs.get_run_details(run_id).await.ok().flatten(),
                None => None,
            };
            let looped = card_loop(&self.graph, &self.step_ref(&key.turn_id)?.id);
            let ended = details
                .zip(looped)
                .map(|(d, l)| (l.max_iterations, loop_outcome(&l, &d.nodes)));
            Box::pin(self.end_card_loop(&key, ended)).await?;
        }
        if let Some(int_turn) = self.state.integration_turn.clone()
            && !self.state.completed_this_round(&int_turn)
            && let Some(cp) = latest
                .get(&(int_turn.clone(), None))
                .filter(|cp| cp.state == Cp::Succeeded && cp.round == Some(self.state.round))
        {
            let key = UnitKey {
                turn_id: int_turn,
                card_id: None,
                attempt: cp.attempt,
            };
            let details = match &cp.run_id {
                Some(run_id) => match self.runs.get_run_details(run_id).await.ok().flatten() {
                    Some(d) => Some(d),
                    None => self.store.db().get_run_details(run_id).await.ok().flatten(),
                },
                None => None,
            };
            Box::pin(self.end_integration_unit(&key, details.as_ref())).await?;
        }
        Ok(())
    }

    async fn reconcile_interrupted_and_failed_attempts(
        &mut self,
        latest: &BTreeMap<UnitSlot, SessionCheckpoint>,
        previous: &BTreeMap<UnitSlot, SessionCheckpoint>,
        decisions: &[GateDecisionRecord],
        question_runs: &SessionQuestionRuns,
    ) -> Result<(), DaemonError> {
        // A unit whose run stopped with the daemon while a review gate of it waited, or after
        // the gate was decided, runs again at once and takes the gate over: the person is not
        // asked twice and a decision made meanwhile counts.
        let gates = self.store.db().list_gates(Some(&self.sid)).await?;
        let stopped = |g: &OpenGate| {
            decisions
                .iter()
                .any(|d| d.gate_id == g.gate_id && d.decision == GateDecision::Stop)
        };
        for (slot, cp) in latest {
            let asked_again = cp.state == Cp::Pending && cp.run_id.is_none();
            let interrupted = if asked_again {
                match previous.get(slot) {
                    Some(before) if before.attempt.saturating_add(1) == cp.attempt => before,
                    Some(_) | None => continue,
                }
            } else {
                cp
            };
            // Rows written before `ended_by` say it with the error text of a stopped daemon.
            let legacy = interrupted
                .error
                .as_deref()
                .is_some_and(|e| [RUN_GONE, ORPHANED_RUN_REASON].contains(&e));
            let gone = interrupted.ended_by.is_some() || legacy;
            // Its next attempt picks up what the stopped run finished, and its cut work.
            if let Some(from) = interrupted.run_id.as_ref().filter(|from| {
                asked_again
                    && interrupted.state == Cp::Failed
                    && (gone || question_runs.ever_asked(from))
            }) {
                self.picks_up.insert(slot.clone(), from.clone());
            }
            let Some(run_id) = interrupted.run_id.as_ref().filter(|_| {
                interrupted.state == Cp::Failed
                    && gone
                    && interrupted.round == Some(self.state.round)
            }) else {
                continue;
            };
            let carried = gates.iter().any(|(g, _)| {
                g.kind == GateKind::NodeHumanReview
                    && g.run_id.as_ref() == Some(run_id)
                    && g.closed_note.is_none()
                    && !stopped(g)
            });
            if carried {
                if !asked_again {
                    self.next_attempt(slot.clone()).await?;
                }
                // The approval applies to the output the person saw: the nodes the interrupted
                // run finished are seeded, never run again.
                self.picks_up.insert(slot.clone(), run_id.clone());
                self.resume.insert(slot.clone(), run_id.clone());
            }
        }
        // A card whose unit failed while the daemon stopped before its failed move makes it now.
        for cp in latest.values() {
            let Some(card_id) = cp
                .card_id
                .as_ref()
                .filter(|_| cp.state == Cp::Failed && cp.round == Some(self.state.round))
            else {
                continue;
            };
            let slot = (cp.turn_id.clone(), cp.card_id.clone());
            let still_failed = self
                .state
                .units
                .get(&slot)
                .is_some_and(|u| u.phase == UnitPhase::Failed);
            let other_going = self.state.units.iter().any(|((_, c), u)| {
                c.as_ref() == Some(card_id)
                    && u.round == self.state.round
                    && matches!(
                        u.phase,
                        UnitPhase::Running
                            | UnitPhase::AwaitingCheck
                            | UnitPhase::Repairing { .. }
                            | UnitPhase::Retry
                    )
            });
            let needs_move = still_failed
                && !other_going
                && !self.state.returned.contains(card_id)
                && self.state.cards.iter().any(|c| {
                    &c.id == card_id
                        && c.kind != CardKind::Integration
                        && !matches!(c.column, BoardColumn::Blocked | BoardColumn::Done)
                });
            let sent_back_at_node = cp.run_id.as_ref().is_some_and(|run_id| {
                gates.iter().any(|(g, _)| {
                    g.kind == GateKind::NodeHumanReview
                        && g.run_id.as_ref() == Some(run_id)
                        && decisions.iter().any(|d| {
                            d.gate_id == g.gate_id
                                && matches!(d.decision, GateDecision::SendBack { .. })
                        })
                })
            });
            if !needs_move || sent_back_at_node {
                continue;
            }
            let ran = match &cp.run_id {
                Some(run_id) => match self.runs.get_run_details(run_id).await.ok().flatten() {
                    Some(d) => Some(d.summary.status),
                    None => self
                        .store
                        .db()
                        .get_run_details(run_id)
                        .await
                        .ok()
                        .flatten()
                        .map(|d| d.summary.status),
                },
                None => None,
            };
            let saved = cp
                .output_validation
                .last()
                .is_some_and(|r| r.delivered_kind.is_some())
                || cp.output_validation.len() > 1;
            let key = UnitKey {
                turn_id: cp.turn_id.clone(),
                card_id: cp.card_id.clone(),
                attempt: cp.attempt,
            };
            Box::pin(self.card_failed(&key, ran, saved, None)).await?;
        }
        Ok(())
    }

    pub(super) fn await_run(&mut self, key: UnitKey, run_id: RunId) {
        self.await_run_from(key, run_id, (1, false));
    }

    pub(super) fn await_run_from(
        &mut self,
        key: UnitKey,
        run_id: RunId,
        (iteration, checked): (u32, bool),
    ) {
        let step = self.state.turn(&key.turn_id).map(|t| &t.step.id);
        let looped = step.and_then(|step| card_loop(&self.graph, step));
        let has_card = self.unit_card_id(&key).is_some();
        if let Some(card_loop) = looped.filter(|_| has_card) {
            let watch = CardRun {
                key: key.clone(),
                card_loop,
                seen: 0,
                iteration,
                checked,
            };
            self.card_runs.insert(run_id.clone(), watch);
        }
        self.run_ids.insert(key.clone(), run_id.clone());
        self.live.insert(run_id.clone());
        let runs = Arc::clone(&self.runs);
        self.running
            .spawn(async move { (key, wait_for_run(&runs, &run_id).await) });
    }

    /// The branch a run still going when the driver was rebuilt started from: found again as
    /// [`Self::branch_base`] finds it, standing at the commit its checkpoint kept (`base`).
    /// `None` leaves it unknown, so the run's success is refused: Git could not be read, or a
    /// checkpoint written before the commit was kept has none. The other folders' branches stand
    /// at the commits it kept for them (`kept`), else at their heads now.
    pub(super) async fn restored_branch(
        &self,
        session: &Session,
        key: &UnitKey,
        (base, kept): (Option<String>, Option<BTreeMap<String, String>>),
    ) -> (Option<Option<UnitBranch>>, Vec<UnitBranch>) {
        let card_id = self.unit_card_id(key);
        let card = session
            .cards
            .iter()
            .find(|c| Some(&c.id) == card_id.as_ref());
        let found = self.branch_base(&key.turn_id, session, card).await;
        // Each other folder's branch stood where the checkpoint kept it, when it kept it.
        let found = found.map(|(branch, mut others)| {
            for unit in &mut others {
                if let Some(at) = kept.as_ref().and_then(|k| k.get(&unit.folder_id)) {
                    unit.base.clone_from(at);
                }
            }
            (branch, others)
        });
        match found {
            Ok((Some(branch), others)) => {
                (base.map(|base| Some(UnitBranch { base, ..branch })), others)
            }
            Ok((None, others)) => (Some(None), others),
            Err(err) => {
                tracing::warn!(session = %self.sid, error = %err, "a run's branch not found again");
                (None, Vec::new())
            }
        }
    }
}

pub(super) async fn run_is_live(runs: &RunManager, run_id: &RunId) -> bool {
    let sub = runs.subscribe_run(run_id).await;
    matches!(sub, Ok(Some(s)) if s.done_rx.is_some())
}

pub(super) fn mk_skip_ev(t: &SessionTurn, reason: String) -> SessionEvent {
    let step_id = t
        .step_id
        .clone()
        .unwrap_or_else(|| StepId::new(t.id.as_str()));
    SessionEvent::TurnSkipped {
        turn_id: t.id.clone(),
        step_id,
        round: t.round,
        reason,
    }
}
