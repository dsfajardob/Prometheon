//! Session driver `run_lifecycle` domain submodule.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::Arc,
};

use flow_contracts::{
    AgentId, ArtifactFilter, AssetKind, Blake3Hash, BoardColumn, CardExecutionState as Cp, CardId,
    CardKind, CardMoveReason, ContractError, DeliveryDriver, EventFilter, EventPayload, EventStore,
    FLOW_INPUT_SOURCE, FindingSeverity, FlowGateRole, FlowGraph, FlowTurnDef, FlowValue,
    FolderAccessMode, GateKind, LinkedFolder, NodeId, NodeKind, NodeRunStatus, OutputCheckContext,
    OutputCheckResult, OutputContract, OutputEvidence, OutputFinding, OutputKind,
    OutputValidationRecord, PortId, RunDetailsResponse, RunEvent, RunId, RunKeyScope, RunStatus,
    Session, SessionAssetRecord, SessionCard, SessionCheckpoint, SessionEvent, SessionTimelineSpan,
    StepId, StoredEvent, TimelineSpanKind, TokenUsage, TurnId, TurnOutputRecord, card_branch_name,
    documents_of_record_paths, generate_prefixed_ulid, now_utc_ms, session_branch_name,
    session_runtime::GateDecision,
};
use flow_contracts::{ContextNodeValue, StepInputDef};
use flow_engine::{
    coordinator::continuations_restarting_with_loop,
    flow_context::context_snapshot,
    output_check_for, review_feeders,
    session_engine::{
        advice::advisers,
        card_loop::{
            LoopOutcome, card_loop, loop_outcome, once_without_checker, round_move, start_move,
        },
        cards::Mover,
        custom_turns::{missing_fields, step_brief, step_input},
        routing::{card_run_graph, checks_owners, merge_round_team, route_of},
        slice_compiler::{EntryInputs, compile_turn_slice, external_talk_peers},
        state::{EngineCard, EngineEvent, PlannedTurn, UnitKey, UnitPhase, read_verdict},
    },
};
use futures_util::future::BoxFuture;
use tokio::sync::broadcast;

use crate::{
    agent_executor::SessionRunContext,
    breakpoints_routes::{HoldUnit, SessionBreakpoints, hold_attempt},
    db::WorkspaceDb,
    definitions::ensure_no_secret,
    error::DaemonError,
    recovery,
    round_outputs::load_checked_round_samples,
    run_manager::{PickUp, RunLaunch, RunManager},
    session_storage::SessionStorage,
    sessions_routes::load_probed_project_folders,
    trial_runs::{extract_value_and_cards, step_value},
};

use super::{
    CardRun, CardStart, Driver, MAX_REASON_CHARS, Moved, RunResult, SwapsFirst, UnitBranch,
    UnitBranches, UnitSlot,
    cards::{SECRET_FINDING_REPLACEMENT, moved_or_gone, not_passed, start_count},
    delivery::session_folders,
    git_merge::{follow_branch_bases, git_text, move_unit_branch, record_folder_commits, unit_git},
    pass::stored_reason,
    spec_check::{asking_run_snapshots, handed_in_pictures, run_pending_question_nodes},
};

/// Borrowed per-unit launch metadata shared across `start_run` phase helpers.
struct StartUnitInputs<'a> {
    key: &'a UnitKey,
    step: &'a FlowTurnDef,
    session: Option<&'a Session>,
    slot: &'a UnitSlot,
    attempt: &'a SessionCheckpoint,
    checkpoints: &'a [SessionCheckpoint],
}

/// Borrowed step metadata shared across `finish_run` phase helpers.
struct FinishStepMeta<'a> {
    key: &'a UnitKey,
    step: &'a FlowTurnDef,
    kind: OutputKind,
    is_integration: bool,
    unit_card_id: Option<&'a CardId>,
    contracts: &'a BTreeMap<AgentId, OutputContract>,
}

struct FinishBranchInfo<'a> {
    attempt: NonZeroU32,
    step_branch: Option<&'a (PathBuf, String, String)>,
    card_worktree: Option<&'a Path>,
    committed: bool,
}

struct EvaluatedStep {
    node_id: NodeId,
    value: Option<FlowValue>,
    found: OutputCheckResult,
    verdict: Option<bool>,
    attempt: NonZeroU32,
    ended: Option<(u32, LoopOutcome)>,
}

/// Tri-state result of taking a unit's recorded branch entry out of `Driver::branches`.
enum UnitBranchSlot {
    /// No entry was tracked for the unit (e.g. lost across a daemon restart).
    Untracked,
    /// Tracked, and the unit did not run on a Git branch.
    None,
    /// Tracked with an attached Git branch.
    Attached(UnitBranch),
}

impl UnitBranchSlot {
    fn take(branches: &mut BTreeMap<UnitKey, Option<UnitBranch>>, key: &UnitKey) -> Self {
        match branches.remove(key) {
            None => Self::Untracked,
            Some(None) => Self::None,
            Some(Some(branch)) => Self::Attached(branch),
        }
    }

    fn as_ref(&self) -> Option<&UnitBranch> {
        match self {
            Self::Attached(branch) => Some(branch),
            Self::Untracked | Self::None => None,
        }
    }
}

impl Driver {
    /// [`Self::start_run`], built and boxed in its own frame: the start of a run is on the
    /// driver's deepest call chain (a route's take back, requeue, reopen, `exec`, start of a run)
    /// and its caller keeps only a pointer (a debug build keeps every future it builds in its
    /// frame).
    pub(super) fn start_run_boxed(
        &mut self,
        key: UnitKey,
        repair: Option<String>,
    ) -> BoxFuture<'_, Result<(), DaemonError>> {
        Box::pin(self.start_run(key, repair))
    }

    /// [`Self::swaps_first`], built and boxed in its own frame, as [`Self::start_run_boxed`].
    pub(super) fn swaps_first_boxed<'a>(
        &'a mut self,
        key: &'a UnitKey,
        step: &'a FlowTurnDef,
        repair: Option<&'a str>,
        session: &'a mut Option<Session>,
        card: &'a mut Option<SessionCard>,
    ) -> BoxFuture<'a, Result<SwapsFirst, DaemonError>> {
        Box::pin(self.swaps_first(key, step, repair, session, card))
    }

    /// The card's pending candidate swaps, taken before its run starts: `Ended` when they end
    /// the attempt (refused, or the picked file is the card's whole work), else `Run`, with the
    /// unit's branches when a swap put a file in the card's worktree for its CLI; the session
    /// and the card are then read again as the swaps left them.
    pub(super) async fn swaps_first(
        &mut self,
        key: &UnitKey,
        step: &FlowTurnDef,
        repair: Option<&str>,
        session: &mut Option<Session>,
        card: &mut Option<SessionCard>,
    ) -> Result<SwapsFirst, DaemonError> {
        use crate::candidate_swaps_db::{CandidateSwapOutcome, run_pending_candidate_swaps};
        let (Some(sess), Some(card_ref)) = (session.as_ref(), card.as_ref()) else {
            return Ok(SwapsFirst::Run(None));
        };
        let unit_card_id = self.unit_card_id(key);
        let db = self.store.db();
        // A swap is taken by the card's unit of the step that made the file only (the one a
        // pick runs again); the card's other steps leave it waiting.
        let mut swaps = Vec::new();
        for swap in db
            .list_pending_candidate_swaps(&self.sid, &card_ref.id)
            .await?
        {
            let made_in = db.get_catalog_asset(&swap.asset_id).await?;
            if made_in.is_none_or(|(a, _)| a.turn_id.is_none_or(|t| t == key.turn_id)) {
                swaps.push(swap);
            }
        }
        if swaps.is_empty() {
            return Ok(SwapsFirst::Run(None));
        }
        let prose = self.feedback(key).is_some_and(|n| !n.trim().is_empty())
            || repair.is_some_and(|r| !r.trim().is_empty());
        let mut ensured = Box::pin(self.branch_base(&key.turn_id, sess, Some(card_ref))).await;
        let applied = match &mut ensured {
            Ok((ub, others)) => {
                let res = Box::pin(run_pending_candidate_swaps(
                    (&self.store, &self.runs),
                    (sess, &key.turn_id, card_ref),
                    &swaps,
                    prose,
                ))
                .await
                .map_err(|e| e.to_string());
                // A swap commits on the card's branch of the picked file's folder, which may be
                // any writable Git folder: every folder's base moves to its head.
                if res.is_ok() {
                    let heads: Vec<(PathBuf, String)> = (ub.iter().chain(others.iter()))
                        .map(|b| (b.repo.clone(), format!("refs/heads/{}^{{commit}}", b.name)))
                        .collect();
                    let mut moved = Vec::with_capacity(heads.len());
                    for (repo, head) in &heads {
                        moved.push(git_text(repo, &["rev-parse", "--verify", head]).await.ok());
                    }
                    let branches = ub.iter_mut().chain(others.iter_mut());
                    for (b, sha) in branches.zip(moved) {
                        if let Some(sha) = sha {
                            b.base = sha;
                        }
                    }
                }
                res
            }
            Err(reason) => Err(reason.clone()),
        };
        let last_file = match applied {
            Err(reason) => {
                let key = key.clone();
                self.running.spawn(async move { (key, Err(reason)) });
                return Ok(SwapsFirst::Ended);
            }
            Ok(CandidateSwapOutcome::None) => return Ok(SwapsFirst::Run(None)),
            Ok(CandidateSwapOutcome::MaterializedForCli) => {
                *session = self.store.db().get_session(&self.sid, None).await?;
                *card = (session.as_ref()).and_then(|s| {
                    (s.cards.iter())
                        .find(|c| Some(&c.id) == unit_card_id.as_ref())
                        .cloned()
                });
                return Ok(SwapsFirst::Run(Some(ensured)));
            }
            Ok(CandidateSwapOutcome::CompleteWithoutCli(last_file)) => last_file,
        };
        let kind = step.output_kind.unwrap_or(OutputKind::Any);
        if let Some((ref prod, ref fh)) = last_file
            && kind == OutputKind::Asset
        {
            let port = PortId::from(flow_contracts::ports::HARNESS_OUT_ASSET);
            self.entry
                .insert((prod.clone(), port), FlowValue::Asset(fh.clone()));
        }
        self.apply(EngineEvent::RunFinished { key: key.clone() })?;
        let is_int = self.state.integration_turn.as_ref() == Some(&key.turn_id);
        let mut rec = OutputValidationRecord {
            expected_kind: kind,
            delivered_kind: Some(kind),
            passed: true,
            errors: Vec::new(),
            attempt: NonZeroU32::MIN,
        };
        if kind != OutputKind::Verdict && !is_int {
            let ev = EngineEvent::OutputChecked {
                key: key.clone(),
                record: rec.clone(),
            };
            let checked = [ev];
            let merged = Box::pin(self.merge_done_cards(&key.turn_id, &checked));
            let refused = merged.await?;
            if !refused.is_empty() {
                (rec.passed, rec.errors) = (false, refused);
            }
        }
        let (passed, errors) = (rec.passed, rec.errors.clone());
        self.apply(EngineEvent::OutputChecked {
            key: key.clone(),
            record: rec.clone(),
        })?;
        self.records.entry(key.clone()).or_default().push(rec);
        let cp = if passed { Cp::Succeeded } else { Cp::Failed };
        Box::pin(self.checkpoint(key, cp, None)).await?;
        if passed {
            Box::pin(self.end_card_loop(key, None)).await?;
        } else {
            Box::pin(self.card_failed(key, None, true)).await?;
        }
        let node_id = last_file.map_or_else(|| NodeId::from(step.id.as_str()), |(n, _)| n);
        let ev = SessionEvent::OutputChecked {
            turn_id: key.turn_id.clone(),
            node_id,
            result: OutputCheckResult { findings: errors },
        };
        let scope = (None, None, unit_card_id.as_ref());
        Box::pin(self.scoped(scope, ev)).await?;
        Ok(SwapsFirst::Ended)
    }

    /// Compiles the unit's step slice and starts it as a run with the session's brief, the
    /// unit's card and any repair asked for; a slice that does not compile or start ends the
    /// attempt at once with the reason.
    pub(super) async fn start_run(
        &mut self,
        key: UnitKey,
        repair: Option<String>,
    ) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        self.documents_in(&key.turn_id).await;
        let mut session = self.store.db().get_session(&self.sid, None).await?;
        let (asked, cards) = session
            .as_ref()
            .map_or(("", &[][..]), |s| (s.brief.as_str(), s.cards.as_slice()));
        // The step takes of what the session was asked only what it asks for.
        let (brief, asked_missing) = (
            step_brief(&step, asked),
            asked_missing(&step, asked.to_owned()),
        );
        let unit_card_id = self.unit_card_id(&key);
        let mut card = cards
            .iter()
            .find(|c| Some(&c.id) == unit_card_id.as_ref())
            .cloned();
        let first = self.swaps_first_boxed(&key, &step, repair.as_deref(), &mut session, &mut card);
        let pre_branch = match first.await? {
            SwapsFirst::Ended => return Ok(()),
            SwapsFirst::Run(made) => made,
        };
        let slot = (key.turn_id.clone(), key.card_id.clone());
        let checkpoints = self.store.db().list_checkpoints(&self.sid).await?;
        let attempt = self.attempt_record(&key, Cp::Running, None, None);
        let inputs = StartUnitInputs {
            key: &key,
            step: &step,
            session: session.as_ref(),
            slot: &slot,
            attempt: &attempt,
            checkpoints: &checkpoints,
        };
        let (context, branch, others) = self
            .prepare_run_context(
                &inputs,
                card,
                brief,
                repair,
                unit_card_id.as_ref(),
                pre_branch,
            )
            .await?;

        let compiled = self
            .compile_unit_slice(&step, session.as_ref(), &context, branch)
            .await?;
        let started = match compiled {
            Ok((slice, branch)) => {
                self.launch_compiled_slice(&inputs, asked_missing, context, slice, branch, others)
                    .await?
            }
            Err(reason) => Err(reason),
        };
        let (run_id, kept) = match started {
            Ok((started, kept)) => (started.run_id, kept),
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
        if !kept.is_empty() {
            // Names only, never what they answered.
            let names: Vec<String> = kept
                .iter()
                .map(|id| {
                    self.graph
                        .nodes
                        .iter()
                        .find(|n| &n.id == id)
                        .map_or_else(|| id.to_string(), |n| n.label.clone())
                })
                .collect();
            let text = format!(
                "Kept the finished work of {}. Only what was left runs again.",
                names.join(", ")
            );
            self.push_turn_activity(&key.turn_id, &text).await?;
        }
        self.scoped((Some(&run_id), None, unit_card_id.as_ref()), event)
            .await
    }

    async fn prepare_run_context(
        &mut self,
        inputs: &StartUnitInputs<'_>,
        card: Option<SessionCard>,
        brief: String,
        repair: Option<String>,
        unit_card_id: Option<&CardId>,
        pre_branch: Option<UnitBranches>,
    ) -> Result<
        (
            SessionRunContext,
            Result<Option<UnitBranch>, String>,
            Vec<UnitBranch>,
        ),
        DaemonError,
    > {
        let &StartUnitInputs {
            key,
            step,
            session,
            slot,
            attempt,
            checkpoints,
        } = inputs;
        let feedback = match (self.feedback(key), session, card.as_ref()) {
            (Some(note), Some(_), Some(card)) => {
                // As re-anchored when the card's diff was last made (CHANGES-06).
                let comments = self.store.db().list_review_comments(&self.sid, &card.id);
                let brief = flow_engine::review_comments::open_comments_brief(&comments.await?);
                Some(with_comments(note, brief))
            }
            // A step without a card hears its open comments of the round, as re-anchored when
            // its last change set was recorded (CHANGES-04E).
            (Some(note), Some(_), None) if unit_card_id.is_none() => {
                let (turn_id, round) = (&key.turn_id, self.state.round);
                let subject = crate::sessions_db::CommentSubject::Step { turn_id, round };
                let comments = self.store.db().list_review_comments(&self.sid, subject);
                let brief = flow_engine::review_comments::open_comments_brief(&comments.await?);
                Some(with_comments(note, brief))
            }
            (feedback, _, _) => feedback,
        };
        // A review node that no step (or no open card's builder) of the session feeds cannot
        // send back.
        let no_send_back = self
            .graph
            .nodes
            .iter()
            .filter(|n| {
                let meta = n.ui_meta.as_ref();
                meta.and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
                    && meta.and_then(|m| m.gate_role) == Some(FlowGateRole::HumanReview)
            })
            .filter(|n| !self.review_node_reaches_builder(key, &n.id))
            .map(|n| n.id.clone())
            .collect();
        // A spec or planning step hears the appetite; a planning step of a session held to no
        // size yet takes Medium first (SIZE-02).
        let root = &self.store.paths().workspace_root;
        let plans = crate::appetite_planning::sizes_or_plans;
        let agents = if session.is_some_and(|s| plans(s, step)) {
            Box::pin(self.runs.agent_clis_and_bindings(root)).await.ok()
        } else {
            None
        };
        let (appetite, first_size) = session.map_or((None, None), |s| {
            let agents = agents.as_ref().map(|(clis, b)| (clis, b.as_slice()));
            let registry = self.runs.harnesses();
            crate::appetite_planning::step_appetite(s, step, &self.graph, agents, registry)
        });
        if let Some(size) = first_size {
            let stored = self.edit(|s| {
                s.resolved_appetite.get_or_insert(size);
            });
            if let Err(err) = Box::pin(stored).await {
                tracing::warn!(session = %self.sid, error = %err, "appetite not kept");
            }
        }
        // An after step is told what its round (at the session's end, the session) finished
        // and delivered (`Driver::round_report`); boxed, as its reads are deep.
        let round_report = match (step.effective_after_cadence(), session) {
            (Some(cadence), Some(s)) => Some(Box::pin(self.round_report(cadence, s)).await?),
            (Some(_), None) | (None, _) => None,
        };
        let mut context = SessionRunContext {
            session_id: self.sid.clone(),
            turn_id: key.turn_id.clone(),
            brief,
            card,
            repair,
            feedback,
            no_send_back,
            resume: self.resume.remove(slot),
            breakpoints: None,
            node_overrides: self
                .overrides
                .iter()
                .map(|ov| (ov.node_id.clone(), ov.changes.clone()))
                .collect(),
            owner_routes: match session {
                Some(s) => self.routes_by_folder(s).await?.unwrap_or_default(),
                None => Vec::new(),
            },
            appetite,
            no_appetite: BTreeSet::new(),
            given: session.and_then(|s| {
                let steps = self.graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
                let given = s
                    .launch_snapshot
                    .as_ref()
                    .and_then(|l| l.given_values.as_ref());
                crate::agent_executor::given_values_part(steps, step, given)
            }),
            node_kinds: BTreeMap::new(),
            key_scope: Some(RunKeyScope::of_attempt(attempt, checkpoints)),
            handed_in: handed_in_pictures(self.store.db(), &self.sid, key, unit_card_id).await?,
            round_report,
            session_flow: None,
            folder_bases: BTreeMap::new(),
            art_direction: self.art_direction.clone(),
        };
        // Its node worktrees start from the card's (or session's) branch, never the checkout.
        let ensured = match pre_branch {
            Some(ensured) => ensured,
            None => match session {
                Some(s) => {
                    self.branch_base(&key.turn_id, s, context.card.as_ref())
                        .await
                }
                None => Ok((None, Vec::new())),
            },
        };
        let (branch, others) = match ensured {
            Ok((branch, others)) => (Ok(branch), others),
            Err(reason) => (Err(reason), Vec::new()),
        };
        context.folder_bases = others
            .iter()
            .map(|b| (b.folder_id.clone(), b.base.clone()))
            .collect();
        Ok((context, branch, others))
    }

    async fn compile_unit_slice(
        &mut self,
        step: &FlowTurnDef,
        session: Option<&Session>,
        context: &SessionRunContext,
        branch: Result<Option<UnitBranch>, String>,
    ) -> Result<
        Result<
            (
                flow_engine::session_engine::slice_compiler::TurnSlice,
                Option<UnitBranch>,
            ),
            String,
        >,
        DaemonError,
    > {
        // A card step whose owners are checked (`checks_owners`) runs on its card only that
        // card's owners, chosen by its own owner tag, and the agents that check them; the
        // others hand nothing on (`card_run_graph`); any other card step runs whole.
        let mut custom_writers: Option<FlowGraph> = None;
        let mut gone = None;
        let per_card = step.step_mode == Some(flow_contracts::StepMode::PerCardLoop);
        if let Some(session) = session.filter(|_| per_card) {
            let team = self.round_team(session);
            let kept = merge_round_team(session.round_team.as_ref(), team);
            if session.round_team.as_ref() != Some(&kept) {
                self.edit(|s| s.round_team = Some(kept.clone())).await?;
            }
            match context.card.as_ref() {
                Some(_) if !checks_owners(&self.graph, &step.id) => {}
                Some(card) => {
                    let (tag, folder) = (card.owner_tag.as_deref(), card.folder_id.as_deref());
                    if route_of(&self.graph, &step.id, tag, folder).is_empty() {
                        // The flow changed after the card was routed: no agent takes it now.
                        gone = Some(format!(
                            "No agent of step '{}' takes card {} in this folder any more",
                            step.title, card.code
                        ));
                    } else {
                        custom_writers = Some(card_run_graph(&self.graph, &step.id, card));
                    }
                }
                None => {
                    gone = Some(
                        "The card was removed from the session before its work started".to_owned(),
                    );
                }
            }
        }
        let mut writers = custom_writers.unwrap_or_else(|| (*self.graph).clone());
        // A card's loop whose checker is off for the session runs once.
        if per_card {
            writers = once_without_checker(writers, &step.id);
        }
        // A step's own checker is not one of its writers: it runs once they finished.
        let checker = writers
            .nodes
            .iter_mut()
            .find(|n| step.check_by.as_ref() == Some(&n.id));
        if let Some(meta) = checker.and_then(|n| n.ui_meta.as_mut())
            && meta.turn_id.as_ref() == Some(&step.id)
        {
            meta.turn_id = None;
        }
        // A node that returns code hands the parts of its change by name (CHANGES-06B).
        let parts = match session {
            Some(s) => Box::pin(self.code_parts(step, s)).await,
            None => None,
        };
        let entry = parts.as_ref().unwrap_or(&self.entry);
        let compiled = branch
            .and_then(|branch| gone.map_or(Ok(branch), Err))
            .and_then(|branch| {
                compile_turn_slice(
                    &writers,
                    step,
                    &self.overrides,
                    entry,
                    self.state.default_max_parallel_cards,
                )
                .map(|slice| (slice, branch))
                .map_err(|err| format!("The step could not be prepared: {err:?}"))
            });
        Ok(compiled)
    }

    async fn launch_compiled_slice(
        &mut self,
        inputs: &StartUnitInputs<'_>,
        asked_missing: Vec<String>,
        mut context: SessionRunContext,
        mut slice: flow_engine::session_engine::slice_compiler::TurnSlice,
        branch: Option<UnitBranch>,
        others: Vec<UnitBranch>,
    ) -> Result<Result<(flow_contracts::StartRunResponse, Vec<NodeId>), String>, DaemonError> {
        let &StartUnitInputs {
            key,
            step,
            session,
            slot,
            attempt,
            checkpoints,
        } = inputs;
        promote_feedback_handoffs(&mut slice.graph);
        context.session_flow = Some(Arc::clone(&self.graph));
        let lines = missing_lines(&self.graph, asked_missing, &slice.missing_fields);
        self.say_missing(&key.turn_id, lines).await?;
        // The slice is checked as a flow of its own: only its step, earlier ones done,
        // and no repeat (the session checks its rules, over every step's values).
        if let Some(meta) = slice.graph.ui_meta.as_mut() {
            meta.turns.retain(|t| t.id == step.id);
            for t in &mut meta.turns {
                (t.requires, t.segment, t.after_cadence) = (None, None, None);
            }
            meta.repeat = None;
        }
        // Its work must follow its branch: a workspace an earlier run handed on starts
        // at the branch's head, which holds that work and what this unit committed since.
        for node in &mut slice.graph.nodes {
            if let NodeKind::Input {
                value: FlowValue::Workspace(snap),
            } = &mut node.kind
            {
                if let Some(b) = &branch {
                    snap.commit_sha.clone_from(&b.base);
                }
                for (folder, head) in snap.folder_heads.iter_mut().flatten() {
                    if let Some(base) = context.folder_bases.get(folder) {
                        head.clone_from(base);
                    }
                }
            }
        }
        let cut = self.picks_up.remove(slot);
        let plain = cut.is_none() && self.after_plain_failure(attempt, checkpoints).await?;
        let (mut pick_up, fresh) = match cut {
            Some(from) => {
                let db = self.store.db();
                let (checkpoint, fresh) = recovery::run_checkpoint(db, &self.sid, &from).await?;
                (PickUp::Cut(checkpoint), fresh)
            }
            None if plain => (PickUp::AfterFailure, Vec::new()),
            None => (PickUp::Start, Vec::new()),
        };
        if let PickUp::Cut(cp) = &mut pick_up {
            Box::pin(follow_branch_bases(cp, branch.as_ref(), &others)).await;
        }
        for node in fresh {
            let text = format!(
                "Step {node} was stopped before it finished and kept no work to carry \
                 over, so it starts again from the beginning"
            );
            self.push_turn_activity(&key.turn_id, &text).await?;
        }
        if let PickUp::Cut(checkpoint) = &pick_up {
            // A step cut inside a loop the earlier run had not finished starts that
            // loop again from round 1: say so, since it spends the rounds again.
            for node in continuations_restarting_with_loop(&slice.graph, checkpoint) {
                let text = format!(
                    "Step {node} was stopped inside a loop, so the loop starts again \
                     from round 1 and its stopped work is not carried over"
                );
                self.push_turn_activity(&key.turn_id, &text).await?;
            }
        }
        context.breakpoints = match session {
            Some(s) => {
                let unit_slot = (&key.turn_id, key.card_id.as_ref());
                let unit = HoldUnit {
                    turn_id: &key.turn_id,
                    card_id: key.card_id.as_ref(),
                    round: self.state.round,
                    attempt: hold_attempt(checkpoints, unit_slot, key.attempt),
                };
                let (nodes, kind) = (&slice.graph.nodes, step.output_kind);
                let on = (&self.held, &self.store);
                SessionBreakpoints::for_step(s, &unit, nodes, kind, on).await
            }
            None => None,
        };
        // Each node's prompt follows its own output kind; in the spec step only the
        // writers no other writer feeds are asked for the size.
        context.node_kinds = crate::agent_executor::node_kinds(&slice.graph);
        if let Some(s) = session {
            context.no_appetite = crate::appetite_planning::appetite_skipped(s, step, &slice.graph);
        }
        if let Some(card) = context.card.as_ref() {
            let verdict = step.output_kind == Some(OutputKind::Verdict);
            let note = context.feedback.clone();
            let reason = start_move(card.column, verdict, note.is_some());
            self.starts.push(CardStart {
                key: key.clone(),
                card_id: card.id.clone(),
                reason,
                comment: note.filter(|_| reason == Some(CardMoveReason::SentBack)),
                limit: card_loop(&slice.graph, &step.id).map(|l| l.max_iterations),
            });
        }
        let external_talk = external_talk_peers(&slice.graph, &self.graph, &self.overrides);
        let root = Some(self.store.paths().workspace_root.clone());
        let launch = RunLaunch::Graph {
            flow: Box::new(slice.graph),
            workspace_root: root,
            session: Some(Box::new(context)),
        };
        let base = branch.as_ref().map(|b| b.base.clone());
        let start = self
            .runs
            .start_run_picking_up_boxed(launch, pick_up, base, external_talk);
        let started = start.await.map_err(|e| DaemonError::from(e).to_string());
        if started.is_ok() {
            self.branches.insert(key.clone(), branch);
            self.folder_branches.insert(key.clone(), others);
        }
        Ok(started)
    }

    /// The person's note when the latest gate this round that covers the unit sent it back: a
    /// gate of its own turn, a review gate its turn feeds, or its card's own review gate at
    /// any step (it runs every unit of the card again, each told why).
    pub(super) fn feedback(&self, key: &UnitKey) -> Option<String> {
        let unit_card = self.unit_card_id(key);
        let card = unit_card.as_ref();
        let latest = self.state.gates.iter().rev().find(|g| {
            let gate = &g.gate;
            let covers = (gate.card_id.as_ref()).is_none_or(|c| card.is_none_or(|k| k == c));
            let own_card = gate.kind == GateKind::ApproveCard
                && gate.card_id.is_some()
                && gate.card_id.as_ref() == card;
            let ours = gate.turn_id.as_ref() == Some(&key.turn_id)
                || own_card
                || (gate.kind == GateKind::NodeHumanReview
                    && self.feeders(gate).contains(&key.turn_id));
            g.round == self.state.round && covers && ours
        })?;
        match &latest.decision {
            Some(GateDecision::SendBack { note }) => Some(note.clone()),
            Some(GateDecision::Approve | GateDecision::Select { .. } | GateDecision::Stop)
            | None => None,
        }
    }

    /// Whether sending back at review node `node_id` in `key` would reach at least one builder:
    /// `false` when no step feeds it, or (for a whole review) when every feeding step runs per
    /// card and no open non-deferred card has a succeeded unit in those steps this round.
    pub(super) fn review_node_reaches_builder(&self, key: &UnitKey, node_id: &NodeId) -> bool {
        let fed_by = review_feeders(&self.graph, node_id);
        let feeders: Vec<_> = (self.state.turns.iter())
            .filter(|t| fed_by.contains(&t.step.id))
            .collect();
        if feeders.is_empty() {
            return false;
        }
        if key.card_id.is_some() || feeders.iter().any(|t| !t.per_card()) {
            return true;
        }
        let round = self.state.round;
        let open =
            |id: &CardId| (self.state.open_cards()).any(|o| &o.id == id && !self.state.deferred(o));
        self.state.units.iter().any(|((t, c), u)| {
            feeders.iter().any(|f| &f.turn_id == t)
                && u.round == round
                && u.phase == UnitPhase::Succeeded
                && c.as_ref().is_some_and(open)
        })
    }

    /// Moves each card still in Human review whose send-back rerun was asked for (a `Retry`
    /// unit this round with a send-back gate note) back to In progress (`sent_back`), counting
    /// the send back, clearing any spent conflict retry, resetting its loop round and recording
    /// the reviewed branch heads in one store write — before any rerun unit starts (so even a
    /// unit that ends at once is counted and logged).
    pub(super) async fn apply_pending_send_backs(&mut self) -> Result<(), DaemonError> {
        let round = self.state.round;
        let review_cards: Vec<CardId> = (self.state.cards.iter())
            .filter(|c| c.column == BoardColumn::HumanReview)
            .map(|c| c.id.clone())
            .collect();
        for card_id in review_cards {
            let mut retries: Vec<(u32, TurnId, Option<CardId>, NonZeroU32)> =
                (self.state.units.iter())
                    .filter(|((t, c), u)| {
                        let matches_card = c.as_ref() == Some(&card_id)
                            || (c.is_none()
                                && self.integration_card_id(t).as_ref() == Some(&card_id));
                        matches_card && u.round == round && u.phase == UnitPhase::Retry
                    })
                    .filter_map(|((t, c), u)| {
                        let turn = self.state.turn(t)?;
                        Some((turn.step.order_index, t.clone(), c.clone(), u.attempt))
                    })
                    .collect();
            retries.sort_by_key(|(order, _, _, _)| *order);
            let found = retries.iter().find_map(|(_, turn_id, slot_card, attempt)| {
                let key = UnitKey {
                    turn_id: turn_id.clone(),
                    card_id: slot_card.clone(),
                    attempt: *attempt,
                };
                Some((turn_id.clone(), self.feedback(&key)?))
            });
            let Some((first_turn, note)) = found else {
                continue;
            };
            let limit = self
                .state
                .turn(&first_turn)
                .and_then(|t| card_loop(&self.graph, &t.step.id))
                .map(|l| l.max_iterations);
            let reviewed = self.card_branch_heads(&card_id).await?;
            let moved = self.move_card(
                &card_id,
                CardMoveReason::SentBack,
                Mover::Run,
                Some(note),
                None,
                |s| {
                    if let Some(c) = s.cards.iter_mut().find(|c| c.id == card_id) {
                        (c.iteration, c.max_iterations) =
                            start_count(limit, (c.iteration, c.max_iterations));
                        c.sent_back_count = c.sent_back_count.saturating_add(1);
                        c.conflict_retry_used = None;
                        record_folder_commits(c, &reviewed, &[]);
                    }
                },
            );
            moved_or_gone(Box::pin(moved).await)?;
        }
        Ok(())
    }

    /// The moves the per-card units that just started ask of their cards ([`CardStart`]), each
    /// with the card's round, 1 of the unit's own limit (a step with no loop leaves both as they
    /// are), in one store write. A start that asks for no move, or whose move is refused, writes
    /// the round alone. A unit whose run is no longer going (it did not start, or its card was
    /// returned meanwhile) and a card no longer in the store move nothing.
    pub(super) async fn card_starts(&mut self) -> Result<(), DaemonError> {
        for start in std::mem::take(&mut self.starts) {
            let run = self.run_ids.get(&start.key);
            if !run.is_some_and(|run| self.live.contains(run)) {
                continue;
            }
            let card_id = &start.card_id;
            let count = |s: &mut Session| {
                for c in s.cards.iter_mut().filter(|c| &c.id == card_id) {
                    let now = (c.iteration, c.max_iterations);
                    (c.iteration, c.max_iterations) = start_count(start.limit, now);
                }
            };
            let refused = match start.reason {
                Some(reason) => {
                    let comment = start.comment.clone();
                    let moved = self.move_card(card_id, reason, Mover::Run, comment, None, count);
                    moved_or_gone(Box::pin(moved).await)? == Some(false)
                }
                None => true,
            };
            if refused && start.limit.is_some() {
                self.edit(count).await?;
            }
        }
        Ok(())
    }

    /// A member of a per-card run's loop started: the move it asks of the card ([`round_move`])
    /// and the card's new round, in one store write. Any other event, an event already read and
    /// one of a run not watched (another card's) change nothing.
    pub(super) async fn round_event(&mut self, event: StoredEvent) -> Result<(), DaemonError> {
        let (card_id, card_kind, found, unchanged) = {
            let run = event
                .run_id
                .as_ref()
                .and_then(|r| self.card_runs.get_mut(r));
            let Some(run) = run.filter(|run| event.seq > run.seen) else {
                return Ok(());
            };
            run.seen = event.seq;
            let EventPayload::Run(RunEvent::NodeStateChanged {
                node_id,
                status: NodeRunStatus::Running,
                iteration,
                ..
            }) = &event.payload
            else {
                return Ok(());
            };
            let l = &run.card_loop;
            let checker = l.checkers.contains(node_id);
            let writer = l.writers.contains(node_id);
            let member = checker || writer;
            if !member || *iteration < run.iteration || (*iteration == run.iteration && run.checked)
            {
                return Ok(());
            }
            let card_id = run.key.card_id.clone().or_else(|| {
                (self.state.integration_turn.as_ref() == Some(&run.key.turn_id))
                    .then(|| self.state.round_integration_card().map(|c| c.id.clone()))
                    .flatten()
            });
            let card = card_id.and_then(|id| self.state.cards.iter().find(|c| c.id == id));
            let Some(card) = card else {
                return Ok(());
            };
            let found = round_move(l, node_id, *iteration, card.column);
            if found.iteration > run.iteration {
                run.checked = false;
            }
            if checker {
                run.checked = true;
            }
            let unchanged =
                std::mem::replace(&mut run.iteration, found.iteration) == found.iteration;
            (card.id.clone(), card.kind, found, unchanged)
        };
        let round = found.iteration;
        let count = |s: &mut Session| {
            for c in s.cards.iter_mut().filter(|c| c.id == card_id) {
                c.iteration = round;
            }
        };
        let refused = match found.reason {
            Some(reason) if card_kind != CardKind::Integration => {
                let moved = self.move_card(&card_id, reason, Mover::Run, None, None, count);
                moved_or_gone(moved.await)? == Some(false)
            }
            Some(_) | None => true,
        };
        if refused && !unchanged {
            self.edit(count).await?;
        }
        Ok(())
    }

    /// Reads again from the store the events of the per-card runs watched (only `only`, when
    /// given) after the last one read, and does what they ask in order.
    pub(super) async fn replay_rounds(&mut self, only: Option<&RunId>) -> Result<(), DaemonError> {
        let runs: Vec<(RunId, u64)> = (self.card_runs.iter())
            .filter(|(run_id, _)| only.is_none_or(|o| o == *run_id))
            .map(|(run_id, run)| (run_id.clone(), run.seen))
            .collect();
        for (run_id, seen) in runs {
            let filter = EventFilter {
                session_id: None,
                run_id: Some(run_id),
            };
            let events = self
                .store
                .db()
                .event_store()
                .replay(&filter, seen, u32::MAX);
            for event in events.await? {
                self.round_event(event).await?;
            }
        }
        Ok(())
    }

    /// Puts the unit on its app branches in every writable Git folder of the session: the
    /// session branch, made from the folder's target branch, and for a card its own branch,
    /// checked out at `WorkspacePaths::card_worktree` (an existing checkout is reused). Returns
    /// the branch the run starts from when the workspace itself is one of those folders, and
    /// those of the other folders; says once in the session that a writable folder without Git
    /// runs in the folder itself.
    pub(super) async fn branch_base(
        &self,
        turn_id: &TurnId,
        session: &Session,
        card: Option<&SessionCard>,
    ) -> UnitBranches {
        let store = self.store.as_ref();
        let folders = load_probed_project_folders(store, session.project_id.as_ref(), 0)
            .await
            .map_err(|e| e.0.detail)?;
        let bindings = session.folder_bindings.as_deref().unwrap_or(&[]);
        let root = tokio::fs::canonicalize(&store.paths().workspace_root).await;
        let probe = flow_git_cas::worktree::probe_git_workspace;
        let own = probe(&store.paths().workspace_root)
            .await
            .map(|i| i.common_dir);
        let delivery = self.runs.delivery_driver();
        let (mut base, mut others) = (None, Vec::new());
        for folder in folders
            .iter()
            .filter(|f| f.access == FolderAccessMode::ReadWrite)
        {
            let binding = bindings.iter().find(|b| b.folder_id == folder.id);
            if binding.is_none() && !bindings.is_empty() {
                continue;
            }
            if folder.is_git_repo != Some(true) {
                let text = format!(
                    "{} is not a Git repository: its steps run in the folder itself",
                    folder.label
                );
                let said =
                    (session.turns.iter()).any(|t| t.activity.iter().any(|a| a.text == text));
                if !said {
                    self.push_turn_activity(turn_id, &text)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                continue;
            }
            let fail = |e: ContractError| format!("{}: {e}", folder.label);
            // A child session starts at the commit its flow step was handed, not at a branch of
            // the person's: it has no target (NESTED-04).
            let start = (session.child_of.as_ref()).map(|l| l.start_commits.get(&folder.id));
            let target = (binding.and_then(|b| b.target_branch.as_deref()))
                .or(folder.default_target_branch.as_deref())
                .or_else(|| folder.git_branch.as_deref().filter(|b| *b != "HEAD"))
                .filter(|_| start.is_none())
                .or_else(|| start.map(|_| ""))
                .ok_or_else(|| {
                    format!("{} has no branch to start the session from", folder.label)
                })?;
            // The binding names the branch only once it was made (or found to be the one it
            // names): an existing branch of that name the binding does not name is never adopted.
            let known = binding.and_then(|b| b.session_branch.as_deref());
            let repo = folder.path.as_path();
            let session_branch = if let Some(start) = start {
                let at = start.ok_or_else(|| format!("{} has no start commit", folder.label))?;
                let made = delivery.ensure_session_branch_at(repo, &self.sid, at, known);
                made.await
            } else {
                let made = delivery.ensure_session_branch(repo, &self.sid, target, known);
                made.await
            }
            .map_err(fail)?;
            if known.is_none() {
                let (db, name) = (store.db(), &session_branch.name);
                let held = (db
                    .bind_session_branch(&self.sid, &folder.id, target, name)
                    .await)
                    .map_err(|e| e.to_string())?;
                if &held != name {
                    return Err(format!(
                        "{}: the session works on {held}, not on {name}",
                        folder.label
                    ));
                }
            }
            let unit = match card {
                Some(card) => {
                    let paths = store.paths();
                    let (name, dest) = card_branch_name(&self.sid, &card.code)
                        .zip(paths.card_worktree(&self.sid, &folder.id, &card.id))
                        .ok_or_else(|| format!("Card {} has no usable branch name", card.code))?;
                    // Only a branch this card recorded as its own is picked up again: never one
                    // a deleted card of the same code left behind.
                    let own = card.branch_name.as_deref() == Some(name.as_str());
                    let wt = (delivery.card_worktree(repo, &session_branch, &name, &dest, own))
                        .await
                        .map_err(fail)?;
                    if !own {
                        self.edit(|s| {
                            let mine = s.cards.iter_mut().filter(|c| c.id == card.id);
                            mine.for_each(|c| c.branch_name = Some(name.clone()));
                        })
                        .await
                        .map_err(|e| e.to_string())?;
                    }
                    let head = format!("refs/heads/{name}^{{commit}}");
                    UnitBranch {
                        repo: repo.to_path_buf(),
                        base: git_text(repo, &["rev-parse", "--verify", &head]).await?,
                        name,
                        worktree: Some(wt.path),
                        folder_id: folder.id.clone(),
                        extra: false,
                    }
                }
                None => UnitBranch {
                    repo: repo.to_path_buf(),
                    name: session_branch.name,
                    base: session_branch.head_commit,
                    worktree: None,
                    folder_id: folder.id.clone(),
                    extra: false,
                },
            };
            let here = tokio::fs::canonicalize(repo).await;
            if matches!((&here, &root), (Ok(a), Ok(b)) if a == b) {
                base = Some(unit);
            } else if own.is_none() || probe(repo).await.map(|i| i.common_dir) != own {
                // A folder of the workspace's own repository shares its branches.
                others.push(UnitBranch {
                    extra: true,
                    ..unit
                });
            }
        }
        Ok((base, others))
    }

    /// Records what the run put on the unit's branch as a change set (CHANGES-04) when the unit
    /// works no card, else keeps the card's diff (CHANGES-06). A failure is noted on the turn
    /// (a card's is logged) and never fails the step.
    pub(super) async fn record_changes(
        &self,
        key: &UnitKey,
        card: Option<&CardId>,
        branch: &UnitBranch,
        details: &RunDetailsResponse,
        moved: Moved,
        last: Option<NodeId>,
    ) {
        if moved.head.is_none() {
            return;
        }
        if let Some(card_id) = card {
            let kept = crate::diff_routes::keep_card_diffs(
                &self.store,
                &self.sid,
                card_id,
                &branch.folder_id,
            );
            return Box::pin(kept).await;
        }
        let attempt = self.attempt_record(key, Cp::Running, None, None);
        let earlier = self.store.db().list_checkpoints(&self.sid).await;
        let scope = RunKeyScope::of_attempt(&attempt, earlier.iter().flatten());
        let change = crate::change_sets::StepChange {
            session_id: &self.sid,
            turn_id: &key.turn_id,
            card_id: card,
            round: attempt.round.unwrap_or(self.state.round),
            attempt: key.attempt.get(),
            run_scope: Some(scope.to_string()),
            run_id: &details.summary.run_id,
            folder_id: &branch.folder_id,
            repo: &branch.repo,
            branch: &branch.name,
            base_sha: &branch.base,
            head_sha: moved.head.as_deref(),
            node_ids: moved.nodes,
            last_node_id: last,
        };
        let (db, paths, git) = (
            self.store.db(),
            self.store.paths(),
            self.runs.delivery_driver(),
        );
        let kept = flow_contracts::CHANGE_SET_DIFFS_KEPT;
        let recorded = crate::change_sets::record_change_set(db, paths, &git, change, kept);
        if let Err(err) = Box::pin(recorded).await {
            tracing::warn!(session = %self.sid, error = %err, "a step's change set not recorded");
            let text = format!(
                "What this step changed was not recorded; it is on {}",
                branch.name
            );
            let _ = self.push_turn_activity(&key.turn_id, &text).await;
        }
    }

    /// What an after step is told: what its round (`EachRound`) or the session (`SessionEnd`)
    /// finished and delivered, as one prompt part. Each Done card's files are read from its
    /// merged commits, summary only.
    pub(super) async fn round_report(
        &self,
        cadence: flow_contracts::AfterCadence,
        s: &Session,
    ) -> Result<flow_contracts::ComposedPromptPart, DaemonError> {
        let scope = match cadence {
            flow_contracts::AfterCadence::EachRound => Some(self.state.round),
            flow_contracts::AfterCadence::SessionEnd => None,
        };
        // A card carried into a later round is told in the round it went Done.
        let checkpoints = self.store.db().list_checkpoints(&self.sid).await?;
        let cards = flow_engine::session_engine::mixed::in_rounds_done(&s.cards, &checkpoints);
        let folders = session_folders(&self.store, s).await?;
        let summary_only = flow_git_cas::diff::DiffLimits {
            large_file_changed_lines: 0,
            large_patch_bytes: 0,
            max_diff_lines: 0,
            max_diff_bytes: 0,
            max_file_patch_bytes: 0,
        };
        let done = (cards.iter())
            .filter(|c| c.column == BoardColumn::Done && c.kind != Some(CardKind::Integration))
            .filter(|c| scope.is_none_or(|round| c.round == round))
            .take(flow_contracts::ROUND_REPORT_MAX_CARDS);
        let mut files = BTreeMap::new();
        for card in done {
            let mut paths = Vec::new();
            for commits in card.folder_commits.iter().flatten() {
                let git =
                    |f: &&LinkedFolder| f.id == commits.folder_id && f.is_git_repo == Some(true);
                let merged =
                    (commits.merged_base_sha.as_deref()).zip(commits.merged_head_sha.as_deref());
                let (Some(folder), Some((base, head))) = (folders.iter().find(git), merged) else {
                    continue;
                };
                let from = flow_git_cas::DiffFrom::Commit(base);
                let diff = flow_git_cas::diff::card_diff_within(
                    &folder.path,
                    from,
                    head,
                    summary_only,
                    None,
                );
                match diff.await {
                    Ok(diff) => paths.extend(diff.files.into_iter().map(|f| f.path)),
                    Err(err) => {
                        let (sid, code) = (&self.sid, &card.code);
                        tracing::warn!(session = %sid, card = %code, error = %err, "no files of the card in the round report");
                    }
                }
            }
            files.insert(card.id.clone(), paths);
        }
        let deliveries = self.store.db().list_session_deliveries(&self.sid).await?;
        let outputs = s.turns.iter().flat_map(|t| &t.outputs);
        let report = flow_engine::session_engine::mixed::build_round_report(
            scope,
            &cards,
            outputs,
            &files,
            &deliveries,
            stored_reason,
        );
        // Under `AfterFinalTurn` a session-end step runs before the session's delivery; a
        // session inside never delivers on its own: the step that runs it hands its work on after.
        let delivery_after = s.child_of.is_some()
            || (scope.is_none()
                && s.delivery_policy == flow_contracts::DeliveryPolicy::AfterFinalTurn);
        Ok(flow_engine::session_engine::mixed::format_round_report_part(&report, delivery_after))
    }

    /// What `step` takes of the values handed on, where it takes some fields of a node that
    /// returns code: in place of that node's values, which have no fields, the parts of its
    /// step's newest change set of this round by name (summary, files, lines, commit; CHANGES-04F
    /// reads them). `None` when the step takes some fields of no node that handed it a value, or
    /// when the round's values cannot be read (then the values stay as they were handed).
    pub(super) async fn code_parts(
        &self,
        step: &FlowTurnDef,
        session: &Session,
    ) -> Option<EntryInputs> {
        let some_fields = |node: &NodeId| {
            let entry = step_input(step, node.as_str());
            matches!(entry, Some(StepInputDef::SelectedFields { .. }))
        };
        let round = NonZeroU32::new(self.state.round)
            .filter(|_| self.entry.keys().any(|(node, _)| some_fields(node)))?;
        let db = self.store.db();
        let now = match Box::pin(load_checked_round_samples(db, &self.graph, session, round)).await
        {
            Ok(now) => now,
            Err(err) => {
                tracing::warn!(session = %self.sid, error = %err, "a code step's parts not read");
                return None;
            }
        };
        let snapshot = context_snapshot(&session.brief, round, &now, &[]);
        let mut entry = self.entry.clone();
        for ((node, _), value) in &mut entry {
            let Some(ContextNodeValue::Changes {
                summary,
                files,
                lines,
                commit,
                ..
            }) = snapshot.nodes.get(node).filter(|_| some_fields(node))
            else {
                continue;
            };
            let parts = serde_json::json!({
                "summary": summary, "files": files, "lines": lines, "commit": commit,
            });
            // Of the same kind as the value it stands for, so its port keeps its type; a
            // snapshot or a file it handed on stays as it is.
            *value = match &*value {
                FlowValue::Text(_) => FlowValue::Text(parts.to_string()),
                FlowValue::Json(_) => FlowValue::Json(parts),
                FlowValue::Asset(_) | FlowValue::Workspace(_) | FlowValue::Skip => continue,
            };
        }
        Some(entry)
    }

    /// Records the end of a run and checks the step's output against its declared kind; a
    /// passing output is added to the turn.
    pub(super) async fn finish_run(
        &mut self,
        key: UnitKey,
        result: RunResult,
    ) -> Result<(), DaemonError> {
        self.repairing.remove(&key);
        let branch = UnitBranchSlot::take(&mut self.branches, &key);
        let unit_run_id = self.run_ids.get(&key).cloned();
        if let Some(run_id) = &unit_run_id {
            self.live.remove(run_id);
        }
        let asked_nodes = match &unit_run_id {
            Some(run_id) => {
                run_pending_question_nodes(
                    self.store.db(),
                    &self.sid,
                    &key.turn_id,
                    key.card_id.as_ref(),
                    run_id,
                )
                .await?
            }
            None => Vec::new(),
        };
        if !asked_nodes.is_empty() {
            return Box::pin(self.finish_asking_run(
                key,
                result,
                branch,
                unit_run_id,
                &asked_nodes,
            ))
            .await;
        }
        self.apply(EngineEvent::RunFinished { key: key.clone() })?;
        let step = self.step(&key.turn_id)?;
        let kind = step.output_kind.unwrap_or(OutputKind::Any);
        let unit = self.state.current_unit(&key.turn_id, key.card_id.as_ref());
        let attempt = NonZeroU32::MIN.saturating_add(unit.map_or(0, |u| u.checks));
        let is_integration = self.state.integration_turn.as_ref() == Some(&key.turn_id);
        let unit_card_id = self.unit_card_id(&key);
        let contracts = if step_needs_agent_contracts(&self.graph, Some(&step)) {
            let root = &self.store.paths().workspace_root;
            Box::pin(self.runs.agent_contracts(root))
                .await
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        if let Ok(details) = &result {
            let (run_id, status) = (&details.summary.run_id, details.summary.status);
            let event = SessionEvent::StepRunFinished {
                turn_id: key.turn_id.clone(),
                run_id: run_id.clone(),
                status,
            };
            keep_outputs(
                &mut self.entry,
                &self.graph,
                Some(&step),
                &contracts,
                details,
            );
            self.record_usage_and_assets(&key, details).await?;
            if let Some(card_id) = &unit_card_id {
                Box::pin(self.record_card_run(card_id, run_id)).await;
            }
            self.scoped((Some(run_id), None, unit_card_id.as_ref()), event)
                .await?;
        }
        let meta = FinishStepMeta {
            key: &key,
            step: &step,
            kind,
            is_integration,
            unit_card_id: unit_card_id.as_ref(),
            contracts: &contracts,
        };
        let unit_branch = branch.as_ref();
        let step_branch = unit_branch.map(|b| (b.repo.clone(), b.name.clone(), b.base.clone()));
        let card_worktree = unit_branch.and_then(|b| b.worktree.clone());
        // Only a run that committed something put work of its own on the branch.
        let committed = result.as_ref().is_ok_and(|d| {
            let snaps = d
                .result_branches
                .iter()
                .flatten()
                .filter(|s| s.folder_id.is_none());
            unit_branch.is_some_and(|b| snaps.clone().any(|s| s.commit != b.base))
        });
        let ran = result.as_ref().ok().map(|d| d.summary.status);
        let (result, git) = self
            .apply_finished_run_branches(&meta, result, branch)
            .await?;
        let branch_info = FinishBranchInfo {
            attempt,
            step_branch: step_branch.as_ref(),
            card_worktree: card_worktree.as_deref(),
            committed,
        };
        let evaluated =
            Box::pin(self.evaluate_finished_step(&meta, &result, git, branch_info)).await?;
        self.record_finished_step_outputs(&meta, &result, ran, step_branch.as_ref(), evaluated)
            .await
    }

    async fn apply_finished_run_branches(
        &mut self,
        meta: &FinishStepMeta<'_>,
        result: RunResult,
        branch: UnitBranchSlot,
    ) -> Result<(RunResult, Option<flow_contracts::GitEvidence>), DaemonError> {
        let &FinishStepMeta {
            key,
            step,
            kind,
            unit_card_id,
            contracts,
            ..
        } = meta;
        let succeeded = |d: &RunDetailsResponse| d.summary.status == RunStatus::Succeeded;
        let in_step = |id: &NodeId| {
            self.graph
                .nodes
                .iter()
                .find(|n| &n.id == id)
                .and_then(|n| n.ui_meta.as_ref())
                .and_then(|m| m.turn_id.as_ref())
                == Some(&step.id)
        };
        let mut git = None;
        let result = match (result, branch) {
            (Ok(details), UnitBranchSlot::Attached(branch)) if succeeded(&details) => {
                let last = pick_step_output_snapshot(&self.graph, step, contracts, &details)
                    .map(|n| n.node_id.clone());
                let delivery = self.runs.delivery_driver();
                let moved =
                    move_unit_branch(&delivery, &branch, &details, last.as_ref(), &self.graph);
                // Work on the branch whose Git evidence cannot be read is still recorded; the
                // unit then fails with the reason.
                let mut unread = None;
                let moved = match moved.await {
                    Ok(moved) if kind == OutputKind::Code => {
                        let mut ev =
                            unit_git(&delivery, &branch, &details, (&self.graph, in_step)).await;
                        if let Ok(g) = ev.as_mut()
                            && key.attempt > NonZeroU32::MIN
                            && unit_card_id.is_some()
                            && g.commits_after_start == 0
                        {
                            let ses_branch = session_branch_name(&self.sid);
                            let ses_ref = format!("refs/heads/{ses_branch}");
                            let card_ref = format!("refs/heads/{}", branch.name);
                            if git_text(&branch.repo, &["diff", "--quiet", &ses_ref, &card_ref])
                                .await
                                .is_err()
                                && let Ok(cnt) = git_text(
                                    &branch.repo,
                                    &["rev-list", "--count", &format!("{ses_ref}..{card_ref}")],
                                )
                                .await
                            {
                                g.commits_after_start = cnt.parse().unwrap_or(0);
                            }
                        }
                        match ev {
                            Ok(ev) => git = Some(ev),
                            Err(reason) => unread = Some(reason),
                        }
                        Ok(moved)
                    }
                    moved => moved,
                };
                match moved {
                    Ok(mut moved) => {
                        if let Some(text) = moved.note.take() {
                            self.push_turn_activity(&key.turn_id, &text).await?;
                        }
                        let changed =
                            self.record_changes(key, unit_card_id, &branch, &details, moved, last);
                        Box::pin(changed).await;
                        unread.map_or(Ok(details), Err)
                    }
                    Err(reason) => Err(reason),
                }
            }
            (Ok(details), UnitBranchSlot::Untracked)
                if succeeded(&details)
                    && details
                        .result_branches
                        .iter()
                        .flatten()
                        .any(|b| b.folder_id.is_none()) =>
            {
                Err(
                    "The commit this run started from was not kept across a restart of the \
                     session driver, so its work was not put on its branch; retry it"
                        .to_owned(),
                )
            }
            (result, _) => result,
        };
        // Its work in each other folder goes on that folder's branch the same way.
        let others = self.folder_branches.remove(key).unwrap_or_default();
        let mut failed = None;
        if let Some(details) = result.as_ref().ok().filter(|d| succeeded(d)) {
            let last = pick_step_output_snapshot(&self.graph, step, contracts, details)
                .map(|n| n.node_id.clone());
            let delivery = self.runs.delivery_driver();
            for unit in &others {
                let moved =
                    move_unit_branch(&delivery, unit, details, last.as_ref(), &self.graph).await;
                let ev = match &moved {
                    Ok(_) if kind == OutputKind::Code => {
                        Some(unit_git(&delivery, unit, details, (&self.graph, in_step)).await)
                    }
                    Ok(_) | Err(_) => None,
                };
                let mut moved = match (moved, ev) {
                    (Err(reason), _) | (Ok(_), Some(Err(reason))) => {
                        failed = Some(reason);
                        break;
                    }
                    (Ok(moved), ev) => {
                        if let Some(Ok(ev)) = ev {
                            git = Some(match git.take() {
                                Some(g) => flow_contracts::GitEvidence {
                                    commits_after_start: g
                                        .commits_after_start
                                        .saturating_add(ev.commits_after_start),
                                    tree_clean: g.tree_clean && ev.tree_clean,
                                },
                                None => ev,
                            });
                        }
                        moved
                    }
                };
                if let Some(text) = moved.note.take() {
                    self.push_turn_activity(&key.turn_id, &text).await?;
                }
                let changed =
                    self.record_changes(key, unit_card_id, unit, details, moved, last.clone());
                Box::pin(changed).await;
            }
        }
        Ok((failed.map_or(result, Err), git))
    }

    async fn evaluate_finished_step(
        &mut self,
        meta: &FinishStepMeta<'_>,
        result: &RunResult,
        git: Option<flow_contracts::GitEvidence>,
        branch_info: FinishBranchInfo<'_>,
    ) -> Result<EvaluatedStep, DaemonError> {
        let FinishBranchInfo {
            mut attempt,
            step_branch,
            card_worktree,
            committed,
        } = branch_info;
        let &FinishStepMeta {
            key,
            step,
            kind,
            is_integration,
            unit_card_id,
            contracts,
        } = meta;
        let in_step = |id: &NodeId| {
            self.graph
                .nodes
                .iter()
                .find(|n| &n.id == id)
                .and_then(|n| n.ui_meta.as_ref())
                .and_then(|m| m.turn_id.as_ref())
                == Some(&step.id)
        };
        let ok = result
            .as_ref()
            .ok()
            .filter(|d| d.summary.status == RunStatus::Succeeded);
        let out = ok.and_then(|d| pick_step_output_snapshot(&self.graph, step, contracts, d));
        // An asset worker's files are the collector's to keep, not its node's `asset` port
        // (that holds only what output globs captured): an Asset step counts both, each once.
        let kept = match ok.filter(|_| kind == OutputKind::Asset) {
            Some(d) => {
                let first = out.map(|n| &n.node_id);
                kept_step_files(self.store.db(), &self.graph, step, &d.summary.run_id, first).await
            }
            None => Vec::new(),
        };
        let value = out
            .and_then(|n| step_value(kind, &n.outputs))
            .or_else(|| kept.first().cloned().map(FlowValue::Asset));
        let kept_assets = files_not_in(value.as_ref(), kept);
        let node_id = out.map_or_else(|| NodeId::from(step.id.as_str()), |n| n.node_id.clone());
        let contract = contract_for(kind);
        // A Cards step's cards are read from its output and checked as evidence.
        let drafts = out
            .filter(|_| kind == OutputKind::Cards)
            .map_or_else(Vec::new, |n| extract_value_and_cards(kind, &n.outputs).1);
        let owner_routes = if matches!(kind, OutputKind::Cards | OutputKind::Verdict) {
            self.routes_by_folder(&self.session().await?).await?
        } else {
            None
        };
        let advisory_gate = self
            .state
            .turn(&key.turn_id)
            .is_some_and(|t| t.gates_cards() && card_loop(&self.graph, &t.step.id).is_none());
        let check_cmd = if let Some(d) = ok
            && !advisory_gate
            && (unit_card_id.is_some() || is_integration)
        {
            let repo = step_branch.map(|(r, _, _)| r.as_path());
            let check_ctx = crate::test_results_db::CheckCtx {
                store: &self.store,
                session_id: &self.sid,
                run_id: &d.summary.run_id,
                card_id: unit_card_id,
                turn_id: &key.turn_id,
                node_id: &node_id,
            };
            let fut = crate::test_results_db::run_unit_folder_checks(
                &check_ctx,
                card_worktree,
                repo,
                self.runs.data_dir(),
            );
            Box::pin(fut)
                .await
                .inspect_err(
                    |e| tracing::warn!(error = %e, session_id = %self.sid, "test results failed"),
                )
                .ok()
                .flatten()
        } else {
            None
        };
        let evidence = OutputEvidence {
            card_drafts: drafts.clone(),
            owner_routes,
            git,
            check_command: (kind == OutputKind::Code).then_some(check_cmd).flatten(),
            assets: kept_assets,
            ..OutputEvidence::default()
        };
        let context = OutputCheckContext {
            contract,
            value: value.clone(),
            evidence,
        };
        // On a card-gating step an adviser's unreadable answer never fails the unit's output
        // check or spends a repair attempt: it reaches the gate as that adviser's rejection.
        let adviser_out = self
            .state
            .turn(&key.turn_id)
            .is_some_and(PlannedTurn::gates_cards)
            && {
                let list = advisers(&self.graph, &step.id);
                match &out {
                    Some(n) => list.iter().any(|a| a.node_id == n.node_id),
                    None => !list.is_empty() && kind == OutputKind::Verdict,
                }
            };
        let mut found = if adviser_out {
            OutputCheckResult::default()
        } else {
            output_check_for(kind).check(&context)
        };
        if let Some(details) = ok {
            let samples = Box::pin(crate::dashboard_recorder::run_samples(
                self.store.db(),
                &self.graph,
                &self.state.turns,
                Some(&self.sid),
                Some(&key.turn_id),
                details,
            ))
            .await?;
            for sample in samples {
                let Some(sample_node_id) = &sample.node_id else {
                    continue;
                };
                let Some(graph_node) = self.graph.nodes.iter().find(|n| &n.id == sample_node_id)
                else {
                    continue;
                };
                if !in_step(sample_node_id)
                    || step.check_by.as_ref() == Some(sample_node_id)
                    || !matches!(graph_node.kind, NodeKind::Agent { .. })
                {
                    continue;
                }
                let Some(OutputContract::Data {
                    fields: Some(fields),
                    ..
                }) = &sample.contract
                else {
                    continue;
                };
                if fields.is_empty() {
                    continue;
                }
                let label = if graph_node.label.trim().is_empty() {
                    graph_node.id.as_str()
                } else {
                    graph_node.label.trim()
                };
                for mut finding in
                    flow_engine::output_checks::data_field_findings(fields, &sample.value)
                {
                    finding.message = format!("{label}: {}", finding.message);
                    found.findings.push(finding);
                }
            }
        }
        if let Some(branch) = step_branch.filter(|_| ok.is_some() && committed) {
            let locked = self.locked_on_branch(key, &step.id, (branch, card_worktree));
            found.findings.extend(Box::pin(locked).await);
        }
        // How the card's loop ended, read from a run that succeeded; a loop that did not pass
        // is a rejection, folded before the card could be merged.
        let looped = key
            .card_id
            .as_ref()
            .and_then(|_| card_loop(&self.graph, &step.id));
        let ended = ok
            .zip(looped)
            .map(|(d, l)| (l.max_iterations, loop_outcome(&l, &d.nodes)));
        let mut verdict = None;
        if !is_integration && ok.is_some() && found.passed() && kind == OutputKind::Verdict {
            match read_verdict(value.as_ref()) {
                Ok(approved) => verdict = Some(approved),
                Err(_) if adviser_out => verdict = Some(false),
                Err(finding) => found.findings.push(finding),
            }
        }
        if ok.is_some()
            && found.passed()
            && kind == OutputKind::Cards
            && let Err(message) = self
                .put_cards_on_board(&key.turn_id, drafts, attempt.get())
                .await
        {
            found.findings.push(OutputFinding {
                severity: FindingSeverity::Error,
                message,
                path: None,
            });
        }
        // A card this passing check finishes goes into the session branch first; a card its
        // agent must fix (forbidden files, conflicts) fails the check, so it never reaches Done.
        if ok.is_some() && found.passed() && verdict.is_none() && !is_integration {
            let record = OutputValidationRecord {
                expected_kind: kind,
                delivered_kind: value.as_ref().map(|_| kind),
                passed: true,
                errors: Vec::new(),
                attempt,
            };
            let mut checked = vec![EngineEvent::OutputChecked {
                key: key.clone(),
                record,
            }];
            checked.extend(not_passed(key, ended.as_ref()));
            let refused = self.merge_done_cards(&key.turn_id, &checked).await?;
            found.findings.extend(refused);
        }
        if ok.is_none() {
            // A failed run still ends `Ok`: its first failed node says why, in its own words.
            let reason = result.as_ref().map_or_else(
                |e| Some(e.clone()),
                |d| {
                    d.nodes
                        .iter()
                        .find(|n| n.status == NodeRunStatus::Failed)
                        .and_then(|n| n.error.clone())
                },
            );
            // Git's own words can run long: the turn keeps the start, the run keeps it all.
            let reason = reason.map(clip_reason);
            if let Some(text) = &reason {
                self.push_turn_activity(&key.turn_id, text).await?;
            }
            let message = reason.unwrap_or_else(|| "The step's run did not succeed".to_owned());
            found.findings = vec![OutputFinding {
                severity: FindingSeverity::Error,
                message,
                path: None,
            }];
            // A run that did not succeed gets no repair attempt.
            attempt = attempt.max(NonZeroU32::MIN.saturating_add(1));
        }
        Ok(EvaluatedStep {
            node_id,
            value,
            found,
            verdict,
            attempt,
            ended,
        })
    }

    async fn record_finished_step_outputs(
        &mut self,
        meta: &FinishStepMeta<'_>,
        result: &RunResult,
        ran: Option<RunStatus>,
        step_branch: Option<&(PathBuf, String, String)>,
        evaluated: EvaluatedStep,
    ) -> Result<(), DaemonError> {
        let &FinishStepMeta {
            key,
            step,
            kind,
            is_integration,
            unit_card_id,
            contracts,
        } = meta;
        let EvaluatedStep {
            node_id,
            value,
            found,
            verdict,
            attempt,
            ended,
        } = evaluated;
        let ok = result
            .as_ref()
            .ok()
            .filter(|d| d.summary.status == RunStatus::Succeeded);
        let out = ok.and_then(|d| pick_step_output_snapshot(&self.graph, step, contracts, d));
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
        if !is_integration
            && let Some(approved) = verdict
            && self.state.succeeded(&key.turn_id, key.card_id.as_ref())
        {
            let finding = (!approved)
                .then(|| verdict_finding(value.as_ref()))
                .flatten();
            Box::pin(self.give_verdict(key, approved, finding)).await?;
        }
        // The stored attempt keeps the rejection, so a restart rebuilds it.
        let rejection = not_passed(key, ended.as_ref()).filter(|_| verdict.is_none());
        if let Some(event) = rejection
            && self.state.succeeded(&key.turn_id, key.card_id.as_ref())
        {
            self.apply(event)?;
        }
        let turn_id = &key.turn_id;
        let checked = SessionEvent::OutputChecked {
            turn_id: turn_id.clone(),
            node_id,
            result: found,
        };
        let messages: Vec<&str> = record.errors.iter().map(|f| f.message.as_str()).collect();
        let failed_msg = messages.join("; ");
        self.records.entry(key.clone()).or_default().push(record);
        let phase = self
            .state
            .current_unit(turn_id, key.card_id.as_ref())
            .map(|u| &u.phase);
        let state = match phase {
            Some(UnitPhase::Succeeded) => Cp::Succeeded,
            Some(UnitPhase::Failed) => Cp::Failed,
            Some(_) | None => Cp::Running,
        };
        self.checkpoint(key, state, (state == Cp::Failed).then_some(failed_msg))
            .await?;
        if state == Cp::Failed && self.sent_back_node_gate(key).await?.is_none() {
            Box::pin(self.card_failed(key, ran, result.is_ok())).await?;
        }
        if state == Cp::Succeeded {
            if let Some(details) = ok {
                let unit_round = self
                    .state
                    .current_unit(turn_id, key.card_id.as_ref())
                    .map_or(self.state.round, |u| u.round);
                if let Err(note) = Box::pin(crate::round_outputs::record_checked_step_outputs(
                    crate::round_outputs::StepRoundWrite {
                        store: &self.store,
                        runs: &self.runs,
                        session_id: &self.sid,
                        turn_id,
                        round: unit_round,
                        graph: &self.graph,
                        step,
                        known_agents: contracts,
                        details,
                    },
                ))
                .await
                {
                    let _ = self.push_turn_activity(turn_id, &note).await;
                }
            }
            if is_integration {
                Box::pin(self.end_integration_unit(key, ok)).await?;
            } else {
                Box::pin(self.end_card_loop(key, ended)).await?;
            }
        }
        let unit_run = self.run_ids.get(key);
        let (Some(value), Cp::Succeeded) = (value, state) else {
            return self.scoped((unit_run, None, unit_card_id), checked).await;
        };
        let card_code = unit_card_id
            .and_then(|id| self.state.cards.iter().find(|c| &c.id == id))
            .map(|c| c.code.as_str());
        let label = step.output_name.as_deref().unwrap_or(&step.title);
        let text = match &value {
            FlowValue::Text(text) => std::borrow::Cow::Borrowed(text.as_str()),
            FlowValue::Asset(file) => std::borrow::Cow::Borrowed(file.filename.as_str()),
            // A Data or Verdict answer reads as its JSON, not as Rust's debug text.
            FlowValue::Json(json) => std::borrow::Cow::Owned(json.to_string()),
            FlowValue::Skip | FlowValue::Workspace(_) => {
                std::borrow::Cow::Owned(format!("{value:?}"))
            }
        };
        let summary = if is_integration && ensure_no_secret(&text).is_err() {
            SECRET_FINDING_REPLACEMENT.to_owned()
        } else {
            text.chars().take(280).collect()
        };
        self.edit_turn(turn_id, |t, now| {
            t.outputs.push(TurnOutputRecord {
                id: generate_prefixed_ulid("out"),
                label: label.to_owned(),
                kind,
                summary: summary.clone(),
                card_code: card_code.map(str::to_owned),
                branch_or_path: None,
                status_badge: None,
                asset_hash: None,
                created_at_utc_ms: now,
            });
        })
        .await?;
        self.documents_out(key, label, step_branch).await;
        if key.card_id.is_none() {
            // The Size line is read from the answer first, also when the value is a file.
            let port = PortId::from(flow_contracts::ports::HARNESS_OUT_TEXT);
            let spec = out.and_then(|n| n.outputs.get(&port)).unwrap_or(&value);
            // Else the first answer of a writer that was asked for the line, in run order.
            let writers: BTreeSet<&NodeId> = self
                .graph
                .nodes
                .iter()
                .filter(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id))
                .filter(|n| step.check_by.as_ref() != Some(&n.id))
                .map(|n| &n.id)
                .collect();
            let answers = self
                .graph
                .nodes
                .iter()
                .filter(|n| writers.contains(&n.id))
                .filter_map(|n| {
                    let snap = ok?.nodes.iter().find(|s| s.node_id == n.id)?;
                    Some((&snap.node_id, snap.outputs.get(&port)?))
                });
            let skipped = flow_engine::prompt_composer::writers_fed_in_step(&self.graph, &step.id);
            let spec = crate::appetite_planning::size_answer(spec, answers, &skipped);
            Box::pin(self.resolve_from_spec(step, turn_id, spec, step_branch)).await;
        }
        self.scoped((self.run_ids.get(key), None, unit_card_id), checked)
            .await
    }

    /// Records the end of an attempt whose node called `ask_user`: counts its tokens and active
    /// interval, moves any pre-ask Git work onto the unit's branch and card checkout, transitions
    /// the unit to `UnitPhase::Asked` (freeing its parallel card slot without failing or blocking
    /// the card or spending its repair budget), and stages the next `Pending` checkpoint on disk.
    async fn finish_asking_run(
        &mut self,
        key: UnitKey,
        result: RunResult,
        branch: UnitBranchSlot,
        unit_run_id: Option<RunId>,
        asked_nodes: &[NodeId],
    ) -> Result<(), DaemonError> {
        let unit_card_id = self.unit_card_id(&key);
        // The step's values are kept as a finished run keeps them (CUSTOM): the step's last
        // node gives its output, by the agents' contracts when the step needs them.
        let step = self.state.turn(&key.turn_id).map(|t| t.step.clone());
        let contracts = if step_needs_agent_contracts(&self.graph, step.as_ref()) {
            let root = &self.store.paths().workspace_root;
            Box::pin(self.runs.agent_contracts(root))
                .await
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        let others = self.folder_branches.remove(&key).unwrap_or_default();
        if let Ok(details) = &result {
            let (run_id, status) = (&details.summary.run_id, details.summary.status);
            let event = SessionEvent::StepRunFinished {
                turn_id: key.turn_id.clone(),
                run_id: run_id.clone(),
                status,
            };
            let (graph, step) = (&self.graph, step.as_ref());
            keep_outputs(&mut self.entry, graph, step, &contracts, details);
            self.record_usage_and_assets(&key, details).await?;
            if let Some(card_id) = &unit_card_id {
                Box::pin(self.record_card_run(card_id, run_id)).await;
            }
            self.scoped((Some(run_id), None, unit_card_id.as_ref()), event)
                .await?;
            // In each other folder too, from that folder's own refs.
            for branch in branch.as_ref().into_iter().chain(&others) {
                let folder = branch.extra.then_some(branch.folder_id.as_str());
                let snaps = asking_run_snapshots(&branch.repo, run_id, &self.graph, folder).await;
                if !snaps.is_empty() {
                    let mut ask_details = details.clone();
                    ask_details.result_branches = Some(snaps);
                    let delivery = self.runs.delivery_driver();
                    let moved = move_unit_branch(
                        &delivery,
                        branch,
                        &ask_details,
                        asked_nodes.last(),
                        &self.graph,
                    )
                    .await;
                    match moved {
                        Ok(mut moved) => {
                            if let Some(text) = moved.note.take() {
                                self.push_turn_activity(&key.turn_id, &text).await?;
                            }
                            // What it put on the branch before asking is recorded as well.
                            let (card, last) = (unit_card_id.as_ref(), asked_nodes.last());
                            let changed = self.record_changes(
                                &key,
                                card,
                                branch,
                                &ask_details,
                                moved,
                                last.cloned(),
                            );
                            Box::pin(changed).await;
                        }
                        Err(reason) => {
                            tracing::warn!(
                                session = %self.sid,
                                run_id = %run_id,
                                %reason,
                                "pre-ask branch work was not moved onto unit branch"
                            );
                        }
                    }
                }
            }
        }
        self.say_pictures_asked(&key, unit_run_id.as_ref()).await?;
        self.apply(EngineEvent::QuestionsAsked { key: key.clone() })?;
        self.save_attempt(&key, Cp::Failed, None, None).await?;
        let slot = (key.turn_id.clone(), key.card_id.clone());
        let round = self.state.units.get(&slot).map(|u| u.round);
        self.store
            .db()
            .save_checkpoint(&SessionCheckpoint {
                session_id: self.sid.clone(),
                turn_id: key.turn_id.clone(),
                card_id: key.card_id.clone(),
                attempt: key.attempt.saturating_add(1),
                state: Cp::Pending,
                run_id: None,
                output_validation: Vec::new(),
                error: None,
                verdict_approved: None,
                ended_by: None,
                round,
                base_sha: None,
                folder_bases: None,
                updated_at_utc_ms: now_utc_ms(),
            })
            .await?;
        if let Some(run_id) = unit_run_id {
            self.picks_up.insert(slot, run_id);
        }
        Ok(())
    }

    /// Says on the turn which pictures the run asked the person for (so the session's time moves
    /// and its waiting line shows at once); nothing for a run that asked only questions.
    pub(super) async fn say_pictures_asked(
        &mut self,
        key: &UnitKey,
        run_id: Option<&RunId>,
    ) -> Result<(), DaemonError> {
        let Some(run_id) = run_id else {
            return Ok(());
        };
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM picture_requests WHERE run_id = ?1 AND state = 'pending'
             ORDER BY asked_at_utc_ms ASC, rowid ASC",
        )
        .bind(run_id.as_str())
        .fetch_all(self.store.db().pool())
        .await?;
        if names.is_empty() {
            return Ok(());
        }
        let card = (key.card_id.as_ref())
            .and_then(|id| self.state.cards.iter().find(|c| &c.id == id))
            .map(|c| format!("{} asked", c.code));
        let text = format!(
            "{} for a picture: {}",
            card.as_deref().unwrap_or("Asked"),
            names.join(", ")
        );
        self.push_turn_activity(&key.turn_id, &text).await
    }

    /// Records what a reviewing attempt that passed its check decided on the card (for a
    /// whole-step review, every card it covered). A rejection sends them back, which counts.
    /// An approval that finishes a card merges it into the session branch first; a card its
    /// agent must fix (forbidden files, conflicts) turns the approval into a rejection. One
    /// only the user can unblock stays approved and waits in Blocked (`merge_before_done`).
    pub(super) async fn give_verdict(
        &mut self,
        key: &UnitKey,
        approved: bool,
        finding: Option<String>,
    ) -> Result<(), DaemonError> {
        let mut approved = approved;
        if approved {
            let given = [EngineEvent::VerdictGiven {
                key: key.clone(),
                approved,
            }];
            approved = self
                .merge_done_cards(&key.turn_id, &given)
                .await?
                .is_empty();
        }
        self.apply(EngineEvent::VerdictGiven {
            key: key.clone(),
            approved,
        })?;
        let reviewed: Vec<_> = if let Some(card_id) = &key.card_id {
            vec![card_id.clone()]
        } else {
            let review = self.state.turn(&key.turn_id);
            let covered = |c: &&EngineCard| review.is_some_and(|r| self.state.covered(r, &c.id));
            let cards = self.state.open_cards().filter(covered);
            cards.map(|c| c.id.clone()).collect()
        };
        // The verdict is the cards' QA result, which YOLO approves them on. On a step that holds
        // each card at a gate of its own it only advises: the person's decision there counts.
        if self
            .state
            .turn(&key.turn_id)
            .is_some_and(PlannedTurn::gates_cards)
        {
            return Ok(());
        }
        // A whole review's rejecting verdict moves each covered card waiting in Human review
        // back to In progress with the review's finding so it does not sit in Human review
        // through the next round's rework.
        if !approved && key.card_id.is_none() {
            for card_id in &reviewed {
                // Only a card that goes back counts a send back; one that cannot move (it is
                // not in Human review) keeps the rejection as its QA result and nothing else.
                let mark = |s: &mut Session, went_back: bool| {
                    if let Some(c) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                        c.qa_passed = Some(false);
                        if went_back {
                            c.sent_back_count = c.sent_back_count.saturating_add(1);
                        }
                    }
                };
                let moved = self.move_card(
                    card_id,
                    CardMoveReason::SentBack,
                    Mover::Run,
                    finding.clone(),
                    None,
                    |s| mark(s, true),
                );
                if moved_or_gone(Box::pin(moved).await)? == Some(false) {
                    self.edit(|s| mark(s, false)).await?;
                }
            }
            return Ok(());
        }
        self.edit(|s| {
            for c in s.cards.iter_mut().filter(|c| reviewed.contains(&c.id)) {
                c.qa_passed = Some(approved);
                if !approved {
                    c.sent_back_count = c.sent_back_count.saturating_add(1);
                }
            }
        })
        .await
    }

    /// With the spec step's output in: the size it names becomes the session's when the
    /// session is held to none yet (Medium when it names none). An answer that names no size
    /// sends the driver to the specification document. A failure is only logged.
    pub(super) async fn resolve_from_spec(
        &self,
        step: &FlowTurnDef,
        turn_id: &TurnId,
        value: &FlowValue,
        branch: Option<&crate::appetite_planning::StepBranch>,
    ) {
        use crate::appetite_planning::{awaits_size, size_in_documents};
        let mut size = match value {
            FlowValue::Text(text) => flow_engine::session_engine::appetite::parse_size_header(text),
            FlowValue::Asset(_)
            | FlowValue::Json(_)
            | FlowValue::Workspace(_)
            | FlowValue::Skip => None,
        };
        let session = match size {
            None => self.session().await.ok(),
            Some(_) => None,
        };
        if let Some(session) = session.filter(|s| awaits_size(s, &step.id)) {
            // A plain folder's file counts only if it changed since the step started.
            let turn = session.turns.iter().find(|t| &t.id == turn_id);
            let started = turn.and_then(|t| t.started_at_utc_ms);
            let known = async {
                let declared =
                    documents_of_record_paths(&self.agent_contracts(Some(&step.id)).await?);
                let storage = SessionStorage::of(self.store.paths(), &self.sid)?;
                // The documents this turn captured, as `capture_unit_documents` lists them.
                let filter = ArtifactFilter {
                    session_id: Some(self.sid.clone()),
                    turn_id: Some(turn_id.clone()),
                    artifact_type: Some(flow_contracts::ArtifactType::Document),
                    ..ArtifactFilter::default()
                };
                let listed = self.store.db().list_artifacts(&filter).await;
                let captured = (listed.map_err(|e| e.to_string())?.into_iter())
                    .map(|a| a.relative_path)
                    .collect::<BTreeSet<String>>();
                Ok::<_, String>(((declared, captured), storage.read_docs().await?))
            };
            let ((declared, captured), docs) = Box::pin(known).await.unwrap_or_else(|why| {
                tracing::warn!(session = %self.sid, error = %why, "the documents were not read");
                ((Vec::new(), BTreeSet::new()), BTreeMap::new())
            });
            let root = &self.store.paths().workspace_root;
            let known = (declared.as_slice(), &captured);
            let read = size_in_documents(step, &self.graph, known, &docs, root, branch, started);
            size = Box::pin(read).await;
        }
        let stored = self.try_edit(|s| {
            Ok(crate::appetite_planning::resolve_from_spec(s, &step.id, size).is_some())
        });
        if let Err(err) = Box::pin(stored).await {
            tracing::warn!(session = %self.sid, error = %err, "appetite not kept");
        }
    }

    /// Adds what the run's nodes of this step spent to the turn and to each of its agents, and
    /// the files they produced (asset outputs and the turn's artifacts) to the session's assets.
    pub(super) async fn record_usage_and_assets(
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
                    | NodeKind::Router { .. }
                    | NodeKind::SubFlow { .. } => None,
                })
        };
        let spent: Vec<_> = (details.nodes.iter())
            .filter_map(|n| Some((agent_of(&n.node_id)?, n.token_usage)))
            .collect();
        // What the CLIs reported, "not reported" kept (FTR-USAGE), from the run's usage records.
        let pool = self.store.db().pool();
        let run_id = &details.summary.run_id;
        let reported: Vec<_> = (crate::usage_db::reported_by_node(pool, run_id).await)
            .map_err(DaemonError::from)?
            .into_iter()
            .filter_map(|(node, tokens)| Some((agent_of(&node)?, tokens)))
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
        // The time each agent of the step waited in line for a place to run, kept apart from
        // its working time on the timeline.
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: Some(details.summary.run_id.clone()),
        };
        let events = self.store.db().event_store();
        let waits: Vec<_> = (events.replay(&filter, 0, u32::MAX).await?.into_iter())
            .filter_map(|e| {
                let EventPayload::Session(SessionEvent::NodeQueueAdmitted {
                    node_id,
                    waited_ms,
                    ..
                }) = e.payload
                else {
                    return None;
                };
                let waited = i64::try_from(waited_ms).ok().filter(|w| *w > 0)?;
                Some((agent_of(&node_id)?, node_id, e.ts_utc_ms, waited))
            })
            .collect();
        let turn_id = &key.turn_id;
        let unit_card = self.unit_card_id(key);
        let card_id = unit_card.as_ref();
        self.edit(|s| {
            let card_code = (s.cards.iter())
                .find(|c| Some(&c.id) == card_id)
                .map(|c| c.code.clone());
            let names = (s.turns.iter().find(|t| &t.id == turn_id)).map(|t| t.agents.as_slice());
            for (agent_id, node_id, admitted_at, waited) in &waits {
                let named = (names.unwrap_or_default().iter())
                    .find(|a| agent_id.is_some() && &a.agent_id == agent_id);
                s.timeline.push(SessionTimelineSpan {
                    id: generate_prefixed_ulid("spn"),
                    agent_name: named.map_or_else(|| node_id.to_string(), |a| a.agent_name.clone()),
                    turn_id: Some(turn_id.clone()),
                    card_code: card_code.clone(),
                    kind: TimelineSpanKind::QueueWait,
                    label: "In line for a place".to_owned(),
                    start_utc_ms: admitted_at.saturating_sub(*waited),
                    end_utc_ms: *admitted_at,
                    override_audit: None,
                });
            }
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
            for (agent_id, tokens) in &reported {
                let agent = turn.agents.iter_mut().find(|a| &a.agent_id == agent_id);
                if let Some(agent) = agent.filter(|_| agent_id.is_some()) {
                    let into = agent.reported_tokens.get_or_insert_default();
                    flow_engine::usage_rules::add_reported(into, tokens);
                }
            }
        })
        .await
    }
}

/// The start of a long reason (Git's own words can run long), which the turn keeps; the run
/// keeps all of it.
pub(super) fn clip_reason(text: String) -> String {
    match text.char_indices().nth(MAX_REASON_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

pub(super) fn add_tokens(total: &mut TokenUsage, used: TokenUsage) {
    total.input_tokens = total.input_tokens.saturating_add(used.input_tokens);
    total.output_tokens = total.output_tokens.saturating_add(used.output_tokens);
}

pub(super) fn asset_kind(mime: &str) -> AssetKind {
    match mime.split('/').next() {
        Some("text") => AssetKind::Text,
        Some("image") => AssetKind::Image,
        Some("video") => AssetKind::Video,
        _ => AssetKind::Binary,
    }
}

/// A send back's note followed by the open comments' brief, either alone when the other is empty.
pub(super) fn with_comments(note: String, brief: String) -> String {
    match (note.trim().is_empty(), brief.is_empty()) {
        (_, true) => note,
        (true, false) => brief,
        (false, false) => format!("{}\n\n{brief}", note.trim()),
    }
}

/// The fields `step` asks for of what the session was asked (`asked`) that it does not have.
pub(super) fn asked_missing(step: &FlowTurnDef, asked: String) -> Vec<String> {
    missing_fields(step_input(step, FLOW_INPUT_SOURCE), &FlowValue::Text(asked))
}

/// One line per value a step asked fields of and did not get them all from: the field names
/// only, never a value. `asked` are those of what the session was asked; `handed` are by the
/// node and port that handed the value on (labelled by `graph`'s node).
pub(super) fn missing_lines(
    graph: &FlowGraph,
    asked: Vec<String>,
    handed: &BTreeMap<(NodeId, PortId), Vec<String>>,
) -> Vec<String> {
    let mut by_source: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if !asked.is_empty() {
        by_source.insert("what you asked for".to_owned(), asked);
    }
    for ((node, _), fields) in handed {
        let found = graph.nodes.iter().find(|n| &n.id == node);
        let label = found.map_or(node.as_str(), |n| n.label.as_str());
        let names = by_source
            .entry(format!("the output of '{label}'"))
            .or_default();
        names.extend(fields.iter().cloned());
    }
    (by_source.into_iter())
        .map(|(source, fields)| {
            let mut names: Vec<&str> = Vec::new();
            for name in fields.iter().map(|f| f.trim()) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            format!(
                "Not found in {source}: {}. The step goes on without them",
                names.join(", ")
            )
        })
        .collect()
}

pub(super) fn node_output_kind(
    node: &flow_contracts::FlowNode,
    step_id: &StepId,
    agents: &BTreeMap<AgentId, OutputContract>,
) -> Option<OutputKind> {
    if let Some(kind) = node
        .ui_meta
        .as_ref()
        .and_then(|m| m.turn_tasks.as_deref())
        .and_then(|tasks| tasks.iter().find(|t| &t.turn_id == step_id))
        .and_then(|t| t.output_kind)
    {
        return Some(kind);
    }
    match &node.kind {
        NodeKind::Code { output_kind, .. } | NodeKind::SubFlow { output_kind, .. } => {
            Some(*output_kind)
        }
        NodeKind::Agent {
            agent_id,
            required_output,
            ..
        } => required_output
            .filter(|k| *k != OutputKind::Any)
            .or_else(|| {
                agent_id
                    .as_ref()
                    .and_then(|id| agents.get(id))
                    .map(OutputContract::kind)
            })
            .or(*required_output),
        NodeKind::Harness { agent_id, .. } => agent_id
            .as_ref()
            .and_then(|id| agents.get(id))
            .map(OutputContract::kind),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. } => None,
    }
}

/// Whether `node` is switched off in the flow graph itself (`ui_meta.enabled`,
/// `ui_meta.override_patch.enabled`, or `NodeKind::Agent` overrides).
#[must_use]
pub fn node_is_disabled(node: &flow_contracts::FlowNode) -> bool {
    let ui = node.ui_meta.as_ref();
    ui.and_then(|m| m.enabled) == Some(false)
        || ui
            .and_then(|m| m.override_patch.as_ref())
            .and_then(|o| o.enabled)
            == Some(false)
        || match &node.kind {
            NodeKind::Agent {
                overrides: Some(ov),
                ..
            } => ov.enabled == Some(false),
            NodeKind::Agent {
                overrides: None, ..
            }
            | NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => false,
        }
}

pub(super) fn step_needs_agent_contracts(graph: &FlowGraph, step: Option<&FlowTurnDef>) -> bool {
    let Some(step) = step.filter(|s| s.output_kind.is_some()) else {
        return false;
    };
    let off =
        |n: &flow_contracts::FlowNode| node_is_disabled(n) || step.check_by.as_ref() == Some(&n.id);
    flow_engine::custom_turns::step_last_nodes(graph, &step.id, &off).len() > 1
}

pub(super) fn ordered_step_last_nodes<'a>(
    graph: &'a FlowGraph,
    step: &FlowTurnDef,
    agents: &BTreeMap<AgentId, OutputContract>,
    disabled: &dyn Fn(&flow_contracts::FlowNode) -> bool,
) -> Vec<&'a flow_contracts::FlowNode> {
    let off = |n: &flow_contracts::FlowNode| {
        disabled(n) || node_is_disabled(n) || step.check_by.as_ref() == Some(&n.id)
    };
    let last = flow_engine::custom_turns::step_last_nodes(graph, &step.id, &off);
    let Some(wanted) = step.output_kind else {
        return last;
    };
    let (mut matched, mut rest): (Vec<_>, Vec<_>) = last
        .into_iter()
        .partition(|n| node_output_kind(n, &step.id, agents) == Some(wanted));
    matched.append(&mut rest);
    matched
}

/// The node of `graph` that gives `step`'s value: one of [`flow_engine::custom_turns::step_last_nodes`]
/// (never a loop controller, a router, `step.check_by`, or a node `disabled` marks off); with
/// several last nodes, the first by `graph.nodes` order whose output kind matches
/// `step.output_kind`, else the first of them.
#[must_use]
pub fn step_value_node<'a>(
    graph: &'a FlowGraph,
    step: &FlowTurnDef,
    agents: &BTreeMap<AgentId, OutputContract>,
    disabled: &dyn Fn(&flow_contracts::FlowNode) -> bool,
) -> Option<&'a flow_contracts::FlowNode> {
    ordered_step_last_nodes(graph, step, agents, disabled)
        .into_iter()
        .next()
}

pub(super) fn pick_step_output_snapshot<'a>(
    graph: &FlowGraph,
    step: &FlowTurnDef,
    agents: &BTreeMap<AgentId, OutputContract>,
    details: &'a RunDetailsResponse,
) -> Option<&'a flow_contracts::NodeExecutionSnapshot> {
    let candidates = ordered_step_last_nodes(graph, step, agents, &node_is_disabled);
    let has_output = |s: &&flow_contracts::NodeExecutionSnapshot| {
        !s.outputs.is_empty() && !s.outputs.values().all(FlowValue::is_skip)
    };
    candidates
        .iter()
        .find_map(|n| {
            details
                .nodes
                .iter()
                .find(|s| s.node_id == n.id && has_output(s))
        })
        .or_else(|| {
            candidates.iter().find_map(|n| {
                details
                    .nodes
                    .iter()
                    .find(|s| s.node_id == n.id && !s.outputs.is_empty())
            })
        })
}

/// The files the asset collector kept in `run` for the nodes of `step`, those of `first` before
/// the others: read only, each once by its bytes, its name masked as the store masks a file's
/// name (MASKING). A store that cannot be read gives none, and the check then says so.
pub(super) async fn kept_step_files(
    db: &WorkspaceDb,
    graph: &FlowGraph,
    step: &FlowTurnDef,
    run: &RunId,
    first: Option<&NodeId>,
) -> Vec<flow_contracts::AssetHandle> {
    let in_step = (graph.nodes.iter())
        .filter(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id))
        .map(|n| &n.id)
        .filter(|id| Some(*id) != first);
    let mut files = Vec::new();
    for node in first.into_iter().chain(in_step) {
        match db.list_run_assets(run, node).await {
            Ok(rows) => files.extend(rows.into_iter().map(|r| r.file)),
            Err(err) => tracing::warn!(%run, %node, error = %err, "kept files not read"),
        }
    }
    files_not_in(None, files)
}

/// `files` without the one `value` holds and without repeats (by bytes), in their order, each
/// name masked (MASKING).
pub(super) fn files_not_in(
    value: Option<&FlowValue>,
    files: Vec<flow_contracts::AssetHandle>,
) -> Vec<flow_contracts::AssetHandle> {
    let mut seen: BTreeSet<Blake3Hash> = BTreeSet::new();
    if let Some(FlowValue::Asset(held)) = value {
        seen.insert(held.hash.clone());
    }
    (files.into_iter())
        .filter(|f| seen.insert(f.hash.clone()))
        .map(|mut f| {
            f.filename = flow_engine::mask_secrets(&f.filename).into_owned();
            f
        })
        .collect()
}

pub(super) fn keep_outputs(
    entry: &mut EntryInputs,
    graph: &FlowGraph,
    step: Option<&FlowTurnDef>,
    agents: &BTreeMap<AgentId, OutputContract>,
    details: &RunDetailsResponse,
) {
    let Some(step) = step else {
        for node in &details.nodes {
            for (port, value) in &node.outputs {
                entry.insert((node.node_id.clone(), port.clone()), value.clone());
            }
        }
        return;
    };
    let kind = step.output_kind.unwrap_or(OutputKind::Any);
    let off =
        |n: &flow_contracts::FlowNode| node_is_disabled(n) || step.check_by.as_ref() == Some(&n.id);
    let last_ids: BTreeSet<&NodeId> =
        flow_engine::custom_turns::step_last_nodes(graph, &step.id, &off)
            .into_iter()
            .map(|n| &n.id)
            .collect();
    let winner = pick_step_output_snapshot(graph, step, agents, details);
    let winner_id = winner.map(|n| &n.node_id);
    let step_val = winner.and_then(|n| step_value(kind, &n.outputs));
    let routers_in_step: BTreeSet<&NodeId> = (graph.nodes.iter())
        .filter(|n| {
            matches!(n.kind, NodeKind::Router { .. })
                && n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
        })
        .map(|n| &n.id)
        .collect();
    for node in &details.nodes {
        if last_ids.contains(&node.node_id) && Some(&node.node_id) != winner_id {
            entry.retain(|(id, _), v| id != &node.node_id || matches!(v, FlowValue::Workspace(_)));
            for (port, value) in &node.outputs {
                if matches!(value, FlowValue::Workspace(_)) {
                    entry.insert((node.node_id.clone(), port.clone()), value.clone());
                }
            }
            continue;
        }
        for (port, value) in &node.outputs {
            let stored = if routers_in_step.contains(&node.node_id)
                && !value.is_skip()
                && !matches!(value, FlowValue::Workspace(_))
            {
                step_val.as_ref().unwrap_or(value).clone()
            } else {
                value.clone()
            };
            entry.insert((node.node_id.clone(), port.clone()), stored);
        }
        if Some(&node.node_id) == winner_id
            && let Some(val) = &step_val
        {
            entry.insert(
                (
                    node.node_id.clone(),
                    PortId::from(flow_contracts::ports::HARNESS_OUT_RESULT),
                ),
                val.clone(),
            );
        }
    }
}

/// Routes cross-step text/JSON stand-in handoffs targeting an agent's `feedback` port onto its
/// `prompt` port when nothing else feeds `prompt` and no loop feeds `feedback`, so flows wiring
/// `result -> feedback` or `text -> feedback` across steps deliver the step value to the prompt.
pub(super) fn promote_feedback_handoffs(graph: &mut FlowGraph) {
    let prompt = PortId::from(flow_contracts::ports::HARNESS_IN_PROMPT);
    let feedback = PortId::from(flow_contracts::ports::HARNESS_IN_FEEDBACK);
    let start_ids: BTreeSet<NodeId> = (graph.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::Start {}))
        .map(|n| n.id.clone())
        .collect();
    let loop_ids: BTreeSet<NodeId> = (graph.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::LoopController { .. }))
        .map(|n| n.id.clone())
        .collect();
    let stand_in_texts: BTreeMap<NodeId, String> = (graph.nodes.iter())
        .filter(|n| n.ui_meta.is_none())
        .filter_map(|n| match &n.kind {
            NodeKind::Input {
                value: FlowValue::Text(s),
            } => Some((n.id.clone(), s.clone())),
            NodeKind::Input {
                value: FlowValue::Json(v),
            } => Some((n.id.clone(), v.to_string())),
            NodeKind::Input { .. }
            | NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => None,
        })
        .collect();
    if stand_in_texts.is_empty() {
        return;
    }
    let eligible: BTreeSet<NodeId> = (graph.nodes.iter())
        .filter(|n| matches!(n.kind, NodeKind::Agent { .. }))
        .filter(|n| {
            let has_prompt_in = (graph.edges.iter()).any(|e| {
                e.kind == flow_contracts::EdgeKind::Forward
                    && e.target_node == n.id
                    && e.target_port == prompt
                    && !start_ids.contains(&e.source_node)
            });
            let has_loop_fb = (graph.edges.iter()).any(|e| {
                e.target_node == n.id
                    && e.target_port == feedback
                    && loop_ids.contains(&e.source_node)
            });
            !has_prompt_in && !has_loop_fb
        })
        .map(|n| n.id.clone())
        .collect();
    if eligible.is_empty() {
        return;
    }
    let mut promoted_idx = BTreeSet::new();
    let mut promoted_src = BTreeSet::new();
    for (idx, edge) in graph.edges.iter().enumerate() {
        if edge.kind == flow_contracts::EdgeKind::Forward
            && edge.target_port == feedback
            && eligible.contains(&edge.target_node)
            && stand_in_texts.contains_key(&edge.source_node)
        {
            promoted_idx.insert(idx);
            promoted_src.insert(edge.source_node.clone());
        }
    }
    let shared_src: BTreeSet<NodeId> = (graph.edges.iter().enumerate())
        .filter(|(idx, e)| !promoted_idx.contains(idx) && promoted_src.contains(&e.source_node))
        .map(|(_, e)| e.source_node.clone())
        .collect();
    for src_id in &promoted_src {
        let Some(text) = stand_in_texts.get(src_id) else {
            continue;
        };
        if shared_src.contains(src_id) {
            if let Some(orig) = graph.nodes.iter().find(|n| &n.id == src_id).cloned() {
                let mut copy = orig;
                copy.id = NodeId::from(format!("{src_id}__prompt"));
                copy.kind = NodeKind::Input {
                    value: FlowValue::Text(text.clone()),
                };
                for port in &mut copy.outputs {
                    port.data_type = flow_contracts::PortDataType::Text;
                }
                graph.nodes.push(copy);
            }
        } else if let Some(node) = graph.nodes.iter_mut().find(|n| &n.id == src_id) {
            node.kind = NodeKind::Input {
                value: FlowValue::Text(text.clone()),
            };
            for port in &mut node.outputs {
                port.data_type = flow_contracts::PortDataType::Text;
            }
        }
    }
    for idx in promoted_idx {
        if let Some(edge) = graph.edges.get_mut(idx) {
            if shared_src.contains(&edge.source_node) {
                edge.source_node = NodeId::from(format!("{}__prompt", edge.source_node));
            }
            edge.target_port = prompt.clone();
        }
    }
}

/// A card's round and round limit once a unit starts with `limit` (its step's loop): round 1 of
/// it, or `now` unchanged for a step with no loop (the rounds another step counted stay).
/// The plain finding carried by a rejecting verdict output, with a leading `rejected`
/// marker stripped when prose follows it.
pub(super) fn verdict_finding(value: Option<&FlowValue>) -> Option<String> {
    verdict_note(value, false)
}

/// The plain prose carried by a verdict output, stripping a leading `approved` or `rejected`
/// marker when prose follows it. For an approval with no prose, returns `None`.
pub(crate) fn verdict_note(value: Option<&FlowValue>, approved: bool) -> Option<String> {
    let raw = match value? {
        FlowValue::Text(text) => text.trim().to_owned(),
        FlowValue::Json(json) => {
            if let Some(s) = json
                .get("summary")
                .or_else(|| json.get("reason"))
                .or_else(|| json.get("finding"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                s.to_owned()
            } else if approved {
                return None;
            } else {
                json.to_string()
            }
        }
        FlowValue::Asset(_) | FlowValue::Skip | FlowValue::Workspace(_) => return None,
    };
    if raw.is_empty() {
        return None;
    }
    let stripped = if approved {
        raw.strip_prefix("approved")
            .or_else(|| raw.strip_prefix("Approved"))
            .or_else(|| raw.strip_prefix("APPROVED"))
    } else {
        raw.strip_prefix("rejected")
            .or_else(|| raw.strip_prefix("Rejected"))
            .or_else(|| raw.strip_prefix("REJECTED"))
    }
    .map(|rest| {
        rest.trim_start_matches([':', '-', '.', ' ', '\t', '\r', '\n'])
            .trim()
    });
    let body = match stripped {
        Some(rest) if !rest.is_empty() => rest,
        Some(_) if approved => return None,
        Some(_) | None => raw.as_str(),
    };
    Some(clip_reason(body.to_owned()))
}

/// The next event of the store that starts a node of a watched per-card run; `None` when the
/// subscription lagged or closed (the caller reads the runs again from the store). Pending
/// while nothing is subscribed.
pub(super) async fn next_round_event(
    rounds: &mut Option<broadcast::Receiver<StoredEvent>>,
    watched: &BTreeMap<RunId, CardRun>,
) -> Option<StoredEvent> {
    let Some(rx) = rounds.as_mut() else {
        return std::future::pending().await;
    };
    loop {
        match rx.recv().await {
            Ok(event) => {
                let ours = event
                    .run_id
                    .as_ref()
                    .is_some_and(|r| watched.contains_key(r));
                let starts = matches!(
                    &event.payload,
                    EventPayload::Run(RunEvent::NodeStateChanged {
                        status: NodeRunStatus::Running,
                        ..
                    })
                );
                if ours && starts {
                    return Some(event);
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => return None,
            Err(broadcast::error::RecvError::Closed) => {
                *rounds = None;
                return None;
            }
        }
    }
}

pub(super) async fn wait_for_run(runs: &RunManager, run_id: &RunId) -> RunResult {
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
pub(crate) fn contract_for(kind: OutputKind) -> OutputContract {
    let tag = format!("{kind:?}").to_lowercase();
    let plain = serde_json::json!({"kind": tag, "expected_files": [], "accepted_mimes": []});
    serde_json::from_value(plain).unwrap_or(OutputContract::Any)
}

#[cfg(test)]
mod kept_asset_tests {
    use super::*;

    fn file(bytes: &str, filename: &str) -> flow_contracts::AssetHandle {
        flow_contracts::AssetHandle {
            hash: Blake3Hash::new(blake3::hash(bytes.as_bytes()).to_hex().to_string()),
            kind: AssetKind::Image,
            mime: "image/png".to_owned(),
            size_bytes: 1,
            filename: filename.to_owned(),
            producer_node: NodeId::from("agent-code"),
        }
    }

    #[test]
    fn the_files_a_collector_kept_pass_an_asset_steps_check_each_once_and_masked() {
        let check = output_check_for(OutputKind::Asset);
        let checked = |value: Option<FlowValue>, assets| {
            let evidence = OutputEvidence {
                assets,
                ..OutputEvidence::default()
            };
            let contract = contract_for(OutputKind::Asset);
            (check.check(&OutputCheckContext {
                contract,
                value,
                evidence,
            }))
            .findings
        };
        assert!(!checked(None, Vec::new()).is_empty(), "no file, no pass");
        let key = format!("{}{}", "sk-", "a1".repeat(12));
        let hero = file("hero", "hero.png");
        let kept = vec![hero.clone(), file("tiles", &key), hero.clone()];
        // The step's own `asset` port holds the hero: the evidence adds only the other file.
        let value = Some(FlowValue::Asset(hero));
        let more = files_not_in(value.as_ref(), kept);
        assert_eq!(more.len(), 1);
        assert!(more.iter().all(|f| !f.filename.contains(&key)), "{more:?}");
        assert!(checked(None, more.clone()).is_empty());
        assert!(checked(value, more).is_empty());
    }
}
