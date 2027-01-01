use std::{collections::BTreeMap, fmt, num::NonZeroU32, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, AgentOverride, AssetKind, Blake3Hash, DashboardValueKind, FlowConfigFile, FlowId,
    FlowInputBindingDef, FlowRepeat, FolderPreflightStatus, GateKind, NodeId, NodeRunStatus,
    OutputFinding, OutputKind, OutputValidationRecord, PauseReason, PluginId, ProjectId,
    RoundSummary, RunId, SessionRepeatState, SessionStop, SpecDocument, SpecId, StepId, TokenUsage,
    session_runtime::{AfterRestartPolicy, BreakpointTarget, RunOverrideAudit, SessionGuardLimits},
    triggers::TriggerAttribution,
};

// ─── BRANDED PREFIXED ULID IDENTIFIERS FOR SESSIONS, TURNS & CARDS ──────────

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct SessionId(pub String); // "ses_01J..."
crate::impl_branded_id!(SessionId, "ses");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct TurnId(pub String); // "trn_01J..."
crate::impl_branded_id!(TurnId, "trn");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct CardId(pub String); // "crd_01J..."
crate::impl_branded_id!(CardId, "crd");

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ReviewCommentId(pub String); // "cmt_01J..."
crate::impl_branded_id!(ReviewCommentId, "cmt");

// ─── 1. HOST FILESYSTEM FOLDER BROWSER CONTRACTS ────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FsShortcut {
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FsDirectoryEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_writable_on_disk: bool,
    pub git_branch: Option<String>,
    pub is_hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BrowseDirectoryResponse {
    pub current_path: PathBuf,
    pub parent_path: Option<PathBuf>,
    pub is_writable_on_disk: bool,
    pub git_branch: Option<String>,
    pub shortcuts: Vec<FsShortcut>,
    pub entries: Vec<FsDirectoryEntry>,
    /// The folder's files, asked with `include_files=true` (a file picker); `None` otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<FsFileEntry>>,
}

/// One file of a browsed folder (`GET /api/fs/browse?include_files=true`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FsFileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateDirectoryRequest {
    pub parent_path: PathBuf,
    pub name: String,
    /// When `Some(true)`, initializes the newly created empty folder as a Git repository on
    /// branch `main` with an empty initial commit (unless already inside a Git repository or
    /// no Git identity is configured).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init_git: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CheckDirectoryRequest {
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CheckDirectoryResponse {
    pub canonical_path: PathBuf,
    pub is_writable_on_disk: bool,
    pub git_branch: Option<String>,
}

// ─── 2. PERSONALIZED TURNS & SESSION LIFECYCLE CONTRACTS ────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SessionStatus {
    Running,
    NeedsYou,
    /// Pause was asked for; CLI runs already started finish before the session is `Paused`.
    Pausing,
    Paused,
    /// A session that repeats, waiting for its next round: no run is going and the next round
    /// starts at `repeat_state.next_round_at_utc_ms`. It has not ended.
    BetweenRounds,
    Completed,
    Failed,
    /// The user ended the session at a gate ("Stop here"); it does not go on.
    Stopped,
    /// The session reached its own round limit (`max_rounds`) with cards still left; with
    /// rounds that repeat, also a limit of its `repeat` (rounds, time, tokens). It asks nothing.
    /// `Session::stop` says which limit when it is set.
    StoppedAtLimit,
    /// The user cancelled the session; it does not go on.
    Cancelled,
    /// YOLO could not go on by itself (for example cards held after failing QA); the user
    /// must decide. `Session::blocked_by` names the cards.
    BlockedNeedsYou,
}

/// When a session's work is delivered into the user's target branch. Only a delivery writes a
/// user branch; until then the work stays on the session branch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum DeliveryPolicy {
    /// Each card, as soon as it is merged into the session branch.
    #[default]
    AfterEachCard,
    /// At the end of each round, once Integration has passed.
    AfterEachRoundIntegration,
    AfterFinalTurn,
    /// Only when the user asks.
    Manual,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CommitAuthorMode {
    #[default]
    KeepAgentName,
    UseGitConfig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TurnStatus {
    Pending,
    Running,
    WaitingForYou,
    Done,
    Skipped,
    Failed,
}

/// Models personalized turn output behavior: a user-generated turn can require an output,
/// optionally emit an output depending on what is done, or produce no output at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TurnOutputRequirement {
    None,
    #[default]
    Optional,
    Required,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnOutputSpec {
    pub requirement: TurnOutputRequirement,
    pub expected_kind: Option<OutputKind>,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnOutputRecord {
    pub id: String,
    pub label: String,
    pub kind: OutputKind,
    pub summary: String,
    pub card_code: Option<String>,
    pub branch_or_path: Option<String>,
    pub status_badge: Option<String>,
    pub asset_hash: Option<Blake3Hash>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnConversationItem {
    pub id: String,
    pub speaker: String,
    pub role: String, // "question" | "answer" | "brief" | "verdict"
    pub text: String,
    #[specta(type = specta_typescript::Number)]
    pub timestamp_utc_ms: i64,
}

/// How a step's activity line reads, said by the one who writes it, so no screen guesses it
/// from the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ActivityLevel {
    /// What happened, nothing wrong.
    Info,
    /// Worth a look: a retry, a limit, a default taken, a wait.
    Warning,
    /// The work is held up: not put on the session branch, on hold, interrupted.
    HeldUp,
    /// Something failed.
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnActivityItem {
    pub id: String,
    pub text: String,
    #[specta(type = specta_typescript::Number)]
    pub timestamp_utc_ms: i64,
    /// Absent on lines kept before levels existed, and from writers that do not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<ActivityLevel>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnAgentExecution {
    pub agent_id: Option<AgentId>,
    pub agent_name: String,
    pub agent_role: String,
    pub model_label: String,
    pub status: TurnStatus,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    pub tokens: TokenUsage,
    #[specta(type = specta_typescript::Number)]
    pub cached_tokens: u64,
    pub note: Option<String>,
    pub consult_targets: Vec<String>,
    pub incomplete_metrics: bool,
    /// The counts as the CLI reported them, each `None` when not reported (FTR-USAGE). Absent on
    /// rows kept before it: `tokens` and `cached_tokens` are then the only counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_tokens: Option<crate::ReportedTokens>,
    /// Set when a person changed this run at a breakpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_audit: Option<RunOverrideAudit>,
    /// Why this agent's own run failed, recorded when its step failed. Absent on an agent that
    /// did not fail itself (one that never ran because an earlier problem stopped the step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<crate::FailureInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTurn {
    pub id: TurnId,
    pub session_id: SessionId,
    pub order_index: u32,
    pub round: u32,
    pub title: String,
    pub requires: String,
    pub output_spec: TurnOutputSpec,
    pub human_gate: bool,
    pub loop_label: Option<String>,
    pub status: TurnStatus,
    #[specta(type = Option<specta_typescript::Number>)]
    pub started_at_utc_ms: Option<i64>,
    #[specta(type = Option<specta_typescript::Number>)]
    pub ended_at_utc_ms: Option<i64>,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    pub tokens: TokenUsage,
    pub agents: Vec<TurnAgentExecution>,
    pub outputs: Vec<TurnOutputRecord>,
    pub conversation: Vec<TurnConversationItem>,
    pub activity: Vec<TurnActivityItem>,
    /// The flow step this turn runs, set at launch; a turn without one runs no step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
    /// How this turn's work stopped part-way, while it waits to run again. Never stored: the
    /// session read fills it from the turn's checkpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<AttemptEnd>,
    /// Every check of this turn's output by its step's `check_by` checker, oldest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_checks: Option<Vec<SpecCheckAttempt>>,
    /// The output went on without a passing check (a person let it through).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_unchecked: Option<bool>,
    /// How many of a per-card turn's selected cards this round have moved on (to Human review,
    /// Done or Blocked), of how many are selected. Filled when the session is read, never
    /// stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_progress: Option<crate::TurnCardProgress>,
    /// Why the turn failed, while it is `Failed`: recorded when its step failed, or (for a turn
    /// that failed before this record existed) derived when the session is read from what was
    /// kept. Cleared when the turn runs again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<crate::FailureInfo>,
}

/// One check of a step's output by the agent node its step names in `check_by`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SpecCheckAttempt {
    /// 1 for the first check, one more for each revision checked again.
    pub attempt: NonZeroU32,
    pub checker_node_id: NodeId,
    pub passed: bool,
    pub findings: Vec<OutputFinding>,
    #[specta(type = specta_typescript::Number)]
    pub checked_at_utc_ms: i64,
}

/// A document a passed check made read-only for later steps, as it was when it was locked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ProtectedDocumentSnapshot {
    /// Relative to the session's documents folder, as in
    /// `OutputContract::Text::expected_files` and `SessionDocumentItem::relative_path`.
    pub path: String,
    pub content_hash: Blake3Hash,
    /// The step that declared it in `protected_documents`.
    pub step_id: StepId,
    #[specta(type = specta_typescript::Number)]
    pub locked_at_utc_ms: i64,
}

// ─── 3. BOARD & PLAN CARDS ──────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum BoardColumn {
    Backlog,
    InProgress,
    ToTest,
    HumanReview,
    Done,
    Blocked,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CardSize {
    S,
    #[default]
    M,
    L,
}

/// What a card represents on the board. Absent [`SessionCard::kind`] means [`CardKind::Work`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    #[default]
    Work,
    Integration,
    Regression,
    ConflictFix,
    FollowUp,
}

/// How much active work the user means a session to take. The minutes of each size are the
/// flow's `FlowAppetitePolicy`; `Auto` takes the size the specification's first line names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AppetiteChoice {
    #[default]
    Auto,
    Small,
    Medium,
    Large,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionCard {
    pub id: CardId,
    pub session_id: SessionId,
    pub code: String,
    pub title: String,
    pub brief: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<String>,
    pub column: BoardColumn,
    pub group_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    pub tags: Vec<String>,
    pub depends_on_codes: Vec<String>,
    pub assigned_agent_name: Option<String>,
    pub author_name: String,
    pub round: u32,
    pub iteration: u32,
    pub max_iterations: u32,
    pub size: CardSize,
    pub branch_name: Option<String>,
    pub commits_count: u32,
    /// The branch `branch_name` records was gone when the card's Git state was last stored
    /// (GETGIT-01). `branch_name` stays as the card's record of its branch (deliveries read
    /// it); a session GET answers `branch_name: null` and no commits for such a card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_gone: Option<bool>,
    pub passed_qa_first_try: bool,
    pub sent_back_count: u32,
    /// The card's gate was approved by YOLO, not by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_approved: Option<bool>,
    /// The latest QA verdict on the card passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qa_passed: Option<bool>,
    /// The card failed QA and is held for the user instead of being approved by YOLO.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qa_not_passed_flag: Option<bool>,
    #[specta(type = specta_typescript::Number)]
    pub total_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
    /// How this card's work stopped part-way, while it waits to run again. Never stored: the
    /// session read fills it from the card's checkpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<AttemptEnd>,
    /// Keep the card's branch when the session ends with the card unfinished (else tidy-up may
    /// remove it once nothing on it is unmerged). Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_unfinished_branch: Option<bool>,
    /// The delivery that was taken back with this card's work. The card stays in Done, marked;
    /// the user may put it back on the Backlog. Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_back_delivery_id: Option<crate::DeliveryId>,
    /// The user put the card off: it stays on the Backlog, outside the plan's waves, and YOLO
    /// never chooses it. Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<bool>,
    /// Ticked in advance for the next card selection; the user may still untick it. Kept in
    /// the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preselected: Option<bool>,
    /// The tag that routes the card to its owner along the flow's router edges
    /// (`RouteTarget::tag`). `None`: the card has no owner route. Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_tag: Option<String>,
    /// When the card entered its current column. Written by two paths only: the driver's move
    /// path (BOARD-02), and the return of a card to the Backlog in a session with no flow (no
    /// driver, `sessions_routes.rs`); absent on a card that has not moved since this field
    /// exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub column_entered_at_utc_ms: Option<i64>,
    /// The card's one retry after a merge that conflicted is used. Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_retry_used: Option<bool>,
    /// The commits of the card's work in each linked folder, at most one entry per folder.
    /// Written only by the driver, by later tasks; kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_commits: Option<Vec<CardFolderCommits>>,
    /// What kind of card this is; absent means [`CardKind::Work`]. Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CardKind>,
    /// Cards this card relates to (the round's cards for an Integration card, the source card
    /// for a follow-up, or the cards a regression covers). Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_card_ids: Option<Vec<CardId>>,
    /// This Backlog card was chosen by this round's selection gate and its work has not
    /// started yet (the run holds it until it starts or is returned). Never stored: filled
    /// when the session is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_for_round: Option<bool>,
    /// Created by the chat coordinator and waiting on the Backlog until a person clicks
    /// Accept; excluded from waves, preselection, selection gates, YOLO, and the session
    /// driver until accepted (`None`). Kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_draft: Option<bool>,
    /// Comment (possibly empty) from a chat `return_card_to_backlog` request on a running
    /// card, awaiting user confirmation on the Board before cutting running work. Kept in
    /// the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_chat_return: Option<String>,
    /// The card's re-test on the combined code while it runs, or after it failed until the
    /// card's next run starts; `None` otherwise. Written by the driver with the re-test's
    /// events; kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retest: Option<CardRetest>,
    /// What the card asked (its brief and acceptance criteria, `asks_hash`) when its last run
    /// started and read it. Written by the driver when a run of the card starts; kept in the
    /// workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks_read_hash: Option<String>,
    /// What the card asks changed after its last run read it: that work did not see the change,
    /// and the card runs again with it before it is Done. Never stored: filled when the session
    /// is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks_changed: Option<bool>,
}

/// A check command the session offers for a linked folder that has none: the one command the
/// folder's README.md names under "How to run" after "Test:", read on the session branch when a
/// card landed there without a re-test. Only an offer: nothing runs it until the person makes it
/// the folder's check command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionFolderOffer {
    pub folder_id: String,
    pub check_command: String,
}

/// A card's re-test on the combined code, as its Board line shows it (`SessionCard::retest`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardRetest {
    pub state: CardRetestState,
    /// The codes of the cards whose work it is re-tested with (empty: other changes).
    pub with_cards: Vec<String>,
    pub folder_id: String,
    /// Why it failed, in one line; absent while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CardRetestState {
    Running,
    Failed,
}

/// The commits of a card's work in one linked folder of its session
/// (`SessionCard::folder_commits`). Written only by the driver, by later tasks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardFolderCommits {
    /// A linked folder of the session (`SessionFolderBinding::folder_id`).
    pub folder_id: String,
    /// The head of the card's branch in that folder when a person last decided at the card's
    /// gate: the diff "since the last review" starts there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_sha: Option<String>,
    /// The base commit of the card's diff as it was merged into the session branch. After the
    /// merge the card's branch no longer differs from the session branch, so the diff is read
    /// between `merged_base_sha` and `merged_head_sha`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_base_sha: Option<String>,
    /// The head commit of the card's diff as it was merged into the session branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_head_sha: Option<String>,
}

/// Where one unit of a step's work stands: the whole step for `StepMode::Standard`, one card
/// for `StepMode::PerCardLoop`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CardExecutionState {
    Pending,
    Running,
    /// The output is in and passed its checks.
    Succeeded,
    /// The attempt ended without a passing output; a retry is the next attempt.
    Failed,
    Skipped,
}

/// How an attempt that did not finish its work ended, when the unit runs again on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AttemptEnd {
    /// A pause let its running nodes finish and started no new one.
    Drained,
    /// Stop now cut it.
    StopNow,
    /// The daemon stopped while it ran.
    Shutdown,
}

/// One attempt at one unit of a turn's work, kept in the workspace store's
/// `session_checkpoints` table under (session_id, turn_id, card_id, attempt).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionCheckpoint {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    /// `None` when the step runs once over its whole input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    pub attempt: NonZeroU32,
    pub state: CardExecutionState,
    /// The run that carries out this attempt, once it has started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    /// The checks of the outputs this attempt handed in.
    pub output_validation: Vec<OutputValidationRecord>,
    /// Why the attempt failed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why the attempt failed, as recorded when it failed: its kind, the CLI's own words, its
    /// exit status and the last lines of its log. Missing on an attempt that did not fail, or
    /// that failed before failures were recorded (its `error` then speaks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<crate::FailureInfo>,
    /// What the verdict of a reviewing step's passing attempt said: `true` approves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict_approved: Option<bool>,
    /// Why an attempt that runs again ended: its next attempt takes over its review gates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<AttemptEnd>,
    /// The session round the attempt ran in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    /// While its run goes on a branch: the commit id that branch stood at when the run started,
    /// so a rebuilt driver can still put the run's work on it. Nothing else of the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    /// The same for each other writable Git folder of the run (folder id → commit).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_bases: Option<BTreeMap<String, String>>,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
}

// ─── 4. TIMELINE SPANS, SESSION ASSETS & FULL SESSION AGGREGATE ─────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TimelineSpanKind {
    Work,
    QuestionAnswer,
    Retry,
    FallbackModel,
    Stuck,
    CodeNode,
    GateWait,
    InstructionUpdated,
    /// Waiting in line for a place to run; not counted as working time.
    QueueWait,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTimelineSpan {
    pub id: String,
    pub agent_name: String,
    pub turn_id: Option<TurnId>,
    pub card_code: Option<String>,
    pub kind: TimelineSpanKind,
    pub label: String,
    #[specta(type = specta_typescript::Number)]
    pub start_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub end_utc_ms: i64,
    /// Set when a person changed the run of this span at a breakpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_audit: Option<RunOverrideAudit>,
}

// ─── 4b. TIMELINE PROJECTIONS (FTR-TIMELINE) ────────────────────────────────
//
// Computed from stored events and invocations on every read; nothing here is stored.

/// A turn's progress: `done` of `total` (`flow_engine::progress_of`, the one definition).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnProgressFigure {
    pub done: u32,
    pub total: u32,
}

/// One circle of the turn line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnLineEntry {
    pub turn_id: TurnId,
    pub order_index: u32,
    pub round: u32,
    pub title: String,
    pub status: TurnStatus,
    pub human_gate: bool,
    /// The session waits at this turn's gate now (the diamond shows amber).
    pub gate_waiting: bool,
    pub progress: TurnProgressFigure,
    /// Short facts made by the server ("3 cards", "1 failed"). Duration and tokens are the
    /// numbers below, formatted by the web app.
    pub facts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub started_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub ended_at_utc_ms: Option<i64>,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
}

/// The answer to `GET /api/sessions/{id}/turn-line`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnLineResponse {
    pub turns: Vec<TurnLineEntry>,
    /// The turn that is live now; "Back to live" returns to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_turn_id: Option<TurnId>,
    /// The last event the line was computed from.
    #[specta(type = specta_typescript::Number)]
    pub last_seq: u64,
    /// Node id to agent name.
    pub agent_names: BTreeMap<NodeId, String>,
}

/// One bar on a lane of the session timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TimelineLaneSpan {
    pub kind: TimelineSpanKind,
    pub label: String,
    #[specta(type = specta_typescript::Number)]
    pub start_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub end_utc_ms: i64,
    /// Still going when the timeline was read: `end_utc_ms` is the time of the read.
    pub open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_code: Option<String>,
    /// The run a click opens (`GET /api/invocations/{id}`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    /// How a finished run went; absent on anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub succeeded: Option<bool>,
    /// Why a run that did not succeed ended (`cancelled`: it was stopped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_class: Option<crate::harness::AdapterErrorClass>,
}

/// One agent's lane, or the person's lane for gates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TimelineLane {
    pub name: String,
    pub spans: Vec<TimelineLaneSpan>,
}

/// A question one agent asked another: an arrow between two lanes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TimelineArrow {
    pub thread_id: String,
    pub from_lane: String,
    pub to_lane: String,
    #[specta(type = specta_typescript::Number)]
    pub asked_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub answered_at_utc_ms: Option<i64>,
    pub preview: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TimelineMarkKind {
    Delivery,
    Limit,
    Round,
    /// A picture asked for or handed in, or the files a node made kept: a quiet row.
    Asset,
}

/// A moment on the timeline: a delivery, a limit, the start of a round, an asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TimelineMark {
    pub kind: TimelineMarkKind,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    pub label: String,
    /// Whether the moment succeeded, where that applies (a delivery).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub succeeded: Option<bool>,
}

/// The answer to `GET /api/sessions/{id}/timeline`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTimelineResponse {
    pub lanes: Vec<TimelineLane>,
    pub arrows: Vec<TimelineArrow>,
    pub marks: Vec<TimelineMark>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CardTimelineEntryKind {
    Moved,
    Invocation,
    Consult,
    Brief,
    OutputCheck,
    Artifact,
    HumanAction,
    Integration,
    Error,
    /// The card's re-test on the combined code: started, passed, failed or not run.
    Retest,
    /// The card's work was merged into the session branch (`succeeded` true), could not be for
    /// a conflict (`succeeded` false, the files in `label`), or had nothing to merge.
    Merge,
    /// The card's CLI hit a limit (`label`: `quota`, `outage` or `login_gone`; empty when not
    /// known). What came of it (another model, a wait, a stop) follows in its own entries.
    /// A session's own limits (`LimitReached`) are the session's, not a card's: not listed here.
    Limit,
}

/// One thing that happened to a card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardTimelineEntry {
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    pub kind: CardTimelineEntryKind,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<String>,
    /// The column a move went to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<BoardColumn>,
    /// Why a move happened; absent on a move logged before reasons existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<crate::session_runtime::CardMoveReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub succeeded: Option<bool>,
    /// Why a run that did not succeed ended (`cancelled`: it was stopped, not failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_class: Option<crate::harness::AdapterErrorClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub tokens: Option<u64>,
}

/// The entries of one iteration of a card, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardTimelineIteration {
    pub iteration: u32,
    pub entries: Vec<CardTimelineEntry>,
}

/// The answer to `GET /api/cards/{id}/timeline`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardTimelineResponse {
    pub card_id: CardId,
    pub iterations: Vec<CardTimelineIteration>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum ReplayFrameKind {
    NodeState,
    CardMoved,
    ValueEmitted,
    TurnStarted,
    TurnFinished,
    /// The one line left of a round whose details were removed.
    RoundLine,
}

/// One step of a replay, in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReplayFrame {
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    pub kind: ReplayFrameKind,
    pub round: u32,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_status: Option<NodeRunStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<BoardColumn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_summary: Option<RoundSummary>,
}

/// The answer to `GET /api/sessions/{id}/replay`: it reads stored events and starts nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionReplayResponse {
    pub frames: Vec<ReplayFrame>,
}

// ============================================================================
// 4c. SESSION SUMMARY (FTR-SUMMARY)
// ============================================================================

/// A card as the summary names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryCardLine {
    pub card_id: CardId,
    pub code: String,
    pub title: String,
    pub column: BoardColumn,
}

/// One output a turn handed on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryOutputLine {
    pub turn_title: String,
    pub label: String,
    pub kind: OutputKind,
    pub summary: String,
}

/// The files the session's work changed, from the git diff stats.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryChanges {
    pub files: Vec<crate::delivery::DiffFileStat>,
    #[specta(type = specta_typescript::Number)]
    pub insertions: u64,
    #[specta(type = specta_typescript::Number)]
    pub deletions: u64,
}

/// A card whose review advisers did not agree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryDisagreement {
    pub card_code: String,
    pub approved_by: Vec<String>,
    /// Each adviser that did not approve, with its finding when it gave one.
    pub objections: Vec<SummaryObjection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryObjection {
    pub agent_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding: Option<String>,
}

/// A card sent back at its gate, with the reason given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummarySendBack {
    pub card_code: String,
    pub round: u32,
    pub note: String,
}

/// A run that moved to another harness or model after its own failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryFallback {
    pub agent_name: String,
    pub meant_harness_id: crate::HarnessId,
    pub meant_model: String,
    pub harness_id: crate::HarnessId,
    pub model: String,
    pub reason: crate::harness::AdapterErrorClass,
}

/// One agent's share of the work.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SummaryAgentUsage {
    pub agent_name: String,
    pub runs: u32,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    /// The cost the CLI reported, `None` when no run of the agent reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
}

/// Where the work was delivered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryDelivery {
    /// The delivery, for an action on it (a pull request of it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_id: Option<crate::DeliveryId>,
    pub target_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    pub delivered_head: String,
    #[specta(type = specta_typescript::Number)]
    pub delivered_at_utc_ms: i64,
    pub taken_back: bool,
}

/// A picture the last integration made ("What it looks like").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryImage {
    pub artifact_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    pub mime: String,
    /// Where the picture is in its folder: a picture the session's Assets also list is shown once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
}

/// What a session did, computed the same way from the same records every time
/// (`GET /api/sessions/{id}/summary`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionSummaryReport {
    pub session_id: SessionId,
    pub title: String,
    pub brief: String,
    pub status: SessionStatus,
    pub completed_cards: Vec<SummaryCardLine>,
    pub outputs: Vec<SummaryOutputLine>,
    pub changes: SummaryChanges,
    pub disagreements: Vec<SummaryDisagreement>,
    pub send_backs: Vec<SummarySendBack>,
    pub fallbacks: Vec<SummaryFallback>,
    pub agents: Vec<SummaryAgentUsage>,
    pub unfinished: Vec<SummaryCardLine>,
    pub deliveries: Vec<SummaryDelivery>,
    pub images: Vec<SummaryImage>,
}

/// One sub-agent of a run as the summary names it: the names from the top sub-agent down to it
/// (`…` first when its starter was not kept) and where it ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummarySubAgentLine {
    pub path: Vec<String>,
    pub state: crate::SubRunState,
}

/// A process a run left running that nothing ended, named by its kind and program name only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryLeftRunningProcess {
    pub kind: crate::ProcessKind,
    pub program: String,
}

/// What ran inside one run of the session that started sub-agents or left a process running.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SummaryRunInside {
    pub invocation_id: String,
    pub agent_name: String,
    /// In the order of the tree: a sub-agent, then the ones it started.
    pub sub_agents: Vec<SummarySubAgentLine>,
    pub left_running: Vec<SummaryLeftRunningProcess>,
}

/// The summary with its Markdown, both sanitized.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionSummaryResponse {
    pub report: SessionSummaryReport,
    pub markdown: String,
    /// The runs that started sub-agents or left a process running, in the order they started;
    /// absent when none did, sanitized like the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<Vec<SummaryRunInside>>,
}

// ─── 4d. ACTIVITY CALENDAR (FTR-CALENDAR) ───────────────────────────────────

/// What the Home activity calendar shades its days by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ActivityMetric {
    Sessions,
    DeliveredCards,
    Tokens,
    PlanShare,
}

/// A day's shading for each metric, 0 (nothing) to 4 (among the busiest days of the window).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ActivityLevels {
    pub sessions: u8,
    pub delivered_cards: u8,
    pub tokens: u8,
    pub plan_share: u8,
}

/// One calendar day (local to the offset asked for). Days before the window's first day or
/// after its last only fill the grid's first and last weeks (`in_range: false`, all zero).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ActivityDay {
    /// `YYYY-MM-DD`.
    pub day_iso: String,
    pub in_range: bool,
    /// Sessions started that day.
    pub sessions: u32,
    /// Cards delivered that day (taken-back deliveries count too: they were delivered).
    pub delivered_cards: u32,
    /// Tokens of the runs started that day.
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    /// The share of a plan's window the CLIs reported using; none when no CLI reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_share_used: Option<f64>,
    pub levels: ActivityLevels,
}

/// `GET /api/activity/calendar?months=N&offset_minutes=M`: whole weeks from Monday to Sunday
/// covering the first day of the month `N - 1` months back up to today.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ActivityCalendarResponse {
    pub months: u32,
    pub offset_minutes: i32,
    pub from_day_iso: String,
    pub to_day_iso: String,
    pub days: Vec<ActivityDay>,
}

/// One session behind a calendar day's numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ActivityDaySession {
    pub session_id: SessionId,
    pub title: String,
    pub project_name: String,
    pub status: SessionStatus,
    /// Whether the session started that day (it counts in `sessions`).
    pub started: bool,
    pub delivered_cards: u32,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
}

/// `GET /api/activity/calendar/{day_iso}`: the day and the sessions its numbers come from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ActivityDayDetail {
    pub day: ActivityDay,
    pub sessions: Vec<ActivityDaySession>,
}

// ─── SESSION COMPARISON (FTR-COMPARE) ───────────────────────────────────────

/// One agent of a flow as it was resolved when the session launched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentSettingsSnapshot {
    pub node_id: NodeId,
    /// The agent's name as shown.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The agent's instructions after this session's changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// What a session's agents and flow were set to at launch. Written once, never changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionSettingsSnapshot {
    pub agents: Vec<AgentSettingsSnapshot>,
    /// The flow's own settings by name (rounds, repeat, YOLO, cards, parallel cards, version).
    pub flow_settings: BTreeMap<String, String>,
    #[specta(type = specta_typescript::Number)]
    pub taken_at_utc_ms: i64,
}

/// A setting that was not the same in the two sessions; `None` when a side had none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SettingDifference {
    /// Stable id: `agent.<node_id>.<model|effort|harness|prompt|agent>` or `flow.<name>`.
    pub key: String,
    /// Words for the setting: "Reviewer · Model", "Max rounds".
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
}

/// One side of a comparison: the session's totals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CompareSessionSide {
    pub session_id: SessionId,
    pub title: String,
    pub status: SessionStatus,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    pub turns: u32,
    pub cards_done: u32,
}

/// A turn on one side of a comparison.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CompareTurnSide {
    pub turn_id: TurnId,
    pub title: String,
    pub status: TurnStatus,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    /// The summaries of the turn's verdict outputs, in order.
    pub verdicts: Vec<String>,
    /// `label: summary` of the turn's other outputs, in order.
    pub outputs: Vec<String>,
}

/// The same turn of the flow in both sessions, side by side; a side is missing when that
/// session never reached it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComparedTurn {
    /// The step (or the title, without one) and round the two sides were matched on.
    pub key: String,
    pub round: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<CompareTurnSide>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right: Option<CompareTurnSide>,
    /// Status, verdicts or outputs differ, or a side is missing.
    pub differs: bool,
}

/// `GET /api/sessions/compare?left=&right=`: two sessions of one flow, settings that differ first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionCompareResponse {
    pub flow_id: FlowId,
    pub left: CompareSessionSide,
    pub right: CompareSessionSide,
    pub setting_differences: Vec<SettingDifference>,
    pub turns: Vec<ComparedTurn>,
    /// A session kept no settings snapshot (it launched before snapshots existed), so the
    /// settings cannot be told apart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub settings_unknown: bool,
}

/// A part of the shareable report that the person may leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ShareableReportPart {
    Summary,
    Documents,
    Diffs,
    Timeline,
    Replay,
    Screenshots,
}

/// One part of the shareable report with how much it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ShareableReportSection {
    pub part: ShareableReportPart,
    pub items: u32,
    #[specta(type = specta_typescript::Number)]
    pub bytes: u64,
}

/// `POST /api/sessions/{id}/shareable-report/preview`: the parts the report can hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ShareableReportPreview {
    pub sections: Vec<ShareableReportSection>,
}

/// `POST /api/sessions/{id}/shareable-report`: the parts to leave out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ShareableReportRequest {
    #[serde(default)]
    pub exclude: Vec<ShareableReportPart>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionAssetRecord {
    pub id: String,
    pub filename: String,
    pub kind: AssetKind,
    pub mime: String,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    pub turn_id: Option<TurnId>,
    pub producer_agent: String,
    pub blake3_hash: Option<Blake3Hash>,
    pub preview_url_or_path: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

/// One linked folder of a session and where its work goes: the session folder target, kept in
/// the workspace store (`session_folders`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionFolderBinding {
    pub folder_id: String,
    /// The user's branch deliveries go to; the session branch was made from it at launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_branch: Option<String>,
    /// `prometheon/session-<8hex>` (`session_branch_name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopySessionDocsRequest {
    pub folder_id: String,
    /// `SessionDocumentItem::relative_path`s to copy; all when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_subdir: Option<String>,
    /// The user confirmed replacing files that already exist in the folder. Without it a copy
    /// that would replace any file writes nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite: Option<bool>,
    /// The existing files the user confirmed replacing: exactly those, or 409 and no write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_overwrite: Option<Vec<String>>,
}

/// A copy is all or nothing; the copied files are left uncommitted for the user.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CopySessionDocsResponse {
    pub folder_id: String,
    pub written_paths: Vec<String>,
    /// Files that already exist and need `overwrite`; when present nothing was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing_paths: Option<Vec<String>>,
}

/// What runs on its own while YOLO is on. Missing fields fall back to the flow's settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct YoloConfig {
    /// Gates that resolve as approved without the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_resolve_gates: Option<Vec<GateKind>>,
    /// Let an agent of the flow answer questions meant for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_answer_questions: Option<bool>,
}

/// Who writes a session's cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CardsBy {
    Agents,
    User,
}

/// A file the user hands to a session at launch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionAttachment {
    pub name: String,
    pub path: String,
    pub kind: AssetKind,
    /// Set once the file is stored in the workspace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<Blake3Hash>,
}

/// A change to one node's agent for this session only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionNodeOverride {
    pub node_id: NodeId,
    pub changes: AgentOverride,
}

/// What a session was launched with. Written once at launch and never changed, so later
/// edits to the flow or the project leave a running session as it started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionLaunchSnapshot {
    /// The validated flow as it was at launch.
    pub flow: FlowConfigFile,
    /// Steps left out by their `skippable_when` condition.
    pub skipped_step_ids: Vec<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yolo: Option<YoloConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<NonZeroU32>,
    /// The repeat the start chose; `None` means the flow's (`flow.repeat`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<FlowRepeat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards_by: Option<CardsBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_is_spec: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_folder_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_inputs: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_overrides: Option<Vec<SessionNodeOverride>>,
    /// Every node that is off for this session: turned off by the flow, the project or the
    /// launch, less those the session turned back on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_node_ids: Option<Vec<NodeId>>,
    /// Only the nodes the user turned off in the launch form; the next launch starts from these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_disabled_node_ids: Option<Vec<NodeId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<SessionAttachment>>,
    /// How many cards run at once, resolved at launch from the project and the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_parallel_cards: Option<NonZeroU32>,
    /// The YOLO switches resolved at launch (chosen, project, flow, user); turning YOLO on
    /// later with none logged uses these. Absent on sessions launched before it was stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_yolo: Option<YoloConfig>,
    /// Every flow the top session's flow steps run, at any depth, as it was when the top session
    /// started. Set on the top session only; a child takes its flow from its top's list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree_flows: Option<Vec<crate::FrozenTreeFlow>>,
    /// The values the flow takes, by name (`given.<name>`), as the session was given them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_values: Option<BTreeMap<String, String>>,
    /// The project's art direction as it was at launch; a later edit never reaches this
    /// session. Absent on sessions launched before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art_direction: Option<crate::ArtDirection>,
    #[specta(type = specta_typescript::Number)]
    pub launched_at_utc_ms: i64,
}

/// One finding of the checks run before a session launches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionPreflightCheck {
    pub id: String,
    pub status: FolderPreflightStatus,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

/// The answer to a preflight of a `CreateSessionRequest`. A session launches only when no
/// check failed; warnings are shown and launch goes on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionPreflightReport {
    pub can_launch: bool,
    pub skipped_step_ids: Vec<StepId>,
    pub checks: Vec<SessionPreflightCheck>,
    /// The nodes the start turns off because they cannot work on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_disabled_nodes: Option<Vec<crate::AutoDisabledNode>>,
}

/// The answer to `POST /api/sessions/preflight`: the checks, the choices of the latest prior
/// session of this project and flow, and the flow's entry inputs to fill in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionPreflightResponse {
    pub report: SessionPreflightReport,
    pub defaults: CreateSessionRequest,
    pub inputs: Vec<FlowInputBindingDef>,
    /// The writable Git folders without a Git identity: a launch of this code flow answers 422
    /// `missing_git_identity` with the same commands to copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_git_identity: Option<Vec<crate::MissingGitIdentity>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct Session {
    pub id: SessionId,
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    pub project_name: String,
    pub title: String,
    pub brief: String,
    pub status: SessionStatus,
    pub yolo_enabled: bool,
    pub delivered_round: u32,
    pub current_round: u32,
    pub delivery_policy: DeliveryPolicy,
    pub commit_author_mode: CommitAuthorMode,
    pub active_turn_id: Option<TurnId>,
    pub linked_run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_id: Option<SpecId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_spec_turn: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_optional_steps: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_bindings: Option<Vec<SessionFolderBinding>>,
    /// What the session was launched with; missing on sessions created before launch
    /// snapshots existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_snapshot: Option<SessionLaunchSnapshot>,
    /// The agents' prompts, models and efforts and the flow's settings as they were resolved at
    /// launch, kept so two sessions of a flow can be compared after later edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_snapshot: Option<SessionSettingsSnapshot>,
    /// Why the session is `Pausing` or `Paused`; cleared when it resumes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<PauseReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub paused_at_utc_ms: Option<i64>,
    /// When a `Paused` session's work actually stopped: stamped as it becomes `Paused` (after its
    /// last running CLI run finished, which `paused_at_utc_ms`, the time the pause was asked, does
    /// not wait for); cleared when it resumes. Missing on sessions paused before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub work_stopped_at_utc_ms: Option<i64>,
    /// CLI runs still finishing while the session is `Pausing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finishing_runs_count: Option<u32>,
    /// When the user finished the session; the only sign that they did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub finished_by_user_at_utc_ms: Option<i64>,
    /// Limits that pause the session; missing means the defaults of the flow and the app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard_limits: Option<SessionGuardLimits>,
    /// The cards that keep the session `BlockedNeedsYou`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_by: Option<Vec<CardId>>,
    /// Where the session holds before work starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakpoints: Option<Vec<BreakpointTarget>>,
    /// Hold before every node, one node at a time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_mode: Option<bool>,
    /// The trigger that started the session; missing when a person started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_attribution: Option<TriggerAttribution>,
    /// What a restart does to this session; missing means the app's `after_restart` setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_restart: Option<AfterRestartPolicy>,
    /// The YOLO switches in force while `yolo_enabled`; missing when YOLO is off and on
    /// sessions created before the switches were kept with the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yolo: Option<YoloConfig>,
    /// How many cards the session's per-card steps run at once, as the person chose it on the
    /// Plan (1 to [`crate::settings::MAX_CHOSEN_PARALLEL_CARDS`]): it wins over the step's own
    /// number and the launch default, from the next card picked on. Missing: not chosen. Kept in
    /// the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel_cards: Option<NonZeroU32>,
    /// When the first Done card of this top-level session reached a target branch. Set once
    /// and never changed; kept in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub first_version_at_utc_ms: Option<i64>,
    /// The YOLO switches resolved when a session without a launch snapshot (a custom
    /// session) was created, the user's settings included; turning YOLO on later uses them,
    /// so a later change in Settings never changes a session that already started (D-066).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_yolo: Option<YoloConfig>,
    /// The documents passed step checks have locked, oldest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protected_documents: Option<Vec<ProtectedDocumentSnapshot>>,
    /// Some turn's output went on without a passing check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_unchecked: Option<bool>,
    /// Who works in the round going on. Kept in the workspace store; the session driver writes
    /// it when a round starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_team: Option<crate::RoundTeamSummary>,
    /// The estimate made when the plan was first ready, kept to compare against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_estimate: Option<crate::session_runtime::SessionEstimate>,
    /// The latest estimate, recomputed as cards finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_estimate: Option<crate::session_runtime::SessionEstimate>,
    /// The appetite the user chose; missing means `Auto`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appetite: Option<AppetiteChoice>,
    /// The size the session is held to: the chosen one, or for `Auto` the one the
    /// specification's `Size:` line names. Never `Auto`; missing until it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_appetite: Option<AppetiteChoice>,
    /// When active work went past the appetite and the user was told. Set once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub appetite_warned_at_utc_ms: Option<i64>,
    /// What changes while the session repeats its rounds; missing on a session that does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_state: Option<SessionRepeatState>,
    /// Why and where the session stopped: set with `Stopped` and `StoppedAtLimit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<SessionStop>,
    /// The session whose flow step started this one; missing on a top session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_of: Option<crate::ChildSessionLink>,
    /// The flow's nodes that work on cards now. Filled when the session is read, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_nodes: Option<Vec<crate::ActiveNodeState>>,
    /// Why each card whose latest attempt failed did, by card id. Filled when the session is
    /// read (and for "Needs you"), from the cards' checkpoints; never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_failures: Option<Box<BTreeMap<CardId, crate::FailureInfo>>>,
    /// The check commands offered for folders that have none ([`SessionFolderOffer`]), written by
    /// the session's driver; the delivery status shows one only while its folder still has none.
    /// Boxed, as `card_failures` is, so a session held across a driver's await stays small.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_offers: Option<Box<Vec<SessionFolderOffer>>>,
    pub turns: Vec<SessionTurn>,
    pub cards: Vec<SessionCard>,
    pub timeline: Vec<SessionTimelineSpan>,
    pub assets: Vec<SessionAssetRecord>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
    /// When the session was archived; missing means it is not. Archived sessions leave the
    /// everyday lists and keep everything they hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
    /// When the session was deleted; missing means it is not. A deleted session stays in Recently
    /// Deleted for 7 days and can be restored until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub deleted_at_utc_ms: Option<i64>,
}

// ─── 5. HOME "NEEDS YOU" ATTENTION & SESSION MUTATION REQUESTS ──────────────

/// What an item of "Needs you" is about. One kind per record that says "this waits for the
/// person"; a kind is added with the feature that builds its record, never before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum AttentionKind {
    /// An open gate waits for a decision: cards to select, a card or an output to review,
    /// a fix or a delivery to approve. Which one is `AttentionItem::gate`'s `kind`; a card
    /// in Human review that no gate holds is of this kind too.
    HumanReviewGate,
    /// A turn waits for the person and no gate, question or failed check says why.
    TurnWaitingForYou,
    BlockedCard,
    /// A turn failed, or its check failed with no retry left.
    FailedTurn,
    /// Agents asked the person: one item per card that waits for answers, and one per turn
    /// for the questions that belong to no card, however many questions wait there.
    AgentQuestion,
    /// A quota window kept on an agent is nearly used up. It informs and waits for nothing.
    QuotaWarning,
    /// An agent's model is no longer listed by its harness catalog (no session attached).
    ModelRemoved,
    /// A session holds at a breakpoint before a node runs.
    BreakpointReached,
    /// A trigger fired but did not start its session (failed checks or its daily ceiling).
    BlockedTrigger,
    /// A session's active work went past its appetite. Work goes on; the user is told once.
    AppetiteExceeded,
    /// A session is paused (by the person, a restart, a stop of everything, a limit or a
    /// failure) and goes on only when the person resumes it.
    SessionPaused,
    /// The latest delivery of a session's work into a folder's target branch did not go
    /// through (a conflict, or a refusal with its reason): the work waits on the session's
    /// branch.
    DeliveryWaiting,
    /// A CLI is held in a project (out of quota, down or logged out): the work that needs
    /// it waits until it answers again or the person gives that work another model.
    QuotaExhausted,
    /// A custom agent's program was never read and approved by the person, or changed since.
    UnreadProgram,
    /// A flow holds code nodes whose script the person has not read and approved.
    UnreadCodeNode,
    /// An agent asked the person to make a picture and hand it in: one item per request, and
    /// the card or turn it stands for gives no item of its own.
    PictureWanted,
}

/// One row of "Needs you". Derived, never stored: it is there while its record waits and gone
/// when that record is settled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AttentionItem {
    /// Stable while the same thing waits, and unique across every workspace.
    pub id: String,
    pub kind: AttentionKind,
    /// Empty when the item belongs to no session (a trigger, an agent, a flow, a held CLI).
    pub session_id: SessionId,
    pub session_title: String,
    pub project_id: Option<ProjectId>,
    pub project_name: String,
    pub turn_id: Option<TurnId>,
    pub card_code: Option<String>,
    pub sentence: String,
    pub action_label: String,
    #[specta(type = specta_typescript::Number)]
    pub waiting_since_utc_ms: i64,
    /// The open gate the item waits on, with the version a decision is sent against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<crate::session_runtime::OpenGate>,
    /// The held trigger a `BlockedTrigger` item is about, so the UI opens it without
    /// reading the item's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_id: Option<crate::triggers::TriggerId>,
    /// The held breakpoint a `BreakpointReached` item is about, so the UI opens its
    /// inspector without reading the item's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakpoint_id: Option<crate::session_runtime::BreakpointId>,
    /// Why it waits, in words a person understands, when `sentence` does not say it: the
    /// failure, the refusal, the first question, the check that held a trigger back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The card the item is about (`card_code` is what the person reads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// The agent to open for `ModelRemoved`, `UnreadProgram` and `QuotaWarning`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    /// The CLI of a `QuotaExhausted` or `ModelRemoved` item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<crate::HarnessId>,
    /// The flow to open for `UnreadCodeNode`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    /// For a row of a session inside another (`Session.child_of`): the top session of its
    /// tree. Missing for a top session and for a row of no session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_session_id: Option<SessionId>,
    /// For a row of a session inside another: the titles of the sessions above it, the top
    /// first and its parent last (`ChildSessionLink::session_path`), so "Needs you" names the
    /// path to it. A session above that the list was not given (it ended) reads `…`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_path_titles: Option<Vec<String>>,
    /// Why the turn failed, on a `FailedTurn` row of a turn that failed; why the card's work
    /// failed, on a `BlockedCard` row of a card whose latest attempt failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<crate::FailureInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateSessionTurnInput {
    pub title: String,
    pub round: u32,
    pub requires: String,
    pub output_spec: TurnOutputSpec,
    pub human_gate: bool,
    pub loop_label: Option<String>,
    pub agent_names: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct CreateSessionRequest {
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    pub project_name: Option<String>,
    pub title: String,
    pub brief: String,
    pub yolo_enabled: bool,
    pub turns: Vec<CreateSessionTurnInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_policy: Option<DeliveryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_author_mode: Option<CommitAuthorMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_node_ids: Option<Vec<NodeId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_id: Option<SpecId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_spec_turn: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_optional_steps: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_bindings: Option<Vec<SessionFolderBinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yolo: Option<YoloConfig>,
    /// The most rounds a session with a per-card step runs while cards are left; at the cap it
    /// ends `StoppedAtLimit` and asks nothing. `None` keeps the flow's limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<NonZeroU32>,
    /// How this session repeats, in place of the flow's whole `repeat`; `None` keeps the flow's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<FlowRepeat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cards_by: Option<CardsBy>,
    /// The brief is a finished spec, so steps `skippable_when` `input_is_spec` are left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_is_spec: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_folder_ids: Option<Vec<String>>,
    /// Values for the flow's entry inputs, by input name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_inputs: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_overrides: Option<Vec<SessionNodeOverride>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<SessionAttachment>>,
    /// Start with the breakpoints of the latest earlier session of this project and flow;
    /// missing means yes. A session a trigger starts never has any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carry_over_breakpoints: Option<bool>,
    /// The target branch chosen at launch, by folder id: one of the session's folders and one
    /// of its local branches (never an app branch). It wins over `folder_bindings`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_target_branches: Option<BTreeMap<String, String>>,
    /// Branches to make when the session starts, by folder id: each one becomes its folder's
    /// target, made at its start branch's commit without switching any checkout. A folder named
    /// here is not also in `folder_target_branches`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_new_branches: Option<BTreeMap<String, crate::NewTargetBranch>>,
    /// How much work the session is held to; missing means `Auto` (the team sizes it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appetite: Option<AppetiteChoice>,
    /// Values for what the flow takes (`FlowInterfaceDef::takes`), by name (`given.<name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given_values: Option<BTreeMap<String, String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateSessionRequest {
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    pub status: Option<SessionStatus>,
    pub yolo_enabled: Option<bool>,
    pub delivered_round: Option<u32>,
    pub current_round: Option<u32>,
    pub delivery_policy: Option<DeliveryPolicy>,
    pub commit_author_mode: Option<CommitAuthorMode>,
    pub active_turn_id: Option<TurnId>,
    /// What a restart does to this session, over the app's `after_restart` setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_restart: Option<AfterRestartPolicy>,
    /// How many cards run at once from the next card picked on (`Session::max_parallel_cards`);
    /// above [`crate::settings::MAX_CHOSEN_PARALLEL_CARDS`] it is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel_cards: Option<NonZeroU32>,
    /// `true`: the session goes back to each step's own number of cards at once (clears
    /// `Session::max_parallel_cards`). Refused together with `max_parallel_cards`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_max_parallel_cards: Option<bool>,
}

/// Changes what YOLO does for a running session; `yolo` replaces the earlier switches in full.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateSessionYoloRequest {
    pub yolo: YoloConfig,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateSessionTurnRequest {
    pub title: Option<String>,
    pub round: Option<u32>,
    pub requires: Option<String>,
    pub output_spec: Option<TurnOutputSpec>,
    pub human_gate: Option<bool>,
    pub loop_label: Option<String>,
    pub status: Option<TurnStatus>,
    pub add_output: Option<TurnOutputRecord>,
    pub add_conversation: Option<TurnConversationItem>,
    pub add_activity: Option<String>,
}

/// A change to one step of a session before it runs (`PATCH /api/sessions/{id}/steps/{step_id}`).
/// What is set replaces the step's value in the flow as the session launched it, which the
/// session's driver reads again; a step that started, finished or was skipped is not changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateSessionStepRequest {
    /// The name later steps read its output by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_kind: Option<OutputKind>,
    /// Whether the step may end without its output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_optional: Option<bool>,
    /// How many talking turns its agents take: `0` for none (one pass each), else
    /// [`MIN_CONVERSATION_TURNS`] to [`MAX_CONVERSATION_TURNS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_turns: Option<u32>,
    /// How much it takes of each value in its reach, all of them; empty takes all of each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<crate::StepInputDef>>,
    /// New handoffs into or out of the step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_links: Option<Vec<StepLinkAdd>>,
    /// Handoffs into or out of the step to take away, by connection id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_link_ids: Option<Vec<String>>,
    /// How a handoff into or out of the step hands its output over, by connection id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_handoffs: Option<Vec<StepHandoffSet>>,
    /// New talk lines between two of the step's agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_talk_lines: Option<Vec<StepTalkAdd>>,
    /// Talk lines between the step's agents to take away, by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove_talk_line_ids: Option<Vec<String>>,
}

/// The fewest talking turns a conversation step takes.
pub const MIN_CONVERSATION_TURNS: u32 = 2;
/// The most talking turns a conversation step takes.
pub const MAX_CONVERSATION_TURNS: u32 = 20;

/// A handoff from the node `from_node` to the node `to_node`; one of them is in the step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StepLinkAdd {
    pub from_node: NodeId,
    pub to_node: NodeId,
    /// `None` hands over a brief.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_mode: Option<crate::HandoffMode>,
}

/// How the handoff `link_id` hands its output over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StepHandoffSet {
    pub link_id: String,
    pub handoff_mode: crate::HandoffMode,
}

/// A talk line between two agents of the step; `None` lets either ask the other.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StepTalkAdd {
    pub from_node: NodeId,
    pub to_node: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<crate::TalkDirection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CreateSessionCardRequest {
    pub code: Option<String>,
    pub title: String,
    pub brief: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<String>,
    pub column: BoardColumn,
    pub group_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    pub tags: Vec<String>,
    pub depends_on_codes: Vec<String>,
    pub assigned_agent_name: Option<String>,
    pub author_name: Option<String>,
    pub round: Option<u32>,
    pub size: Option<CardSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_draft: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdateSessionCardRequest {
    pub title: Option<String>,
    pub brief: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<String>,
    pub column: Option<BoardColumn>,
    pub group_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    pub tags: Option<Vec<String>>,
    pub depends_on_codes: Option<Vec<String>>,
    pub assigned_agent_name: Option<String>,
    pub size: Option<CardSize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_unfinished_branch: Option<bool>,
    /// Puts the card off for later (`true`) or back in the plan (`false`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<bool>,
    /// Ticks (`true`) or unticks (`false`) the card in advance at the next selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preselected: Option<bool>,
    /// Accepts a chat draft card (`false` clears `card.chat_draft = None`) or marks it (`true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_draft: Option<bool>,
    /// Clears `card.pending_chat_return` (`true`) without stopping the card's running work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismiss_chat_return: Option<bool>,
}

// ─── 6. DECLARATIVE SESSION TEMPLATES & STRUCTURED PM CARD SYNC ──────────────

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTemplateTurnDef {
    pub id: String,
    pub order_index: u32,
    pub round: u32,
    pub title: String,
    pub requires: String,
    pub output_spec: TurnOutputSpec,
    pub human_gate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_label: Option<String>,
    #[serde(default)]
    pub agent_ids: Vec<AgentId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTemplateConfigFile {
    pub schema_version: u32,
    pub template_id: String,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    pub delivery_policy: DeliveryPolicy,
    pub commit_author_mode: CommitAuthorMode,
    pub yolo_default: bool,
    pub turns: Vec<SessionTemplateTurnDef>,
    /// Position in lists. Files without it follow, ordered by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
    /// Keys this version does not know, kept as they were (Rust-only).
    #[serde(flatten, skip_serializing_if = "crate::storage::UnknownKeys::is_empty")]
    #[specta(skip)]
    pub extra: crate::storage::UnknownKeys,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionTemplateDocument {
    pub template_id: String,
    pub file_path: String,
    pub has_cards_contract: bool,
    pub config: SessionTemplateConfigFile,
    pub raw_json: String,
    /// The plugin this template comes from, when a plugin contributes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_plugin_id: Option<PluginId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StructuredCardDraft {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub title: String,
    pub brief: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub depends_on_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    /// The size the author gave. Missing: a new card gets the default size and an existing
    /// card keeps its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<CardSize>,
    /// The author puts the card off: it is on the board, in no wave and not preselected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncTurnCardsRequest {
    pub author_name: String,
    pub cards: Vec<StructuredCardDraft>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviseSessionSpecRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_id: Option<SpecId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown_body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents: Option<Vec<SpecDocument>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_cards: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ReviseSessionSpecResponse {
    pub session: Session,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_turn_id: Option<TurnId>,
    pub reopened_turn_ids: Vec<TurnId>,
    pub preserved_card_ids: Vec<CardId>,
    pub replaced_card_ids: Vec<CardId>,
}

// ─── 7. INLINE CARD DIFF REVIEW COMMENTS (EPC-008 FTR-COMMENT) ───────────────

/// Which side of a card's diff an inline review comment is anchored to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum ReviewCommentSide {
    Old,
    New,
}

/// Lifecycle of an inline review comment: held as `Draft` until the card is sent back,
/// then promoted to `Open`, and `Resolved` once addressed or dismissed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum ReviewCommentState {
    Draft,
    Open,
    Resolved,
}

/// Whether an inline review comment's quoted lines still match at a unique place in the
/// current diff (`Anchored`) or moved ambiguously / disappeared (`LineChanged`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum ReviewCommentAnchorStatus {
    Anchored,
    LineChanged,
}

/// A line-anchored comment left during review on a card's diff, or on the change a step made
/// in a round, stored per workspace in `review_comments`. It has exactly one subject: a card
/// (`card_id`), or a step in a round (`turn_id` and `round`). A comment on a picture, a sound
/// or a video also names the asset (`asset_id`) and the place in it (`media_anchor`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ReviewComment {
    pub id: ReviewCommentId,
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// The step whose change in `round` the comment is on, for a comment without a card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    pub folder_id: String,
    pub commit_sha: String,
    pub path: String,
    pub side: ReviewCommentSide,
    pub start_line: u32,
    pub end_line: u32,
    /// The quoted lines from the diff, joined with `\n`.
    pub line_text: String,
    pub body: String,
    pub state: ReviewCommentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer_answer: Option<String>,
    pub anchor_status: ReviewCommentAnchorStatus,
    #[specta(type = specta_typescript::Number)]
    pub created_at_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub updated_at_ms: i64,
    /// The kept asset a media comment is pinned on. None: a comment on lines of text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<crate::AssetCatalogId>,
    /// Where on the asset the comment is pinned; then the lines are `0`/`0` and `line_text` is
    /// empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_anchor: Option<crate::MediaCommentAnchor>,
}

/// Request body to add a new draft inline review comment on a card's diff.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct NewReviewComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    pub commit_sha: String,
    pub path: String,
    pub side: ReviewCommentSide,
    pub start_line: u32,
    pub end_line: u32,
    pub line_text: String,
    pub body: String,
    /// The kept asset to pin the comment on. None: a comment on lines of text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_id: Option<crate::AssetCatalogId>,
    /// Where on the asset the comment is pinned; then the lines are `0`/`0` and `line_text` is
    /// empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_anchor: Option<crate::MediaCommentAnchor>,
}

/// Request body to edit an existing inline review comment's text or state.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReviewCommentPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<ReviewCommentState>,
}

// ─── 8. ROUND DASHBOARD PINS & POINTS ───────────────────────────────────────

/// One persisted round dashboard observation for a session (workspace store `dashboard_points`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DashboardPointRecord {
    pub session_id: SessionId,
    pub round: u32,
    pub pin_name: String,
    pub value_json: String,
    pub value_kind: DashboardValueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_version_id: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub recorded_at_utc_ms: i64,
}

/// One active pin displayed on a session's Round Dashboard (from the flow's `default_pins`
/// or pinned interactively by the user).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionDashboardPin {
    pub pin_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    pub is_default: bool,
    #[specta(type = specta_typescript::Number)]
    pub pinned_at_utc_ms: i64,
}

/// Round Dashboard payload for a session: active pins, recorded points across rounds, and
/// unpinned KPI names retained in the recent backfill window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionDashboardResponse {
    pub session_id: SessionId,
    pub pins: Vec<SessionDashboardPin>,
    pub points: Vec<DashboardPointRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_unpinned_kpis: Vec<String>,
}

/// Request body to pin a KPI or metric on a session's Round Dashboard.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PinDashboardMetricRequest {
    pub pin_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

// ─── TEST RUN RESULTS (EPC-008 FTR-RESULTS) ─────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TestRunnerFormat {
    JunitXml,
    Pytest,
    Vitest,
    Jest,
    GoTest,
    CargoTest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TestCaseState {
    Failed,
    Passed,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TestCaseEntry {
    pub name: String,
    pub state: TestCaseState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TestIterationDelta {
    pub fixed: u32,
    pub broken: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TestRunReport {
    pub id: String,
    pub session_id: SessionId,
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    pub turn_id: TurnId,
    pub folder_id: String,
    pub iteration: u32,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runner_format: Option<TestRunnerFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub passed: bool,
    pub parsed: bool,
    pub total_count: u32,
    pub passed_count: u32,
    pub failed_count: u32,
    pub skipped_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<TestIterationDelta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output_hash: Option<Blake3Hash>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<String>,
    pub entries: Vec<TestCaseEntry>,
    #[specta(type = specta_typescript::Number)]
    pub recorded_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TestResultsResponse {
    pub runs: Vec<TestRunReport>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_pause_fields_are_optional_and_round_trip() -> Result<(), serde_json::Error> {
        let legacy = r#"{"id":"ses_1","project_id":null,"project_name":"A","title":"T",
            "brief":"","status":"Paused","yolo_enabled":false,"delivered_round":0,
            "current_round":1,"delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"turns":[],"cards":[],"timeline":[],
            "assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2}"#;
        let mut session: Session = serde_json::from_str(legacy)?;
        assert_eq!(
            (session.pause_reason.clone(), session.paused_at_utc_ms),
            (None, None)
        );
        assert_eq!(
            (session.finishing_runs_count, session.guard_limits),
            (None, None)
        );
        assert_eq!(session.work_stopped_at_utc_ms, None);
        assert!(!serde_json::to_string(&session)?.contains("pause_reason"));
        assert!(!serde_json::to_string(&session)?.contains("work_stopped_at_utc_ms"));
        // (status, its wire name): the states a pause and a cancel go through.
        for (status, wire) in [
            (SessionStatus::Pausing, "\"Pausing\""),
            (SessionStatus::Cancelled, "\"Cancelled\""),
            (SessionStatus::BetweenRounds, "\"BetweenRounds\""),
        ] {
            assert_eq!(serde_json::to_string(&status)?, wire);
            assert_eq!(serde_json::from_str::<SessionStatus>(wire)?, status);
        }
        session.status = SessionStatus::Pausing;
        session.pause_reason = Some(PauseReason::User);
        session.paused_at_utc_ms = Some(5);
        session.work_stopped_at_utc_ms = Some(7);
        session.finishing_runs_count = Some(2);
        session.guard_limits = Some(serde_json::from_str(r#"{"max_tokens":9000}"#)?);
        let back: Session = serde_json::from_str(&serde_json::to_string(&session)?)?;
        assert_eq!(back, session);
        Ok(())
    }

    #[test]
    fn breakpoints_step_mode_attention_and_override_audit_are_optional()
    -> Result<(), serde_json::Error> {
        let mut session: Session = serde_json::from_str(
            r#"{"id":"ses_1","project_id":null,"project_name":"A","title":"T","brief":"",
            "status":"Running","yolo_enabled":false,"delivered_round":0,"current_round":1,
            "delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"turns":[],"cards":[],"timeline":[],
            "assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2}"#,
        )?;
        assert!(session.breakpoints.is_none() && session.step_mode.is_none());
        let json = serde_json::to_string(&session)?;
        assert!(!json.contains("breakpoints") && !json.contains("step_mode"));
        session.breakpoints = Some(vec![BreakpointTarget::Node {
            node_id: NodeId::new("n1"),
        }]);
        session.step_mode = Some(true);
        let audit =
            r#"{"overrides":["edited_brief","manual_output"],"by":{"kind":"user"},"at_utc_ms":4}"#;
        session.timeline.push(serde_json::from_str(&format!(
            r#"{{"id":"s1","agent_name":"A","turn_id":null,"card_code":null,"kind":"Work",
            "label":"L","start_utc_ms":1,"end_utc_ms":2,"override_audit":{audit}}}"#
        ))?);
        let back: Session = serde_json::from_str(&serde_json::to_string(&session)?)?;
        assert_eq!(back, session);
        let execution: TurnAgentExecution = serde_json::from_str(&format!(
            r#"{{"agent_id":null,"agent_name":"A","agent_role":"R","model_label":"m",
            "status":"Done","duration_ms":0,"tokens":{{"input_tokens":0,"output_tokens":0}},
            "cached_tokens":0,"note":null,"consult_targets":[],"incomplete_metrics":false,
            "override_audit":{audit}}}"#
        ))?;
        assert_eq!(
            execution.override_audit.map(|a| a.overrides),
            Some(vec![
                crate::session_runtime::RunOverrideKind::EditedBrief,
                crate::session_runtime::RunOverrideKind::ManualOutput,
            ])
        );
        assert_eq!(
            serde_json::from_str::<AttentionKind>(r#""BreakpointReached""#)?,
            AttentionKind::BreakpointReached
        );
        Ok(())
    }

    #[test]
    fn yolo_blocking_fields_are_optional_and_round_trip() -> Result<(), serde_json::Error> {
        let session: Session = serde_json::from_str(
            r#"{"id":"ses_1","project_id":null,"project_name":"A","title":"T","brief":"",
            "status":"BlockedNeedsYou","yolo_enabled":true,"delivered_round":0,
            "current_round":1,"delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"blocked_by":["crd_1"],"turns":[],
            "cards":[],"timeline":[],"assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2}"#,
        )?;
        assert_eq!(session.status, SessionStatus::BlockedNeedsYou);
        assert_eq!(session.blocked_by, Some(vec![CardId::new("crd_1")]));
        let card: SessionCard = serde_json::from_str(
            r#"{"id":"crd_1","session_id":"ses_1","code":"C-1","title":"T","brief":"",
            "column":"Blocked","group_name":null,"tags":[],"depends_on_codes":[],
            "assigned_agent_name":null,"author_name":"QA","round":1,"iteration":1,
            "max_iterations":3,"size":"M","branch_name":null,"commits_count":0,
            "passed_qa_first_try":false,"sent_back_count":1,"total_tokens":0,
            "updated_at_utc_ms":1}"#,
        )?;
        // (card, what its JSON must contain): legacy cards stay unchanged on the wire.
        for (card, wire) in [
            (card.clone(), None),
            (
                SessionCard {
                    auto_approved: Some(false),
                    qa_passed: Some(false),
                    qa_not_passed_flag: Some(true),
                    ..card.clone()
                },
                Some("\"qa_not_passed_flag\":true"),
            ),
            (
                SessionCard {
                    later: Some(true),
                    preselected: Some(false),
                    ..card.clone()
                },
                Some("\"later\":true,\"preselected\":false"),
            ),
            (
                SessionCard {
                    chat_draft: Some(true),
                    pending_chat_return: Some("Hold on".to_owned()),
                    ..card
                },
                Some("\"chat_draft\":true,\"pending_chat_return\":\"Hold on\""),
            ),
        ] {
            let json = serde_json::to_string(&card)?;
            let optional = [
                "auto_approved",
                "qa_passed",
                "later",
                "preselected",
                "chat_draft",
                "pending_chat_return",
            ];
            assert_eq!(wire.is_none(), optional.iter().all(|k| !json.contains(k)));
            assert!(wire.is_none_or(|w| json.contains(w)));
            assert_eq!(serde_json::from_str::<SessionCard>(&json)?, card);
        }
        let meta: crate::FlowGraphUiMeta =
            serde_json::from_str(r#"{"turns":[],"is_template":false}"#)?;
        assert_eq!(meta.default_yolo, None);
        let req: UpdateSessionYoloRequest =
            serde_json::from_str(r#"{"yolo":{"auto_answer_questions":true}}"#)?;
        assert_eq!(req.yolo.auto_answer_questions, Some(true));
        assert_eq!(
            serde_json::to_string(&req)?,
            r#"{"yolo":{"auto_answer_questions":true}}"#
        );
        Ok(())
    }

    #[test]
    fn create_session_request_preserves_legacy_json_and_roundtrips_new_fields()
    -> Result<(), serde_json::Error> {
        let legacy: CreateSessionRequest = serde_json::from_str(
            r#"{
                "project_id": null,
                "project_name": "Alpha",
                "title": "Legacy Session",
                "brief": "Run without new fields",
                "yolo_enabled": false,
                "turns": []
            }"#,
        )?;
        assert_eq!(legacy.delivery_policy, None);
        assert_eq!(legacy.commit_author_mode, None);
        assert_eq!(legacy.disabled_node_ids, None);
        assert_eq!(legacy.spec_id, None);
        assert_eq!(legacy.spec_version, None);
        assert_eq!(legacy.skip_spec_turn, None);
        assert_eq!(legacy.skip_optional_steps, None);
        assert_eq!(legacy.max_rounds, None);
        assert_eq!(legacy.cards_by, None);
        assert_eq!(legacy.node_overrides, None);
        assert_eq!(legacy.attachments, None);

        let full = CreateSessionRequest {
            delivery_policy: Some(DeliveryPolicy::Manual),
            commit_author_mode: Some(CommitAuthorMode::UseGitConfig),
            disabled_node_ids: Some(vec![NodeId::from("node_skip")]),
            spec_id: Some(SpecId::new("spc_01TEST")),
            spec_version: Some(3),
            skip_spec_turn: Some(true),
            skip_optional_steps: Some(true),
            folder_bindings: Some(vec![SessionFolderBinding {
                folder_id: "fld_01TEST".to_owned(),
                target_branch: Some("main".to_owned()),
                session_branch: Some("prometheon/ses-1".to_owned()),
            }]),
            yolo: Some(YoloConfig {
                auto_resolve_gates: Some(vec![GateKind::ApproveOutput]),
                auto_answer_questions: Some(true),
            }),
            max_rounds: NonZeroU32::new(4),
            cards_by: Some(CardsBy::User),
            input_is_spec: Some(true),
            selected_folder_ids: Some(vec!["fld_01TEST".to_owned()]),
            named_inputs: Some(BTreeMap::from([("goal".to_owned(), "Ship it".to_owned())])),
            node_overrides: Some(vec![SessionNodeOverride {
                node_id: NodeId::from("node_a"),
                changes: AgentOverride {
                    effort: Some(crate::EffortId::from("high")),
                    ..AgentOverride::default()
                },
            }]),
            attachments: Some(vec![SessionAttachment {
                name: "mock.png".to_owned(),
                path: "/tmp/mock.png".to_owned(),
                kind: AssetKind::Image,
                hash: None,
            }]),
            ..legacy
        };
        let json = serde_json::to_string(&full)?;
        let decoded: CreateSessionRequest = serde_json::from_str(&json)?;
        assert_eq!(decoded, full);
        Ok(())
    }

    #[test]
    fn flow_step_skippable_when_is_optional_and_snake_case() -> Result<(), serde_json::Error> {
        let base = r#""id":"spec","order_index":0,"title":"Spec","description":"""#;
        for (extra, expected) in [
            ("", None),
            (
                r#","skippable_when":"input_is_spec""#,
                Some(crate::StepSkipCondition::InputIsSpec),
            ),
            (
                r#","skippable_when":"user_authored_cards""#,
                Some(crate::StepSkipCondition::UserAuthoredCards),
            ),
        ] {
            let step: crate::FlowTurnDef = serde_json::from_str(&format!("{{{base}{extra}}}"))?;
            assert_eq!(step.skippable_when, expected, "{extra}");
            let json = serde_json::to_string(&step)?;
            assert_eq!(json.contains("skippable_when"), expected.is_some());
        }
        Ok(())
    }

    #[test]
    fn flow_step_mode_fields_and_edge_condition_are_optional() -> Result<(), serde_json::Error> {
        let base = r#""id":"build","order_index":1,"title":"Build","description":"""#;
        for (extra, mode, prerequisites, max_cards) in [
            ("", None, None, None),
            (
                r#","step_mode":"per_card_loop","prerequisite_outputs":["cards"],"max_parallel_cards":3"#,
                Some(crate::StepMode::PerCardLoop),
                Some(vec!["cards".to_owned()]),
                NonZeroU32::new(3),
            ),
            (
                r#","step_mode":"standard""#,
                Some(crate::StepMode::Standard),
                None,
                None,
            ),
        ] {
            let step: crate::FlowTurnDef = serde_json::from_str(&format!("{{{base}{extra}}}"))?;
            assert_eq!(step.step_mode, mode, "{extra}");
            assert_eq!(step.prerequisite_outputs, prerequisites, "{extra}");
            assert_eq!(step.max_parallel_cards, max_cards, "{extra}");
            let json = serde_json::to_string(&step)?;
            assert_eq!(serde_json::from_str::<crate::FlowTurnDef>(&json)?, step);
            assert_eq!(json.contains("step_mode"), mode.is_some());
        }
        assert!(
            serde_json::from_str::<crate::FlowTurnDef>(&format!(
                r#"{{{base},"max_parallel_cards":0}}"#
            ))
            .is_err()
        );
        let edge_base = r#""id":"e1","source_node":"a","source_port":"out","target_node":"b","target_port":"in","kind":"Forward""#;
        for (extra, when) in [
            ("", None),
            (r#","when":"verdict == 'pass'""#, Some("verdict == 'pass'")),
        ] {
            let edge: crate::FlowEdge = serde_json::from_str(&format!("{{{edge_base}{extra}}}"))?;
            assert_eq!(edge.when.as_deref(), when, "{extra}");
            let json = serde_json::to_string(&edge)?;
            assert_eq!(serde_json::from_str::<crate::FlowEdge>(&json)?, edge);
        }
        Ok(())
    }

    #[test]
    fn session_checkpoint_roundtrips_per_card_and_whole_step() -> Result<(), serde_json::Error> {
        let whole_step: SessionCheckpoint = serde_json::from_str(
            r#"{"session_id":"ses_1","turn_id":"trn_1","attempt":1,"state":"running",
                "output_validation":[],"updated_at_utc_ms":7}"#,
        )?;
        assert_eq!(whole_step.card_id, None);
        assert_eq!(whole_step.state, CardExecutionState::Running);
        // A checkpoint written before the start commit was kept reads without one.
        assert_eq!(whole_step.base_sha, None);
        let per_card = SessionCheckpoint {
            card_id: Some(CardId::new("crd_1")),
            base_sha: Some("a".repeat(40)),
            folder_bases: None,
            attempt: NonZeroU32::MIN.saturating_add(1),
            state: CardExecutionState::Failed,
            run_id: Some(RunId::from("run_1")),
            error: Some("checks failed".to_owned()),
            output_validation: vec![OutputValidationRecord {
                expected_kind: OutputKind::Code,
                delivered_kind: None,
                passed: false,
                errors: Vec::new(),
                attempt: NonZeroU32::MIN,
            }],
            ..whole_step.clone()
        };
        for checkpoint in [whole_step, per_card] {
            let json = serde_json::to_string(&checkpoint)?;
            assert_eq!(
                serde_json::from_str::<SessionCheckpoint>(&json)?,
                checkpoint
            );
        }
        Ok(())
    }

    #[test]
    fn launch_snapshot_roundtrips_with_optional_choices() -> Result<(), serde_json::Error> {
        let snapshot: SessionLaunchSnapshot = serde_json::from_str(
            r#"{"flow":{"schema_version":1,"flow_id":"flow_a","name":"A","description":"",
                "is_template":false,"engine_class":"TurnRoundFlowEngine",
                "start_node":{"node_id":"start","label":"Start","position":{"x":0,"y":0}},
                "end_node":{"node_id":"end","label":"End","position":{"x":0,"y":0}},
                "turns":[],"inputs":[],"agents":[],"loops":[],"connections":[]},
                "skipped_step_ids":["spec"],"max_rounds":3,"cards_by":"user",
                "named_inputs":{"goal":"Ship it"},"launched_at_utc_ms":5}"#,
        )?;
        assert_eq!(snapshot.skipped_step_ids, vec![StepId::from("spec")]);
        assert_eq!(snapshot.max_rounds, NonZeroU32::new(3));
        assert_eq!(snapshot.yolo, None);
        assert_eq!(snapshot.art_direction, None);
        let json = serde_json::to_string(&snapshot)?;
        assert!(!json.contains("art_direction"), "{json}");
        assert_eq!(
            serde_json::from_str::<SessionLaunchSnapshot>(&json)?,
            snapshot
        );
        let with_art = SessionLaunchSnapshot {
            art_direction: Some(crate::ArtDirection {
                style: "Flat shading".to_owned(),
                ..crate::ArtDirection::default()
            }),
            ..snapshot
        };
        let json = serde_json::to_string(&with_art)?;
        assert_eq!(
            serde_json::from_str::<SessionLaunchSnapshot>(&json)?,
            with_art
        );
        Ok(())
    }

    #[test]
    fn card_and_copy_docs_preserve_legacy_json_and_roundtrip() -> Result<(), serde_json::Error> {
        let legacy_card: SessionCard = serde_json::from_str(
            r#"{
                "id": "crd_01LEGACY0000000000000000",
                "session_id": "ses_01LEGACY0000000000000000",
                "code": "C-1",
                "title": "Legacy Card",
                "brief": "No folder_id",
                "column": "Backlog",
                "group_name": null,
                "tags": [],
                "depends_on_codes": [],
                "assigned_agent_name": null,
                "author_name": "User",
                "round": 1,
                "iteration": 1,
                "max_iterations": 3,
                "size": "M",
                "branch_name": null,
                "commits_count": 0,
                "passed_qa_first_try": false,
                "sent_back_count": 0,
                "total_tokens": 0,
                "updated_at_utc_ms": 1700000000000
            }"#,
        )?;
        assert_eq!(legacy_card.folder_id, None);
        assert_eq!(legacy_card.group_id, None);

        let full_card = SessionCard {
            folder_id: Some("fld_01TEST".to_owned()),
            group_id: Some("grp_1".to_owned()),
            ..legacy_card
        };
        let card_json = serde_json::to_string(&full_card)?;
        assert_eq!(serde_json::from_str::<SessionCard>(&card_json)?, full_card);

        let legacy_draft: StructuredCardDraft = serde_json::from_str(
            r#"{
                "title": "Draft",
                "brief": "Body"
            }"#,
        )?;
        assert_eq!(legacy_draft.folder_id, None);
        assert_eq!(legacy_draft.group_id, None);

        let req = CopySessionDocsRequest {
            overwrite: None,
            confirm_overwrite: None,
            folder_id: "fld_01TEST".to_owned(),
            relative_paths: Some(vec!["plan.md".to_owned()]),
            target_subdir: Some("docs/session".to_owned()),
        };
        let req_json = serde_json::to_string(&req)?;
        assert_eq!(
            serde_json::from_str::<CopySessionDocsRequest>(&req_json)?,
            req
        );

        let resp = CopySessionDocsResponse {
            existing_paths: None,
            folder_id: "fld_01TEST".to_owned(),
            written_paths: vec!["docs/session/plan.md".to_owned()],
        };
        let resp_json = serde_json::to_string(&resp)?;
        assert_eq!(
            serde_json::from_str::<CopySessionDocsResponse>(&resp_json)?,
            resp
        );
        Ok(())
    }

    #[test]
    fn owner_route_fields_leave_old_sessions_unchanged_and_round_trip()
    -> Result<(), serde_json::Error> {
        let card = r#"{"id":"crd_1","session_id":"ses_1","code":"C-1","title":"T","brief":"",
            "column":"Backlog","group_name":null,"folder_id":"fld_1","tags":[],
            "depends_on_codes":[],"assigned_agent_name":null,"author_name":"PM","round":1,
            "iteration":0,"max_iterations":3,"size":"M","branch_name":null,"commits_count":0,
            "passed_qa_first_try":false,"sent_back_count":0,"total_tokens":0,
            "updated_at_utc_ms":1}"#;
        let old = format!(
            r#"{{"id":"ses_1","project_id":null,"project_name":"A","title":"T","brief":"",
            "status":"Running","yolo_enabled":false,"delivered_round":0,"current_round":1,
            "delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"turns":[],"cards":[{card}],
            "timeline":[],"assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2}}"#
        );
        let mut session: Session = serde_json::from_str(&old)?;
        assert_eq!(
            serde_json::to_value(&session)?,
            serde_json::from_str::<serde_json::Value>(&old)?
        );
        let team = r#"{"round":2,"members":[{"node_id":"dev","agent_name":"Dev","role":"owner","step_id":"code"},{"node_id":"qa","agent_name":"QA","role":"verifier"}],"off_round_node_ids":["docs"]}"#;
        session.round_team = Some(serde_json::from_str(team)?);
        if let Some(first) = session.cards.first_mut() {
            first.owner_tag = Some("a".to_owned());
        }
        let wire = serde_json::to_value(&session)?;
        assert_eq!(wire["cards"][0]["owner_tag"], "a");
        assert_eq!(
            wire["round_team"],
            serde_json::from_str::<serde_json::Value>(team)?
        );
        assert_eq!(serde_json::from_value::<Session>(wire)?, session);
        // (wire form): no folder, no round and no step write no key.
        for json in [
            r#"{"session_id":"ses_1","folder_id":"fld_1","routes":[{"tag":"a","node_id":"dev","agent_name":"Dev","step_id":"code"}]}"#,
            r#"{"session_id":"ses_1","routes":[{"tag":"a","node_id":"dev","agent_name":"Dev"}]}"#,
        ] {
            let routes: crate::AvailableRoutesResponse = serde_json::from_str(json)?;
            assert_eq!(serde_json::to_string(&routes)?, json);
        }
        let parsed: crate::RoundTeamSummary = serde_json::from_str(team)?;
        assert_eq!(serde_json::to_string(&parsed)?, team);
        let step = r#"{"id":"code","order_index":1,"title":"Code","description":""}"#;
        let mut turn: crate::FlowTurnDef = serde_json::from_str(step)?;
        assert_eq!(serde_json::to_string(&turn)?, step);
        turn.allow_off_round_consults = Some(true);
        let back = serde_json::to_string(&turn)?;
        assert!(
            back.ends_with(r#""allow_off_round_consults":true}"#),
            "{back}"
        );
        Ok(())
    }

    #[test]
    fn spec_check_fields_leave_old_sessions_unchanged_and_round_trip()
    -> Result<(), serde_json::Error> {
        let turn = r#"{"id":"trn_1","session_id":"ses_1","order_index":1,"round":1,
            "title":"Spec","requires":"","output_spec":{"requirement":"Required",
            "expected_kind":"Text","description":""},"human_gate":false,"loop_label":null,
            "status":"Done","started_at_utc_ms":null,"ended_at_utc_ms":null,"duration_ms":0,
            "tokens":{"input_tokens":0,"output_tokens":0},"agents":[],"outputs":[],
            "conversation":[],"activity":[]}"#;
        let old = format!(
            r#"{{"id":"ses_1","project_id":null,"project_name":"A","title":"T","brief":"",
            "status":"Running","yolo_enabled":false,"delivered_round":0,"current_round":1,
            "delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"turns":[{turn}],"cards":[],
            "timeline":[],"assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2}}"#
        );
        let mut session: Session = serde_json::from_str(&old)?;
        assert_eq!(
            serde_json::to_value(&session)?,
            serde_json::from_str::<serde_json::Value>(&old)?
        );
        let attempt = SpecCheckAttempt {
            attempt: NonZeroU32::MIN,
            checker_node_id: NodeId::from("checker"),
            passed: false,
            findings: vec![OutputFinding {
                severity: crate::FindingSeverity::Error,
                message: "No acceptance criteria".to_owned(),
                path: Some("docs/spec.md".to_owned()),
            }],
            checked_at_utc_ms: 3,
        };
        session.spec_unchecked = Some(true);
        session.protected_documents = Some(vec![ProtectedDocumentSnapshot {
            path: "docs/spec.md".to_owned(),
            content_hash: Blake3Hash::new("ab".repeat(32)),
            step_id: StepId::from("spec"),
            locked_at_utc_ms: 4,
        }]);
        if let Some(first) = session.turns.first_mut() {
            first.spec_checks = Some(vec![attempt.clone()]);
            first.spec_unchecked = Some(true);
        }
        let json = serde_json::to_string(&session)?;
        assert_eq!(serde_json::from_str::<Session>(&json)?, session);
        let event = crate::SessionEvent::SpecChecked {
            turn_id: TurnId::new("trn_1"),
            attempt,
            locked: session.protected_documents.clone(),
        };
        let wire = serde_json::to_value(&event)?;
        assert_eq!(wire["type"], "spec_checked");
        assert_eq!(wire["locked"][0]["path"], "docs/spec.md");
        assert_eq!(serde_json::from_value::<crate::SessionEvent>(wire)?, event);
        Ok(())
    }

    #[test]
    fn review_comment_wire_types_round_trip() -> Result<(), serde_json::Error> {
        let id = ReviewCommentId::generate();
        assert!(id.as_str().starts_with("cmt_"));
        let comment = ReviewComment {
            id,
            session_id: SessionId::new("ses_1"),
            card_id: Some(CardId::new("crd_1")),
            turn_id: None,
            round: None,
            folder_id: "fld_1".to_owned(),
            commit_sha: "abc1234".to_owned(),
            path: "src/lib.rs".to_owned(),
            side: ReviewCommentSide::New,
            start_line: 10,
            end_line: 12,
            line_text: "let a = 1;\nlet b = 2;\nlet c = 3;".to_owned(),
            body: "Extract a helper".to_owned(),
            state: ReviewCommentState::Draft,
            developer_answer: None,
            anchor_status: ReviewCommentAnchorStatus::Anchored,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
            asset_id: None,
            media_anchor: None,
        };
        let wire = serde_json::to_string(&comment)?;
        assert!(!wire.contains("developer_answer"));
        assert!(!wire.contains("turn_id") && !wire.contains("\"round\""));
        assert_eq!(serde_json::from_str::<ReviewComment>(&wire)?, comment);
        let on_step = ReviewComment {
            card_id: None,
            turn_id: Some(TurnId::new("trn_1")),
            round: Some(2),
            ..comment.clone()
        };
        let step_wire = serde_json::to_string(&on_step)?;
        assert!(!step_wire.contains("card_id"));
        assert_eq!(serde_json::from_str::<ReviewComment>(&step_wire)?, on_step);

        let answered = ReviewComment {
            state: ReviewCommentState::Open,
            developer_answer: Some("Extracted into helper().".to_owned()),
            anchor_status: ReviewCommentAnchorStatus::LineChanged,
            ..comment
        };
        assert_eq!(
            serde_json::from_str::<ReviewComment>(&serde_json::to_string(&answered)?)?,
            answered
        );

        let new_req = NewReviewComment {
            folder_id: None,
            commit_sha: "abc1234".to_owned(),
            path: "src/lib.rs".to_owned(),
            side: ReviewCommentSide::Old,
            start_line: 4,
            end_line: 4,
            line_text: "old()".to_owned(),
            body: "Why removed?".to_owned(),
            asset_id: None,
            media_anchor: None,
        };
        let new_json = serde_json::to_string(&new_req)?;
        assert!(!new_json.contains("folder_id"));
        assert_eq!(
            serde_json::from_str::<NewReviewComment>(&new_json)?,
            new_req
        );

        let patch = ReviewCommentPatch {
            body: None,
            state: Some(ReviewCommentState::Resolved),
        };
        assert_eq!(serde_json::to_string(&patch)?, r#"{"state":"Resolved"}"#);
        assert_eq!(
            serde_json::from_str::<ReviewCommentPatch>(r#"{"state":"Resolved"}"#)?,
            patch
        );
        Ok(())
    }

    #[test]
    fn dashboard_point_and_pin_contracts_round_trip() -> Result<(), serde_json::Error> {
        let minimal = DashboardPointRecord {
            session_id: SessionId::new("ses_1"),
            round: 1,
            pin_name: "coverage".to_owned(),
            value_json: "91.2".to_owned(),
            value_kind: DashboardValueKind::Number,
            unit: None,
            flow_version_id: None,
            recorded_at_utc_ms: 1_700_000_000_000,
        };
        let full = DashboardPointRecord {
            unit: Some("%".to_owned()),
            flow_version_id: Some("v3".to_owned()),
            ..minimal.clone()
        };
        let list_point = DashboardPointRecord {
            round: 2,
            pin_name: "top_risks".to_owned(),
            value_json: r#"["flake","latency"]"#.to_owned(),
            value_kind: DashboardValueKind::List,
            ..minimal.clone()
        };
        for (point, has_optional) in [(&minimal, false), (&full, true), (&list_point, false)] {
            let json = serde_json::to_string(point)?;
            assert_eq!(json.contains("\"unit\""), has_optional);
            assert_eq!(json.contains("\"flow_version_id\""), has_optional);
            assert_eq!(serde_json::from_str::<DashboardPointRecord>(&json)?, *point);
        }
        let resp = SessionDashboardResponse {
            session_id: SessionId::new("ses_1"),
            pins: vec![SessionDashboardPin {
                pin_name: "coverage".to_owned(),
                label: Some("Test Coverage".to_owned()),
                unit: Some("%".to_owned()),
                is_default: true,
                pinned_at_utc_ms: 1_700_000_000_000,
            }],
            points: vec![full, list_point],
            available_unpinned_kpis: vec!["build_secs".to_owned()],
        };
        assert_eq!(
            serde_json::from_str::<SessionDashboardResponse>(&serde_json::to_string(&resp)?)?,
            resp
        );
        let req = PinDashboardMetricRequest {
            pin_name: "build_secs".to_owned(),
            label: None,
            unit: Some("s".to_owned()),
        };
        assert_eq!(
            serde_json::from_str::<PinDashboardMetricRequest>(&serde_json::to_string(&req)?)?,
            req
        );
        Ok(())
    }

    #[test]
    fn card_kind_and_related_cards_leave_old_sessions_unchanged_and_round_trip()
    -> Result<(), serde_json::Error> {
        let card = r#"{"id":"crd_1","session_id":"ses_1","code":"C-1","title":"T","brief":"",
            "column":"Backlog","group_name":null,"tags":[],"depends_on_codes":[],
            "assigned_agent_name":null,"author_name":"PM","round":1,"iteration":0,
            "max_iterations":3,"size":"M","branch_name":null,"commits_count":0,
            "passed_qa_first_try":false,"sent_back_count":0,"total_tokens":0,
            "updated_at_utc_ms":1}"#;
        let old = format!(
            r#"{{"id":"ses_1","project_id":null,"project_name":"A","title":"T","brief":"",
            "status":"Running","yolo_enabled":false,"delivered_round":0,"current_round":1,
            "delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"turns":[],"cards":[{card}],
            "timeline":[],"assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2}}"#
        );
        let session: Session = serde_json::from_str(&old)?;
        let Some(parsed_card) = session.cards.first() else {
            panic!("expected one card");
        };
        assert_eq!(
            (parsed_card.kind, &parsed_card.related_card_ids),
            (None, &None)
        );
        assert_eq!(
            serde_json::to_value(&session)?,
            serde_json::from_str::<serde_json::Value>(&old)?
        );
        let card_json = serde_json::to_string(parsed_card)?;
        assert!(!card_json.contains("\"kind\"") && !card_json.contains("related_card_ids"));

        for (kind, wire, related) in [
            (CardKind::Work, "work", None),
            (
                CardKind::Integration,
                "integration",
                Some(vec![CardId::new("crd_2"), CardId::new("crd_3")]),
            ),
            (
                CardKind::Regression,
                "regression",
                Some(vec![CardId::new("crd_2")]),
            ),
            (CardKind::ConflictFix, "conflict_fix", None),
            (
                CardKind::FollowUp,
                "follow_up",
                Some(vec![CardId::new("crd_1")]),
            ),
        ] {
            let typed = SessionCard {
                kind: Some(kind),
                related_card_ids: related.clone(),
                ..parsed_card.clone()
            };
            let val = serde_json::to_value(&typed)?;
            assert_eq!(val["kind"], wire);
            assert_eq!(val.get("related_card_ids").is_some(), related.is_some());
            assert_eq!(serde_json::from_value::<SessionCard>(val)?, typed);
        }
        Ok(())
    }

    #[test]
    fn test_run_report_and_results_response_round_trip() -> Result<(), serde_json::Error> {
        let report = TestRunReport {
            id: "tr_01TEST".to_owned(),
            session_id: SessionId::new("ses_1"),
            run_id: RunId::new("run_1"),
            card_id: Some(CardId::new("crd_1")),
            turn_id: TurnId::new("trn_1"),
            folder_id: "fld_1".to_owned(),
            iteration: 2,
            command: "cargo test".to_owned(),
            runner_format: Some(TestRunnerFormat::CargoTest),
            exit_code: Some(1),
            passed: false,
            parsed: true,
            total_count: 2,
            passed_count: 1,
            failed_count: 1,
            skipped_count: 0,
            delta: Some(TestIterationDelta {
                fixed: 2,
                broken: 1,
            }),
            raw_output_hash: Some(Blake3Hash::new("abc123")),
            raw_output: None,
            entries: vec![
                TestCaseEntry {
                    name: "tests::fails".to_owned(),
                    state: TestCaseState::Failed,
                    duration_ms: Some(12),
                    message: Some("boom".to_owned()),
                },
                TestCaseEntry {
                    name: "tests::passes".to_owned(),
                    state: TestCaseState::Passed,
                    duration_ms: None,
                    message: None,
                },
            ],
            recorded_at_utc_ms: 1_700_000_000_000,
        };
        let resp = TestResultsResponse { runs: vec![report] };
        let json = serde_json::to_string(&resp)?;
        assert!(json.contains("\"cargo_test\""));
        assert!(!json.contains("raw_output\""));
        assert_eq!(serde_json::from_str::<TestResultsResponse>(&json)?, resp);
        Ok(())
    }
}
