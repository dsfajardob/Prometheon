//! Session driver `spec_check` domain submodule.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
};

use flow_contracts::{
    AgentId, ArtifactFilter, AssetKind, AttemptEnd, Blake3Hash, CardId, DeliveryDriver,
    EventFilter, EventPayload, EventStore, FindingSeverity, FlowGraph, FlowTurnDef,
    GateDecisionRecord, GateKind, NodeId, NodeKind, NodeRunStatus, OutputContract, OutputFinding,
    OutputKind, PictureRequest, PictureRequestState, QuotaStatus, RunId, RunResultBranch,
    RunStatus, Session, SessionBranch, SessionEvent, SessionId, SpecCheckAttempt, StepId,
    ToolGrantSet, TurnId, TurnStatus, documents_of_record_paths, now_utc_ms,
    session_runtime::{GateDecision, GateId},
};
use flow_engine::session_engine::{
    custom_turns::step_brief,
    delivery::round_integrated_trigger,
    gates::{EngineGate, GateStep, declared_gates, gate_step},
    slice_compiler::{ExternalTalk, compile_turn_slice},
    spec_check::{
        CHECK_NOT_RUN, CheckContext, CheckEffect, CheckEvent, CheckPhase, LOCKED_SPEC_ASKED,
        documents_locked_for, findings_comment, locked_conflict_sentence, locked_documents_brief,
        protectable_documents, refused_protected_edits, resume_phase, step_check,
    },
    state::{EngineEvent, UnitKey, UnitPhase},
};
use flow_git_cas::delivery::{branch_changed_paths, read_branch_file};

use crate::{
    agent_executor::SessionRunContext,
    db::WorkspaceDb,
    error::DaemonError,
    run_manager::RunLaunch,
    session_storage::{DocumentSync, SessionStorage},
    sessions_db::{
        apply_turn_status_transition, make_activity_item_at, own_agent_figures,
        unstarted_agents_not_failed, unstarted_agents_skipped,
    },
    sessions_routes::load_probed_project_folders,
    trial_runs::step_value,
    workspace_stores::WorkspaceStore,
};

use super::{
    Driver, Halt, RunResult, UnitSlot,
    git_merge::git_text,
    pass::WAIT_CLOSED,
    run_lifecycle::{
        asked_missing, clip_reason, missing_lines, promote_feedback_handoffs, start_inputs_at,
        wait_for_run,
    },
};

impl Driver {
    pub(super) async fn resume_after_questions(
        &mut self,
        turn_id: TurnId,
        card_id: Option<CardId>,
    ) -> Result<(), DaemonError> {
        let is_asked = self
            .state
            .current_unit(&turn_id, card_id.as_ref())
            .is_some_and(|u| u.phase == UnitPhase::Asked);
        if !is_asked {
            return Ok(());
        }
        let pending = self
            .store
            .db()
            .list_pending_questions(Some(&self.sid))
            .await?;
        if pending
            .iter()
            .any(|q| q.turn_id == turn_id && q.card_id == card_id)
        {
            return Ok(());
        }
        // A picture still wanted keeps it waiting too, YOLO and answers by the agent or not.
        let db = self.store.db();
        let pictures = db.list_pending_picture_requests(Some(&self.sid)).await?;
        if (pictures.iter()).any(|p| p.turn_id == turn_id && p.card_id == card_id) {
            return Ok(());
        }
        self.apply(EngineEvent::QuestionsAnswered {
            turn_id: turn_id.clone(),
            card_id: card_id.clone(),
        })?;
        self.next_attempt((turn_id, card_id)).await
    }

    pub(super) async fn auto_answer_on(&self, s: &Session) -> Result<bool, DaemonError> {
        use flow_engine::check_coordinator_session_eligibility as elig;
        if self.runs.stopping()
            || !s.yolo_enabled
            || elig(s.status, s.pause_reason.as_ref()).is_err()
        {
            return Ok(false);
        }
        let db = self.store.db();
        let c = match &self.settings {
            Some(c) => Some(c.clone()),
            None => db.event_store().latest_settings(&self.sid).await?,
        };
        Ok(c.is_some_and(|c| c.auto_answer_questions == Some(true)))
    }

    pub(super) async fn sync_auto_answers(
        &mut self,
        halt: Option<Halt>,
    ) -> Result<(), DaemonError> {
        use flow_contracts::QuestionTarget::Agent;
        if halt.is_some() {
            self.runs.coordinator_runs().cut_auto_answers(&self.sid);
        } else if let Some(s) = self.store.db().get_session(&self.sid, None).await?
            && self.auto_answer_on(&s).await?
        {
            let db = self.store.db();
            let mut pend = db.list_pending_questions(Some(&self.sid)).await?;
            if !pend.is_empty() {
                let rmap = crate::questions_db::session_routed_questions(db, &self.sid).await?;
                let cr = self.runs.coordinator_runs();
                pend.retain(|q| {
                    matches!(rmap.get(&q.id), Some(Agent { .. }))
                        && !cr.auto_busy(&self.sid, Some(&q.invocation_id))
                });
                let why = "Auto-answer run was interrupted before finishing.";
                crate::questions_db::record_default_fallback(&self.store, &s, &pend, why).await?;
            }
        }
        if halt.is_none() {
            let slots: Vec<_> = self.state.units.keys().cloned().collect();
            for (tid, cid) in slots {
                self.resume_after_questions(tid, cid).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn dispatch_auto_answer(&mut self, inv: String) -> Result<bool, DaemonError> {
        use crate::coordinator_runner::dispatch_auto_answer as run;
        let Some(_guard) = self.may_start().await? else {
            return Ok(false);
        };
        let s = self.session().await?;
        if !self.auto_answer_on(&s).await? {
            return Ok(false);
        }
        let asks = Arc::clone(&self.asks);
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || asks.wake.notify_one());
        run(&self.runs, &self.store, &s, inv, self.limit_held, wake).await
    }

    /// Where the turn's check stands: as this pass left it, else rebuilt from the store. A
    /// turn waiting for a person is always read again: a route may have answered it.
    pub(super) async fn check_phase(
        &mut self,
        turn_id: &TurnId,
        step: &FlowTurnDef,
    ) -> Result<CheckPhase, DaemonError> {
        let known = self.phases.get(turn_id);
        if let Some(phase) = known.filter(|p| !matches!(p, CheckPhase::NeedsYou { .. })) {
            return Ok(phase.clone());
        }
        let stored =
            StoredCheck::read(self.store.db(), &self.sid, turn_id, self.state.round).await?;
        let phase = stored.phase(step);
        self.phases.insert(turn_id.clone(), phase.clone());
        Ok(phase)
    }

    /// Folds `event` into the turn's check and does what the rules say.
    pub(super) async fn fold_check(
        &mut self,
        turn_id: &TurnId,
        event: CheckEvent,
    ) -> Result<(), DaemonError> {
        let step = self.step(turn_id)?;
        let phase = self.check_phase(turn_id, &step).await?;
        let session = self.session().await?;
        let contracts = self.agent_contracts(Some(&step.id)).await;
        let declared = documents_of_record_paths(&contracts.map_err(DaemonError::Internal)?);
        let declared = protectable_documents(&declared, &self.captured_documents(&step.id));
        let storage = SessionStorage::of(self.store.paths(), &self.sid);
        let docs = storage.map_err(DaemonError::Internal)?.read_docs().await;
        let docs = docs.map_err(DaemonError::Internal)?;
        let hashes = doc_hashes(&docs);
        let grants = self.checker_grants(step.check_by.as_ref());
        // A step that follows a locked spec compares each rejection with the one before it.
        let steps: Vec<FlowTurnDef> = self.state.turns.iter().map(|t| t.step.clone()).collect();
        let locked_docs = session.protected_documents.as_deref().unwrap_or_default();
        let locked_documents = documents_locked_for(&steps, locked_docs, &step.id);
        let previous = if locked_documents.is_empty() {
            None
        } else {
            let (db, round) = (self.store.db(), self.state.round);
            let stored = StoredCheck::read(db, &self.sid, turn_id, round).await?;
            stored.attempts.last().cloned()
        };
        let ctx = CheckContext {
            step: &step,
            checker_grants: &grants,
            declared_documents: &declared,
            document_hashes: &hashes,
            yolo_enabled: session.yolo_enabled,
            locked_documents: &locked_documents,
            previous: previous.as_ref(),
        };
        let mut next = step_check(&phase, event, &ctx)
            .map_err(|e| DaemonError::Internal(format!("the step check refused {e:?}")))?;
        self.phases.insert(turn_id.clone(), next.phase);
        let locked = if let CheckEffect::Lock { locked, .. } = &mut next.effect {
            std::mem::take(locked)
        } else {
            Vec::new()
        };
        // The locked documents are sealed in the workspace's CAS, to be put back from there.
        for snap in &locked {
            use flow_contracts::AssetStore as _;
            let bytes = docs.get(&snap.path).map_or(&[][..], Vec::as_slice);
            let producer = NodeId::from(step.id.as_str());
            let assets = self.store.asset_store();
            (assets.put_bytes(bytes, &snap.path, AssetKind::Text, "text/plain", &producer)).await?;
        }
        if let Some(attempt) = next.attempt {
            let locked = (!locked.is_empty()).then_some(locked);
            let event = SessionEvent::SpecChecked {
                turn_id: turn_id.clone(),
                attempt: attempt.clone(),
                locked: locked.clone(),
            };
            self.event(event, None).await?;
            self.edit(|s| {
                if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
                    t.spec_checks
                        .get_or_insert_with(Vec::new)
                        .push(attempt.clone());
                }
                if let Some(locked) = &locked {
                    s.protected_documents
                        .get_or_insert_with(Vec::new)
                        .extend(locked.iter().cloned());
                }
            })
            .await?;
        }
        match next.effect {
            CheckEffect::NoCheck | CheckEffect::GoOnUnchecked => self.complete_turn(turn_id).await,
            CheckEffect::Lock { dropped, .. } => {
                if !dropped.is_empty() {
                    let text = format!(
                        "Not locked, as the step's agents no longer declare them or they do not exist: {}",
                        dropped.join(", ")
                    );
                    self.say(turn_id, &text, None, flow_contracts::ActivityLevel::Warning)
                        .await?;
                }
                self.complete_turn(turn_id).await
            }
            CheckEffect::RunChecker {
                checker_node_id,
                grants,
                ..
            } => {
                let started = self.start_checker(turn_id, &step, &checker_node_id, grants);
                let (run_id, failed) = match Box::pin(started).await {
                    Ok(run_id) => (Some(run_id), String::new()),
                    Err(reason) => (None, reason),
                };
                let (runs, turn_id) = (Arc::clone(&self.runs), turn_id.clone());
                self.live.extend(run_id.clone());
                self.checking.spawn(async move {
                    let result = match &run_id {
                        Some(id) => wait_for_run(&runs, id).await,
                        None => Err(failed),
                    };
                    (turn_id, run_id, result)
                });
                Ok(())
            }
            CheckEffect::Revise { comment } => {
                let round = self.state.round;
                let slots: Vec<UnitSlot> = (self.state.units.iter())
                    .filter(|((t, _), u)| t == turn_id && u.round == round)
                    .map(|(slot, _)| slot.clone())
                    .collect();
                for slot in slots {
                    self.merge_repairs.insert(slot.clone(), comment.clone());
                    self.next_attempt(slot).await?;
                }
                self.say(
                    turn_id,
                    "The check failed: the step revises its output",
                    None,
                    flow_contracts::ActivityLevel::Warning,
                )
                .await
            }
            CheckEffect::NeedsYou {
                mut sentence,
                yolo_held,
            } => {
                if yolo_held {
                    sentence.push_str(" YOLO never decides a failed check.");
                }
                self.say(
                    turn_id,
                    &sentence,
                    Some(TurnStatus::WaitingForYou),
                    flow_contracts::ActivityLevel::HeldUp,
                )
                .await?;
                let event = SessionEvent::TurnHeld {
                    turn_id: Some(turn_id.clone()),
                    reason: Some(sentence),
                };
                self.event(event, None).await
            }
            CheckEffect::AskLockedSpec { sentence, findings } => {
                self.say(
                    turn_id,
                    &sentence,
                    Some(TurnStatus::WaitingForYou),
                    flow_contracts::ActivityLevel::HeldUp,
                )
                .await?;
                let event = SessionEvent::TurnHeld {
                    turn_id: Some(turn_id.clone()),
                    reason: Some(sentence.clone()),
                };
                self.event(event, None).await?;
                let checker = step
                    .check_by
                    .clone()
                    .unwrap_or_else(|| NodeId::from("checker"));
                let asker = self
                    .agent_of(&checker)
                    .unwrap_or_else(|| AgentId::new("checker"));
                let question = locked_spec_question(&session, turn_id, &step, checker, &findings);
                crate::questions_db::record_asking(&self.store, &session, &asker, vec![question])
                    .await?;
                Ok(())
            }
        }
    }

    /// The tools the checker node is granted in the flow: its own step's app tools.
    pub(super) fn checker_grants(&self, checker: Option<&NodeId>) -> ToolGrantSet {
        let node = self.graph.nodes.iter().find(|n| Some(&n.id) == checker);
        let step = node.and_then(|n| n.ui_meta.as_ref()?.turn_id.as_ref());
        let meta = self.graph.ui_meta.as_ref();
        let steps = meta.map_or(&[][..], |m| m.turns.as_slice());
        let tools = (steps.iter().find(|s| Some(&s.id) == step)).and_then(|s| s.app_tools.clone());
        ToolGrantSet {
            tools: tools.unwrap_or_default(),
            ..ToolGrantSet::default()
        }
    }

    /// Starts the checker as a run of its own, out of the flow's order: its node alone (with
    /// the inputs the step's output hands it) in a step of its own with the `grants` the rules
    /// left it (never `ask_user`).
    pub(super) async fn start_checker(
        &self,
        turn_id: &TurnId,
        step: &FlowTurnDef,
        checker: &NodeId,
        grants: ToolGrantSet,
    ) -> Result<RunId, String> {
        // It never waits for the person (its step's gate let it in) and takes no more of each
        // value than its step does.
        let check_step = FlowTurnDef {
            id: StepId::from(format!("{}__check", step.id)),
            requires: None,
            gate: None,
            wait_for_me: None,
            step_mode: None,
            prerequisite_outputs: None,
            app_tools: Some(grants.tools),
            output_kind: Some(OutputKind::Verdict),
            check_by: None,
            max_check_retries: None,
            protected_documents: None,
            forbid_protected_doc_edits: None,
            // Alone in its run, it stands before or after no card step.
            segment: None,
            after_cadence: None,
            ..step.clone()
        };
        let mut graph = (*self.graph).clone();
        let node = graph.nodes.iter_mut().find(|n| &n.id == checker);
        let node = node.ok_or_else(|| format!("The checker '{checker}' is not in the flow"))?;
        node.ui_meta.get_or_insert_with(Default::default).turn_id = Some(check_step.id.clone());
        let slice = compile_turn_slice(&graph, &check_step, &self.overrides, &self.entry, None);
        let mut slice = slice.map_err(|e| format!("The checker could not be prepared: {e:?}"))?;
        promote_feedback_handoffs(&mut slice.graph);
        let session = self.session().await.map_err(said)?;
        let brief = step_brief(&check_step, &session.brief);
        let missing = asked_missing(&check_step, session.brief.clone());
        let lines = missing_lines(&self.graph, missing, &slice.missing_fields);
        self.say_missing(turn_id, lines).await.map_err(said)?;
        if let Some(meta) = slice.graph.ui_meta.as_mut() {
            meta.turns = vec![check_step];
            meta.repeat = None;
        }
        // It reads what the writers committed: the session branch's head, never the checkout,
        // nor the commit one writer handed on (the branch holds every writer's work, combined
        // or merged on top of what the branch held). Its run moves no branch of the session.
        let (base, others) = self.branch_base(turn_id, &session, None).await?;
        let folder_bases: BTreeMap<String, String> = (others.into_iter())
            .map(|b| (b.folder_id, b.base))
            .collect();
        start_inputs_at(&mut slice.graph, base.as_ref(), &folder_bases);
        let context = SessionRunContext {
            session_id: self.sid.clone(),
            turn_id: turn_id.clone(),
            brief,
            card: None,
            repair: None,
            feedback: None,
            no_send_back: BTreeSet::new(),
            resume: None,
            breakpoints: None,
            node_overrides: BTreeMap::new(),
            owner_routes: Vec::new(),
            appetite: None,
            no_appetite: BTreeSet::new(),
            given: None,
            // As a step run's: each node's prompt follows its own kind, and a check is a verdict.
            node_kinds: crate::agent_executor::node_kinds(&slice.graph)
                .into_iter()
                .chain([(checker.clone(), OutputKind::Verdict)])
                .collect(),
            // A check is no unit's work: it runs unkeyed.
            key_scope: None,
            handed_in: BTreeMap::new(),
            round_report: None,
            session_flow: None,
            folder_bases,
            art_direction: None,
            earlier_tries: BTreeSet::new(),
        };
        let launch = RunLaunch::Graph {
            flow: Box::new(slice.graph),
            workspace_root: Some(self.store.paths().workspace_root.clone()),
            session: Some(Box::new(context)),
        };
        let started =
            (self.runs).start_run_from(launch, None, base.map(|b| b.base), ExternalTalk::default());
        Ok(started
            .await
            .map_err(|e| DaemonError::from(e).to_string())?
            .run_id)
    }

    /// A checker ended. A run that succeeded handed in the check: its verdict (an unreadable
    /// one fails the check). One that judged nothing records no check: cut by stop now or a
    /// pause, or ended while the session is paused, the check runs again once it resumes (its
    /// phase is rebuilt from the store); one that could not start, failed, ran out of quota or
    /// was cancelled any other way waits for a person.
    pub(super) async fn checked(
        &mut self,
        (turn_id, run_id, result): (TurnId, Option<RunId>, RunResult),
    ) -> Result<(), DaemonError> {
        if let Some(run_id) = &run_id {
            self.live.remove(run_id);
        }
        let halt = self.sync().await?;
        if self.runs.stopping() || halt == Some(Halt::Ended) {
            return Ok(());
        }
        let Some(CheckPhase::Checking {
            checker_node_id, ..
        }) = self.phases.get(&turn_id).cloned()
        else {
            return Ok(());
        };
        // Stop now or a pause ended it: the check runs again once the session goes on.
        let end = match &run_id {
            Some(run_id) => self.runs.attempt_end(run_id).await,
            None => None,
        };
        let paused = halt == Some(Halt::Paused)
            || matches!(end, Some(AttemptEnd::StopNow | AttemptEnd::Drained));
        let event = match result {
            Ok(details) if details.summary.status == RunStatus::Succeeded => {
                let checker = details
                    .nodes
                    .into_iter()
                    .find(|n| n.node_id == checker_node_id);
                // A CLI out of quota ends its node without failing it, and judged nothing.
                let quota = checker.as_ref().and_then(|n| match &n.quota_status {
                    QuotaStatus::Exhausted { provider, .. } => Some(provider.clone()),
                    QuotaStatus::Healthy | QuotaStatus::Warning { .. } => None,
                });
                match quota {
                    Some(provider) => CheckEvent::NotRun {
                        reason: format!("the checker's CLI ({provider}) ran out of quota"),
                    },
                    None => CheckEvent::Checked {
                        verdict: checker.and_then(|n| step_value(OutputKind::Verdict, &n.outputs)),
                        checked_at_utc_ms: now_utc_ms(),
                    },
                }
            }
            Ok(_) if paused => {
                self.phases.remove(&turn_id);
                let text =
                    "The check stopped before it ended; it runs again when the session goes on";
                return self
                    .say(&turn_id, text, None, flow_contracts::ActivityLevel::Warning)
                    .await;
            }
            Err(_) if paused => {
                self.phases.remove(&turn_id);
                return Ok(());
            }
            // Cancelled another way (through the run API): a person decides.
            Ok(details) if details.summary.status == RunStatus::Cancelled => CheckEvent::NotRun {
                reason: "the check was cancelled".to_owned(),
            },
            Ok(details) => {
                let failed = details
                    .nodes
                    .iter()
                    .find(|n| n.status == NodeRunStatus::Failed);
                let reason = failed.and_then(|n| n.error.clone());
                CheckEvent::NotRun {
                    reason: clip_reason(reason.unwrap_or_else(|| "its run failed".to_owned())),
                }
            }
            Err(reason) => CheckEvent::NotRun {
                reason: clip_reason(reason),
            },
        };
        Box::pin(self.fold_check(&turn_id, event)).await
    }

    /// What a revised step's writers are asked to change, when no comment is waiting for
    /// them (after a restart, or a person's revise).
    pub(super) async fn revision(&self, key: &UnitKey) -> Result<Option<String>, DaemonError> {
        let checked = self.step_ref(&key.turn_id)?.check_by.is_some();
        if !checked || key.attempt == NonZeroU32::MIN {
            return Ok(None);
        }
        let stored =
            StoredCheck::read(self.store.db(), &self.sid, &key.turn_id, self.state.round).await?;
        Ok(stored.revision())
    }

    /// Completes the turn: it is done. A "Wait for me" gate of it still open (no card was left
    /// to enter its step) is closed here, once, with a note: it leaves the state and never
    /// counts as Continue, so a later way into the step this round asks again.
    pub(super) async fn complete_turn(&mut self, turn_id: &TurnId) -> Result<(), DaemonError> {
        let is_integration = self.state.integration_turn.as_ref() == Some(turn_id);
        let left = |g: &EngineGate| {
            g.decision.is_none()
                && g.gate.kind == GateKind::PreTurnWaitForMe
                && g.gate.turn_id.as_ref() == Some(turn_id)
        };
        let closing: Vec<GateId> = (self.state.gates.iter())
            .filter(|g| left(g))
            .map(|g| g.gate.gate_id.clone())
            .collect();
        for gate_id in &closing {
            sqlx::query(
                "UPDATE session_gates SET version = version + 1, is_open = 0,
                    gate_json = json_set(gate_json, '$.closed_note', ?1, '$.version', version + 1),
                    updated_at_utc_ms = ?2 WHERE gate_id = ?3 AND is_open = 1",
            )
            .bind(WAIT_CLOSED)
            .bind(now_utc_ms())
            .bind(gate_id.as_str())
            .execute(self.store.db().pool())
            .await?;
        }
        self.state.gates.retain(|g| !left(g));
        self.apply(EngineEvent::TurnCompleted {
            turn_id: turn_id.clone(),
        })?;
        let status = TurnStatus::Done;
        // An agent the step never ran reads Skipped, not Done with the step's time; one that
        // ran has its own figures, its checker's run included.
        let started = self.agents_started(turn_id).await.ok().flatten();
        let runs = self.store.db().step_runs(&self.sid, turn_id).await.ok();
        self.edit_turn(turn_id, |t, now| {
            if let Some(runs) = &runs {
                own_agent_figures(t, runs);
            }
            apply_turn_status_transition(t, status, now);
            if let Some(started) = &started {
                unstarted_agents_skipped(t, started);
            }
            if !closing.is_empty() {
                t.activity.push(make_activity_item_at(
                    flow_contracts::ActivityLevel::Info,
                    WAIT_CLOSED.to_owned(),
                    now,
                ));
            }
        })
        .await?;
        let turn_id = turn_id.clone();
        self.event(SessionEvent::TurnFinished { turn_id, status }, None)
            .await?;
        if is_integration {
            let round_end = round_integrated_trigger(&self.state);
            Box::pin(self.deliver_when_due(&[round_end])).await;
        }
        Ok(())
    }

    /// Whether the turn's step waits for the person and may not start now: its gate of this
    /// round has not passed and no unit of it is in this round ([`decide`]'s own rule, kept here
    /// so a start never goes past the person even if the engine slips).
    pub(super) fn waits_unasked(&self, turn_id: &TurnId) -> bool {
        let Some(turn) = self.state.turn(turn_id) else {
            return false;
        };
        let round = self.state.round;
        let in_round =
            (self.state.units.iter()).any(|((t, _), u)| t == turn_id && u.round == round);
        let passed =
            gate_step(&self.state, turn_id, GateKind::PreTurnWaitForMe) == GateStep::Passed;
        declared_gates(turn).0.is_some() && !in_round && !passed
    }

    /// Says each of `lines` on the turn once (a line it already holds is not said again).
    pub(super) async fn say_missing(
        &self,
        turn_id: &TurnId,
        lines: Vec<String>,
    ) -> Result<(), DaemonError> {
        if lines.is_empty() {
            return Ok(());
        }
        self.edit_turn(turn_id, |t, now| {
            for text in &lines {
                if !t.activity.iter().any(|a| &a.text == text) {
                    t.activity.push(make_activity_item_at(
                        flow_contracts::ActivityLevel::Warning,
                        text.clone(),
                        now,
                    ));
                }
            }
        })
        .await
    }

    /// Says `text` on the turn with how it reads (`level`), moving it to `status` when given.
    pub(super) async fn say(
        &self,
        turn_id: &TurnId,
        text: &str,
        status: Option<TurnStatus>,
        level: flow_contracts::ActivityLevel,
    ) -> Result<(), DaemonError> {
        // Of a step that failed, only the agents that ran failed: the others never started.
        // When that cannot be read, every agent keeps the turn's status: the turn is still
        // marked Failed.
        // Each agent that ran ends with its own figures there.
        let (started, runs) = match status {
            Some(TurnStatus::Failed | TurnStatus::Done) => (
                self.agents_started(turn_id).await.ok().flatten(),
                self.store.db().step_runs(&self.sid, turn_id).await.ok(),
            ),
            Some(_) | None => (None, None),
        };
        self.edit_turn(turn_id, |t, now| {
            if let Some(status) = status.filter(|s| *s != t.status) {
                if let Some(runs) = &runs {
                    own_agent_figures(t, runs);
                }
                apply_turn_status_transition(t, status, now);
                if let Some(started) = &started {
                    unstarted_agents_not_failed(t, started);
                    unstarted_agents_skipped(t, started);
                }
            }
            t.activity
                .push(make_activity_item_at(level, text.to_owned(), now));
        })
        .await
    }

    /// The agents that took part in the latest attempts of `turn_id` in this round (the
    /// step's own, or one per card): those an invocation of the turn ran since the first of
    /// those attempts' runs started (a writer, its checker or a consult, as the store recorded
    /// them once each ended), and those whose node failed in those runs, even before its CLI
    /// started. An earlier attempt or round counts for nothing. `None` when no run of those
    /// attempts is known: every agent then keeps the turn's status.
    pub(super) async fn agents_started(
        &self,
        turn_id: &TurnId,
    ) -> Result<Option<BTreeSet<AgentId>>, DaemonError> {
        let round = self.state.round;
        let attempts: Vec<UnitKey> = (self.state.units.iter())
            .filter(|((turn, _), unit)| turn == turn_id && unit.round == round)
            .map(|((turn, card), unit)| UnitKey {
                turn_id: turn.clone(),
                card_id: card.clone(),
                attempt: unit.attempt,
            })
            .collect();
        let db = self.store.db();
        let stored = db.list_checkpoints(&self.sid).await?;
        let mut runs: BTreeSet<RunId> = BTreeSet::new();
        for key in &attempts {
            let kept = stored.iter().filter(|cp| {
                &cp.turn_id == turn_id && cp.card_id == key.card_id && cp.attempt == key.attempt
            });
            runs.extend(kept.filter_map(|cp| cp.run_id.clone()));
            runs.extend(self.run_ids.get(key).cloned());
        }
        let pool = db.pool();
        let mut since: Option<i64> = None;
        let mut started = BTreeSet::new();
        for run_id in &runs {
            let at: Option<i64> =
                sqlx::query_scalar("SELECT started_at_ms FROM runs WHERE id = ?1")
                    .bind(run_id.as_str())
                    .fetch_optional(pool)
                    .await?;
            since = match (since, at) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            let failed: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT node_id FROM node_runs WHERE run_id = ?1 AND status = ?2",
            )
            .bind(run_id.as_str())
            .bind(crate::db::node_run_status_to_str(NodeRunStatus::Failed))
            .fetch_all(pool)
            .await?;
            let agent_of = |node: &String| {
                let found = self.graph.nodes.iter().find(|n| n.id.as_str() == node);
                found.and_then(|n| match &n.kind {
                    NodeKind::Agent { agent_id, .. } | NodeKind::Harness { agent_id, .. } => {
                        agent_id.clone()
                    }
                    NodeKind::Start {}
                    | NodeKind::End {}
                    | NodeKind::Input { .. }
                    | NodeKind::Code { .. }
                    | NodeKind::SubFlow { .. }
                    | NodeKind::LoopController { .. }
                    | NodeKind::Router { .. } => None,
                })
            };
            started.extend(failed.iter().filter_map(agent_of));
        }
        let Some(since) = since else {
            return Ok(None);
        };
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT agent_id FROM invocations
             WHERE session_id = ?1 AND turn_id = ?2 AND agent_id IS NOT NULL
                AND started_at_utc_ms >= ?3",
        )
        .bind(self.sid.as_str())
        .bind(turn_id.as_str())
        .bind(since)
        .fetch_all(pool)
        .await?;
        started.extend(ids.into_iter().map(AgentId::from));
        Ok(Some(started))
    }

    /// After a unit's documents came in: each locked document it changed against its locking
    /// step's `forbid_protected_doc_edits` is put back from the CAS, and the unit's output is
    /// refused once this round (it runs again, told why); a later change is only put back.
    pub(super) async fn guard_protected(&mut self, key: &UnitKey) -> Result<(), String> {
        let step = self.step(&key.turn_id).map_err(said)?;
        let storage = SessionStorage::of(self.store.paths(), &self.sid)?;
        let refused = self.put_back_locked(&step.id, &storage).await?;
        if refused.is_empty() {
            return Ok(());
        }
        let unit = key.card_id.as_ref().map_or("the step", CardId::as_str);
        self.put_back_on_branch(&storage, &refused, unit).await?;
        if self
            .refuse_once(&key.turn_id, unit, &refused)
            .await
            .map_err(said)?
        {
            let why: Vec<&str> = refused.iter().map(|f| f.message.as_str()).collect();
            let slot = (key.turn_id.clone(), key.card_id.clone());
            self.merge_repairs.insert(slot.clone(), why.join(" "));
            self.next_attempt(slot).await.map_err(said)?;
        }
        Ok(())
    }

    /// The locked documents that the unit `key` of a step changed on its `branch` (the paths
    /// Git lists, [`branch_changed_paths`], whose text there is not the locked one; with the
    /// document sync on, a document of its folder sits under the documents path,
    /// [`document_target_path`]) against their locking step's `forbid_protected_doc_edits`,
    /// whether or not its step declares or captures them. Each such document is put back on the
    /// branch at once, on every attempt, before the unit's result is taken: committed onto the
    /// session branch for a whole step, in the card's `worktree` for a card. The findings and
    /// words are those of [`Self::documents_back`]: returned the first time this round (they
    /// fail the check, so the unit runs again, told why). A document that cannot be put back
    /// fails the check every time, and so does a branch whose changes could not be read. A card
    /// that changes a locked document again after it was put back this round stops cycling: the
    /// check fails with [`locked_conflict_sentence`], also answered as the card's reason, and the
    /// card waits for the person in Blocked with no repair. The locking step itself (its revise
    /// runs; its checker never moves a branch) writes its documents freely. A folder that is not
    /// a Git repository has no unit branch: there, as before, only a document the step declares
    /// or captures, or the document sync, catches a change ([`Self::guard_protected`],
    /// [`Self::documents_back`]).
    pub(super) async fn locked_on_branch(
        &self,
        key: &UnitKey,
        step_id: &StepId,
        ((repo, name, base), worktree): (&crate::appetite_planning::StepBranch, Option<&Path>),
    ) -> (Vec<OutputFinding>, Option<String>) {
        let found = async {
            let locked = self.session().await.map_err(said)?.protected_documents;
            let locked = locked.unwrap_or_default();
            if locked.is_empty() {
                return Ok((Vec::new(), locked, BTreeMap::new()));
            }
            let sync = self.document_sync().await?.map(|(sync, ..)| sync);
            let synced = sync.as_ref().filter(|s| {
                let folder = flow_engine::documents_sync::resolve_documents_folder;
                folder(&s.settings, &s.folders).is_some_and(|f| &f.path == repo)
            });
            let place = flow_engine::documents_sync::document_target_path;
            let changed = branch_changed_paths(repo, base, name).await.map_err(said)?;
            let storage = SessionStorage::of(self.store.paths(), &self.sid)?;
            let mut hashes = doc_hashes(&storage.read_docs().await?);
            // Each locked document the branch changed, by its key, and its path there.
            let mut at = BTreeMap::new();
            for key in locked.iter().map(|s| &s.path) {
                let path = synced.map_or_else(|| key.clone(), |s| place(&s.settings, key));
                if !changed.contains(&path) || at.contains_key(key) {
                    continue;
                }
                match read_branch_file(repo, name, &path, MAX_CAPTURED_DOCUMENT_BYTES).await {
                    Some(bytes) => hashes.insert(key.clone(), hash_of(&bytes)),
                    None => hashes.remove(key),
                };
                at.insert(key.clone(), path);
            }
            let steps: Vec<FlowTurnDef> = self.state.turns.iter().map(|t| t.step.clone()).collect();
            let refused = refused_protected_edits(&steps, &locked, step_id, &hashes).into_iter();
            let ours = |f: &OutputFinding| f.path.as_ref().is_some_and(|p| at.contains_key(p));
            Ok::<_, String>((refused.filter(ours).collect::<Vec<_>>(), locked, at))
        };
        let (refused, locked, at) = match found.await {
            Ok((refused, ..)) if refused.is_empty() => return (refused, None),
            Ok(found) => found,
            Err(why) => {
                // A unit whose branch could not be checked does not pass unchecked.
                let message = format!("The locked documents could not be checked on {name}: {why}");
                let finding = OutputFinding {
                    severity: FindingSeverity::Error,
                    message,
                    path: None,
                };
                return (vec![finding], None);
            }
        };
        let put_back = async {
            let mut files = BTreeMap::new();
            for path in refused.iter().filter_map(|f| f.path.as_ref()) {
                let bytes = self.locked_bytes(&locked, path).await?;
                files.extend(at.get(path).map(|place| (place.clone(), bytes)));
            }
            let names: Vec<&String> = files.keys().collect();
            let message = format!("Put back locked {names:?}");
            let hook_env = crate::env_policy::workspace_hook_env(
                self.runs.data_dir(),
                &self.store.paths().workspace_root,
            )
            .await?;
            let delivery = self.runs.delivery_driver().with_hook_env(hook_env);
            let made = if let Some(wt) = worktree {
                delivery
                    .commit_files_in_worktree(repo, wt, &files, &message)
                    .await
            } else {
                let (head_commit, base_branch) = (String::new(), String::new());
                let session_branch = SessionBranch {
                    name: name.clone(),
                    head_commit,
                    base_branch,
                };
                let made = delivery.commit_documents_to_session_branch(
                    repo,
                    &session_branch,
                    &files,
                    &message,
                );
                made.await
            };
            made.map(|_| ()).map_err(said)
        };
        if let Err(why) = put_back.await {
            // Never passes with the change in it.
            let fail = |f: OutputFinding| OutputFinding {
                message: format!("{} It could not be put back on {name}: {why}", f.message),
                ..f
            };
            return (refused.into_iter().map(fail).collect(), None);
        }
        let unit = key.card_id.as_ref().map_or("the step", CardId::as_str);
        match self.refuse_once(&key.turn_id, unit, &refused).await {
            Ok(true) => (refused, None),
            // Changed again after it was put back: the card's work and the locked document
            // disagree, and cycling cannot settle it.
            Ok(false) => match key.card_id.as_ref() {
                Some(card_id) => {
                    let code = (self.state.cards.iter().find(|c| &c.id == card_id))
                        .map_or_else(|| card_id.to_string(), |c| c.code.clone());
                    let paths: Vec<String> =
                        refused.iter().filter_map(|f| f.path.clone()).collect();
                    let conflict = locked_conflict_sentence(&code, &paths);
                    let finding = OutputFinding {
                        severity: FindingSeverity::Error,
                        message: conflict.clone(),
                        path: paths.first().cloned(),
                    };
                    (vec![finding], Some(conflict))
                }
                None => (Vec::new(), None),
            },
            Err(err) => {
                tracing::warn!(session = %self.sid, error = %err, "a refusal was not kept");
                (Vec::new(), None)
            }
        }
    }

    /// The step's brief with the documents locked for it named ([`locked_documents_brief`]), at
    /// their paths in the agents' folder (under the documents folder when the session syncs its
    /// documents to the repository), so that its agents neither change one nor ask for a change.
    pub(super) async fn with_locked_documents(
        &self,
        brief: String,
        step: &FlowTurnDef,
        session: Option<&Session>,
    ) -> String {
        let locked = session.and_then(|s| s.protected_documents.as_deref());
        let steps: Vec<FlowTurnDef> = self.state.turns.iter().map(|t| t.step.clone()).collect();
        let mut paths = documents_locked_for(&steps, locked.unwrap_or_default(), &step.id);
        if paths.is_empty() {
            return brief;
        }
        if let Ok(Some((sync, ..))) = self.document_sync().await {
            let place = flow_engine::documents_sync::document_target_path;
            for path in &mut paths {
                *path = place(&sync.settings, path);
            }
        }
        match locked_documents_brief(&paths) {
            Some(line) if brief.trim().is_empty() => line,
            Some(line) => format!("{brief}\n\n{line}"),
            None => brief,
        }
    }

    /// The locked text of `path`: its latest snapshot (`locked`) as the CAS holds it.
    pub(super) async fn locked_bytes(
        &self,
        locked: &[flow_contracts::ProtectedDocumentSnapshot],
        path: &str,
    ) -> Result<Vec<u8>, String> {
        use flow_contracts::AssetStore as _;
        use tokio::io::AsyncReadExt as _;
        let snaps = locked.iter().filter(|s| s.path == path);
        let snap = snaps.max_by_key(|s| s.locked_at_utc_ms);
        let snap = snap.ok_or_else(|| format!("'{path}' is not locked"))?;
        let mut read = self
            .store
            .asset_store()
            .open_read(&snap.content_hash)
            .await
            .map_err(said)?;
        let mut bytes = Vec::new();
        read.read_to_end(&mut bytes).await.map_err(said)?;
        Ok(bytes)
    }

    /// Writes the locked documents just put back onto the session's branch in the documents
    /// folder, whatever its checkout holds (see `DocumentSync::put_back_on_session_branch`).
    pub(super) async fn put_back_on_branch(
        &self,
        storage: &SessionStorage,
        refused: &[OutputFinding],
        unit: &str,
    ) -> Result<(), String> {
        let Some((sync, _, session)) = self.document_sync().await? else {
            return Ok(());
        };
        let paths: Vec<String> = refused.iter().filter_map(|f| f.path.clone()).collect();
        let bindings = session.folder_bindings.unwrap_or_default();
        let (delivery, message) = (
            self.runs.delivery_driver(),
            format!("Documents: put back locked ({unit})"),
        );
        let at = (&self.sid, bindings.as_slice());
        let restored =
            sync.put_back_on_session_branch(storage, &delivery, at, None, &paths, &message);
        restored.await.map(|_| ())
    }

    /// Puts back from the CAS each locked document of the session that `step_id` changed
    /// against its locking step's rule (`refused_protected_edits`); their findings.
    pub(super) async fn put_back_locked(
        &self,
        step_id: &StepId,
        storage: &SessionStorage,
    ) -> Result<Vec<OutputFinding>, String> {
        let locked = self.session().await.map_err(said)?.protected_documents;
        let locked = locked.unwrap_or_default();
        if locked.is_empty() {
            return Ok(Vec::new());
        }
        let hashes = doc_hashes(&storage.read_docs().await?);
        let steps: Vec<FlowTurnDef> = self.state.turns.iter().map(|t| t.step.clone()).collect();
        let refused = refused_protected_edits(&steps, &locked, step_id, &hashes);
        for path in refused.iter().filter_map(|f| f.path.as_ref()) {
            let bytes = self.locked_bytes(&locked, path).await?;
            storage.write_doc(path, &bytes).await?;
        }
        Ok(refused)
    }

    /// Says on the turn why `unit` changed a locked document; `true` the first time this round,
    /// as the turn's stored activity shows (so also after a restart): its output is refused
    /// once.
    pub(super) async fn refuse_once(
        &self,
        turn_id: &TurnId,
        unit: &str,
        refused: &[OutputFinding],
    ) -> Result<bool, DaemonError> {
        let marker = format!("Refused once in round {} ({unit}):", self.state.round);
        let turn = self
            .session()
            .await?
            .turns
            .into_iter()
            .find(|t| &t.id == turn_id);
        let seen = turn.is_some_and(|t| t.activity.iter().any(|a| a.text.starts_with(&marker)));
        let why: Vec<&str> = refused.iter().map(|f| f.message.as_str()).collect();
        let why = why.join(" ");
        let text = if seen {
            format!("{why} It was put back.")
        } else {
            format!("{marker} {why} It was put back, and the output runs again.")
        };
        self.say(turn_id, &text, None, flow_contracts::ActivityLevel::Warning)
            .await?;
        Ok(!seen)
    }

    /// The output contracts of the flow's agents, only those of `step` when given.
    pub(super) async fn agent_contracts(
        &self,
        step: Option<&StepId>,
    ) -> Result<Vec<OutputContract>, String> {
        let root = &self.store.paths().workspace_root;
        let agents = self.runs.agent_contracts(root).await;
        let agents = agents.map_err(|e| format!("The agents could not be read: {e:?}"))?;
        let mut contracts = Vec::new();
        for node in &self.graph.nodes {
            let node_step = node.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref());
            if step.is_some_and(|s| node_step != Some(s)) {
                continue;
            }
            if let NodeKind::Agent {
                agent_id: Some(id), ..
            }
            | NodeKind::Harness {
                agent_id: Some(id), ..
            } = &node.kind
            {
                contracts.extend(agents.get(id).cloned());
            }
        }
        Ok(contracts)
    }

    /// The exact paths the agent nodes of `step` capture: their `output_globs` without a
    /// pattern, safe relative paths only ([`protectable_documents`]).
    pub(super) fn captured_documents(&self, step: &StepId) -> Vec<String> {
        let globs = (self.graph.nodes.iter())
            .filter(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(step))
            .flat_map(|n| match &n.kind {
                NodeKind::Agent { output_globs, .. } | NodeKind::Harness { output_globs, .. } => {
                    output_globs.as_slice()
                }
                NodeKind::Start {}
                | NodeKind::End {}
                | NodeKind::Input { .. }
                | NodeKind::Code { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => &[],
            });
        protectable_documents(&[], globs)
    }

    /// The document sync when the project turns it on (the flow's agents' declared documents
    /// and the spec's), the session's storage and the session.
    pub(super) async fn document_sync(
        &self,
    ) -> Result<Option<(DocumentSync, SessionStorage, Session)>, String> {
        let db = self.store.db();
        let project = db.get_workspace_project().await.map_err(said)?;
        let settings = project.and_then(|p| p.settings).unwrap_or_default();
        let settings = settings.documents().map_err(said)?;
        if !settings.sync_documents_to_repo {
            return Ok(None);
        }
        let session = self.session().await.map_err(said)?;
        let folders = load_probed_project_folders(&self.store, session.project_id.as_ref(), 0);
        let folders = folders.await.map_err(|e| e.0.detail)?;
        let mut contracts = self.agent_contracts(None).await?;
        if let Some((spec, pid)) = session.spec_id.as_ref().zip(session.project_id.as_ref()) {
            let docs = db.spec_session_documents(spec, pid, session.spec_version);
            let expected_files = docs
                .await
                .map_err(said)?
                .into_iter()
                .map(|d| d.path)
                .collect();
            contracts.push(OutputContract::Text { expected_files });
        }
        let storage = SessionStorage::of(self.store.paths(), &self.sid)?;
        let sync = DocumentSync {
            settings,
            folders,
            contracts,
            data_dir: self.runs.data_dir().map(Path::to_path_buf),
        };
        Ok(Some((sync, storage, session)))
    }

    /// Logs a sync failure and says it on `turn_id` (else the active turn), as best it can.
    pub(super) async fn sync_failed(&self, turn_id: Option<&TurnId>, why: &str) {
        let text = format!("The documents were not synced: {why}");
        let Some(turn_id) = turn_id else {
            return self
                .note(flow_contracts::ActivityLevel::Warning, text)
                .await;
        };
        tracing::warn!(session = %self.sid, "{text}");
        if let Err(err) = self
            .push_turn_activity_at(flow_contracts::ActivityLevel::Warning, turn_id, &text)
            .await
        {
            tracing::warn!(session = %self.sid, error = %err, "a note was not kept");
        }
    }

    /// Logs a sync event; one that failed is also said on the turn.
    pub(super) async fn synced(
        &self,
        turn_id: Option<&TurnId>,
        event: SessionEvent,
    ) -> Result<(), String> {
        if let SessionEvent::DocumentsSynced {
            error: Some(why), ..
        } = &event
        {
            self.sync_failed(turn_id, why).await;
        }
        self.event(event, None).await.map_err(said)
    }

    /// Before the session's first step: the declared documents it does not hold yet.
    pub(super) async fn documents_in(&self, turn_id: &TurnId) {
        if !self.state.completed.is_empty() {
            return;
        }
        let copied = async {
            let Some((sync, storage, _)) = self.document_sync().await? else {
                return Ok(());
            };
            match sync.documents_in(&storage).await {
                Some(event) => self.synced(Some(turn_id), event).await,
                None => Ok(()),
            }
        };
        if let Err(why) = copied.await {
            self.sync_failed(Some(turn_id), &why).await;
        }
    }

    /// After a unit passed: the documents its step's agents declare go into the session (a
    /// step that declares none, as a code or QA step, writes none), and so do the files its
    /// nodes capture by an exact path that a step of the flow protects (read from the unit's
    /// `branch`, else the workspace folder), then onto its branch.
    pub(super) async fn documents_out(
        &mut self,
        key: &UnitKey,
        title: &str,
        branch: Option<&crate::appetite_planning::StepBranch>,
    ) {
        let captured = async {
            let step = self.step(&key.turn_id).map_err(said)?;
            let declared = documents_of_record_paths(&self.agent_contracts(Some(&step.id)).await?);
            let captured = self.captured_documents(&step.id);
            let storage = SessionStorage::of(self.store.paths(), &self.sid)?;
            let unit = (&self.sid, &key.turn_id, key.card_id.as_ref());
            let protected: Vec<&String> = (self.state.turns.iter())
                .flat_map(|t| t.step.protected_documents.iter().flatten())
                .collect();
            let files: Vec<&String> = (captured.iter())
                .filter(|p| !declared.contains(p) && protected.contains(p))
                .collect();
            let may = protectable_documents(&declared, files.iter().copied());
            let kept = capture_unit_documents(&self.store, &storage, unit, &may);
            let kept = kept.await.map_err(said)?;
            let root = &self.store.paths().workspace_root;
            let (read, unheld) = capture_protected_files(&storage, files, root, branch).await?;
            for path in unheld {
                let text = format!(
                    "'{path}' could not be locked: Git does not hold it (the folder ignores it), \
                     so it was not taken from the step's branch"
                );
                let level = flow_contracts::ActivityLevel::Warning;
                self.say(&key.turn_id, &text, None, level)
                    .await
                    .map_err(said)?;
            }
            Ok::<_, String>(kept || read)
        };
        match captured.await {
            Ok(true) => {
                if let Err(why) = self.guard_protected(key).await {
                    self.sync_failed(Some(&key.turn_id), &why).await;
                }
                self.commit_documents_out(&key.turn_id, title).await;
            }
            Ok(false) => {}
            Err(why) => self.sync_failed(Some(&key.turn_id), &why).await,
        }
    }

    /// With the project's sync on, commits the session's changed documents of record onto the
    /// session's own branch, never a user branch.
    pub(super) async fn commit_documents_out(&self, turn_id: &TurnId, title: &str) {
        let committed = async {
            let Some((sync, storage, session)) = self.document_sync().await? else {
                return Ok(());
            };
            let bindings = session.folder_bindings.unwrap_or_default();
            let (delivery, message) = (self.runs.delivery_driver(), format!("Documents: {title}"));
            let at = (&self.sid, bindings.as_slice());
            match sync.documents_out(&storage, &delivery, at, &message).await {
                Some(event) => self.synced(Some(turn_id), event).await,
                None => Ok(()),
            }
        };
        if let Err(why) = committed.await {
            self.sync_failed(Some(turn_id), &why).await;
        }
    }

    /// After cards merged: the documents they changed come back (into the spec, if any). A
    /// locked document the cards of `turn_id` (`unit` names them) changed is put back from the
    /// CAS and left out of the spec; its findings are returned the first time this round, to
    /// refuse the cards once.
    pub(super) async fn documents_back(
        &self,
        turn_id: Option<&TurnId>,
        unit: &str,
        commits: &[(PathBuf, String)],
    ) -> Vec<OutputFinding> {
        if commits.is_empty() {
            return Vec::new();
        }
        let mut refused = Vec::new();
        let back = async {
            let Some((sync, storage, session)) = self.document_sync().await? else {
                return Ok(());
            };
            let step = turn_id.map(|t| self.step(t)).transpose().map_err(said)?;
            let db = self.store.db();
            let spec = session.spec_id.as_ref().zip(session.project_id.as_ref());
            let bindings = session.folder_bindings.clone().unwrap_or_default();
            let delivery = self.runs.delivery_driver();
            for (repo, commit) in commits {
                let Some((event, mut changed)) = sync.documents_back(&storage, repo, commit).await
                else {
                    continue;
                };
                self.synced(None, event).await?;
                if let Some(step) = &step {
                    let put_back = self.put_back_locked(&step.id, &storage).await?;
                    let back = |p: &String| put_back.iter().any(|f| f.path.as_ref() == Some(p));
                    changed.retain(|(path, _)| !back(path));
                    let paths: Vec<String> =
                        (put_back.iter()).filter_map(|f| f.path.clone()).collect();
                    if !paths.is_empty() {
                        let at = (&self.sid, bindings.as_slice());
                        let message = format!("Documents: put back locked ({unit})");
                        let restored = sync.put_back_on_session_branch(
                            &storage,
                            &delivery,
                            at,
                            Some(repo),
                            &paths,
                            &message,
                        );
                        restored.await?;
                    }
                    refused.extend(put_back);
                }
                let Some((spec, pid)) = spec else {
                    continue;
                };
                let revised = db.revise_spec_documents(spec, pid, &changed, self.sid.as_str());
                if let Some(version) = revised.await.map_err(said)? {
                    let pinned = self.edit(|s| s.spec_version = Some(version)).await;
                    pinned.map_err(said)?;
                }
            }
            Ok::<_, String>(())
        };
        if let Err(why) = back.await {
            self.sync_failed(turn_id, &why).await;
        }
        let first = match turn_id.filter(|_| !refused.is_empty()) {
            Some(turn_id) => self.refuse_once(turn_id, unit, &refused).await,
            None => Ok(false),
        };
        match first {
            Ok(true) => refused,
            Ok(false) => Vec::new(),
            Err(err) => {
                self.sync_failed(turn_id, &err.to_string()).await;
                Vec::new()
            }
        }
    }
}

/// The content hash of each document, by its path.
pub(super) fn doc_hashes(docs: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Blake3Hash> {
    (docs.iter())
        .map(|(path, bytes)| (path.clone(), hash_of(bytes)))
        .collect()
}

pub(super) fn hash_of(bytes: &[u8]) -> Blake3Hash {
    Blake3Hash::new(blake3::hash(bytes).to_hex().to_string())
}

/// The question a check asks the person when it rejected the work of `step` (of `turn_id`)
/// twice for the same reason while the step follows a locked spec: unlock it or accept the work,
/// with the findings as its reason ([`CheckEffect::AskLockedSpec`]). From the checker `checker`.
fn locked_spec_question(
    session: &Session,
    turn_id: &TurnId,
    step: &FlowTurnDef,
    checker: NodeId,
    findings: &str,
) -> flow_contracts::UserQuestion {
    use flow_engine::session_engine::spec_check::{
        ACCEPT_THE_WORK, LOCKED_SPEC_ASKING, UNLOCK_THE_SPEC,
    };
    let now = now_utc_ms();
    // A key quoted in the findings is masked here: the question is asked all the same.
    let clip = |text: String| -> String {
        let max = flow_contracts::QUESTION_TEXT_MAX_CHARS as usize;
        let masked = flow_engine::secret_mask::mask_secrets(&text).into_owned();
        masked.chars().take(max).collect()
    };
    let prompt_text = format!(
        "The check of step '{}' rejected the work twice for the same reason, and the spec the \
         step follows is locked. What should happen?",
        step.title
    );
    let rationale = clip(format!(
        "Both times it found: {findings}. Unlock the spec lets the step change it and try again; \
         Accept the work goes on without a passing check."
    ));
    let asking = format!("{LOCKED_SPEC_ASKING}{turn_id}:{now}");
    let dedup_key =
        flow_engine::question_rules::question_dedup_key(turn_id.as_str(), &checker, &asking);
    flow_contracts::UserQuestion {
        id: flow_contracts::QuestionId(flow_contracts::generate_prefixed_ulid(
            flow_contracts::QUESTION_ID_PREFIX,
        )),
        session_id: session.id.clone(),
        turn_id: turn_id.clone(),
        card_id: None,
        node_id: checker,
        invocation_id: asking,
        round_number: 1,
        dedup_key,
        prompt_text: clip(prompt_text),
        rationale,
        choices: vec![UNLOCK_THE_SPEC.to_owned(), ACCEPT_THE_WORK.to_owned()],
        default_answer: ACCEPT_THE_WORK.to_owned(),
        asked_at_utc_ms: now,
        answer: None,
        answer_mode: None,
        answered_by: None,
        answer_reason: None,
        attribution: None,
        answered_at_utc_ms: None,
        ask_more: None,
    }
}

/// What the store holds of a turn's step check in the current round: its checks (the
/// `SpecChecked` events since the round started) and the person's answers to its escalations,
/// each with its time.
pub(crate) struct StoredCheck {
    pub attempts: Vec<SpecCheckAttempt>,
    pub answers: Vec<GateDecisionRecord>,
    /// When a check of this round last could not run (its `TurnHeld`).
    pub not_run_at: Option<i64>,
    /// When a check of this round last asked the person about its step's locked spec (its
    /// `TurnHeld`, [`LOCKED_SPEC_ASKED`]).
    pub locked_asked_at: Option<i64>,
}

impl StoredCheck {
    pub(crate) async fn read(
        db: &WorkspaceDb,
        sid: &SessionId,
        turn_id: &TurnId,
        round: u32,
    ) -> Result<Self, DaemonError> {
        let filter = EventFilter {
            session_id: Some(sid.clone()),
            run_id: None,
        };
        let (mut attempts, mut since, mut now, mut not_run_at) = (Vec::new(), 0, 0, None);
        let mut locked_asked_at = None;
        for stored in db.event_store().replay(&filter, 0, u32::MAX).await? {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            if let SessionEvent::RoundStarted { round: started } = event {
                now = started;
                if started == round {
                    (attempts, since, not_run_at) = (Vec::new(), stored.ts_utc_ms, None);
                    locked_asked_at = None;
                }
            } else if let SessionEvent::SpecChecked {
                turn_id: of,
                attempt,
                ..
            } = &event
                && of == turn_id
                && now == round
            {
                attempts.push(attempt.clone());
            } else if let SessionEvent::TurnHeld {
                turn_id: Some(of),
                reason: Some(reason),
            } = &event
                && of == turn_id
                && now == round
                && reason.starts_with(CHECK_NOT_RUN)
            {
                not_run_at = Some(stored.ts_utc_ms);
            } else if let SessionEvent::TurnHeld {
                turn_id: Some(of),
                reason: Some(reason),
            } = &event
                && of == turn_id
                && now == round
                && reason.starts_with(LOCKED_SPEC_ASKED)
            {
                locked_asked_at = Some(stored.ts_utc_ms);
            }
        }
        let answers = db.check_answers(sid, turn_id).await?.into_iter();
        let answers = answers.filter(|a| a.decided_at_utc_ms >= since).collect();
        Ok(Self {
            attempts,
            answers,
            not_run_at,
            locked_asked_at,
        })
    }

    /// A check that could not run waits since the last stored attempt (or there is none).
    pub(crate) fn not_run_waits(&self) -> bool {
        self.not_run_at.is_some_and(|at| {
            (self.attempts.last()).is_none_or(|last| !last.passed && at >= last.checked_at_utc_ms)
        })
    }

    /// Where the check stands (`resume_phase`): a "go on anyway" this round let it through; the
    /// last "revise" restarts the writers only when it came after the last check, or after a
    /// check that could not run.
    pub(crate) fn phase(&self, step: &FlowTurnDef) -> CheckPhase {
        let unchecked = (self.answers.iter()).any(|a| a.decision == GateDecision::Approve);
        let revised = (self.answers.iter().rev())
            .find(|a| matches!(a.decision, GateDecision::SendBack { .. }))
            .map(|a| a.decided_at_utc_ms);
        let phase = resume_phase(step, &self.attempts, unchecked, revised, self.not_run_at);
        // A check that asked about its locked spec waits for the person until they answer;
        // a revise then starts the step's checks again.
        let last = self.attempts.last().filter(|l| !l.passed);
        let asked =
            (self.locked_asked_at).filter(|at| last.is_some_and(|l| *at >= l.checked_at_utc_ms));
        match (asked, last) {
            (Some(_), Some(_)) if unchecked => CheckPhase::Unchecked,
            (Some(at), Some(_)) if revised.is_some_and(|r| r > at) => CheckPhase::START,
            (Some(_), Some(last)) => CheckPhase::NeedsYou {
                attempt: last.attempt,
            },
            (None, _) | (_, None) => phase,
        }
    }

    /// What the writers revise after a failed check: the comment of a "revise" given after
    /// it, else its findings.
    pub(crate) fn revision(&self) -> Option<String> {
        let last = self.attempts.last().filter(|a| !a.passed)?;
        let answered = self.answers.iter().rev().find_map(|a| match &a.decision {
            GateDecision::SendBack { note } if a.decided_at_utc_ms > last.checked_at_utc_ms => {
                Some(note.clone())
            }
            GateDecision::SendBack { .. }
            | GateDecision::Approve
            | GateDecision::Select { .. }
            | GateDecision::Stop => None,
        });
        Some(answered.unwrap_or_else(|| findings_note(last)))
    }
}

/// A failed check's findings as a revision request.
pub(crate) fn findings_note(check: &SpecCheckAttempt) -> String {
    findings_comment("The check of your output failed.", check)
}

pub(super) fn said(err: impl std::fmt::Display) -> String {
    err.to_string()
}

/// Puts a unit's `Document` artifacts at the `declared` paths into the session's documents;
/// `true` when any.
pub(super) async fn capture_unit_documents(
    store: &WorkspaceStore,
    storage: &SessionStorage,
    (sid, turn_id, card_id): (&SessionId, &TurnId, Option<&CardId>),
    declared: &[String],
) -> Result<bool, DaemonError> {
    use flow_contracts::AssetStore as _;
    use tokio::io::AsyncReadExt as _;
    if declared.is_empty() {
        return Ok(false);
    }
    let db = store.db();
    let filter = ArtifactFilter {
        session_id: Some(sid.clone()),
        turn_id: Some(turn_id.clone()),
        card_id: card_id.cloned(),
        artifact_type: Some(flow_contracts::ArtifactType::Document),
        ..ArtifactFilter::default()
    };
    let latest: BTreeMap<String, String> = (db.list_artifacts(&filter).await?.into_iter())
        .filter(|a| declared.contains(&a.relative_path))
        .map(|a| (a.relative_path, a.id))
        .collect();
    for id in latest.values() {
        let Some(found) = db.get_artifact(id).await? else {
            continue;
        };
        let (mut bytes, hash) = (found.content_text.into_bytes(), &found.record.blake3_hash);
        if found.offloaded {
            let mut file = store.asset_store().open_read(hash).await?;
            bytes.clear();
            let read = file.read_to_end(&mut bytes).await;
            read.map_err(|e| DaemonError::Internal(e.to_string()))?;
        }
        let kept = storage.write_doc(&found.record.relative_path, &bytes).await;
        kept.map_err(DaemonError::Unprocessable)?;
    }
    Ok(!latest.is_empty())
}

/// The largest captured file taken into the session's documents, as for a declared one.
pub(super) const MAX_CAPTURED_DOCUMENT_BYTES: u64 = 1024 * 1024;

/// Puts the files a unit's nodes captured at `paths` (exact safe paths, as
/// [`protectable_documents`] gives them) into the session's documents, read from the unit's
/// `branch` (its bytes untouched), else from the workspace folder `root` (never through a link);
/// only a plain file of at most 1 MiB; `true` when any, then the paths not on the branch as Git
/// ignores them there (which cannot be locked). A file that is not there is skipped.
pub(super) async fn capture_protected_files(
    storage: &SessionStorage,
    paths: Vec<&String>,
    root: &Path,
    branch: Option<&crate::appetite_planning::StepBranch>,
) -> Result<(bool, Vec<String>), String> {
    let (mut kept, mut unheld) = (false, Vec::new());
    for path in paths {
        let bytes = match branch {
            Some((repo, name, _)) => {
                let read = read_branch_file(repo, name, path, MAX_CAPTURED_DOCUMENT_BYTES).await;
                let ignored = ["check-ignore", "-q", "--no-index", "--", path.as_str()];
                if read.is_none() && git_text(repo, &ignored).await.is_ok() {
                    unheld.push(path.clone());
                }
                read
            }
            None => match crate::session_storage::checked(root, path).await {
                Ok(at)
                    if tokio::fs::symlink_metadata(&at)
                        .await
                        .is_ok_and(|m| m.is_file() && m.len() <= MAX_CAPTURED_DOCUMENT_BYTES) =>
                {
                    tokio::fs::read(&at).await.ok()
                }
                Ok(_) | Err(_) => None,
            },
        };
        let Some(bytes) = bytes else {
            continue;
        };
        storage.write_doc(path, &bytes).await?;
        kept = true;
    }
    Ok((kept, unheld))
}

pub(super) struct SessionQuestionRuns {
    pub(super) pending_by_run: BTreeSet<(TurnId, Option<CardId>, RunId)>,
    pub(super) pending_orphans: Vec<(TurnId, Option<CardId>, i64)>,
    pub(super) run_starts: HashMap<RunId, i64>,
    pub(super) ever_asked_runs: BTreeSet<RunId>,
}

impl SessionQuestionRuns {
    pub(super) fn has_pending(
        &self,
        turn_id: &TurnId,
        card_id: Option<&CardId>,
        run_id: &RunId,
    ) -> bool {
        if self
            .pending_by_run
            .contains(&(turn_id.clone(), card_id.cloned(), run_id.clone()))
        {
            return true;
        }
        let Some(&started_at) = self.run_starts.get(run_id) else {
            return false;
        };
        self.pending_orphans.iter().any(|(t, c, asked_at)| {
            t == turn_id && c.as_ref() == card_id && *asked_at >= started_at
        })
    }

    pub(super) fn ever_asked(&self, run_id: &RunId) -> bool {
        self.ever_asked_runs.contains(run_id)
    }
}

pub(super) async fn session_question_runs(
    db: &WorkspaceDb,
    sid: &SessionId,
) -> Result<SessionQuestionRuns, DaemonError> {
    type Row5 = (String, Option<String>, Option<String>, bool, i64);
    let rows: Vec<Row5> = sqlx::query_as(
        "SELECT uq.turn_id, uq.card_id, i.run_id, uq.answered_by IS NULL, uq.asked_at_utc_ms
         FROM user_questions uq
         LEFT JOIN invocations i ON i.id = uq.invocation_id
         WHERE uq.session_id = ?1",
    )
    .bind(sid.as_str())
    .fetch_all(db.pool())
    .await?;
    let mut out = SessionQuestionRuns {
        pending_by_run: BTreeSet::new(),
        pending_orphans: Vec::new(),
        run_starts: HashMap::new(),
        ever_asked_runs: BTreeSet::new(),
    };
    for (turn_raw, card_raw, run_raw, is_pending, asked_at) in rows {
        let (turn_id, card_id) = (TurnId(turn_raw), card_raw.map(CardId));
        match run_raw.map(RunId::new) {
            Some(run_id) => {
                out.ever_asked_runs.insert(run_id.clone());
                if is_pending {
                    out.pending_by_run.insert((turn_id, card_id, run_id));
                }
            }
            None if is_pending => {
                out.pending_orphans.push((turn_id, card_id, asked_at));
            }
            None => {}
        }
    }
    // A run that asked for a picture asked as one that asked a question does.
    let pictures: Vec<(String, Option<String>, String, bool)> = sqlx::query_as(
        "SELECT turn_id, card_id, run_id, state = 'pending' FROM picture_requests
         WHERE session_id = ?1",
    )
    .bind(sid.as_str())
    .fetch_all(db.pool())
    .await?;
    for (turn_raw, card_raw, run_raw, is_pending) in pictures {
        let run_id = RunId::new(run_raw);
        out.ever_asked_runs.insert(run_id.clone());
        if is_pending {
            let slot = (TurnId(turn_raw), card_raw.map(CardId));
            out.pending_by_run.insert((slot.0, slot.1, run_id));
        }
    }
    if !out.pending_orphans.is_empty() {
        let starts: Vec<(String, i64)> = sqlx::query_as("SELECT id, started_at_ms FROM runs")
            .fetch_all(db.pool())
            .await?;
        for (id, started) in starts {
            out.run_starts.insert(RunId::new(id), started);
        }
    }
    Ok(out)
}

/// The nodes of the unit's run `run_id` that asked the person (a question or a picture), so the
/// run ended as one that asked. An asking the person already answered while the run was still
/// finishing counts too: the unit then waits as asked, and the answer lets it go on at once.
pub(super) async fn run_asking_nodes(
    db: &WorkspaceDb,
    sid: &SessionId,
    turn_id: &TurnId,
    card_id: Option<&CardId>,
    run_id: &RunId,
) -> Result<Vec<NodeId>, DaemonError> {
    let nodes: Vec<String> = sqlx::query_scalar(
        "SELECT uq.node_id
         FROM user_questions uq
         LEFT JOIN invocations i ON i.id = uq.invocation_id
         LEFT JOIN runs r ON r.id = ?2
         WHERE uq.session_id = ?1
           AND uq.turn_id = ?3
           AND ((?4 IS NULL AND uq.card_id IS NULL) OR uq.card_id = ?4)
           AND (
               i.run_id = ?2
               OR (uq.answered_by IS NULL AND i.id IS NULL AND r.id IS NOT NULL
                   AND uq.asked_at_utc_ms >= r.started_at_ms)
           )
         ORDER BY uq.seq ASC",
    )
    .bind(sid.as_str())
    .bind(run_id.as_str())
    .bind(turn_id.as_str())
    .bind(card_id.map(CardId::as_str))
    .fetch_all(db.pool())
    .await?;
    // And the nodes of the run that asked for a picture, handed in since or not.
    let pictures: Vec<String> = sqlx::query_scalar(
        "SELECT node_id FROM picture_requests
         WHERE session_id = ?1 AND run_id = ?2 AND turn_id = ?3
           AND ((?4 IS NULL AND card_id IS NULL) OR card_id = ?4)
         ORDER BY asked_at_utc_ms ASC, rowid ASC",
    )
    .bind(sid.as_str())
    .bind(run_id.as_str())
    .bind(turn_id.as_str())
    .bind(card_id.map(CardId::as_str))
    .fetch_all(db.pool())
    .await?;
    Ok(nodes.into_iter().chain(pictures).map(NodeId).collect())
}

/// The pictures the person handed in for the unit of `key` (its step, and the card it works
/// on), by the node that asked for each.
pub(super) async fn handed_in_pictures(
    db: &WorkspaceDb,
    sid: &SessionId,
    key: &UnitKey,
    card_id: Option<&CardId>,
) -> Result<BTreeMap<NodeId, Vec<PictureRequest>>, DaemonError> {
    let mut by_node: BTreeMap<NodeId, Vec<PictureRequest>> = BTreeMap::new();
    for request in db.list_session_picture_requests(sid).await? {
        let fulfilled = matches!(request.state, PictureRequestState::Fulfilled { .. });
        if fulfilled && request.turn_id == key.turn_id && request.card_id.as_ref() == card_id {
            by_node
                .entry(request.node_id.clone())
                .or_default()
                .push(request);
        }
    }
    Ok(by_node)
}

/// Collects the latest hidden-ref commit (`refs/flows/<run_id>/<node_id>/{ask,iter,submit}_<n>`)
/// of each graph node produced during an asking run so [`move_unit_branch`] can preserve pre-ask
/// files on the unit's branch and card worktree; in another folder (`folder`, its id) the refs of
/// its nodes there, `<node_id>@<folder id>`.
pub(super) async fn asking_run_snapshots(
    repo: &Path,
    run_id: &RunId,
    graph: &FlowGraph,
    folder: Option<&str>,
) -> Vec<RunResultBranch> {
    let prefix = format!("refs/flows/{run_id}/");
    let Ok(raw) = git_text(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname)\t%(objectname)",
            &prefix,
        ],
    )
    .await
    else {
        return Vec::new();
    };
    let mut best: BTreeMap<NodeId, ((u32, u8), String)> = BTreeMap::new();
    for line in raw.lines() {
        let Some((refname, sha)) = line.split_once('\t') else {
            continue;
        };
        let Some(rest) = refname.strip_prefix(&prefix) else {
            continue;
        };
        let Some((node_raw, tag)) = rest.rsplit_once('/') else {
            continue;
        };
        let node_raw = match folder {
            Some(id) => match node_raw.strip_suffix(id).and_then(|n| n.strip_suffix('@')) {
                Some(node) => node,
                None => continue,
            },
            None => node_raw,
        };
        let rank = if let Some(n) = tag.strip_prefix("ask_").and_then(|s| s.parse::<u32>().ok()) {
            Some((n, 3u8))
        } else if let Some(n) = tag
            .strip_prefix("iter_")
            .and_then(|s| s.parse::<u32>().ok())
        {
            Some((n, 2u8))
        } else {
            tag.strip_prefix("submit_")
                .and_then(|s| s.parse::<u32>().ok())
                .map(|n| (n, 1u8))
        };
        let Some(rank) = rank else {
            continue;
        };
        let node_id = NodeId::new(node_raw);
        if !graph.nodes.iter().any(|n| n.id == node_id) {
            continue;
        }
        let replace = best
            .get(&node_id)
            .is_none_or(|(prev_rank, _)| rank >= *prev_rank);
        if replace {
            best.insert(node_id, (rank, sha.trim().to_owned()));
        }
    }
    best.into_iter()
        .map(|(node_id, (_, commit))| RunResultBranch {
            node_id,
            branch: String::new(),
            commit,
            folder_id: folder.map(str::to_owned),
        })
        .collect()
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    /// A step whose agents declare no document (a code or QA step) writes none into the
    /// session, even through `save_artifact`; a Text step writes only what it declares.
    #[tokio::test]
    async fn only_declared_documents_reach_the_session() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::TempDir::new()?;
        let ws = tokio::fs::canonicalize(tmp.path()).await?;
        let stores = crate::workspace_stores::WorkspaceStores::new();
        let (store, _run) = stores.open_for_run(&ws, RunId::from("run_cap")).await?;
        let (sid, turn) = (SessionId::new("ses_cap"), TurnId::new("trn_cap"));
        for path in ["spec.md", "other.md"] {
            let record = flow_contracts::ArtifactRecord {
                id: format!("art_{}", path.len()),
                session_id: sid.clone(),
                turn_id: turn.clone(),
                card_id: None,
                chat_id: None,
                invocation_id: None,
                producer: "node".to_owned(),
                iteration: 0,
                name: path.to_owned(),
                relative_path: path.to_owned(),
                artifact_type: flow_contracts::ArtifactType::Document,
                mime: "text/markdown".to_owned(),
                blake3_hash: Blake3Hash::new(String::new()),
                size_bytes: 0,
                created_at_utc_ms: 1,
            };
            let assets = &store.paths().assets;
            store
                .db()
                .store_text_with_64k_offload(assets, record, path)
                .await?;
        }
        let storage = SessionStorage::of(store.paths(), &sid)?;
        let unit = (&sid, &turn, None);
        assert!(!capture_unit_documents(&store, &storage, unit, &[]).await?);
        assert!(storage.read_docs().await?.is_empty());
        let declared = ["spec.md".to_owned()];
        assert!(capture_unit_documents(&store, &storage, unit, &declared).await?);
        let docs = storage.read_docs().await?;
        assert_eq!(docs.keys().collect::<Vec<_>>(), ["spec.md"]);
        Ok(())
    }
}
