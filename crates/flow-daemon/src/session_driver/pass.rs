//! Session driver `pass` domain submodule.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::Arc,
};

use flow_contracts::{
    Actor, AttemptEnd, BoardColumn, CardExecutionState as Cp, CardId, CardKind, CardMoveReason,
    EventFilter, EventPayload, EventStore, FlowSettings, FlowTurnDef, GateKind, NewEvent, NodeId,
    NotificationKind, RoundTeamSummary, RunId, RunStatus, Session, SessionCard, SessionCheckpoint,
    SessionEvent, SessionId, SessionStatus, SessionTurn, StepId, StoredEvent, TurnId, TurnStatus,
    YoloConfig, generate_prefixed_ulid, now_utc_ms,
    session_runtime::{GateDecision, GateId, OpenGate, PauseReason},
};
use flow_contracts::{
    AgentId, BreakRule, HarnessId, LimitKind, RoundEnding, STOP_REASON_MAX_CHARS, SessionStop,
    StopCause, StopWhen,
};
use flow_engine::{
    break_rules::eval_break_rules,
    flow_context::context_snapshot,
    review_feeders,
    session_engine::{
        advice::{AdviserAdvice, AdviserVerdict, advisers, yolo_may_approve},
        card_loop::card_loop,
        cards::Mover,
        decide::{EngineCommand, HoldReason, decide},
        delivery::{DeliveryTrigger, round_integrated_trigger, round_left},
        gates::cards_under_review,
        integration::IntegrationEnd,
        lifecycle::{
            GuardUsage, Lifecycle, LifecycleRequest, is_ended, transition, work_stopped_at,
        },
        next_round_wait_ms,
        restore::checkpoint_unit,
        rounds::{AfterStep, RoundPlan, StepFacts, after_step, limit_reason, round_ending},
        routing::{checks_owners, compute_round_team},
        spec_check::{CheckEvent, CheckPhase},
        state::{EngineEvent, SessionState, UnitKey, UnitPhase},
        yolo::{YoloContext, auto_decide, delivery_waits},
    },
};
use tokio::sync::oneshot;

use crate::{
    breakpoints_routes::release_run,
    db::WorkspaceDb,
    error::DaemonError,
    gates_routes::{ALL_CARDS_DONE_SEND_BACK, Taken, decide_or_take_winner},
    limit_holds::active_holds,
    platform_routes::keeps_awake,
    round_compaction::{compact_old_rounds, trim_turn_items},
    round_outputs::load_checked_round_samples,
    rounds_db::round_tokens,
    run_manager::RunManager,
    session_estimates,
    sessions_db::{
        apply_turn_status_transition, card_gate_closed_by, compute_session_status,
        finished_by_user, keeps_ended_status, make_activity_item_at, unstarted_agents_skipped,
    },
    sessions_routes::{load_probed_project_folders, owner_routes},
    workspace_stores::{ORPHANED_RUN_REASON, WorkspaceStore},
};

use super::{
    Along, Driver, Halt, PAUSE_DRAINED, RUN_GONE, RunResult, STOP_NOW_CUT, Told, UnitSlot,
    cards::{engine_card, moved_or_gone},
    rebuild::mk_skip_ev,
    run_lifecycle::next_round_event,
    spec_check::run_pending_question_nodes,
};

impl Driver {
    pub(super) async fn pass(
        &mut self,
        ready: &mut Option<oneshot::Sender<()>>,
    ) -> Result<(), DaemonError> {
        loop {
            Box::pin(self.serve()).await;
            if self.asks.rebuilding() {
                return Ok(());
            }
            // A person changed a step that has not started: the pass plans with it from here.
            if self.asks.reload_asked() {
                Box::pin(self.reload_steps()).await?;
            }
            self.card_starts().await?;
            // A paused or ended session starts nothing: the runs going finish (or were cut),
            // and a paused one still records what they finished.
            let halt = self.sync().await?;
            // Awake while work is in flight or the session is still going: a pause gives its
            // share back once its runs end, and an ended session takes none.
            let in_flight = !self.running.is_empty() || !self.checking.is_empty();
            let going = self.status.is_some_and(keeps_awake);
            self.platform.hold_for(&self.sid, in_flight || going);
            self.sync_auto_answers(halt).await?;
            if halt != Some(Halt::Ended) {
                Box::pin(self.apply_pending_send_backs()).await?;
            }
            let allowed = |c: &EngineCommand| match halt {
                None => true,
                Some(Halt::Paused) => settles(c),
                Some(Halt::Finishing) => settles(c) && !matches!(c, EngineCommand::Hold { .. }),
                Some(Halt::Ended) => false,
            };
            let mut progressed = false;
            let mut commands: Vec<_> = (self.next_commands(halt).await?.into_iter())
                .filter(allowed)
                .collect();
            // Cards first: one whose merge waits for the user keeps the round and the session
            // open (a new round would run it again, and the session would end without it).
            commands.sort_by_key(|c| !matches!(c, EngineCommand::MoveCard { .. }));
            (self.merge_held, self.replan) = (false, false);
            for command in commands {
                if self.merge_held && closes_round(&command) {
                    continue;
                }
                progressed |= Box::pin(self.exec(command)).await?;
                self.card_starts().await?;
                if self.replan {
                    break;
                }
            }
            if progressed {
                self.card_git_dirty = true;
                continue;
            }
            // Settled: what its runs, merges and deliveries did to the card branches is
            // stored before anything waits (a GET only reads it).
            if self.card_git_dirty {
                self.refresh_card_git().await;
            }
            // Every run joined so far is recorded and its turn settled: a pausing session
            // with no run left to wait for pauses only now.
            self.drained().await?;
            // A delivery asked for meanwhile is carried out without waiting for the runs.
            // A step checker that ends records its check; the pass ends with no run and no
            // checker left.
            let waits_check = self.running.is_empty() && !self.checking.is_empty();
            let auto_on = self.runs.coordinator_runs().auto_busy(&self.sid, None);
            let waits_auto = self.running.is_empty() && self.checking.is_empty() && auto_on;
            // A per-card run's loop moves its card: its events are read live, and read again
            // from the store after a lag (subscribed first, so nothing falls between).
            if self.rounds.is_none()
                && let Some(run_id) = self.card_runs.keys().next().cloned()
            {
                let subscribed = self.runs.subscribe_run(&run_id).await?;
                self.rounds = subscribed.map(|s| s.broadcast_rx);
                Box::pin(self.replay_rounds(None)).await?;
            }
            self.tell_waiting(waits_auto || auto_on);
            ready.take().map(|tx| tx.send(()));
            let joined = tokio::select! {
                joined = self.running.join_next(), if !waits_check && !waits_auto => joined,
                Some(checked) = self.checking.join_next() => {
                    let checked = checked.map_err(|err| DaemonError::Internal(err.to_string()))?;
                    Box::pin(self.checked(checked)).await?;
                    continue;
                }
                () = self.asks.wake.notified() => continue,
                event = next_round_event(&mut self.rounds, &self.card_runs) => {
                    match event {
                        Some(event) => Box::pin(self.round_event(event)).await?,
                        None => Box::pin(self.replay_rounds(None)).await?,
                    }
                    continue;
                }
            };
            let Some(joined) = joined else {
                return self.wrap_up().await;
            };
            let (key, result) = joined.map_err(|err| DaemonError::Internal(err.to_string()))?;
            self.card_git_dirty = true;
            // Every round of the run moved its card before its end is recorded.
            if let Some(run_id) = self.run_ids.get(&key).cloned() {
                if !self.runs.stopping() {
                    Box::pin(self.replay_rounds(Some(&run_id))).await?;
                }
                self.card_runs.remove(&run_id);
            }
            // A run the stopping daemon cancelled is left as a stopped daemon leaves it: the
            // next start finds it interrupted, its review gates still waiting.
            if self.runs.stopping() {
                return Ok(());
            }
            if self.let_go(&key).await? {
                continue;
            }
            self.finishing = Some(key.clone());
            let turn_id = key.turn_id.clone();
            let cut = self.cut(&key, &result).await?;
            // The review gates its run still waited at close with the run, unless it was cut or
            // drained to run again: a pause never closes a gate, its next attempt takes it over
            // (as after a restart) and a decision made meanwhile counts.
            if cut != Some(true) {
                self.close_run_gates(&key).await?;
            }
            self.sync_node_gates().await?;
            if cut.is_none() {
                // A node still held when its run ended on its own (a sibling failed, a limit, a
                // cancel of the run) is released in the log, so no hold stays open.
                let ok = matches!(&result, Ok(d) if d.summary.status == RunStatus::Succeeded);
                if let Some(run_id) = self.run_ids.get(&key).filter(|_| !ok) {
                    let db = self.store.db();
                    release_run(&self.held, db, &self.sid, run_id).await;
                }
                Box::pin(self.finish_run(key.clone(), result)).await?;
                // Paused before its output passed: the unit runs again once resumed. One already
                // set to run again (what its card asks changed) is settled: its next attempt
                // starts whole, never picking up the run that read the old text.
                let unit = self.state.current_unit(&key.turn_id, key.card_id.as_ref());
                let open = unit.is_some_and(|u| {
                    !matches!(
                        u.phase,
                        UnitPhase::Succeeded
                            | UnitPhase::Failed
                            | UnitPhase::Asked
                            | UnitPhase::Retry
                    )
                });
                if open && self.sync().await? == Some(Halt::Paused) {
                    let text = "Paused before its output was checked";
                    let end = Some(AttemptEnd::Drained);
                    self.requeue(&key, text, end, TurnStatus::Pending).await?;
                }
                // Sent back at a review node: the feeding steps and this unit run again (their
                // next attempts wait while the session is paused).
                self.rerun_sent_back(&key).await?;
            }
            self.finishing = None;
            self.done_again(&turn_id).await?;
        }
    }

    /// A run that came back cancelled while the session has ended or is finishing, or that
    /// stop now cut or a pause drained, was cut, not failed: its cut nodes are logged and, when
    /// stop now or a pause ended it, the unit runs again as its next attempt (once the session
    /// resumes) and takes over the review gates the run waited at. A run cancelled any other
    /// way (through the API, by a time or token limit) fails with its reason; the person may
    /// retry it. `None` when the run was not cut; else whether it runs again.
    pub(super) async fn cut(
        &mut self,
        key: &UnitKey,
        result: &RunResult,
    ) -> Result<Option<bool>, DaemonError> {
        // Read how the run ended for every run, so the mark never outlives it: a pause that
        // drains a step whose last node finishes ends the run Succeeded with a mark nobody needs.
        let run_id = self.run_ids.get(key).cloned();
        let end = match &run_id {
            Some(run_id) => self.runs.attempt_end(run_id).await,
            None => None,
        };
        let cancelled = matches!(result, Ok(d) if d.summary.status == RunStatus::Cancelled);
        if cancelled
            && let Some(run_id) = &run_id
            && !run_pending_question_nodes(
                self.store.db(),
                &self.sid,
                &key.turn_id,
                key.card_id.as_ref(),
                run_id,
            )
            .await?
            .is_empty()
        {
            return Ok(None);
        }
        let session = self.store.db().get_session(&self.sid, None).await?;
        let Some(session) = session.filter(|_| cancelled) else {
            return Ok(None);
        };
        let halt = match (self.halt(&session), end) {
            (Some(Halt::Paused) | None, None) => return Ok(None),
            (Some(halt), _) => halt,
            (None, Some(_)) => Halt::Paused,
        };
        let again = halt == Halt::Paused;
        let finished = halt == Halt::Finishing;
        self.repairing.remove(key);
        if let Some(run_id) = &run_id {
            self.live.remove(run_id);
        }
        let text = match (again, end) {
            (true, Some(AttemptEnd::StopNow)) => STOP_NOW_CUT,
            (true, _) => PAUSE_DRAINED,
            // A pause drained it, then the user finished the session.
            (false, Some(AttemptEnd::Drained)) if finished => {
                "Stopped by the pause before the session was finished"
            }
            (false, _) => "Cut: the session ended before it finished",
        };
        let cuts = self.store.db().list_cut_runs(&self.sid).await?;
        for cut in cuts
            .into_iter()
            .filter(|c| Some(&c.run_id) == run_id.as_ref())
        {
            let event = SessionEvent::RunCut {
                run_id: cut.run_id.clone(),
                node_id: Some(cut.node_id),
                reason: cut.cut_reason,
            };
            self.event(event, Some(cut.run_id)).await?;
        }
        // A cancelled session skips the turn it cut; a finished one skips it once wrapped up.
        let to = match halt {
            Halt::Ended => TurnStatus::Skipped,
            Halt::Paused | Halt::Finishing => TurnStatus::Pending,
        };
        // Its next attempt starts once the driver rebuilds (the resume wakes it, also when it
        // came before this cut was recorded) and takes the run's review gates over.
        self.requeue(key, text, end.filter(|_| again), to).await?;
        Ok(Some(again))
    }

    /// Ends the unit's attempt as cut and, when `ended_by` says it runs again, asks for its
    /// next one, which starts once the session resumes; its running turn moves to `to`.
    pub(super) async fn requeue(
        &mut self,
        key: &UnitKey,
        text: &str,
        ended_by: Option<AttemptEnd>,
        to: TurnStatus,
    ) -> Result<(), DaemonError> {
        let error = Some(text.to_owned());
        self.save_attempt(key, Cp::Failed, error, ended_by).await?;
        let next = UnitKey {
            attempt: key.attempt.saturating_add(1),
            ..key.clone()
        };
        if ended_by.is_some() {
            self.checkpoint(&next, Cp::Pending, None).await?;
        }
        self.edit_turn(&key.turn_id, |t, now| {
            if t.status == TurnStatus::Running {
                apply_turn_status_transition(t, to, now);
            }
            t.activity.push(make_activity_item_at(
                flow_contracts::ActivityLevel::Warning,
                text.to_owned(),
                now,
            ));
        })
        .await
    }

    /// While the session is pausing, each run that finishes is one fewer to wait for (logged
    /// again, so the count on screen follows); the last one pauses it.
    pub(super) async fn drained(&mut self) -> Result<(), DaemonError> {
        let left = u32::try_from(self.running.len()).unwrap_or(u32::MAX);
        let mut paused = None;
        let mut fewer = None;
        self.try_edit(|s| {
            (paused, fewer) = (None, None);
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
            let count = (next.status == SessionStatus::Pausing).then_some(next.finishing_runs);
            if next.status == s.status && count == s.finishing_runs_count {
                return Ok(false);
            }
            s.status = next.status;
            s.finishing_runs_count = count;
            // Its last run finished: the session's work stopped now, later than the pause was asked.
            if next.status == SessionStatus::Paused {
                s.work_stopped_at_utc_ms = Some(now_utc_ms());
            }
            paused = (next.pause_reason.clone()).filter(|_| next.status == SessionStatus::Paused);
            fewer = (next.pause_reason.zip(count)).filter(|_| paused.is_none());
            Ok(true)
        })
        .await?;
        let event = match (paused, fewer) {
            (Some(reason), _) => SessionEvent::SessionPaused { reason },
            (None, Some((reason, finishing_runs_count))) => SessionEvent::SessionPausing {
                reason,
                finishing_runs_count,
            },
            (None, None) => return Ok(()),
        };
        self.event(event, None).await
    }

    /// Once the last run of a session the user finished is recorded, its turns not done are
    /// skipped.
    pub(super) async fn wrap_up(&mut self) -> Result<(), DaemonError> {
        let planned: BTreeSet<_> = self.state.turns.iter().map(|t| t.turn_id.clone()).collect();
        let mut skip_evs = Vec::new();
        self.try_edit(|s| {
            skip_evs.clear();
            if !finished_by_user(s) {
                return Ok(false);
            }
            let now = now_utc_ms();
            let open = |t: &&mut SessionTurn| {
                planned.contains(&t.id)
                    && !matches!(t.status, TurnStatus::Done | TurnStatus::Skipped)
            };
            for turn in s.turns.iter_mut().filter(open) {
                apply_turn_status_transition(turn, TurnStatus::Skipped, now);
                let text = "Skipped: the session was finished".to_owned();
                skip_evs.push(mk_skip_ev(turn, text.clone()));
                let level = flow_contracts::ActivityLevel::Info;
                (turn.activity).push(make_activity_item_at(level, text, now));
            }
            Ok(!skip_evs.is_empty())
        })
        .await?;
        for ev in skip_evs {
            self.event(ev, None).await?;
        }
        // Stopped now: the round it cut ends as stopped once its runs are recorded.
        let cut_round = self.ended == Some(SessionStatus::Stopped)
            && !self.state.stopped
            && self.state.repeating().is_some()
            && self.state.ended_round != Some(self.state.round);
        if cut_round {
            Box::pin(self.close_round(self.state.round, RoundEnding::Stopped, None)).await?;
        }
        Ok(())
    }

    /// The review gates the run of `key` still waited at close: their run ended.
    pub(super) async fn close_run_gates(&self, key: &UnitKey) -> Result<(), DaemonError> {
        let Some(run_id) = self.run_ids.get(key) else {
            return Ok(());
        };
        let note = "Closed: the run that waited for it ended";
        self.store
            .db()
            .close_run_gates(&self.sid, run_id, note)
            .await
    }

    /// The gates the step runs' review nodes opened, and the decisions on them, join the
    /// engine state.
    pub(super) async fn sync_node_gates(&mut self) -> Result<(), DaemonError> {
        let db = self.store.db();
        let decisions = db.list_gate_decisions(&self.sid).await?;
        let gates = db.list_gates(Some(&self.sid)).await?.into_iter();
        let node_gates =
            gates.filter(|(g, _)| g.kind == GateKind::NodeHumanReview && g.closed_note.is_none());
        for (gate, _) in node_gates {
            let known = self
                .state
                .gates
                .iter()
                .find(|g| g.gate.gate_id == gate.gate_id);
            let undecided = known.is_none_or(|g| g.decision.is_none());
            let mut events = Vec::new();
            if known.is_none() {
                let version = NonZeroU32::MIN;
                let gate = OpenGate {
                    version,
                    ..gate.clone()
                };
                events.push(EngineEvent::GateOpened { gate });
            }
            let record = decisions.iter().find(|d| d.gate_id == gate.gate_id);
            if let Some(record) = record.filter(|_| undecided) {
                events.push(EngineEvent::GateDecided {
                    gate_id: gate.gate_id.clone(),
                    version: record.version,
                    decision: record.decision.clone(),
                });
            }
            for event in events {
                if let Err(err) = self.apply(event) {
                    tracing::warn!(session = %self.sid, %err, "a review gate was left out");
                }
            }
        }
        Ok(())
    }

    /// The step turns that feed the review node of `gate` (its own turn left out).
    pub(super) fn feeders(&self, gate: &OpenGate) -> Vec<TurnId> {
        let Some(node) = gate.node_id.as_ref() else {
            return Vec::new();
        };
        let steps = review_feeders(&self.graph, node);
        (self.state.turns.iter())
            .filter(|t| steps.contains(&t.step.id) && gate.turn_id.as_ref() != Some(&t.turn_id))
            .map(|t| t.turn_id.clone())
            .collect()
    }

    /// The review node gate that sent `key`'s run back, if any, with the person's note.
    pub(super) async fn sent_back_node_gate(
        &self,
        key: &UnitKey,
    ) -> Result<Option<(OpenGate, String)>, DaemonError> {
        let Some(run_id) = self.run_ids.get(key) else {
            return Ok(None);
        };
        self.sent_back_at(run_id).await
    }

    /// The review node gate that sent the run `run_id` back, if any, with the person's note.
    pub(super) async fn sent_back_at(
        &self,
        run_id: &RunId,
    ) -> Result<Option<(OpenGate, String)>, DaemonError> {
        let db = self.store.db();
        let decisions = db.list_gate_decisions(&self.sid).await?;
        let gates = db.list_gates(Some(&self.sid)).await?;
        let found = gates.into_iter().map(|(g, _)| g).find_map(|g| {
            if g.kind != GateKind::NodeHumanReview || g.run_id.as_ref() != Some(run_id) {
                return None;
            }
            let note = decisions.iter().find_map(|d| match &d.decision {
                GateDecision::SendBack { note } if d.gate_id == g.gate_id => Some(note.clone()),
                GateDecision::SendBack { .. }
                | GateDecision::Approve
                | GateDecision::Select { .. }
                | GateDecision::Stop => None,
            })?;
            Some((g, note))
        });
        Ok(found)
    }

    /// Whether the attempt `of` (as [`Self::attempt_record`] gives it) is asked again after a
    /// plain failure, so its run goes on from the recorded nodes whose answer still holds: the
    /// attempt before it failed in this round without being cut (a cut one picks up from its
    /// whole checkpoint), and no try of its revision was sent back at a review node. A send-back
    /// there keeps the revision, and an empty note hashes like none: work recorded before it
    /// would be taken again, so every later try of that revision runs whole.
    pub(super) async fn after_plain_failure(
        &self,
        of: &SessionCheckpoint,
        checkpoints: &[SessionCheckpoint],
    ) -> Result<bool, DaemonError> {
        let mut tries: Vec<_> = (checkpoints.iter())
            .filter(|c| c.turn_id == of.turn_id && c.card_id == of.card_id && c.round == of.round)
            .filter(|c| c.attempt < of.attempt)
            .collect();
        tries.sort_by_key(|c| c.attempt);
        let Some(before) = tries.last() else {
            return Ok(false);
        };
        let legacy =
            (before.error.as_deref()).is_some_and(|e| [RUN_GONE, ORPHANED_RUN_REASON].contains(&e));
        if before.attempt.saturating_add(1) != of.attempt
            || before.round != Some(self.state.round)
            || before.state != Cp::Failed
            || before.ended_by.is_some()
            || legacy
        {
            return Ok(false);
        }
        let revision = (tries.iter().rev())
            .take_while(|c| !matches!(c.state, Cp::Succeeded | Cp::Skipped))
            .filter_map(|c| c.run_id.as_ref());
        for run_id in revision {
            if self.sent_back_at(run_id).await?.is_some() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// An attempt whose run was sent back at a review node: the steps that feed the review run
    /// again first (their units of this round that passed), then this unit. Each gets its next
    /// attempt the way a retry asks for one, so it starts at once (and after a restart).
    pub(super) async fn rerun_sent_back(&mut self, key: &UnitKey) -> Result<(), DaemonError> {
        let slot = (key.turn_id.clone(), key.card_id.clone());
        let failed = (self.state.units.get(&slot))
            .is_some_and(|u| u.phase == UnitPhase::Failed && u.attempt == key.attempt);
        if !failed {
            return Ok(());
        }
        let Some((gate, _)) = self.sent_back_node_gate(key).await? else {
            return Ok(());
        };
        let feeders = self.feeders(&gate);
        let round = self.state.round;
        let card = gate.card_id.as_ref();
        // A card that is not open (Done, returned, deferred) does not run again.
        let open =
            |id: &CardId| (self.state.open_cards()).any(|o| &o.id == id && !self.state.deferred(o));
        let fed: Vec<UnitSlot> = (self.state.units.iter())
            .filter(|((t, c), u)| {
                feeders.contains(t)
                    && u.round == round
                    && u.phase == UnitPhase::Succeeded
                    && card.is_none_or(|id| c.is_none() || c.as_ref() == Some(id))
                    && c.as_ref().is_none_or(open)
            })
            .map(|(slot, _)| slot.clone())
            .collect();
        if fed.is_empty() && gate.card_id.is_none() && !feeders.is_empty() {
            self.push_turn_activity_at(
                flow_contracts::ActivityLevel::Warning,
                &key.turn_id,
                ALL_CARDS_DONE_SEND_BACK,
            )
            .await?;
        }
        // A feeding turn that runs again is no longer done.
        let reopened: BTreeSet<TurnId> = fed.iter().map(|(t, _)| t.clone()).collect();
        for turn_id in &reopened {
            self.state.completed.remove(turn_id);
            self.edit_turn(turn_id, |t, now| {
                apply_turn_status_transition(t, TurnStatus::Pending, now);
            })
            .await?;
        }
        for slot in fed.into_iter().chain([slot]) {
            self.next_attempt(slot).await?;
        }
        Box::pin(self.apply_pending_send_backs()).await
    }

    /// Asks for the next attempt of the unit in `slot`, as a retry does: a `Pending`
    /// checkpoint, which a restarted driver also finds.
    pub(super) async fn next_attempt(&mut self, slot: UnitSlot) -> Result<(), DaemonError> {
        let Some((attempt, round, seq)) = self
            .state
            .units
            .get(&slot)
            .map(|u| (u.attempt, u.round, u.seq))
        else {
            return Ok(());
        };
        let cp = SessionCheckpoint {
            session_id: self.sid.clone(),
            turn_id: slot.0.clone(),
            card_id: slot.1.clone(),
            attempt: attempt.saturating_add(1),
            state: Cp::Pending,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            failure: None,
            verdict_approved: None,
            ended_by: None,
            round: Some(round),
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: now_utc_ms(),
        };
        self.store.db().save_checkpoint(&cp).await?;
        self.state
            .units
            // `false`: only a unit that waits for no answer is given its next attempt here; one
            // that waits would start again at once.
            .insert(slot, checkpoint_unit(&cp, seq, false));
        Ok(())
    }

    /// What to do next: with YOLO on, [`Self::yolo`]'s commands, else the engine's. YOLO
    /// decides nothing for a session that is paused, pausing or has ended (`halt`): its gates
    /// wait, and are decided once the session resumes and its driver goes over it again.
    pub(super) async fn next_commands(
        &mut self,
        halt: Option<Halt>,
    ) -> Result<Vec<EngineCommand>, DaemonError> {
        if halt.is_some() || self.finished {
            // Nothing is parked on a plan limit, and a block YOLO set stays as it is.
            self.limit_held = false;
            return Ok(decide(&self.state));
        }
        let store = Arc::clone(&self.store);
        let db = store.db();
        let Some(session) = db.get_session(&self.sid, None).await? else {
            return Ok(Vec::new());
        };
        for stored in self.replay_session_events_since(self.seen).await? {
            self.seen = stored.seq;
            if let EventPayload::Session(
                SessionEvent::SessionStarted { settings, .. }
                | SessionEvent::SettingsChanged { settings, .. },
            ) = stored.payload
            {
                self.settings = Some(settings);
            }
        }
        if let Some(end) = Box::pin(self.rules_and_limits(&session)).await? {
            return Ok(vec![end]);
        }
        let commands = match self.settings.clone().filter(|_| session.yolo_enabled) {
            None => {
                // YOLO off: a plan limit it saw earlier parks nothing.
                self.limit_held = false;
                decide(&self.state)
            }
            Some(settings) => self.yolo(&session, &settings).await?,
        };
        // Unblocked (decided by the user, or YOLO turned off): the session shows it again.
        let blocks = |c: &EngineCommand| matches!(c, EngineCommand::BlockSession { .. });
        if session.blocked_by.is_some() && !commands.iter().any(blocks) {
            self.blocked = None;
            self.edit(|_| {}).await?;
        }
        Ok(commands)
    }

    /// Break rules and limits between two steps of a session that repeats (ROUND-03C), only
    /// when its plan has a rule or a limit. Read from what is stored (the values its steps
    /// returned this round and the round before, its turns' tokens, its time since it was
    /// created, pauses included), so a restart loses nothing: the same rule decides again.
    /// Nothing is checked while a step runs or has not completed yet (its check or its gate),
    /// so a limit never cuts a step. A rule that ends the round logs `RoundEnded` with its
    /// reason and the engine moves on from it; a rule that ends the session, or a limit, also
    /// gives the end to carry out, its reason written with it.
    pub(super) async fn rules_and_limits(
        &mut self,
        session: &Session,
    ) -> Result<Option<EngineCommand>, DaemonError> {
        let state = &self.state;
        let Some(plan) =
            (state.repeating().copied()).filter(|p| checks_between_steps(p, &self.rules))
        else {
            return Ok(None);
        };
        let round = state.round;
        let completing = (state.turns.iter()).any(|t| state.turn_done(t) && !state.is_completed(t));
        let busy = !self.running.is_empty() || !self.checking.is_empty();
        let Some(number) = NonZeroU32::new(round).filter(|_| !completing && !busy) else {
            return Ok(None);
        };
        let round_over = state.turns.iter().all(|t| state.is_completed(t));
        let stop_after_asked = state.stop_after.is_some()
            || (session.repeat_state.as_ref()).is_some_and(|r| r.stop_after_round.is_some());
        let rule = if self.rules.is_empty() {
            None
        } else {
            let db = self.store.db();
            let now = Box::pin(load_checked_round_samples(db, &self.graph, session, number));
            let now = now.await?;
            let before = match NonZeroU32::new(round.saturating_sub(1)) {
                Some(r) => {
                    Box::pin(load_checked_round_samples(db, &self.graph, session, r)).await?
                }
                None => Vec::new(),
            };
            let mut snapshot = context_snapshot(&session.brief, number, &now, &before);
            snapshot.given =
                (session.launch_snapshot.as_ref()).and_then(|l| l.given_values.clone());
            eval_break_rules(&self.rules, &snapshot)
        };
        let tokens = (session.turns.iter())
            .map(|t| (t.tokens.input_tokens).saturating_add(t.tokens.output_tokens))
            .fold(0, u64::saturating_add);
        let since = now_utc_ms().saturating_sub(session.created_at_utc_ms);
        let usage = GuardUsage {
            round,
            tokens,
            elapsed_ms: u64::try_from(since).unwrap_or(0),
        };
        let facts = StepFacts {
            rule,
            round_over,
            usage,
            stop_after_asked,
        };
        let (ending, reason, end) = match after_step(&plan, round, &facts) {
            AfterStep::GoOn => return Ok(None),
            AfterStep::EndRound { reason } => (RoundEnding::EndedByRule, reason, None),
            AfterStep::EndSession {
                status,
                cause,
                reason,
            } => {
                let ending = match cause {
                    StopCause::Rule { .. } => RoundEnding::EndedByRule,
                    StopCause::Limit { .. } | StopCause::User { .. } | StopCause::Gate
                        if round_over =>
                    {
                        round_ending(&self.state, round)
                    }
                    StopCause::Limit { .. } | StopCause::User { .. } | StopCause::Gate => {
                        RoundEnding::Stopped
                    }
                };
                (ending, Some(reason), Some((status, cause)))
            }
        };
        let reason = reason.as_deref().map(stored_reason);
        // A round that completed says no reason of its own; the session's stop does.
        let said = reason.clone().filter(|_| ending != RoundEnding::Completed);
        if self.state.ended_round != Some(round) {
            Box::pin(self.close_round(round, ending, said)).await?;
        }
        let Some((status, cause)) = end else {
            return Ok(None);
        };
        // Where it stopped: the last step that completed in this round.
        let last = (self.state.turns.iter().rev())
            .find(|t| self.state.completed_this_round(&t.turn_id))
            .map(|t| t.turn_id.clone());
        self.stop = Some(SessionStop {
            cause,
            round,
            turn_id: last,
            reason: reason.unwrap_or_default(),
            at_utc_ms: now_utc_ms(),
        });
        Ok(Some(EngineCommand::EndSession { status }))
    }

    /// When any adviser of the gated step `turn_id` rejects `card_id` on its latest run this
    /// round and `yolo_may_approve` refuses approval, returns the finding of the first adviser
    /// that stops YOLO; `None` otherwise. An adviser whose verdict cannot be read counts as a
    /// rejection, and its finding says so.
    pub(super) async fn card_gate_checker_finding(
        &self,
        turn_id: &TurnId,
        card_id: &CardId,
    ) -> Result<Option<String>, DaemonError> {
        let Some(turn) = self.state.turn(turn_id) else {
            return Ok(None);
        };
        if advisers(&self.graph, &turn.step.id).is_empty() {
            return Ok(None);
        }
        let slot = (turn_id.clone(), Some(card_id.clone()));
        let Some(unit) = self
            .state
            .units
            .get(&slot)
            .filter(|u| u.round == self.state.round)
        else {
            return Ok(None);
        };
        let key = UnitKey {
            turn_id: turn_id.clone(),
            card_id: Some(card_id.clone()),
            attempt: unit.attempt,
        };
        let run_id = match self.run_ids.get(&key).cloned() {
            Some(run_id) => Some(run_id),
            None => self
                .store
                .db()
                .list_checkpoints(&self.sid)
                .await?
                .into_iter()
                .rev()
                .find(|cp| {
                    &cp.turn_id == turn_id
                        && cp.card_id.as_ref() == Some(card_id)
                        && cp.attempt == unit.attempt
                })
                .and_then(|cp| cp.run_id),
        };
        let details = match run_id {
            Some(run_id) => self.runs.get_run_details(&run_id).await?,
            None => None,
        };
        let advice = crate::card_reviews_routes::read_step_advice(
            &self.graph,
            &turn.step.id,
            unit.attempt,
            details.as_ref(),
        );
        let verdicts: Vec<AdviserAdvice> = advice
            .iter()
            .map(|entry| AdviserAdvice {
                stops_yolo: entry.stops_yolo,
                verdict: if entry.approved {
                    AdviserVerdict::Approved
                } else {
                    AdviserVerdict::Rejected
                },
            })
            .collect();
        if yolo_may_approve(&verdicts) {
            return Ok(None);
        }
        let finding = advice
            .into_iter()
            .find(|entry| entry.stops_yolo && !entry.approved)
            .and_then(|entry| entry.finding)
            .unwrap_or_else(|| "The step's adviser rejected the card.".to_owned());
        Ok(Some(finding))
    }

    /// YOLO decides the gates it may, each recorded as the system's through the path a click
    /// takes, with its cards marked at once; a gate the user decided first goes on with the
    /// user's decision. Then what to do next, within YOLO's safety stops.
    pub(super) async fn yolo(
        &mut self,
        session: &Session,
        settings: &FlowSettings,
    ) -> Result<Vec<EngineCommand>, DaemonError> {
        let store = Arc::clone(&self.store);
        let db = store.db();
        let base_qa_passed: BTreeSet<CardId> = (session.cards.iter())
            .filter(|c| c.qa_passed == Some(true))
            .map(|c| c.id.clone())
            .collect();
        let approve_card_on = settings
            .auto_resolve_gates
            .as_deref()
            .unwrap_or_default()
            .contains(&GateKind::ApproveCard);
        let mut ctx = YoloContext {
            config: YoloConfig {
                auto_resolve_gates: settings.auto_resolve_gates.clone(),
                auto_answer_questions: settings.auto_answer_questions,
            },
            qa_passed: base_qa_passed.clone(),
            plan_limit_hold: self.plan_limit_held(session).await?,
            waiting_delivery: false,
            gone: self.gone.clone(),
            pick: flow_engine::session_engine::waves::yolo_pick(&session.cards),
        };
        self.limit_held = ctx.plan_limit_hold;
        'again: loop {
            ctx.qa_passed = base_qa_passed.clone();
            let mut gate_rejected = BTreeSet::new();
            let open_card_gates: Vec<(OpenGate, TurnId, CardId)> = (self.state.gates.iter())
                .filter(|g| {
                    g.decision.is_none()
                        && !self.gone.contains(&g.gate.gate_id)
                        && g.gate.kind == GateKind::ApproveCard
                })
                .filter_map(|g| {
                    Some((
                        g.gate.clone(),
                        g.gate.turn_id.clone()?,
                        g.gate.card_id.clone()?,
                    ))
                })
                .collect();
            for (gate, turn_id, card_id) in open_card_gates {
                let Some(finding) =
                    Box::pin(self.card_gate_checker_finding(&turn_id, &card_id)).await?
                else {
                    continue;
                };
                // YOLO never approves a card whose gated step's own checker rejected it:
                // send it back once with the checker's finding; a second rejection leaves the
                // gate open for the person with the card flagged.
                ctx.qa_passed.remove(&card_id);
                let sent_back_before = self.state.gates.iter().any(|prev| {
                    prev.round == self.state.round
                        && prev.gate.kind == GateKind::ApproveCard
                        && prev.gate.turn_id.as_ref() == Some(&turn_id)
                        && prev.gate.card_id.as_ref() == Some(&card_id)
                        && matches!(prev.decision, Some(GateDecision::SendBack { .. }))
                });
                if sent_back_before || !approve_card_on {
                    gate_rejected.insert(card_id);
                    continue;
                }
                let decision = GateDecision::SendBack { note: finding };
                let control = Arc::clone(&self.control).lock_owned().await;
                let recorded = decide_or_take_winner(
                    db,
                    session,
                    gate.gate_id.clone(),
                    gate.version,
                    decision,
                    Actor::System,
                )
                .await?;
                drop(control);
                match recorded {
                    Taken::Halted => {
                        self.limit_held = false;
                        return Ok(decide(&self.state).into_iter().filter(settles).collect());
                    }
                    Taken::Decided(record) => {
                        self.apply(EngineEvent::GateDecided {
                            gate_id: record.gate_id,
                            version: record.version,
                            decision: record.decision,
                        })?;
                        Box::pin(self.apply_pending_send_backs()).await?;
                        continue 'again;
                    }
                    Taken::TookWinner(record) => {
                        self.apply(EngineEvent::GateDecided {
                            gate_id: record.gate_id,
                            version: record.version,
                            decision: record.decision,
                        })?;
                        continue 'again;
                    }
                    Taken::GateGone => {
                        self.gone.insert(gate.gate_id.clone());
                        ctx.gone.insert(gate.gate_id);
                        continue 'again;
                    }
                }
            }
            ctx.waiting_delivery = delivery_waits(&self.state);
            let out = auto_decide(self.state.clone(), &ctx)
                .map_err(|err| DaemonError::Internal(format!("session engine refused {err:?}")))?;
            for event in out.decided {
                let EngineEvent::GateDecided {
                    gate_id,
                    version,
                    decision,
                } = &event
                else {
                    continue;
                };
                let gate = (self.state.gates.iter()).find(|g| &g.gate.gate_id == gate_id);
                // Only the person passes a step that waits for them, whatever YOLO allows.
                if gate.is_some_and(|g| g.gate.kind == GateKind::PreTurnWaitForMe) {
                    tracing::warn!(session = %self.sid, gate = %gate_id, "YOLO left a Wait for me gate");
                    continue;
                }
                let reviewed = gate.map(|g| cards_under_review(&self.state, &g.gate));
                let (id, decision) = (gate_id.clone(), decision.clone());
                let by = Actor::System;
                // Under the control lock, read again: a pause or an end recorded meanwhile
                // stops YOLO before it decides anything.
                let control = Arc::clone(&self.control).lock_owned().await;
                let recorded = decide_or_take_winner(db, session, id, *version, decision, by);
                let recorded = recorded.await?;
                drop(control);
                match recorded {
                    Taken::Halted => {
                        // Paused or ended meanwhile: only what records work already done goes
                        // on; the next turn of the pass sees the halt.
                        self.limit_held = false;
                        return Ok(decide(&self.state).into_iter().filter(settles).collect());
                    }
                    Taken::Decided(_) => {}
                    Taken::TookWinner(record) => {
                        self.apply(EngineEvent::GateDecided {
                            gate_id: record.gate_id,
                            version: record.version,
                            decision: record.decision,
                        })?;
                        continue 'again;
                    }
                    Taken::GateGone => {
                        self.gone.insert(gate_id.clone());
                        ctx.gone.insert(gate_id.clone());
                        continue 'again;
                    }
                }
                self.apply(event)?;
                let approved: Vec<CardId> = (reviewed.unwrap_or_default().into_iter())
                    .filter(|c| out.auto_approved.contains(c))
                    .collect();
                if !approved.is_empty() {
                    self.edit(|s| {
                        let marked = s.cards.iter_mut().filter(|c| approved.contains(&c.id));
                        marked.for_each(|c| c.auto_approved = Some(true));
                    })
                    .await?;
                }
            }
            // A held card is flagged only when its checks did not pass: an unchecked one is not.
            let failed = |c: &SessionCard| {
                out.held.contains(&c.id)
                    && (c.qa_passed == Some(false) || gate_rejected.contains(&c.id))
            };
            let unflagged = |c: &SessionCard| c.qa_not_passed_flag != Some(true);
            if (session.cards.iter()).any(|c| failed(c) && unflagged(c)) {
                self.edit(|s| {
                    let held = s.cards.iter_mut().filter(|c| failed(c));
                    held.for_each(|c| c.qa_not_passed_flag = Some(true));
                })
                .await?;
            }
            // Only cards put off for later are left: the select gate's turn says so, once.
            let select = (self.state.gates.iter())
                .find(|g| g.decision.is_none() && g.gate.kind == GateKind::SelectItems);
            let turn =
                select.and_then(|g| Some((g.gate.turn_id.clone()?, g.gate.opened_at_utc_ms)));
            if let (Some(summary), Some((turn, opened))) = (out.later_summary, turn) {
                // Said since the gate opened (any line after it, not only the last).
                let said = |t: &SessionTurn| {
                    (t.activity.iter()).any(|a| a.timestamp_utc_ms >= opened && a.text == summary)
                };
                if !session.turns.iter().any(|t| t.id == turn && said(t)) {
                    self.push_turn_activity_at(
                        flow_contracts::ActivityLevel::Info,
                        &turn,
                        &summary,
                    )
                    .await?;
                }
            }
            let mut cmds = out.commands;
            use EngineCommand as EC;
            use flow_engine::session_engine::yolo::askings_to_auto_answer;
            let end = cmds
                .iter()
                .any(|c| matches!(c, EC::EndSession { .. } | EC::FinishSession));
            if !end && settings.auto_answer_questions == Some(true) {
                let pend = db.list_pending_questions(Some(&self.sid)).await?;
                if !pend.is_empty() {
                    let rmap = crate::questions_db::session_routed_questions(db, &self.sid).await?;
                    let rset: BTreeSet<_> = rmap.keys().cloned().collect();
                    let ask = askings_to_auto_answer(&pend, settings, &rset);
                    let cr = self.runs.coordinator_runs();
                    if !ask.is_empty() || cr.auto_busy(&self.sid, None) {
                        let u = &flow_contracts::QuestionTarget::User;
                        let busy =
                            |id: &String| cr.auto_busy(&self.sid, Some(id)) || ask.contains(id);
                        cmds.retain(|c| {
                            if let EC::Hold {
                                turn_id: Some(t),
                                reason: HoldReason::Answers(_),
                            } = c
                            {
                                pend.iter()
                                    .any(|q| &q.turn_id == t && rmap.get(&q.id) == Some(u))
                                    || !pend
                                        .iter()
                                        .any(|q| &q.turn_id == t && busy(&q.invocation_id))
                            } else {
                                !matches!(c, EC::BlockSession { .. })
                            }
                        });
                    }
                    for invocation_id in ask.into_iter().rev() {
                        cmds.insert(0, EC::DispatchAutoAnswer { invocation_id });
                    }
                }
            }
            return Ok(cmds);
        }
    }

    /// Whether an active plan limit holds a CLI an agent of a step still to complete runs on;
    /// an agent off this round's team runs nothing this round and holds nothing.
    pub(super) async fn plan_limit_held(&mut self, session: &Session) -> Result<bool, DaemonError> {
        let off_round = self.round_team(session).off_round_node_ids;
        let holds = active_holds(self.store.db().pool()).await;
        if holds.is_empty() {
            return Ok(false);
        }
        let clis = Box::pin(self.node_clis()).await?;
        let remaining: Vec<_> = (self.state.turns.iter())
            .filter(|t| !self.state.completed.contains_key(&t.turn_id))
            .map(|t| &t.step.id)
            .collect();
        let in_remaining = |n: &&flow_contracts::FlowNode| limit_counts(n, &remaining, &off_round);
        // The CLI the node runs on after the session's layers, not its agent's own: a session
        // that moved a node off a held CLI is not held by it.
        let harness = |n: &flow_contracts::FlowNode| clis.get(&n.id).map(|(_, h, _)| h);
        let mut used = self
            .graph
            .nodes
            .iter()
            .filter(in_remaining)
            .filter_map(harness);
        Ok(used.any(|h| holds.iter().any(|hold| &hold.harness_id == h)))
    }

    /// The agent, CLI and model of each agent node after the session's changes and the
    /// project's, as its runs start them; read once per driver.
    pub(super) async fn node_clis(
        &mut self,
    ) -> Result<BTreeMap<NodeId, (AgentId, HarnessId, String)>, DaemonError> {
        if let Some(known) = &self.node_clis {
            return Ok(known.clone());
        }
        let root = &self.store.paths().workspace_root;
        let changes = (self.overrides.iter())
            .map(|o| (o.node_id.clone(), o.changes.clone()))
            .collect();
        let read = self.runs.node_clis(root, &self.graph, &changes).await?;
        self.node_clis = Some(read.clone());
        Ok(read)
    }

    /// Ends a failed pass without leaving runs going: cancels the live ones, waits for every
    /// unit, records each (and `finishing`, the one being recorded) as failed and fails their
    /// turns, so each shows Retry (best effort; a rebuild fails what is left `running`).
    pub(super) async fn stop_runs(&mut self, reason: &str, finishing: Option<UnitKey>) {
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
            let _ = self.close_run_gates(&key).await;
            let _ = self.checkpoint(&key, Cp::Failed, Some(text.clone())).await;
            turns.insert(key.turn_id);
        }
        for turn_id in turns {
            self.record_pass_failure(&turn_id, reason).await;
            let status = TurnStatus::Failed;
            let _ = self
                .say(
                    &turn_id,
                    &text,
                    Some(status),
                    flow_contracts::ActivityLevel::HeldUp,
                )
                .await;
            let event = SessionEvent::TurnFinished { turn_id, status };
            let _ = self.event(event, None).await;
        }
    }

    /// Stops the sessions inside this one, a level at a time, as the control route's stop
    /// does: each stops, and its runs are cut and waited for, so no CLI of the tree goes on.
    /// Nothing when no flow step can start a session inside (no sub-flow driver).
    pub(super) async fn stop_inside(&self) {
        let Some(subflows) = self.runs.subflows.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        crate::sessions_routes::stop_inside(&subflows.state, &self.store, &self.sid).await;
    }

    /// Pauses the sessions inside this one, whose pass failed: a retry of their step takes them
    /// up again ([`crate::subflow_driver`]), a stop or a delete of this one stops them.
    pub(super) async fn pause_inside(&self) {
        let Some(subflows) = self.runs.subflows.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        crate::sessions_routes::pause_inside(&subflows.state, &self.store, &self.sid).await;
    }

    /// Who works in this round: the team of each per-card step whose owners are checked
    /// ([`checks_owners`], the steps card planning checks) over the round's selected cards
    /// ([`compute_round_team`]), with the roster of every per-card step. A step no selected
    /// card reaches is left out of the members: none of its nodes is off-round yet.
    pub(super) fn round_team(&self, session: &Session) -> RoundTeamSummary {
        let open: BTreeSet<&CardId> = self.state.open_cards().map(|c| &c.id).collect();
        let selected: Vec<SessionCard> = (session.cards.iter())
            .filter(|c| open.contains(&c.id))
            .cloned()
            .collect();
        let round = self.state.round;
        let mut team = RoundTeamSummary {
            round,
            members: Vec::new(),
            off_round_node_ids: Vec::new(),
            roster: Vec::new(),
        };
        for turn in self.state.turns.iter().filter(|t| t.per_card()) {
            let step = compute_round_team(&self.graph, &turn.step.id, round, &selected);
            team.roster.extend(step.roster);
            if !step.members.is_empty() && checks_owners(&self.graph, &turn.step.id) {
                team.members.extend(step.members);
                team.off_round_node_ids.extend(step.off_round_node_ids);
            }
        }
        team
    }

    /// The owner routes of each folder of `session` ([`owner_routes`]), its folders probed
    /// read-only.
    pub(super) async fn routes_by_folder(
        &self,
        session: &Session,
    ) -> Result<Option<Vec<flow_contracts::AvailableRoutesResponse>>, DaemonError> {
        let project = session.project_id.as_ref();
        let folders = load_probed_project_folders(&self.store, project, now_utc_ms()).await;
        let folders = folders.map_err(|e| DaemonError::Internal(e.0.detail))?;
        Ok(owner_routes(session, &folders))
    }

    /// Carries out one command; `true` when the engine state moved on.
    /// Starts `round`; cards put back on the Backlog after a take-back join it.
    pub(super) async fn start_round(&mut self, round: u32) -> Result<(), DaemonError> {
        if round > 1 {
            // The round before ends in the log before this one starts.
            Box::pin(self.end_round(round.saturating_sub(1))).await?;
            Box::pin(self.record_round_dashboard(round.saturating_sub(1))).await;
            let round_end = round_integrated_trigger(&self.state);
            Box::pin(self.deliver_when_due(&[round_end])).await;
        }
        self.pick_up_requeued().await?;
        self.phases = BTreeMap::new();
        self.apply(EngineEvent::RoundStarted { round })?;
        // While the round's cards are still being chosen it has only its roster: its members
        // and off-round nodes are written when its per-card step starts.
        let team = RoundTeamSummary {
            members: Vec::new(),
            off_round_node_ids: Vec::new(),
            ..self.round_team(&self.session().await?)
        };
        // In a session that repeats every step runs again: it shows Pending, and its time
        // and its agents' figures count from its start in this round.
        let repeats = self.state.repeating().is_some() && round > 1;
        let again: BTreeSet<TurnId> = (self.state.turns.iter())
            .filter(|_| repeats)
            .map(|t| t.turn_id.clone())
            .collect();
        self.wake_at = None;
        self.edit(|s| {
            s.current_round = round;
            s.round_team = Some(team.clone());
            if let Some(repeat) = &mut s.repeat_state {
                repeat.next_round_at_utc_ms = None;
            }
            settle_running(s);
            let now = now_utc_ms();
            for turn in s.turns.iter_mut().filter(|t| again.contains(&t.id)) {
                apply_turn_status_transition(turn, TurnStatus::Pending, now);
                (turn.started_at_utc_ms, turn.ended_at_utc_ms) = (None, None);
                turn.duration_ms = 0;
                for agent in &mut turn.agents {
                    (agent.duration_ms, agent.tokens) = (0, flow_contracts::TokenUsage::default());
                    agent.reported_tokens = None;
                }
            }
        })
        .await?;
        self.turn_progress.clear();
        if let Some(number) = NonZeroU32::new(round) {
            let db = self.store.db();
            db.open_session_round(&self.sid, number, now_utc_ms())
                .await?;
        }
        self.event(SessionEvent::RoundStarted { round }, None)
            .await?;
        Box::pin(self.compact_rounds(round)).await
    }

    /// In a session that repeats, old rounds keep one line and the session the turn items of
    /// its last rounds only ([`crate::round_compaction`]). A compaction that fails is done again
    /// when the next round starts.
    pub(super) async fn compact_rounds(&self, round: u32) -> Result<(), DaemonError> {
        if self.state.repeating().is_none() {
            return Ok(());
        }
        let compacted = compact_old_rounds(&self.store, self.runs.data_dir(), &self.sid, round);
        match Box::pin(compacted).await {
            Ok(Some(before)) => {
                (self.try_edit(|s| Ok(trim_turn_items(&mut s.turns, before)))).await
            }
            Ok(None) => Ok(()),
            Err(err) => {
                tracing::warn!(session = %self.sid, round, error = %err,
                    "old rounds were not compacted; the next round tries again");
                Ok(())
            }
        }
    }

    /// Ends `round`, the current one, as the state says it ended ([`Self::close_round`]).
    pub(super) async fn end_round(&mut self, round: u32) -> Result<(), DaemonError> {
        let ending = round_ending(&self.state, round);
        self.close_round(round, ending, None).await
    }

    /// Ends `round`, the current one, as `ending` (for `reason`, already masked): its row is
    /// closed with the tokens its runs used, then `RoundEnded` is logged and applied, once.
    pub(super) async fn close_round(
        &mut self,
        round: u32,
        ending: RoundEnding,
        reason: Option<String>,
    ) -> Result<(), DaemonError> {
        let Some(number) = NonZeroU32::new(round).filter(|_| self.state.round == round) else {
            return Ok(());
        };
        let db = self.store.db();
        let tokens = round_tokens(db, &self.sid, round).await?;
        let closed = (ending, reason.as_deref());
        db.close_session_round(&self.sid, number, now_utc_ms(), closed, tokens)
            .await?;
        if self.state.ended_round != Some(round) {
            let logged = SessionEvent::RoundEnded {
                round,
                ending,
                reason,
            };
            self.event(logged, None).await?;
            self.apply(EngineEvent::RoundEnded { round, ending })?;
        }
        Ok(())
    }

    /// Holds back `round` of a session that repeats (`Some`: no round started). A stop the
    /// person asked for after the round that ended is applied first (`Some(true)`: decided
    /// again). Before its planned time, the end of the round before plus the wait (its delay, or
    /// the backoff after failed rounds in a row when longer: [`next_round_wait_ms`]), the session
    /// is between rounds: that round closes, the time is stored once and the driver is woken
    /// then (`Some(false)`). `None`: the round starts now.
    pub(super) async fn hold_round(&mut self, round: u32) -> Result<Option<bool>, DaemonError> {
        let Some(delay) = (self.state.repeating().map(|p| p.delay_ms)).filter(|_| round > 1) else {
            return Ok(None);
        };
        let session = self.session().await?;
        let repeat = session.repeat_state.unwrap_or_default();
        if let Some(after) = repeat
            .stop_after_round
            .filter(|_| self.state.stop_after.is_none())
        {
            self.apply(EngineEvent::StopAsked { round: after.get() })?;
            return Ok(Some(true));
        }
        let at = if let Some(at) = repeat.next_round_at_utc_ms {
            at
        } else {
            // The round that ended closes now: the wait counts from its end, and grows
            // after failed rounds in a row (RETENTION-05).
            Box::pin(self.end_round(round.saturating_sub(1))).await?;
            let wait = next_round_wait_ms(delay, self.state.failed_in_a_row);
            if wait == 0 {
                return Ok(None);
            }
            now_utc_ms().saturating_add(i64::try_from(wait).unwrap_or(i64::MAX))
        };
        if at <= now_utc_ms() {
            return Ok(None);
        }
        if session.status != SessionStatus::BetweenRounds || repeat.next_round_at_utc_ms.is_none() {
            // The status follows the stored time ([`edit_session_logged`]).
            self.edit(|s| s.repeat_state.get_or_insert_default().next_round_at_utc_ms = Some(at))
                .await?;
        }
        self.wake_at = Some(at);
        Ok(Some(false))
    }

    pub(super) async fn exec(&mut self, command: EngineCommand) -> Result<bool, DaemonError> {
        if let EngineCommand::MoveCard {
            card_id,
            to: BoardColumn::Blocked,
        } = command
        {
            return Box::pin(self.block_waiting(card_id)).await;
        }
        match command {
            EngineCommand::StartRound { round } => {
                if let Some(decided) = Box::pin(self.hold_round(round)).await? {
                    return Ok(decided);
                }
                Box::pin(self.start_round(round)).await?;
            }
            EngineCommand::StartTurn {
                key,
                step_id,
                round,
            } => {
                if self.waits_unasked(&key.turn_id) {
                    let (sid, turn) = (&self.sid, &key.turn_id);
                    tracing::warn!(session = %sid, turn = %turn, "a step that waits for the person was asked to start before its gate passed");
                    return Ok(false);
                }
                let Some(_starting) = self.may_start().await? else {
                    return Ok(false);
                };
                // A step changed while this command was planned: nothing starts on the flow
                // as it was; the pass reads the change and plans again.
                if self.asks.reload_asked() {
                    self.replan = true;
                    return Ok(true);
                }
                if self.state.integration_turn.as_ref() == Some(&key.turn_id) {
                    Box::pin(self.ensure_integration_card(&key.turn_id, round)).await?;
                }
                // An after step reports on the round as delivered: the round's delivery is
                // asked for first (a later ask finds nothing left to deliver).
                if self.step_ref(&key.turn_id)?.effective_segment()
                    == flow_contracts::StepSegment::After
                {
                    let round_end = round_integrated_trigger(&self.state);
                    Box::pin(self.deliver_when_due(&[round_end])).await;
                }
                self.apply(EngineEvent::TurnStarted { key: key.clone() })?;
                let turn_id = key.turn_id.clone();
                let event = SessionEvent::TurnStarted {
                    turn_id: turn_id.clone(),
                    step_id,
                    round,
                };
                self.edit_turn(&turn_id, |t, now| {
                    apply_turn_status_transition(t, TurnStatus::Running, now);
                })
                .await?;
                // An advisory card-gate step (no loop of its own) never writes `qa_passed`, so
                // restarting it must not wipe the earlier build loop's QA result.
                let advisory_gate = self.state.turn(&turn_id).is_some_and(|t| {
                    t.gates_cards() && card_loop(&self.graph, &t.step.id).is_none()
                });
                if key.attempt > NonZeroU32::MIN && !advisory_gate {
                    self.clear_qa(&key).await?;
                }
                self.event(event, None).await?;
                Box::pin(self.sync_turn_progress()).await?;
                let slot = (key.turn_id.clone(), key.card_id.clone());
                let repair = match self.merge_repairs.remove(&slot) {
                    Some(repair) => Some(repair),
                    None => self.revision(&key).await?,
                };
                self.start_run_boxed(key, repair).await?;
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
                (self.push_turn_activity_at(
                    flow_contracts::ActivityLevel::Warning,
                    &key.turn_id,
                    &text,
                ))
                .await?;
                self.start_run_boxed(key, Some(message)).await?;
            }
            // A checked step completes only once its check passed or a person let it through.
            EngineCommand::CompleteTurn { turn_id } => {
                // Completing a turn already completed changes nothing: never progress.
                if self.state.completed_this_round(&turn_id) {
                    let (sid, round) = (&self.sid, self.state.round);
                    tracing::warn!(session = %sid, turn = %turn_id, round, "the completion of a completed turn was asked for");
                    return Ok(false);
                }
                let step = self.step(&turn_id)?;
                if step.check_by.is_some() {
                    match self.check_phase(&turn_id, &step).await? {
                        CheckPhase::Passed | CheckPhase::Unchecked => {}
                        // A paused session starts no checker: it runs once the session resumes.
                        CheckPhase::Writing { .. } => {
                            if self.sync().await? != Some(Halt::Paused) {
                                Box::pin(self.fold_check(&turn_id, CheckEvent::WritersFinished))
                                    .await?;
                            }
                            return Ok(false);
                        }
                        CheckPhase::Checking { .. } | CheckPhase::NeedsYou { .. } => {
                            return Ok(false);
                        }
                    }
                }
                self.complete_turn(&turn_id).await?;
            }
            // The engine moves a card only to Done, once every step that covers it approved it.
            EngineCommand::MoveCard { card_id, .. } => {
                return Box::pin(self.finish_card(&card_id)).await;
            }
            EngineCommand::Hold { turn_id, reason } => {
                let blocked_hold = matches!(reason, HoldReason::BlockedCards(_));
                if let Some(turn_id) = turn_id {
                    self.hold(&turn_id, reason).await?;
                }
                if blocked_hold {
                    let round_end = round_integrated_trigger(&self.state);
                    Box::pin(self.deliver_when_due(&[round_end])).await;
                }
                return Ok(false);
            }
            EngineCommand::OpenGate {
                turn_id,
                kind,
                card_id,
            } => Box::pin(self.open_gate(turn_id, kind, card_id)).await?,
            // The driver stops here; a decision of the user wakes it again.
            EngineCommand::BlockSession { blocked_by } => {
                if self.blocked.as_ref() != Some(&blocked_by) {
                    self.blocked = Some(blocked_by);
                    self.edit(|_| {}).await?;
                }
                return Ok(false);
            }
            EngineCommand::DispatchAutoAnswer { invocation_id } => {
                return Box::pin(self.dispatch_auto_answer(invocation_id)).await;
            }
            EngineCommand::EndSession { status } => {
                if !std::mem::replace(&mut self.finished, true) {
                    (self.ended, self.ends_tree) = (Some(status), true);
                    Box::pin(self.end_round(self.state.round)).await?;
                    let stop = (self.stop.take())
                        .or_else(|| session_stop(&self.state, status, now_utc_ms()));
                    // Stopped at a gate: the turn that waited for the decision waits no more.
                    let stopped = status == SessionStatus::Stopped;
                    self.edit(|s| {
                        s.stop = stop.clone().or_else(|| s.stop.take());
                        if let Some(repeat) = &mut s.repeat_state {
                            repeat.next_round_at_utc_ms = None;
                        }
                        settle_running(s);
                        let now = now_utc_ms();
                        let waiting = s
                            .turns
                            .iter_mut()
                            .filter(|t| stopped && t.status == TurnStatus::WaitingForYou);
                        waiting.for_each(|t| {
                            apply_turn_status_transition(t, TurnStatus::Pending, now);
                        });
                    })
                    .await?;
                    self.event(SessionEvent::SessionFinished { status }, None)
                        .await?;
                    if status == SessionStatus::StoppedAtLimit {
                        let round_end = round_integrated_trigger(&self.state);
                        Box::pin(self.deliver_when_due(&[round_end])).await;
                    }
                    // Stop here does not wait for the runs going: they are cut.
                    for run_id in &self.live {
                        let _ = self.runs.cancel_run(run_id).await;
                    }
                }
                return Ok(false);
            }
            EngineCommand::FinishSession => {
                // Cards put back on the Backlog meanwhile run in one more round, if allowed
                // (putting them back is refused once no round is left).
                let more = round_left(&self.state);
                if !self.finished && more && self.pick_up_requeued().await? {
                    Box::pin(self.start_round(self.state.round.saturating_add(1))).await?;
                    return Ok(true);
                }
                if !std::mem::replace(&mut self.finished, true) {
                    Box::pin(self.end_round(self.state.round)).await?;
                    // Before the session reads as completed: whoever sees "Completed" also
                    // finds the last round's dashboard points.
                    self.record_round_dashboard(self.state.round).await;
                    let status = SessionStatus::Completed;
                    (self.ended, self.ends_tree) = (Some(status), true);
                    let done: Vec<TurnId> = self.state.completed.keys().cloned().collect();
                    let mut started = BTreeMap::new();
                    for turn_id in &done {
                        if let Ok(Some(ran)) = self.agents_started(turn_id).await {
                            started.insert(turn_id.clone(), ran);
                        }
                    }
                    self.edit(|s| {
                        let now = now_utc_ms();
                        let running = s
                            .turns
                            .iter_mut()
                            .filter(|t| t.status == TurnStatus::Running);
                        for t in running.filter(|t| done.contains(&t.id)) {
                            apply_turn_status_transition(t, TurnStatus::Done, now);
                            if let Some(ran) = started.get(&t.id) {
                                unstarted_agents_skipped(t, ran);
                            }
                        }
                    })
                    .await?;
                    self.event(SessionEvent::SessionFinished { status }, None)
                        .await?;
                    let round_end = round_integrated_trigger(&self.state);
                    Box::pin(
                        self.deliver_when_due(&[round_end, DeliveryTrigger::SessionCompleted]),
                    )
                    .await;
                }
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Opens the gate a turn's step declares in one store transaction: the gate's row, the
    /// turn waiting for the person, `GateOpened` and, for a card's own gate, the card's move to
    /// Human review (`passed_checks`, or `checks_not_passed` when flagged) unless it is there.
    /// The engine follows once it is written.
    pub(super) async fn open_gate(
        &mut self,
        turn_id: TurnId,
        kind: GateKind,
        card_id: Option<CardId>,
    ) -> Result<(), DaemonError> {
        let step = self.step_ref(&turn_id)?;
        // The gate before a step asks in its own words, never in those of the gate after it.
        let wait = kind == GateKind::PreTurnWaitForMe;
        let own = step
            .gate
            .as_ref()
            .filter(|g| !wait || g.kind == GateKind::PreTurnWaitForMe);
        let prompt = match own.and_then(|g| g.prompt.as_deref()) {
            Some(prompt) => prompt.to_owned(),
            None if wait => format!(
                "'{}' waits for you before it starts. Continue lets this step run for this \
                 round, every card and every rerun; Stop here ends the session",
                step.title
            ),
            None => format!("Decide on '{}' before the session goes on", step.title),
        };
        let gate = OpenGate {
            gate_id: GateId::new(generate_prefixed_ulid("gat")),
            session_id: self.sid.clone(),
            kind,
            version: NonZeroU32::MIN,
            prompt: prompt.clone(),
            turn_id: Some(turn_id.clone()),
            card_id: card_id.clone(),
            node_id: None,
            opened_at_utc_ms: now_utc_ms(),
            closed_note: None,
            run_id: None,
            sends_back: None,
        };
        let opened = SessionEvent::GateOpened {
            gate_id: gate.gate_id.clone(),
            kind,
            turn_id: Some(turn_id.clone()),
            card_id: card_id.clone(),
            prompt: prompt.clone(),
        };
        let events = vec![NewEvent::session(self.sid.clone(), None, opened)];
        let waits = |s: &mut Session| {
            if let Some(t) = s.turns.iter_mut().find(|t| t.id == turn_id) {
                let now = now_utc_ms();
                if t.status != TurnStatus::WaitingForYou {
                    apply_turn_status_transition(t, TurnStatus::WaitingForYou, now);
                }
                t.activity.push(make_activity_item_at(
                    flow_contracts::ActivityLevel::Warning,
                    prompt.clone(),
                    now,
                ));
            }
        };
        if let Some(card_id) = &card_id {
            let session = self.session().await?;
            let card = session.cards.iter().find(|c| &c.id == card_id);
            let reason = match card.and_then(|c| c.qa_not_passed_flag) {
                Some(true) => CardMoveReason::ChecksNotPassed,
                Some(false) | None => CardMoveReason::PassedChecks,
            };
            let along = Along {
                events,
                gate: Some(&gate),
                ..Along::default()
            };
            let moved = self.move_card_with(card_id, reason, Mover::Run, None, waits, along);
            moved_or_gone(moved.await)?;
        } else {
            let (db, waits) = (self.store.db(), waits);
            let on = (!self.finished, Some(&gate));
            let written =
                edit_session_logged(db, &self.sid, self.ended, Some(&self.blocked), on, |s| {
                    waits(s);
                    Ok(Some(events.clone()))
                });
            written.await?;
        }
        self.apply(EngineEvent::GateOpened { gate })
    }

    /// Extracts and persists Round Dashboard pin snapshots and unpinned KPIs when `round` ends.
    /// A failure is logged and never stops the session driver.
    pub(super) async fn record_round_dashboard(&self, round: u32) {
        if let Err(err) = self.try_record_round_dashboard(round).await {
            tracing::warn!(
                session = %self.sid,
                round,
                error = %err,
                "round dashboard snapshot not recorded"
            );
        }
    }

    pub(super) async fn try_record_round_dashboard(&self, round: u32) -> Result<(), DaemonError> {
        let session = self.session().await?;
        crate::dashboard_recorder::record_completed_round_dashboard(
            self.store.db(),
            &session,
            &self.graph,
            &self.state.turns,
            round,
        )
        .await
    }

    pub(super) async fn session(&self) -> Result<Session, DaemonError> {
        let session = self.store.db().get_session(&self.sid, None).await?;
        session.ok_or_else(|| DaemonError::NotFound(format!("Session '{}'", self.sid)))
    }

    /// Says `text` on the session's active turn (else its first), with how it reads (`level`),
    /// and in the daemon's log.
    pub(super) async fn note(&self, level: flow_contracts::ActivityLevel, text: impl AsRef<str>) {
        let text = text.as_ref();
        tracing::warn!(session = %self.sid, "{text}");
        let db = self.store.db();
        let Ok(Some(session)) = db.get_session(&self.sid, None).await else {
            return;
        };
        let first = session.turns.first().map(|t| t.id.clone());
        let turn = session.active_turn_id.clone().or(first);
        let change = |s: &mut Session| {
            let now = now_utc_ms();
            let found = s.turns.iter_mut().find(|t| Some(&t.id) == turn.as_ref());
            if let Some(t) = found {
                t.activity
                    .push(make_activity_item_at(level, text.to_owned(), now));
            }
            Ok(true)
        };
        let noted = if self.finished {
            let ended = keeps_ended_status(&session).then_some(session.status);
            edit_session(db, &self.sid, ended, change).await
        } else {
            self.try_edit(change).await
        };
        if let Err(err) = noted {
            tracing::warn!(session = %self.sid, error = %err, "a note was not kept");
        }
    }

    /// A turn already completed this round that a newly unblocked card re-entered goes Done
    /// again once every unit of it this round has passed.
    pub(super) async fn done_again(&mut self, turn_id: &TurnId) -> Result<(), DaemonError> {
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
        let turns = session.map_or_else(Vec::new, |s| s.turns);
        if !turns
            .iter()
            .any(|t| &t.id == turn_id && t.status == TurnStatus::Running)
        {
            return Ok(());
        }
        let status = TurnStatus::Done;
        let started = self.agents_started(turn_id).await.ok().flatten();
        self.edit_turn(turn_id, |t, now| {
            apply_turn_status_transition(t, status, now);
            if let Some(started) = &started {
                unstarted_agents_skipped(t, started);
            }
        })
        .await?;
        let turn_id = turn_id.clone();
        self.event(SessionEvent::TurnFinished { turn_id, status }, None)
            .await
    }

    /// Shows once why the turn cannot go on: a failed turn waits for a retry.
    pub(super) async fn hold(
        &mut self,
        turn_id: &TurnId,
        reason: HoldReason,
    ) -> Result<(), DaemonError> {
        let failed = reason == HoldReason::Failed;
        let status = if failed {
            TurnStatus::Failed
        } else {
            TurnStatus::WaitingForYou
        };
        let pictures = matches!(reason, HoldReason::Answers(_))
            && self.waits_for_pictures_only(turn_id).await?;
        let text = format!("On hold: {}", self.hold_note(&reason, pictures));
        let session = self.store.db().get_session(&self.sid, None).await?;
        let turns = session.map_or_else(Vec::new, |s| s.turns);
        if turns
            .iter()
            .find(|t| &t.id == turn_id)
            .is_none_or(|t| t.status == status)
        {
            return Ok(());
        }
        let level = if failed {
            flow_contracts::ActivityLevel::Error
        } else {
            flow_contracts::ActivityLevel::HeldUp
        };
        self.say(turn_id, &text, Some(status), level).await?;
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

    /// Whether the units of `turn_id` that asked wait for pictures and for no answer.
    pub(super) async fn waits_for_pictures_only(
        &self,
        turn_id: &TurnId,
    ) -> Result<bool, DaemonError> {
        let db = self.store.db();
        let questions = db.list_pending_questions(Some(&self.sid)).await?;
        if questions.iter().any(|q| &q.turn_id == turn_id) {
            return Ok(false);
        }
        let pictures = db.list_pending_picture_requests(Some(&self.sid)).await?;
        Ok(pictures.iter().any(|p| &p.turn_id == turn_id))
    }

    /// Why the turn waits, in plain words; `pictures`: what its units that asked wait for are
    /// pictures.
    pub(super) fn hold_note(&self, reason: &HoldReason, pictures: bool) -> String {
        match reason {
            HoldReason::MissingOutputs(names) => format!("waiting for {}", names.join(", ")),
            HoldReason::Failed => "a step failed; retry it to go on".to_owned(),
            HoldReason::BlockedCards(codes) if codes.is_empty() => {
                "waiting for cards that cannot go on yet".to_owned()
            }
            HoldReason::BlockedCards(codes) => {
                format!("cards that cannot go on: {}", codes.join(", "))
            }
            HoldReason::RoundLimit => "the session used all its rounds".to_owned(),
            HoldReason::Gate(id) => {
                let gate = self.state.gates.iter().find(|g| &g.gate.gate_id == id);
                gate.map_or_else(
                    || "waiting for your decision".to_owned(),
                    |g| g.gate.prompt.clone(),
                )
            }
            HoldReason::NoCards => "waiting for cards to work on".to_owned(),
            HoldReason::WaitingDelivery => "waiting for the delivery to be decided".to_owned(),
            HoldReason::PlanLimit => "waiting for a plan limit to clear".to_owned(),
            // Every card may wait at once (a card that asked holds no place): name the first five.
            HoldReason::Answers(codes) => {
                const SHOWN: usize = 5;
                let what = if pictures { "picture" } else { "answer" };
                if codes.is_empty() {
                    return format!("waiting for your {what}");
                }
                let more = codes.len().saturating_sub(SHOWN);
                let more = (more > 0).then(|| format!(" and {more} more"));
                let shown = codes.get(..SHOWN).unwrap_or(codes).join(", ");
                format!(
                    "waiting for your {what} on {shown}{}",
                    more.unwrap_or_default()
                )
            }
        }
    }

    /// Holds the session's control lock while the session goes on, so a run started under it
    /// is one the routes see; `None` when it is halted.
    pub(super) async fn may_start(
        &mut self,
    ) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, DaemonError> {
        let guard = Arc::clone(&self.control).lock_owned().await;
        let session = self.store.db().get_session(&self.sid, None).await?;
        let halt = session.and_then(|s| self.halt(&s));
        if halt.is_some()
            || self.paused_for_disclaimer().await?
            || self.paused_at_cost_limit().await?
        {
            return Ok(None);
        }
        Ok(Some(guard))
    }

    /// Pauses the session with [`PauseReason::DisclaimerRequired`] when the current
    /// disclaimer is not accepted, the turn left as it is; a resume after accepting goes on.
    /// True when nothing may start.
    pub(super) async fn paused_for_disclaimer(&mut self) -> Result<bool, DaemonError> {
        if crate::disclaimer::is_accepted(self.runs.data_dir()).await {
            return Ok(false);
        }
        self.pause_for(PauseReason::DisclaimerRequired).await
    }

    /// Pauses the session with [`LimitKind::BilledCost`] once its billed runs reached its limit
    /// (FTR-PRICING): the one a person set for it, else the app's. Running work finishes; a
    /// resume goes on only once the limit was raised. True when nothing may start.
    pub(super) async fn paused_at_cost_limit(&mut self) -> Result<bool, DaemonError> {
        let (pool, dir) = (self.store.db().pool(), self.runs.data_dir());
        if !crate::pricing_db::over_cost_limit(pool, dir, &self.sid).await? {
            return Ok(false);
        }
        let kind = LimitKind::BilledCost;
        self.pause_for(PauseReason::Limit { kind }).await
    }

    /// Pauses the session for `reason`, the turn left as it is. True: nothing may start.
    pub(super) async fn pause_for(&mut self, reason: PauseReason) -> Result<bool, DaemonError> {
        let finishing_runs = u32::try_from(self.running.len()).unwrap_or(u32::MAX);
        let mut moved = None;
        self.try_edit(|s| {
            let current = Lifecycle {
                status: s.status,
                pause_reason: s.pause_reason.clone(),
                finishing_runs: s.finishing_runs_count.unwrap_or(0),
            };
            let request = LifecycleRequest::Pause {
                reason: reason.clone(),
                finishing_runs,
            };
            moved = transition(&current, &request, &self.state)
                .ok()
                .filter(|next| *next != current);
            let Some(next) = moved.clone() else {
                return Ok(false);
            };
            let now = now_utc_ms();
            s.work_stopped_at_utc_ms =
                work_stopped_at(s.status, next.status, s.work_stopped_at_utc_ms, now);
            s.status = next.status;
            s.pause_reason.clone_from(&next.pause_reason);
            s.paused_at_utc_ms = Some(now);
            s.finishing_runs_count =
                (next.status == SessionStatus::Pausing).then_some(next.finishing_runs);
            Ok(true)
        })
        .await?;
        let event = match moved {
            Some(next) if next.status == SessionStatus::Pausing => SessionEvent::SessionPausing {
                reason,
                finishing_runs_count: next.finishing_runs,
            },
            Some(_) => SessionEvent::SessionPaused { reason },
            None => return Ok(true),
        };
        self.event(event, None).await?;
        Ok(true)
    }

    /// Whether the session's finished-by-user mark predates its reopening.
    pub(super) fn stale_finish(&self, finished_by_user_at: Option<i64>) -> bool {
        (finished_by_user_at.zip(self.reopened_at)).is_some_and(|(f, r)| f <= r)
    }

    /// Why the session starts nothing more; an end the user asked for holds from here on
    /// (unless the session was reopened after it).
    pub(super) fn halt(&mut self, session: &Session) -> Option<Halt> {
        let halt = if session.pause_reason.is_some() {
            Halt::Paused
        } else if finished_by_user(session)
            && !self.stale_finish(session.finished_by_user_at_utc_ms)
        {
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

    /// Cards put on the board since the driver last looked join the engine state, and a known
    /// card takes the column ([`Self::align_card`]) and the dependencies the store holds (a
    /// person's edit of a card the run does not hold); the number of cards the person chose to
    /// run at once holds from the next card picked. Answers why the session is halted, `None`
    /// when it goes on.
    pub(super) async fn sync(&mut self) -> Result<Option<Halt>, DaemonError> {
        let Some(session) = self.store.db().get_session(&self.sid, None).await? else {
            self.status = None;
            return Ok(None);
        };
        self.status = Some(session.status);
        self.state.cards_at_once.chosen = session.max_parallel_cards;
        self.state
            .gates
            .retain(|g| g.decision.is_some() || card_gate_closed_by(&session, &g.gate).is_none());
        if let Some(blocked) = &mut self.blocked {
            blocked.retain(|id| {
                session.cards.iter().any(|c| {
                    &c.id == id && !matches!(c.column, BoardColumn::Backlog | BoardColumn::Done)
                })
            });
            if blocked.is_empty() {
                self.blocked = None;
            }
        }
        for card in &session.cards {
            let was_draft = self
                .state
                .cards
                .iter()
                .find(|c| c.id == card.id)
                .map(|c| c.chat_draft);
            if let Some(was_draft) = was_draft {
                if let Some(known) = self.state.cards.iter_mut().find(|c| c.id == card.id) {
                    known.depends_on_codes.clone_from(&card.depends_on_codes);
                }
                if was_draft && card.chat_draft != Some(true) {
                    self.apply(EngineEvent::CardAccepted {
                        card_id: card.id.clone(),
                    })?;
                }
                self.align_card(&card.id, card.column)?;
            } else {
                self.apply(EngineEvent::CardAdded {
                    card: engine_card(card),
                })?;
            }
        }
        Ok(self.halt(&session))
    }

    pub(super) fn step(&self, turn_id: &TurnId) -> Result<FlowTurnDef, DaemonError> {
        self.step_ref(turn_id).cloned()
    }

    pub(super) fn step_ref(&self, turn_id: &TurnId) -> Result<&FlowTurnDef, DaemonError> {
        self.state
            .turn(turn_id)
            .map(|t| &t.step)
            .ok_or_else(|| DaemonError::NotFound(format!("Turn '{turn_id}'")))
    }

    pub(super) fn integration_card_id(&self, turn_id: &TurnId) -> Option<CardId> {
        (self.state.integration_turn.as_ref() == Some(turn_id))
            .then(|| self.state.round_integration_card().map(|c| c.id.clone()))
            .flatten()
    }

    pub(super) fn unit_card_id(&self, key: &UnitKey) -> Option<CardId> {
        key.card_id
            .clone()
            .or_else(|| self.integration_card_id(&key.turn_id))
    }

    pub(super) fn clean_integration_card(&self, card_id: &CardId) -> bool {
        let Some(turn_id) = self.state.integration_turn.as_ref() else {
            return false;
        };
        let is_round_card = self
            .state
            .round_integration_card()
            .is_some_and(|c| &c.id == card_id && c.kind == CardKind::Integration);
        is_round_card
            && matches!(
                self.state.integration_end_for(turn_id),
                Some(IntegrationEnd::Clean)
            )
    }

    pub(super) fn apply(&mut self, event: EngineEvent) -> Result<(), DaemonError> {
        let next = flow_engine::session_engine::state::apply(self.state.clone(), &event);
        self.state =
            next.map_err(|err| DaemonError::Internal(format!("session engine refused {err:?}")))?;
        Ok(())
    }

    pub(super) async fn event(
        &self,
        event: SessionEvent,
        run: Option<RunId>,
    ) -> Result<(), DaemonError> {
        let ended = matches!(event, SessionEvent::SessionFinished { .. });
        commit_session_event(&self.store, &self.runs, &self.sid, run, event).await?;
        if ended {
            // Boxed: read inline, the session made this future 2 KB bigger, and every caller
            // keeps it in its frame (`exec` 16 KB more, on the take-back path).
            let title = Box::pin(self.session()).await.map(|s| s.title);
            let title = title.unwrap_or_default();
            let text = format!("'{title}' ended");
            self.platform.tell(NotificationKind::SessionEnded, text);
        }
        Ok(())
    }

    /// Tells the user, once each, about the gates that wait for their decision and the units
    /// that wait for their answers, now that the pass waits (YOLO decided what it may before).
    /// `quiet`: the coordinator answers questions meanwhile, so none is told about yet.
    pub(super) fn tell_waiting(&mut self, quiet: bool) {
        let (gates, asked) = Told::waiting(&self.state, &self.gone);
        for (gate_id, prompt) in gates {
            if self.told.gates.insert(gate_id) {
                self.platform.tell(NotificationKind::NeedsYou, prompt);
            }
        }
        self.told.asked.retain(|slot| asked.contains(slot));
        for slot in asked.into_iter().filter(|_| !quiet) {
            let title = (self.state.turn(&slot.0)).map(|t| t.step.title.clone());
            if self.told.asked.insert(slot) {
                let title = title.unwrap_or_default();
                let text = format!("An agent asked you something in '{title}'");
                self.platform.tell(NotificationKind::NeedsYou, text);
            }
        }
    }

    pub(super) async fn scoped(
        &self,
        sc: (Option<&RunId>, Option<&TurnId>, Option<&CardId>),
        e: SessionEvent,
    ) -> Result<(), DaemonError> {
        let new = crate::event_store::scoped_ev(&self.sid, sc, e);
        self.store.db().event_store().append(new).await?;
        Ok(())
    }

    pub(super) async fn sync_turn_progress(&mut self) -> Result<(), DaemonError> {
        if self.state.round == 0 {
            return Ok(());
        }
        let (mut done, mut total) = (0_u32, 0_u32);
        for c in &self.state.cards {
            if c.selected && c.kind != CardKind::Integration && !self.state.returned.contains(&c.id)
            {
                total += 1;
                let col = c.column;
                let ok = matches!(
                    col,
                    BoardColumn::HumanReview | BoardColumn::Done | BoardColumn::Blocked
                );
                done += u32::from(ok);
            }
        }
        if total == 0 {
            return Ok(());
        }
        let per: Vec<_> = (self.state.turns.iter())
            .filter(|t| t.per_card() && self.state.units.keys().any(|(id, _)| id == &t.turn_id))
            .map(|t| t.turn_id.clone())
            .collect();
        for turn_id in per {
            if self.turn_progress.insert(turn_id.clone(), (done, total)) != Some((done, total)) {
                let ev = SessionEvent::TurnProgress {
                    turn_id,
                    done,
                    total,
                };
                self.event(ev, None).await?;
            }
        }
        Ok(())
    }

    /// Tells the session once that its active work passed its appetite (FTR-SIZE): the warned
    /// time is set only while it is unset, so of two runs ending together only one warns. An
    /// ended session is never told (a run recorded after a stop). Work goes on; a failure is
    /// only logged.
    pub(super) async fn warn_appetite(&self) {
        let warned = async {
            let session = self.session().await?;
            if is_ended(session.status) {
                return Ok(());
            }
            let pool = self.store.db().pool();
            let due = crate::appetite_overrun::appetite_warning(pool, &session).await?;
            let Some((event, line)) = due else {
                return Ok(());
            };
            let (now, mut claimed) = (now_utc_ms(), false);
            self.try_edit(|s| {
                claimed = s.appetite_warned_at_utc_ms.is_none() && !is_ended(s.status);
                if claimed {
                    s.appetite_warned_at_utc_ms = Some(now);
                }
                Ok(claimed)
            })
            .await?;
            if claimed {
                self.event(event, None).await?;
                self.note(flow_contracts::ActivityLevel::Warning, line)
                    .await;
            }
            Ok::<(), DaemonError>(())
        };
        if let Err(err) = warned.await {
            tracing::warn!(session = %self.sid, error = %err, "appetite warning not kept");
        }
    }

    pub(super) async fn refresh_estimate(&self) {
        session_estimates::refresh_session_estimate(&self.store, &self.runs, &self.sid).await;
    }

    pub(super) async fn checkpoint(
        &self,
        key: &UnitKey,
        state: Cp,
        error: Option<String>,
    ) -> Result<(), DaemonError> {
        self.save_attempt(key, state, error, None).await
    }

    pub(super) async fn save_attempt(
        &self,
        key: &UnitKey,
        state: Cp,
        error: Option<String>,
        ended_by: Option<AttemptEnd>,
    ) -> Result<(), DaemonError> {
        let record = self.attempt_record(key, state, error, ended_by);
        self.store.db().save_checkpoint(&record).await
    }

    /// The checkpoint of the attempt `key` as it stands now, in `state`.
    pub(super) fn attempt_record(
        &self,
        key: &UnitKey,
        state: Cp,
        error: Option<String>,
        ended_by: Option<AttemptEnd>,
    ) -> SessionCheckpoint {
        SessionCheckpoint {
            session_id: self.sid.clone(),
            turn_id: key.turn_id.clone(),
            card_id: key.card_id.clone(),
            attempt: key.attempt,
            state,
            run_id: self.run_ids.get(key).cloned(),
            output_validation: self.records.get(key).cloned().unwrap_or_default(),
            error,
            // Written by `record_step_failure` once it knows why the attempt failed.
            failure: None,
            verdict_approved: self.state.verdicts.get(key).copied(),
            ended_by,
            round: (self
                .state
                .units
                .get(&(key.turn_id.clone(), key.card_id.clone())))
            .map(|u| u.round),
            // Kept while the run goes, so a rebuilt driver still puts its work on its branch.
            base_sha: (self.branches.get(key).and_then(Option::as_ref)).map(|b| b.base.clone()),
            folder_bases: (self.folder_branches.get(key))
                .map(|o| {
                    o.iter()
                        .map(|b| (b.folder_id.clone(), b.base.clone()))
                        .collect()
                })
                .filter(|bases: &BTreeMap<_, _>| !bases.is_empty()),
            updated_at_utc_ms: now_utc_ms(),
        }
    }

    pub(super) async fn edit(
        &self,
        mut change: impl FnMut(&mut Session),
    ) -> Result<(), DaemonError> {
        self.try_edit(|s| {
            change(s);
            Ok(true)
        })
        .await
    }

    /// [`edit_session`] of this driver's session.
    pub(super) async fn try_edit(
        &self,
        change: impl FnMut(&mut Session) -> Result<bool, DaemonError>,
    ) -> Result<(), DaemonError> {
        edit_session_as(
            self.store.db(),
            &self.sid,
            self.ended,
            Some(&self.blocked),
            !self.finished,
            change,
        )
        .await
    }

    pub(super) async fn edit_turn(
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

    /// Says `text` on the turn, with how it reads (`level`).
    pub(super) async fn push_turn_activity_at(
        &self,
        level: flow_contracts::ActivityLevel,
        turn_id: &TurnId,
        text: &str,
    ) -> Result<(), DaemonError> {
        self.edit_turn(turn_id, |t, now| {
            let said = make_activity_item_at(level, text.to_owned(), now);
            t.activity.push(said);
        })
        .await
    }

    pub(super) async fn replay_session_events(&self) -> Result<Vec<StoredEvent>, DaemonError> {
        self.replay_session_events_since(0).await
    }

    pub(super) async fn replay_session_events_since(
        &self,
        since: u64,
    ) -> Result<Vec<StoredEvent>, DaemonError> {
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        Ok(self
            .store
            .db()
            .event_store()
            .replay(&filter, since, u32::MAX)
            .await?)
    }
}

pub(super) const EDIT_TRIES: usize = 16;

/// Reads the session, applies `change` and writes it back unless `change` answers `false`;
/// a write that lost the race against another one is read and applied again. The status is
/// derived from the turns and cards, or `ended` once the session ended.
pub(crate) async fn edit_session(
    db: &WorkspaceDb,
    sid: &SessionId,
    ended: Option<SessionStatus>,
    change: impl FnMut(&mut Session) -> Result<bool, DaemonError>,
) -> Result<(), DaemonError> {
    edit_session_as(db, sid, ended, None, false, change).await
}

/// Commits a session event to the store (before it is broadcast).
pub(crate) async fn commit_session_event(
    store: &WorkspaceStore,
    runs: &RunManager,
    sid: &SessionId,
    run: Option<RunId>,
    event: SessionEvent,
) -> Result<(), DaemonError> {
    let stored = (store.db().event_store())
        .append(NewEvent::session(sid.clone(), run, event))
        .await?;
    use SessionEvent::{SessionFinished as SF, SessionPaused as SPd, SessionPausing as SPg};
    if matches!(
        &stored.payload,
        EventPayload::Session(SPg { .. } | SPd { .. } | SF { .. })
    ) {
        runs.coordinator_runs().cut_auto_answers(sid);
    }
    if let EventPayload::Session(SessionEvent::SessionFinished { status }) = &stored.payload {
        // The project dashboard keeps this session's numbers (again, if it finished before).
        // Boxed: every event of the driver comes through here, and a debug build keeps a copy
        // of this future in each caller's frame (WORK-10).
        let ended = stored.ts_utc_ms;
        let measured =
            crate::dashboard_db::record_session_measures(store.db(), sid, *status, ended);
        if let Err(err) = Box::pin(measured).await {
            tracing::warn!(session = %sid, error = %err, "session measures not kept");
        }
    }
    Ok(())
}

/// [`edit_session`] that also writes the cards YOLO stopped on (`block`, the driver's view;
/// `None` leaves `blocked_by` as stored). A pause, a cancel or an end outranks the block, and
/// the block outranks the status the turns and cards give. While the driver still drives
/// (`driving`: it has not finished the session), all turns done do not make it `Completed`
/// yet: cards may still move and only the driver's finish completes it, so it reads `Running`
/// until then (a status of `Completed` is never seen before the session finished).
pub(super) async fn edit_session_as(
    db: &WorkspaceDb,
    sid: &SessionId,
    ended: Option<SessionStatus>,
    block: Option<&Option<Vec<CardId>>>,
    driving: bool,
    mut change: impl FnMut(&mut Session) -> Result<bool, DaemonError>,
) -> Result<(), DaemonError> {
    let edit = edit_session_logged(db, sid, ended, block, (driving, None), |s| {
        Ok(change(s)?.then(Vec::new))
    });
    edit.await.map(drop)
}

/// [`edit_session_as`] whose `change` also answers the events to log with the session, written
/// in the same transaction with the gate `opens`, when given
/// ([`WorkspaceDb::update_session_opening`]); `None` writes nothing.
pub(super) async fn edit_session_logged(
    db: &WorkspaceDb,
    sid: &SessionId,
    ended: Option<SessionStatus>,
    block: Option<&Option<Vec<CardId>>>,
    (driving, opens): (bool, Option<&OpenGate>),
    mut change: impl FnMut(&mut Session) -> Result<Option<Vec<NewEvent>>, DaemonError>,
) -> Result<(), DaemonError> {
    for _ in 0..EDIT_TRIES {
        let Some(mut session) = db.get_session(sid, None).await? else {
            return Ok(());
        };
        let read = session.updated_at_utc_ms;
        let Some(events) = change(&mut session)? else {
            return Ok(());
        };
        if let Some(block) = block {
            session.blocked_by.clone_from(block);
        }
        let computed = compute_session_status(&session.turns, &session.cards);
        // A pause or a cancel the user asked for holds until they resume. (A `Paused` with no
        // reason is only what the turns gave between steps: it holds nothing.)
        let held = session.pause_reason.is_some()
            || session.status == SessionStatus::Cancelled
            || finished_by_user(&session);
        let blocked = (session.blocked_by.as_ref()).is_some_and(|b| !b.is_empty());
        let waits = (session.repeat_state).is_some_and(|r| r.next_round_at_utc_ms.is_some());
        session.status = match ended {
            Some(ended) => ended,
            None if held => session.status,
            // Its next round is due later: it waits between rounds ([`Driver::hold_round`]).
            None if waits => SessionStatus::BetweenRounds,
            None if blocked && !is_ended(session.status) => SessionStatus::BlockedNeedsYou,
            None => driven_status(computed, driving),
        };
        let active = [
            TurnStatus::Pending,
            TurnStatus::Running,
            TurnStatus::WaitingForYou,
        ];
        let next = session.turns.iter().find(|t| active.contains(&t.status));
        session.active_turn_id = next.map(|t| t.id.clone());
        session.updated_at_utc_ms = now_utc_ms();
        // Boxed: every edit's future stays as small as before the gate joined the write.
        match Box::pin(db.update_session_opening(&session, read, events, opens)).await {
            Err(DaemonError::Conflict { .. }) => {}
            written => return written.map(drop),
        }
    }
    Err(DaemonError::Internal(format!(
        "Session '{sid}' kept changing during a write"
    )))
}

/// Whether a command only records work already done, which a pausing session still does.
/// Commands that end the round or the session: held back while a card's merge waits for the
/// user, since the card would run again in a new round or be left out of a finished session.
pub(super) const fn closes_round(command: &EngineCommand) -> bool {
    match command {
        EngineCommand::StartRound { .. } | EngineCommand::FinishSession => true,
        EngineCommand::EndSession { status } => !matches!(status, SessionStatus::Stopped),
        EngineCommand::StartTurn { .. }
        | EngineCommand::CheckOutput { .. }
        | EngineCommand::RepairOutput { .. }
        | EngineCommand::CompleteTurn { .. }
        | EngineCommand::MoveCard { .. }
        | EngineCommand::Hold { .. }
        | EngineCommand::OpenGate { .. }
        | EngineCommand::BlockSession { .. }
        | EngineCommand::DispatchAutoAnswer { .. } => false,
    }
}

pub(super) const fn settles(command: &EngineCommand) -> bool {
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
        | EngineCommand::EndSession { .. }
        | EngineCommand::BlockSession { .. }
        | EngineCommand::DispatchAutoAnswer { .. } => false,
    }
}

/// Between rounds nothing runs: a turn still marked running (a review that sent its cards
/// back) waits again.
/// The places in `checkpoints` whose run's outputs a pass keeps: the latest finished
/// (succeeded) attempt of each step and card, in the order of the checkpoints. A later attempt
/// of a step overwrote what an earlier one handed on, so the values kept are the same.
pub(super) fn kept_attempts(checkpoints: &[SessionCheckpoint]) -> BTreeSet<usize> {
    let mut latest = BTreeMap::new();
    for (at, cp) in checkpoints.iter().enumerate() {
        if cp.state == Cp::Succeeded && cp.run_id.is_some() {
            latest.insert((&cp.turn_id, &cp.card_id), at);
        }
    }
    latest.into_values().collect()
}

/// Why a session stopped with `status`: "Stop here" at a gate, or, in a session that repeats, at
/// the cap of its rounds or after the round the person asked it to stop after. `None` for any
/// other end.
pub(super) fn session_stop(
    state: &SessionState,
    status: SessionStatus,
    at: i64,
) -> Option<SessionStop> {
    let gate = (state.gates.iter().rev()).find(|g| g.decision == Some(GateDecision::Stop));
    if let Some(gate) = gate.filter(|_| state.stopped && status == SessionStatus::Stopped) {
        let turn_id = gate.gate.turn_id.clone();
        let step = (turn_id.as_ref()).and_then(|t| state.turn(t));
        let reason = format!(
            "Stopped at '{}'.",
            step.map_or("", |t| t.step.title.as_str())
        );
        return Some(SessionStop {
            cause: StopCause::Gate,
            round: state.round,
            turn_id,
            reason: reason.chars().take(STOP_REASON_MAX_CHARS).collect(),
            at_utc_ms: at,
        });
    }
    let plan = state.repeating()?;
    let (cause, reason) = if status == SessionStatus::StoppedAtLimit {
        let kind = LimitKind::Rounds;
        (StopCause::Limit { kind }, limit_reason(kind, plan))
    } else if status == SessionStatus::Stopped && !state.stopped && state.stop_after.is_some() {
        let when = StopWhen::AfterRound;
        (StopCause::User { when }, "Stopped by you.".to_owned())
    } else {
        return None;
    };
    Some(SessionStop {
        cause,
        round: state.round,
        turn_id: None,
        reason,
        at_utc_ms: at,
    })
}

/// Whether a session that repeats with `plan` checks rules or limits between its steps: only
/// one with a rule or a limit, so one with neither reads nothing more.
pub(super) fn checks_between_steps(plan: &RoundPlan, rules: &[BreakRule]) -> bool {
    !rules.is_empty() || plan.max_duration_ms.is_some() || plan.max_tokens.is_some()
}

/// A rule's or a limit's reason as the round, its event and the session store it, and a text
/// of an after step's round report (a card's title or summary, a file name): what
/// [`flow_engine::mask_secrets`] leaves of it, as of every run's text (a key, the token after
/// `Bearer`, a key variable's value), cut at [`STOP_REASON_MAX_CHARS`] characters.
pub(super) fn stored_reason(text: &str) -> String {
    let masked = flow_engine::mask_secrets(text);
    masked.chars().take(STOP_REASON_MAX_CHARS).collect()
}

pub(super) fn settle_running(session: &mut Session) {
    let now = now_utc_ms();
    let running = session
        .turns
        .iter_mut()
        .filter(|t| t.status == TurnStatus::Running);
    running.for_each(|t| apply_turn_status_transition(t, TurnStatus::Pending, now));
}

/// The note on a "Wait for me" gate closed because its step completed without it.
pub(super) const WAIT_CLOSED: &str = "Closed: the step had nothing left to run this round";

/// Whether the node `n` can be held by a plan limit: it works in a step of `remaining` and is
/// not off this round's team (`off_round`), so it runs this round.
pub(super) fn limit_counts(
    n: &flow_contracts::FlowNode,
    remaining: &[&StepId],
    off_round: &[NodeId],
) -> bool {
    let step = n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref());
    step.is_some_and(|id| remaining.contains(&id)) && !off_round.contains(&n.id)
}

/// The status the turns and cards give, as it reads while the driver still drives the session:
/// all turns done is not `Completed` before the driver's finish, and a step done while the next
/// one has not started yet (`Paused` with no reason) is not a pause: nobody paused it.
fn driven_status(computed: SessionStatus, driving: bool) -> SessionStatus {
    if driving && matches!(computed, SessionStatus::Completed | SessionStatus::Paused) {
        SessionStatus::Running
    } else {
        computed
    }
}

#[cfg(test)]
mod driven_status_tests {
    use super::*;

    #[test]
    fn a_driven_session_between_two_steps_reads_running_not_paused() {
        use SessionStatus::{Completed, Failed, NeedsYou, Paused, Running};
        // (what the turns give, driving, what the session reads)
        for (computed, driving, reads) in [
            (Paused, true, Running),
            (Completed, true, Running),
            (Failed, true, Failed),
            (NeedsYou, true, NeedsYou),
            (Paused, false, Paused),
            (Completed, false, Completed),
        ] {
            assert_eq!(
                driven_status(computed, driving),
                reads,
                "{computed:?} {driving}"
            );
        }
    }
}

#[cfg(test)]
mod limit_tests {
    use flow_contracts::NodeKind;

    use super::*;

    #[test]
    fn off_round_nodes_are_left_out_of_the_limit_hold() {
        let node = |id: &str, step: &str| flow_contracts::FlowNode {
            id: NodeId::from(id),
            label: id.to_owned(),
            position: flow_contracts::NodePosition::default(),
            kind: NodeKind::End {},
            inputs: Vec::new(),
            outputs: Vec::new(),
            ui_meta: Some(flow_contracts::FlowNodeUiMeta {
                turn_id: Some(StepId::from(step)),
                ..Default::default()
            }),
        };
        let build = StepId::from("build");
        let off = [NodeId::from("docs")];
        // (node, step, counts for the hold)
        for (id, step, counts) in [
            ("web", "build", true),
            ("docs", "build", false),
            ("pm", "plan", false),
        ] {
            assert_eq!(
                limit_counts(&node(id, step), &[&build], &off),
                counts,
                "{id}"
            );
        }
    }
}

#[cfg(test)]
mod kept_attempts_tests {
    use super::*;

    /// A pass keeps the outputs of the latest finished attempt of each step and card only, in
    /// the checkpoints' order, and for a session with cards that gives the same values as
    /// keeping every finished attempt in turn.
    #[test]
    fn a_pass_keeps_the_latest_finished_attempt_of_each_step_and_card() -> Result<(), String> {
        let cp = |turn: &str, card: Option<&str>, attempt: u32, state: Cp| SessionCheckpoint {
            session_id: SessionId::from("ses_kept"),
            turn_id: TurnId::from(turn),
            card_id: card.map(CardId::from),
            attempt: NonZeroU32::new(attempt).unwrap_or(NonZeroU32::MIN),
            state,
            run_id: Some(RunId::from(format!(
                "run_{turn}_{}_{attempt}",
                card.unwrap_or("-")
            ))),
            output_validation: Vec::new(),
            error: None,
            failure: None,
            verdict_approved: None,
            ended_by: None,
            round: Some(attempt),
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: 0,
        };
        let (ok, failed) = (Cp::Succeeded, Cp::Failed);
        // (checkpoints, the places kept)
        let cases: [(Vec<SessionCheckpoint>, Vec<usize>); 2] = [
            // A step that runs in three rounds, its last attempt failed: the second one is kept.
            (
                vec![
                    cp("one", None, 1, ok),
                    cp("two", None, 1, ok),
                    cp("one", None, 2, ok),
                    cp("one", None, 3, failed),
                ],
                vec![1, 2],
            ),
            // Cards: each card's latest finished attempt of the same step.
            (
                vec![
                    cp("plan", None, 1, ok),
                    cp("build", Some("c1"), 1, ok),
                    cp("build", Some("c2"), 1, ok),
                    cp("build", Some("c1"), 2, ok),
                ],
                vec![0, 2, 3],
            ),
        ];
        for (cps, want) in cases {
            let kept = kept_attempts(&cps);
            assert_eq!(kept.iter().copied().collect::<Vec<_>>(), want);
            // What each run handed on, keyed by its step's node: every card's run writes the
            // same node; a later write wins.
            let write = |values: &mut BTreeMap<String, String>, cp: &SessionCheckpoint| {
                let run = cp.run_id.as_ref().map_or_default(ToString::to_string);
                values.insert(cp.turn_id.to_string(), run);
            };
            let (mut every, mut latest) = (BTreeMap::new(), BTreeMap::new());
            for (at, c) in cps.iter().enumerate() {
                if c.state == ok {
                    write(&mut every, c);
                }
                if kept.contains(&at) {
                    write(&mut latest, c);
                }
            }
            assert_eq!(latest, every);
        }
        Ok(())
    }
}

#[cfg(test)]
mod rules_and_limits_tests {
    use flow_contracts::FlowRepeat;
    use flow_engine::session_engine::rounds::round_plan;
    use serde_json::json;

    use super::*;

    /// A reason is stored with the mark where it quotes a key, and cut; only a plan with a rule
    /// or a limit is checked between steps.
    #[test]
    fn a_reason_is_stored_masked_and_only_rules_or_limits_are_checked()
    -> Result<(), serde_json::Error> {
        let key = format!("{}{}", "sk-ant-api03-", "a1".repeat(16));
        let long = "x".repeat(STOP_REASON_MAX_CHARS + 5);
        let token = format!("{}{}", "a1B2", "c3D4".repeat(4));
        let cases = [
            (
                format!("Rejected: {key}\nlow"),
                "Rejected: [secret removed]\nlow",
            ),
            // A token after `Bearer` goes as it goes from every run's text; the words stay.
            (
                format!("The API refused Bearer {token} twice"),
                "The API refused Bearer [secret removed] twice",
            ),
            ("Nothing left to sell.".to_owned(), "Nothing left to sell."),
            (long, &"x".repeat(STOP_REASON_MAX_CHARS)),
        ];
        for (text, stored) in cases {
            assert_eq!(stored_reason(&text), stored);
        }
        // A round report's text is masked as every run's text is: a token after `Bearer` goes,
        // the words around it stay, and it is cut as a reason is.
        let said = format!("Called the API with Bearer {token} once");
        let want = "Called the API with Bearer [secret removed] once";
        assert_eq!(stored_reason(&said), want);
        let long = "y".repeat(STOP_REASON_MAX_CHARS + 5);
        assert_eq!(stored_reason(&long), "y".repeat(STOP_REASON_MAX_CHARS));
        let rule = json!({"when": "round >= 2", "ends": "session"});
        let plans = [
            (json!({"mode": {"kind": "rounds", "count": 2}}), false),
            (json!({"mode": {"kind": "once"}, "max_tokens": 10}), true),
            (
                json!({"mode": {"kind": "once"}, "max_duration_ms": 10}),
                true,
            ),
            (json!({"mode": {"kind": "once"}, "rules": [rule]}), true),
        ];
        for (repeat, checked) in plans {
            let repeat: FlowRepeat = serde_json::from_value(repeat)?;
            let rules = repeat.rules.clone().unwrap_or_default();
            assert_eq!(checks_between_steps(&round_plan(&repeat), &rules), checked);
        }
        Ok(())
    }
}
