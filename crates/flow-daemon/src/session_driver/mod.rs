//! The session driver: one Tokio task per active session carries out what the pure engine
//! ([`decide`]) asks, runs each step slice through [`RunManager`] (FlowCoordinator and the
//! invocation runner) and records events (stored before broadcast) and checkpoints.

mod cards;
mod delivery;
mod failures;
mod git_merge;
mod output_eval;
mod pass;
mod rebuild;
mod registry;
mod retest;
mod run_lifecycle;
mod spec_check;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use flow_contracts::{
    AgentId, BreakRule, CardId, CardMoveReason, FlowGraph, FlowSettings, GateId, HarnessId,
    NewEvent, NodeId, OpenGate, OutputValidationRecord, RunDetailsResponse, RunId, SessionId,
    SessionNodeOverride, SessionStatus, SessionStop, StoredEvent, TurnId,
};
use flow_engine::session_engine::{
    card_loop::CardLoop,
    retest::RetestEntry,
    slice_compiler::EntryInputs,
    spec_check::CheckPhase,
    state::{SessionState, UnitKey, UnitPhase},
};
use futures_util::future::BoxFuture;
use tokio::{
    sync::{broadcast, oneshot},
    task::JoinSet,
};

use crate::{
    breakpoints_routes::HeldBreakpoints,
    card_git::CardCommitsCache,
    error::DaemonError,
    platform_routes::{PlatformHub, keeps_awake},
    run_manager::RunManager,
    workspace_stores::WorkspaceStore,
};

pub(crate) use cards::remove_cards;
pub(crate) use delivery::{
    card_repos, delivered_change_sets, delivery_message, delivery_view, last_outcomes,
    own_card_branch, session_folders, step_work, take_back_branch, undelivered_change_sets,
};
pub(crate) use git_merge::{git_text, remove_session_card_worktrees};
pub(crate) use output_eval::{contract_for, verdict_note};
pub use output_eval::{node_is_disabled, step_value_node};
pub(crate) use pass::{commit_session_event, edit_session};
pub use registry::SessionDrivers;
#[cfg(test)]
pub(crate) use registry::requeue_refusal;
pub(crate) use registry::{Answer, DriverRefusal, ReturnCardOutcome, bring_target_refusal};
pub(crate) use spec_check::{StoredCheck, findings_note};

use registry::AskQueue;

/// Dependencies borrowed by one driver pass besides the workspace store.
#[derive(Clone, Copy)]
struct DriveContext<'a> {
    runs: &'a Arc<RunManager>,
    held: &'a Arc<HeldBreakpoints>,
    asks: &'a Arc<AskQueue>,
    platform: &'a Arc<PlatformHub>,
}

type RunResult = Result<RunDetailsResponse, String>;

struct Driver {
    store: Arc<WorkspaceStore>,
    runs: Arc<RunManager>,
    sid: SessionId,
    graph: Arc<FlowGraph>,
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
    /// The agent, CLI and model of each agent node after the session's layers (as its runs
    /// start them), read when a plan limit or a card's run intervals are first looked at.
    node_clis: Option<BTreeMap<NodeId, (AgentId, HarnessId, String)>>,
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
    /// What the driver says on a card's next move that has no comment of its own (a card that
    /// passed with no new commit, its checkers having found the work already done).
    card_notes: BTreeMap<CardId, String>,
    /// The `(folder_id, merged_base_sha, merged_head_sha)` of each card a unit's end merged
    /// ([`Driver::merge_done_cards`]) this pass, recorded with its move to Done
    /// ([`Driver::finish_card`]); dropped once recorded or when the card runs again.
    merged_pairs: BTreeMap<CardId, Vec<git_merge::MergedPair>>,
    /// The cards a reviewer approved whose check then failed on the combined code: sent back to
    /// their builders once the reviewing attempt is recorded ([`Driver::send_retested_back`]).
    retest_sendbacks: Vec<(CardId, git_merge::MergeRefusal)>,
    /// Where each (card, folder)'s re-test on the combined code stands: folded from the log
    /// when the driver is built (`retest::retest_owed`) and kept live by the re-tests of this
    /// pass.
    retest_owed: BTreeMap<(CardId, String), RetestEntry>,
    /// Where each unit's first run of a round started, by folder: the commits a later run of
    /// it may rewrite are those made since ([`UnitBranch::first_base`]). Not kept across a
    /// rebuild: a run after one counts from its own start.
    first_bases: BTreeMap<(UnitSlot, u32), BTreeMap<String, String>>,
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
pub(super) struct Told {
    pub(super) gates: BTreeSet<GateId>,
    pub(super) asked: BTreeSet<UnitSlot>,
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
pub(super) struct CardStart {
    pub(super) key: UnitKey,
    pub(super) card_id: CardId,
    pub(super) reason: Option<CardMoveReason>,
    pub(super) comment: Option<String>,
    pub(super) limit: Option<u32>,
}

/// What a card's move writes with it in its store transaction ([`Driver::move_card_with`]).
#[derive(Default)]
pub(super) struct Along<'a> {
    pub(super) previous_branch_head: Option<String>,
    /// Logged after the card's `CardMoved`.
    pub(super) events: Vec<NewEvent>,
    /// A gate opened with the move.
    pub(super) gate: Option<&'a OpenGate>,
}

/// A per-card run whose loop moves its card: its unit, the step's loop, the last event of the
/// run read (its sequence), the round last written on the card and whether that round's
/// checker already moved it.
pub(super) struct CardRun {
    pub(super) key: UnitKey,
    pub(super) card_loop: CardLoop,
    pub(super) seen: u64,
    pub(super) iteration: u32,
    pub(super) checked: bool,
}

/// Where a unit's run started in the workspace's repository: the card branch (the session
/// branch for a whole step), its head then, the card's worktree and the linked folder's id.
pub(super) struct UnitBranch {
    pub(super) repo: PathBuf,
    pub(super) name: String,
    pub(super) base: String,
    pub(super) worktree: Option<PathBuf>,
    pub(super) folder_id: String,
    /// Another folder than the workspace's own: the run's work there is its `folder_heads`.
    pub(super) extra: bool,
    /// Every node of the run started at `base` or from work the run itself made: none was
    /// handed an earlier run's work (a cut run picked up, a retry that kept finished nodes, a
    /// run whose start was not kept across a restart) or a child's (a flow step). Work of such
    /// a run that does not follow `base` rewrote commits it started on
    /// (`git_merge::move_unit_branch`).
    pub(super) fresh: bool,
    /// Where the unit's first run of this round started on this branch (`None`: at `base`).
    /// A fresh run's work that does not follow `base` is put on as its own tree only when the
    /// history it kept still holds this commit: it rewrote only the unit's own commits (an
    /// amend of its checkpoint), never an earlier step's.
    pub(super) first_base: Option<String>,
}

/// A unit's branch with the branches of its other folders, or why they cannot be made.
pub(super) type UnitBranches = Result<(Option<UnitBranch>, Vec<UnitBranch>), String>;

/// What a card's pending candidate swaps leave of the start of its run: nothing to start (the
/// attempt has ended), or a run, with the unit's branches when a swap that put a file in the
/// card's worktree for its CLI made them.
pub(super) enum SwapsFirst {
    Ended,
    Run(Option<UnitBranches>),
}

/// What [`move_unit_branch`] did: its note for the turn, and the commit it put on the branch with
/// the nodes whose work that holds, in run order (none when the branch stayed).
#[derive(Default)]
pub(super) struct Moved {
    pub(super) note: Option<String>,
    /// The note warns (rewritten commits, a branch moved back, a worktree that does not show the
    /// run's work), not only says.
    pub(super) note_warns: bool,
    pub(super) head: Option<String>,
    pub(super) nodes: Vec<NodeId>,
}

/// Why a session starts nothing more.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Halt {
    /// The runs going finish and are recorded; their units run again on resume.
    Paused,
    /// Finished by the user: the runs going finish, then the turns not done are skipped.
    Finishing,
    /// Cancelled or stopped: nothing more is recorded.
    Ended,
}

pub(super) type UnitSlot = (TurnId, Option<CardId>);

/// Why a stopped daemon's run failed its attempt (at startup, or when the driver rebuilds).
/// How much of a failed step's reason the turn keeps; the run details keep all of it.
pub(super) const MAX_REASON_CHARS: usize = 600;

pub(crate) const RUN_GONE: &str = "Interrupted: its run is no longer running";

/// Why a pause drained a run: its next attempt takes over the review gates it waited at.
pub(super) const PAUSE_DRAINED: &str =
    "Paused before the step finished; it runs again when the session resumes";

/// Why stop now cut a run: its next attempt takes over the review gates it waited at.
pub(super) const STOP_NOW_CUT: &str = "Cut by stop now; it runs again when the session resumes";

/// Why a run ended when a person returned its card to the Backlog.
pub(super) const RETURNED_CUT: &str = "Stopped: the card was returned to the Backlog";

/// Why a run ended when its card's prerequisite could no longer be finished.
pub(super) const PREREQUISITE_CUT: &str =
    "Stopped: a prerequisite of the card can no longer be finished";

/// One pass over a session: runs until nothing can start and no run is left to wait for;
/// whether YOLO stopped on a plan limit, and when the next round is due if the session waits.
async fn drive(
    store: &Arc<WorkspaceStore>,
    ctx: DriveContext<'_>,
    sid: &SessionId,
    control: &Arc<tokio::sync::Mutex<()>>,
    ready: &mut Option<oneshot::Sender<()>>,
) -> Result<(bool, Option<i64>), DaemonError> {
    let (asks, platform) = (ctx.asks, ctx.platform);
    let Some(mut d) = Driver::rebuild_boxed(store, ctx, sid, control).await? else {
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
pub(super) fn stored_keeps_awake<'a>(
    store: &'a WorkspaceStore,
    sid: &'a SessionId,
) -> BoxFuture<'a, bool> {
    Box::pin(async move {
        let session = store.db().get_session(sid, None).await;
        session
            .ok()
            .flatten()
            .is_some_and(|s| keeps_awake(s.status))
    })
}
