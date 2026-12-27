//! The session driver: one Tokio task per active session carries out what the pure engine
//! ([`decide`]) asks, runs each step slice through [`RunManager`] (FlowCoordinator and the
//! invocation runner) and records events (stored before broadcast) and checkpoints.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use axum::http::StatusCode;

use crate::card_git::{CardCommitsCache, announce_card_git, read_card_git};
use flow_contracts::{
    APP_BRANCH_PREFIX, Actor, AgentId, ArtifactFilter, AssetKind, AttemptEnd, Blake3Hash,
    BoardColumn, BreakReason, CardExecutionState as Cp, CardFolderCommits, CardId, CardKind,
    CardMoveReason, CardSize, CardWorktree, CommitAuthorMode, ContractError, DeliverRequest,
    DeliveryDriver, DeliveryId, DeliveryOutcome, DeliveryRecord, EventFilter, EventPayload,
    EventStore, FLOW_INPUT_SOURCE, FindingSeverity, FlowEngineBackend, FlowGateRole, FlowGraph,
    FlowSettings, FlowTurnDef, FlowValue, FolderAccessMode, FolderDeliveryResult,
    GateDecisionRecord, GateKind, GitIdentitySource, HarnessId, LinkedFolder, MergeCardRequest,
    MergeOutcome, NewEvent, NodeId, NodeKind, NodeRunStatus, NotificationKind, OutputCheckContext,
    OutputCheckResult, OutputContract, OutputEvidence, OutputFinding, OutputKind,
    OutputValidationRecord, PictureRequest, PictureRequestState, PortId, QuotaStatus,
    RoundTeamSummary, RunDetailsResponse, RunEvent, RunId, RunKeyScope, RunResultBranch, RunStatus,
    Session, SessionAssetRecord, SessionBranch, SessionCard, SessionCheckpoint, SessionCommand,
    SessionEvent, SessionId, SessionNodeOverride, SessionStatus, SessionTimelineSpan, SessionTurn,
    SpecCheckAttempt, StepId, StoredEvent, StructuredCardDraft, TakeBackBlocked, TakeBackOutcome,
    TakeBackRequest, TakenBackMark, TimelineSpanKind, TokenUsage, ToolGrantSet, TurnId,
    TurnOutputRecord, TurnStatus, UpdateSessionCardRequest, YoloConfig, card_branch_name,
    documents_of_record_paths, generate_prefixed_ulid, now_utc_ms, session_branch_name,
    session_runtime::{CardDependencyEdit, GateDecision, GateId, OpenGate, PauseReason},
    session_short_hash,
};
use flow_contracts::{
    BreakRule, LimitKind, RoundEnding, STOP_REASON_MAX_CHARS, SessionStop, StopCause, StopWhen,
};
use flow_contracts::{ChangeSetId, ChangeSetRecord, ContextNodeValue, StepInputDef};
use flow_engine::{
    CodeOutputCheck, PathChange, TurnRoundFlowEngine,
    asset_collection::stray_asset_findings,
    asset_paths::effective_asset_paths,
    break_rules::eval_break_rules,
    coordinator::continuations_restarting_with_loop,
    evaluate_added_paths,
    flow_context::context_snapshot,
    output_check_for, review_feeders,
    session_engine::{
        advice::{AdviserAdvice, AdviserVerdict, advisers, yolo_may_approve},
        card_loop::{
            CardLoop, LoopOutcome, card_loop, left_line_move, loop_outcome, once_without_checker,
            round_move, start_move,
        },
        cards::{
            CardLocked, MoveRefused, Mover, check_delete, check_edit, check_move_for, in_work,
        },
        change_sets::{delivered_change_sets, review_holding_delivery},
        custom_turns::{missing_fields, step_brief, step_input},
        decide::{EngineCommand, HoldReason, decide},
        delivery::{
            BringTargetStep, DeliveryCard, DeliveryDecision, DeliveryTrigger, DeliveryView, Reopen,
            branches_in_use, bring_target_in as engine_bring_target_in, decide_delivery,
            fix_cards_to_select, reopen_for_requeued, restore_reopen, round_integrated_trigger,
            round_left, select_fix_card,
        },
        first_version::{FirstVersionFacts, guard_card_delete, record_first_version},
        gates::{EngineGate, GateStep, cards_under_review, declared_gates, gate_step},
        integration::{
            FollowUp, IntegrationEnd, MAX_FOLLOW_UPS, follow_up_blocks_duplicate, follow_up_card,
            follow_ups, integration_card, integration_due, integration_end, integration_step,
            regression_of,
        },
        lifecycle::{GuardUsage, Lifecycle, LifecycleRequest, is_ended, transition},
        next_round_wait_ms,
        restore::{checkpoint_unit, logged_rounds},
        rounds::{
            AfterStep, RoundPlan, StepFacts, after_step, limit_reason, round_ending, round_plan,
        },
        routing::{
            card_run_graph, checks_owners, compute_round_team, merge_round_team,
            resolve_fix_card_owner, route_of,
        },
        run_graph::{session_run_graph, turn_steps},
        slice_compiler::{EntryInputs, ExternalTalk, compile_turn_slice, external_talk_peers},
        spec_check::{
            CHECK_NOT_RUN, CheckContext, CheckEffect, CheckEvent, CheckPhase, findings_comment,
            protectable_documents, refused_protected_edits, resume_phase, step_check,
        },
        state::{
            EngineCard, EngineEvent, PlannedTurn, SessionState, UnitKey, UnitPhase, read_verdict,
        },
        take_back::cards_to_mark,
        yolo::{YoloContext, auto_decide, delivery_waits},
    },
};
use flow_git_cas::{
    GitDeliveryDriver,
    delivery::{CardBranchDeletion, branch_changed_paths, read_branch_file, squashed_card_head},
    ensure_card_checkout, git_raw_below,
};
use futures_util::future::BoxFuture;
use tokio::{
    sync::{broadcast, oneshot},
    task::JoinSet,
};

use crate::{
    agent_executor::SessionRunContext,
    breakpoints_routes::{
        HeldBreakpoints, HoldUnit, SessionBreakpoints, hold_attempt, release_run,
    },
    db::WorkspaceDb,
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    gates_routes::{ALL_CARDS_DONE_SEND_BACK, Taken, decide_or_take_winner},
    limit_holds::active_holds,
    platform_routes::{PlatformHub, keeps_awake},
    recovery,
    round_compaction::{compact_old_rounds, trim_turn_items},
    round_outputs::load_checked_round_samples,
    rounds_db::round_tokens,
    run_manager::{PickUp, RunLaunch, RunManager},
    session_estimates,
    session_storage::{DocumentSync, SessionStorage},
    sessions_db::{
        apply_turn_status_transition, card_gate_closed_by, compute_session_status,
        finished_by_user, gate_closed_by, keeps_ended_status, make_turn_activity_item,
        next_card_code,
    },
    sessions_routes::{
        apply_card_drafts, card_refused, card_routing, load_probed_project_folders, locked_code,
        owner_routes, update_session_card_once,
    },
    subflow_driver::DELIVERED_BY_ITS_STEP,
    trial_runs::{extract_value_and_cards, step_value},
    workspace_stores::{ORPHANED_RUN_REASON, WorkspaceStore},
};

type RunResult = Result<RunDetailsResponse, String>;

/// What a driver pass works with besides its store: the runs, the breakpoints held, the asks of
/// routes and the platform.
type DriveWith<'a> = (
    &'a Arc<RunManager>,
    &'a Arc<HeldBreakpoints>,
    &'a Arc<AskQueue>,
    &'a Arc<PlatformHub>,
);

/// The sessions whose driver task is alive. The flag asks a live driver to go over its
/// session once more before it stops, so a wake-up is never lost.
#[derive(Clone)]
pub struct SessionDrivers {
    active: Arc<Mutex<HashMap<SessionId, bool>>>,
    controls: Arc<Mutex<HashMap<SessionId, Arc<tokio::sync::Mutex<()>>>>>,
    /// Sessions whose last pass stopped on a plan limit, and how many times holds cleared.
    parked: Arc<Mutex<(HashMap<SessionId, Parked>, u64)>>,
    /// The nodes held at a breakpoint now, across sessions.
    pub held: Arc<HeldBreakpoints>,
    /// The delivery work routes asked of each session's driver.
    asks: Arc<Mutex<HashMap<SessionId, Arc<AskQueue>>>>,
    /// The wait of each session between two rounds: when its next round is due, and the task
    /// that wakes its driver then ([`Self::wake_at`]).
    waits: Arc<Mutex<HashMap<SessionId, (i64, tokio::task::AbortHandle)>>>,
    /// The platform services: the keep-awake guard running sessions share, notifications.
    platform: Arc<PlatformHub>,
    /// The parked sessions the user was told about: once a plan limit, not at every wake.
    limit_told: Arc<Mutex<BTreeSet<SessionId>>>,
}

/// Over the fake platform ([`PlatformHub::default`]), for tests only.
#[cfg(any(test, feature = "test-support"))]
impl Default for SessionDrivers {
    fn default() -> Self {
        Self::with_platform(Arc::default())
    }
}

/// What a session's driver answers a route that asked it for delivery work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReturnCardOutcome {
    Returned,
    StagedPendingConfirm,
}

pub(crate) enum Answer {
    Delivered(FolderDeliveryResult),
    BroughtIn(MergeOutcome),
    Tidied(Vec<String>),
    /// The documents were committed, or the failure was said on the turn.
    Committed,
    /// The card was deleted, or why it was not: a refusal code and its reason.
    CardDeleted(Result<(), DriverRefusal>),
    /// The delivery's record with its taken-back mark, or why nothing was changed.
    TakenBack(Result<DeliveryRecord, DriverRefusal>),
    /// The cards went back to the Backlog (put back after a take-back, returned by a person,
    /// or staged for Board confirmation from chat), or why none did.
    Requeued(Result<ReturnCardOutcome, DriverRefusal>),
    /// The folders the new timing made due were delivered; a failure was said on the session.
    TimingApplied,
    /// A person's change of a card (an edit, a merge tried again) was made, or why not.
    CardChanged(Result<(), Spec002ApiError>),
    /// No card or step work of the session is going on, or what is ([`Driver::work_settled`]).
    Settled(Result<(), DriverRefusal>),
}

/// Why the driver changed nothing: a refusal code (a route answers it as 409) and its reason.
pub(crate) type DriverRefusal = (&'static str, String);

/// One delivery command a route handed to a session's driver, with where its answer goes.
struct Ask {
    /// Which route's command it is, so a route that stops waiting can take it back.
    id: u64,
    command: SessionCommand,
    reply: oneshot::Sender<Result<Answer, String>>,
}

/// The commands waiting for a session's driver, and what wakes it while it waits for runs.
#[derive(Default)]
struct AskQueue {
    asks: Mutex<Vec<Ask>>,
    wake: tokio::sync::Notify,
    next_id: std::sync::atomic::AtomicU64,
    rebuilt: Mutex<Option<oneshot::Sender<()>>>,
}

impl AskQueue {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Ask>> {
        self.asks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take(&self) -> Vec<Ask> {
        std::mem::take(&mut *self.lock())
    }

    fn rebuilding(&self) -> bool {
        self.rebuilt
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    fn take_rebuilt(&self) -> Option<oneshot::Sender<()>> {
        self.rebuilt
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Takes back the commands `ids` still waiting (no driver took them); returns how many.
    fn withdraw(&self, ids: &[u64]) -> usize {
        let mut asks = self.lock();
        let before = asks.len();
        asks.retain(|a| !ids.contains(&a.id));
        before.saturating_sub(asks.len())
    }

    /// Answers every waiting command with `why`: no driver will carry them out.
    fn refuse(&self, why: &str) {
        for ask in self.take() {
            let _ = ask.reply.send(Err(why.to_owned()));
        }
    }
}

type Parked = (Arc<WorkspaceStore>, Arc<RunManager>);

impl SessionDrivers {
    /// The drivers of a daemon over `platform`.
    #[must_use]
    pub fn with_platform(platform: Arc<PlatformHub>) -> Self {
        Self {
            active: Arc::default(),
            controls: Arc::default(),
            parked: Arc::default(),
            held: Arc::default(),
            asks: Arc::default(),
            waits: Arc::default(),
            platform,
            limit_told: Arc::default(),
        }
    }

    #[must_use]
    pub fn platform(&self) -> &Arc<PlatformHub> {
        &self.platform
    }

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
        let asks = self.queue(&sid);
        tokio::spawn(async move {
            // A driver that panics or is dropped frees its slot and answers what was asked of
            // it, so the next wake starts anew and no route waits for it.
            let mut slot = Slot {
                drivers: drivers.clone(),
                sid: Some(sid.clone()),
                asks,
            };
            let asks = &slot.asks;
            let mut ready = Some(ready_tx);
            loop {
                let cleared = drivers.lock_parked().1;
                // A stopping daemon starts nothing: what is going is left interrupted for the
                // next boot, and a wake that came meanwhile never rebuilds or starts a run.
                let again = if runs.stopping() {
                    false
                } else {
                    let held = &drivers.held;
                    match Box::pin(drive(
                        &store,
                        (&runs, held, asks, &drivers.platform),
                        &sid,
                        &control,
                        &mut ready,
                    ))
                    .await
                    {
                        Ok((held, due)) => {
                            if let Some(at) = due {
                                drivers.wake_at(&sid, (&store, &runs), at);
                            }
                            drivers.tell_limit(&sid, held);
                            held && !drivers.park(&sid, (&store, &runs), cleared)
                        }
                        Err(err) => {
                            tracing::warn!(session = %sid, error = %err, "session driver stopped");
                            drivers.platform.hold_for(&sid, false);
                            asks.refuse(&err.to_string());
                            false
                        }
                    }
                };
                ready.take().map(|tx| tx.send(()));
                let mut active = drivers.lock();
                // Commands asked meanwhile keep the driver going until they are answered.
                let asked = !asks.lock().is_empty();
                let next_ready = asks.take_rebuilt();
                if runs.stopping()
                    || (!again && !asked && next_ready.is_none() && active.get(&sid) != Some(&true))
                {
                    if runs.stopping() {
                        asks.refuse("the app is stopping");
                    }
                    active.remove(&sid);
                    drivers.forget_queue(&sid, asks);
                    drop(active);
                    slot.sid = None;
                    break;
                }
                if ready.is_none() {
                    ready = next_ready;
                }
                active.insert(sid.clone(), false);
            }
            drop(control);
            drivers.forget_control(&sid);
        });
        let _ = ready_rx.await;
    }

    /// Drops the live driver pass of `sid` (leaving its runs going) and rebuilds it from the
    /// store, returning once the rebuilt pass has caught up to its live runs.
    pub async fn rebuild(&self, store: Arc<WorkspaceStore>, runs: Arc<RunManager>, sid: SessionId) {
        let queue = self.queue(&sid);
        let rx = {
            let mut active = self.lock();
            active.get_mut(&sid).map(|again| {
                *again = true;
                let (tx, rx) = oneshot::channel();
                *queue.rebuilt.lock().unwrap_or_else(PoisonError::into_inner) = Some(tx);
                rx
            })
        };
        if let Some(rx) = rx {
            queue.wake.notify_one();
            let _ = rx.await;
        } else {
            self.ensure(store, runs, sid).await;
        }
    }

    /// Hands delivery commands to the session's driver and waits for its answers, in order.
    /// The driver carries them out one at a time between its own steps; no route does Git
    /// work or edits the board itself. A driver that stops without answering answers "try
    /// again"; past [`ASK_TIMEOUT`] the route answers 504 ([`timed_out`]).
    pub(crate) async fn ask(
        &self,
        store: Arc<WorkspaceStore>,
        runs: Arc<RunManager>,
        sid: SessionId,
        commands: Vec<SessionCommand>,
    ) -> Result<Vec<Answer>, Spec002ApiError> {
        let queue = self.queue(&sid);
        let (ids, replies): (Vec<u64>, Vec<_>) = {
            let mut asks = queue.lock();
            (commands.into_iter())
                .map(|command| {
                    let (reply, answer) = oneshot::channel();
                    let id = (queue.next_id).fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    asks.push(Ask { id, command, reply });
                    (id, answer)
                })
                .unzip()
        };
        queue.wake.notify_one();
        let wait = async {
            self.ensure(store, runs, sid).await;
            let mut answers = Vec::with_capacity(replies.len());
            for answer in replies {
                let stopped =
                    || DaemonError::Unprocessable("the session stopped before it answered".into());
                answers.push(
                    answer
                        .await
                        .map_err(|_| stopped())?
                        .map_err(DaemonError::Unprocessable)?,
                );
            }
            Ok::<_, DaemonError>(answers)
        };
        match tokio::time::timeout(ASK_TIMEOUT, wait).await {
            Ok(answers) => Ok(answers?),
            Err(_) => Err(timed_out(&queue, &ids)),
        }
    }

    fn queue(&self, sid: &SessionId) -> Arc<AskQueue> {
        let mut asks = self.asks.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(asks.entry(sid.clone()).or_default())
    }

    /// Drops the session's queue once its driver (holding `ours`) ends with nothing in it and
    /// no route holds it: a route that took it before keeps it, and a new driver serves it.
    fn forget_queue(&self, sid: &SessionId, ours: &Arc<AskQueue>) {
        let mut asks = self.asks.lock().unwrap_or_else(PoisonError::into_inner);
        let idle = asks.get(sid).is_some_and(|q| {
            Arc::ptr_eq(q, ours) && Arc::strong_count(ours) == 2 && q.lock().is_empty()
        });
        if idle {
            asks.remove(sid);
        }
    }

    /// Drops the control lock of `sid` once nobody holds or waits for it: the next control
    /// or driver makes a new one.
    fn forget_control(&self, sid: &SessionId) {
        let mut controls = self.controls.lock().unwrap_or_else(PoisonError::into_inner);
        if controls.get(sid).is_some_and(|c| Arc::strong_count(c) == 1) {
            controls.remove(sid);
        }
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

    fn lock_parked(&self) -> std::sync::MutexGuard<'_, (HashMap<SessionId, Parked>, u64)> {
        self.parked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells the user once that a plan limit holds the session (`held`), again only after a
    /// pass it was not held in.
    fn tell_limit(&self, sid: &SessionId, held: bool) {
        let mut told = self
            .limit_told
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !held {
            told.remove(sid);
        } else if told.insert(sid.clone()) {
            let text = "A plan limit holds this session; it goes on once the limit clears";
            self.platform
                .tell(NotificationKind::QuotaExhausted, text.to_owned());
        }
    }

    /// Parks a session held by a plan limit until a hold clears; `false` (not parked) when one
    /// cleared since `cleared` was read, so the pass runs again.
    fn park(
        &self,
        sid: &SessionId,
        (store, runs): (&Arc<WorkspaceStore>, &Arc<RunManager>),
        cleared: u64,
    ) -> bool {
        let mut parked = self.lock_parked();
        if parked.1 != cleared {
            return false;
        }
        parked
            .0
            .insert(sid.clone(), (Arc::clone(store), Arc::clone(runs)));
        true
    }

    /// Wakes the driver of `sid` at `at` (UTC ms), when its next round is due: one wait a
    /// session, a new time replacing the one before. It reads the wall clock every second, so a
    /// computer that slept still wakes it on time, and it ends with the daemon, starting nothing.
    fn wake_at(
        &self,
        sid: &SessionId,
        (store, runs): (&Arc<WorkspaceStore>, &Arc<RunManager>),
        at: i64,
    ) {
        let mut waits = self.waits.lock().unwrap_or_else(PoisonError::into_inner);
        if (waits.get(sid)).is_some_and(|(due, task)| *due == at && !task.is_finished()) {
            return;
        }
        let (me, id) = (self.clone(), sid.clone());
        let (store, runs) = (Arc::clone(store), Arc::clone(runs));
        let task = tokio::spawn(async move {
            loop {
                let left = at.saturating_sub(now_utc_ms());
                if runs.stopping() {
                    return;
                }
                if left <= 0 {
                    break;
                }
                let slice = u64::try_from(left.min(1000)).unwrap_or(1000);
                tokio::time::sleep(Duration::from_millis(slice)).await;
            }
            me.ensure(store, runs, id).await;
        });
        if let Some((_, before)) = waits.insert(sid.clone(), (at, task.abort_handle())) {
            before.abort();
        }
    }

    /// A plan limit hold cleared: every parked session goes over its work again.
    pub fn wake_parked(&self) {
        let woken = {
            let mut parked = self.lock_parked();
            parked.1 = parked.1.wrapping_add(1);
            std::mem::take(&mut parked.0)
        };
        for (sid, (store, runs)) in woken {
            let me = self.clone();
            tokio::spawn(async move { me.ensure(store, runs, sid).await });
        }
    }
}

/// How long a route waits for the session's driver to answer; a delivery's own Git work
/// times out well before.
const ASK_TIMEOUT: Duration = Duration::from_secs(600);
/// What a route hears when the driver it asked is gone.
const DRIVER_STOPPED: &str = "the session driver stopped; try again";
/// What a route that stopped waiting hears when its commands were still in the queue.
const TIMED_OUT_QUEUED: &str =
    "The request timed out before the session driver took it; nothing was done. Try again.";
/// What a route that stopped waiting hears when the driver had already taken its commands.
const TIMED_OUT_TAKEN: &str = "The request timed out after the session driver took it. It may still finish; check the session before trying again.";

/// The 504 of a route that stopped waiting: it takes back its commands `ids` still in the
/// queue (under the queue's lock, so no driver takes them after), and says whether anything
/// may still be done. The driver also skips a command whose route stopped waiting.
fn timed_out(queue: &AskQueue, ids: &[u64]) -> Spec002ApiError {
    let text = if queue.withdraw(ids) == ids.len() {
        TIMED_OUT_QUEUED
    } else {
        TIMED_OUT_TAKEN
    };
    Spec002ApiError::new(StatusCode::GATEWAY_TIMEOUT, text, Vec::new())
}
/// Why a session in `status` does not bring a target in, if it does not: it was cancelled,
/// stopped or failed (it has ended), or it waits for a decision or is pausing. Only
/// `Running`, `BetweenRounds`, `Paused`, `BlockedNeedsYou` and `Completed` sessions accept it.
pub(crate) const fn bring_target_refusal(status: SessionStatus) -> Option<&'static str> {
    match status {
        SessionStatus::Running
        | SessionStatus::BetweenRounds
        | SessionStatus::Paused
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Completed => None,
        SessionStatus::Cancelled
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Failed => {
            Some("this session has ended; start a new session to bring the target in")
        }
        SessionStatus::NeedsYou | SessionStatus::Pausing => Some(
            "this session waits for a decision or is pausing; bring the target in once it runs, pauses or completes",
        ),
    }
}

/// Why cards cannot be put back on the Backlog in a session with `status`: one that ended any
/// way but `Completed` runs nothing more (a `Completed` one is reopened for them).
pub(crate) const fn requeue_refusal(status: SessionStatus) -> Option<&'static str> {
    match status {
        SessionStatus::Running
        | SessionStatus::BetweenRounds
        | SessionStatus::Paused
        | SessionStatus::Pausing
        | SessionStatus::NeedsYou
        | SessionStatus::BlockedNeedsYou
        | SessionStatus::Completed => None,
        SessionStatus::Cancelled
        | SessionStatus::Stopped
        | SessionStatus::StoppedAtLimit
        | SessionStatus::Failed => {
            Some("This session has ended; start a new session to redo these cards")
        }
    }
}

/// Frees a driver's entry when its task ends without doing so itself (it panicked or was
/// dropped), and answers every command still waiting for it.
struct Slot {
    drivers: SessionDrivers,
    sid: Option<SessionId>,
    asks: Arc<AskQueue>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(sid) = self.sid.take() {
            // Under the driver lock: a route that asks meanwhile starts a new driver after.
            let mut active = self.drivers.lock();
            active.remove(&sid);
            // No pass will settle its share of the keep-awake guard.
            self.drivers.platform.hold_for(&sid, false);
            self.asks.refuse(DRIVER_STOPPED);
            self.drivers.forget_queue(&sid, &self.asks);
        }
    }
}

struct Driver {
    store: Arc<WorkspaceStore>,
    runs: Arc<RunManager>,
    sid: SessionId,
    graph: FlowGraph,
    overrides: Vec<SessionNodeOverride>,
    art_direction: Option<flow_contracts::ArtDirection>,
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
    /// The units whose next attempt replaces a run interrupted at a review gate, with that
    /// run: the attempt takes its gates over.
    resume: BTreeMap<UnitSlot, RunId>,
    /// The units asked again after their run was cut, drained or stopped with the app, with
    /// that run: the next attempt picks up from it.
    picks_up: BTreeMap<UnitSlot, RunId>,
    /// The settings in force, as the log last recorded them, read up to event `seen`.
    settings: Option<FlowSettings>,
    seen: u64,
    /// The cards YOLO stopped on: the session is `BlockedNeedsYou` until the user decides.
    blocked: Option<Vec<CardId>>,
    /// The CLI of each agent, read when a plan limit is first looked at.
    harness_of: Option<BTreeMap<AgentId, HarnessId>>,
    /// YOLO held model work on a plan limit in this pass.
    limit_held: bool,
    /// Gates the store closed with no decision while this pass saw them open: YOLO leaves
    /// them; the next rebuild drops them.
    gone: BTreeSet<GateId>,
    /// The nodes held at a breakpoint now; a step run's holds are put there.
    held: Arc<HeldBreakpoints>,
    /// The app branch each unit's run started from in the workspace's own repository (`None`
    /// when it started on no branch); a re-awaited run has no record.
    branches: BTreeMap<UnitKey, Option<UnitBranch>>,
    /// The app branch each unit's run started from in each other writable Git folder.
    folder_branches: BTreeMap<UnitKey, Vec<UnitBranch>>,
    /// A card of the commands being carried out could not go Done because its merge waits for
    /// the user: the round, and the session, stay open.
    merge_held: bool,
    /// A card was sent back to work: the rest of the commands were decided before, so they
    /// are decided again.
    replan: bool,
    /// Why a card's unit runs again: its work could not be merged (said to its agent once).
    merge_repairs: BTreeMap<UnitSlot, String>,
    /// The delivery commands routes asked of this session.
    asks: Arc<AskQueue>,
    /// When the session was reopened, if it was after it last finished: a finish the user
    /// asked for before then no longer holds.
    reopened_at: Option<i64>,
    /// Where each checked turn's step check stands, as this pass knows it.
    phases: BTreeMap<TurnId, CheckPhase>,
    /// The step checkers running out of the graph: the turn, the run (none when it could not
    /// start) and how it ended.
    checking: JoinSet<(TurnId, Option<RunId>, RunResult)>,
    /// The card commit counts this driver already read ([`crate::card_git`]).
    card_commits: CardCommitsCache,
    /// Runs, merges or deliveries may have moved card branches since they were last read.
    card_git_dirty: bool,
    /// The runs cut because a person returned their card to the Backlog: their attempt is
    /// already recorded, and when they end nothing more is.
    returned_runs: BTreeSet<RunId>,
    /// The per-card runs going whose step has a loop: what their events move on their card.
    card_runs: BTreeMap<RunId, CardRun>,
    /// The live events of the workspace's store, subscribed while a per-card run goes.
    rounds: Option<broadcast::Receiver<StoredEvent>>,
    /// The per-card units whose run just started: their card's move is written by the pass,
    /// on a shallow stack, before any event of their run is read.
    starts: Vec<CardStart>,
    turn_progress: BTreeMap<TurnId, (u32, u32)>,
    /// When the next round is due, while the session waits between two rounds.
    wake_at: Option<i64>,
    /// The break rules of the repeat the session runs (ROUND-03C).
    rules: Vec<BreakRule>,
    /// Why a rule or a limit ends the session: written with its end.
    stop: Option<SessionStop>,
    /// This pass ended the session as its flow decided (or failed): the sessions inside it
    /// stop with it once the pass is over ([`Driver::stop_inside`]).
    ends_tree: bool,
    platform: Arc<PlatformHub>,
    /// The session's status as [`Self::sync`] last read it.
    status: Option<SessionStatus>,
    /// What the user was told about while this pass waited ([`Self::tell_waiting`]).
    told: Told,
}

/// The gates and the units waiting for answers the user was told about.
#[derive(Default)]
struct Told {
    gates: BTreeSet<GateId>,
    asked: BTreeSet<UnitSlot>,
}

impl Told {
    /// What waits for the user in `state`: undecided gates (not in `gone`) with their prompt,
    /// and the units waiting for answers.
    fn waiting(
        state: &SessionState,
        gone: &BTreeSet<GateId>,
    ) -> (Vec<(GateId, String)>, BTreeSet<UnitSlot>) {
        let gates = (state.gates.iter())
            .filter(|g| g.decision.is_none() && !gone.contains(&g.gate.gate_id))
            .map(|g| (g.gate.gate_id.clone(), g.gate.prompt.clone()))
            .collect();
        let asked = (state.units.iter())
            .filter(|(_, unit)| unit.phase == UnitPhase::Asked)
            .map(|(slot, _)| slot.clone())
            .collect();
        (gates, asked)
    }
}

/// What the start of a per-card unit asks of its card: the move ([`start_move`]) with its
/// comment, and the unit's own round limit (`None`: its step has no loop).
struct CardStart {
    key: UnitKey,
    card_id: CardId,
    reason: Option<CardMoveReason>,
    comment: Option<String>,
    limit: Option<u32>,
}

/// What a card's move writes with it in its store transaction ([`Driver::move_card_with`]).
#[derive(Default)]
struct Along<'a> {
    previous_branch_head: Option<String>,
    /// Logged after the card's `CardMoved`.
    events: Vec<NewEvent>,
    /// A gate opened with the move.
    gate: Option<&'a OpenGate>,
}

/// A per-card run whose loop moves its card: its unit, the step's loop, the last event of the
/// run read (its sequence), the round last written on the card and whether that round's
/// checker already moved it.
struct CardRun {
    key: UnitKey,
    card_loop: CardLoop,
    seen: u64,
    iteration: u32,
    checked: bool,
}

/// Where a unit's run started in the workspace's repository: the card branch (the session
/// branch for a whole step), its head then, the card's worktree and the linked folder's id.
struct UnitBranch {
    repo: PathBuf,
    name: String,
    base: String,
    worktree: Option<PathBuf>,
    folder_id: String,
    /// Another folder than the workspace's own: the run's work there is its `folder_heads`.
    extra: bool,
}

/// A unit's branch with the branches of its other folders, or why they cannot be made.
type UnitBranches = Result<(Option<UnitBranch>, Vec<UnitBranch>), String>;

/// What a card's pending candidate swaps leave of the start of its run: nothing to start (the
/// attempt has ended), or a run, with the unit's branches when a swap that put a file in the
/// card's worktree for its CLI made them.
enum SwapsFirst {
    Ended,
    Run(Option<UnitBranches>),
}

/// What [`move_unit_branch`] did: its note for the turn, and the commit it put on the branch with
/// the nodes whose work that holds, in run order (none when the branch stayed).
#[derive(Default)]
struct Moved {
    note: Option<String>,
    head: Option<String>,
    nodes: Vec<NodeId>,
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

type UnitSlot = (TurnId, Option<CardId>);

/// Why a stopped daemon's run failed its attempt (at startup, or when the driver rebuilds).
/// How much of a failed step's reason the turn keeps; the run details keep all of it.
const MAX_REASON_CHARS: usize = 600;
pub(crate) const RUN_GONE: &str = "Interrupted: its run is no longer running";
/// Why a pause drained a run: its next attempt takes over the review gates it waited at.
const PAUSE_DRAINED: &str =
    "Paused before the step finished; it runs again when the session resumes";
/// Why stop now cut a run: its next attempt takes over the review gates it waited at.
const STOP_NOW_CUT: &str = "Cut by stop now; it runs again when the session resumes";
/// Why a run ended when a person returned its card to the Backlog.
const RETURNED_CUT: &str = "Stopped: the card was returned to the Backlog";
/// Why a run ended when its card's prerequisite could no longer be finished.
const PREREQUISITE_CUT: &str = "Stopped: a prerequisite of the card can no longer be finished";

/// One pass over a session: runs until nothing can start and no run is left to wait for;
/// whether YOLO stopped on a plan limit, and when the next round is due if the session waits.
async fn drive(
    store: &Arc<WorkspaceStore>,
    (runs, held, asks, platform): DriveWith<'_>,
    sid: &SessionId,
    control: &Arc<tokio::sync::Mutex<()>>,
    ready: &mut Option<oneshot::Sender<()>>,
) -> Result<(bool, Option<i64>), DaemonError> {
    let with = (runs, held, asks, platform);
    let Some(mut d) = Driver::rebuild_boxed(store, with, sid, control).await? else {
        asks.refuse("this session has no flow to drive");
        platform.hold_for(sid, false);
        return Ok((false, None));
    };
    let passed = Box::pin(d.pass(ready)).await;
    if let Err(err) = &passed {
        let finishing = d.finishing.take();
        d.stop_runs(&err.to_string(), finishing).await;
    }
    // Every end the driver makes passes here, once its own runs are cut and recorded. A pass
    // that failed is no end: the sessions inside wait, paused, for a retry of their step.
    if d.ends_tree {
        Box::pin(d.stop_inside()).await;
    } else if passed.is_err() {
        Box::pin(d.pause_inside()).await;
    }
    // Once the pass is over the share follows what is still in flight and the status: a
    // session parked on a plan limit or waiting between rounds keeps it while no pass runs.
    let going = stored_keeps_awake(store, sid).await;
    let in_flight = !d.running.is_empty() || !d.checking.is_empty();
    platform.hold_for(sid, in_flight || going);
    passed.map(|()| (d.limit_held, d.wake_at))
}

/// Whether the session as stored now keeps the machine awake (none stored: no), built and
/// boxed in its own frame: read in [`drive`], the session and its copies would make that frame,
/// which stays on the stack under every pass (the take-back path's among them), 20 KB bigger.
fn stored_keeps_awake<'a>(store: &'a WorkspaceStore, sid: &'a SessionId) -> BoxFuture<'a, bool> {
    Box::pin(async move {
        let session = store.db().get_session(sid, None).await;
        session
            .ok()
            .flatten()
            .is_some_and(|s| keeps_awake(s.status))
    })
}

impl Driver {
    async fn pass(&mut self, ready: &mut Option<oneshot::Sender<()>>) -> Result<(), DaemonError> {
        loop {
            Box::pin(self.serve()).await;
            if self.asks.rebuilding() {
                return Ok(());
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
                // Paused before its output passed: the unit runs again once resumed.
                let unit = self.state.current_unit(&key.turn_id, key.card_id.as_ref());
                let open = unit.is_some_and(|u| {
                    !matches!(
                        u.phase,
                        UnitPhase::Succeeded | UnitPhase::Failed | UnitPhase::Asked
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
    async fn cut(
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
    async fn requeue(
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
            t.activity
                .push(make_turn_activity_item(text.to_owned(), now));
        })
        .await
    }

    /// While the session is pausing, each run that finishes is one fewer to wait for (logged
    /// again, so the count on screen follows); the last one pauses it.
    async fn drained(&mut self) -> Result<(), DaemonError> {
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
    async fn wrap_up(&mut self) -> Result<(), DaemonError> {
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
                turn.activity.push(make_turn_activity_item(text, now));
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
    async fn close_run_gates(&self, key: &UnitKey) -> Result<(), DaemonError> {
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
    async fn sync_node_gates(&mut self) -> Result<(), DaemonError> {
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
    fn feeders(&self, gate: &OpenGate) -> Vec<TurnId> {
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
    async fn sent_back_node_gate(
        &self,
        key: &UnitKey,
    ) -> Result<Option<(OpenGate, String)>, DaemonError> {
        let Some(run_id) = self.run_ids.get(key) else {
            return Ok(None);
        };
        self.sent_back_at(run_id).await
    }

    /// The review node gate that sent the run `run_id` back, if any, with the person's note.
    async fn sent_back_at(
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
    async fn after_plain_failure(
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
    async fn rerun_sent_back(&mut self, key: &UnitKey) -> Result<(), DaemonError> {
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
            let text = ALL_CARDS_DONE_SEND_BACK.to_owned();
            self.edit_turn(&key.turn_id, |t, now| {
                t.activity.push(make_turn_activity_item(text.clone(), now));
            })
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
    async fn next_attempt(&mut self, slot: UnitSlot) -> Result<(), DaemonError> {
        let Some(unit) = self.state.units.get(&slot).cloned() else {
            return Ok(());
        };
        let cp = SessionCheckpoint {
            session_id: self.sid.clone(),
            turn_id: slot.0.clone(),
            card_id: slot.1.clone(),
            attempt: unit.attempt.saturating_add(1),
            state: Cp::Pending,
            run_id: None,
            output_validation: Vec::new(),
            error: None,
            verdict_approved: None,
            ended_by: None,
            round: Some(unit.round),
            base_sha: None,
            folder_bases: None,
            updated_at_utc_ms: now_utc_ms(),
        };
        self.store.db().save_checkpoint(&cp).await?;
        self.state
            .units
            // `false`: only a unit that waits for no answer is given its next attempt here; one
            // that waits would start again at once.
            .insert(slot, checkpoint_unit(&cp, unit.seq, false));
        Ok(())
    }

    /// What to do next: with YOLO on, [`Self::yolo`]'s commands, else the engine's. YOLO
    /// decides nothing for a session that is paused, pausing or has ended (`halt`): its gates
    /// wait, and are decided once the session resumes and its driver goes over it again.
    async fn next_commands(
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
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        for stored in db
            .event_store()
            .replay(&filter, self.seen, u32::MAX)
            .await?
        {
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
    async fn rules_and_limits(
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
    async fn card_gate_checker_finding(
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
    async fn yolo(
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
                    let item = |now| make_turn_activity_item(summary.clone(), now);
                    self.edit_turn(&turn, |t, now| t.activity.push(item(now)))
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
    async fn plan_limit_held(&mut self, session: &Session) -> Result<bool, DaemonError> {
        let off_round = self.round_team(session).off_round_node_ids;
        let holds = active_holds(self.store.db().pool()).await;
        if holds.is_empty() {
            return Ok(false);
        }
        if self.harness_of.is_none() {
            let root = &self.store.paths().workspace_root;
            self.harness_of = Some(self.runs.agent_harnesses(root).await?);
        }
        let harness_of = self.harness_of.as_ref();
        let remaining: Vec<_> = (self.state.turns.iter())
            .filter(|t| !self.state.completed.contains_key(&t.turn_id))
            .map(|t| &t.step.id)
            .collect();
        let in_remaining = |n: &&flow_contracts::FlowNode| limit_counts(n, &remaining, &off_round);
        let harness = |n: &flow_contracts::FlowNode| match &n.kind {
            NodeKind::Agent {
                agent_id: Some(id), ..
            } => harness_of.and_then(|h| h.get(id)),
            NodeKind::Agent { agent_id: None, .. }
            | NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => None,
        };
        let mut used = self
            .graph
            .nodes
            .iter()
            .filter(in_remaining)
            .filter_map(harness);
        Ok(used.any(|h| holds.iter().any(|hold| &hold.harness_id == h)))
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
            let _ = self.close_run_gates(&key).await;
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
    /// Stops the sessions inside this one, a level at a time, as the control route's stop
    /// does: each stops, and its runs are cut and waited for, so no CLI of the tree goes on.
    /// Nothing when no flow step can start a session inside (no sub-flow driver).
    async fn stop_inside(&self) {
        let Some(subflows) = self.runs.subflows.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        crate::sessions_routes::stop_inside(&subflows.state, &self.store, &self.sid).await;
    }

    /// Pauses the sessions inside this one, whose pass failed: a retry of their step takes them
    /// up again ([`crate::subflow_driver`]), a stop or a delete of this one stops them.
    async fn pause_inside(&self) {
        let Some(subflows) = self.runs.subflows.get().and_then(std::sync::Weak::upgrade) else {
            return;
        };
        crate::sessions_routes::pause_inside(&subflows.state, &self.store, &self.sid).await;
    }

    /// [`Self::rebuild`], built and boxed in its own frame as [`Self::start_run_boxed`]: built
    /// in [`drive`], whose frame stays on the stack under every pass (the take-back path's among
    /// them), its 26 KB future would be kept there.
    fn rebuild_boxed<'a>(
        store: &'a Arc<WorkspaceStore>,
        with: DriveWith<'a>,
        sid: &'a SessionId,
        control: &'a Arc<tokio::sync::Mutex<()>>,
    ) -> BoxFuture<'a, Result<Option<Self>, DaemonError>> {
        Box::pin(Self::rebuild(store, with, sid, control))
    }

    /// The engine state as the store has it: turn statuses, cards, the rounds of the event log
    /// and the latest checkpoint of each unit. A checkpoint left `running` by a stopped daemon
    /// counts as failed; a `pending` one is a retry asked for.
    async fn rebuild(
        store: &Arc<WorkspaceStore>,
        (runs, held, asks, platform): DriveWith<'_>,
        sid: &SessionId,
        control: &Arc<tokio::sync::Mutex<()>>,
    ) -> Result<Option<Self>, DaemonError> {
        let db = store.db();
        let Some(mut session) = db.get_session(sid, None).await? else {
            return Ok(None);
        };
        let Some(snap) = session.launch_snapshot.take() else {
            return Ok(None);
        };
        // Nodes off for this session never run: their downstream is handed what they would
        // have been handed. Card planning builds the same graph ([`session_run_graph`]).
        let graph = session_run_graph(&snap)?;
        let overrides = snap.node_overrides.unwrap_or_default();
        let art_direction = snap.art_direction.filter(|a| !a.is_empty());
        // Each turn runs the step it was launched for ([`turn_steps`]), as the run graph holds
        // it: an entry for a node that is off narrows what stands in for it, its checker's too.
        let steps = graph
            .ui_meta
            .as_ref()
            .map_or(&snap.flow.turns, |m| &m.turns);
        let mut planned = Vec::new();
        for (turn, step) in turn_steps(&session.turns, steps) {
            match step {
                None => {
                    tracing::warn!(session = %sid, turn = %turn.id, "the turn runs no flow step; skipped")
                }
                Some(_) if turn.status == TurnStatus::Skipped => {}
                Some(step) => {
                    // "Wait for me" on a turn asks the person before its step starts in every
                    // round, unless the step declares a gate of its own (the launch ticks it
                    // for those). A step that waits in the flow waits whatever the tick says.
                    let mut step = step.clone();
                    if turn.human_gate && step.gate.is_none() {
                        step.wait_for_me = Some(true);
                    }
                    planned.push(PlannedTurn {
                        turn_id: turn.id.clone(),
                        step,
                    })
                }
            }
        }
        // The start's repeat replaces the flow's whole; a flow that repeats counts its rounds
        // from it only.
        let (repeat, max_rounds) = flow_engine::session_engine::rounds::planned_rounds(
            &snap.flow,
            snap.max_rounds,
            snap.repeat.as_ref(),
        );
        let rules = (repeat.and_then(|r| r.rules.clone())).unwrap_or_default();
        let repeat = repeat.map(round_plan);
        let mut state = SessionState::new(planned, max_rounds);
        state.repeat = repeat;
        state.set_integration_from_graph(&graph);
        state.default_max_parallel_cards = snap.default_max_parallel_cards;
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
        // The one full read of the log in a pass: the settings in force come from it too.
        let (mut settings, mut seen, mut log) = (None, 0, Vec::new());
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
            }
        }
        let (mut logged_skips, mut turn_progress) = (BTreeSet::new(), BTreeMap::new());
        for e in &log {
            if let SessionEvent::TurnSkipped { turn_id, .. } = e {
                logged_skips.insert(turn_id.clone());
            } else if let SessionEvent::RoundStarted { .. } = e {
                turn_progress.clear();
            } else if let SessionEvent::TurnProgress {
                turn_id,
                done,
                total,
            } = e
            {
                turn_progress.insert(turn_id.clone(), (*done, *total));
            }
        }
        for t in session
            .turns
            .iter()
            .filter(|t| t.status == TurnStatus::Skipped && !logged_skips.contains(&t.id))
        {
            let r = t
                .activity
                .last()
                .map_or_else(|| "Skipped".into(), |a| a.text.clone());
            seen = db
                .event_store()
                .append(NewEvent::session(sid.clone(), None, mk_skip_ev(t, r)))
                .await?
                .seq;
        }
        // A session reopened after it finished (`SessionReopened`) has not ended.
        let logged = logged_rounds(&log);
        state.round = logged.round;
        (state.ended_round, state.stop_after) = (logged.ended_round, logged.stop_after);
        state.failed_in_a_row = logged.failed_in_a_row;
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
        let mut linked = BTreeMap::new();
        for c in &session.cards {
            if c.kind == Some(CardKind::Integration) && c.round > 0 {
                linked.insert(c.round, c.id.clone());
            }
        }
        for event in &log {
            if let SessionEvent::IntegrationCardAdded { card_id, round, .. } = event {
                linked.insert(*round, card_id.clone());
            }
        }
        for (round, card_id) in linked {
            let link = EngineEvent::IntegrationCardLinked { round, card_id };
            if let Ok(next) = flow_engine::session_engine::state::apply(state.clone(), &link) {
                state = next;
            }
        }
        // Each gate comes back in the round it opened in, with its decisions, before the
        // checkpoints: a send back's next attempt is already one of them (a pending one).
        let mut opened_in = BTreeMap::new();
        let mut card_gates_seen: BTreeMap<(u32, CardId), Vec<GateId>> = BTreeMap::new();
        let mut spent_gates: BTreeMap<GateId, String> = BTreeMap::new();
        let mut fix_notes: BTreeMap<CardId, String> = BTreeMap::new();
        let mut round = 0;
        for event in &log {
            if let SessionEvent::RoundStarted { round: r } = event {
                round = *r;
                fix_notes.clear();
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
                        .entry((round, card_id.clone()))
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
                let note = comment.clone().unwrap_or_default();
                if let Some(gates) = card_gates_seen.remove(&(round, card_id.clone())) {
                    for gate_id in gates {
                        spent_gates.insert(gate_id, note.clone());
                    }
                }
                if !note.is_empty() {
                    fix_notes.insert(card_id.clone(), note);
                }
            } else if let SessionEvent::CardMoved { card_id, .. } = event {
                fix_notes.remove(card_id);
            }
        }
        // Read checkpoints before gate decisions: `decide_gate` commits a send-back's pending
        // next attempts and its decision together, so no retry is seen without its decision.
        let checkpoints = db.list_checkpoints(sid).await?;
        let decisions = db.list_gate_decisions(sid).await?;
        // A gate closed because its turn, card or session went away is not one the engine waits on.
        let gates = db.list_gates(Some(sid)).await?.into_iter();
        for (mut gate, _) in gates.filter(|(g, open)| {
            g.closed_note.is_none() && (!*open || gate_closed_by(&session, g).is_none())
        }) {
            // A gate with no logged opening never passes this round's step: round 0.
            state.round = opened_in.get(&gate.gate_id).copied().unwrap_or(0);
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
        // An approval spent by a merge refusal (`SentBackToFix`) no longer approves the card
        // and carries its rework reason to the rework through `feedback`; the stored `Approve`
        // row in `session_gate_decisions` stays untouched.
        for g in &mut state.gates {
            if g.decision == Some(GateDecision::Approve)
                && let Some(note) = spent_gates.get(&g.gate.gate_id)
            {
                if let Some(card_id) = &g.gate.card_id {
                    fix_notes.remove(card_id);
                }
                g.decision = Some(GateDecision::SendBack { note: note.clone() });
            }
        }
        // A conflict-fix card goes on selected, whatever a selection before it chose.
        for card_id in fix_cards_to_select(&log) {
            match select_fix_card(state.clone(), &card_id) {
                Ok(next) => state = next,
                Err(err) => tracing::warn!(session = %sid, ?err, "a fix card was left out"),
            }
        }
        // A regression card goes on selected, whatever a selection before it chose, keeping
        // the column currently stored on the session.
        for card_id in regression_cards_to_select(&log) {
            let stored_col = session
                .cards
                .iter()
                .find(|c| c.id == card_id)
                .map(|c| c.column);
            let became = EngineEvent::CardBecameRegression {
                card_id: card_id.clone(),
            };
            match flow_engine::session_engine::state::apply(state.clone(), &became) {
                Ok(mut next) => {
                    if let Some(to) = stored_col.filter(|c| *c != BoardColumn::Backlog)
                        && let Ok(aligned) = flow_engine::session_engine::state::apply(
                            next.clone(),
                            &EngineEvent::CardMoved { card_id, to },
                        )
                    {
                        next = aligned;
                    }
                    state = next;
                }
                Err(err) => tracing::warn!(session = %sid, ?err, "a regression card was left out"),
            }
        }
        state.round = logged.round;
        // A reopened session waits for its selection gate in the round it was given, as the
        // live path left it.
        let mut state = restore_reopen(state, &log);
        let mut entry = EntryInputs::new();
        let mut reawait = Vec::new();
        let mut latest: BTreeMap<UnitSlot, SessionCheckpoint> = BTreeMap::new();
        // The attempt before the latest one of each unit: the run a paused session's restart
        // already asked again for.
        let mut previous: BTreeMap<UnitSlot, SessionCheckpoint> = BTreeMap::new();
        let mut latest_run: BTreeMap<UnitSlot, RunId> = BTreeMap::new();
        let question_runs = session_question_runs(db, sid).await?;
        let mut contracts_of: Option<BTreeMap<AgentId, OutputContract>> = None;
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
                if contracts_of.is_none() && step_needs_agent_contracts(&graph, step) {
                    let root = &store.paths().workspace_root;
                    contracts_of = Some(
                        Box::pin(runs.agent_contracts(root))
                            .await
                            .unwrap_or_default(),
                    );
                }
                let empty = BTreeMap::new();
                let contracts = contracts_of.as_ref().unwrap_or(&empty);
                keep_outputs(&mut entry, &graph, step, contracts, &details);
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
                        let base = (cp.base_sha.clone(), cp.folder_bases.clone());
                        reawait.push((key, run_id, cp.output_validation.clone(), base));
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
        let mut driver = Self {
            store: Arc::clone(store),
            runs: Arc::clone(runs),
            sid: sid.clone(),
            graph,
            overrides,
            art_direction,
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
            resume: BTreeMap::new(),
            picks_up: BTreeMap::new(),
            settings,
            seen,
            // A block YOLO set holds until a pass of YOLO finds the session can go on.
            blocked: session.blocked_by.clone().filter(|b| !b.is_empty()),
            harness_of: None,
            limit_held: false,
            gone: BTreeSet::new(),
            held: Arc::clone(held),
            branches: BTreeMap::new(),
            folder_branches: BTreeMap::new(),
            merge_held: false,
            replan: false,
            merge_repairs,
            asks: Arc::clone(asks),
            reopened_at,
            phases: BTreeMap::new(),
            checking: JoinSet::new(),
            card_commits: CardCommitsCache::new(),
            card_git_dirty: true,
            returned_runs: BTreeSet::new(),
            card_runs: BTreeMap::new(),
            rounds: None,
            starts: Vec::new(),
            turn_progress,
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
        // What waited when the pass began was told about by the pass that saw it come.
        let (gates, asked) = Told::waiting(&driver.state, &driver.gone);
        driver.told = Told {
            gates: gates.into_iter().map(|(id, _)| id).collect(),
            asked,
        };
        // A finish the user asked for before the session was reopened (the reopening stopped
        // before it cleared the mark) holds no more.
        if driver.stale_finish(session.finished_by_user_at_utc_ms) {
            driver.edit(|s| s.finished_by_user_at_utc_ms = None).await?;
        }
        for (key, run_id, records, base) in reawait {
            let at = (driver.unit_card_id(&key)).map_or((1, false), |id| {
                stored_round(&log, &session.cards, &id, &run_id)
            });
            driver.records.insert(key.clone(), records);
            let (branch, others) = Box::pin(driver.restored_branch(&session, &key, base)).await;
            if let Some(branch) = branch {
                driver.branches.insert(key.clone(), branch);
            }
            driver.folder_branches.insert(key.clone(), others);
            driver.await_run_from(key, run_id, at);
        }
        // Cards put back from Done on the Backlog in this round wait for the next round
        // ([`Self::pick_up_requeued`]), as they do while the driver lives.
        let mut moved_this_round = BTreeMap::new();
        for event in &log {
            if let SessionEvent::CardMoved { card_id, from, .. } = event {
                moved_this_round.insert(card_id, *from);
            } else if let SessionEvent::RoundStarted { .. } = event {
                moved_this_round.clear();
            }
        }
        let waiting: Vec<CardId> = (driver.state.cards.iter())
            .filter(|c| c.column == BoardColumn::Backlog)
            .filter(|c| moved_this_round.get(&c.id) == Some(&BoardColumn::Done))
            .map(|c| c.id.clone())
            .collect();
        for card in driver
            .state
            .cards
            .iter_mut()
            .filter(|c| waiting.contains(&c.id))
        {
            card.column = BoardColumn::Done;
        }
        // Cards a person returned to the Backlog in this round (also one chosen that had not
        // started, which stayed there) stay out of it, as they do while the driver lives.
        let mut returned = BTreeSet::new();
        for event in &log {
            if let SessionEvent::CardMoved {
                card_id,
                reason: Some(CardMoveReason::Returned),
                ..
            } = event
            {
                returned.insert(card_id.clone());
            } else if let SessionEvent::RoundStarted { .. } = event {
                returned.clear();
            }
        }
        for card_id in returned {
            if let Err(err) = driver.apply(EngineEvent::CardReturned { card_id }) {
                tracing::warn!(session = %sid, error = %err, "a returned card was left out");
            }
        }
        driver.recover_take_backs().await;
        driver.recover_deliveries().await;
        // A card whose loop ended while the daemon stopped before its leaving move makes it now.
        let last = driver.state.card_line().last().map(|t| t.turn_id.clone());
        for cp in (latest.values())
            .filter(|cp| cp.state == Cp::Succeeded && Some(&cp.turn_id) == last.as_ref())
        {
            let card = (driver.state.cards.iter()).find(|c| Some(&c.id) == cp.card_id.as_ref());
            let in_loop = card
                .is_some_and(|c| matches!(c.column, BoardColumn::InProgress | BoardColumn::ToTest));
            if !in_loop || cp.round != Some(driver.state.round) {
                continue;
            }
            let key = UnitKey {
                turn_id: cp.turn_id.clone(),
                card_id: cp.card_id.clone(),
                attempt: cp.attempt,
            };
            let details = match &cp.run_id {
                Some(run_id) => runs.get_run_details(run_id).await.ok().flatten(),
                None => None,
            };
            let looped = card_loop(&driver.graph, &driver.step(&key.turn_id)?.id);
            let ended =
                (details.zip(looped)).map(|(d, l)| (l.max_iterations, loop_outcome(&l, &d.nodes)));
            Box::pin(driver.end_card_loop(&key, ended)).await?;
        }
        if let Some(int_turn) = driver.state.integration_turn.clone()
            && !driver.state.completed_this_round(&int_turn)
            && let Some(cp) = latest
                .get(&(int_turn.clone(), None))
                .filter(|cp| cp.state == Cp::Succeeded && cp.round == Some(driver.state.round))
        {
            let key = UnitKey {
                turn_id: int_turn,
                card_id: None,
                attempt: cp.attempt,
            };
            let details = match &cp.run_id {
                Some(run_id) => match runs.get_run_details(run_id).await.ok().flatten() {
                    Some(d) => Some(d),
                    None => db.get_run_details(run_id).await.ok().flatten(),
                },
                None => None,
            };
            Box::pin(driver.end_integration_unit(&key, details.as_ref())).await?;
        }
        // A unit whose run stopped with the daemon while a review gate of it waited, or after
        // the gate was decided, runs again at once and takes the gate over: the person is not
        // asked twice and a decision made meanwhile counts. In a paused session the restart,
        // the pause that drained the run or the stop now that cut it already asked for that
        // next attempt (it waits for the resume): it only takes the gate over, so the unit is
        // asked again once, never twice.
        let gates = db.list_gates(Some(sid)).await?;
        let stopped = |g: &OpenGate| {
            (decisions.iter()).any(|d| d.gate_id == g.gate_id && d.decision == GateDecision::Stop)
        };
        for (slot, cp) in &latest {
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
            let legacy = (interrupted.error.as_deref())
                .is_some_and(|e| [RUN_GONE, ORPHANED_RUN_REASON].contains(&e));
            let gone = interrupted.ended_by.is_some() || legacy;
            // Its next attempt picks up what the stopped run finished, and its cut work.
            if let Some(from) = (interrupted.run_id.clone()).filter(|from| {
                asked_again
                    && interrupted.state == Cp::Failed
                    && (gone || question_runs.ever_asked(from))
            }) {
                driver.picks_up.insert(slot.clone(), from);
            }
            let Some(run_id) = interrupted.run_id.clone().filter(|_| {
                interrupted.state == Cp::Failed
                    && gone
                    && interrupted.round == Some(driver.state.round)
            }) else {
                continue;
            };
            let carried = gates.iter().any(|(g, _)| {
                g.kind == GateKind::NodeHumanReview
                    && g.run_id.as_ref() == Some(&run_id)
                    && g.closed_note.is_none()
                    && !stopped(g)
            });
            if carried {
                if !asked_again {
                    driver.next_attempt(slot.clone()).await?;
                }
                // The approval applies to the output the person saw: the nodes the interrupted
                // run finished are seeded, never run again.
                driver.picks_up.insert(slot.clone(), run_id.clone());
                driver.resume.insert(slot.clone(), run_id);
            }
        }
        // A card whose unit failed while the daemon stopped before its failed move makes it now.
        for cp in latest.values() {
            let Some(card_id) = cp
                .card_id
                .as_ref()
                .filter(|_| cp.state == Cp::Failed && cp.round == Some(driver.state.round))
            else {
                continue;
            };
            let slot = (cp.turn_id.clone(), cp.card_id.clone());
            let still_failed =
                (driver.state.units.get(&slot)).is_some_and(|u| u.phase == UnitPhase::Failed);
            let other_going = (driver.state.units.iter()).any(|((_, c), u)| {
                c.as_ref() == Some(card_id)
                    && u.round == driver.state.round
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
                && !driver.state.returned.contains(card_id)
                && (driver.state.cards.iter()).any(|c| {
                    &c.id == card_id
                        && c.kind != CardKind::Integration
                        && !matches!(c.column, BoardColumn::Blocked | BoardColumn::Done)
                });
            let sent_back_at_node = cp.run_id.as_ref().is_some_and(|run_id| {
                gates.iter().any(|(g, _)| {
                    g.kind == GateKind::NodeHumanReview
                        && g.run_id.as_ref() == Some(run_id)
                        && (decisions.iter()).any(|d| {
                            d.gate_id == g.gate_id
                                && matches!(d.decision, GateDecision::SendBack { .. })
                        })
                })
            });
            if !needs_move || sent_back_at_node {
                continue;
            }
            let ran = match &cp.run_id {
                Some(run_id) => match runs.get_run_details(run_id).await.ok().flatten() {
                    Some(d) => Some(d.summary.status),
                    None => db
                        .get_run_details(run_id)
                        .await
                        .ok()
                        .flatten()
                        .map(|d| d.summary.status),
                },
                None => None,
            };
            let saved = (cp.output_validation.last()).is_some_and(|r| r.delivered_kind.is_some())
                || cp.output_validation.len() > 1;
            let key = UnitKey {
                turn_id: cp.turn_id.clone(),
                card_id: cp.card_id.clone(),
                attempt: cp.attempt,
            };
            Box::pin(driver.card_failed(&key, ran, saved)).await?;
        }
        Ok(Some(driver))
    }

    fn await_run(&mut self, key: UnitKey, run_id: RunId) {
        self.await_run_from(key, run_id, (1, false));
    }

    fn await_run_from(&mut self, key: UnitKey, run_id: RunId, (iteration, checked): (u32, bool)) {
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

    /// Who works in this round: the team of each per-card step whose owners are checked
    /// ([`checks_owners`], the steps card planning checks) over the round's selected cards
    /// ([`compute_round_team`]), with the roster of every per-card step. A step no selected
    /// card reaches is left out of the members: none of its nodes is off-round yet.
    fn round_team(&self, session: &Session) -> RoundTeamSummary {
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
    async fn routes_by_folder(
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
    async fn start_round(&mut self, round: u32) -> Result<(), DaemonError> {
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
        // counts from its start in this round.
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
                turn.agents.iter_mut().for_each(|a| a.duration_ms = 0);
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
    async fn compact_rounds(&self, round: u32) -> Result<(), DaemonError> {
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
    async fn end_round(&mut self, round: u32) -> Result<(), DaemonError> {
        let ending = round_ending(&self.state, round);
        self.close_round(round, ending, None).await
    }

    /// Ends `round`, the current one, as `ending` (for `reason`, already masked): its row is
    /// closed with the tokens its runs used, then `RoundEnded` is logged and applied, once.
    async fn close_round(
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
    async fn hold_round(&mut self, round: u32) -> Result<Option<bool>, DaemonError> {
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
        let at = match repeat.next_round_at_utc_ms {
            Some(at) => at,
            None => {
                // The round that ended closes now: the wait counts from its end, and grows
                // after failed rounds in a row (RETENTION-05).
                Box::pin(self.end_round(round.saturating_sub(1))).await?;
                let wait = next_round_wait_ms(delay, self.state.failed_in_a_row);
                if wait == 0 {
                    return Ok(None);
                }
                now_utc_ms().saturating_add(i64::try_from(wait).unwrap_or(i64::MAX))
            }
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

    async fn exec(&mut self, command: EngineCommand) -> Result<bool, DaemonError> {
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
                if self.state.integration_turn.as_ref() == Some(&key.turn_id) {
                    Box::pin(self.ensure_integration_card(&key.turn_id, round)).await?;
                }
                // An after step reports on the round as delivered: the round's delivery is
                // asked for first (a later ask finds nothing left to deliver).
                if self.step(&key.turn_id)?.effective_segment()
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
                    apply_turn_status_transition(t, TurnStatus::Running, now)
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
                self.edit_turn(&key.turn_id, |t, now| {
                    t.activity.push(make_turn_activity_item(text.clone(), now))
                })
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
                            apply_turn_status_transition(t, TurnStatus::Pending, now)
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

    /// A card every step that covers it approved goes Done (`finished`) only with its work in
    /// the session branch: its `CardMerged` is committed with the move, then the AfterCard
    /// delivery runs. A merge only the user can unblock leaves it in Blocked ("Needs you"), not
    /// Done, not rejected and with no run started; the merge is tried again on the next pass.
    /// One its agent can fix (a conflict, a forbidden file, a locked document) sends the card
    /// back to work once; a second refusal moves it to Blocked without repeating Conflict events
    /// on later passes.
    async fn finish_card(&mut self, card_id: &CardId) -> Result<bool, DaemonError> {
        let found = self.state.cards.iter().find(|c| &c.id == card_id);
        let Some((from, kind)) = found.map(|c| (c.column, c.kind)) else {
            return Ok(false);
        };
        if self.clean_integration_card(card_id) {
            Box::pin(self.remove_card_worktrees(card_id)).await?;
            let finished = CardMoveReason::Finished;
            let moved = self.move_card(card_id, finished, Mover::Run, None, None, |_| {});
            return Ok(moved_or_gone(moved.await)? == Some(true));
        }
        let reviewed = if from == BoardColumn::HumanReview && self.card_approved_at_gate(card_id) {
            self.card_branch_heads(card_id).await?
        } else {
            Vec::new()
        };
        let (refused, merges, merged_pairs) = Box::pin(self.merge_before_done(card_id)).await?;
        if let Some(refusal) = refused {
            let retry_used = (self.session().await?.cards.iter())
                .find(|c| &c.id == card_id)
                .and_then(|c| c.conflict_retry_used)
                == Some(true);
            let is_conflict = !refusal.conflicts.is_empty();
            let may_retry = refusal.agents && !retry_used;
            if may_retry
                && Box::pin(self.send_card_back(card_id, &refusal, &merges, &reviewed)).await?
            {
                self.replan = true;
                return Ok(true);
            }
            self.merge_held = true;
            if from != BoardColumn::Blocked {
                let comment = is_conflict.then(|| conflict_blocked_sentence(&refusal.conflicts));
                Box::pin(self.block_card(card_id, refusal.why, comment, merges, &reviewed)).await?;
            } else {
                for event in self.new_blocked_merge_events(card_id, merges).await? {
                    self.event(event, None).await?;
                }
            }
            return Ok(false);
        }
        let sid = &self.sid;
        let events = (merges.into_iter())
            .map(|e| NewEvent::session(sid.clone(), None, e))
            .collect();
        let along = Along {
            events,
            ..Along::default()
        };
        let finished = CardMoveReason::Finished;
        let moved = self.move_card_with(
            card_id,
            finished,
            Mover::Run,
            None,
            |s| {
                if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                    record_folder_commits(card, &reviewed, &merged_pairs);
                }
            },
            along,
        );
        if moved.await?.is_ok() {
            let merged = DeliveryTrigger::CardMerged {
                regression: kind == CardKind::Regression,
            };
            Box::pin(self.deliver_when_due(&[merged])).await;
        }
        Ok(true)
    }

    /// Opens the gate a turn's step declares in one store transaction: the gate's row, the
    /// turn waiting for the person, `GateOpened` and, for a card's own gate, the card's move to
    /// Human review (`passed_checks`, or `checks_not_passed` when flagged) unless it is there.
    /// The engine follows once it is written.
    async fn open_gate(
        &mut self,
        turn_id: TurnId,
        kind: GateKind,
        card_id: Option<CardId>,
    ) -> Result<(), DaemonError> {
        let step = self.step(&turn_id)?;
        // The gate before a step asks in its own words, never in those of the gate after it.
        let wait = kind == GateKind::PreTurnWaitForMe;
        let own = (step.gate).filter(|g| !wait || g.kind == GateKind::PreTurnWaitForMe);
        let prompt = match own.and_then(|g| g.prompt) {
            Some(prompt) => prompt,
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
                t.activity
                    .push(make_turn_activity_item(prompt.clone(), now));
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
    async fn record_round_dashboard(&self, round: u32) {
        if let Err(err) = self.try_record_round_dashboard(round).await {
            tracing::warn!(
                session = %self.sid,
                round,
                error = %err,
                "round dashboard snapshot not recorded"
            );
        }
    }

    async fn try_record_round_dashboard(&self, round: u32) -> Result<(), DaemonError> {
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

    /// Delivers each writable Git folder whose timing calls for it after `triggers`
    /// (DELIVERY-02 rules). A failure is noted on the session and never stops the driver.
    async fn deliver_when_due(&mut self, triggers: &[DeliveryTrigger]) {
        if let Err(err) = Box::pin(self.try_deliver_when_due(triggers)).await {
            self.note(format!("The delivery could not be carried out: {err}"))
                .await;
        }
    }

    async fn try_deliver_when_due(
        &mut self,
        triggers: &[DeliveryTrigger],
    ) -> Result<(), DaemonError> {
        let session = self.session().await?;
        // A session inside is delivered by the step that runs it, never on its own.
        if session.child_of.is_some() {
            return Ok(());
        }
        let folders = session_folders(&self.store, &session).await?;
        let writable = (folders.into_iter())
            .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true));
        for folder in writable {
            if self.due(&session, &folder.id, triggers).await? {
                let delivery_id = DeliveryId::new(generate_prefixed_ulid("dlv"));
                let result = self.deliver_folder(delivery_id, &folder.id).await?;
                if let (None, DeliveryOutcome::Refused { reason, .. }) =
                    (&result.delivery_id, &result.outcome)
                {
                    self.note(reason.clone()).await;
                }
            }
        }
        Ok(())
    }

    /// Whether the session's timing calls for delivering the folder after one of `triggers`.
    async fn due(
        &self,
        session: &Session,
        folder_id: &str,
        triggers: &[DeliveryTrigger],
    ) -> Result<bool, DaemonError> {
        self.recover_deliveries().await;
        let db = self.store.db();
        let records = db.list_session_deliveries(&self.sid).await?;
        let last = last_outcomes(db, &self.sid).await?;
        let steps = step_work(db, &self.sid).await?;
        let completing = triggers.contains(&DeliveryTrigger::SessionCompleted);
        let view = delivery_view(session, &records, &last, &steps, folder_id, completing);
        Ok((triggers.iter()).any(|t| decide_delivery(&view, *t) == DeliveryDecision::Deliver))
    }

    async fn session(&self) -> Result<Session, DaemonError> {
        let session = self.store.db().get_session(&self.sid, None).await?;
        session.ok_or_else(|| DaemonError::NotFound(format!("Session '{}'", self.sid)))
    }

    /// Says `text` on the session's active turn (else its first), and in the daemon's log.
    async fn note(&self, text: String) {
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
                t.activity.push(make_turn_activity_item(text.clone(), now));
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

    /// Carries out what routes asked of this session, in order, and answers each.
    async fn serve(&mut self) {
        let mut answered = Vec::new();
        for ask in self.asks.take() {
            // Its route stopped waiting (timed out or went away): nothing is done for it.
            if ask.reply.is_closed() {
                continue;
            }
            let answer = Box::pin(self.carry_out(ask.command)).await;
            answered.push((ask.reply, answer));
        }
        if answered.is_empty() {
            return;
        }
        // The card branches the commands changed are stored once, before the routes answer.
        self.refresh_card_git().await;
        for (reply, answer) in answered {
            let _ = reply.send(answer.map_err(|e| e.to_string()));
        }
    }

    /// Reads each card's Git state (its branch still there, its commits not yet in the
    /// session's branches) and stores what changed. When Git cannot be read the stored
    /// values stay; it never stops the driver.
    async fn refresh_card_git(&mut self) {
        self.card_git_dirty = false;
        let session = match self.session().await {
            Ok(session) => session,
            Err(err) => {
                tracing::debug!(session = %self.sid, "card branches not read: {err}");
                return;
            }
        };
        let delivery = self.runs.delivery_driver();
        let cache = &mut self.card_commits;
        let read = match read_card_git(&self.store, &delivery, &session, cache).await {
            Ok(Some(read)) => read,
            Ok(None) => return,
            Err(err) => {
                tracing::debug!(session = %self.sid, "card branches not read: {err}");
                return;
            }
        };
        // A compare-and-swap that leaves the session's status as stored, then `CardGitUpdated`.
        if let Err(err) = announce_card_git(self.store.db(), &self.sid, &read, None).await {
            tracing::warn!(session = %self.sid, error = %err, "card branches not stored");
        }
    }

    async fn carry_out(&mut self, command: SessionCommand) -> Result<Answer, DaemonError> {
        // A session inside is delivered by the step that runs it, never on its own.
        let delivery = matches!(
            command,
            SessionCommand::Deliver { .. }
                | SessionCommand::BringTargetIn { .. }
                | SessionCommand::TidyBranches { .. }
                | SessionCommand::TakeBack { .. }
                | SessionCommand::RequeueTakenBack { .. }
        );
        if delivery && self.session().await?.child_of.is_some() {
            let why = ("session_inside", DELIVERED_BY_ITS_STEP.to_owned());
            if let SessionCommand::TakeBack { .. } = command {
                return Ok(Answer::TakenBack(Err(why)));
            }
            if let SessionCommand::RequeueTakenBack { .. } = command {
                return Ok(Answer::Requeued(Err(why)));
            }
            return Err(DaemonError::Conflict {
                message: why.1,
                current_version: 0,
            });
        }
        if let SessionCommand::Deliver {
            delivery_id,
            folder_id,
        } = command
        {
            // A delivery record that was lost is kept again first, even while this driver
            // keeps running (a new driver does it when it starts).
            self.recover_deliveries().await;
            Ok(Answer::Delivered(
                self.deliver_folder(delivery_id, &folder_id).await?,
            ))
        } else if let SessionCommand::BringTargetIn { folder_id } = command {
            Ok(Answer::BroughtIn(
                Box::pin(self.bring_target_in(&folder_id)).await?,
            ))
        } else if let SessionCommand::TidyBranches { folder_id } = command {
            let session = self.session().await?;
            let folder = delivery_folder(&self.store, &session, &folder_id).await?;
            let folder = folder.map_err(DaemonError::Unprocessable)?;
            let delivery = self.runs.delivery_driver();
            Ok(Answer::Tidied(
                tidy_folder(self.store.db(), &delivery, &session, &folder).await?,
            ))
        } else if let SessionCommand::CommitDocuments { turn_id, title } = command {
            self.commit_documents_out(&turn_id, &title).await;
            Ok(Answer::Committed)
        } else if let SessionCommand::DeleteCard {
            card_id,
            confirm_delete_commits,
        } = command
        {
            let deleted = self.delete_card(&card_id, confirm_delete_commits).await?;
            Ok(Answer::CardDeleted(deleted))
        } else if let SessionCommand::TakeBack { delivery_id } = command {
            Ok(Answer::TakenBack(
                Box::pin(self.take_back(&delivery_id)).await?,
            ))
        } else if let SessionCommand::RequeueTakenBack { card_ids } = command {
            let outcome = self
                .requeue_taken_back(card_ids)
                .await?
                .map(|()| ReturnCardOutcome::Returned);
            Ok(Answer::Requeued(outcome))
        } else if let SessionCommand::ReturnCard {
            card_id,
            comment,
            from_chat,
        } = command
        {
            Ok(Answer::Requeued(
                self.return_card(&card_id, comment, from_chat == Some(true))
                    .await?,
            ))
        } else if let SessionCommand::EditCard { .. } | SessionCommand::MergeCard { .. } = command {
            self.change_card(command).await
        } else if let SessionCommand::CheckWorkSettled = command {
            Ok(Answer::Settled(self.work_settled()))
        } else if let SessionCommand::DeliveryTimingChanged = command {
            Box::pin(self.deliver_when_due(&[DeliveryTrigger::TimingChanged])).await;
            Ok(Answer::TimingApplied)
        } else if let SessionCommand::ResumeAfterQuestions {
            turn_id,
            card_id,
            node_id: _,
        } = command
        {
            self.resume_after_questions(turn_id, card_id).await?;
            Ok(Answer::TimingApplied)
        } else if let SessionCommand::Notify { kind, text } = command {
            let kind = if kind == flow_contracts::AttentionKind::QuotaExhausted {
                NotificationKind::QuotaExhausted
            } else {
                NotificationKind::NeedsYou
            };
            self.platform.tell(kind, text);
            Ok(Answer::TimingApplied)
        } else {
            Err(DaemonError::BadRequest(format!(
                "{command:?} is not delivery work"
            )))
        }
    }

    /// Whether no card or step work of the session is going on: no run is live (a card's, a
    /// step's or a step check's), none has ended unrecorded and no card's run is about to start.
    /// A merge is carried out inside one pass, so none goes on while the driver answers. What
    /// the status reads is not asked: a round waiting at one card's gate may run another card.
    fn work_settled(&self) -> Result<(), DriverRefusal> {
        let idle = self.live.is_empty()
            && self.running.is_empty()
            && self.checking.is_empty()
            && self.starts.is_empty();
        if idle {
            return Ok(());
        }
        let why = "A card or a step is still running; pause the session or let it finish first";
        Err(("session_running", why.to_owned()))
    }

    async fn resume_after_questions(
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

    async fn auto_answer_on(&self, s: &Session) -> Result<bool, DaemonError> {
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

    async fn sync_auto_answers(&mut self, halt: Option<Halt>) -> Result<(), DaemonError> {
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

    async fn dispatch_auto_answer(&mut self, inv: String) -> Result<bool, DaemonError> {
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

    /// A person returns the card to the Backlog ([`check_move`] from its stored column, or out
    /// of this round's selection if it has not started yet): each run of it going is cut as a
    /// cancel cuts a run, its attempt recorded as stopped by the return (never retried, holding
    /// nothing), then the card moves with its `CardMoved` and the engine lets go of it for this
    /// round ([`EngineEvent::CardReturned`]). A card chosen by this round's selection gate that
    /// has not started leaves the round with a `CardMoved` from the Backlog to the Backlog
    /// (reason `Returned`) and no column change. Its branch, worktree and commits stay.
    /// Refused, with nothing changed, as the rule refuses.
    async fn return_card(
        &mut self,
        card_id: &CardId,
        comment: Option<String>,
        from_chat: bool,
    ) -> Result<Result<ReturnCardOutcome, DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let card = card.ok_or_else(|| DaemonError::NotFound(format!("Card '{card_id}'")))?;
        let run = (!is_ended(session.status)).then_some(&self.state);
        if from_chat {
            let kind = card.kind.unwrap_or_default();
            let has_live_run = (self.run_ids.iter())
                .any(|(k, r)| k.card_id.as_ref() == Some(card_id) && self.live.contains(r));
            let has_running_work = !is_ended(session.status)
                && (card.column == BoardColumn::InProgress
                    || in_work(&self.state, card_id)
                    || has_live_run
                    || self.starts.iter().any(|st| &st.card_id == card_id));
            if kind != CardKind::Integration && card.column != BoardColumn::Done && has_running_work
            {
                let staged = comment.unwrap_or_default();
                let mut changed = false;
                edit_session(self.store.db(), &self.sid, self.ended, |s| {
                    let Some(c) = s.cards.iter_mut().find(|c| &c.id == card_id) else {
                        return Ok(false);
                    };
                    if c.kind == Some(CardKind::Integration) || c.column == BoardColumn::Done {
                        return Ok(false);
                    }
                    let next = Some(staged.clone());
                    changed = c.pending_chat_return != next;
                    c.pending_chat_return = next;
                    c.updated_at_utc_ms = now_utc_ms();
                    Ok(true)
                })
                .await?;
                if changed {
                    self.event(
                        SessionEvent::CardUpdated {
                            card_id: card_id.clone(),
                            changed_fields: vec!["pending_chat_return".to_owned()],
                        },
                        None,
                    )
                    .await?;
                }
                return Ok(Ok(ReturnCardOutcome::StagedPendingConfirm));
            }
        }
        if check_edit(card, run) == Err(CardLocked::Chosen) {
            // Logged as a return that leaves the card where it is: a restarted driver and the
            // session's read leave it out of the round from the log.
            let returned = SessionEvent::CardMoved {
                card_id: card_id.clone(),
                from: card.column,
                to: card.column,
                by: Actor::User,
                previous_branch_head: None,
                reason: Some(CardMoveReason::Returned),
                comment,
            };
            self.event(returned, None).await?;
            let card_id = card_id.clone();
            self.apply(EngineEvent::CardReturned { card_id })?;
            return Ok(Ok(ReturnCardOutcome::Returned));
        }
        let returned = CardMoveReason::Returned;
        let kind = card.kind.unwrap_or_default();
        if let Err(refused) = check_move_for(kind, returned, Mover::Person, card.column) {
            return Ok(Err(("card_not_returned", refused.to_string())));
        }
        let cut = Box::pin(self.cut_card_runs(card_id, RETURNED_CUT)).await?;
        // Only a written return lets go of its cut runs; else they end as a cancelled run does.
        let moved = self.move_card(card_id, returned, Mover::Person, comment, None, |_| {});
        if let Err(refused) = moved.await? {
            return Ok(Err(("card_not_returned", refused.to_string())));
        }
        self.returned_runs.extend(cut);
        let card_id = card_id.clone();
        self.apply(EngineEvent::CardReturned { card_id })?;
        Ok(Ok(ReturnCardOutcome::Returned))
    }

    /// Cuts each run of the card going as a cancel cuts a run, its attempt recorded as stopped
    /// with `text` (never retried, holding nothing). Answers the runs cut: added to
    /// `returned_runs`, they let go of the card once they end.
    async fn cut_card_runs(
        &mut self,
        card_id: &CardId,
        text: &str,
    ) -> Result<Vec<RunId>, DaemonError> {
        let going: Vec<(UnitKey, RunId)> = (self.run_ids.iter())
            .filter(|(k, run)| k.card_id.as_ref() == Some(card_id) && self.live.contains(*run))
            .map(|(k, run)| (k.clone(), run.clone()))
            .collect();
        let mut cut = Vec::new();
        for (key, run_id) in going {
            let _ = self.runs.cancel_run(&run_id).await;
            self.live.remove(&run_id);
            self.card_runs.remove(&run_id);
            self.save_attempt(&key, Cp::Failed, Some(text.to_owned()), None)
                .await?;
            cut.push(run_id);
        }
        Ok(cut)
    }

    /// A chosen card whose prerequisite can no longer finish
    /// ([`SessionState::prerequisites_lost`]) goes to Blocked (`prerequisite_blocked`, by the
    /// run) with a comment naming the card it waited for. A run of it going is cut first, as a
    /// return cuts one, and the engine lets go of its work this round. Nothing takes it out of
    /// Blocked but a person's return to the Backlog. A card gone from the store moves nothing.
    async fn block_waiting(&mut self, card_id: CardId) -> Result<bool, DaemonError> {
        let mut lost = self.state.prerequisites_lost().into_iter();
        let Some((_, code)) = lost.find(|(c, _)| c == &card_id) else {
            return Ok(false);
        };
        let session = self.session().await?;
        let waited = session.cards.iter().find(|c| c.code == code);
        let comment = waiting_comment(&code, waited.map(|w| w.title.as_str()));
        let cut = Box::pin(self.cut_card_runs(&card_id, PREREQUISITE_CUT)).await?;
        if !cut.is_empty() {
            let card_id = card_id.clone();
            self.apply(EngineEvent::CardReturned { card_id })?;
        }
        let reason = CardMoveReason::PrerequisiteBlocked;
        let moved = self.move_card(&card_id, reason, Mover::Run, Some(comment), None, |_| {});
        let moved = moved_or_gone(Box::pin(moved).await)?;
        self.returned_runs.extend(cut);
        Ok(moved == Some(true))
    }

    /// A person's change of a card ([`Self::edit_card`], [`Self::retry_merge`]).
    async fn change_card(&mut self, command: SessionCommand) -> Result<Answer, DaemonError> {
        let changed = if let SessionCommand::EditCard {
            card_id,
            edit,
            dependency,
        } = &command
        {
            self.edit_card(card_id, edit, dependency.as_ref()).await?
        } else if let SessionCommand::MergeCard { card_id } = &command {
            Box::pin(self.retry_merge(card_id)).await?
        } else {
            let why = format!("{command:?} is not a change of a card");
            return Err(DaemonError::BadRequest(why));
        };
        Ok(Answer::CardChanged(changed))
    }

    /// A person's edit of the card ([`update_session_card_once`]), decided on this driver's
    /// engine state (nothing held once the session ended) and written under the version read:
    /// the run cannot take the card between the check and the write.
    async fn edit_card(
        &self,
        card_id: &CardId,
        edit: &UpdateSessionCardRequest,
        dependency: Option<&CardDependencyEdit>,
    ) -> Result<Result<(), Spec002ApiError>, DaemonError> {
        for _ in 0..EDIT_TRIES {
            let session = self.session().await?;
            let before = session.cards.iter().find(|c| &c.id == card_id).cloned();
            let run = (!is_ended(session.status)).then_some(&self.state);
            let (edit, store) = (edit.clone(), &self.store);
            let edited = update_session_card_once(store, session, card_id, edit, dependency, run);
            match edited.await {
                Ok(None) => {}
                Ok(Some(after)) => {
                    if let Some(ev) = card_updated_ev(card_id, before.as_ref(), &after.cards) {
                        self.event(ev, None).await?;
                    }
                    return Ok(Ok(()));
                }
                Err(refused) => return Ok(Err(refused)),
            }
        }
        Err(DaemonError::Internal(format!(
            "Card '{card_id}' was not edited: the session kept changing"
        )))
    }

    /// Tries the merge of a card that a failed merge left in Blocked again, as a pass does
    /// ([`EngineCommand::MoveCard`]): Done once its work is in the session branch, else still
    /// Blocked. Refused when the session has ended, or the card is not Blocked with its last
    /// `CardMoved` in the log a `merge_blocked` one.
    async fn retry_merge(
        &mut self,
        card_id: &CardId,
    ) -> Result<Result<(), Spec002ApiError>, DaemonError> {
        let session = self.session().await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let card = card.ok_or_else(|| DaemonError::NotFound(format!("Card '{card_id}'")))?;
        let refused = |why: &str| Ok(Err(card_refused("not_blocked_by_merge", why.to_owned())));
        if is_ended(session.status) {
            return refused("The session has ended; it merges no more cards.");
        }
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        let log = self.store.db().event_store().replay(&filter, 0, u32::MAX);
        let last = log.await?.into_iter().rev().find_map(|e| {
            if let EventPayload::Session(SessionEvent::CardMoved {
                card_id: moved,
                reason,
                ..
            }) = e.payload
                && &moved == card_id
            {
                Some(reason)
            } else {
                None
            }
        });
        let merge_blocked = last == Some(Some(CardMoveReason::MergeBlocked));
        if card.column != BoardColumn::Blocked || !merge_blocked {
            return refused("The card is not blocked by a merge; there is no merge to try again.");
        }
        let (card_id, to) = (card_id.clone(), BoardColumn::Done);
        Box::pin(self.exec(EngineCommand::MoveCard { card_id, to })).await?;
        Ok(Ok(()))
    }

    /// When the run of `key` that ended was cut by a return to the Backlog: the review gates
    /// and holds it waited at go with it, and nothing else is recorded. `false` for any other
    /// run.
    async fn let_go(&mut self, key: &UnitKey) -> Result<bool, DaemonError> {
        let Some(run_id) = self.run_ids.get(key).cloned() else {
            return Ok(false);
        };
        if !self.returned_runs.remove(&run_id) {
            return Ok(false);
        }
        let _ = self.runs.attempt_end(&run_id).await;
        release_run(&self.held, self.store.db(), &self.sid, &run_id).await;
        self.close_run_gates(key).await?;
        self.sync_node_gates().await?;
        self.repairing.remove(key);
        self.branches.remove(key);
        self.folder_branches.remove(key);
        Ok(true)
    }

    /// Whether the card runs now or is about to: a run of it is going, or its unit of this
    /// round has not ended.
    fn card_busy(&self, card_id: &CardId) -> bool {
        let live = (self.run_ids.iter())
            .any(|(k, run)| k.card_id.as_ref() == Some(card_id) && self.live.contains(run));
        live || (self.state.units.iter()).any(|((_, card), unit)| {
            card.as_ref() == Some(card_id)
                && unit.round == self.state.round
                && !matches!(unit.phase, UnitPhase::Succeeded | UnitPhase::Failed)
        })
    }

    /// Deletes the card from the board with its own worktree and its own branch in every Git
    /// folder of the session, once everything is checked: refused (with its code) while the
    /// card runs or is about to, while its branch holds commits not in the session or its
    /// checkout holds uncommitted changes unless `confirm` says the user accepts losing them,
    /// when its branch moved since it was counted, or when Git lists its checkout at a folder
    /// that is gone and cannot forget it.
    async fn delete_card(
        &mut self,
        card_id: &CardId,
        confirm: bool,
    ) -> Result<Result<(), DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        let Some(card) = session.cards.iter().find(|c| &c.id == card_id).cloned() else {
            return Err(DaemonError::NotFound(format!(
                "Card '{card_id}' not found in session '{}'",
                self.sid
            )));
        };
        let code = card.code.as_str();
        if self.card_busy(card_id) {
            let why = format!(
                "Card {code} is running in a step; return it to the Backlog before deleting it"
            );
            return Ok(Err(("card_running", why)));
        }
        let run = (!is_ended(session.status)).then_some(&self.state);
        if let Err(locked) = check_delete(&card, &session.cards, run) {
            return Ok(Err((locked_code(&locked), locked.to_string())));
        }
        let delivery = self.runs.delivery_driver();
        // (repo, the card's checkout there, whether it exists, the branch head counted)
        let mut found = Vec::new();
        let (mut commits, mut dirty) = (0_u32, false);
        if let Some(branch) = own_card_branch(&self.sid, &card) {
            let card_ref = format!("refs/heads/{branch}");
            for r in card_repos(&self.store, &session).await? {
                let bases: Vec<&str> = r.bases.iter().map(String::as_str).collect();
                let counted = delivery.card_commits(&r.repo, &branch, &bases).await?;
                commits = commits.saturating_add(counted.as_ref().map_or(0, |c| c.1));
                let dest = (self.store.paths()).card_worktree(&self.sid, &r.folder_id, card_id);
                let wt = match &dest {
                    Some(dest) => tokio::fs::canonicalize(dest).await.ok(),
                    None => None,
                };
                if let Some(wt) = &wt {
                    let clean = clean_card_checkout(&r.repo, wt, &card_ref).await;
                    dirty |= !clean.map_err(DaemonError::Unprocessable)?;
                }
                found.push((r.repo, dest, wt, counted.map(|c| c.0)));
            }
            if let Err(refusal) = guard_card_delete(commits, confirm) {
                return Ok(Err(("card_has_commits", format!("Card {code}: {refusal}"))));
            }
            if dirty && !confirm {
                let why = format!(
                    "Card {code}'s checkout has uncommitted changes; confirm to delete them"
                );
                return Ok(Err(("uncommitted_changes_would_be_lost", why)));
            }
            for (repo, dest, wt, head) in found {
                if let Some(wt) = wt {
                    let clean = clean_card_checkout(&repo, &wt, &card_ref).await;
                    if clean.map_err(DaemonError::Unprocessable)? {
                        let removed = remove_clean_card_worktree(&delivery, &repo, &wt, &branch);
                        removed.await.map_err(DaemonError::Unprocessable)?;
                    } else {
                        // Confirmed: forced only once it is proven this card's own checkout.
                        let checkout = CardWorktree {
                            path: wt,
                            branch: branch.clone(),
                        };
                        delivery.remove_card_worktree(&repo, &checkout).await?;
                    }
                } else if let Some(dest) = dest
                    && let Err(err) = delivery
                        .forget_missing_worktree(&repo, &dest, &branch)
                        .await
                {
                    let why = format!(
                        "Git still lists Card {code}'s checkout at {}, a folder that is gone, \
                         and could not forget it: {err}",
                        dest.display()
                    );
                    return Ok(Err(("worktree_missing_but_registered", why)));
                }
                let Some(head) = head else {
                    continue;
                };
                let deleted = delivery.delete_card_branch(&repo, &branch, &head).await?;
                if deleted == CardBranchDeletion::Moved {
                    let why = format!(
                        "Card {code}'s branch {branch} moved since it was counted; look again \
                         before deleting it"
                    );
                    return Ok(Err(("card_branch_moved", why)));
                }
            }
        }
        // No card waits for it ([`check_delete`]), on the board as this write reads it too: a
        // card added meanwhile that waits for it keeps it.
        let mut waited_for = None;
        self.try_edit(|s| {
            let card = s.cards.iter().find(|c| &c.id == card_id);
            waited_for = card.and_then(|c| match check_delete(c, &s.cards, None) {
                Err(locked @ CardLocked::DependedOn(_)) => Some(locked),
                Ok(())
                | Err(CardLocked::NotInBacklog(_) | CardLocked::Working | CardLocked::Chosen) => {
                    None
                }
            });
            if waited_for.is_none() {
                remove_cards(s, &[card_id]);
            }
            Ok(waited_for.is_none())
        })
        .await?;
        if let Some(locked) = waited_for {
            return Ok(Err((locked_code(&locked), locked.to_string())));
        }
        let code = card.code.clone();
        self.state.cards.retain(|c| &c.id != card_id);
        (self.state.units).retain(|(_, card), _| card.as_ref() != Some(card_id));
        self.event(
            SessionEvent::CardDeleted {
                card_id: card_id.clone(),
                code,
            },
            None,
        )
        .await?;
        Ok(Ok(()))
    }

    /// Delivers the folder's session branch into the target branch it was launched with. A
    /// target that moved is always logged (`DeliveryFinished`) before anything else; a record
    /// that cannot be kept is noted and does not undo it. With the project's tidy-up on, a
    /// delivery is followed by one. While a step of this round with a change in the folder
    /// waits for its review, the folder is refused before anything is logged.
    async fn deliver_folder(
        &mut self,
        delivery_id: DeliveryId,
        folder_id: &str,
    ) -> Result<FolderDeliveryResult, DaemonError> {
        let session = self.session().await?;
        let (changes, gates) = step_work(self.store.db(), &self.sid).await?;
        let found = delivery_folder(&self.store, &session, folder_id).await?;
        let held = |f: &DeliveryFolder| {
            let turn = review_holding_delivery(&gates, &changes, &f.id, session.current_round)?;
            let step = session.turns.iter().find(|t| t.id == turn);
            let title = step.map_or(turn.as_str(), |t| t.title.as_str());
            Some(format!(
                "{} was not delivered: '{title}' waits for your review",
                f.label
            ))
        };
        let folder = match found.and_then(|f| held(&f).map_or(Ok(f), Err)) {
            Ok(folder) => folder,
            Err(reason) => {
                return Ok(FolderDeliveryResult {
                    folder_id: folder_id.to_owned(),
                    delivery_id: None,
                    outcome: DeliveryOutcome::Refused {
                        reason,
                        files: None,
                    },
                });
            }
        };
        let started = SessionEvent::DeliveryStarted {
            delivery_id: delivery_id.clone(),
            folder_id: folder.id.clone(),
            target_branch: folder.target.clone(),
        };
        self.event(started, None).await?;
        let delivery = self.runs.delivery_driver();
        let source = (delivery.identity(&folder.repo).await.ok().flatten()).map(|r| r.source);
        let req = DeliverRequest {
            delivery_id: delivery_id.clone(),
            repo: folder.repo.clone(),
            session_branch: folder.session_branch.clone(),
            target_branch: folder.target.clone(),
            message: format!("Deliver {}: {}", folder.session_branch, session.title),
            author_mode: session.commit_author_mode,
        };
        let outcome = (delivery.deliver(&req).await).unwrap_or_else(|e| DeliveryOutcome::Refused {
            reason: e.to_string(),
            files: None,
        });
        let finished = SessionEvent::DeliveryFinished {
            delivery_id: delivery_id.clone(),
            outcome: outcome.clone(),
        };
        self.event(finished, None).await?;
        if let DeliveryOutcome::Delivered {
            previous_head,
            delivered_head,
        } = &outcome
        {
            // Without its record, the delivery's cards are found again from the card branches
            // too: a tidy-up waits until the record is kept.
            let mut recorded = true;
            if previous_head != delivered_head {
                let heads = (previous_head.as_str(), delivered_head.as_str());
                let at = now_utc_ms();
                let kept =
                    self.keep_delivery(&delivery, &folder, &delivery_id, heads, (source, at));
                if let Err(err) = kept.await {
                    recorded = false;
                    let target = &folder.target;
                    self.note(format!("Delivery {delivery_id} reached {target}, but its record was not kept: {err}")).await;
                }
            }
            let project = self.store.db().get_workspace_project().await;
            let project = project.map_err(|e| DaemonError::Internal(e.to_string()))?;
            let tidy = (project.and_then(|p| p.settings)).and_then(|s| s.tidy_up) == Some(true);
            if tidy && recorded {
                let db = self.store.db();
                if let Err(err) = tidy_folder(db, &delivery, &session, &folder).await {
                    self.note(format!("Tidy-up left the branches: {err}")).await;
                }
            }
            if let Err(err) = self.unblock_fixed(&folder.id).await {
                self.note(format!("The session stays blocked on its fix card: {err}"))
                    .await;
            }
        }
        Ok(FolderDeliveryResult {
            folder_id: folder.id,
            delivery_id: Some(delivery_id),
            outcome,
        })
    }

    /// Keeps the delivery, made at `at` with the identity from `identity_source`, with the
    /// folder's `Done` cards whose merged work it brought and the folder's change sets recorded
    /// by then that no earlier delivery brought: a delivery takes the whole session branch, and
    /// a squash leaves no ancestry to read this from later.
    async fn keep_delivery(
        &self,
        delivery: &GitDeliveryDriver,
        folder: &DeliveryFolder,
        delivery_id: &DeliveryId,
        (previous, delivered): (&str, &str),
        (identity_source, at): (Option<GitIdentitySource>, i64),
    ) -> Result<(), DaemonError> {
        let session = self.session().await?;
        let mut cards = Vec::new();
        for card in session.cards.iter().filter(|c| {
            c.column == BoardColumn::Done
                && c.taken_back_delivery_id.is_none()
                && carries_merged_work(c)
                && c.folder_id.as_ref().is_none_or(|f| f == &folder.id)
        }) {
            let Some(branch) = &card.branch_name else {
                continue;
            };
            let card_of = (branch.as_str(), card.code.as_str());
            if delivery
                .brought_card(&folder.repo, card_of, previous, delivered)
                .await?
            {
                cards.push(card.id.clone());
            }
        }
        let db = self.store.db();
        let mut changes = db.list_change_sets(&self.sid).await?;
        changes.retain(|c| c.recorded_at_utc_ms <= at);
        let records = db.list_session_deliveries(&self.sid).await?;
        let carried = undelivered_change_sets(&changes, &records, &folder.id);
        let record = DeliveryRecord {
            delivery_id: delivery_id.clone(),
            repo: folder.repo.clone(),
            target_branch: folder.target.clone(),
            previous_head: previous.to_owned(),
            delivered_head: delivered.to_owned(),
            delivered_at_utc_ms: at,
            session_id: Some(self.sid.clone()),
            folder_id: Some(folder.id.clone()),
            cards: Some(cards),
            change_sets: (!carried.is_empty()).then_some(carried),
            identity_source,
            taken_back: None,
        };
        self.store.db().save_delivery(&record).await?;
        // Sessions have no parent session yet: every session is a top-level one.
        let first = record_first_version(FirstVersionFacts {
            recorded_at_utc_ms: session.first_version_at_utc_ms,
            top_level: true,
            done_cards_delivered: u32::try_from(record.cards.iter().flatten().count())
                .unwrap_or(u32::MAX),
            delivered_at_utc_ms: at,
        });
        // Set only while unset, so a replayed or recovered delivery never records it again. The
        // delivery's record is kept already: a failure here is only noted.
        if let Some(at) = first
            && let Err(err) = self.first_version(delivery_id, at).await
        {
            self.note(format!("The first version was not recorded: {err}"))
                .await;
        }
        Ok(())
    }

    /// Records `at` as the session's first version, with its `FirstVersionDelivered`, unless one
    /// is recorded already.
    async fn first_version(&self, delivery_id: &DeliveryId, at: i64) -> Result<(), DaemonError> {
        if self.store.db().set_first_version(&self.sid, at).await? {
            let delivery_id = delivery_id.clone();
            let first = SessionEvent::FirstVersionDelivered { delivery_id };
            self.event(first, None).await?;
        }
        Ok(())
    }

    /// Keeps again, from the log, every delivery that moved a target branch and has no record
    /// (`DeliveryFinished` was logged, then keeping the record failed): `DeliveryStarted` says
    /// the folder and target, `DeliveryFinished` the two heads, and the cards are those it
    /// brought. A failure is noted and never stops the driver.
    async fn recover_deliveries(&self) {
        if let Err(err) = self.try_recover_deliveries().await {
            self.note(format!(
                "A lost delivery record could not be kept again: {err}"
            ))
            .await;
        }
    }

    async fn try_recover_deliveries(&self) -> Result<(), DaemonError> {
        let db = self.store.db();
        let kept: BTreeSet<DeliveryId> = (db.list_session_deliveries(&self.sid).await?)
            .into_iter()
            .map(|r| r.delivery_id)
            .collect();
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        let (mut started, mut lost, mut first_logged) = (BTreeMap::new(), Vec::new(), false);
        let mut taken_logged = BTreeSet::new();
        for stored in db.event_store().replay(&filter, 0, u32::MAX).await? {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            first_logged |= matches!(event, SessionEvent::FirstVersionDelivered { .. });
            if let SessionEvent::DeliveryTakenBack { delivery_id, .. } = &event {
                taken_logged.insert(delivery_id.clone());
            }
            if let SessionEvent::DeliveryStarted {
                delivery_id,
                folder_id,
                target_branch,
            } = event
            {
                started.insert(delivery_id, (folder_id, target_branch));
            } else if let SessionEvent::DeliveryFinished {
                delivery_id,
                outcome:
                    DeliveryOutcome::Delivered {
                        previous_head,
                        delivered_head,
                    },
            } = event
                && previous_head != delivered_head
                && !kept.contains(&delivery_id)
                && let Some((folder_id, target)) = started.get(&delivery_id)
            {
                let heads = (previous_head, delivered_head);
                let at = stored.ts_utc_ms;
                lost.push((delivery_id, folder_id.clone(), target.clone(), heads, at));
            }
        }
        // A first version recorded without its event (or not at all, though a kept delivery
        // brought cards) is completed from the earliest such delivery.
        if !first_logged {
            let records = db.list_session_deliveries(&self.sid).await?;
            let earliest = (records.iter())
                .filter(|r| r.cards.as_ref().is_some_and(|c| !c.is_empty()))
                .min_by_key(|r| r.delivered_at_utc_ms);
            if let Some(record) = earliest {
                let session = self.session().await?;
                let at = (session.first_version_at_utc_ms).unwrap_or(record.delivered_at_utc_ms);
                let delivery_id = record.delivery_id.clone();
                // A failure here is noted and retried at the next check; it never holds back
                // the recovery of lost deliveries below.
                let recorded = match db.set_first_version(&self.sid, at).await {
                    Ok(_) => self
                        .event(SessionEvent::FirstVersionDelivered { delivery_id }, None)
                        .await
                        .map(|_| ()),
                    Err(err) => Err(err),
                };
                if let Err(err) = recorded {
                    tracing::warn!(session = %self.sid, error = %err, "first version not recorded yet");
                }
            }
        }
        // A take-back whose mark was kept but whose cards and event were not is finished now.
        for record in db.list_session_deliveries(&self.sid).await? {
            if record.taken_back.is_some() && !taken_logged.contains(&record.delivery_id) {
                self.mark_taken_back(&record).await?;
            }
        }
        if lost.is_empty() {
            return Ok(());
        }
        let session = self.session().await?;
        let folders = session_folders(&self.store, &session).await?;
        let delivery = self.runs.delivery_driver();
        for (delivery_id, folder_id, target, (previous, delivered), at) in lost {
            let Some(found) = folders.iter().find(|f| f.id == folder_id) else {
                continue;
            };
            let binding =
                (session.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder_id);
            let folder = DeliveryFolder {
                id: folder_id,
                label: found.label.clone(),
                repo: found.path.clone(),
                target,
                session_branch: (binding.and_then(|b| b.session_branch.clone()))
                    .unwrap_or_default(),
            };
            let heads = (previous.as_str(), delivered.as_str());
            self.keep_delivery(&delivery, &folder, &delivery_id, heads, (None, at))
                .await?;
            tracing::info!(session = %self.sid, delivery = %delivery_id, "a lost delivery record was kept again");
        }
        Ok(())
    }

    /// Takes the delivery back with one revert commit ([`DeliveryDriver::take_back`]). Refused,
    /// with nothing changed, as that refuses, when it was taken back already, or while any run
    /// of the session is live. `DeliveryTakeBackStarted` is logged before Git is written, so a
    /// stop before the record is kept is reconciled at the next start
    /// ([`Self::recover_take_backs`]). The mark is kept on the record first, then the cards are
    /// marked and `DeliveryTakenBack` logged; a revert Git already holds for a record without
    /// its mark is kept the same way. Then the documents of record go onto the session branch
    /// again, when the project syncs them. Asked again for a delivery taken back, the session
    /// branch still gets a revert it missed, and the answer is `already_taken_back`.
    async fn take_back(
        &mut self,
        delivery_id: &DeliveryId,
    ) -> Result<Result<DeliveryRecord, DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        let records = self.store.db().list_session_deliveries(&self.sid).await?;
        let Some(record) = records.into_iter().find(|r| &r.delivery_id == delivery_id) else {
            let sid = &self.sid;
            let why = format!("Delivery '{delivery_id}' not found in session '{sid}'");
            return Err(DaemonError::NotFound(why));
        };
        if !self.live.is_empty() {
            let why = "A step of the session is running; take it back once it has finished";
            return Ok(Err(("session_busy", why.to_owned())));
        }
        let req = take_back_request(&session, record, &self.sid);
        if req.record.taken_back.is_none() {
            // A take-back Git would refuse is answered before anything is logged, so a refusal
            // leaves no started take-back for every later start to look up again. `take_back`
            // checks again under the repository lock.
            let preview = self.runs.delivery_driver().preview_take_back(&req).await?;
            match preview.blocked {
                Some(TakeBackBlocked::Conflict { files }) => {
                    let why = format!("Later commits change the same lines: {}", files.join(", "));
                    return Ok(Err(("later_commits_conflict", why)));
                }
                Some(TakeBackBlocked::Refused { reason, files }) if !files.is_empty() => {
                    let why = format!("{reason}: {}", files.join(", "));
                    return Ok(Err(("changes_in_the_way", why)));
                }
                Some(TakeBackBlocked::Refused { reason, .. }) => {
                    return Ok(Err(("take_back_refused", reason)));
                }
                Some(TakeBackBlocked::AlreadyTakenBack { .. }) | None => {}
            }
            let started = SessionEvent::DeliveryTakeBackStarted {
                delivery_id: delivery_id.clone(),
            };
            self.event(started, None).await?;
        }
        let (revert_commit, left) = match self.runs.delivery_driver().take_back(&req).await? {
            TakeBackOutcome::TakenBack { revert_commit }
            | TakeBackOutcome::AlreadyTakenBack { revert_commit } => (revert_commit, None),
            TakeBackOutcome::SessionBranchNotReverted {
                revert_commit,
                reason,
            } => (revert_commit, Some(reason)),
            TakeBackOutcome::Conflict { files } => {
                let why = format!("Later commits change the same lines: {}", files.join(", "));
                return Ok(Err(("later_commits_conflict", why)));
            }
            TakeBackOutcome::Refused { reason, files } if !files.is_empty() => {
                let why = format!("{reason}: {}", files.join(", "));
                return Ok(Err(("changes_in_the_way", why)));
            }
            TakeBackOutcome::Refused { reason, .. } => {
                return Ok(Err(("take_back_refused", reason)));
            }
        };
        if let Some(reason) = &left {
            let text = format!("Delivery {delivery_id} was taken back, but {reason}");
            self.note(text).await;
        }
        // A session branch a tidy-up deleted gets no revert: the target was taken back alone.
        // Git has written the revert: a failed read here never keeps the record from being kept.
        let delivery = self.runs.delivery_driver();
        let (repo, branch) = (&req.record.repo, &req.session_branch);
        let gone = matches!(delivery.branch_head(repo, branch).await, Ok(None));
        if gone && req.record.taken_back.is_none() {
            let target = &req.record.target_branch;
            self.note(format!(
                "Delivery {delivery_id} was taken back on {target} only: the session branch \
                 {branch} was tidied away"
            ))
            .await;
        }
        if let Some(mark) = &req.record.taken_back {
            let why = format!(
                "Delivery {delivery_id} was taken back by {}",
                mark.revert_commit
            );
            return Ok(Err(("already_taken_back", why)));
        }
        let mut record = req.record;
        record.taken_back = Some(TakenBackMark {
            revert_commit,
            taken_back_at_utc_ms: now_utc_ms(),
        });
        self.store.db().save_delivery(&record).await?;
        self.mark_taken_back(&record).await?;
        let first = session.turns.first().map(|t| t.id.clone());
        if let Some(turn_id) = session.active_turn_id.clone().or(first).filter(|_| !gone) {
            let title = format!("after taking back {delivery_id}");
            self.commit_documents_out(&turn_id, &title).await;
        }
        Ok(Ok(record))
    }

    /// At start: a take-back logged as started whose record has no mark (the daemon stopped
    /// between Git's revert and keeping the record) is looked up in Git. When the target holds
    /// its revert, the session branch gets its own revert if it missed it (the daemon stopped
    /// between the two refs), through the same path as a second take-back, and the revert is
    /// kept on the record; [`Self::recover_deliveries`] then marks its cards and logs it. A
    /// target without the revert is left alone. A failure is noted and never stops the driver.
    async fn recover_take_backs(&self) {
        if let Err(err) = self.try_recover_take_backs().await {
            self.note(format!("A take-back could not be reconciled: {err}"))
                .await;
        }
    }

    async fn try_recover_take_backs(&self) -> Result<(), DaemonError> {
        let db = self.store.db();
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        let mut started = BTreeSet::new();
        for stored in db.event_store().replay(&filter, 0, u32::MAX).await? {
            if let EventPayload::Session(SessionEvent::DeliveryTakeBackStarted { delivery_id }) =
                stored.payload
            {
                started.insert(delivery_id);
            }
        }
        let records = db.list_session_deliveries(&self.sid).await?;
        let lost: Vec<DeliveryRecord> = (records.into_iter())
            .filter(|r| r.taken_back.is_none() && started.contains(&r.delivery_id))
            .collect();
        let (session, delivery) = (self.session().await?, self.runs.delivery_driver());
        for record in lost {
            let req = take_back_request(&session, record, &self.sid);
            let preview = delivery.preview_take_back(&req).await?;
            if let Some(TakeBackBlocked::AlreadyTakenBack { revert_commit }) = preview.blocked {
                if let TakeBackOutcome::SessionBranchNotReverted { reason, .. } =
                    delivery.take_back(&req).await?
                {
                    let id = &req.record.delivery_id;
                    self.note(format!("Delivery {id} was taken back, but {reason}"))
                        .await;
                }
                let mut record = req.record;
                record.taken_back = Some(TakenBackMark {
                    revert_commit,
                    taken_back_at_utc_ms: now_utc_ms(),
                });
                db.save_delivery(&record).await?;
            }
        }
        Ok(())
    }

    /// Marks the Done cards of the taken-back `record` (they stay in Done), then logs its
    /// `DeliveryTakenBack`.
    async fn mark_taken_back(&self, record: &DeliveryRecord) -> Result<(), DaemonError> {
        let id = &record.delivery_id;
        let to_mark = cards_to_mark(record, &self.session().await?.cards);
        self.edit(|s| {
            let cards = s.cards.iter_mut().filter(|c| to_mark.contains(&c.id));
            cards.for_each(|c| c.taken_back_delivery_id = Some(id.clone()));
        })
        .await?;
        let session = self.session().await?;
        let marked =
            (session.cards.iter()).filter(|c| c.taken_back_delivery_id.as_ref() == Some(id));
        let event = SessionEvent::DeliveryTakenBack {
            delivery_id: id.clone(),
            revert_commit: record.taken_back.as_ref().map(|m| m.revert_commit.clone()),
            cards: Some(marked.map(|c| c.id.clone()).collect()),
        };
        self.event(event, None).await
    }

    /// Puts taken-back cards (`card_ids`, else every one) from Done back on the Backlog, each
    /// to start again on a fresh branch from the session's head: its own branch, whose work the
    /// take-back reverted, is deleted with its checkout in every Git folder of the session.
    /// Everything is checked first, and a refusal (its code naming the card) changes nothing:
    /// a session that ended any way but `Completed` or has no round left, a card not taken
    /// back, a session branch a
    /// tidy-up deleted, a card running, with commits not in the session, or with uncommitted
    /// changes in its checkout. Then each session branch gets the revert of the delivery it may
    /// have missed (refused `session_not_reverted` when it cannot), so no card branches from
    /// work that was taken back. A branch that moved or is open elsewhere when it is deleted
    /// stops there (the cards before it are put back). A live session takes them at its next
    /// round ([`Self::pick_up_requeued`]), never in the one going on; a `Completed` one is
    /// reopened for its next round.
    async fn requeue_taken_back(
        &mut self,
        card_ids: Option<Vec<CardId>>,
    ) -> Result<Result<(), DriverRefusal>, DaemonError> {
        let session = self.session().await?;
        if let Some(why) = requeue_refusal(session.status) {
            return Ok(Err(("session_ended", why.to_owned())));
        }
        // The cards run only in a round the session has left; its limit is never raised.
        if !round_left(&self.state) {
            let why = "This session has used all its rounds; start a new session to redo these \
                       cards";
            return Ok(Err(("no_round_left", why.to_owned())));
        }
        let taken =
            |c: &&SessionCard| c.column == BoardColumn::Done && c.taken_back_delivery_id.is_some();
        let cards: Vec<SessionCard> = match card_ids {
            Some(ids) => {
                let not: Vec<&str> = (ids.iter())
                    .filter(|id| !session.cards.iter().filter(taken).any(|c| &c.id == *id))
                    .map(|id| {
                        let card = session.cards.iter().find(|c| &c.id == id);
                        card.map_or(id.as_str(), |c| c.code.as_str())
                    })
                    .collect();
                if !not.is_empty() {
                    let why = format!("Not taken back, so not put back: {}", not.join(", "));
                    return Ok(Err(("not_taken_back", why)));
                }
                (session.cards.iter().filter(|c| ids.contains(&c.id)))
                    .cloned()
                    .collect()
            }
            None => session.cards.iter().filter(taken).cloned().collect(),
        };
        let delivery = self.runs.delivery_driver();
        // The take-backs of these cards, one per delivery and folder.
        let ids: BTreeSet<&DeliveryId> = (cards.iter())
            .filter_map(|c| c.taken_back_delivery_id.as_ref())
            .collect();
        let records = self.store.db().list_session_deliveries(&self.sid).await?;
        let reqs: Vec<TakeBackRequest> = (records.into_iter())
            .filter(|r| r.taken_back.is_some() && ids.contains(&r.delivery_id))
            .map(|r| take_back_request(&session, r, &self.sid))
            .collect();
        for req in &reqs {
            let (repo, branch) = (&req.record.repo, &req.session_branch);
            if delivery.branch_head(repo, branch).await?.is_none() {
                let why = format!(
                    "The session branch {branch} was tidied away; start a new session to redo \
                     these cards"
                );
                return Ok(Err(("session_branch_gone", why)));
            }
        }
        let repos = card_repos(&self.store, &session).await?;
        // Per card: (repo, its branch, the head counted, its checkout when there is one).
        let mut plans = Vec::with_capacity(cards.len());
        for card in &cards {
            let code = card.code.as_str();
            if self.card_busy(&card.id) {
                let why = format!("Card {code} is running; stop it before putting it back");
                return Ok(Err(("card_running", why)));
            }
            let mut plan = Vec::new();
            let branch = own_card_branch(&self.sid, card);
            let pairs: Vec<(&CardRepo, &String)> = (branch.iter())
                .flat_map(|b| repos.iter().map(move |r| (r, b)))
                .collect();
            for (r, branch) in pairs {
                let bases: Vec<&str> = r.bases.iter().map(String::as_str).collect();
                let Some((head, count)) = delivery.card_commits(&r.repo, branch, &bases).await?
                else {
                    continue;
                };
                if count > 0 {
                    let why = format!(
                        "Card {code}'s branch {branch} holds {count} commit(s) not in the \
                         session; delete or merge them before putting it back"
                    );
                    return Ok(Err(("card_has_commits", why)));
                }
                let dest = (self.store.paths()).card_worktree(&self.sid, &r.folder_id, &card.id);
                let wt = match &dest {
                    Some(dest) => tokio::fs::canonicalize(dest).await.ok(),
                    None => None,
                };
                if let Some(wt) = &wt {
                    let card_ref = format!("refs/heads/{branch}");
                    let clean = clean_card_checkout(&r.repo, wt, &card_ref).await;
                    if !clean.map_err(DaemonError::Unprocessable)? {
                        let why = format!("Card {code}'s checkout has uncommitted changes");
                        return Ok(Err(("uncommitted_changes", why)));
                    }
                }
                plan.push((r.repo.clone(), branch.clone(), head, wt));
            }
            plans.push(plan);
        }
        // A session branch the take-back did not revert (its swap failed, or the daemon stopped
        // between the two refs) gets that revert now, as a second take-back gives it.
        for req in &reqs {
            let left = match delivery.take_back(req).await? {
                TakeBackOutcome::TakenBack { .. } | TakeBackOutcome::AlreadyTakenBack { .. } => {
                    continue;
                }
                TakeBackOutcome::SessionBranchNotReverted { reason, .. }
                | TakeBackOutcome::Refused { reason, .. } => reason,
                TakeBackOutcome::Conflict { files } => {
                    format!("later commits change the same lines: {}", files.join(", "))
                }
            };
            let why = format!(
                "The session branch {} still holds the work of delivery {}: {left}",
                req.session_branch, req.record.delivery_id
            );
            return Ok(Err(("session_not_reverted", why)));
        }
        for (card, plan) in cards.iter().zip(plans) {
            let code = card.code.as_str();
            let mut previous_branch_head = None;
            for (repo, branch, head, wt) in plan {
                if let Some(wt) = wt {
                    let removed = remove_clean_card_worktree(&delivery, &repo, &wt, &branch);
                    removed.await.map_err(DaemonError::Unprocessable)?;
                }
                match delivery.delete_card_branch(&repo, &branch, &head).await {
                    Ok(CardBranchDeletion::Moved) => {
                        let why = format!("Card {code}'s branch {branch} moved; look again");
                        return Ok(Err(("card_branch_moved", why)));
                    }
                    Ok(CardBranchDeletion::Deleted | CardBranchDeletion::Gone) => {}
                    Err(ContractError::InvalidInput(why)) => {
                        let why = format!("Card {code}'s branch {branch}: {why}");
                        return Ok(Err(("card_branch_in_use", why)));
                    }
                    Err(err) => return Err(err.into()),
                }
                previous_branch_head = Some(head);
            }
            // The engine still has the card in Done: it joins at the next round's start.
            let requeued = CardMoveReason::Requeued;
            let moved = self.move_card(
                &card.id,
                requeued,
                Mover::Person,
                None,
                previous_branch_head,
                |s| {
                    for c in s.cards.iter_mut().filter(|c| c.id == card.id) {
                        (c.taken_back_delivery_id, c.branch_name) = (None, None);
                        (c.commits_count, c.branch_gone) = (0, None);
                        c.folder_commits = None;
                    }
                },
            );
            if let Err(refused) = moved.await? {
                return Ok(Err(("not_taken_back", format!("Card {code}: {refused}"))));
            }
        }
        if session.status == SessionStatus::Completed && !cards.is_empty() {
            self.reopen_requeued(&cards).await?;
        }
        Ok(Ok(()))
    }

    /// Reopens a `Completed` session for the `cards` just put back on the Backlog: its next
    /// round, one it has left, starts and they run in it ([`reopen_for_requeued`]).
    async fn reopen_requeued(&mut self, cards: &[SessionCard]) -> Result<(), DaemonError> {
        self.pick_up_requeued().await?;
        let reopened = reopen_for_requeued(self.state.clone());
        let reopened = reopened.map_err(|e| DaemonError::Internal(format!("{e:?}")))?;
        let Some((state, reopen)) = reopened else {
            return Ok(());
        };
        self.state = state;
        let codes: Vec<&str> = cards.iter().map(|c| c.code.as_str()).collect();
        let reason = format!(
            "Round {} started to redo {}, put back on the Backlog after a take-back",
            reopen.round,
            codes.join(", ")
        );
        let ids = cards.iter().map(|c| c.id.clone()).collect();
        self.reopen(SessionStatus::Completed, &reopen, reason, Some(ids))
            .await
    }

    /// Cards on the Backlog that the engine still has in Done (put back after a take-back)
    /// join it; `true` when any did. Called only where a round ends.
    async fn pick_up_requeued(&mut self) -> Result<bool, DaemonError> {
        let session = self.session().await?;
        let mut any = false;
        for card in (session.cards.iter()).filter(|c| c.column == BoardColumn::Backlog) {
            let engine = self.state.cards.iter().find(|c| c.id == card.id);
            if engine.is_some_and(|c| c.column == BoardColumn::Done) {
                let (card_id, to) = (card.id.clone(), BoardColumn::Backlog);
                self.apply(EngineEvent::CardMoved { card_id, to })?;
                any = true;
            }
        }
        Ok(any)
    }

    /// A delivery of the folder succeeded: the conflict-fix cards of that folder no longer
    /// block the session, and a `Completed` session blocked only by them is `Completed` again.
    async fn unblock_fixed(&mut self, folder_id: &str) -> Result<(), DaemonError> {
        let Some(blocked) = self.blocked.clone() else {
            return Ok(());
        };
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        let mut fixes = BTreeSet::new();
        for stored in self
            .store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?
        {
            if let EventPayload::Session(SessionEvent::ConflictFixCardAdded {
                card_id,
                folder_id: of,
                ..
            }) = stored.payload
                && of == folder_id
            {
                fixes.insert(card_id);
            }
        }
        let left: Vec<CardId> = (blocked.iter())
            .filter(|c| !fixes.contains(*c))
            .cloned()
            .collect();
        if left.len() == blocked.len() {
            return Ok(());
        }
        self.blocked = (!left.is_empty()).then_some(left);
        let completed = self.finished && self.ended.is_none();
        let ended = (completed && self.blocked.is_none()).then_some(SessionStatus::Completed);
        let block = self.blocked.clone();
        edit_session_as(
            self.store.db(),
            &self.sid,
            ended,
            Some(&block),
            false,
            |_| Ok(true),
        )
        .await
    }

    /// Merges the folder's target branch into the session branch after a delivery conflicted
    /// (`TargetBroughtIn`), then does what the pure rules say follows: deliver again when the
    /// timing calls for it, or, on a conflict, add a Backlog card that fixes it, selected. A
    /// `Completed` session with a selection gate is reopened with one more round, in which the
    /// card runs once that gate is decided again; without one it is blocked on that card. When
    /// no step of the session takes cards, no card is added and the session stays as it was: the
    /// turn says to settle the files in Git on the session branch. A session that ended any
    /// other way is refused before any Git work.
    async fn bring_target_in(&mut self, folder_id: &str) -> Result<MergeOutcome, DaemonError> {
        let session = self.session().await?;
        if let Some(why) = bring_target_refusal(session.status) {
            return Err(DaemonError::Unprocessable(why.to_owned()));
        }
        let folder = delivery_folder(&self.store, &session, folder_id).await?;
        let folder = folder.map_err(DaemonError::Unprocessable)?;
        let head = format!("refs/heads/{}^{{commit}}", folder.session_branch);
        let head_commit = git_text(&folder.repo, &["rev-parse", "--verify", &head]).await;
        let branch = SessionBranch {
            name: folder.session_branch.clone(),
            head_commit: head_commit.map_err(DaemonError::Internal)?,
            base_branch: folder.target.clone(),
        };
        let message = format!("Bring {} into {}", folder.target, folder.session_branch);
        let delivery = self.runs.delivery_driver();
        let outcome = delivery
            .bring_target_in(&folder.repo, &branch, &message)
            .await?;
        let brought = SessionEvent::TargetBroughtIn {
            folder_id: folder.id.clone(),
            outcome: outcome.clone(),
        };
        self.event(brought, None).await?;
        let takes_cards = self.state.turns.iter().any(PlannedTurn::per_card);
        let (card_id, code) = match &outcome {
            MergeOutcome::Conflict { files } if takes_cards => {
                let added = add_fix_card(self.store.db(), &session, &folder, files).await?;
                // The fix card is new work: the estimate takes it in.
                Box::pin(self.refresh_estimate()).await;
                added
            }
            MergeOutcome::Conflict { .. }
            | MergeOutcome::Merged { .. }
            | MergeOutcome::NothingToMerge => (CardId::generate(), String::new()),
        };
        let status = session.status;
        let stepped = engine_bring_target_in(
            self.state.clone(),
            &outcome,
            status,
            card_id.clone(),
            code,
            takes_cards,
        );
        let (state, step) = stepped.map_err(|e| DaemonError::Internal(format!("{e:?}")))?;
        self.state = state;
        match step {
            BringTargetStep::DeliverAgain => {
                let merged = [DeliveryTrigger::CardMerged { regression: false }];
                if self.due(&session, &folder.id, &merged).await? {
                    let delivery_id = DeliveryId::new(generate_prefixed_ulid("dlv"));
                    self.deliver_folder(delivery_id, &folder.id).await?;
                }
            }
            BringTargetStep::FixConflicts {
                reopen: Some(reopen),
                ..
            } => {
                let (max_rounds, target) = (reopen.max_rounds, &folder.target);
                let reason = format!(
                    "Round {max_rounds} added to fix the conflict brought in from {target}"
                );
                self.reopen(status, &reopen, reason, None).await?;
            }
            BringTargetStep::FixConflicts { reopen: None, .. }
                if status == SessionStatus::Completed =>
            {
                self.blocked = Some(vec![card_id]);
                let block = self.blocked.clone();
                let db = self.store.db();
                edit_session_as(db, &self.sid, None, Some(&block), false, |s| {
                    s.status = SessionStatus::BlockedNeedsYou;
                    Ok(true)
                })
                .await?;
            }
            BringTargetStep::SettleByHand { files } => {
                let (target, branch) = (&folder.target, &folder.session_branch);
                let files = files.join(", ");
                self.note(format!(
                    "{target} conflicts with {branch} in {files}. No step of this flow takes \
                     cards, so no card was added. Settle it in Git on {branch}, then deliver again."
                ))
                .await;
            }
            BringTargetStep::FixConflicts { reopen: None, .. } => {}
        }
        Ok(outcome)
    }

    /// Reopens a `Completed` session for its fix card, or for the cards put back on the Backlog
    /// (`requeued_cards`), for `reason`: `SessionReopened` is logged first, then the session
    /// gets its added round (in the stored snapshot too) and goes on; for a fix card the
    /// selection gate opens again in that round.
    async fn reopen(
        &mut self,
        status: SessionStatus,
        reopen: &Reopen,
        reason: String,
        requeued_cards: Option<Vec<CardId>>,
    ) -> Result<(), DaemonError> {
        let now = Lifecycle {
            status,
            pause_reason: None,
            finishing_runs: 0,
        };
        let next = transition(&now, &LifecycleRequest::Reopen, &self.state);
        let next = next.map_err(|e| DaemonError::Unprocessable(format!("{e:?}")))?;
        let (max_rounds, round) = (reopen.max_rounds, reopen.round);
        let reopened = SessionEvent::SessionReopened {
            session_id: self.sid.clone(),
            max_rounds,
            reason: reason.clone(),
            requeued_cards,
        };
        self.event(reopened, None).await?;
        (self.finished, self.ended, self.ends_tree) = (false, None, false);
        self.reopened_at = Some(now_utc_ms());
        let db = self.store.db();
        db.raise_snapshot_max_rounds(&self.sid, max_rounds).await?;
        self.edit(|s| {
            s.status = next.status;
            s.finished_by_user_at_utc_ms = None;
            s.current_round = round;
            if let Some(snapshot) = s.launch_snapshot.as_mut() {
                snapshot.max_rounds = Some(max_rounds);
            }
            let now = now_utc_ms();
            let turn = s.turns.iter_mut().find(|t| t.id == reopen.turn_id);
            if let Some(t) = turn {
                t.activity
                    .push(make_turn_activity_item(reason.clone(), now));
            }
        })
        .await?;
        self.event(SessionEvent::RoundStarted { round }, None)
            .await?;
        for command in decide(&self.state) {
            // Boxed: a reopen runs inside a route's command (`serve` -> `carry_out`), not inside
            // another `exec`; there is one `exec` on this path, but a debug build keeps a copy of
            // a callee's future in each caller above it, so it is kept on the heap.
            Box::pin(self.exec(command)).await?;
        }
        Ok(())
    }

    /// [`Self::start_run`], built and boxed in its own frame: the start of a run is on the
    /// driver's deepest call chain (a route's take back, requeue, reopen, `exec`, start of a run)
    /// and its caller keeps only a pointer (a debug build keeps every future it builds in its
    /// frame).
    fn start_run_boxed(
        &mut self,
        key: UnitKey,
        repair: Option<String>,
    ) -> BoxFuture<'_, Result<(), DaemonError>> {
        Box::pin(self.start_run(key, repair))
    }

    /// [`Self::swaps_first`], built and boxed in its own frame, as [`Self::start_run_boxed`].
    fn swaps_first_boxed<'a>(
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
    async fn swaps_first(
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
    async fn start_run(&mut self, key: UnitKey, repair: Option<String>) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        self.documents_in(&key.turn_id).await;
        let mut session = self.store.db().get_session(&self.sid, None).await?;
        let (asked, cards) = (session.as_ref())
            .map(|s| (s.brief.clone(), s.cards.clone()))
            .unwrap_or_default();
        // The step takes of what the session was asked only what it asks for.
        let (brief, asked_missing) = (step_brief(&step, &asked), asked_missing(&step, asked));
        let unit_card_id = self.unit_card_id(&key);
        let mut card = cards
            .into_iter()
            .find(|c| Some(&c.id) == unit_card_id.as_ref());
        let first = self.swaps_first_boxed(&key, &step, repair.as_deref(), &mut session, &mut card);
        let pre_branch = match first.await? {
            SwapsFirst::Ended => return Ok(()),
            SwapsFirst::Run(made) => made,
        };
        let feedback = match (self.feedback(&key), session.as_ref(), card.as_ref()) {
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
                let step = crate::sessions_db::CommentSubject::Step { turn_id, round };
                let comments = self.store.db().list_review_comments(&self.sid, step);
                let brief = flow_engine::review_comments::open_comments_brief(&comments.await?);
                Some(with_comments(note, brief))
            }
            (feedback, _, _) => feedback,
        };
        // A review node that no step (or no open card's builder) of the session feeds cannot
        // send back.
        let no_send_back = (self.graph.nodes.iter())
            .filter(|n| {
                let meta = n.ui_meta.as_ref();
                meta.and_then(|m| m.turn_id.as_ref()) == Some(&step.id)
                    && meta.and_then(|m| m.gate_role) == Some(FlowGateRole::HumanReview)
            })
            .filter(|n| !self.review_node_reaches_builder(&key, &n.id))
            .map(|n| n.id.clone())
            .collect();
        // A spec or planning step hears the appetite; a planning step of a session held to no
        // size yet takes Medium first (SIZE-02).
        let root = &self.store.paths().workspace_root;
        let plans = crate::appetite_planning::sizes_or_plans;
        let agents = if session.as_ref().is_some_and(|s| plans(s, &step)) {
            Box::pin(self.runs.agent_clis_and_bindings(root)).await.ok()
        } else {
            None
        };
        let (appetite, first_size) = (session.as_ref()).map_or((None, None), |s| {
            let agents = agents.as_ref().map(|(clis, b)| (clis, b.as_slice()));
            let registry = self.runs.harnesses();
            crate::appetite_planning::step_appetite(s, &step, &self.graph, agents, registry)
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
        // and delivered ([`Driver::round_report`]); boxed, as its reads are deep.
        let round_report = match (step.effective_after_cadence(), session.as_ref()) {
            (Some(cadence), Some(s)) => Some(Box::pin(self.round_report(cadence, s)).await?),
            (Some(_), None) | (None, _) => None,
        };
        let slot = (key.turn_id.clone(), key.card_id.clone());
        // Every try of the unit's work shares its run key; work delivered and asked again does not.
        let checkpoints = self.store.db().list_checkpoints(&self.sid).await?;
        let attempt = self.attempt_record(&key, Cp::Running, None, None);
        let mut context = SessionRunContext {
            session_id: self.sid.clone(),
            turn_id: key.turn_id.clone(),
            brief,
            card,
            repair,
            feedback,
            no_send_back,
            resume: self.resume.remove(&slot),
            breakpoints: None,
            node_overrides: self
                .overrides
                .iter()
                .map(|ov| (ov.node_id.clone(), ov.changes.clone()))
                .collect(),
            owner_routes: match session.as_ref() {
                Some(s) => self.routes_by_folder(s).await?.unwrap_or_default(),
                None => Vec::new(),
            },
            appetite,
            no_appetite: BTreeSet::new(),
            given: session.as_ref().and_then(|s| {
                let steps = self.graph.ui_meta.as_ref().map_or(&[][..], |m| &m.turns);
                let given = s
                    .launch_snapshot
                    .as_ref()
                    .and_then(|l| l.given_values.as_ref());
                crate::agent_executor::given_values_part(steps, &step, given)
            }),
            node_kinds: BTreeMap::new(),
            key_scope: Some(RunKeyScope::of_attempt(&attempt, &checkpoints)),
            handed_in: handed_in_pictures(self.store.db(), &self.sid, &key, unit_card_id.as_ref())
                .await?,
            round_report,
            session_flow: None,
            folder_bases: BTreeMap::new(),
            art_direction: self.art_direction.clone(),
        };
        // Its node worktrees start from the card's (or session's) branch, never the checkout.
        let ensured = match pre_branch {
            Some(ensured) => ensured,
            None => match session.as_ref() {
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
        context.folder_bases = (others.iter())
            .map(|b| (b.folder_id.clone(), b.base.clone()))
            .collect();
        // A card step whose owners are checked ([`checks_owners`]) runs on its card only that
        // card's owners, chosen by its own owner tag, and the agents that check them; the
        // others hand nothing on ([`card_run_graph`]); any other card step runs whole. The
        // round team kept, worked out over the cards still open, merges into the round's
        // earlier dispatches, so a card that finished keeps its owner and checkers on it
        // ([`merge_round_team`]). A card no longer in the session is not started.
        let mut writers = self.graph.clone();
        let mut gone = None;
        let per_card = step.step_mode == Some(flow_contracts::StepMode::PerCardLoop);
        if let Some(session) = session.as_ref().filter(|_| per_card) {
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
                        writers = card_run_graph(&self.graph, &step.id, card);
                    }
                }
                None => {
                    gone = Some(
                        "The card was removed from the session before its work started".to_owned(),
                    );
                }
            }
        }
        // A card's loop whose checker is off for the session runs once.
        if per_card {
            writers = once_without_checker(writers, &step.id);
        }
        // A step's own checker is not one of its writers: it runs once they finished.
        let checker = (writers.nodes.iter_mut()).find(|n| step.check_by.as_ref() == Some(&n.id));
        if let Some(meta) = checker.and_then(|n| n.ui_meta.as_mut())
            && meta.turn_id.as_ref() == Some(&step.id)
        {
            meta.turn_id = None;
        }
        // A node that returns code hands the parts of its change by name (CHANGES-06B).
        let parts = match session.as_ref() {
            Some(s) => Box::pin(self.code_parts(&step, s)).await,
            None => None,
        };
        let entry = parts.as_ref().unwrap_or(&self.entry);
        let compiled = branch
            .and_then(|branch| gone.map_or(Ok(branch), Err))
            .and_then(|branch| {
                compile_turn_slice(
                    &writers,
                    &step,
                    &self.overrides,
                    entry,
                    self.state.default_max_parallel_cards,
                )
                .map(|slice| (slice, branch))
                .map_err(|err| format!("The step could not be prepared: {err:?}"))
            });
        let started = match compiled {
            Ok((mut slice, branch)) => {
                promote_feedback_handoffs(&mut slice.graph);
                context.session_flow = Some(Arc::new(self.graph.clone()));
                let lines = missing_lines(&self.graph, asked_missing, &slice.missing_fields);
                self.say_missing(&key.turn_id, lines).await?;
                // The slice is checked as a flow of its own: only its step, earlier ones done,
                // and no repeat (the session checks its rules, over every step's values). Alone,
                // its step stands before or after no card step: it keeps no such mark.
                if let Some(meta) = slice.graph.ui_meta.as_mut() {
                    meta.turns.retain(|t| t.id == step.id);
                    meta.turns.iter_mut().for_each(|t| {
                        (t.requires, t.segment, t.after_cadence) = (None, None, None);
                    });
                    meta.repeat = None;
                }
                // Its work must follow its branch: a workspace an earlier run handed on starts
                // at the branch's head, which holds that work and what this unit committed
                // since (the first answer of a repair). So does each other folder, at its own
                // branch's head, never at the head the earlier run left there.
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
                let cut = self.picks_up.remove(&slot);
                let plain =
                    cut.is_none() && self.after_plain_failure(&attempt, &checkpoints).await?;
                let (mut pick_up, fresh) = match cut {
                    Some(from) => {
                        let db = self.store.db();
                        let (checkpoint, fresh) =
                            recovery::run_checkpoint(db, &self.sid, &from).await?;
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
                    self.edit_turn(&key.turn_id, |t, now| {
                        t.activity.push(make_turn_activity_item(text.clone(), now))
                    })
                    .await?;
                }
                if let PickUp::Cut(checkpoint) = &pick_up {
                    // A step cut inside a loop the earlier run had not finished starts that
                    // loop again from round 1: say so, since it spends the rounds again.
                    for node in continuations_restarting_with_loop(&slice.graph, checkpoint) {
                        let text = format!(
                            "Step {node} was stopped inside a loop, so the loop starts again \
                             from round 1 and its stopped work is not carried over"
                        );
                        self.edit_turn(&key.turn_id, |t, now| {
                            t.activity.push(make_turn_activity_item(text.clone(), now))
                        })
                        .await?;
                    }
                }
                context.breakpoints = match session.as_ref() {
                    Some(s) => {
                        // An attempt that goes on from one a pause, stop now or restart cut
                        // holds as that one: a card decided there is not held again.
                        let slot = (&key.turn_id, key.card_id.as_ref());
                        let unit = HoldUnit {
                            turn_id: &key.turn_id,
                            card_id: key.card_id.as_ref(),
                            round: self.state.round,
                            attempt: hold_attempt(&checkpoints, slot, key.attempt),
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
                if let Some(s) = session.as_ref() {
                    let skipped = crate::appetite_planning::appetite_skipped;
                    context.no_appetite = skipped(s, &step, &slice.graph);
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
                    flow: slice.graph,
                    workspace_root: root,
                    session: Some(context),
                };
                let base = branch.as_ref().map(|b| b.base.clone());
                let start =
                    (self.runs).start_run_picking_up_boxed(launch, pick_up, base, external_talk);
                let started = (start.await).map_err(|e| DaemonError::from(e).to_string());
                if started.is_ok() {
                    self.branches.insert(key.clone(), branch);
                    self.folder_branches.insert(key.clone(), others);
                }
                started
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
            let label = |id: &NodeId| {
                let node = self.graph.nodes.iter().find(|n| &n.id == id);
                node.map_or_else(|| id.to_string(), |n| n.label.clone())
            };
            let names: Vec<String> = kept.iter().map(label).collect();
            let text = format!(
                "Kept the finished work of {}. Only what was left runs again.",
                names.join(", ")
            );
            self.edit_turn(&key.turn_id, |t, now| {
                t.activity.push(make_turn_activity_item(text.clone(), now))
            })
            .await?;
        }
        self.scoped((Some(run_id), None, unit_card_id.as_ref()), event)
            .await
    }

    /// The person's note when the latest gate this round that covers the unit sent it back: a
    /// gate of its own turn, a review gate its turn feeds, or its card's own review gate at
    /// any step (it runs every unit of the card again, each told why).
    fn feedback(&self, key: &UnitKey) -> Option<String> {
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
    fn review_node_reaches_builder(&self, key: &UnitKey, node_id: &NodeId) -> bool {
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
    async fn apply_pending_send_backs(&mut self) -> Result<(), DaemonError> {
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
    async fn card_starts(&mut self) -> Result<(), DaemonError> {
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
    async fn round_event(&mut self, event: StoredEvent) -> Result<(), DaemonError> {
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
    async fn replay_rounds(&mut self, only: Option<&RunId>) -> Result<(), DaemonError> {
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

    /// A per-card unit's attempt failed for good: its card goes to Blocked (`failed`) with one
    /// plain sentence on what happened, from how its run `ended` (`None`: it ended as no run).
    /// The engine's own words stay in the attempt's error.
    async fn card_failed(
        &mut self,
        key: &UnitKey,
        ran: Option<RunStatus>,
        saved: bool,
    ) -> Result<(), DaemonError> {
        let Some(card_id) = key.card_id.as_ref() else {
            return Ok(());
        };
        let step = self.step(&key.turn_id)?;
        let session = self.session().await?;
        let card = session.cards.iter().find(|c| &c.id == card_id);
        let unrouted = card.is_some_and(|c| {
            let (tag, folder) = (c.owner_tag.as_deref(), c.folder_id.as_deref());
            checks_owners(&self.graph, &step.id)
                && route_of(&self.graph, &step.id, tag, folder).is_empty()
        });
        let why = failed_sentence(unrouted, ran, saved);
        let (failed, why) = (CardMoveReason::Failed, Some(why.to_owned()));
        let moved = self.move_card(card_id, failed, Mover::Run, why, None, |_| {});
        // A card already Blocked or Done stays (the refusal is logged by `move_card`), and one
        // removed from the store meanwhile has nothing to move.
        moved_or_gone(moved.await).map(drop)
    }

    /// A per-card unit succeeded: when its step ends the card's per-card line, the card's move
    /// ([`left_line_move`], asked once the unit's check and verdict are folded) with what its
    /// step's loop `ended` as written on the card in the same store write ([`loop_fields`]);
    /// with no move (or a refused one) those fields alone. A step with no loop changes no field,
    /// so the rounds an earlier step counted stay. A card no longer in the store moves nothing.
    async fn end_card_loop(
        &mut self,
        key: &UnitKey,
        ended: Option<(u32, LoopOutcome)>,
    ) -> Result<(), DaemonError> {
        let Some(card_id) = key.card_id.as_ref() else {
            return Ok(());
        };
        let last = self.state.card_line().last().map(|t| t.turn_id.clone());
        let reason = (last.as_ref() == Some(&key.turn_id))
            .then(|| left_line_move(&self.state, card_id))
            .flatten();
        let comment = match &ended {
            Some((limit, LoopOutcome::NotPassed { reason, .. })) => {
                Some(not_passed_note(*limit, reason.as_ref()))
            }
            Some((_, LoopOutcome::Approved { .. } | LoopOutcome::NoChecker)) | None => None,
        };
        let fields = |s: &mut Session| {
            if let Some((_, outcome)) = &ended {
                let card = s.cards.iter_mut().find(|c| &c.id == card_id);
                card.into_iter().for_each(|c| loop_fields(c, outcome));
            }
        };
        let refused = match reason {
            Some(reason) => {
                let moved = self.move_card(card_id, reason, Mover::Run, comment, None, fields);
                moved_or_gone(Box::pin(moved).await)? == Some(false)
            }
            None => true,
        };
        if refused && ended.is_some() {
            self.edit(fields).await?;
        }
        Ok(())
    }

    /// Puts the unit on its app branches in every writable Git folder of the session: the
    /// session branch, made from the folder's target branch, and for a card its own branch,
    /// checked out at `WorkspacePaths::card_worktree` (an existing checkout is reused). Returns
    /// the branch the run starts from when the workspace itself is one of those folders, and
    /// those of the other folders; says once in the session that a writable folder without Git
    /// runs in the folder itself.
    async fn branch_base(
        &self,
        turn_id: &TurnId,
        session: &Session,
        card: Option<&SessionCard>,
    ) -> UnitBranches {
        let store = self.store.as_ref();
        let folders = load_probed_project_folders(store, session.project_id.as_ref(), 0)
            .await
            .map_err(|e| e.0.detail)?;
        let bindings = session.folder_bindings.clone().unwrap_or_default();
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
                    self.edit_turn(turn_id, |t, now| {
                        t.activity.push(make_turn_activity_item(text.clone(), now))
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                }
                continue;
            }
            let fail = |e: flow_contracts::ContractError| format!("{}: {e}", folder.label);
            // A child session starts at the commit its flow step was handed, not at a branch of
            // the person's: it has no target (NESTED-04).
            let start = (session.child_of.as_ref()).map(|l| l.start_commits.get(&folder.id));
            let target = (binding.and_then(|b| b.target_branch.clone()))
                .or_else(|| folder.default_target_branch.clone())
                .or_else(|| folder.git_branch.clone().filter(|b| b != "HEAD"))
                .filter(|_| start.is_none())
                .or_else(|| start.map(|_| String::new()))
                .ok_or_else(|| {
                    format!("{} has no branch to start the session from", folder.label)
                })?;
            // The binding names the branch only once it was made (or found to be the one it
            // names): an existing branch of that name the binding does not name is never adopted.
            let known = binding.and_then(|b| b.session_branch.clone());
            let repo = folder.path.as_path();
            let session_branch = if let Some(start) = start {
                let at = start.ok_or_else(|| format!("{} has no start commit", folder.label))?;
                let made = delivery.ensure_session_branch_at(repo, &self.sid, at, known.as_deref());
                made.await
            } else {
                let made =
                    delivery.ensure_session_branch(repo, &self.sid, &target, known.as_deref());
                made.await
            }
            .map_err(fail)?;
            if known.is_none() {
                let (db, name) = (store.db(), &session_branch.name);
                let held = (db
                    .bind_session_branch(&self.sid, &folder.id, &target, name)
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

    /// The branch a run still going when the driver was rebuilt started from: found again as
    /// [`Self::branch_base`] finds it, standing at the commit its checkpoint kept (`base`).
    /// `None` leaves it unknown, so the run's success is refused: Git could not be read, or a
    /// checkpoint written before the commit was kept has none. The other folders' branches stand
    /// at the commits it kept for them (`kept`), else at their heads now.
    async fn restored_branch(
        &self,
        session: &Session,
        key: &UnitKey,
        (base, kept): (Option<String>, Option<BTreeMap<String, String>>),
    ) -> (Option<Option<UnitBranch>>, Vec<UnitBranch>) {
        let card_id = self.unit_card_id(key);
        let card = (session.cards.iter()).find(|c| Some(&c.id) == card_id.as_ref());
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

    /// Records what the run put on the unit's branch as a change set (CHANGES-04) when the unit
    /// works no card, else keeps the card's diff (CHANGES-06). A failure is noted on the turn
    /// (a card's is logged) and never fails the step.
    async fn record_changes(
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
            let noted = self.edit_turn(&key.turn_id, |t, now| {
                t.activity.push(make_turn_activity_item(text.clone(), now));
            });
            let _ = noted.await;
        }
    }

    /// What an after step is told: what its round (`EachRound`) or the session (`SessionEnd`)
    /// finished and delivered, as one prompt part. Each Done card's files are read from its
    /// merged commits, summary only.
    async fn round_report(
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
    async fn code_parts(&self, step: &FlowTurnDef, session: &Session) -> Option<EntryInputs> {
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
    async fn finish_run(&mut self, key: UnitKey, result: RunResult) -> Result<(), DaemonError> {
        self.repairing.remove(&key);
        let branch = self.branches.remove(&key);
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
        let mut attempt = NonZeroU32::MIN.saturating_add(unit.map_or(0, |u| u.checks));
        let in_step = |id: &NodeId| {
            let node = self.graph.nodes.iter().find(|n| &n.id == id);
            node.and_then(|n| n.ui_meta.as_ref())
                .and_then(|m| m.turn_id.as_ref())
                == Some(&step.id)
        };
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
            let (run_id, status) = (details.summary.run_id.clone(), details.summary.status);
            let turn_id = key.turn_id.clone();
            let event = SessionEvent::StepRunFinished {
                turn_id,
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
                Box::pin(self.record_card_run(card_id, &run_id)).await;
            }
            self.scoped((Some(run_id), None, unit_card_id.as_ref()), event)
                .await?;
        }
        // A succeeded run's work goes on its branch; a branch that moved meanwhile fails it.
        let succeeded = |d: &RunDetailsResponse| d.summary.status == RunStatus::Succeeded;
        let mut git = None;
        let unit_branch = branch.as_ref().and_then(Option::as_ref);
        let step_branch = unit_branch.map(|b| (b.repo.clone(), b.name.clone(), b.base.clone()));
        let card_worktree = unit_branch.and_then(|b| b.worktree.clone());
        // Only a run that committed something put work of its own on the branch.
        let committed = (result.as_ref().ok()).is_some_and(|d| {
            let snaps = d
                .result_branches
                .iter()
                .flatten()
                .filter(|s| s.folder_id.is_none());
            unit_branch.is_some_and(|b| snaps.clone().any(|s| s.commit != b.base))
        });
        let ran = result.as_ref().ok().map(|d| d.summary.status);
        let result = match (result, branch) {
            (Ok(details), Some(Some(branch))) if succeeded(&details) => {
                let last = pick_step_output_snapshot(&self.graph, &step, &contracts, &details)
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
                            self.edit_turn(&key.turn_id, |t, now| {
                                t.activity.push(make_turn_activity_item(text.clone(), now))
                            })
                            .await?;
                        }
                        let card = unit_card_id.as_ref();
                        let changed =
                            self.record_changes(&key, card, &branch, &details, moved, last);
                        Box::pin(changed).await;
                        unread.map_or(Ok(details), Err)
                    }
                    Err(reason) => Err(reason),
                }
            }
            (Ok(details), None)
                if succeeded(&details)
                    && (details.result_branches.iter().flatten())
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
        let others = self.folder_branches.remove(&key).unwrap_or_default();
        let mut failed = None;
        if let Some(details) = result.as_ref().ok().filter(|d| succeeded(d)) {
            let last = pick_step_output_snapshot(&self.graph, &step, &contracts, details)
                .map(|n| n.node_id.clone());
            let delivery = self.runs.delivery_driver();
            for unit in &others {
                let moved = move_unit_branch(&delivery, unit, details, last.as_ref(), &self.graph);
                let moved = moved.await;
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
                                    commits_after_start: (g.commits_after_start)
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
                    self.edit_turn(&key.turn_id, |t, now| {
                        t.activity.push(make_turn_activity_item(text.clone(), now))
                    })
                    .await?;
                }
                let card = unit_card_id.as_ref();
                let changed = self.record_changes(&key, card, unit, details, moved, last.clone());
                Box::pin(changed).await;
            }
        }
        let result = failed.map_or(result, Err);
        let ok = result
            .as_ref()
            .ok()
            .filter(|d| d.summary.status == RunStatus::Succeeded);
        let out = ok.and_then(|d| pick_step_output_snapshot(&self.graph, &step, &contracts, d));
        // An asset worker's files are the collector's to keep, not its node's `asset` port
        // (that holds only what output globs captured): an Asset step counts both, each once.
        let kept = match ok.filter(|_| kind == OutputKind::Asset) {
            Some(d) => {
                let first = out.map(|n| &n.node_id);
                let run = &d.summary.run_id;
                kept_step_files(self.store.db(), &self.graph, &step, run, first).await
            }
            None => Vec::new(),
        };
        let value = (out.and_then(|n| step_value(kind, &n.outputs)))
            .or_else(|| kept.first().cloned().map(FlowValue::Asset));
        let kept_assets = files_not_in(value.as_ref(), kept);
        let node_id = out.map_or_else(|| NodeId::from(step.id.as_str()), |n| n.node_id.clone());
        let contract = contract_for(kind);
        // A Cards step's cards are read from its output and checked as evidence.
        let drafts = out
            .filter(|_| kind == OutputKind::Cards)
            .map(|n| extract_value_and_cards(kind, &n.outputs).1)
            .unwrap_or_default();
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
            let repo = step_branch.as_ref().map(|(r, _, _)| r.as_path());
            let fut = crate::test_results_db::run_unit_folder_checks(
                &self.store,
                &self.sid,
                &d.summary.run_id,
                unit_card_id.as_ref(),
                &key.turn_id,
                &node_id,
                card_worktree.as_deref(),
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
        if let Some(branch) = step_branch.as_ref().filter(|_| ok.is_some() && committed) {
            let on = (branch, card_worktree.as_deref());
            let locked = self.locked_on_branch(&key, &step.id, on);
            found.findings.extend(Box::pin(locked).await);
        }
        // How the card's loop ended, read from a run that succeeded; a loop that did not pass
        // is a rejection, folded before the card could be merged.
        let looped = key
            .card_id
            .as_ref()
            .and_then(|_| card_loop(&self.graph, &step.id));
        let ended = (ok.zip(looped)).map(|(d, l)| (l.max_iterations, loop_outcome(&l, &d.nodes)));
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
        // agent must fix (forbidden files, conflicts) fails the check, so it never reaches Done
        // (a verdict waits for give_verdict). One only the user can unblock passes and waits
        // in Blocked when it would go Done (see `merge_before_done`).
        if ok.is_some() && found.passed() && verdict.is_none() && !is_integration {
            let record = OutputValidationRecord {
                expected_kind: kind,
                delivered_kind: value.as_ref().map(|_| kind),
                passed: true,
                errors: Vec::new(),
                attempt,
            };
            let unit = key.clone();
            let mut checked = vec![EngineEvent::OutputChecked { key: unit, record }];
            checked.extend(not_passed(&key, ended.as_ref()));
            let refused = self.merge_done_cards(&key.turn_id, &checked).await?;
            found.findings.extend(refused);
        }
        if ok.is_none() {
            // A failed run still ends `Ok`: its first failed node says why, in its own words.
            let failed_node = |d: &RunDetailsResponse| {
                let failed = d.nodes.iter().find(|n| n.status == NodeRunStatus::Failed);
                failed.and_then(|n| n.error.clone())
            };
            let reason = result
                .as_ref()
                .map_or_else(|e| Some(e.clone()), failed_node);
            // Git's own words can run long: the turn keeps the start, the run keeps it all.
            let reason = reason.map(clip_reason);
            if let Some(text) = &reason {
                self.edit_turn(&key.turn_id, |t, now| {
                    t.activity.push(make_turn_activity_item(text.clone(), now))
                })
                .await?;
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
            Box::pin(self.give_verdict(&key, approved, finding)).await?;
        }
        // The stored attempt keeps the rejection, so a restart rebuilds it.
        let rejection = not_passed(&key, ended.as_ref()).filter(|_| verdict.is_none());
        if let Some(event) = rejection
            && self.state.succeeded(&key.turn_id, key.card_id.as_ref())
        {
            self.apply(event)?;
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
        if state == Cp::Failed && self.sent_back_node_gate(&key).await?.is_none() {
            Box::pin(self.card_failed(&key, ran, result.is_ok())).await?;
        }
        if state == Cp::Succeeded {
            if let Some(details) = ok {
                let unit_round = self
                    .state
                    .current_unit(&turn_id, key.card_id.as_ref())
                    .map_or(self.state.round, |u| u.round);
                if let Err(note) = Box::pin(crate::round_outputs::record_checked_step_outputs(
                    crate::round_outputs::StepRoundWrite {
                        store: &self.store,
                        runs: &self.runs,
                        session_id: &self.sid,
                        turn_id: &turn_id,
                        round: unit_round,
                        graph: &self.graph,
                        step: &step,
                        known_agents: &contracts,
                        details,
                    },
                ))
                .await
                {
                    let _ = self
                        .edit_turn(&turn_id, |t, now| {
                            t.activity.push(make_turn_activity_item(note.clone(), now))
                        })
                        .await;
                }
            }
            if is_integration {
                Box::pin(self.end_integration_unit(&key, ok)).await?;
            } else {
                Box::pin(self.end_card_loop(&key, ended)).await?;
            }
        }
        let unit_run = self.run_ids.get(&key).cloned();
        let (Some(value), Cp::Succeeded) = (value, state) else {
            return self
                .scoped((unit_run, None, unit_card_id.as_ref()), checked)
                .await;
        };
        let card = unit_card_id
            .as_ref()
            .and_then(|id| self.state.cards.iter().find(|c| &c.id == id));
        let card_code = card.map(|c| c.code.clone());
        let label = step.output_name.clone().unwrap_or(step.title.clone());
        let card_code = &card_code;
        self.edit_turn(&turn_id, |t, now| {
            let text = match &value {
                FlowValue::Text(text) => text.clone(),
                FlowValue::Asset(file) => file.filename.clone(),
                // A Data or Verdict answer reads as its JSON, not as Rust's debug text.
                FlowValue::Json(json) => json.to_string(),
                FlowValue::Skip | FlowValue::Workspace(_) => format!("{value:?}"),
            };
            let summary = if is_integration && ensure_no_secret(&text).is_err() {
                SECRET_FINDING_REPLACEMENT.to_owned()
            } else {
                text.chars().take(280).collect()
            };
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
        self.documents_out(&key, &label, step_branch.as_ref()).await;
        if key.card_id.is_none() {
            // The Size line is read from the answer first, also when the value is a file.
            let port = flow_contracts::PortId::from(flow_contracts::ports::HARNESS_OUT_TEXT);
            let text = out.and_then(|n| n.outputs.get(&port));
            let spec = text.unwrap_or(&value);
            // Else the first answer of a writer that was asked for the line, in run order.
            let writers: BTreeSet<&NodeId> = (self.graph.nodes.iter())
                .filter(|n| n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(&step.id))
                .filter(|n| step.check_by.as_ref() != Some(&n.id))
                .map(|n| &n.id)
                .collect();
            let answers = (self.graph.nodes.iter())
                .filter(|n| writers.contains(&n.id))
                .filter_map(|n| {
                    let snap = ok?.nodes.iter().find(|s| s.node_id == n.id)?;
                    Some((&snap.node_id, snap.outputs.get(&port)?))
                });
            let skipped = flow_engine::prompt_composer::writers_fed_in_step(&self.graph, &step.id);
            let spec = crate::appetite_planning::size_answer(spec, answers, &skipped);
            let read = self.resolve_from_spec(&step, &key.turn_id, spec, step_branch.as_ref());
            Box::pin(read).await;
        }
        self.scoped((unit_run, None, unit_card_id.as_ref()), checked)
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
        branch: Option<Option<UnitBranch>>,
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
            let (run_id, status) = (details.summary.run_id.clone(), details.summary.status);
            let event = SessionEvent::StepRunFinished {
                turn_id: key.turn_id.clone(),
                run_id: run_id.clone(),
                status,
            };
            let (graph, step) = (&self.graph, step.as_ref());
            keep_outputs(&mut self.entry, graph, step, &contracts, details);
            self.record_usage_and_assets(&key, details).await?;
            if let Some(card_id) = &unit_card_id {
                Box::pin(self.record_card_run(card_id, &run_id)).await;
            }
            self.scoped((Some(run_id.clone()), None, unit_card_id.as_ref()), event)
                .await?;
            // In each other folder too, from that folder's own refs.
            for branch in branch
                .as_ref()
                .and_then(Option::as_ref)
                .into_iter()
                .chain(&others)
            {
                let folder = branch.extra.then_some(branch.folder_id.as_str());
                let snaps = asking_run_snapshots(&branch.repo, &run_id, &self.graph, folder).await;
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
                                self.edit_turn(&key.turn_id, |t, now| {
                                    t.activity.push(make_turn_activity_item(text.clone(), now))
                                })
                                .await?;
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
    async fn say_pictures_asked(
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
        self.edit_turn(&key.turn_id, |t, now| {
            t.activity.push(make_turn_activity_item(text.clone(), now));
        })
        .await
    }

    /// Records what a reviewing attempt that passed its check decided on the card (for a
    /// whole-step review, every card it covered). A rejection sends them back, which counts.
    /// An approval that finishes a card merges it into the session branch first; a card its
    /// agent must fix (forbidden files, conflicts) turns the approval into a rejection. One
    /// only the user can unblock stays approved and waits in Blocked (`merge_before_done`).
    async fn give_verdict(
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
        let reviewed: Vec<_> = match &key.card_id {
            Some(card_id) => vec![card_id.clone()],
            None => {
                let review = self.state.turn(&key.turn_id);
                let covered =
                    |c: &&EngineCard| review.is_some_and(|r| self.state.covered(r, &c.id));
                let cards = self.state.open_cards().filter(covered);
                cards.map(|c| c.id.clone()).collect()
            }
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

    /// Merges each card that `after` (engine events about to be applied) finishes into the
    /// session branch of every writable Git folder its branch is in, then removes its worktree;
    /// returns the findings its agent must fix (forbidden files, conflicts), with `turn_id`
    /// told why. A card not merged leaves the session branch as it was. A refusal only the user
    /// can resolve returns nothing here: the card passes, and `merge_before_done` holds it.
    async fn merge_done_cards(
        &self,
        turn_id: &TurnId,
        after: &[EngineEvent],
    ) -> Result<Vec<OutputFinding>, DaemonError> {
        let mut next = self.state.clone();
        for event in after {
            let applied = flow_engine::session_engine::state::apply(next, event);
            next = applied.map_err(|e| DaemonError::Internal(format!("{e:?}")))?;
        }
        let done: Vec<CardId> = (next.open_cards())
            .filter(|c| next.card_approved(&c.id) && !self.state.card_approved(&c.id))
            .map(|c| c.id.clone())
            .collect();
        if done.is_empty() {
            return Ok(Vec::new());
        }
        let Some((merges, patterns, _)) = self.card_merges(&done).await? else {
            return Ok(Vec::new());
        };
        let delivery = self.runs.delivery_driver();
        let merged = merge_all_or_none(&delivery, &merges, &patterns).await;
        let (refused, mut notes, commits, outcomes) = merged;
        for event in self.merge_events(outcomes) {
            self.event(event, None).await?;
        }
        let unit: Vec<&str> = done.iter().map(CardId::as_str).collect();
        let mut found = (self.documents_back(Some(turn_id), &unit.join(", "), &commits)).await;
        for (m, refusal) in refused {
            let why = refusal.why(&m.session_branch);
            if let Some(findings) = refusal.into_findings(&m.session_branch) {
                notes.push(format!(
                    "{} was not merged into {}: {why}",
                    m.code, m.session_branch
                ));
                found.extend(findings);
            }
        }
        for text in notes {
            self.edit_turn(turn_id, |t, now| {
                t.activity.push(make_turn_activity_item(text.clone(), now))
            })
            .await?;
        }
        Ok(found)
    }

    /// Merges an approved card into its session branches right before it goes Done (nothing to
    /// merge when it is in already), with the `CardMerged` of each merge tried and the merged
    /// `(folder_id, merged_base_sha, merged_head_sha)` pairs to record with the move to Done.
    /// `Some(refusal)` when it cannot be: `agents` when every refusal is its agent's to fix
    /// (forbidden files, conflicts), with any conflicting `(session_branch, files)` carried as
    /// data.
    async fn merge_before_done(
        &self,
        card_id: &CardId,
    ) -> Result<(Option<MergeRefusal>, Vec<SessionEvent>, Vec<MergedPair>), DaemonError> {
        let ids = std::slice::from_ref(card_id);
        let Some((merges, patterns, session)) = self.card_merges(ids).await? else {
            return Ok((None, Vec::new(), Vec::new()));
        };
        let delivery = self.runs.delivery_driver();
        let merged = merge_all_or_none(&delivery, &merges, &patterns).await;
        let (refused, notes, commits, outcomes) = merged;
        let (events, pairs) = self.resolve_merge_outcomes(card_id, outcomes).await?;
        let turn = self.card_turn(card_id, &session);
        let locked = (self.documents_back(turn.as_ref(), card_id.as_str(), &commits)).await;
        let mut why = (refused.iter())
            .map(|(m, refusal)| {
                format!(
                    "{} was not merged into {}: {}",
                    m.code,
                    m.session_branch,
                    refusal.why(&m.session_branch)
                )
            })
            .collect::<Vec<_>>();
        // A change to a locked document is its agent's to undo.
        why.extend(locked.into_iter().map(|f| f.message));
        let agents =
            (refused.iter()).all(|(_, r)| matches!(r, Refusal::Agent(_) | Refusal::Conflict(_)));
        let conflicts = (refused.iter())
            .filter_map(|(m, r)| match r {
                Refusal::Conflict(files) => Some((m.session_branch.clone(), files.clone())),
                Refusal::Agent(_) | Refusal::User(_) => None,
            })
            .collect();
        if let Some(turn_id) = turn {
            for text in notes {
                self.edit_turn(&turn_id, |t, now| {
                    t.activity.push(make_turn_activity_item(text.clone(), now))
                })
                .await?;
            }
        }
        let refusal = (!why.is_empty()).then(|| MergeRefusal {
            why: why.join("; "),
            agents,
            conflicts,
        });
        let pairs = if refusal.is_some() { Vec::new() } else { pairs };
        Ok((refusal, events, pairs))
    }

    /// Whether `card_id` has an approved card review gate in the current round.
    fn card_approved_at_gate(&self, card_id: &CardId) -> bool {
        self.state.gates.iter().any(|g| {
            g.round == self.state.round
                && g.gate.kind == GateKind::ApproveCard
                && g.gate.card_id.as_ref() == Some(card_id)
                && g.decision == Some(GateDecision::Approve)
        })
    }

    /// The head of `card_id`'s branch in each writable Git folder of the session that has it.
    async fn card_branch_heads(
        &self,
        card_id: &CardId,
    ) -> Result<Vec<(String, String)>, DaemonError> {
        let Some(session) = self.store.db().get_session(&self.sid, None).await? else {
            return Ok(Vec::new());
        };
        let Some(card) = session.cards.iter().find(|c| &c.id == card_id) else {
            return Ok(Vec::new());
        };
        let Some(card_branch) = card_branch_name(&self.sid, &card.code) else {
            return Ok(Vec::new());
        };
        let delivery = self.runs.delivery_driver();
        let folders = session_folders(&self.store, &session).await?;
        let mut heads = Vec::new();
        for folder in folders
            .into_iter()
            .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true))
        {
            if let Some(head) = delivery.branch_head(&folder.path, &card_branch).await? {
                heads.push((folder.id, head));
            }
        }
        Ok(heads)
    }

    /// The commit SHAs of every `CardMerged::Merged` already logged for `card_id` in this session.
    async fn logged_merge_commits(
        &self,
        card_id: &CardId,
    ) -> Result<BTreeSet<String>, DaemonError> {
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        let log = self
            .store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        Ok(log
            .into_iter()
            .filter_map(|stored| match stored.payload {
                EventPayload::Session(SessionEvent::CardMerged {
                    card_id: id,
                    outcome: MergeOutcome::Merged { commit },
                }) if &id == card_id => Some(commit),
                EventPayload::Session(_) | EventPayload::Run(_) => None,
            })
            .collect())
    }

    /// Turns each merge outcome of `card_id` into the `CardMerged` event to log (if any) and the
    /// merged `(folder_id, merged_base_sha, merged_head_sha)` pairs. When `NothingToMerge` comes
    /// back for a card whose branch is already merged on the session branch, recovers the merge
    /// commit and its parent shas if no `Merged` event for that commit was logged yet; after a
    /// logged `Merged`, emits no event.
    async fn resolve_merge_outcomes(
        &self,
        card_id: &CardId,
        outcomes: Outcomes<'_>,
    ) -> Result<(Vec<SessionEvent>, Vec<MergedPair>), DaemonError> {
        let has_nothing = outcomes
            .iter()
            .any(|(_, o, _)| matches!(o, MergeOutcome::NothingToMerge));
        let logged = if has_nothing {
            self.logged_merge_commits(card_id).await?
        } else {
            BTreeSet::new()
        };
        let mut events = Vec::with_capacity(outcomes.len());
        let mut pairs = Vec::new();
        for (m, outcome, before) in outcomes {
            match outcome {
                MergeOutcome::Merged { commit } => {
                    if let Some((base, head)) = before {
                        pairs.push((m.folder_id.clone(), base, head));
                    }
                    events.push(SessionEvent::CardMerged {
                        card_id: card_id.clone(),
                        outcome: MergeOutcome::Merged { commit },
                    });
                }
                MergeOutcome::NothingToMerge => {
                    if let Some((commit, base, head)) =
                        find_card_merge_commit(&m.repo, &m.session_branch, &m.card_branch).await
                    {
                        pairs.push((m.folder_id.clone(), base, head));
                        if !logged.contains(&commit) {
                            events.push(SessionEvent::CardMerged {
                                card_id: card_id.clone(),
                                outcome: MergeOutcome::Merged { commit },
                            });
                        }
                    } else {
                        events.push(SessionEvent::CardMerged {
                            card_id: card_id.clone(),
                            outcome: MergeOutcome::NothingToMerge,
                        });
                    }
                }
                MergeOutcome::Conflict { files } => {
                    events.push(SessionEvent::CardMerged {
                        card_id: card_id.clone(),
                        outcome: MergeOutcome::Conflict { files },
                    });
                }
            }
        }
        Ok((events, pairs))
    }

    /// The `CardMerged` of each card merge tried, for a card the engine knows by its code.
    fn merge_events(&self, outcomes: Outcomes<'_>) -> Vec<SessionEvent> {
        let card_of = |code: &str| (self.state.cards.iter()).find(|c| c.code == code);
        (outcomes.into_iter())
            .filter_map(|(m, outcome, _)| {
                let card_id = card_of(&m.code)?.id.clone();
                Some(SessionEvent::CardMerged { card_id, outcome })
            })
            .collect()
    }

    /// Sends an approved card whose work its agent must fix back to work: in one store write
    /// moves it to In progress (`sent_back_to_fix`) with the rework reason as its comment,
    /// marks `conflict_retry_used`, reopens its per-card turns, and commits the merge events.
    /// Spends the round's card-gate approval in engine state (so a new card gate opens once its
    /// steps pass again, while the stored gate decision stays closed) and gives the rework
    /// reason to its builder through `feedback` (or `merge_repairs` without a card gate).
    /// `false` when it has no per-card unit to rerun.
    async fn send_card_back(
        &mut self,
        card_id: &CardId,
        refusal: &MergeRefusal,
        merges: &[SessionEvent],
        reviewed: &[(String, String)],
    ) -> Result<bool, DaemonError> {
        let round = self.state.round;
        let mut slots: Vec<(u32, UnitSlot)> = (self.state.units.iter())
            .filter(|((t, c), u)| {
                let matches_card = c.as_ref() == Some(card_id)
                    || (c.is_none() && self.integration_card_id(t).as_ref() == Some(card_id));
                matches_card && u.round == round && u.phase == UnitPhase::Succeeded
            })
            .filter_map(|((t, c), _)| {
                let turn = self
                    .state
                    .turn(t)
                    .filter(|p| p.per_card() || self.state.is_integration_turn(p))?;
                Some((turn.step.order_index, (t.clone(), c.clone())))
            })
            .collect();
        slots.sort();
        let Some((_, first)) = slots.first().cloned() else {
            return Ok(false);
        };
        let text = format!(
            "{}. Its agent is asked to fix that: the card runs again",
            refusal.why
        );
        let brief = if refusal.conflicts.is_empty() {
            text.clone()
        } else {
            conflict_brief(&refusal.conflicts)
        };
        let reopened: BTreeSet<TurnId> = slots.iter().map(|(_, (t, _))| t.clone()).collect();
        let sid = &self.sid;
        let along = Along {
            events: (merges.iter())
                .map(|e| NewEvent::session(sid.clone(), None, e.clone()))
                .collect(),
            ..Along::default()
        };
        let update = |s: &mut Session| {
            let now = now_utc_ms();
            if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                card.conflict_retry_used = Some(true);
                record_folder_commits(card, reviewed, &[]);
            }
            for turn_id in &reopened {
                if let Some(t) = s.turns.iter_mut().find(|t| &t.id == turn_id) {
                    if t.status == TurnStatus::Done {
                        apply_turn_status_transition(t, TurnStatus::Pending, now);
                    }
                    if turn_id == &first.0 {
                        t.activity.push(make_turn_activity_item(text.clone(), now));
                    }
                }
            }
        };
        let back = CardMoveReason::SentBackToFix;
        let moved = self
            .move_card_with(
                card_id,
                back,
                Mover::Run,
                Some(brief.clone()),
                update,
                along,
            )
            .await?;
        if moved.is_err() && merges.is_empty() {
            self.edit(update).await?;
        }
        for turn_id in &reopened {
            self.state.completed.remove(turn_id);
        }
        let mut spent_gate = false;
        for g in &mut self.state.gates {
            if g.round == round
                && g.gate.kind == GateKind::ApproveCard
                && g.gate.card_id.as_ref() == Some(card_id)
                && g.decision == Some(GateDecision::Approve)
            {
                g.decision = Some(GateDecision::SendBack {
                    note: brief.clone(),
                });
                spent_gate = true;
            }
        }
        if !spent_gate {
            self.merge_repairs.insert(first.clone(), brief);
        }
        for (_, slot) in slots {
            self.next_attempt(slot).await?;
        }
        Ok(true)
    }

    /// Moves a card whose merge waits for the user to Blocked (a "Needs you" item), with its
    /// merge events and a note on its turn in one store write.
    async fn block_card(
        &mut self,
        card_id: &CardId,
        why: String,
        comment: Option<String>,
        events: Vec<SessionEvent>,
        reviewed: &[(String, String)],
    ) -> Result<(), DaemonError> {
        let session = self.store.db().get_session(&self.sid, None).await?;
        let turn_id = session.and_then(|s| self.card_turn(card_id, &s));
        let text = match &comment {
            Some(sentence) => format!("{why}. {sentence}"),
            None => format!(
                "{why}. The card waits in Blocked until that is fixed; its merge is tried again \
                 when the session goes on"
            ),
        };
        let comment = Some(comment.unwrap_or(why));
        let sid = &self.sid;
        let along = Along {
            events: (events.into_iter())
                .map(|e| NewEvent::session(sid.clone(), None, e))
                .collect(),
            ..Along::default()
        };
        let blocked = CardMoveReason::MergeBlocked;
        let moved = self.move_card_with(
            card_id,
            blocked,
            Mover::Run,
            comment,
            |s| {
                if let Some(card) = s.cards.iter_mut().find(|c| &c.id == card_id) {
                    record_folder_commits(card, reviewed, &[]);
                }
                let turn = s.turns.iter_mut().find(|t| Some(&t.id) == turn_id.as_ref());
                if let Some(t) = turn {
                    t.activity
                        .push(make_turn_activity_item(text.clone(), now_utc_ms()));
                }
            },
            along,
        );
        let _ = moved.await?;
        Ok(())
    }

    /// The merge events of a card already in Blocked that were not already logged since it last
    /// entered Blocked: a pass finding the same conflict again writes nothing.
    async fn new_blocked_merge_events(
        &self,
        card_id: &CardId,
        merges: Vec<SessionEvent>,
    ) -> Result<Vec<SessionEvent>, DaemonError> {
        if merges.is_empty() {
            return Ok(Vec::new());
        }
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        let log = self
            .store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        let mut seen = Vec::new();
        for stored in log.into_iter().rev() {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            if let SessionEvent::CardMoved {
                card_id: moved,
                to: BoardColumn::Blocked,
                ..
            } = &event
                && moved == card_id
            {
                break;
            }
            if let SessionEvent::CardMerged {
                card_id: merged,
                outcome,
            } = event
                && &merged == card_id
            {
                seen.push(outcome);
            }
        }
        Ok(merges
            .into_iter()
            .filter(|e| {
                if let SessionEvent::CardMerged {
                    card_id: merged,
                    outcome: outcome @ MergeOutcome::Conflict { .. },
                } = e
                    && merged == card_id
                {
                    !seen.contains(outcome)
                } else {
                    true
                }
            })
            .collect())
    }

    /// The turn of the card's latest work (its notes go there), else the session's first.
    fn card_turn(&self, card_id: &CardId, session: &Session) -> Option<TurnId> {
        let units = self.state.units.iter();
        let latest = units
            .filter(|((t, c), _)| {
                c.as_ref() == Some(card_id)
                    || (c.is_none() && self.integration_card_id(t).as_ref() == Some(card_id))
            })
            .max_by_key(|(_, u)| u.seq)
            .map(|((t, _), _)| t.clone());
        latest.or_else(|| session.turns.first().map(|t| t.id.clone()))
    }

    /// The merges of `cards` into the session branch of each writable Git folder they may be
    /// in, with the clean-code patterns in force and the session; `None` without a session.
    async fn card_merges(
        &self,
        cards: &[CardId],
    ) -> Result<Option<(Vec<CardMerge>, Vec<String>, Session)>, DaemonError> {
        let db = self.store.db();
        let Some(session) = db.get_session(&self.sid, None).await? else {
            return Ok(None);
        };
        let project = db.get_workspace_project().await;
        let project = project.map_err(|e| DaemonError::Internal(e.to_string()))?;
        let patterns = (project.and_then(|p| p.settings)).and_then(|s| s.clean_code_patterns);
        let patterns = flow_engine::effective_clean_code_patterns(patterns);
        let folders = load_probed_project_folders(&self.store, session.project_id.as_ref(), 0)
            .await
            .map_err(|e| DaemonError::Internal(e.0.detail))?;
        let bindings = session.folder_bindings.clone().unwrap_or_default();
        let mut merges = Vec::new();
        for card in session.cards.iter().filter(|c| cards.contains(&c.id)) {
            let Some(card_branch) = card_branch_name(&self.sid, &card.code) else {
                continue;
            };
            let writable = (folders.iter())
                .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true));
            for folder in writable {
                let binding = bindings.iter().find(|b| b.folder_id == folder.id);
                if binding.is_none() && !bindings.is_empty() {
                    continue;
                }
                let paths = self.store.paths();
                let Some(worktree) = paths.card_worktree(&self.sid, &folder.id, &card.id) else {
                    continue;
                };
                merges.push(CardMerge {
                    folder_id: folder.id.clone(),
                    repo: folder.path.clone(),
                    session_branch: (binding.and_then(|b| b.session_branch.clone()))
                        .unwrap_or_else(|| session_branch_name(&self.sid)),
                    code: card.code.clone(),
                    title: card.title.clone(),
                    agent: card.assigned_agent_name.clone(),
                    card_branch: card_branch.clone(),
                    worktree,
                    mode: session.commit_author_mode,
                    asset_paths: effective_asset_paths(folder.asset_rules.as_ref()),
                });
            }
        }
        Ok(Some((merges, patterns, session)))
    }

    /// Work on cards done again (sent back or retried): their earlier QA result and its
    /// not-passed flag no longer stand, so YOLO neither approves nor holds them on it.
    async fn clear_qa(&self, key: &UnitKey) -> Result<(), DaemonError> {
        let redone: Vec<CardId> = match self.unit_card_id(key) {
            Some(card_id) => vec![card_id],
            None => {
                let turn = self.state.turn(&key.turn_id);
                let covered = |c: &&EngineCard| turn.is_some_and(|t| self.state.covered(t, &c.id));
                (self.state.cards.iter().filter(covered))
                    .map(|c| c.id.clone())
                    .collect()
            }
        };
        self.try_edit(|s| {
            let stale = s.cards.iter_mut().filter(|c| {
                redone.contains(&c.id) && (c.qa_passed.is_some() || c.qa_not_passed_flag.is_some())
            });
            let mut any = false;
            for c in stale {
                (c.qa_passed, c.qa_not_passed_flag) = (None, None);
                any = true;
            }
            Ok(any)
        })
        .await
    }

    /// Puts the cards a Cards step delivered on the board the way a card sync does; the
    /// per-card steps after it then run over them.
    ///
    /// On a board that already holds cards a new card must name its size. The plan must fit
    /// the appetite: past it, the first attempt is refused and a later one puts the cards past
    /// the limit off for later (SIZE-02).
    async fn put_cards_on_board(
        &self,
        turn_id: &TurnId,
        drafts: Vec<flow_contracts::StructuredCardDraft>,
        attempt: u32,
    ) -> Result<(), String> {
        let db = self.store.db();
        let session = db.get_session(&self.sid, None).await;
        let project = session.ok().flatten().and_then(|s| s.project_id);
        let now = now_utc_ms();
        let folders = load_probed_project_folders(&self.store, project.as_ref(), now).await;
        let folders = folders.map_err(|e| e.0.detail)?;
        // Codes of deleted cards are never issued again (read once; it only grows).
        let issued = db.card_code_high(&self.sid).await;
        let issued = issued.map_err(|e| e.to_string())?;
        let history = Box::pin(session_estimates::load_history(db.pool())).await;
        let history = history.unwrap_or_else(|err| {
            tracing::warn!(session = %self.sid, error = %err, "estimate history not read");
            Vec::new()
        });
        let root = &self.store.paths().workspace_root;
        let agents = Box::pin(self.runs.agent_clis_and_bindings(root)).await;
        let (clis, bindings) = agents.ok().unwrap_or_default();
        let registry = self.runs.harnesses();
        let estimator = crate::appetite_planning::Estimator {
            history: &history,
            agents: (&clis, &bindings),
            registry,
        };
        let (mut refused, mut note, mut card_evs) = (None, None, Vec::new());
        let edited = self
            .try_edit(|s| {
                (refused, note) = (None, None);
                card_evs.clear();
                let Some(idx) = s.turns.iter().position(|t| &t.id == turn_id) else {
                    return Ok(false);
                };
                refused =
                    flow_engine::session_engine::appetite_plan::missing_sizes(&s.cards, &drafts);
                if refused.is_some() {
                    return Ok(false);
                }
                let before = s.cards.clone();
                let (state, drafts) = (Some(&self.state), drafts.clone());
                let put = apply_card_drafts(s, idx, drafts, "Agent", &folders, now, issued, state);
                refused = put.err().map(|e| e.0.detail);
                if refused.is_none() {
                    match crate::appetite_planning::fit_plan(s, &estimator, attempt) {
                        Ok(said) => {
                            note = said;
                            card_evs = plan_card_evs(turn_id, &before, &s.cards);
                        }
                        Err(why) => refused = Some(why),
                    }
                }
                Ok(refused.is_none())
            })
            .await;
        edited.map_err(|e| e.to_string())?;
        if refused.is_none() {
            for ev in card_evs {
                let r = self.scoped((None, Some(turn_id), None), ev).await;
                r.map_err(|e| e.to_string())?;
            }
            if let Some(text) = note {
                Box::pin(self.note(text)).await;
            }
            Box::pin(self.refresh_estimate()).await;
        }
        refused.map_or(Ok(()), Err)
    }

    /// With the spec step's output in: the size it names becomes the session's when the
    /// session is held to none yet (Medium when it names none). An answer that names no size
    /// sends the driver to the specification document. A failure is only logged.
    async fn resolve_from_spec(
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
        let pictures = matches!(reason, HoldReason::Answers(_))
            && self.waits_for_pictures_only(turn_id).await?;
        let text = format!("On hold: {}", self.hold_note(&reason, pictures));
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

    /// Whether the units of `turn_id` that asked wait for pictures and for no answer.
    async fn waits_for_pictures_only(&self, turn_id: &TurnId) -> Result<bool, DaemonError> {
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
    fn hold_note(&self, reason: &HoldReason, pictures: bool) -> String {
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
    async fn may_start(&mut self) -> Result<Option<tokio::sync::OwnedMutexGuard<()>>, DaemonError> {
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
    async fn paused_for_disclaimer(&mut self) -> Result<bool, DaemonError> {
        if crate::disclaimer::is_accepted(self.runs.data_dir()).await {
            return Ok(false);
        }
        self.pause_for(PauseReason::DisclaimerRequired).await
    }

    /// Pauses the session with [`LimitKind::BilledCost`] once its billed runs reached its limit
    /// (FTR-PRICING): the one a person set for it, else the app's. Running work finishes; a
    /// resume goes on only once the limit was raised. True when nothing may start.
    async fn paused_at_cost_limit(&mut self) -> Result<bool, DaemonError> {
        let (pool, dir) = (self.store.db().pool(), self.runs.data_dir());
        if !crate::pricing_db::over_cost_limit(pool, dir, &self.sid).await? {
            return Ok(false);
        }
        let kind = LimitKind::BilledCost;
        self.pause_for(PauseReason::Limit { kind }).await
    }

    /// Pauses the session for `reason`, the turn left as it is. True: nothing may start.
    async fn pause_for(&mut self, reason: PauseReason) -> Result<bool, DaemonError> {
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
            s.status = next.status;
            s.pause_reason.clone_from(&next.pause_reason);
            s.paused_at_utc_ms = Some(now_utc_ms());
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
    fn stale_finish(&self, finished_by_user_at: Option<i64>) -> bool {
        (finished_by_user_at.zip(self.reopened_at)).is_some_and(|(f, r)| f <= r)
    }

    /// Why the session starts nothing more; an end the user asked for holds from here on
    /// (unless the session was reopened after it).
    fn halt(&mut self, session: &Session) -> Option<Halt> {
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
    /// person's edit of a card the run does not hold). Answers why the session is halted,
    /// `None` when it goes on.
    async fn sync(&mut self) -> Result<Option<Halt>, DaemonError> {
        let Some(session) = self.store.db().get_session(&self.sid, None).await? else {
            self.status = None;
            return Ok(None);
        };
        self.status = Some(session.status);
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

    /// Brings the engine's column of a known card in line with `stored`, the store's. A card
    /// put back on the Backlog after a take-back stays Done in the engine until the next round
    /// starts ([`Self::pick_up_requeued`]).
    fn align_card(&mut self, card_id: &CardId, stored: BoardColumn) -> Result<(), DaemonError> {
        let known = self.state.cards.iter().find(|c| &c.id == card_id);
        let Some(known) = known.map(|c| c.column) else {
            return Ok(());
        };
        let requeued = known == BoardColumn::Done && stored == BoardColumn::Backlog;
        if known == stored || requeued {
            return Ok(());
        }
        let (card_id, to) = (card_id.clone(), stored);
        self.apply(EngineEvent::CardMoved { card_id, to })
    }

    /// The one path that moves a card. On the session as stored it asks the pure rule
    /// ([`check_move`]) with the card's stored column, sets the new column and when the card
    /// entered it, applies `also` (what else the move changes) and writes the session with its
    /// `CardMoved` in one transaction under the version read (a write that lost the race reads
    /// and decides again). Only then does the engine follow the store, and the event is
    /// broadcast after the commit. A refused move writes nothing and only brings the engine in
    /// line with the stored column. Answers the column the card left, or the refusal. The return
    /// route of a session with no flow (`return_session_card`) repeats this body: the two change
    /// together.
    async fn move_card(
        &mut self,
        card_id: &CardId,
        reason: CardMoveReason,
        by: Mover,
        comment: Option<String>,
        previous_branch_head: Option<String>,
        also: impl FnMut(&mut Session),
    ) -> Result<Result<BoardColumn, MoveRefused>, DaemonError> {
        let along = Along {
            previous_branch_head,
            ..Along::default()
        };
        Box::pin(self.move_card_with(card_id, reason, by, comment, also, along)).await
    }

    /// [`Self::move_card`] that writes `along` in the same transaction: its events after the
    /// `CardMoved` and the gate it opens. With events or a gate, `also`, the events and the
    /// gate are written whether or not the card moves (and when it is gone from the store).
    async fn move_card_with(
        &mut self,
        card_id: &CardId,
        reason: CardMoveReason,
        by: Mover,
        comment: Option<String>,
        mut also: impl FnMut(&mut Session),
        along: Along<'_>,
    ) -> Result<Result<BoardColumn, MoveRefused>, DaemonError> {
        let actor = match by {
            Mover::Run => Actor::System,
            Mover::Person => Actor::User,
        };
        let (sid, mut outcome) = (self.sid.clone(), None);
        let anyway = along.gate.is_some() || !along.events.is_empty();
        let written = edit_session_logged(
            self.store.db(),
            &self.sid,
            self.ended,
            Some(&self.blocked),
            (!self.finished, along.gate),
            |s| {
                let card = s.cards.iter_mut().find(|c| &c.id == card_id);
                let Some(card) = card else {
                    outcome = None;
                    if anyway {
                        also(s);
                    }
                    return Ok(anyway.then(|| along.events.clone()));
                };
                let from = card.column;
                let kind = card.kind.unwrap_or_default();
                // A requeue holds only for a card whose delivery is still marked taken back.
                let unmarked =
                    reason == CardMoveReason::Requeued && card.taken_back_delivery_id.is_none();
                let moved = if unmarked {
                    Err(MoveRefused::WrongColumn { reason, from })
                } else {
                    check_move_for(kind, reason, by, from)
                };
                outcome = Some((from, moved));
                let Ok(to) = moved else {
                    if anyway {
                        also(s);
                    }
                    return Ok(anyway.then(|| along.events.clone()));
                };
                let now = now_utc_ms();
                (card.column, card.column_entered_at_utc_ms) = (to, Some(now));
                if matches!(to, BoardColumn::Backlog | BoardColumn::Done) {
                    card.pending_chat_return = None;
                }
                card.updated_at_utc_ms = now;
                also(s);
                let event = SessionEvent::CardMoved {
                    card_id: card_id.clone(),
                    from,
                    to,
                    by: actor.clone(),
                    previous_branch_head: along.previous_branch_head.clone(),
                    reason: Some(reason),
                    comment: comment.clone(),
                };
                let moved = NewEvent::session(sid.clone(), None, event);
                Ok(Some([vec![moved], along.events.clone()].concat()))
            },
        );
        written.await?;
        let Some((from, moved)) = outcome else {
            return Err(DaemonError::NotFound(format!("Card '{card_id}'")));
        };
        self.align_card(card_id, moved.unwrap_or(from))?;
        match moved {
            // Boxed: the driver's futures stay as small as before.
            Ok(_) => {
                Box::pin(self.refresh_estimate()).await;
                Box::pin(self.sync_turn_progress()).await?;
            }
            Err(refused) => {
                tracing::info!(session = %self.sid, card = %card_id, %refused, "card not moved");
            }
        }
        Ok(moved.map(|_| from))
    }

    fn step(&self, turn_id: &TurnId) -> Result<FlowTurnDef, DaemonError> {
        let step = self.state.turn(turn_id).map(|t| t.step.clone());
        step.ok_or_else(|| DaemonError::NotFound(format!("Turn '{turn_id}'")))
    }

    fn integration_card_id(&self, turn_id: &TurnId) -> Option<CardId> {
        (self.state.integration_turn.as_ref() == Some(turn_id))
            .then(|| self.state.round_integration_card().map(|c| c.id.clone()))
            .flatten()
    }

    fn unit_card_id(&self, key: &UnitKey) -> Option<CardId> {
        key.card_id
            .clone()
            .or_else(|| self.integration_card_id(&key.turn_id))
    }

    fn clean_integration_card(&self, card_id: &CardId) -> bool {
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

    async fn ensure_integration_card(
        &mut self,
        turn_id: &TurnId,
        round: u32,
    ) -> Result<(), DaemonError> {
        let linked_id = self.state.integration_cards.get(&round).cloned();
        let is_round_int = |c: &SessionCard| {
            c.round == round
                && (c.kind == Some(CardKind::Integration) || Some(&c.id) == linked_id.as_ref())
        };
        let session = self.session().await?;
        if let Some(existing) = session.cards.iter().find(|c| is_round_int(c)).cloned() {
            if !self.state.cards.iter().any(|c| c.id == existing.id) {
                self.apply(EngineEvent::CardAdded {
                    card: engine_card(&existing),
                })?;
            }
            if self.state.integration_cards.get(&round) != Some(&existing.id) {
                self.apply(EngineEvent::IntegrationCardLinked {
                    round,
                    card_id: existing.id,
                })?;
            }
            return Ok(());
        }
        let related = integration_due(&self.state).unwrap_or_default();
        let step = self.step(turn_id)?;
        let limit = card_loop(&self.graph, &step.id).map_or(1, |l| l.max_iterations);
        let issued = self.store.db().card_code_high(&self.sid).await?;
        let (mut chosen, mut added) = (None, false);
        edit_session_logged(
            self.store.db(),
            &self.sid,
            self.ended,
            Some(&self.blocked),
            (!self.finished, None),
            |s| {
                if let Some(existing) = s.cards.iter().find(|c| is_round_int(c)).cloned() {
                    chosen = Some(existing);
                    added = false;
                    return Ok(None);
                }
                let code = next_card_code(&s.id, &s.cards, issued);
                let card = integration_card(
                    s.id.clone(),
                    round,
                    code.clone(),
                    related.clone(),
                    limit,
                    now_utc_ms(),
                );
                let created = SessionEvent::CardCreated {
                    card_id: card.id.clone(),
                    turn_id: turn_id.clone(),
                    code,
                    draft: card_draft(&card),
                };
                let int_added = SessionEvent::IntegrationCardAdded {
                    card_id: card.id.clone(),
                    round,
                    related_card_ids: related.clone(),
                };
                let events = [created, int_added]
                    .into_iter()
                    .map(|e| NewEvent::session(s.id.clone(), None, e))
                    .collect();
                s.cards.push(card.clone());
                chosen = Some(card);
                added = true;
                Ok(Some(events))
            },
        )
        .await?;
        if let Some(card) = chosen {
            if !self.state.cards.iter().any(|c| c.id == card.id) {
                self.apply(EngineEvent::CardAdded {
                    card: engine_card(&card),
                })?;
            }
            if self.state.integration_cards.get(&round) != Some(&card.id) {
                self.apply(EngineEvent::IntegrationCardLinked {
                    round,
                    card_id: card.id.clone(),
                })?;
            }
            if added {
                Box::pin(self.refresh_estimate()).await;
            }
        }
        Ok(())
    }

    async fn card_changed(&self, card_id: &CardId) -> Result<bool, DaemonError> {
        let session = self.session().await?;
        let Some(card) = session.cards.iter().find(|c| &c.id == card_id) else {
            return Ok(false);
        };
        let Some(branch) = own_card_branch(&self.sid, card) else {
            return Ok(false);
        };
        let delivery = self.runs.delivery_driver();
        for r in card_repos(&self.store, &session).await? {
            let bases: Vec<&str> = r.bases.iter().map(String::as_str).collect();
            if delivery
                .card_commits(&r.repo, &branch, &bases)
                .await?
                .is_some_and(|(_, count)| count > 0)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn end_integration_unit(
        &mut self,
        key: &UnitKey,
        details: Option<&RunDetailsResponse>,
    ) -> Result<(), DaemonError> {
        let step = self.step(&key.turn_id)?;
        let (outcome, last_verdict, drafts) = match (details, card_loop(&self.graph, &step.id)) {
            (Some(d), Some(l)) => {
                let checker_values: Vec<FlowValue> = d
                    .nodes
                    .iter()
                    .filter(|n| l.checkers.contains(&n.node_id) && !n.outputs.is_empty())
                    .filter_map(|n| step_value(OutputKind::Verdict, &n.outputs))
                    .collect();
                let drafts: Vec<FollowUp> = checker_values
                    .iter()
                    .flat_map(follow_ups)
                    .take(MAX_FOLLOW_UPS)
                    .collect();
                let last = checker_values
                    .iter()
                    .rev()
                    .find(|v| read_verdict(Some(*v)) == Ok(false))
                    .or_else(|| checker_values.last())
                    .cloned();
                (loop_outcome(&l, &d.nodes), last, drafts)
            }
            (Some(_) | None, Some(_) | None) => (LoopOutcome::NoChecker, None, Vec::new()),
        };
        let card_id = self.integration_card_id(&key.turn_id);
        if let Some(id) = &card_id
            && !drafts.is_empty()
            && let Err(err) = Box::pin(self.ensure_follow_up_cards(&key.turn_id, id, &drafts)).await
        {
            tracing::warn!(session = %self.sid, card = %id, error = %err, "follow-up cards not added");
        }
        let changed = match &card_id {
            Some(id) => self.card_changed(id).await?,
            None => false,
        };
        let mut end = integration_end(&outcome, changed, last_verdict.as_ref());
        if let IntegrationEnd::NotFixed { finding } = &mut end {
            *finding = sanitize_integration_finding(finding.take());
        }
        let mut unroutable = None;
        if let Some(id) = &card_id {
            match &end {
                IntegrationEnd::Clean | IntegrationEnd::FixesToReview => {
                    self.edit(|s| {
                        if let Some(c) = s.cards.iter_mut().find(|c| &c.id == id) {
                            loop_fields(c, &outcome);
                        }
                    })
                    .await?;
                }
                IntegrationEnd::NotFixed { finding } => {
                    unroutable =
                        Box::pin(self.turn_into_regression_card(id, &outcome, finding.as_deref()))
                            .await?;
                }
            }
        }
        let (passed, summary) = match &end {
            IntegrationEnd::Clean => (true, Some("Integration checks passed.".into())),
            IntegrationEnd::FixesToReview => {
                (true, Some("Integration checks passed after fixes.".into()))
            }
            IntegrationEnd::NotFixed { finding } => {
                (false, sanitize_integration_finding(finding.clone()))
            }
        };
        let r_used = match &outcome {
            LoopOutcome::Approved { rounds } | LoopOutcome::NotPassed { rounds, .. } => {
                rounds.saturating_sub(1)
            }
            LoopOutcome::NoChecker => 0,
        };
        let int_ev = SessionEvent::IntegrationResult {
            round: self.state.round,
            card_id: card_id.clone(),
            passed,
            fix_iterations_used: r_used.max(u32::from(changed)),
            summary,
        };
        let r = self.run_ids.get(key).cloned();
        self.scoped((r, Some(&key.turn_id), None), int_ev).await?;
        self.apply(EngineEvent::IntegrationEnded {
            key: key.clone(),
            end,
        })?;
        if let (Some(id), Some(why)) = (&card_id, unroutable) {
            let (turn_id, note) = (key.turn_id.clone(), why.clone());
            let moved = self.move_card(
                id,
                CardMoveReason::Failed,
                Mover::Run,
                Some(why),
                None,
                |s| {
                    if let Some(t) = s.turns.iter_mut().find(|t| t.id == turn_id) {
                        t.activity
                            .push(make_turn_activity_item(note.clone(), now_utc_ms()));
                    }
                },
            );
            let _ = moved_or_gone(Box::pin(moved).await)?;
        }
        Ok(())
    }

    async fn ensure_follow_up_cards(
        &mut self,
        turn_id: &TurnId,
        source_id: &CardId,
        drafts: &[FollowUp],
    ) -> Result<(), DaemonError> {
        let filter = EventFilter {
            session_id: Some(self.sid.clone()),
            run_id: None,
        };
        let log = self
            .store
            .db()
            .event_store()
            .replay(&filter, 0, u32::MAX)
            .await?;
        let mut created_by_id: BTreeMap<CardId, (String, Option<String>)> = BTreeMap::new();
        let mut existing_keys: BTreeSet<(String, Option<String>)> = BTreeSet::new();
        for stored in log {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            if let SessionEvent::CardCreated { card_id, draft, .. } = event {
                created_by_id.insert(
                    card_id,
                    normalize_follow_up_key(&draft.title, draft.folder_id.as_deref()),
                );
            } else if let SessionEvent::FollowUpCardAdded {
                card_id,
                from_card_id,
            } = event
                && &from_card_id == source_id
                && let Some(key) = created_by_id.get(&card_id)
            {
                existing_keys.insert(key.clone());
            }
        }
        let issued = self.store.db().card_code_high(&self.sid).await?;
        let mut added_cards = Vec::new();
        edit_session_logged(
            self.store.db(),
            &self.sid,
            self.ended,
            Some(&self.blocked),
            (!self.finished, None),
            |s| {
                added_cards.clear();
                let Some(source) = s.cards.iter().find(|c| &c.id == source_id).cloned() else {
                    return Ok(None);
                };
                let mut seen = existing_keys.clone();
                for c in &s.cards {
                    if follow_up_blocks_duplicate(c, source_id) {
                        seen.insert(normalize_follow_up_key(&c.title, c.folder_id.as_deref()));
                    }
                }
                let (now, mut events) = (now_utc_ms(), Vec::new());
                for draft in drafts {
                    if ensure_no_secret(&draft.title).is_err()
                        || ensure_no_secret(&draft.brief).is_err()
                        || draft.folder_id.as_ref().is_some_and(|f| {
                            ensure_no_secret(f).is_err()
                                || f.contains(flow_engine::secret_mask::SECRET_REMOVED_MARK)
                        })
                    {
                        continue;
                    }
                    let probe = follow_up_card(&source, String::new(), draft, now);
                    if !seen.insert(normalize_follow_up_key(
                        &probe.title,
                        probe.folder_id.as_deref(),
                    )) {
                        continue;
                    }
                    let code = next_card_code(&s.id, &s.cards, issued);
                    let card = SessionCard {
                        code: code.clone(),
                        ..probe
                    };
                    let created = SessionEvent::CardCreated {
                        card_id: card.id.clone(),
                        turn_id: turn_id.clone(),
                        code,
                        draft: card_draft(&card),
                    };
                    let fu_added = SessionEvent::FollowUpCardAdded {
                        card_id: card.id.clone(),
                        from_card_id: source_id.clone(),
                    };
                    events.extend(
                        [created, fu_added].map(|e| NewEvent::session(s.id.clone(), None, e)),
                    );
                    s.cards.push(card.clone());
                    added_cards.push(card);
                }
                Ok((!events.is_empty()).then_some(events))
            },
        )
        .await?;
        if !added_cards.is_empty() {
            for card in &added_cards {
                if !self.state.cards.iter().any(|c| c.id == card.id) {
                    self.apply(EngineEvent::CardAdded {
                        card: engine_card(card),
                    })?;
                }
            }
            Box::pin(self.refresh_estimate()).await;
        }
        Ok(())
    }

    /// Converts the current round's Integration card `id` into a preselected `Backlog`
    /// `Regression` card and logs `CardBecameRegression` in the same transaction as its
    /// `NextRound` move. Returns `Some(why)` when no active agent of the per-card line can take
    /// the regression card so the caller moves it to `Blocked`.
    async fn turn_into_regression_card(
        &mut self,
        id: &CardId,
        outcome: &LoopOutcome,
        finding: Option<&str>,
    ) -> Result<Option<String>, DaemonError> {
        let session = self.session().await?;
        let Some(stored) = session.cards.iter().find(|c| &c.id == id) else {
            return Ok(None);
        };
        if stored.kind != Some(CardKind::Integration) {
            return Ok(None);
        }
        let routing = resolve_regression_routing(&session, stored, &self.state, &self.graph);
        let event_finding = finding
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Integration ended without approval.")
            .to_owned();
        let became = SessionEvent::CardBecameRegression {
            card_id: id.clone(),
            round: self.state.round,
            finding: event_finding,
        };
        let along = Along {
            events: vec![NewEvent::session(self.sid.clone(), None, became)],
            ..Along::default()
        };
        let (owner_tag, resolved_folder, blocked_why) = match routing {
            Ok((tag, folder)) => (tag, folder, None),
            Err((folder, why)) => (None, folder, Some(why)),
        };
        let moved = self.move_card_with(
            id,
            CardMoveReason::NextRound,
            Mover::Run,
            finding.map(str::to_owned),
            |s| {
                if let Some(c) = s
                    .cards
                    .iter_mut()
                    .find(|c| &c.id == id && c.kind == Some(CardKind::Integration))
                {
                    loop_fields(c, outcome);
                    let reg = regression_of(c, finding);
                    c.kind = reg.kind;
                    c.preselected = reg.preselected;
                    c.brief = reg.brief;
                    c.owner_tag.clone_from(&owner_tag);
                    if c.folder_id.is_none() {
                        c.folder_id.clone_from(&resolved_folder);
                    }
                }
            },
            along,
        );
        moved_or_gone(Box::pin(moved).await)?;
        Ok(blocked_why)
    }

    async fn remove_card_worktrees(&self, card_id: &CardId) -> Result<(), DaemonError> {
        let Some((merges, _, _)) = self.card_merges(std::slice::from_ref(card_id)).await? else {
            return Ok(());
        };
        let delivery = self.runs.delivery_driver();
        for m in merges {
            let _ =
                remove_clean_card_worktree(&delivery, &m.repo, &m.worktree, &m.card_branch).await;
        }
        Ok(())
    }

    fn apply(&mut self, event: EngineEvent) -> Result<(), DaemonError> {
        let next = flow_engine::session_engine::state::apply(self.state.clone(), &event);
        self.state =
            next.map_err(|err| DaemonError::Internal(format!("session engine refused {err:?}")))?;
        Ok(())
    }

    async fn event(&self, event: SessionEvent, run: Option<RunId>) -> Result<(), DaemonError> {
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
    fn tell_waiting(&mut self, quiet: bool) {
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

    async fn scoped(
        &self,
        sc: (Option<RunId>, Option<&TurnId>, Option<&CardId>),
        e: SessionEvent,
    ) -> Result<(), DaemonError> {
        let new = crate::event_store::scoped_ev(&self.sid, (sc.0.as_ref(), sc.1, sc.2), e);
        self.store.db().event_store().append(new).await?;
        Ok(())
    }

    async fn sync_turn_progress(&mut self) -> Result<(), DaemonError> {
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

    /// Stores the invocations of a card's finished run as its spans (FTR-ESTIMATE), then the
    /// estimate again. A failure is logged and never fails the session.
    async fn record_card_run(&self, card_id: &CardId, run_id: &RunId) {
        let root = &self.store.paths().workspace_root;
        let read = match self.harness_of {
            Some(_) => None,
            None => (self.runs.agent_harnesses(root).await).ok(),
        };
        let (none, known) = (BTreeMap::new(), self.harness_of.as_ref().or(read.as_ref()));
        let harness_of = known.unwrap_or(&none);
        let stored = async {
            let db = self.store.db();
            let Some(session) = db.get_session(&self.sid, None).await? else {
                return Ok(());
            };
            let at = (card_id, run_id);
            session_estimates::insert_run_intervals(db.pool(), &session, at, harness_of).await?;
            Ok::<(), DaemonError>(())
        };
        if let Err(err) = stored.await {
            tracing::warn!(session = %self.sid, error = %err, "card run intervals not kept");
        }
        session_estimates::refresh_session_estimate(&self.store, &self.runs, &self.sid).await;
        Box::pin(self.warn_appetite()).await;
    }

    /// Tells the session once that its active work passed its appetite (FTR-SIZE): the warned
    /// time is set only while it is unset, so of two runs ending together only one warns. An
    /// ended session is never told (a run recorded after a stop). Work goes on; a failure is
    /// only logged.
    async fn warn_appetite(&self) {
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
                self.note(line).await;
            }
            Ok::<(), DaemonError>(())
        };
        if let Err(err) = warned.await {
            tracing::warn!(session = %self.sid, error = %err, "appetite warning not kept");
        }
    }

    async fn refresh_estimate(&self) {
        session_estimates::refresh_session_estimate(&self.store, &self.runs, &self.sid).await;
    }

    async fn checkpoint(
        &self,
        key: &UnitKey,
        state: Cp,
        error: Option<String>,
    ) -> Result<(), DaemonError> {
        self.save_attempt(key, state, error, None).await
    }

    async fn save_attempt(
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
    fn attempt_record(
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

    async fn edit(&self, mut change: impl FnMut(&mut Session)) -> Result<(), DaemonError> {
        self.try_edit(|s| {
            change(s);
            Ok(true)
        })
        .await
    }

    /// [`edit_session`] of this driver's session.
    async fn try_edit(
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

/// Step checks (CHECKED): the pure `spec_check` rules decide; the driver runs the checker out
/// of the graph, records each check (stored before it is broadcast) and does what they say.
impl Driver {
    /// Where the turn's check stands: as this pass left it, else rebuilt from the store. A
    /// turn waiting for a person is always read again: a route may have answered it.
    async fn check_phase(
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
    async fn fold_check(&mut self, turn_id: &TurnId, event: CheckEvent) -> Result<(), DaemonError> {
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
        let ctx = CheckContext {
            step: &step,
            checker_grants: &grants,
            declared_documents: &declared,
            document_hashes: &hashes,
            yolo_enabled: session.yolo_enabled,
        };
        let next = step_check(&phase, event, &ctx)
            .map_err(|e| DaemonError::Internal(format!("the step check refused {e:?}")))?;
        self.phases.insert(turn_id.clone(), next.phase);
        let locked = if let CheckEffect::Lock { locked, .. } = &next.effect {
            locked.clone()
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
            let locked = (!locked.is_empty()).then(|| locked.clone());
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
                let all = s.protected_documents.get_or_insert_with(Vec::new);
                all.extend(locked.clone().unwrap_or_default());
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
                    self.say(turn_id, text, None).await?;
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
                let text = "The check failed: the step revises its output".to_owned();
                self.say(turn_id, text, None).await
            }
            CheckEffect::NeedsYou {
                mut sentence,
                yolo_held,
            } => {
                if yolo_held {
                    sentence.push_str(" YOLO never decides a failed check.");
                }
                self.say(turn_id, sentence.clone(), Some(TurnStatus::WaitingForYou))
                    .await?;
                let event = SessionEvent::TurnHeld {
                    turn_id: Some(turn_id.clone()),
                    reason: Some(sentence),
                };
                self.event(event, None).await
            }
        }
    }

    /// The tools the checker node is granted in the flow: its own step's app tools.
    fn checker_grants(&self, checker: Option<&NodeId>) -> ToolGrantSet {
        let node = self.graph.nodes.iter().find(|n| Some(&n.id) == checker);
        let step = node.and_then(|n| n.ui_meta.as_ref()?.turn_id.clone());
        let meta = self.graph.ui_meta.as_ref();
        let steps = meta.map_or(&[][..], |m| m.turns.as_slice());
        let tools =
            (steps.iter().find(|s| Some(&s.id) == step.as_ref())).and_then(|s| s.app_tools.clone());
        ToolGrantSet {
            tools: tools.unwrap_or_default(),
            ..ToolGrantSet::default()
        }
    }

    /// Starts the checker as a run of its own, out of the flow's order: its node alone (with
    /// the inputs the step's output hands it) in a step of its own with the `grants` the rules
    /// left it (never `ask_user`).
    async fn start_checker(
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
        let mut graph = self.graph.clone();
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
        // It reads what the writers committed: the session branch's head, never the checkout.
        // Its run moves no branch of the session.
        let (base, others) = self.branch_base(turn_id, &session, None).await?;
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
            folder_bases: (others.into_iter())
                .map(|b| (b.folder_id, b.base))
                .collect(),
            art_direction: None,
        };
        let launch = RunLaunch::Graph {
            flow: slice.graph,
            workspace_root: Some(self.store.paths().workspace_root.clone()),
            session: Some(context),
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
    async fn checked(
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
                return self.say(&turn_id, text.to_owned(), None).await;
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
    async fn revision(&self, key: &UnitKey) -> Result<Option<String>, DaemonError> {
        let checked = self.step(&key.turn_id)?.check_by.is_some();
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
    async fn complete_turn(&mut self, turn_id: &TurnId) -> Result<(), DaemonError> {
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
        self.edit_turn(turn_id, |t, now| {
            apply_turn_status_transition(t, status, now);
            if !closing.is_empty() {
                t.activity
                    .push(make_turn_activity_item(WAIT_CLOSED.to_owned(), now));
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
    fn waits_unasked(&self, turn_id: &TurnId) -> bool {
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
    async fn say_missing(&self, turn_id: &TurnId, lines: Vec<String>) -> Result<(), DaemonError> {
        if lines.is_empty() {
            return Ok(());
        }
        self.edit_turn(turn_id, |t, now| {
            for text in &lines {
                if !t.activity.iter().any(|a| &a.text == text) {
                    t.activity.push(make_turn_activity_item(text.clone(), now));
                }
            }
        })
        .await
    }

    /// Says `text` on the turn, moving it to `status` when given.
    async fn say(
        &self,
        turn_id: &TurnId,
        text: String,
        status: Option<TurnStatus>,
    ) -> Result<(), DaemonError> {
        self.edit_turn(turn_id, |t, now| {
            if let Some(status) = status.filter(|s| *s != t.status) {
                apply_turn_status_transition(t, status, now);
            }
            t.activity.push(make_turn_activity_item(text.clone(), now));
        })
        .await
    }

    /// After a unit's documents came in: each locked document it changed against its locking
    /// step's `forbid_protected_doc_edits` is put back from the CAS, and the unit's output is
    /// refused once this round (it runs again, told why); a later change is only put back.
    async fn guard_protected(&mut self, key: &UnitKey) -> Result<(), String> {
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
    /// fails the check every time, and so does a branch whose changes could not be read. The locking step itself (its revise runs; its checker never
    /// moves a branch) writes its documents freely. A folder that is not a Git repository has no
    /// unit branch: there, as before, only a document the step declares or captures, or the
    /// document sync, catches a change ([`Self::guard_protected`], [`Self::documents_back`]).
    async fn locked_on_branch(
        &self,
        key: &UnitKey,
        step_id: &StepId,
        ((repo, name, base), worktree): (&crate::appetite_planning::StepBranch, Option<&Path>),
    ) -> Vec<OutputFinding> {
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
            Ok((refused, ..)) if refused.is_empty() => return refused,
            Ok(found) => found,
            Err(why) => {
                // A unit whose branch could not be checked does not pass unchecked.
                let message = format!("The locked documents could not be checked on {name}: {why}");
                return vec![OutputFinding {
                    severity: FindingSeverity::Error,
                    message,
                    path: None,
                }];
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
            let made = match worktree {
                Some(wt) => {
                    delivery
                        .commit_files_in_worktree(repo, wt, &files, &message)
                        .await
                }
                None => {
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
                }
            };
            made.map(|_| ()).map_err(said)
        };
        if let Err(why) = put_back.await {
            // Never passes with the change in it.
            let fail = |f: OutputFinding| OutputFinding {
                message: format!("{} It could not be put back on {name}: {why}", f.message),
                ..f
            };
            return refused.into_iter().map(fail).collect();
        }
        let unit = key.card_id.as_ref().map_or("the step", CardId::as_str);
        match self.refuse_once(&key.turn_id, unit, &refused).await {
            Ok(true) => refused,
            Ok(false) => Vec::new(),
            Err(err) => {
                tracing::warn!(session = %self.sid, error = %err, "a refusal was not kept");
                Vec::new()
            }
        }
    }

    /// The locked text of `path`: its latest snapshot (`locked`) as the CAS holds it.
    async fn locked_bytes(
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
    async fn put_back_on_branch(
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
    async fn put_back_locked(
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
    async fn refuse_once(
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
        self.say(turn_id, text, None).await?;
        Ok(!seen)
    }
}

/// The start of a long reason (Git's own words can run long), which the turn keeps; the run
/// keeps all of it.
fn clip_reason(text: String) -> String {
    match text.char_indices().nth(MAX_REASON_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

/// The content hash of each document, by its path.
fn doc_hashes(docs: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Blake3Hash> {
    (docs.iter())
        .map(|(path, bytes)| (path.clone(), hash_of(bytes)))
        .collect()
}

fn hash_of(bytes: &[u8]) -> Blake3Hash {
    Blake3Hash::new(blake3::hash(bytes).to_hex().to_string())
}

/// What the store holds of a turn's step check in the current round: its checks (the
/// `SpecChecked` events since the round started) and the person's answers to its escalations,
/// each with its time.
pub(crate) struct StoredCheck {
    pub attempts: Vec<SpecCheckAttempt>,
    pub answers: Vec<GateDecisionRecord>,
    /// When a check of this round last could not run (its `TurnHeld`).
    pub not_run_at: Option<i64>,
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
        for stored in db.event_store().replay(&filter, 0, u32::MAX).await? {
            let EventPayload::Session(event) = stored.payload else {
                continue;
            };
            if let SessionEvent::RoundStarted { round: started } = event {
                now = started;
                if started == round {
                    (attempts, since, not_run_at) = (Vec::new(), stored.ts_utc_ms, None);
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
            }
        }
        let answers = db.check_answers(sid, turn_id).await?.into_iter();
        let answers = answers.filter(|a| a.decided_at_utc_ms >= since).collect();
        Ok(Self {
            attempts,
            answers,
            not_run_at,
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
        resume_phase(step, &self.attempts, unchecked, revised, self.not_run_at)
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

/// Takes the cards `ids` off the session's board: the one way a card leaves it (the driver's
/// delete, a person's delete in a session without a flow, a spec revision of a session whose
/// run does not go on).
pub(crate) fn remove_cards(session: &mut Session, ids: &[&CardId]) {
    session.cards.retain(|c| !ids.contains(&&c.id));
}

/// A failed check's findings as a revision request.
pub(crate) fn findings_note(check: &SpecCheckAttempt) -> String {
    findings_comment("The check of your output failed.", check)
}

/// Documents of record (DOCUMENTS-04): a failure is logged and said on the turn, and never stops
/// the session or fails a turn.
impl Driver {
    /// The output contracts of the flow's agents, only those of `step` when given.
    async fn agent_contracts(&self, step: Option<&StepId>) -> Result<Vec<OutputContract>, String> {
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
    fn captured_documents(&self, step: &StepId) -> Vec<String> {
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
    async fn document_sync(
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
    async fn sync_failed(&self, turn_id: Option<&TurnId>, why: &str) {
        let text = format!("The documents were not synced: {why}");
        let Some(turn_id) = turn_id else {
            return self.note(text).await;
        };
        tracing::warn!(session = %self.sid, "{text}");
        let item = |at| make_turn_activity_item(text.clone(), at);
        if let Err(err) = (self.edit_turn(turn_id, |t, at| t.activity.push(item(at)))).await {
            tracing::warn!(session = %self.sid, error = %err, "a note was not kept");
        }
    }

    /// Logs a sync event; one that failed is also said on the turn.
    async fn synced(&self, turn_id: Option<&TurnId>, event: SessionEvent) -> Result<(), String> {
        if let SessionEvent::DocumentsSynced {
            error: Some(why), ..
        } = &event
        {
            self.sync_failed(turn_id, why).await;
        }
        self.event(event, None).await.map_err(said)
    }

    /// Before the session's first step: the declared documents it does not hold yet.
    async fn documents_in(&self, turn_id: &TurnId) {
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
    async fn documents_out(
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
                self.say(&key.turn_id, text, None).await.map_err(said)?;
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
    async fn commit_documents_out(&self, turn_id: &TurnId, title: &str) {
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
    async fn documents_back(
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

fn said(err: impl std::fmt::Display) -> String {
    err.to_string()
}

/// Puts a unit's `Document` artifacts at the `declared` paths into the session's documents;
/// `true` when any.
async fn capture_unit_documents(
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
const MAX_CAPTURED_DOCUMENT_BYTES: u64 = 1024 * 1024;

/// Puts the files a unit's nodes captured at `paths` (exact safe paths, as
/// [`protectable_documents`] gives them) into the session's documents, read from the unit's
/// `branch` (its bytes untouched), else from the workspace folder `root` (never through a link);
/// only a plain file of at most 1 MiB; `true` when any, then the paths not on the branch as Git
/// ignores them there (which cannot be locked). A file that is not there is skipped.
async fn capture_protected_files(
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

const EDIT_TRIES: usize = 16;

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

/// Commits a session event to the store (before it is broadcast). The session's FIRST
/// `SessionFinished`, however the session ended, then calls the host modules' session hook,
/// once: a later end event, a replay or a restart appends nothing that fires it again.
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
        let earlier: Result<i64, _> = sqlx::query_scalar(
            "SELECT COUNT(*) FROM events WHERE session_id = ?1 AND kind = ?2 AND seq < ?3",
        )
        .bind(sid.as_str())
        .bind(crate::event_store::event_kind_label(&stored.payload))
        .bind(i64::try_from(stored.seq).unwrap_or(i64::MAX))
        .fetch_one(store.db().pool())
        .await;
        match earlier {
            Ok(0) => {
                let (modules, data_dir) = runs.host_modules();
                let root = store.paths().workspace_root.clone();
                crate::plugin_modules::session_ended(modules, data_dir, root, sid.clone());
            }
            Ok(_) => {}
            Err(err) => tracing::warn!(session = %sid, error = %err, "session end hook skipped"),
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
async fn edit_session_as(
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
async fn edit_session_logged(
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
            None if driving && computed == SessionStatus::Completed => SessionStatus::Running,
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
const fn closes_round(command: &EngineCommand) -> bool {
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
fn kept_attempts(checkpoints: &[SessionCheckpoint]) -> BTreeSet<usize> {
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
fn session_stop(state: &SessionState, status: SessionStatus, at: i64) -> Option<SessionStop> {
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
fn checks_between_steps(plan: &RoundPlan, rules: &[BreakRule]) -> bool {
    !rules.is_empty() || plan.max_duration_ms.is_some() || plan.max_tokens.is_some()
}

/// A rule's or a limit's reason as the round, its event and the session store it, and a text
/// of an after step's round report (a card's title or summary, a file name): what
/// [`flow_engine::mask_secrets`] leaves of it, as of every run's text (a key, the token after
/// `Bearer`, a key variable's value), cut at [`STOP_REASON_MAX_CHARS`] characters.
fn stored_reason(text: &str) -> String {
    let masked = flow_engine::mask_secrets(text);
    masked.chars().take(STOP_REASON_MAX_CHARS).collect()
}

fn settle_running(session: &mut Session) {
    let now = now_utc_ms();
    let running = session
        .turns
        .iter_mut()
        .filter(|t| t.status == TurnStatus::Running);
    running.for_each(|t| apply_turn_status_transition(t, TurnStatus::Pending, now));
}

/// A Git folder of the session ready for a delivery: its session branch was made from the
/// target branch the session was launched with, the only branch its work is delivered to.
struct DeliveryFolder {
    id: String,
    label: String,
    repo: PathBuf,
    target: String,
    session_branch: String,
}

/// A Git folder of the session where its cards have branches: the repository and the branches
/// a card's commits count against (the session branch, then the target it was launched with).
pub(crate) struct CardRepo {
    pub(crate) folder_id: String,
    pub(crate) repo: PathBuf,
    pub(crate) bases: Vec<String>,
}

/// The session's writable Git folders that have a binding.
pub(crate) async fn card_repos(
    store: &WorkspaceStore,
    session: &Session,
) -> Result<Vec<CardRepo>, DaemonError> {
    let folders = session_folders(store, session).await?;
    let git = (folders.into_iter())
        .filter(|f| f.access == FolderAccessMode::ReadWrite && f.is_git_repo == Some(true));
    Ok(git
        .filter_map(|f| {
            let binding =
                (session.folder_bindings.iter().flatten()).find(|b| b.folder_id == f.id)?;
            let bases = [&binding.session_branch, &binding.target_branch];
            let bases = bases.into_iter().flatten().cloned().collect();
            Some(CardRepo {
                folder_id: f.id,
                repo: f.path,
                bases,
            })
        })
        .collect())
}

/// The card's own branch: the one it recorded, when it is the name the app gives it.
pub(crate) fn own_card_branch(sid: &SessionId, card: &SessionCard) -> Option<String> {
    let name = card_branch_name(sid, &card.code)?;
    (card.branch_name.as_deref() == Some(name.as_str())).then_some(name)
}

/// The project's folders the session works in: those its bindings name (all without any).
pub(crate) async fn session_folders(
    store: &WorkspaceStore,
    session: &Session,
) -> Result<Vec<LinkedFolder>, DaemonError> {
    let folders = load_probed_project_folders(store, session.project_id.as_ref(), 0).await;
    let folders = folders.map_err(|e| DaemonError::Internal(e.0.detail))?;
    let bindings = session.folder_bindings.as_deref().unwrap_or_default();
    let bound =
        |f: &LinkedFolder| bindings.is_empty() || bindings.iter().any(|b| b.folder_id == f.id);
    Ok(folders.into_iter().filter(bound).collect())
}

/// The session's folder `folder_id` as a delivery works on it, or why it cannot be delivered.
/// The target is only ever the one its binding recorded at launch, never the branch the
/// checkout has open now.
async fn delivery_folder(
    store: &WorkspaceStore,
    session: &Session,
    folder_id: &str,
) -> Result<Result<DeliveryFolder, String>, DaemonError> {
    let folders = session_folders(store, session).await?;
    let Some(folder) = folders.into_iter().find(|f| f.id == folder_id) else {
        return Ok(Err(format!(
            "'{folder_id}' is not a folder of this session"
        )));
    };
    let binding = (session.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder.id);
    let session_branch = binding.and_then(|b| b.session_branch.clone());
    let target = binding.and_then(|b| b.target_branch.clone());
    let why = if folder.access != FolderAccessMode::ReadWrite {
        "it is read-only"
    } else if folder.is_git_repo != Some(true) {
        "it is not a Git repository"
    } else if session_branch.is_none() {
        "no step has worked in it yet, so it has no session branch"
    } else if target.is_none() {
        "the session recorded no target branch for it at launch"
    } else {
        ""
    };
    Ok(match (session_branch, target) {
        (Some(session_branch), Some(target)) if why.is_empty() => Ok(DeliveryFolder {
            id: folder.id,
            label: folder.label,
            repo: folder.path,
            target,
            session_branch,
        }),
        (Some(_) | None, Some(_) | None) => {
            Err(format!("{} was not delivered: {why}", folder.label))
        }
    })
}

/// What taking `record` back asks of the delivery driver: its folder's session branch and the
/// message of the revert commits.
pub(crate) fn take_back_request(
    session: &Session,
    record: DeliveryRecord,
    sid: &SessionId,
) -> TakeBackRequest {
    let message = format!("Take back {}: {}", record.delivery_id, session.title);
    TakeBackRequest {
        session_branch: take_back_branch(session, &record, sid),
        record,
        message,
    }
}

/// The session branch of the folder `record` delivered: its binding's, else the session's name.
pub(crate) fn take_back_branch(
    session: &Session,
    record: &DeliveryRecord,
    sid: &SessionId,
) -> String {
    let binding = (session.folder_bindings.iter().flatten())
        .find(|b| Some(&b.folder_id) == record.folder_id.as_ref());
    (binding.and_then(|b| b.session_branch.clone())).unwrap_or_else(|| session_branch_name(sid))
}

/// What the delivery rules see of one folder of the session: its `Done` cards not taken back,
/// which of them a delivery not taken back brought into the target, and how the folder's last
/// delivery ended. The session counts as completed once it is, or while it is completing.
/// Until the flows have an Integration step, no card is a regression or verified. The change
/// sets of steps without a card count as undelivered work until a delivery brings them, and a
/// step of this round with a change in the folder whose review is open holds the folder back.
/// The driver decides with it and the delivery status bar's read shows it, so the two never
/// disagree.
pub(crate) fn delivery_view(
    session: &Session,
    records: &[DeliveryRecord],
    last: &BTreeMap<String, DeliveryOutcome>,
    (changes, open_gates): &(Vec<ChangeSetRecord>, Vec<OpenGate>),
    folder_id: &str,
    completing: bool,
) -> DeliveryView {
    let has_integration = session
        .launch_snapshot
        .as_ref()
        .and_then(|snap| session_run_graph(snap).ok().map(|g| (g, &snap.flow.turns)))
        .is_some_and(|(graph, steps)| {
            let steps: Vec<FlowTurnDef> = turn_steps(&session.turns, steps)
                .into_iter()
                .filter_map(|(t, s)| (t.status != TurnStatus::Skipped).then_some(s).flatten())
                .cloned()
                .collect();
            integration_step(&graph, &steps).is_some()
        });
    let mut verified_ids: BTreeSet<CardId> = BTreeSet::new();
    for int_card in &session.cards {
        if int_card.kind != Some(CardKind::Integration) || int_card.column != BoardColumn::Done {
            continue;
        }
        let mut visited: BTreeSet<CardId> = BTreeSet::new();
        let mut stack: Vec<CardId> = vec![int_card.id.clone()];
        while let Some(cur_id) = stack.pop() {
            if !visited.insert(cur_id.clone()) {
                continue;
            }
            verified_ids.insert(cur_id.clone());
            if let Some(cur) = session.cards.iter().find(|c| c.id == cur_id)
                && cur.column == BoardColumn::Done
                && matches!(cur.kind, Some(CardKind::Integration | CardKind::Regression))
            {
                for rel_id in cur.related_card_ids.iter().flatten() {
                    if !visited.contains(rel_id)
                        && session
                            .cards
                            .iter()
                            .any(|c| &c.id == rel_id && c.round <= int_card.round)
                    {
                        stack.push(rel_id.clone());
                    }
                }
            }
        }
    }
    let verified_by = |card: &SessionCard| verified_ids.contains(&card.id);
    let delivered = delivered_cards(records, folder_id);
    let cards = done_cards(session).map(|card| DeliveryCard {
        delivered: delivered.contains(&card.id),
        id: card.id.clone(),
        regression: card.kind == Some(CardKind::Regression),
        verified: verified_by(card),
    });
    DeliveryView {
        policy: session.delivery_policy,
        cards: cards.collect(),
        last_outcome: last.get(folder_id).cloned(),
        has_integration,
        completed: completing || session.status == SessionStatus::Completed,
        undelivered_changes: u32::try_from(
            undelivered_change_sets(changes, records, folder_id).len(),
        )
        .unwrap_or(u32::MAX),
        review_waits: review_holding_delivery(
            open_gates,
            changes,
            folder_id,
            session.current_round,
        ),
    }
}

/// What the delivery rules read of a session's steps: its change sets, oldest first, and its
/// gates still open. Read from the store alone.
pub(crate) async fn step_work(
    db: &WorkspaceDb,
    sid: &SessionId,
) -> Result<(Vec<ChangeSetRecord>, Vec<OpenGate>), DaemonError> {
    let gates = db.list_gates(Some(sid)).await?.into_iter();
    let open = gates
        .filter_map(|(gate, open)| open.then_some(gate))
        .collect();
    Ok((db.list_change_sets(sid).await?, open))
}

/// The folder's change sets that no delivery brought. One whose delivery was taken back is not
/// waiting either: the take-back took its work off the session branch.
pub(crate) fn undelivered_change_sets(
    changes: &[ChangeSetRecord],
    records: &[DeliveryRecord],
    folder_id: &str,
) -> Vec<ChangeSetId> {
    let brought = delivered_change_sets(records, folder_id);
    (changes.iter())
        .filter(|c| c.folder_id == folder_id && !brought.contains_key(&c.id))
        .map(|c| c.id.clone())
        .collect()
}

fn carries_merged_work(card: &SessionCard) -> bool {
    card.kind != Some(CardKind::Integration)
        || card
            .folder_commits
            .iter()
            .flatten()
            .any(|fc| fc.merged_head_sha.is_some())
}

/// The session's `Done` cards whose work is on the session branch (taken-back cards and clean
/// Integration cards with no merged commits of their own are not).
fn done_cards(session: &Session) -> impl Iterator<Item = &SessionCard> + '_ {
    (session.cards.iter()).filter(|c| {
        c.column == BoardColumn::Done
            && c.taken_back_delivery_id.is_none()
            && carries_merged_work(c)
    })
}

/// The cards whose work a delivery not taken back brought into the folder's target.
fn delivered_cards(records: &[DeliveryRecord], folder_id: &str) -> BTreeSet<CardId> {
    (records.iter())
        .filter(|r| r.folder_id.as_deref() == Some(folder_id) && r.taken_back.is_none())
        .flat_map(|r| r.cards.clone().unwrap_or_default())
        .collect()
}

/// How the latest delivery of each folder ended, from the session's log.
pub(crate) async fn last_outcomes(
    db: &WorkspaceDb,
    sid: &SessionId,
) -> Result<BTreeMap<String, DeliveryOutcome>, DaemonError> {
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let (mut folder_of, mut last) = (BTreeMap::new(), BTreeMap::new());
    for stored in db.event_store().replay(&filter, 0, u32::MAX).await? {
        let EventPayload::Session(event) = stored.payload else {
            continue;
        };
        if let SessionEvent::DeliveryStarted {
            delivery_id,
            folder_id,
            ..
        } = event
        {
            folder_of.insert(delivery_id, folder_id);
        } else if let SessionEvent::DeliveryFinished {
            delivery_id,
            outcome,
        } = event
            && let Some(folder_id) = folder_of.get(&delivery_id)
        {
            last.insert(folder_id.clone(), outcome);
        }
    }
    Ok(last)
}

/// Deletes the session's app branches of the folder that are proven merged into its target
/// and that the session no longer works on (until it has ended, completed, stopped or
/// otherwise: its session branch and open cards), and those of every session inside it, each
/// attempt's (a session inside is tidied with its top, never alone); logs `BranchesTidied` and
/// returns them.
async fn tidy_folder(
    db: &WorkspaceDb,
    delivery: &GitDeliveryDriver,
    session: &Session,
    folder: &DeliveryFolder,
) -> Result<Vec<String>, DaemonError> {
    let mut names = tidy_names(session, folder.session_branch.clone());
    for inside in db.session_tree(&session.id, None).await?.iter().skip(1) {
        let binding = (inside.folder_bindings.iter().flatten()).find(|b| b.folder_id == folder.id);
        let own = binding.and_then(|b| b.session_branch.clone());
        names.extend(tidy_names(
            inside,
            own.unwrap_or_else(|| session_branch_name(&inside.id)),
        ));
    }
    let deleted = delivery
        .tidy_branches(&folder.repo, &folder.target, &names)
        .await?;
    if !deleted.is_empty() {
        let tidied = SessionEvent::BranchesTidied {
            folder_id: folder.id.clone(),
            deleted: deleted.clone(),
        };
        let new = NewEvent::session(session.id.clone(), None, tidied);
        db.event_store().append(new).await?;
    }
    Ok(deleted)
}

/// The app branches of `session` a tidy-up may delete in a folder: `own` (its session branch
/// there) and its cards' branches, except those it still works on (until it has ended) and those
/// of an unfinished card the user keeps.
fn tidy_names(session: &Session, own: String) -> Vec<String> {
    let open: Vec<&str> = (session.cards.iter())
        .filter(|c| c.column != BoardColumn::Done)
        .map(|c| c.code.as_str())
        .collect();
    let in_use = if is_ended(session.status) {
        BTreeSet::new()
    } else {
        branches_in_use(&session.id, &open)
    };
    let kept =
        |c: &&SessionCard| c.keep_unfinished_branch == Some(true) && c.column != BoardColumn::Done;
    let cards = session.cards.iter().filter(|c| !kept(c));
    let names = std::iter::once(own).chain(cards.filter_map(|c| c.branch_name.clone()));
    names.filter(|n| !in_use.contains(n)).collect()
}

/// Adds a Backlog card that fixes the conflicting `files` on its own branch, and logs its
/// `CardCreated` and `ConflictFixCardAdded`. Returns its id and code. In a session whose cards
/// have owners the card gets one ([`resolve_fix_card_owner`] over the session's cards); when no
/// agent takes it, it is not added and the user is told.
async fn add_fix_card(
    db: &WorkspaceDb,
    session: &Session,
    folder: &DeliveryFolder,
    files: &[String],
) -> Result<(CardId, String), DaemonError> {
    let owner_tag = match card_routing(session) {
        None => None,
        Some(routing) => {
            // A card with no folder is in the session's one writable folder, so in this one.
            let mut cards = session.cards.clone();
            for card in cards.iter_mut().filter(|c| c.folder_id.is_none()) {
                card.folder_id = Some(folder.id.clone());
            }
            let folder_id = Some(folder.id.as_str());
            let owner = resolve_fix_card_owner(&routing.graph, &routing.steps, folder_id, &cards);
            let Some(owner) = owner else {
                return Err(DaemonError::Unprocessable(format!(
                    "No agent can take a card that fixes the conflicts with {} in this folder, \
                     so none was added. Resolve them by hand on {}.",
                    folder.target, folder.session_branch
                )));
            };
            owner.tag
        }
    };
    let issued = db.card_code_high(&session.id).await?;
    let card_id = CardId::generate();
    let title = format!("Fix conflicts with {}", folder.target);
    let brief = format!(
        "Merge {} into this branch and resolve the conflicts in: {}",
        folder.target,
        files.join(", ")
    );
    let mut code = String::new();
    let ended = is_ended(session.status).then_some(session.status);
    edit_session(db, &session.id, ended, |s| {
        code = next_card_code(&s.id, &s.cards, issued);
        s.cards.push(SessionCard {
            owner_tag: owner_tag.clone(),
            column_entered_at_utc_ms: None,
            id: card_id.clone(),
            session_id: s.id.clone(),
            code: code.clone(),
            title: title.clone(),
            brief: brief.clone(),
            acceptance_criteria: None,
            column: BoardColumn::Backlog,
            group_name: None,
            folder_id: Some(folder.id.clone()),
            group_id: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            author_name: "Prometheon".to_owned(),
            round: s.current_round,
            iteration: 1,
            max_iterations: crate::sessions_routes::card_round_limit(session),
            size: CardSize::default(),
            branch_name: None,
            commits_count: 0,
            branch_gone: None,
            passed_qa_first_try: false,
            sent_back_count: 0,
            auto_approved: None,
            qa_passed: None,
            qa_not_passed_flag: None,
            total_tokens: 0,
            updated_at_utc_ms: now_utc_ms(),
            stopped_by: None,
            keep_unfinished_branch: None,
            taken_back_delivery_id: None,
            later: None,
            preselected: None,
            conflict_retry_used: None,
            folder_commits: None,
            kind: Some(CardKind::ConflictFix),
            related_card_ids: None,
            chosen_for_round: None,
            chat_draft: None,
            pending_chat_return: None,
        });
        Ok(true)
    })
    .await?;
    let first = session.turns.first().map(|t| t.id.clone());
    let log = |event| {
        db.event_store()
            .append(NewEvent::session(session.id.clone(), None, event))
    };
    if let Some(turn_id) = session.active_turn_id.clone().or(first) {
        let draft = StructuredCardDraft {
            code: Some(code.clone()),
            title,
            brief,
            acceptance_criteria: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            group_name: None,
            folder_id: Some(folder.id.clone()),
            group_id: None,
            size: Some(CardSize::default()),
            later: None,
        };
        let created = SessionEvent::CardCreated {
            card_id: card_id.clone(),
            turn_id,
            code: code.clone(),
            draft,
        };
        log(created).await?;
    }
    let added = SessionEvent::ConflictFixCardAdded {
        card_id: card_id.clone(),
        folder_id: folder.id.clone(),
        files: files.to_vec(),
    };
    log(added).await?;
    Ok((card_id, code))
}

async fn run_is_live(runs: &RunManager, run_id: &RunId) -> bool {
    let sub = runs.subscribe_run(run_id).await;
    matches!(sub, Ok(Some(s)) if s.done_rx.is_some())
}

fn engine_card(card: &SessionCard) -> EngineCard {
    let kind = card.kind.unwrap_or_default();
    let chat_draft = card.chat_draft == Some(true);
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
        selected: !chat_draft && !matches!(kind, CardKind::Integration | CardKind::FollowUp),
        kind,
        chat_draft,
    }
}

const SECRET_FINDING_REPLACEMENT: &str =
    "The verifier's finding was withheld because it looked like a secret.";

fn sanitize_integration_finding(finding: Option<String>) -> Option<String> {
    finding.map(|raw| match ensure_no_secret(&raw) {
        Ok(()) => raw,
        Err(_) => SECRET_FINDING_REPLACEMENT.to_owned(),
    })
}

fn regression_cards_to_select(log: &[SessionEvent]) -> Vec<CardId> {
    let (mut selection_gates, mut cards) = (Vec::new(), Vec::new());
    for event in log {
        if let SessionEvent::GateOpened {
            gate_id,
            kind: GateKind::SelectItems,
            ..
        } = event
        {
            selection_gates.push(gate_id);
        } else if let SessionEvent::GateResolved { gate_id, .. } = event
            && selection_gates.contains(&gate_id)
        {
            cards.clear();
        } else if let SessionEvent::CardBecameRegression { card_id, .. } = event
            && !cards.contains(card_id)
        {
            cards.push(card_id.clone());
        }
    }
    cards
}

fn card_draft(card: &SessionCard) -> StructuredCardDraft {
    StructuredCardDraft {
        code: Some(card.code.clone()),
        title: card.title.clone(),
        brief: card.brief.clone(),
        acceptance_criteria: None,
        tags: Vec::new(),
        depends_on_codes: Vec::new(),
        assigned_agent_name: None,
        group_name: None,
        folder_id: card.folder_id.clone(),
        group_id: None,
        size: Some(card.size),
        later: None,
    }
}

type RegressionRouting = Result<(Option<String>, Option<String>), (Option<String>, String)>;

/// Resolves `(owner_tag, resolved_folder)` for an Integration card turning into a Regression
/// card so the next round's per-card line can build it, or `Err((resolved_folder, sentence))`
/// when `resolve_fix_card_owner` finds no owner or the resolved owner is switched off.
fn resolve_regression_routing(
    session: &Session,
    card: &SessionCard,
    state: &SessionState,
    run_graph: &FlowGraph,
) -> RegressionRouting {
    let line = state.card_line();
    let related_ids = card.related_card_ids.as_deref().unwrap_or_default();
    let round_cards: Vec<SessionCard> = session
        .cards
        .iter()
        .filter(|c| {
            if related_ids.is_empty() {
                c.id != card.id
                    && !matches!(c.kind, Some(CardKind::Integration | CardKind::FollowUp))
            } else {
                related_ids.contains(&c.id)
            }
        })
        .cloned()
        .collect();
    let resolved_folder = card.folder_id.clone().or_else(|| {
        let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for (idx, c) in round_cards.iter().enumerate() {
            if let Some(fid) = c.folder_id.as_deref() {
                counts.entry(fid).or_insert((0, idx)).0 += 1;
            }
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.0.cmp(&b.1.0).then(b.1.1.cmp(&a.1.1)))
            .map(|(fid, _)| fid.to_owned())
    });
    let folder = resolved_folder.as_deref();
    let blocked = |why: String| Err((resolved_folder.clone(), why));
    if line.is_empty() {
        return blocked(format!(
            "No active per-card step can take regression card {}.",
            card.code
        ));
    }
    let compiled = session
        .launch_snapshot
        .as_ref()
        .and_then(|snap| TurnRoundFlowEngine.compile_config_to_graph(&snap.flow).ok())
        .unwrap_or_else(|| run_graph.clone());
    let active: BTreeSet<&NodeId> = run_graph.nodes.iter().map(|n| &n.id).collect();
    for turn in line.iter().filter(|t| !t.gates_cards()) {
        let step_id = &turn.step.id;
        let has_agent = run_graph.nodes.iter().any(|n| {
            matches!(n.kind, NodeKind::Agent { .. } | NodeKind::Harness { .. })
                && n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref()) == Some(step_id)
        });
        if !has_agent {
            return blocked(format!(
                "No active agent in step '{}' can take regression card {}.",
                turn.step.title, card.code
            ));
        }
        if !checks_owners(&compiled, step_id) {
            let owners = route_of(&compiled, step_id, None, folder);
            if !owners.is_empty() && !owners.iter().any(|o| active.contains(&o.node_id)) {
                return blocked(format!(
                    "No active agent in step '{}' can take regression card {}: {} is switched off.",
                    turn.step.title, card.code, owners[0].agent_name
                ));
            }
        }
    }
    let checked: Vec<StepId> = line
        .iter()
        .map(|t| t.step.id.clone())
        .filter(|id| checks_owners(&compiled, id))
        .collect();
    let mut owner_tag = None;
    if !checked.is_empty() {
        let Some(owner) = resolve_fix_card_owner(&compiled, &checked, folder, &round_cards) else {
            return blocked(format!(
                "No agent in the per-card steps can take regression card {}.",
                card.code
            ));
        };
        let tag = owner.tag.as_deref();
        for step_id in &checked {
            let targets = route_of(&compiled, step_id, tag, folder);
            let any_active = targets.iter().any(|t| active.contains(&t.node_id));
            let run_ok = !checks_owners(run_graph, step_id)
                || !route_of(run_graph, step_id, tag, folder).is_empty();
            if !active.contains(&owner.node_id) || !any_active || !run_ok {
                let who = targets
                    .first()
                    .map_or(owner.agent_name.as_str(), |t| &t.agent_name);
                return blocked(format!(
                    "No active agent can take regression card {}: {who} is switched off.",
                    card.code
                ));
            }
        }
        owner_tag = owner.tag;
    }
    Ok((owner_tag, resolved_folder))
}

fn add_tokens(total: &mut TokenUsage, used: TokenUsage) {
    total.input_tokens = total.input_tokens.saturating_add(used.input_tokens);
    total.output_tokens = total.output_tokens.saturating_add(used.output_tokens);
}

fn plan_card_evs(tid: &TurnId, before: &[SessionCard], after: &[SessionCard]) -> Vec<SessionEvent> {
    after
        .iter()
        .filter_map(|c| match before.iter().find(|b| b.id == c.id) {
            None => Some(SessionEvent::CardCreated {
                card_id: c.id.clone(),
                turn_id: tid.clone(),
                code: c.code.clone(),
                draft: card_draft(c),
            }),
            old => card_updated_ev(&c.id, old, after),
        })
        .collect()
}

fn mk_skip_ev(t: &SessionTurn, reason: String) -> SessionEvent {
    let step_id = (t.step_id.clone()).unwrap_or_else(|| StepId::new(t.id.as_str()));
    SessionEvent::TurnSkipped {
        turn_id: t.id.clone(),
        step_id,
        round: t.round,
        reason,
    }
}

fn card_updated_ev(
    id: &CardId,
    a: Option<&SessionCard>,
    cs: &[SessionCard],
) -> Option<SessionEvent> {
    let (serde_json::Value::Object(ma), serde_json::Value::Object(mb)) = (
        serde_json::to_value(a?).ok()?,
        serde_json::to_value(cs.iter().find(|c| &c.id == id)?).ok()?,
    ) else {
        return None;
    };
    let keys: BTreeSet<_> = ma.keys().chain(mb.keys()).collect();
    let changed_fields: Vec<_> = keys
        .into_iter()
        .filter(|k| k.as_str() != "updated_at_utc_ms" && ma.get(*k) != mb.get(*k))
        .cloned()
        .collect();
    (!changed_fields.is_empty()).then(|| SessionEvent::CardUpdated {
        card_id: id.clone(),
        changed_fields,
    })
}

fn asset_kind(mime: &str) -> AssetKind {
    match mime.split('/').next() {
        Some("text") => AssetKind::Text,
        Some("image") => AssetKind::Image,
        Some("video") => AssetKind::Video,
        _ => AssetKind::Binary,
    }
}

/// The note on a "Wait for me" gate closed because its step completed without it.
const WAIT_CLOSED: &str = "Closed: the step had nothing left to run this round";

/// A send back's note followed by the open comments' brief, either alone when the other is empty.
fn with_comments(note: String, brief: String) -> String {
    match (note.trim().is_empty(), brief.is_empty()) {
        (_, true) => note,
        (true, false) => brief,
        (false, false) => format!("{}\n\n{brief}", note.trim()),
    }
}

/// The fields `step` asks for of what the session was asked (`asked`) that it does not have.
fn asked_missing(step: &FlowTurnDef, asked: String) -> Vec<String> {
    missing_fields(step_input(step, FLOW_INPUT_SOURCE), &FlowValue::Text(asked))
}

/// One line per value a step asked fields of and did not get them all from: the field names
/// only, never a value. `asked` are those of what the session was asked; `handed` are by the
/// node and port that handed the value on (labelled by `graph`'s node).
fn missing_lines(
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

fn node_output_kind(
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

fn step_needs_agent_contracts(graph: &FlowGraph, step: Option<&FlowTurnDef>) -> bool {
    let Some(step) = step.filter(|s| s.output_kind.is_some()) else {
        return false;
    };
    let off =
        |n: &flow_contracts::FlowNode| node_is_disabled(n) || step.check_by.as_ref() == Some(&n.id);
    flow_engine::custom_turns::step_last_nodes(graph, &step.id, &off).len() > 1
}

fn ordered_step_last_nodes<'a>(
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

fn pick_step_output_snapshot<'a>(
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
async fn kept_step_files(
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
fn files_not_in(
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

fn keep_outputs(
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
fn promote_feedback_handoffs(graph: &mut FlowGraph) {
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
fn verdict_finding(value: Option<&FlowValue>) -> Option<String> {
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

const fn start_count(limit: Option<u32>, now: (u32, u32)) -> (u32, u32) {
    match limit {
        Some(limit) => (1, limit),
        None => now,
    }
}

/// The rejection a loop that ended not passed folds on the unit `key`.
fn not_passed(key: &UnitKey, ended: Option<&(u32, LoopOutcome)>) -> Option<EngineEvent> {
    matches!(ended, Some((_, LoopOutcome::NotPassed { .. }))).then(|| EngineEvent::VerdictGiven {
        key: key.clone(),
        approved: false,
    })
}

/// What a card's loop ended as, on the card: its rounds, whether its checks passed (none when
/// nothing checked it), the not-passed flag, and whether they passed in its first round.
fn loop_fields(card: &mut SessionCard, outcome: &LoopOutcome) {
    let (rounds, passed) = match outcome {
        LoopOutcome::Approved { rounds } => (*rounds, Some(true)),
        LoopOutcome::NotPassed { rounds, .. } => (*rounds, Some(false)),
        LoopOutcome::NoChecker => (0, None),
    };
    if rounds > 0 {
        card.iteration = rounds;
    }
    card.qa_passed = passed;
    card.qa_not_passed_flag = (passed == Some(false)).then_some(true);
    card.passed_qa_first_try = passed == Some(true) && rounds == 1;
}

/// Why a card's checks did not pass, in a person's words: the limit its loop reached.
fn not_passed_note(limit: u32, reason: Option<&BreakReason>) -> String {
    let said = "Its checker did not approve it";
    match reason {
        Some(BreakReason::MaxIterationsReached) => {
            format!("{said} within its round limit of {limit}")
        }
        Some(BreakReason::TimeoutReached) => format!("{said} before its time limit ran out"),
        Some(BreakReason::LoopTokenBudgetReached | BreakReason::RunTokenBudgetReached) => {
            format!("{said} before its token limit was reached")
        }
        Some(BreakReason::QuotaTriggered { .. }) => {
            format!("{said} before its CLI's usage quota ran low")
        }
        Some(BreakReason::DataConditionMet { .. }) | None => said.to_owned(),
    }
}

/// What a move of the run's answered: `Some(true)` moved, `Some(false)` refused, `None` when
/// the card is no longer in the store (removed outside the driver): nothing to move, never an
/// error that would stop the driver and cut the session's other runs.
fn moved_or_gone(
    moved: Result<Result<BoardColumn, MoveRefused>, DaemonError>,
) -> Result<Option<bool>, DaemonError> {
    match moved {
        Ok(moved) => Ok(Some(moved.is_ok())),
        Err(DaemonError::NotFound(_)) => Ok(None),
        Err(err) => Err(err),
    }
}

/// The next event of the store that starts a node of a watched per-card run; `None` when the
/// subscription lagged or closed (the caller reads the runs again from the store). Pending
/// while nothing is subscribed.
async fn next_round_event(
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

struct SessionQuestionRuns {
    pending_by_run: BTreeSet<(TurnId, Option<CardId>, RunId)>,
    pending_orphans: Vec<(TurnId, Option<CardId>, i64)>,
    run_starts: HashMap<RunId, i64>,
    ever_asked_runs: BTreeSet<RunId>,
}

impl SessionQuestionRuns {
    fn has_pending(&self, turn_id: &TurnId, card_id: Option<&CardId>, run_id: &RunId) -> bool {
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

    fn ever_asked(&self, run_id: &RunId) -> bool {
        self.ever_asked_runs.contains(run_id)
    }
}

async fn session_question_runs(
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

async fn run_pending_question_nodes(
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
           AND uq.answered_by IS NULL
           AND (
               i.run_id = ?2
               OR (i.id IS NULL AND r.id IS NOT NULL AND uq.asked_at_utc_ms >= r.started_at_ms)
           )
         ORDER BY uq.seq ASC",
    )
    .bind(sid.as_str())
    .bind(run_id.as_str())
    .bind(turn_id.as_str())
    .bind(card_id.map(CardId::as_str))
    .fetch_all(db.pool())
    .await?;
    // And the nodes of the run that wait for a picture they asked for.
    let pictures: Vec<String> = sqlx::query_scalar(
        "SELECT node_id FROM picture_requests
         WHERE session_id = ?1 AND run_id = ?2 AND turn_id = ?3
           AND ((?4 IS NULL AND card_id IS NULL) OR card_id = ?4) AND state = 'pending'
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
async fn handed_in_pictures(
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
async fn asking_run_snapshots(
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

/// Moves the unit's branch from the commit its run started at to the run's final snapshot with
/// a compare-and-swap (`--no-deref`). Several snapshots are combined in one commit whose first
/// parent is the snapshot of `last` (the node that gives the step's output). They are folded in
/// the order the run's `graph` runs their nodes: where one node is reachable from the other,
/// the later one's lines win a conflict; a conflict with a node that has no path to it names its
/// paths and fails the unit. A branch that moved meanwhile, is symbolic, would not move
/// forward, or is open in another checkout is left as it is and fails the unit. The card's
/// worktree then shows the new head, unless it holds uncommitted changes (they are kept); when
/// it does not, the note returned says so. The user's checkout is never touched. Runs under
/// the repository's lock, as every ref write of the app does.
async fn move_unit_branch(
    delivery: &GitDeliveryDriver,
    unit: &UnitBranch,
    details: &RunDetailsResponse,
    last: Option<&NodeId>,
    graph: &FlowGraph,
) -> Result<Moved, String> {
    let (repo, name, base) = (&unit.repo, &unit.name, unit.base.as_str());
    let _repo = (delivery.lock_repo(repo).await).map_err(|e| e.to_string())?;
    let folder = unit.extra.then_some(unit.folder_id.as_str());
    let mut snaps: Vec<&RunResultBranch> = (details.result_branches.iter().flatten())
        .filter(|b| b.folder_id.as_deref() == folder)
        .collect();
    snaps.sort_by_key(|b| Some(&b.node_id) != last);
    let mut parents: Vec<&RunResultBranch> = Vec::new();
    for snap in snaps {
        if !parents.iter().any(|p| p.commit == snap.commit) {
            parents.push(snap);
        }
    }
    let target = match parents[..] {
        [] => return Ok(Moved::default()),
        [one] => one.commit.clone(),
        [..] => {
            let order = RunOrder::of(graph);
            let mut fold = parents.clone();
            fold.sort_by_key(|b| order.rank(&b.node_id));
            let mut tree = String::new();
            for (at, snap) in fold.iter().enumerate() {
                if at == 0 {
                    tree.clone_from(&snap.commit);
                    continue;
                }
                tree = match merge_trees(repo, base, &tree, &snap.commit, false).await? {
                    Ok(merged) => merged,
                    Err(paths) => {
                        // Only the work of a node with no path to this one makes it a conflict.
                        let mut apart: Vec<String> = Vec::new();
                        for other in &fold[..at] {
                            if order.related(&other.node_id, &snap.node_id) {
                                continue;
                            }
                            let mut args = vec!["diff", "--name-only", base, &other.commit, "--"];
                            args.extend(paths.iter().map(String::as_str));
                            let touched = git_text(repo, &args).await?;
                            apart.extend(touched.lines().map(str::to_owned));
                        }
                        apart.sort();
                        apart.dedup();
                        let theirs = if apart.is_empty() {
                            merge_trees(repo, base, &tree, &snap.commit, true).await?
                        } else {
                            Err(apart)
                        };
                        theirs.map_err(|paths| {
                            format!(
                                "The run's snapshots conflict in {}, so its work was not put on {name}",
                                paths.join(", ")
                            )
                        })?
                    }
                };
            }
            let commits: Vec<&str> = parents.iter().map(|p| p.commit.as_str()).collect();
            let message = format!("Combine the work of the run on {name}");
            let made = delivery.commit_tree(repo, &tree, &commits, &message).await;
            made.map_err(|e| format!("The run's snapshots could not be combined: {e}"))?
        }
    };
    if target == base {
        return Ok(Moved::default());
    }
    // A move that changes no file (a checkpoint of a run that wrote nothing) is no change.
    let base_tree = git_text(repo, &["rev-parse", &format!("{base}^{{tree}}")]).await;
    let target_tree = git_text(repo, &["rev-parse", &format!("{target}^{{tree}}")]).await;
    let same = matches!((base_tree, target_tree), (Ok(a), Ok(b)) if a == b);
    if unit.worktree.is_some() && same {
        return Ok(Moved::default());
    }
    let full = format!("refs/heads/{name}");
    if git_text(repo, &["symbolic-ref", "-q", &full]).await.is_ok() {
        return Err(format!(
            "{name} is a symbolic ref; the run's work was not put on it"
        ));
    }
    if git_text(repo, &["merge-base", "--is-ancestor", base, &target])
        .await
        .is_err()
    {
        return Err(format!(
            "The run's work does not follow {name}, so it was not put on it"
        ));
    }
    let own = match &unit.worktree {
        Some(wt) => tokio::fs::canonicalize(wt).await.ok(),
        None => None,
    };
    let listed = git_text(repo, &["worktree", "list", "--porcelain"]).await?;
    for block in listed.split("\n\n") {
        let path = block.lines().find_map(|l| l.strip_prefix("worktree "));
        let open = block
            .lines()
            .any(|l| l.strip_prefix("branch ") == Some(full.as_str()));
        let path = path.map(PathBuf::from);
        let here = match &path {
            Some(p) => tokio::fs::canonicalize(p).await.ok(),
            None => None,
        };
        if open && (here.is_none() || here != own) {
            let at = path.unwrap_or_default();
            return Err(format!(
                "{name} is checked out at {}; the run's work was not put on it",
                at.display()
            ));
        }
    }
    // Read before the branch moves (after it, the checkout differs from its new head).
    let clean = match &own {
        Some(own) => clean_card_checkout(repo, own, &full).await,
        None => Err("it is not there".to_owned()),
    };
    let swap = ["update-ref", "--no-deref", &full, &target, base];
    git_text(repo, &swap).await.map_err(|e| {
        format!("{name} moved while the run worked, so its work ({target}) was not put on it: {e}")
    })?;
    let order = RunOrder::of(graph);
    let mut nodes: Vec<NodeId> = (parents.iter())
        .filter(|p| p.commit != base)
        .map(|p| p.node_id.clone())
        .collect();
    nodes.sort_by_key(|n| order.rank(n));
    let mut moved = Moved {
        note: None,
        head: (!same).then_some(target),
        nodes,
    };
    let Some(wt) = &unit.worktree else {
        return Ok(moved);
    };
    // Only a checkout proven to be this card's own, with nothing uncommitted, is reset: never
    // the user's files, nor edits someone made in it.
    let synced = match (&own, &clean) {
        (Some(own), Ok(true)) => {
            let reset = git_out(own, &["reset", "--hard", "--quiet"], Some(own)).await;
            matches!(reset, Ok((true, _, _)))
        }
        (Some(_) | None, Ok(_) | Err(_)) => false,
    };
    moved.note = match (synced, clean) {
        (true, _) => None,
        (false, Ok(false)) => Some(format!(
            "{name} holds the run's work, but its worktree {} has uncommitted changes, so it \
             was left as it is; commit or discard them there to see the run's work",
            wt.display()
        )),
        (false, Ok(true) | Err(_)) => Some(format!(
            "{name} holds the run's work, but its worktree {} still shows the earlier files",
            wt.display()
        )),
    };
    Ok(moved)
}

/// The Git evidence of a code step's unit once its run's work is on the unit branch: its
/// commits when the branch changed anything since the run started, and a clean tree when no
/// node of the step left changes uncommitted (its checkpoint committed none for it). A code
/// agent that cannot run a shell had its changes committed when it handed them in. A flow
/// step's `workspace` is no checkpoint but the head of its child's branch, the work the child
/// delivered from its own base (and checked at its handover): it is never read as leftovers.
async fn unit_git(
    delivery: &GitDeliveryDriver,
    unit: &UnitBranch,
    details: &RunDetailsResponse,
    (graph, in_step): (&FlowGraph, impl Fn(&NodeId) -> bool),
) -> Result<flow_contracts::GitEvidence, String> {
    let flow_step = |id: &NodeId| {
        (graph.nodes.iter()).any(|n| &n.id == id && matches!(n.kind, NodeKind::SubFlow { .. }))
    };
    let (repo, head) = (&unit.repo, format!("refs/heads/{}", unit.name));
    let changed = git_text(repo, &["diff", "--quiet", &unit.base, &head])
        .await
        .is_err();
    let range = format!("{}..{head}", unit.base);
    let count = git_text(repo, &["rev-list", "--count", &range]).await?;
    let mut tree_clean = true;
    let workspace = flow_contracts::PortId::from(flow_contracts::ports::HARNESS_OUT_WORKSPACE);
    // A flow step's head in every folder (its `commit_sha` here, its `folder_heads` elsewhere)
    // is its child's delivered work, never a checkpoint: only the other nodes are read.
    let checkpoints =
        (details.nodes.iter()).filter(|n| in_step(&n.node_id) && !flow_step(&n.node_id));
    for node in checkpoints {
        let Some(FlowValue::Workspace(snap)) = node.outputs.get(&workspace) else {
            continue;
        };
        // In another folder, the node's head there; one it left as it was is no checkpoint.
        let heads = snap.folder_heads.as_ref();
        let head = if unit.extra {
            (heads.and_then(|h| h.get(&unit.folder_id))).filter(|h| **h != unit.base)
        } else {
            Some(&snap.commit_sha)
        };
        if let Some(head) = head.filter(|h| !h.is_empty()) {
            let left = delivery.left_uncommitted(repo, head).await;
            tree_clean &= !left.map_err(|e| e.to_string())?;
        }
    }
    Ok(flow_contracts::GitEvidence {
        commits_after_start: if changed {
            count.parse().unwrap_or(0)
        } else {
            0
        },
        tree_clean,
    })
}

/// Whether `wt` is the checkout of `full_ref` in `repo` (see [`card_checkout`]) with nothing
/// uncommitted, untracked files included; an error when it is not that checkout.
async fn clean_card_checkout(repo: &Path, wt: &Path, full_ref: &str) -> Result<bool, String> {
    card_checkout(repo, wt, full_ref).await?;
    let status = ["status", "--porcelain", "--untracked-files=all"];
    match git_out(wt, &status, Some(wt)).await? {
        (true, out, _) => Ok(out.is_empty()),
        (false, _, err) => Err(err),
    }
}

/// Merges `theirs` into `ours` (trees or commits) over `base` without touching any checkout:
/// the merged tree, or the conflicting paths. With `prefer_theirs`, `theirs` wins conflicting
/// lines.
async fn merge_trees(
    repo: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
    prefer_theirs: bool,
) -> Result<Result<String, Vec<String>>, String> {
    let mut args = vec!["merge-tree", "--write-tree", "--name-only"];
    if prefer_theirs {
        args.extend(["-X", "theirs"]);
    }
    args.extend(["--merge-base", base, ours, theirs]);
    let (ok, out, err) = git_out(repo, &args, None).await?;
    let mut lines = out.lines();
    let tree = lines.next().unwrap_or_default().to_owned();
    if ok {
        return Ok(Ok(tree));
    }
    let paths: Vec<String> = lines
        .take_while(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    if paths.is_empty() {
        Err(format!("git merge-tree failed: {err}"))
    } else {
        Ok(Err(paths))
    }
}

/// The order a run's graph runs its nodes in: a topological order of its forward edges (a
/// loop's members in the order each round runs them), and which nodes reach which by any path.
struct RunOrder {
    rank: BTreeMap<NodeId, usize>,
    reaches: BTreeMap<NodeId, BTreeSet<NodeId>>,
}

impl RunOrder {
    fn of(graph: &FlowGraph) -> Self {
        let mut next: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::new();
        let mut incoming: BTreeMap<&NodeId, usize> =
            graph.nodes.iter().map(|n| (&n.id, 0)).collect();
        // Forward edges only: a LoopBack edge would make two members that run side by side
        // in one round look related (C, round N -> loop -> B, round N + 1), and their
        // conflicting lines would then be resolved silently instead of failing the card.
        for edge in &graph.edges {
            if edge.kind == flow_contracts::EdgeKind::Forward {
                next.entry(&edge.source_node)
                    .or_default()
                    .push(&edge.target_node);
                *incoming.entry(&edge.target_node).or_default() += 1;
            }
        }
        let mut rank = BTreeMap::new();
        let mut ready: Vec<&NodeId> = (graph.nodes.iter().map(|n| &n.id))
            .filter(|id| incoming.get(id) == Some(&0))
            .collect();
        while let Some(id) = ready.pop() {
            rank.insert(id.clone(), rank.len());
            let forward = graph
                .edges
                .iter()
                .filter(|e| &e.source_node == id && e.kind == flow_contracts::EdgeKind::Forward);
            for edge in forward {
                if let Some(left) = incoming.get_mut(&edge.target_node) {
                    *left = left.saturating_sub(1);
                    if *left == 0 {
                        ready.push(&edge.target_node);
                    }
                }
            }
        }
        let reaches = reach_sets(graph.nodes.iter().map(|n| &n.id), &next);
        Self { rank, reaches }
    }

    /// Where `node` comes in the run (a node on a cycle of forward edges comes last).
    fn rank(&self, node: &NodeId) -> usize {
        self.rank.get(node).copied().unwrap_or(usize::MAX)
    }

    /// Whether one of the two nodes reaches the other.
    fn related(&self, a: &NodeId, b: &NodeId) -> bool {
        let reach =
            |from: &NodeId, to: &NodeId| self.reaches.get(from).is_some_and(|r| r.contains(to));
        reach(a, b) || reach(b, a)
    }
}

/// Which nodes each node reaches through `next` (its forward edges), by any path.
fn reach_sets<'a>(
    nodes: impl Iterator<Item = &'a NodeId>,
    next: &BTreeMap<&'a NodeId, Vec<&'a NodeId>>,
) -> BTreeMap<NodeId, BTreeSet<NodeId>> {
    let mut reaches = BTreeMap::new();
    for node in nodes {
        let mut seen = BTreeSet::new();
        let mut todo = vec![node];
        while let Some(at) = todo.pop() {
            for to in next.get(at).into_iter().flatten() {
                if seen.insert((*to).clone()) {
                    todo.push(to);
                }
            }
        }
        reaches.insert(node.clone(), seen);
    }
    reaches
}

/// One finished card to merge into the session branch of one repository.
struct CardMerge {
    folder_id: String,
    repo: PathBuf,
    session_branch: String,
    code: String,
    title: String,
    agent: Option<String>,
    card_branch: String,
    /// Where `WorkspacePaths::card_worktree` puts the card's checkout in this repository.
    worktree: PathBuf,
    mode: CommitAuthorMode,
    /// The folder's asset paths: a new binary file outside them is refused; empty checks none.
    asset_paths: Vec<String>,
}

fn finding(message: String, path: Option<String>) -> OutputFinding {
    OutputFinding {
        severity: FindingSeverity::Error,
        message,
        path,
    }
}

/// Why a card could not be merged before going Done.
struct MergeRefusal {
    why: String,
    agents: bool,
    conflicts: Vec<(String, Vec<String>)>,
}

/// Plain-sentence brief for the builder after a first merge conflict, naming each session
/// branch to bring in and the conflicting files.
fn conflict_brief(conflicts: &[(String, Vec<String>)]) -> String {
    (conflicts.iter())
        .map(|(branch, files)| {
            if files.is_empty() {
                format!(
                    "Your branch could not be merged into {branch} because of a merge conflict. \
                     Bring {branch} into your branch, resolve the conflict, and commit the result."
                )
            } else {
                format!(
                    "Your branch could not be merged into {branch} because of conflicts in {}. \
                     Bring {branch} into your branch, resolve the conflicts in those files, and \
                     commit the result.",
                    files.join(", ")
                )
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One sentence explaining a second merge conflict that moved the card to Blocked, naming the
/// conflicting files and what the user can do next.
fn conflict_blocked_sentence(conflicts: &[(String, Vec<String>)]) -> String {
    let mut files = Vec::new();
    for (_, list) in conflicts {
        for file in list {
            if !files.contains(file) {
                files.push(file.clone());
            }
        }
    }
    if files.is_empty() {
        "The merge still conflicts: return the card to the Backlog, or try the merge again once \
         the branch is fixed."
            .to_owned()
    } else {
        format!(
            "The merge still conflicts in {}: return the card to the Backlog, or try the merge \
             again once the branch is fixed.",
            files.join(", ")
        )
    }
}

/// Why a card was not merged.
enum Refusal {
    /// Lines that conflict with the session branch: its agent's to fix once, then the user's.
    Conflict(Vec<String>),
    /// Files the clean-code patterns forbid: its agent's to fix.
    Agent(Vec<OutputFinding>),
    /// Anything its agent cannot fix (no Git identity, a session branch that is symbolic, open
    /// in a checkout or moved, a lost compare-and-swap, a Git error): the user's, in their words.
    User(String),
}

impl Refusal {
    fn why(&self, session_branch: &str) -> String {
        match self {
            Self::Conflict(files) => (files.iter())
                .map(|path| format!("{path} (conflicts with {session_branch})"))
                .collect::<Vec<_>>()
                .join("; "),
            Self::Agent(findings) => (findings.iter())
                .map(|f| match &f.path {
                    Some(path) => format!("{path} ({})", f.message),
                    None => f.message.clone(),
                })
                .collect::<Vec<_>>()
                .join("; "),
            Self::User(why) => why.clone(),
        }
    }

    fn into_findings(self, session_branch: &str) -> Option<Vec<OutputFinding>> {
        match self {
            Self::Conflict(files) => {
                let conflict = format!("conflicts with {session_branch}");
                Some(
                    files
                        .into_iter()
                        .map(|f| finding(conflict.clone(), Some(f)))
                        .collect(),
                )
            }
            Self::Agent(findings) => Some(findings),
            Self::User(_) => None,
        }
    }
}

/// Merges every card of `merges`, in order, into its session branch (`Merge <code>: <title>`
/// keeping the agent's commits, or `<code>: <title>` squashed, as the repository's own
/// identity), or none of them. First every card is checked (see [`precheck_card`]); anything
/// refused merges nothing anywhere. A merge that then fails (a lost compare-and-swap) stops
/// there and leaves the rest unmerged; it is never forced. Only once every merge is in are the
/// cards' worktrees removed; their branches stay. Returns the refused cards with why, notes on
/// worktrees kept, the commits made and what each merge tried gave.
type Commits = Vec<(PathBuf, String)>;
/// `(folder_id, merged_base_sha, merged_head_sha)` for one folder a card was merged in.
type MergedPair = (String, String, String);
/// What each merge tried gave: its commit, nothing to merge, or the files of a conflict,
/// and for `Merged` the `(merged_base_sha, merged_head_sha)` read before the Git merge.
type Outcomes<'a> = Vec<(&'a CardMerge, MergeOutcome, Option<(String, String)>)>;

/// Updates `card.folder_commits` with reviewed heads (`(folder_id, reviewed_sha)`) and merged
/// pairs (`(folder_id, merged_base_sha, merged_head_sha)`), keeping at most one entry per
/// folder and leaving untouched fields as they were.
fn record_folder_commits(
    card: &mut SessionCard,
    reviewed: &[(String, String)],
    merged: &[MergedPair],
) {
    if reviewed.is_empty() && merged.is_empty() {
        return;
    }
    let entries = card.folder_commits.get_or_insert_with(Vec::new);
    for (folder_id, sha) in reviewed {
        if let Some(entry) = entries.iter_mut().find(|e| &e.folder_id == folder_id) {
            entry.reviewed_sha = Some(sha.clone());
        } else {
            entries.push(CardFolderCommits {
                folder_id: folder_id.clone(),
                reviewed_sha: Some(sha.clone()),
                merged_base_sha: None,
                merged_head_sha: None,
            });
        }
    }
    for (folder_id, base, head) in merged {
        if let Some(entry) = entries.iter_mut().find(|e| &e.folder_id == folder_id) {
            entry.merged_base_sha = Some(base.clone());
            entry.merged_head_sha = Some(head.clone());
        } else {
            entries.push(CardFolderCommits {
                folder_id: folder_id.clone(),
                reviewed_sha: None,
                merged_base_sha: Some(base.clone()),
                merged_head_sha: Some(head.clone()),
            });
        }
    }
}

/// If `card_branch`'s head is an ancestor of `session_branch`, returns the first merge commit
/// on `session_branch` whose second parent is that head, together with the merge base of its
/// parents and the card head (`(merge_commit, merged_base_sha, merged_head_sha)`).
async fn find_card_merge_commit(
    repo: &Path,
    session_branch: &str,
    card_branch: &str,
) -> Option<(String, String, String)> {
    let card_ref = format!("refs/heads/{card_branch}^{{commit}}");
    let session_ref = format!("refs/heads/{session_branch}^{{commit}}");
    let card_head = git_text(repo, &["rev-parse", "--verify", "--quiet", &card_ref])
        .await
        .ok()?;
    let session_head = git_text(repo, &["rev-parse", "--verify", "--quiet", &session_ref])
        .await
        .ok()?;
    git_text(
        repo,
        &["merge-base", "--is-ancestor", &card_head, &session_head],
    )
    .await
    .ok()?;
    let range = format!("{card_head}..{session_head}");
    let listed = git_text(
        repo,
        &[
            "rev-list",
            "--merges",
            "--ancestry-path",
            "--reverse",
            "--parents",
            &range,
        ],
    )
    .await
    .ok()?;
    let (merge_commit, parent1) = listed.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let commit = parts.next()?;
        let p1 = parts.next()?;
        let p2 = parts.next()?;
        (p2 == card_head).then(|| (commit.to_owned(), p1.to_owned()))
    })?;
    let base = git_text(repo, &["merge-base", &parent1, &card_head])
        .await
        .ok()?;
    Some((merge_commit, base, card_head))
}

async fn merge_all_or_none<'a>(
    delivery: &GitDeliveryDriver,
    merges: &'a [CardMerge],
    patterns: &[String],
) -> (
    Vec<(&'a CardMerge, Refusal)>,
    Vec<String>,
    Commits,
    Outcomes<'a>,
) {
    let (mut refused, mut todo, mut outcomes) = (Vec::new(), Vec::new(), Vec::new());
    let mut probed: HashMap<PathBuf, String> = HashMap::new();
    // Each repository's session head as the checks saw it: every merge must start from there
    // (or from the merge before it), so a branch moved in between merges nothing more.
    let mut heads: HashMap<PathBuf, String> = HashMap::new();
    for m in merges {
        match precheck_card(delivery, m, patterns, &mut probed, &mut heads).await {
            Ok(true) => todo.push(m),
            Ok(false) => {}
            Err(refusal) => {
                if let Refusal::Conflict(files) = &refusal {
                    outcomes.push((
                        m,
                        MergeOutcome::Conflict {
                            files: files.clone(),
                        },
                        None,
                    ));
                }
                refused.push((m, refusal));
            }
        }
    }
    if !refused.is_empty() {
        return (refused, Vec::new(), Vec::new(), outcomes);
    }
    let mut merged: Vec<&CardMerge> = Vec::new();
    let mut commits = Vec::new();
    for m in todo {
        let (code, title) = (&m.code, &m.title);
        let message = match m.mode {
            CommitAuthorMode::KeepAgentName => format!("Merge {code}: {title}"),
            CommitAuthorMode::UseGitConfig => format!("{code}: {title}"),
        };
        let card_ref = format!("refs/heads/{}^{{commit}}", m.card_branch);
        let before = match (
            heads.get(&m.repo),
            git_text(&m.repo, &["rev-parse", "--verify", "--quiet", &card_ref]).await,
        ) {
            (Some(session_head), Ok(card_head)) => {
                git_text(&m.repo, &["merge-base", session_head, &card_head])
                    .await
                    .ok()
                    .map(|base| (base, card_head))
            }
            (Some(_), Err(_)) | (None, Ok(_) | Err(_)) => None,
        };
        let req = MergeCardRequest {
            repo: m.repo.clone(),
            session_branch: m.session_branch.clone(),
            card_branch: m.card_branch.clone(),
            message,
            author_mode: m.mode,
            agent_name: m.agent.clone(),
            expected_session_head: heads.get(&m.repo).cloned(),
        };
        let outcome = delivery.merge_card(&req).await;
        if let Ok(outcome) = &outcome {
            let pair = matches!(outcome, MergeOutcome::Merged { .. })
                .then_some(())
                .and(before);
            outcomes.push((m, outcome.clone(), pair));
        }
        let failed = match outcome {
            Ok(MergeOutcome::Merged { commit }) => {
                commits.push((m.repo.clone(), commit.clone()));
                heads.insert(m.repo.clone(), commit);
                merged.push(m);
                continue;
            }
            Ok(MergeOutcome::NothingToMerge) => continue,
            Ok(MergeOutcome::Conflict { files }) => Refusal::Conflict(files),
            Err(err) => Refusal::User(err.to_string()),
        };
        // The cards merged before this one stay merged (a branch only moves forward): say so.
        let notes = (merged.iter())
            .map(|done| {
                format!(
                    "{} is already in {} of {}",
                    done.code,
                    done.session_branch,
                    done.repo.display()
                )
            })
            .collect();
        return (vec![(m, failed)], notes, commits, outcomes);
    }
    let mut notes = Vec::new();
    for m in merges {
        let removed = remove_clean_card_worktree(delivery, &m.repo, &m.worktree, &m.card_branch);
        if let Err(why) = removed.await {
            let wt = m.worktree.display();
            notes.push(format!("{} kept its worktree {wt}: {why}", m.code));
        }
    }
    (Vec::new(), notes, commits, outcomes)
}

/// Checks, under the repository's lock, that a card can be merged without merging it: the
/// files its commits add against the clean-code patterns, a session branch that is not a
/// symbolic ref nor open in any checkout (the user's included), the repository's identity
/// (author and committer), the binary files the card adds against the folder's asset paths,
/// and a dry merge onto the session head with the cards before it in `probed` (each
/// repository's tree so far). `false` when the card's branch is not in this repository.
/// Forbidden files, stray binary files and conflicts are the agent's to fix; the rest is the
/// user's.
async fn precheck_card(
    delivery: &GitDeliveryDriver,
    m: &CardMerge,
    patterns: &[String],
    probed: &mut HashMap<PathBuf, String>,
    heads: &mut HashMap<PathBuf, String>,
) -> Result<bool, Refusal> {
    let repo = m.repo.as_path();
    let _repo = (delivery.lock_repo(repo).await).map_err(|e| Refusal::User(e.to_string()))?;
    let card_ref = format!("refs/heads/{}^{{commit}}", m.card_branch);
    let session_ref = format!("refs/heads/{}", m.session_branch);
    let Ok(card_head) = git_text(repo, &["rev-parse", "--verify", "--quiet", &card_ref]).await
    else {
        return Ok(false);
    };
    if git_text(repo, &["symbolic-ref", "-q", &session_ref])
        .await
        .is_ok()
    {
        return Err(Refusal::User(format!(
            "{} is a symbolic ref; make it a plain branch (or delete it) in {}",
            m.session_branch,
            repo.display()
        )));
    }
    let listed = git_text(repo, &["worktree", "list", "--porcelain"]).await;
    let open_at = (listed.map_err(Refusal::User)?.split("\n\n"))
        .filter(|b| {
            b.lines()
                .any(|l| l.strip_prefix("branch ") == Some(session_ref.as_str()))
        })
        .find_map(|b| {
            b.lines()
                .find_map(|l| l.strip_prefix("worktree "))
                .map(str::to_owned)
        });
    if let Some(at) = open_at {
        return Err(Refusal::User(format!(
            "{} is checked out at {at}; close that checkout or switch it to another branch",
            m.session_branch
        )));
    }
    // Read as the merge commits: through the driver's Git configuration, never the daemon's
    // identity variables.
    (delivery.require_identity(repo).await).map_err(|e| Refusal::User(e.to_string()))?;
    let head = format!("{session_ref}^{{commit}}");
    let session_head = git_text(repo, &["rev-parse", "--verify", &head]).await;
    let session_head = session_head.map_err(Refusal::User)?;
    // One head per repository for the whole check: a branch that moves meanwhile is refused.
    let seen = heads
        .entry(repo.to_path_buf())
        .or_insert_with(|| session_head.clone());
    if *seen != session_head {
        let moved = format!("{} moved while the cards were checked", m.session_branch);
        return Err(Refusal::User(moved));
    }
    let range = format!("{session_head}..{card_head}");
    let log = ["log", "--reverse", "--name-status", "-M", "-z", "--format="];
    let log = git_text(repo, &[&log[..], &[&range, "--"]].concat()).await;
    let check = evaluate_added_paths(&path_changes(&log.map_err(Refusal::User)?), patterns);
    let rejected = CodeOutputCheck.check_clean_code(&check).findings;
    if !rejected.is_empty() {
        return Err(Refusal::Agent(rejected));
    }
    // A new file Git marks binary (`-\t-\t<path>` in numstat) outside the folder's asset paths
    // is its agent's to move. Git reads the trees: no file is opened here.
    if !m.asset_paths.is_empty() {
        let card_side = format!("{session_head}...{card_head}");
        let numstat = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--numstat",
            "-z",
            "--diff-filter=A",
            &card_side,
            "--",
        ];
        let listed = git_text(repo, &numstat).await.map_err(Refusal::User)?;
        let binary: Vec<String> = (listed.split('\0'))
            .filter_map(|record| record.trim_start().strip_prefix("-\t-\t"))
            .map(str::to_owned)
            .collect();
        let stray = stray_asset_findings(&binary, &m.asset_paths);
        if !stray.is_empty() {
            return Err(Refusal::Agent(stray));
        }
    }
    let is_ancestor = |a: String, b: String| async move {
        git_text(repo, &["merge-base", "--is-ancestor", &a, &b])
            .await
            .is_ok()
    };
    let squashed = match m.mode {
        CommitAuthorMode::KeepAgentName => None,
        CommitAuthorMode::UseGitConfig => {
            let read = squashed_card_head(repo, &session_head, &m.card_branch).await;
            read.map_err(|e| Refusal::User(e.to_string()))?
        }
    };
    let merged = is_ancestor(card_head.clone(), session_head.clone()).await;
    if merged || squashed.as_deref() == Some(card_head.as_str()) {
        return Ok(true);
    }
    // As merge_card does: a squashed card merges from the head its last squash took.
    let base = match squashed {
        Some(from) if is_ancestor(from.clone(), card_head.clone()).await => from,
        Some(_) | None => {
            let base = git_text(repo, &["merge-base", &session_head, &card_head]).await;
            base.map_err(Refusal::User)?
        }
    };
    let ours = probed.get(repo).cloned().unwrap_or(session_head);
    match merge_trees(repo, &base, &ours, &card_head, false)
        .await
        .map_err(Refusal::User)?
    {
        Ok(tree) => {
            probed.insert(repo.to_path_buf(), tree);
            Ok(true)
        }
        Err(paths) => Err(Refusal::Conflict(paths)),
    }
}

/// Removes a card's worktree `wt` of `repo`, only when it is proven the checkout of the card
/// branch `branch` with nothing uncommitted (untracked files included); its branch stays. An
/// absent worktree is nothing to remove. `Err` says why it was kept.
pub(crate) async fn remove_clean_card_worktree(
    delivery: &GitDeliveryDriver,
    repo: &Path,
    wt: &Path,
    branch: &str,
) -> Result<(), String> {
    let Ok(wt) = tokio::fs::canonicalize(wt).await else {
        return Ok(());
    };
    let card_ref = format!("refs/heads/{branch}");
    if !clean_card_checkout(repo, &wt, &card_ref).await? {
        return Err("it has uncommitted changes".to_owned());
    }
    let checkout = CardWorktree {
        path: wt.clone(),
        branch: branch.to_owned(),
    };
    (delivery.remove_card_worktree(repo, &checkout).await).map_err(|e| e.to_string())
}

/// The changes of `git log --name-status -M -z` output, oldest first as given; a rename is the
/// removal of its old path and the addition of its new one. Fields are NUL-separated, so a path
/// is taken exactly as it is.
fn path_changes(log: &str) -> Vec<PathChange> {
    let mut fields = log.split('\0');
    let mut changes = Vec::new();
    while let Some(status) = fields.next() {
        let status = status.trim_start_matches('\n');
        let Some(kind) = status.chars().next() else {
            continue;
        };
        let Some(path) = fields.next().map(str::to_owned) else {
            break;
        };
        match kind {
            'R' | 'C' => {
                let Some(to) = fields.next().map(str::to_owned) else {
                    break;
                };
                if kind == 'R' {
                    changes.push(PathChange::Removed(path));
                }
                changes.push(PathChange::Added(to));
            }
            'A' => changes.push(PathChange::Added(path)),
            'D' => changes.push(PathChange::Removed(path)),
            _ => changes.push(PathChange::Modified(path)),
        }
    }
    changes
}

/// Removes the card worktrees a deleted session leaves: each checkout in
/// `.prometheon/worktrees/sessions/<session id>/<folder id>/` of a linked Git folder that is
/// proven the checkout of one of this session's card branches, with nothing uncommitted. Their
/// branches stay. A worktree with changes (or not proven) is kept, and logged; nothing outside
/// that session's folder is touched.
pub(crate) async fn remove_session_card_worktrees(
    store: &WorkspaceStore,
    runs: &RunManager,
    session: &Session,
) {
    let folders = load_probed_project_folders(store, session.project_id.as_ref(), 0).await;
    let folders = folders.unwrap_or_default();
    let delivery = runs.delivery_driver();
    let prefix = format!(
        "{APP_BRANCH_PREFIX}card-{}-",
        session_short_hash(&session.id)
    );
    let paths = store.paths();
    let probe = CardId::new("probe");
    let mut session_dir = None;
    for folder in folders.iter().filter(|f| f.is_git_repo == Some(true)) {
        let Some(dir) = paths.card_worktree(&session.id, &folder.id, &probe) else {
            continue;
        };
        let Some(dir) = dir.parent().map(Path::to_path_buf) else {
            continue;
        };
        let Some(this_session) = dir.parent().map(Path::to_path_buf) else {
            continue;
        };
        if !tokio::fs::try_exists(&dir).await.unwrap_or(false) {
            continue;
        }
        session_dir = Some(this_session.clone());
        // No level of the walk may be a link: it could lead to a checkout of the user's.
        let levels = [
            paths.worktrees.clone(),
            paths.worktrees.join("sessions"),
            this_session,
            dir.clone(),
        ];
        let mut linked = false;
        for level in &levels {
            linked |= is_link(level).await;
        }
        if linked {
            tracing::warn!(session = %session.id, "left the card worktrees of a deleted session: a link on their path");
            continue;
        }
        let Ok(real_dir) = tokio::fs::canonicalize(&dir).await else {
            continue;
        };
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let wt = entry.path();
            let inside = match tokio::fs::canonicalize(&wt).await {
                Ok(real) => real.parent() == Some(real_dir.as_path()),
                Err(_) => false,
            };
            if is_link(&wt).await || !inside {
                tracing::warn!(
                    session = %session.id,
                    entry = %wt.display(),
                    "left a link in the card worktrees of a deleted session"
                );
                continue;
            }
            let head = git_out(&wt, &["symbolic-ref", "--short", "HEAD"], Some(&wt)).await;
            let kept = match head {
                Ok((true, branch, _)) if branch.starts_with(&prefix) => {
                    remove_clean_card_worktree(&delivery, &folder.path, &wt, &branch).await
                }
                Ok(_) | Err(_) => Err("it is not a checkout of one of its card branches".into()),
            };
            if let Err(why) = kept {
                tracing::warn!(
                    session = %session.id,
                    worktree = %wt.display(),
                    why,
                    "kept a card worktree of a deleted session"
                );
            }
        }
        // Gone only when empty: a worktree kept stays where it is.
        let _ = tokio::fs::remove_dir(&dir).await;
    }
    if let Some(dir) = session_dir {
        let _ = tokio::fs::remove_dir(&dir).await;
    }
}

/// Whether `path` is a symbolic link itself (or cannot be read, so it is treated as one).
async fn is_link(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .map_or(true, |m| m.file_type().is_symlink())
}

/// Refuses unless `wt` (canonical) is a checkout of `repo`, at its own top level, with
/// `full_ref` open (flow-git-cas's own check).
async fn card_checkout(repo: &Path, wt: &Path, full_ref: &str) -> Result<(), String> {
    let branch = full_ref.strip_prefix("refs/heads/").unwrap_or(full_ref);
    (ensure_card_checkout(repo, wt, branch).await).map_err(|e| e.to_string())
}

/// Runs git in `dir` the one way the app's Git work runs it (flow-git-cas's runner: stdin
/// closed, no prompt, no `GIT_*` variable pointing elsewhere, bounded in time) and returns
/// whether it succeeded, its trimmed output and its error text. With `ceiling`, Git never
/// looks above that folder for a repository, so a checkout that lost its `.git` is never taken
/// for the one around it.
async fn git_out(
    dir: &Path,
    args: &[&str],
    ceiling: Option<&Path>,
) -> Result<(bool, String, String), String> {
    let out = git_raw_below(dir, args, ceiling.and_then(Path::parent)).await;
    let out = out.map_err(|e| e.to_string())?;
    Ok((out.code == Some(0), out.stdout, out.stderr))
}

/// [`git_out`] with no ceiling: its output, or why it failed.
/// A cut run picked up again goes on from its branches: a completed node's workspace whose
/// commit the unit's branch base already holds starts at that base, and so does each other
/// folder's head at its own folder's base, so the run never goes back behind what was handed on.
async fn follow_branch_bases(
    cp: &mut flow_engine::coordinator::RunCheckpoint,
    main: Option<&UnitBranch>,
    others: &[UnitBranch],
) {
    let ws_port = PortId::from(flow_contracts::ports::HARNESS_OUT_WORKSPACE);
    for snap in cp.completed.values_mut() {
        let Some(FlowValue::Workspace(ws)) = snap.outputs.get_mut(&ws_port) else {
            continue;
        };
        if let Some(b) = main
            && behind_base(&b.repo, &ws.commit_sha, &b.base).await
        {
            ws.commit_sha.clone_from(&b.base);
        }
        for (folder, head) in ws.folder_heads.iter_mut().flatten() {
            let Some(b) = others.iter().find(|b| &b.folder_id == folder) else {
                continue;
            };
            if behind_base(&b.repo, head, &b.base).await {
                head.clone_from(&b.base);
            }
        }
    }
}

/// Whether `head` is an earlier commit of `base` in `repo`.
async fn behind_base(repo: &Path, head: &str, base: &str) -> bool {
    let args = ["merge-base", "--is-ancestor", head, base];
    !head.is_empty() && head != base && git_text(repo, &args).await.is_ok()
}

pub(crate) async fn git_text(dir: &Path, args: &[&str]) -> Result<String, String> {
    match git_out(dir, args, None).await? {
        (true, out, _) => Ok(out),
        (false, _, err) => Err(err),
    }
}

/// The plainest contract of a step's declared output kind (`OutputKind::Text` is `text`).
pub(crate) fn contract_for(kind: OutputKind) -> OutputContract {
    let tag = format!("{kind:?}").to_lowercase();
    let plain = serde_json::json!({"kind": tag, "expected_files": [], "accepted_mimes": []});
    serde_json::from_value(plain).unwrap_or(OutputContract::Any)
}

/// Why a card waiting on `code` is Blocked: its prerequisite, named with its `title` when a
/// card of the board has that code, can no longer be finished, or is not on the board.
fn waiting_comment(code: &str, title: Option<&str>) -> String {
    let then = "it stays Blocked until you return it to the Backlog.";
    match title {
        Some(title) => format!(
            "It waits for {code} '{title}', which can no longer be finished in this round; {then}"
        ),
        None => format!("It waits for {code}, which is not on the board; {then}"),
    }
}

/// Where `run_id`'s loop already left `card_id` in the store: the round reached and whether
/// that round's checker already moved the card (`Checking`). A run with no loop move logged
/// yet starts from round 1 unchecked (or the stored round of an Integration card, which never
/// moves on loop rounds).
fn stored_round(
    log: &[SessionEvent],
    cards: &[SessionCard],
    card_id: &CardId,
    run_id: &RunId,
) -> (u32, bool) {
    let Some(started) = log
        .iter()
        .rposition(|e| matches!(e, SessionEvent::StepRunStarted { run_id: r, .. } if r == run_id))
    else {
        return (1, false);
    };
    let after = log.get(started + 1..).unwrap_or_default();
    let mut findings = 0_u32;
    let mut last = None;
    for event in after {
        if let SessionEvent::CardMoved {
            card_id: id,
            reason: Some(reason @ (CardMoveReason::Checking | CardMoveReason::FindingsReturned)),
            ..
        } = event
            && id == card_id
        {
            if *reason == CardMoveReason::FindingsReturned {
                findings = findings.saturating_add(1);
            }
            last = Some(*reason);
        }
    }
    let card = cards.iter().find(|c| &c.id == card_id);
    if let Some(last) = last {
        let round = 1_u32.saturating_add(findings);
        (round, last == CardMoveReason::Checking)
    } else if card.is_some_and(|c| c.kind == Some(CardKind::Integration)) {
        (card.map_or(1, |c| c.iteration.max(1)), false)
    } else {
        (1, false)
    }
}

/// Normalizes a follow-up card's dedup key so case/spacing drift across rounds does not add a
/// duplicate card while preserving the original trimmed title on creation.
fn normalize_follow_up_key(title: &str, folder_id: Option<&str>) -> (String, Option<String>) {
    let normalized_title = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let normalized_folder = folder_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (normalized_title, normalized_folder)
}

/// The one plain sentence a failed card's move carries: `unrouted` when no agent of its step
/// takes it any more, `ran` how its run itself ended (`None` when it never ran), `saved` whether
/// the work of a run that succeeded reached its branch.
fn failed_sentence(unrouted: bool, ran: Option<RunStatus>, saved: bool) -> &'static str {
    let succeeded = ran == Some(RunStatus::Succeeded);
    if unrouted {
        "No agent of its step takes this card any more."
    } else if succeeded && !saved {
        "Its work could not be saved to its branch."
    } else if succeeded {
        "Its output did not pass the check."
    } else if ran == Some(RunStatus::Cancelled) {
        "Its run was cancelled."
    } else {
        "Its agent's run ended with an error."
    }
}

#[cfg(test)]
mod card_write_tests {
    use super::*;

    /// Each way a run can end gives its own sentence; a card no agent takes says so first.
    #[test]
    fn a_failed_card_says_in_one_sentence_how_its_run_ended() {
        let ok = Some(RunStatus::Succeeded);
        let cases = [
            (
                true,
                ok,
                true,
                "No agent of its step takes this card any more.",
            ),
            (
                false,
                ok,
                false,
                "Its work could not be saved to its branch.",
            ),
            (false, ok, true, "Its output did not pass the check."),
            (
                false,
                Some(RunStatus::Cancelled),
                false,
                "Its run was cancelled.",
            ),
            (
                false,
                Some(RunStatus::Failed),
                true,
                "Its agent's run ended with an error.",
            ),
            (false, None, false, "Its agent's run ended with an error."),
        ];
        for (unrouted, ran, saved, want) in cases {
            assert_eq!(
                failed_sentence(unrouted, ran, saved),
                want,
                "{ran:?} {saved}"
            );
        }
    }

    /// The prerequisite is named with its title, or said to be off the board.
    #[test]
    fn a_blocked_waiting_card_names_its_prerequisite() {
        let then = "it stays Blocked until you return it to the Backlog.";
        let cases = [
            (
                Some("Login"),
                format!(
                    "It waits for C-1 'Login', which can no longer be finished in this round; {then}"
                ),
            ),
            (
                None,
                format!("It waits for C-1, which is not on the board; {then}"),
            ),
        ];
        for (title, want) in cases {
            assert_eq!(waiting_comment("C-1", title), want);
        }
    }

    /// A failed unit whose card was removed from the store meanwhile moves nothing and lets
    /// the driver go on; any other error still stops it.
    #[test]
    fn a_card_gone_from_the_store_is_nothing_to_move() {
        let refused = MoveRefused::AlreadyThere(BoardColumn::Blocked);
        let gone = DaemonError::NotFound("Card 'c1'".to_owned());
        let cases = [
            (Ok(Ok(BoardColumn::InProgress)), Some(Some(true))),
            (Ok(Err(refused)), Some(Some(false))),
            (Err(gone), Some(None)),
            (Err(DaemonError::Internal("disk".to_owned())), None),
        ];
        for (moved, want) in cases {
            assert_eq!(moved_or_gone(moved).ok(), want);
        }
    }

    /// A unit's start counts round 1 of its loop; a step with no loop leaves the count.
    #[test]
    fn a_start_counts_rounds_only_for_a_step_with_a_loop() {
        for (limit, now, want) in [(Some(3), (2, 3), (1, 3)), (None, (2, 3), (2, 3))] {
            assert_eq!(start_count(limit, now), want, "{limit:?}");
        }
    }

    /// A re-awaited run resumes watching from the last loop round and checker move logged
    /// since its `StepRunStarted`, ignoring earlier runs of the same card.
    #[test]
    fn stored_round_reads_the_last_logged_round_of_that_run() -> Result<(), String> {
        use CardMoveReason::{Checking, FindingsReturned, Started};
        let (cid, t, old, run) = (
            CardId::new("crd_b"),
            TurnId::new("trn_3"),
            RunId::new("run_1"),
            RunId::new("run_2"),
        );
        let started = |r: &RunId| SessionEvent::StepRunStarted {
            turn_id: t.clone(),
            run_id: r.clone(),
        };
        let mv = |reason| SessionEvent::CardMoved {
            card_id: cid.clone(),
            from: BoardColumn::InProgress,
            to: BoardColumn::ToTest,
            by: Actor::System,
            previous_branch_head: None,
            reason: Some(reason),
            comment: None,
        };
        let card = |iteration: u32, kind: Option<CardKind>| -> Result<SessionCard, String> {
            serde_json::from_value(serde_json::json!({
                "id": "crd_b", "session_id": "ses_1", "code": "B", "title": "B",
                "brief": "", "column": "InProgress", "group_name": null, "tags": [],
                "depends_on_codes": [], "author_name": "u", "round": 1,
                "iteration": iteration, "max_iterations": 3, "size": "M",
                "branch_name": null, "commits_count": 0, "passed_qa_first_try": false,
                "sent_back_count": 0, "total_tokens": 0, "updated_at_utc_ms": 0, "kind": kind,
            }))
            .map_err(|e| e.to_string())
        };
        let cases = [
            (vec![], 1, None, (1, false)),
            (
                vec![
                    started(&old),
                    mv(Checking),
                    mv(FindingsReturned),
                    started(&run),
                    mv(Started),
                ],
                1,
                None,
                (1, false),
            ),
            (vec![started(&run), mv(Checking)], 1, None, (1, true)),
            (vec![started(&run), mv(Checking)], 3, None, (1, true)),
            (
                vec![started(&run), mv(Checking), mv(FindingsReturned)],
                2,
                None,
                (2, false),
            ),
            (
                vec![
                    started(&run),
                    mv(Checking),
                    mv(FindingsReturned),
                    mv(Checking),
                ],
                2,
                None,
                (2, true),
            ),
            (
                vec![started(&run)],
                2,
                Some(CardKind::Integration),
                (2, false),
            ),
        ];
        for (log, iter, kind, want) in cases {
            let cards = [card(iter, kind)?];
            assert_eq!(
                stored_round(&log, &cards, &cid, &run),
                want,
                "{iter} {kind:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn normalize_follow_up_key_folds_case_and_whitespace() {
        assert_eq!(
            super::normalize_follow_up_key("  Tighten\t  CORS  ", Some("  fld_api ")),
            super::normalize_follow_up_key("tighten cors", Some("fld_api"))
        );
        assert_eq!(
            super::normalize_follow_up_key("Audit logs", Some("   ")),
            ("audit logs".to_owned(), None)
        );
    }
}

#[cfg(test)]
mod run_order_tests {
    use std::collections::{BTreeMap, BTreeSet};

    use flow_contracts::NodeId;

    use super::reach_sets;

    /// Inside a loop LC -> {B, C} (side by side, LoopBack C -> LC), B and C are not related:
    /// only forward edges count, so their conflicting lines fail the card.
    #[test]
    fn members_side_by_side_in_a_loop_are_not_related() {
        let [lc, b, c] = ["lc", "b", "c"].map(NodeId::new);
        let next: BTreeMap<&NodeId, Vec<&NodeId>> = BTreeMap::from([(&lc, vec![&b, &c])]);
        let reaches = reach_sets([&lc, &b, &c].into_iter(), &next);
        let of = |n: &NodeId| reaches.get(n).cloned().unwrap_or_default();
        assert_eq!(of(&lc), BTreeSet::from([b.clone(), c.clone()]));
        assert!(of(&b).is_empty() && of(&c).is_empty(), "{reaches:?}");
    }
}

#[cfg(test)]
mod slot_tests {
    use std::{sync::Arc, time::Duration};

    use flow_contracts::{SessionCommand, SessionId};
    use tokio::sync::oneshot;

    use super::{
        Ask, AskQueue, DRIVER_STOPPED, SessionDrivers, Slot, TIMED_OUT_QUEUED, TIMED_OUT_TAKEN,
        timed_out,
    };

    /// A route that stops waiting takes back its commands still queued: the 504 says nothing
    /// was done. Once the driver took them it says they may still finish.
    #[test]
    fn a_timed_out_ask_is_taken_back_unless_the_driver_took_it() {
        let queue = AskQueue::default();
        let tidy = || SessionCommand::TidyBranches {
            folder_id: "fld_1".to_owned(),
        };
        let mut answers = Vec::new();
        for id in [1, 2] {
            let (reply, answer) = oneshot::channel();
            queue.lock().push(Ask {
                id,
                command: tidy(),
                reply,
            });
            answers.push(answer);
        }
        let queued = timed_out(&queue, &[1]);
        assert_eq!(
            (queued.0.status, queued.0.detail.as_str()),
            (504, TIMED_OUT_QUEUED)
        );
        let left: Vec<u64> = queue.lock().iter().map(|a| a.id).collect();
        assert_eq!(left, vec![2]);
        let taken = queue.take();
        let late = timed_out(&queue, &[2]);
        assert_eq!(late.0.detail, TIMED_OUT_TAKEN);
        // The route stopped waiting: the driver sees its reply closed and does nothing for it.
        drop(answers);
        assert!(taken.iter().all(|a| a.reply.is_closed()));
    }

    /// A driver task that ends without answering (it panicked) answers every route still
    /// waiting with "try again", and its idle queue goes.
    #[tokio::test]
    async fn a_dropped_slot_answers_its_waiting_asks() {
        let drivers = SessionDrivers::default();
        let sid = SessionId::new("ses_1");
        let queue = drivers.queue(&sid);
        let (reply, answer) = oneshot::channel();
        let command = SessionCommand::TidyBranches {
            folder_id: "fld_1".to_owned(),
        };
        queue.lock().push(Ask {
            id: 0,
            command,
            reply,
        });
        drivers.lock().insert(sid.clone(), false);
        let slot = Slot {
            drivers: drivers.clone(),
            sid: Some(sid.clone()),
            asks: Arc::clone(&queue),
        };
        drop(queue);
        drop(slot);
        let answered = tokio::time::timeout(Duration::from_secs(5), answer).await;
        let answered = answered.map(|a| a.map(|a| a.err()).ok().flatten());
        assert_eq!(answered.ok(), Some(Some(DRIVER_STOPPED.to_owned())));
        assert!(!drivers.driving(&sid));
        let asks = drivers.asks.lock().map(|a| a.contains_key(&sid));
        assert_eq!(asks.ok(), Some(false));
    }
}

/// Whether the node `n` can be held by a plan limit: it works in a step of `remaining` and is
/// not off this round's team (`off_round`), so it runs this round.
fn limit_counts(n: &flow_contracts::FlowNode, remaining: &[&StepId], off_round: &[NodeId]) -> bool {
    let step = n.ui_meta.as_ref().and_then(|m| m.turn_id.as_ref());
    step.is_some_and(|id| remaining.contains(&id)) && !off_round.contains(&n.id)
}

#[cfg(test)]
mod limit_tests {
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
                blake3_hash: flow_contracts::Blake3Hash::new(String::new()),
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

#[cfg(test)]
mod merge_tests {
    use std::path::Path;

    use flow_contracts::{CommitAuthorMode, FlowGraph, RunDetailsResponse};
    use flow_git_cas::{GitDeliveryDriver, SharedRepoLocks};

    use super::{
        CardMerge, Refusal, UnitBranch, follow_branch_bases, merge_all_or_none, move_unit_branch,
        unit_git,
    };

    type Res = Result<(), Box<dyn std::error::Error>>;

    /// Git with no global or system config.
    fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .output()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let err = String::from_utf8_lossy(&out.stderr);
        out.status
            .success()
            .then_some(text)
            .ok_or_else(|| format!("git {args:?}: {err}").into())
    }

    /// Runs the test `name` again in a child process whose Git sees no global or system config
    /// and no identity from the environment (the driver's Git inherits the environment);
    /// `true` inside that child.
    fn isolated(name: &str) -> Result<bool, Box<dyn std::error::Error>> {
        if std::env::var_os("PROMETHEON_TEST_ISOLATED_GIT").is_some() {
            return Ok(true);
        }
        let home = tempfile::TempDir::new()?;
        let mut child = std::process::Command::new(std::env::current_exe()?);
        child.args([name, "--exact", "--test-threads=1"]);
        child.env("PROMETHEON_TEST_ISOLATED_GIT", "1");
        for (key, value) in [
            ("HOME", home.path().as_os_str()),
            ("XDG_CONFIG_HOME", home.path().as_os_str()),
        ] {
            child.env(key, value);
        }
        child
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        for key in [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "EMAIL",
        ] {
            child.env_remove(key);
        }
        let out = child.stdin(std::process::Stdio::null()).output()?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("1 passed"), "{text}");
        Ok(false)
    }

    /// A cut run picked up again starts every folder at its branch's base when that base holds
    /// the head the cut run left there, not only the workspace's own; a head the base does not
    /// hold, or a folder with no branch, is left as it was.
    #[tokio::test]
    async fn a_cut_run_picks_every_folder_up_at_its_branch_base() -> Res {
        use std::collections::BTreeMap;

        use flow_contracts::{
            FlowValue, GitSnapshot, NodeExecutionSnapshot, NodeId, NodeRunStatus, PortId, ports,
        };

        let tmp = tempfile::TempDir::new()?;
        let root = std::fs::canonicalize(tmp.path())?;
        let mut commits = Vec::new();
        for name in ["main", "site"] {
            let repo = root.join(name);
            std::fs::create_dir_all(&repo)?;
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "T"],
                &["config", "user.email", "t@example.invalid"],
                &["commit", "-q", "--allow-empty", "-m", "one"],
            ] {
                git(&repo, args)?;
            }
            let first = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["commit", "-q", "--allow-empty", "-m", "two"])?;
            commits.push((repo.clone(), first, git(&repo, &["rev-parse", "HEAD"])?));
        }
        let [
            (main_repo, main_first, main_base),
            (site_repo, site_first, site_base),
        ] = <[_; 2]>::try_from(commits).map_err(|_| "two repositories")?;
        let branch = |repo: &Path, folder: &str, base: &str| UnitBranch {
            repo: repo.to_path_buf(),
            name: "prometheon/session-t".to_owned(),
            base: base.to_owned(),
            worktree: None,
            folder_id: folder.to_owned(),
            extra: folder != "f_main",
        };
        let main = branch(&main_repo, "f_main", &main_base);
        let others = [branch(&site_repo, "f_site", &site_base)];
        let heads = BTreeMap::from([
            ("f_site".to_owned(), site_first.clone()),
            ("f_gone".to_owned(), site_first.clone()),
        ]);
        let ws_port = PortId::from(ports::HARNESS_OUT_WORKSPACE);
        let workspace = GitSnapshot {
            repo_root: main_repo.clone(),
            commit_sha: main_first,
            hidden_ref: String::new(),
            diff_asset: None,
            folder_heads: Some(heads),
        };
        let done = NodeExecutionSnapshot {
            node_id: NodeId::new("dev"),
            status: NodeRunStatus::Succeeded,
            iteration: 1,
            token_usage: Default::default(),
            quota_status: Default::default(),
            break_reason: None,
            outputs: BTreeMap::from([(ws_port.clone(), FlowValue::Workspace(workspace))]),
            log_asset: None,
            error: None,
            composed_prompt: None,
        };
        let mut cp = flow_engine::coordinator::RunCheckpoint::default();
        cp.completed.insert(NodeId::new("dev"), done);
        follow_branch_bases(&mut cp, Some(&main), &others).await;
        let workspace_of = |s: &NodeExecutionSnapshot| {
            if let Some(FlowValue::Workspace(ws)) = s.outputs.get(&ws_port) {
                Some(ws.clone())
            } else {
                None
            }
        };
        let ws = cp.completed.values().find_map(workspace_of);
        let ws = ws.ok_or("the workspace output")?;
        let heads = ws.folder_heads.unwrap_or_default();
        assert_eq!(
            (
                ws.commit_sha.as_str(),
                heads.get("f_site"),
                heads.get("f_gone")
            ),
            (main_base.as_str(), Some(&site_base), Some(&site_first))
        );
        // A base that does not hold the head (here: the head is newer) leaves it.
        let older = [branch(&site_repo, "f_site", &site_first)];
        let mut again = flow_engine::coordinator::RunCheckpoint::default();
        let mut snap = cp.completed.remove(&NodeId::new("dev")).ok_or("dev")?;
        if let Some(FlowValue::Workspace(ws)) = snap.outputs.get_mut(&ws_port) {
            ws.folder_heads = Some(BTreeMap::from([("f_site".to_owned(), site_base.clone())]));
        }
        again.completed.insert(NodeId::new("dev"), snap);
        follow_branch_bases(&mut again, None, &older).await;
        let kept = again.completed.values().find_map(workspace_of);
        let kept = kept.and_then(|ws| ws.folder_heads);
        assert_eq!(kept.unwrap_or_default().get("f_site"), Some(&site_base));
        Ok(())
    }

    /// Two cards finish together and the second is refused (a forbidden file, or a conflict
    /// with the first): neither is merged and the session branch does not move.
    #[tokio::test]
    async fn when_one_card_is_refused_no_card_is_merged() -> Res {
        let name = "session_driver::merge_tests::when_one_card_is_refused_no_card_is_merged";
        if !isolated(name)? {
            return Ok(());
        }
        // (file card B adds, its contents, the path its refusal names)
        let cases = [
            ("agent-notes.md", "b", "agent-notes.md"),
            ("a.txt", "b", "a.txt"),
        ];
        for (file, body, named) in cases {
            let tmp = tempfile::TempDir::new()?;
            let repo = std::fs::canonicalize(tmp.path())?;
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "T"],
                &["config", "user.email", "t@example.invalid"],
                &["commit", "-q", "--allow-empty", "-m", "base"],
                &["branch", "prometheon/session-t"],
            ] {
                git(&repo, args)?;
            }
            let session = git(&repo, &["rev-parse", "prometheon/session-t"])?;
            for (card, file, body) in [("A", "a.txt", "a"), ("B", file, body)] {
                let branch = format!("prometheon/card-t-{card}");
                git(&repo, &["switch", "-q", "-c", &branch, "main"])?;
                std::fs::write(repo.join(file), body)?;
                git(&repo, &["add", "-A"])?;
                git(&repo, &["commit", "-q", "-m", card])?;
            }
            git(&repo, &["switch", "-q", "main"])?;
            let merge = |code: &str| CardMerge {
                folder_id: "f1".to_owned(),
                repo: repo.clone(),
                session_branch: "prometheon/session-t".to_owned(),
                code: code.to_owned(),
                title: code.to_owned(),
                agent: None,
                card_branch: format!("prometheon/card-t-{code}"),
                worktree: repo.join("none"),
                mode: CommitAuthorMode::KeepAgentName,
                asset_paths: Vec::new(),
            };
            let merges = [merge("A"), merge("B")];
            let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
            let patterns = ["*notes*.md".to_owned()];
            let (refused, _, _, _) = merge_all_or_none(&driver, &merges, &patterns).await;
            let refused: Vec<_> = (refused.iter())
                .map(|(m, refusal)| {
                    let paths = match refusal {
                        Refusal::Conflict(files) => files.iter().map(String::as_str).collect(),
                        Refusal::Agent(f) => f.iter().filter_map(|f| f.path.as_deref()).collect(),
                        Refusal::User(why) => vec![why.as_str()],
                    };
                    (m.code.as_str(), paths)
                })
                .collect();
            assert_eq!(refused, [("B", vec![named])], "{file}");
            assert_eq!(
                git(&repo, &["rev-parse", "prometheon/session-t"])?,
                session,
                "{file}"
            );
        }
        Ok(())
    }

    /// The run's work moves a card's branch; its worktree then shows it, unless the worktree
    /// had uncommitted changes: those stay as they were, and the note names the folder.
    #[tokio::test]
    async fn a_card_worktree_with_changes_is_never_reset() -> Res {
        let name = "session_driver::merge_tests::a_card_worktree_with_changes_is_never_reset";
        if !isolated(name)? {
            return Ok(());
        }
        for dirty in [true, false] {
            let tmp = tempfile::TempDir::new()?;
            let repo = std::fs::canonicalize(tmp.path())?.join("repo");
            std::fs::create_dir_all(&repo)?;
            let card = "prometheon/card-t-A";
            std::fs::write(repo.join("a.txt"), "base\n")?;
            for args in [
                &["init", "-q", "-b", "main"][..],
                &["config", "user.name", "T"],
                &["config", "user.email", "t@example.invalid"],
                &["add", "a.txt"],
                &["commit", "-q", "-m", "base"],
                &["branch", card],
                &["switch", "-q", "-c", "snap", card],
            ] {
                git(&repo, args)?;
            }
            std::fs::write(repo.join("new.txt"), "work\n")?;
            git(&repo, &["add", "new.txt"])?;
            git(&repo, &["commit", "-q", "-m", "snapshot"])?;
            let snap = git(&repo, &["rev-parse", "HEAD"])?;
            git(&repo, &["switch", "-q", "main"])?;
            git(&repo, &["branch", "-D", "snap"])?;
            let base = git(&repo, &["rev-parse", card])?;
            let wt = repo.parent().ok_or("no parent")?.join("wt");
            let wt_path = wt.to_str().ok_or("path")?;
            git(&repo, &["worktree", "add", "-q", wt_path, card])?;
            if dirty {
                // An edit of a tracked file, which a reset would throw away.
                std::fs::write(wt.join("a.txt"), "edit\n")?;
            }
            let details: RunDetailsResponse = serde_json::from_value(serde_json::json!({
                "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded", "started_at_ms": 0,
                    "finished_at_ms": null, "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                "nodes": [],
                "result_branches": [{"node_id": "n", "branch": "x", "commit": snap}],
            }))?;
            let graph: FlowGraph = serde_json::from_value(serde_json::json!({
                "id": "g", "name": "g", "description": "", "nodes": [], "edges": []
            }))?;
            let unit = UnitBranch {
                repo: repo.clone(),
                name: card.to_owned(),
                base,
                worktree: Some(wt.clone()),
                folder_id: "fld".to_owned(),
                extra: false,
            };
            let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
            let note = (move_unit_branch(&driver, &unit, &details, None, &graph).await?).note;
            assert_eq!(git(&repo, &["rev-parse", card])?, snap, "{dirty}");
            if dirty {
                let note = note.unwrap_or_default();
                assert!(note.contains("uncommitted changes"), "{note}");
                assert!(note.contains(&wt.display().to_string()), "{note}");
                assert_eq!(std::fs::read_to_string(wt.join("a.txt"))?, "edit\n");
                assert!(!wt.join("new.txt").exists());
            } else {
                assert_eq!(note, None);
                assert_eq!(std::fs::read_to_string(wt.join("new.txt"))?, "work\n");
            }
        }
        Ok(())
    }

    /// A flow step's head (the child's delivered commit, its tree unlike its parent's) is the
    /// step's work, never changes left uncommitted, in the workspace's folder (`commit_sha`) and
    /// in another folder (its `folder_heads`); the same commit as an agent's checkpoint is.
    #[tokio::test]
    async fn a_flow_steps_head_is_delivered_work_not_leftovers() -> Res {
        let tmp = tempfile::TempDir::new()?;
        let repo = std::fs::canonicalize(tmp.path())?;
        let card = "prometheon/card-t-G";
        std::fs::write(repo.join("README.md"), "# Hop\n")?;
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "T"],
            &["config", "user.email", "t@example.invalid"],
            &["add", "-A"],
            &["commit", "-q", "-m", "base"],
            &["switch", "-q", "-c", card],
        ] {
            git(&repo, args)?;
        }
        let base = git(&repo, &["rev-parse", "HEAD"])?;
        std::fs::write(repo.join("hop.js"), "// hop\n")?;
        git(&repo, &["add", "-A"])?;
        git(&repo, &["commit", "-q", "-m", "Hop"])?;
        let head = git(&repo, &["rev-parse", "HEAD"])?;
        let driver = GitDeliveryDriver::new(SharedRepoLocks::default());
        for extra in [false, true] {
            let unit = UnitBranch {
                repo: repo.clone(),
                name: card.to_owned(),
                base: base.clone(),
                worktree: None,
                folder_id: "fld".to_owned(),
                extra,
            };
            // In another folder the run's head there is in `folder_heads`, not `commit_sha`.
            let ws = if extra {
                serde_json::json!({"Workspace": {"repo_root": repo, "commit_sha": "",
                    "hidden_ref": "", "diff_asset": null, "folder_heads": {"fld": head}}})
            } else {
                serde_json::json!({"Workspace": {"repo_root": repo, "commit_sha": head,
                    "hidden_ref": "", "diff_asset": null}})
            };
            for (kind, clean) in [
                (
                    serde_json::json!({"SubFlow": {"flow_id": "flw_game", "output_kind": "Code"}}),
                    true,
                ),
                (
                    serde_json::json!({"Agent": {"agent_id": "agt_x", "output_globs": []}}),
                    false,
                ),
            ] {
                let graph: FlowGraph = serde_json::from_value(serde_json::json!({
                    "id": "g", "name": "g", "description": "", "edges": [],
                    "nodes": [{"id": "game", "label": "Game", "position": {"x": 0.0, "y": 0.0},
                        "kind": kind, "inputs": [], "outputs": []}],
                }))?;
                let details: RunDetailsResponse = serde_json::from_value(serde_json::json!({
                    "summary": {"run_id": "r", "flow_id": "f", "status": "Succeeded",
                        "started_at_ms": 0, "finished_at_ms": null,
                        "total_tokens": {"input_tokens": 0, "output_tokens": 0}},
                    "nodes": [{"node_id": "game", "status": "Succeeded", "iteration": 1,
                        "token_usage": {"input_tokens": 0, "output_tokens": 0},
                        "quota_status": "Healthy", "break_reason": null,
                        "outputs": {"workspace": ws}, "log_asset": null, "error": null}],
                }))?;
                let got = unit_git(&driver, &unit, &details, (&graph, |_: &_| true)).await?;
                assert_eq!(
                    (got.commits_after_start, got.tree_clean),
                    (1, clean),
                    "extra {extra}: {graph:?}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn integration_regression_helpers_scrub_secrets_replay_selection_and_block_unroutable_owners()
    -> Res {
        use std::collections::BTreeSet;
        use std::num::NonZeroU32;

        use flow_contracts::{
            Actor, CardId, CardKind, FlowConfigFile, FlowEngineBackend as _, GateDecision, GateId,
            GateKind, NodeId, Session, SessionEvent, SessionId, SessionLaunchSnapshot, TurnId,
        };
        use flow_engine::{
            TurnRoundFlowEngine, bypass_disabled_nodes,
            session_engine::{
                integration::integration_card,
                state::{PlannedTurn, SessionState},
            },
        };

        use super::{
            SECRET_FINDING_REPLACEMENT, regression_cards_to_select, resolve_regression_routing,
            sanitize_integration_finding,
        };

        // 1. Secret scan on integration findings.
        assert_eq!(sanitize_integration_finding(None), None);
        assert_eq!(
            sanitize_integration_finding(Some("Checkout 500.".to_owned())),
            Some("Checkout 500.".to_owned())
        );
        let leaked = format!("Found {}{} in logs", "sk-ant-api03-", "a1".repeat(12));
        assert_eq!(
            sanitize_integration_finding(Some(leaked)),
            Some(SECRET_FINDING_REPLACEMENT.to_owned())
        );

        // 2. Regression selection replay across selection gates.
        let (r1, r2) = (CardId::new("crd_r1"), CardId::new("crd_r2"));
        let g1 = GateId::new("gat_sel_1");
        let log = [
            SessionEvent::GateOpened {
                gate_id: g1.clone(),
                kind: GateKind::SelectItems,
                turn_id: None,
                card_id: None,
                prompt: String::new(),
            },
            SessionEvent::CardBecameRegression {
                card_id: r1.clone(),
                round: 1,
                finding: "f1".to_owned(),
            },
            SessionEvent::GateResolved {
                gate_id: g1,
                decision: GateDecision::Select {
                    item_ids: Vec::new(),
                },
                by: Actor::User,
                turn_id: None,
                version: Some(NonZeroU32::MIN),
            },
            SessionEvent::CardBecameRegression {
                card_id: r2.clone(),
                round: 2,
                finding: "f2".to_owned(),
            },
        ];
        assert_eq!(regression_cards_to_select(&log), vec![r2]);

        // 3. Owner routing for Regression cards: active owner, switched-off owner, and no route.
        let raw = include_str!("../../../definitions/flows/tpl_software_factory.json");
        let mut flow: FlowConfigFile = serde_json::from_str(raw)?;
        let compiled = TurnRoundFlowEngine
            .compile_config_to_graph(&flow)
            .map_err(|e| format!("{e:?}"))?;
        let planned: Vec<PlannedTurn> = flow
            .turns
            .iter()
            .map(|s| PlannedTurn {
                turn_id: TurnId::new(format!("trn_{}", s.id)),
                step: s.clone(),
            })
            .collect();
        let state = SessionState::new(planned.clone(), NonZeroU32::MIN);
        let sid = SessionId::new("ses_1");
        let mut work_a = integration_card(sid.clone(), 1, "A".to_owned(), Vec::new(), 3, 0);
        work_a.kind = Some(CardKind::Work);
        work_a.owner_tag = Some("backend".to_owned());
        work_a.folder_id = Some("fld_1".to_owned());
        let int_card = integration_card(
            sid.clone(),
            1,
            "INT-1".to_owned(),
            vec![work_a.id.clone()],
            3,
            0,
        );
        let make_session = |f: &FlowConfigFile,
                            off: Option<Vec<NodeId>>|
         -> Result<Session, Box<dyn std::error::Error>> {
            let mut s: Session = serde_json::from_value(serde_json::json!({
                "id": "ses_1", "project_id": null, "project_name": "P", "title": "T", "brief": "",
                "status": "Running", "yolo_enabled": false, "delivered_round": 0,
                "current_round": 1, "delivery_policy": "Manual",
                "commit_author_mode": "KeepAgentName", "active_turn_id": null,
                "linked_run_id": null, "turns": [],
                "cards": [work_a.clone(), int_card.clone()], "assets": [], "timeline": [],
                "created_at_utc_ms": 0, "updated_at_utc_ms": 0
            }))?;
            s.launch_snapshot = Some(serde_json::from_value::<SessionLaunchSnapshot>(
                serde_json::json!({
                    "flow": f,
                    "skipped_step_ids": [],
                    "disabled_node_ids": off,
                    "launched_at_utc_ms": 0,
                }),
            )?);
            Ok(s)
        };

        // Active owner -> Ok((Some("backend"), Some("fld_1"))).
        let ok_sess = make_session(&flow, None)?;
        assert_eq!(
            resolve_regression_routing(&ok_sess, &int_card, &state, &compiled),
            Ok((Some("backend".to_owned()), Some("fld_1".to_owned())))
        );

        // Switched-off owner (Backend Dev disabled, even though bypass connects router -> QA) -> Err.
        let off = BTreeSet::from([NodeId::from("agent-backend-dev")]);
        let bypassed = bypass_disabled_nodes(&compiled, &off);
        let off_sess = make_session(&flow, Some(off.into_iter().collect()))?;
        let err = resolve_regression_routing(&off_sess, &int_card, &state, &bypassed)
            .err()
            .ok_or("expected switched-off owner to block")?;
        assert_eq!(err.0.as_deref(), Some("fld_1"));
        assert!(
            err.1.contains("switched off"),
            "unexpected reason: {}",
            err.1
        );

        // Router with no matching route (`resolve_fix_card_owner` gives None) -> Err.
        if let Some(routers) = flow.routers.as_mut()
            && let Some(r) = routers.first_mut()
        {
            for rule in &mut r.routes {
                rule.is_default = false;
            }
        }
        let strict_graph = TurnRoundFlowEngine
            .compile_config_to_graph(&flow)
            .map_err(|e| format!("{e:?}"))?;
        let mut strict_sess = make_session(&flow, None)?;
        strict_sess.cards[0].owner_tag = Some("docs".to_owned());
        let none_err = resolve_regression_routing(&strict_sess, &int_card, &state, &strict_graph)
            .err()
            .ok_or("expected unroutable tag to block")?;
        assert!(
            none_err.1.contains("No agent in the per-card steps"),
            "unexpected reason: {}",
            none_err.1
        );
        Ok(())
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
                let run = cp
                    .run_id
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default();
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
