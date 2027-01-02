//! Session runtime contracts.
//!
//! A session is the run of a flow. Everything that happens in it is a [`SessionEvent`]: a fact,
//! stored with a sequence number before anyone sees it. The pure session engine reads events
//! and answers with [`SessionCommand`]s; the driver carries those out, which produces the next
//! events. Screens are derived from the same log.
//!
//! This module holds types only. No logic, no I/O.

use std::{collections::BTreeMap, fmt, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::catalog::EstimateRange;
use crate::harness::AdapterErrorClass;
use crate::projects_agents::LoopGuardConfig;
use crate::{
    AgentConfigFile, AgentId, AgentInvocation, AgentOverride, AgentToolName, ArtifactRecord,
    AssetHandle, AssetOutputEvidence, AssetTry, AttentionKind, Blake3Hash, BoardColumn, CardId,
    CardSize, ChangeSetId, ComposedPromptBundle, CustomAgentKpi, CustomAgentReportedToolCall,
    DocumentSyncDirection, EffortId, FlowId, FlowSettings, FlowValue, GitIdentitySource,
    HandoffMode, HarnessId, InvocationBudgets, InvocationMove, LogStream, MergeOutcome, NodeId,
    OutputContract, OutputKind, OutputValidationRecord, PictureRequest, ProjectId,
    PromptPartRecord, ProtectedDocumentSnapshot, QuotaStatus, RoundEnding, RunEvent, RunId,
    RunStatus, SessionId, SessionStatus, SpecCheckAttempt, StopWhen, StructuredCardDraft,
    TokenUsage, ToolCallRecord, ToolGrantSet, TurnId, TurnStatus,
};

/// A step of a flow, as named in the flow definition (`FlowTurnDef::id`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct StepId(pub String);
crate::impl_branded_id!(StepId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct GateId(pub String);
crate::impl_branded_id!(GateId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct QuestionId(pub String);
crate::impl_branded_id!(QuestionId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct BreakpointId(pub String);
crate::impl_branded_id!(BreakpointId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct DeliveryId(pub String);
crate::impl_branded_id!(DeliveryId);

/// Who did something.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Actor {
    User,
    Agent {
        agent_id: AgentId,
    },
    /// The engine itself: a rule of the flow, an automatic approval, a timer.
    System,
}

/// When a flow step is left out at launch (`FlowTurnDef::skippable_when`). The step is
/// skipped only when the launch choice it names holds; otherwise it runs as declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StepSkipCondition {
    /// The session starts from a finished spec (`CreateSessionRequest::input_is_spec`).
    InputIsSpec,
    /// The user writes the cards (`CreateSessionRequest::cards_by` is `CardsBy::User`).
    UserAuthoredCards,
}

/// How a flow step runs (`FlowTurnDef::step_mode`). `None` on the step means `Standard`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StepMode {
    /// The step runs once over its whole input.
    #[default]
    Standard,
    /// The step runs once per card of its input, in waves of at most
    /// `FlowTurnDef::max_parallel_cards` cards.
    PerCardLoop,
}

/// A decision a session waits for. Which gates a step opens is declared in the flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum GateKind {
    /// Approve the output of a step or send it back.
    ApproveOutput,
    /// Choose which items of a step's output go on (the cards of a plan): the SelectCards gate.
    SelectItems,
    /// Approve one card's work or send it back: the CardReview gate.
    ApproveCard,
    /// Approve a fix proposed after a failed check: the ApproveFixes gate.
    ApproveFix,
    /// Confirm putting delivered work into the user's branch.
    ConfirmDelivery,
    /// Decide whether to go on after a limit stopped work.
    LimitDecision,
    /// Wait for the user before a turn starts (a step marked "wait for me").
    PreTurnWaitForMe,
    /// A human review node of the flow graph asks the user.
    NodeHumanReview,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum GateDecision {
    Approve,
    SendBack {
        note: String,
    },
    /// The ids of the chosen items, for `GateKind::SelectItems`.
    Select {
        item_ids: Vec<String>,
    },
    Stop,
}

/// The authoritative state of one open gate, kept in the workspace store's `session_gates`
/// table. `version` starts at 1 and grows by one on every change, so a decision sent against an
/// older version is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OpenGate {
    pub gate_id: GateId,
    pub session_id: SessionId,
    pub kind: GateKind,
    pub version: NonZeroU32,
    /// What the user is asked to decide, in one sentence.
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// The human review node that opened the gate, for `GateKind::NodeHumanReview`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[specta(type = specta_typescript::Number)]
    pub opened_at_utc_ms: i64,
    /// Why the gate closed without a decision (its turn was deleted or its session ended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_note: Option<String>,
    /// The step run that waits at a review node's gate; the run that replaces an interrupted
    /// one takes its gate over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    /// `Some(false)` when the gate cannot send back: no step of the session feeds the review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sends_back: Option<bool>,
}

/// Why a gate decision answers 409.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum GateConflictReason {
    /// The gate changed since the user saw it.
    Stale,
    /// The gate was already decided, or closed because its turn or session is gone.
    Closed,
    /// The decision does not fit the gate (a selection on a gate that chooses no cards).
    WrongKind,
    /// A turn change that would pass the turn's open gate (decide the gate first).
    GateOpen,
    /// The card still has open inline review comments; confirm approval to continue anyway.
    OpenComments,
    /// The decision names a round the session is no longer in (`gate_round_stale`).
    GateRoundStale,
}

/// The body of a 409 on a gate decision: the plain reason and the version the gate is at now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GateConflict {
    pub error: String,
    pub reason: GateConflictReason,
    pub current_version: NonZeroU32,
}

/// One decision on a gate, kept for good in the workspace store's `session_gate_decisions`
/// table: rows are never changed or deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GateDecisionRecord {
    pub gate_id: GateId,
    pub session_id: SessionId,
    /// The gate version the decision was made against.
    pub version: NonZeroU32,
    pub decision: GateDecision,
    pub by: Actor,
    #[specta(type = specta_typescript::Number)]
    pub decided_at_utc_ms: i64,
}

/// A decision on a gate (`POST /api/sessions/{id}/gates/{gate_id}/decide`), made against the
/// gate version the user saw: an older version or a gate already decided answers 409.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GateDecisionRequest {
    pub expected_version: NonZeroU32,
    pub decision: GateDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_open_comments: Option<bool>,
    /// The session's round the person saw the gate in; another round answers 409
    /// `gate_round_stale`. Absent: not checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
}

/// The cards chosen at a select-cards gate (`POST /api/sessions/{id}/gates/{gate_id}/select-cards`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SelectCardsRequest {
    pub expected_version: NonZeroU32,
    pub card_ids: Vec<CardId>,
    /// As [`GateDecisionRequest::round`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
}

/// Why a card changed column (`SessionEvent::CardMoved`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CardMoveReason {
    /// The card passed its steps and is done. Where a writable Git folder holds its work, that
    /// work is in the session branch; a plain folder or a card with no commits has no merge.
    Finished,
    /// A taken-back card was put back on the Backlog.
    Requeued,
    /// A blocked card went back to its agent to fix what kept it from being done (a merge
    /// that failed, a locked document it changed), and the card runs again. Also from Human
    /// review, when the merge after an approval conflicted.
    SentBackToFix,
    /// What kept the card from being done is the user's to fix: it waits in Blocked.
    MergeBlocked,
    /// A person returned the card to the Backlog.
    Returned,
    /// The card's unit started or was retried (from Backlog or Blocked to In progress).
    Started,
    /// The card's checker started (from In progress to To test).
    Checking,
    /// The checker rejected the card and its developer starts the next round (from To test to
    /// In progress).
    FindingsReturned,
    /// The card left its loop approved and a step or gate still reviews it (to Human review).
    PassedChecks,
    /// The card's loop ended without approval and a card gate waits (to Human review).
    ChecksNotPassed,
    /// Not passed, with no card gate: the card runs again next round (to the Backlog).
    NextRound,
    /// The card's run or its output check failed (to Blocked).
    Failed,
    /// A person sent the card back at its card gate (from Human review to In progress).
    SentBack,
    /// A prerequisite of the selected card is Blocked, gone or has left the selection (to
    /// Blocked).
    PrerequisiteBlocked,
}

/// A node of the session's flow that works on cards now. Never stored: the session read
/// derives it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ActiveNodeState {
    pub node_id: NodeId,
    pub card_ids: Vec<CardId>,
    pub active_count: u32,
}

/// How far a per-card turn's selected cards got this round. Never stored: the session read
/// derives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TurnCardProgress {
    /// The selected cards that have left the step's line: they are in Human review, Done or
    /// Blocked.
    pub moved_on: u32,
    /// The cards chosen for this round, less the cards returned to the Backlog in it.
    pub selected: u32,
}

/// One decision at a card's gate, as the card's review history shows it. Never stored: it is
/// read from `session_gate_decisions`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardReviewEntry {
    pub gate_id: GateId,
    pub round: u32,
    pub decision: GateDecision,
    pub by: Actor,
    #[specta(type = specta_typescript::Number)]
    pub decided_at_utc_ms: i64,
    /// The commit that merged the card after an approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
}

/// One review adviser's verdict for a card in a card-gating step, computed from the latest
/// run of the card's unit there when read and never stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardAdvice {
    pub step_id: StepId,
    pub node_id: NodeId,
    pub agent_label: String,
    pub approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finding: Option<String>,
    pub stops_yolo: bool,
    pub attempt: NonZeroU32,
}

/// The body of a request to return a card to the Backlog (`SessionCommand::ReturnCard`), with
/// an optional comment from the person who returned it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReturnCardRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
}

/// One dependency between two cards of a session, by card code: `card_code` waits for
/// `prerequisite_code` (an entry of the card's `depends_on_codes`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CardDependencyEdge {
    pub prerequisite_code: String,
    pub card_code: String,
}

/// Cards that may run together: every prerequisite of a card in wave `number` is Done or in
/// an earlier wave. Waves count from 1.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PlanWave {
    pub number: NonZeroU32,
    pub card_codes: Vec<String>,
}

/// A session's plan (`GET /api/sessions/{id}/plan`), computed from its cards on each read and
/// never stored. Done cards and cards put off for later are in no wave. Every rule the Plan view
/// shows is decided here, so the UI repeats none of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionPlanResponse {
    pub session_id: SessionId,
    pub waves: Vec<PlanWave>,
    pub edges: Vec<CardDependencyEdge>,
    /// The longest chain of dependent cards still to do, first prerequisite first (the engine's
    /// longest chain; one name on the wire).
    pub critical_path_codes: Vec<String>,
    /// How many cards may run at once: the per-card step's `max_parallel_cards`, else the
    /// session's default. `None` when no step runs one card at a time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel_cards: Option<NonZeroU32>,
    /// Cards put off for later (`SessionCard::later`) and the cards that wait on them, in no
    /// wave.
    pub later_codes: Vec<String>,
    /// Cards still to do that wait, directly or through other cards, on a Blocked card or on a
    /// card that no longer exists.
    pub waiting_on_blocked_codes: Vec<String>,
    /// The cards ticked in advance at the next selection, and the ones Select wave 1 ticks:
    /// the Backlog cards of wave 1 that wait on no missing card (never a card put off for
    /// later, Blocked or at work).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preselected_codes: Vec<String>,
}

/// An API-equivalent cost range in US dollars, from the model prices in the harness definition
/// files. The app never bills: on a subscription this is what the same tokens would cost.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct UsdRange {
    #[specta(type = specta_typescript::Number)]
    pub min: f64,
    #[specta(type = specta_typescript::Number)]
    pub max: f64,
}

/// Where the numbers of an estimate came from, shown with it as its label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum EstimateProvenance {
    /// The `estimate_defaults` of this harness's definition file: the workspace has too few
    /// finished cards of this size.
    HarnessDefaults { harness_id: HarnessId },
    /// The interquartile range of the active work of this workspace's finished cards of this
    /// size.
    History {
        sample_count: u32,
        /// The model the history was narrowed to, when there was enough of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
}

/// Why an estimate has no USD range.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum UsdMissing {
    /// Token usage is missing: these runs of the history reported none.
    UsageMissing { run_ids: Vec<RunId> },
    /// No price is known for the model: its harness definition file sets no `price_per_mtok`.
    NoPrice {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
}

/// What one card of a size is expected to take, as labelled ranges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CardEstimate {
    pub size: CardSize,
    /// Active work, in seconds.
    pub duration_secs: EstimateRange,
    /// Missing when token usage is missing: the history behind a `History` estimate came from
    /// CLIs that report no tokens. A history estimate never borrows the harness defaults'
    /// tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<EstimateRange>,
    /// Missing when `tokens` is missing, or when the model has no price in its harness
    /// definition file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<UsdRange>,
    /// Why `usd` is missing; set exactly when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd_missing: Option<UsdMissing>,
    pub provenance: EstimateProvenance,
}

/// What the cards of a session still to do are expected to take, cards running side by side
/// as the plan's waves allow. Recomputed as cards finish.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionEstimate {
    /// Wall-clock time until the last card is done, in seconds.
    pub duration_secs: EstimateRange,
    /// Missing when any card's tokens are missing (usage is missing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<EstimateRange>,
    /// Missing when `tokens` is missing or any card's model has no price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<UsdRange>,
    pub cards: BTreeMap<CardId, CardEstimate>,
    /// Cards still to do with no estimate at all (no defaults for their harness and no
    /// history): the totals leave them out, so they are partial.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unestimated_card_ids: Vec<CardId>,
    #[specta(type = specta_typescript::Number)]
    pub computed_at_utc_ms: i64,
}

/// What a card's runs took so far, from this workspace's recorded spans of active work.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CardActual {
    /// Active work, in seconds: the card's runs, runs side by side counted once. Human Review,
    /// a wait for an answer, a pause and the queue are not in it.
    #[specta(type = specta_typescript::Number)]
    pub active_secs: u64,
    /// Input tokens not read from the provider's cache.
    #[specta(type = specta_typescript::Number)]
    pub input_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub output_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub cache_read_tokens: u64,
    /// API-equivalent cost of those tokens. Missing when a run reported no usage or the model
    /// has no price; `usd_missing` says which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub usd: Option<f64>,
    /// Why `usd` is missing; set exactly when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd_missing: Option<UsdMissing>,
    /// Runs whose CLI reported no token usage: the tokens above are incomplete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs_missing_usage: Vec<RunId>,
}

/// `GET /api/sessions/{id}/estimate`: computed on a read-only store, nothing is written.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionEstimateResponse {
    /// The cards still to do, computed now.
    pub estimate: SessionEstimate,
    /// What each card with recorded runs took so far, Done or not.
    pub actuals: BTreeMap<CardId, CardActual>,
    /// The minutes each appetite allows this session: its flow's own, else the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appetite_policy: Option<crate::FlowAppetitePolicy>,
}

/// The estimate shown before a session starts, when it has no cards yet: one card of each
/// size, S first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PreRunEstimateResponse {
    pub sizes: Vec<CardEstimate>,
    /// The minutes each appetite allows a session of this flow: the flow's own, else the
    /// defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appetite_policy: Option<crate::FlowAppetitePolicy>,
}

/// An agent node a card may be given to: where a router edge of the session's flow leads for
/// a card with this owner tag in this folder. The edge's condition reads them as `tag` and
/// `card.folder_id`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RouteTarget {
    /// The owner tag that leads here (`SessionCard::owner_tag`). `None`: any tag, or none,
    /// leads here (a route with no condition, a default route, or a step with no router).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub node_id: NodeId,
    /// The name a card shows as its owner (`SessionCard::assigned_agent_name`).
    pub agent_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
}

/// The owners a card in one folder of a session may get, computed from the flow's router edges
/// on each read and never stored. `folder_id: None` is a card in no linked folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AvailableRoutesResponse {
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    pub routes: Vec<RouteTarget>,
    /// `Some(true)`: the session has a per-card step whose owners are checked, so a card may
    /// get only one of `routes` (none at all when it is empty). Not set: owners are not
    /// checked and a card may go to any agent of the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owners_checked: Option<bool>,
}

/// What a member of a round team does with the round's cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RoundTeamRole {
    /// Owns selected cards of the round and does their work.
    Owner,
    /// Checks the work of the round's owners.
    Verifier,
}

/// One agent node working in the session's round.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoundTeamMember {
    pub node_id: NodeId,
    pub agent_name: String,
    pub role: RoundTeamRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
    /// The selected cards it works on this round, as the daemon used them: an owner's cards
    /// route to it, a verifier's are owned by a node it checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub card_ids: Vec<CardId>,
}

/// An agent node of a round's per-card step, whether or not it works this round.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoundRosterNode {
    pub node_id: NodeId,
    pub agent_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
    /// The agent nodes of its step whose work it checks: those that hand work on to it,
    /// directly or through other agents of the step. It checks the work of a round in which
    /// one of them owns a card, and only those cards.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<NodeId>,
}

/// Who works in one numbered round of a session: the agent nodes the round's selected cards
/// use, and the round's step nodes that none of them uses (off-round, shown dimmed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RoundTeamSummary {
    /// The session's round (`Session::current_round` when it started).
    pub round: u32,
    pub members: Vec<RoundTeamMember>,
    /// Nodes of the round's steps that no selected card uses. Empty until the round's
    /// selection is decided (written when its per-card step starts).
    pub off_round_node_ids: Vec<NodeId>,
    /// Every agent node of the round's per-card steps, so the team can be worked out from the
    /// cards ticked while the selection is still open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roster: Vec<RoundRosterNode>,
}

/// Makes a card wait for another card of its session; refused when it would close a cycle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AddCardDependencyRequest {
    pub prerequisite_code: String,
}

/// Where a session holds before work starts: a node of its flow graph, or one card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum BreakpointTarget {
    Node { node_id: NodeId },
    Card { card_id: CardId },
}

/// A node held at a breakpoint before it runs: what it would run with, for the user to read
/// and edit before deciding with a [`BreakpointActionRequest`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HeldBreakpointState {
    pub session_id: SessionId,
    pub target: BreakpointTarget,
    /// The node that is held (for a card target, the node that would run the card).
    pub node_id: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    pub brief: String,
    /// The named inputs the node receives, by name.
    pub named_values: BTreeMap<String, String>,
    /// The prompt the node would be sent, with the brief and inputs filled in.
    pub resolved_prompt: String,
    pub expected_output_kind: OutputKind,
    /// Whether the user may skip the node with a manual output. False for outputs of kind
    /// code: they change through commits, never by replacing text.
    pub can_manual_replace: bool,
    #[specta(type = specta_typescript::Number)]
    pub held_at_utc_ms: i64,
}

/// A node held at a breakpoint now (`GET /api/sessions/{id}/breakpoints/held`), with the id
/// a decision on it is sent to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct HeldBreakpoint {
    pub breakpoint_id: BreakpointId,
    pub run_id: RunId,
    pub held: HeldBreakpointState,
}

/// Where a session holds (`PUT /api/sessions/{id}/breakpoints`): `breakpoints` replaces the
/// earlier ones in full; a missing `step_mode` is left as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SetBreakpointsRequest {
    pub breakpoints: Vec<BreakpointTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_mode: Option<bool>,
}

/// What the user decides at a held breakpoint. `brief` and `named_values` replace the held
/// ones when given; the run then carries a [`RunOverrideAudit`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BreakpointActionRequest {
    /// Run the node and go on.
    Run {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brief: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        named_values: Option<BTreeMap<String, String>>,
    },
    /// Run the node and hold again before the next one.
    Step {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        brief: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        named_values: Option<BTreeMap<String, String>>,
    },
    /// Do not run the node; use `output` instead, checked against the node's output contract.
    SkipWithManualOutput { output: FlowValue },
    /// Remove the breakpoint and run on.
    ContinueRemovingBreakpoint,
}

/// Why a hold ended without a decision: the session was stopped, cancelled or finished, its
/// breakpoint (or step mode) was removed while the session was paused, or its run ended
/// without the session (a sibling node failed, a time or token limit, a cancel of the run).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum BreakpointRelease {
    Stopped,
    Cancelled,
    Finished,
    Removed,
    RunEnded,
}

/// What the user changed about one run at a breakpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RunOverrideKind {
    EditedBrief,
    EditedInputs,
    ManualOutput,
}

/// The mark left on a run whose brief, inputs or output a person changed at a breakpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RunOverrideAudit {
    pub overrides: Vec<RunOverrideKind>,
    pub by: Actor,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
}

/// Why a session is not advancing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum PauseReason {
    User,
    /// The app restarted; sessions wait until the user continues them.
    Restart,
    /// The person stopped everything at once; sessions wait until they continue them.
    EmergencyStop,
    Quota {
        status: QuotaStatus,
    },
    Limit {
        kind: LimitKind,
    },
    Failure {
        message: String,
    },
    /// A step would start before the current execution disclaimer is accepted.
    DisclaimerRequired,
}

/// Why a running agent invocation was ended before it finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CutRunReason {
    UserStop,
    Pause,
    Timeout,
    TokenBudget,
    Quota,
    /// Its result is no longer wanted (the work was sent back or restarted).
    Superseded,
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    Rounds,
    WallClock,
    TokenBudget,
    Quota,
    /// A talk line's conversation has no messages left.
    Conversation,
    /// The session's billed runs reached its cost limit (FTR-PRICING).
    BilledCost,
}

/// Limits that pause a session before it runs away. A missing field means no limit of
/// that kind; the loop guard and stall minutes fall back to the agent's and the app's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionGuardLimits {
    /// Rounds before the session pauses with [`LimitKind::Rounds`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<NonZeroU32>,
    /// Wall-clock time before the session pauses with [`LimitKind::WallClock`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_duration_ms: Option<u64>,
    /// Tokens before the session pauses with [`LimitKind::TokenBudget`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max_tokens: Option<u64>,
    /// Silent minutes before a run shows a stall warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_warn_minutes: Option<NonZeroU32>,
    /// Silent minutes before a run is stopped as stuck.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_stop_minutes: Option<NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_guard: Option<LoopGuardConfig>,
}

/// A CLI run that was ended before it finished, kept in the workspace store's `cut_runs`
/// table so the work can resume: the CLI conversation to continue and the patch of its
/// uncommitted changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CutRunRecord {
    pub session_id: SessionId,
    pub run_id: RunId,
    pub node_id: NodeId,
    /// Which attempt of the node was cut, from 1.
    pub attempt: NonZeroU32,
    /// The CLI's own session id, to continue its conversation on resume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_session_id: Option<String>,
    /// The asset holding the patch of the run's uncommitted changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_asset_hash: Option<Blake3Hash>,
    pub cut_reason: CutRunReason,
    #[specta(type = specta_typescript::Number)]
    pub cut_at_utc_ms: i64,
}

/// What the app does with sessions a restart interrupted (`AppSettings::after_restart`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AfterRestartPolicy {
    /// They wait, paused, until the user continues them.
    #[default]
    WaitPaused,
    /// They continue on their own once the app is back.
    AutoResume,
}

/// The general section of the app settings (`GET` and `PATCH /api/settings/general`), kept in
/// `AppSettings::after_restart`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GeneralSettings {
    pub after_restart_policy: AfterRestartPolicy,
}

/// How many agent invocations may run at once across the whole app (`AppSettings::concurrency`).
/// A missing field takes its default, so `{}` is a valid value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConcurrencySettings {
    /// Invocations running at once over every session and run. 4 by default.
    #[serde(default = "default_global_max_workers")]
    pub global_max_workers: NonZeroU32,
    /// Invocations running at once on the user's local model server. 1 by default.
    #[serde(default = "default_local_model_max_workers")]
    pub local_model_max_workers: NonZeroU32,
    /// A tighter cap for one CLI harness, by its id. A harness not named here has only the
    /// global cap.
    #[serde(default)]
    pub per_harness_caps: BTreeMap<HarnessId, NonZeroU32>,
}

fn default_global_max_workers() -> NonZeroU32 {
    NonZeroU32::new(4).unwrap_or(NonZeroU32::MIN)
}

fn default_local_model_max_workers() -> NonZeroU32 {
    NonZeroU32::MIN
}

impl Default for ConcurrencySettings {
    fn default() -> Self {
        Self {
            global_max_workers: default_global_max_workers(),
            local_model_max_workers: default_local_model_max_workers(),
            per_harness_caps: BTreeMap::new(),
        }
    }
}

/// The line an invocation waits in for a place. A judge is let in before ordinary work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLane {
    #[default]
    Normal,
    Judge,
}

/// Why an invocation runs without taking a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PermitBypassReason {
    /// An agent asked another agent a question while holding its own place; waiting for a
    /// second place could block both.
    Consultation,
    /// A trial the user started and is watching; it answers now.
    Trial,
}

/// A session the app found stopped after a restart, as the recovery banner lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StoppedSessionNotice {
    pub session_id: SessionId,
    pub title: String,
    pub pause_reason: PauseReason,
    #[specta(type = specta_typescript::Number)]
    pub stopped_at_utc_ms: i64,
    /// The name of the project (workspace) the session belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
}

/// What the global recovery banner shows after a restart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RecoveryBannerSummary {
    pub sessions: Vec<StoppedSessionNotice>,
    /// Triggers stay held back until the user continues or dismisses the stopped sessions.
    pub triggers_suspended: bool,
}

/// What one part of the app ended when the emergency stop reached it
/// (`EmergencyStopHook::stop_within`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EmergencyStopCounts {
    /// Sessions it paused.
    pub stopped_session_ids: Vec<SessionId>,
    /// CLI runs it cut; each is kept as a [`CutRunRecord`] so the work can resume.
    pub cut_run_count: u32,
    /// Triggers it held back.
    pub triggers_suspended: u32,
}

/// The answer to an emergency stop: everything halted, paused and held back. The app-wide
/// answer spans workspaces; the copy kept in one workspace's store names that workspace and
/// lists only its sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EmergencyStopReport {
    pub stopped_session_ids: Vec<SessionId>,
    pub cut_run_count: u32,
    /// Triggers stay held back until the user turns them on again.
    pub triggers_suspended: bool,
    /// How long the stop took, from the request to the last part answering.
    #[specta(type = specta_typescript::Number)]
    pub elapsed_ms: u64,
    #[specta(type = specta_typescript::Number)]
    pub stopped_at_utc_ms: i64,
    /// The workspace this copy of the report belongs to; absent on the app-wide answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    /// The parts of the app still stopping when the answer was due, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unfinished_hooks: Option<Vec<String>>,
}

/// How a cut run's node continues its work ([`CutRunRecord`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NodeContinuationMode {
    /// Continue the CLI's own conversation, told what happened meanwhile.
    ResumeCliSession {
        cli_session_id: String,
        recovery_brief: String,
    },
    /// Start fresh from the checkpoint and apply the patch of the cut run's changes.
    ReplayFromPatch {
        patch_asset_hash: Blake3Hash,
        /// Which checkpoint the fresh start comes from: the id of the cut run, whose finished
        /// nodes seed the new run. The patch is taken against the cut attempt's start commit.
        base_checkpoint_ref: String,
    },
}

/// Who a question is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QuestionTarget {
    User,
    Agent { agent_id: AgentId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    /// The output does not meet its contract.
    Error,
    Warning,
}

/// One thing an output check found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OutputFinding {
    pub severity: FindingSeverity,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// How a card's re-test on the combined code ended ([`SessionEvent::CardRetestFinished`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RetestOutcome {
    Passed,
    /// The check command failed on the combined code: what it did, and the card branch's head
    /// it ran on (the merge of the landed work into the card).
    Failed {
        evidence: CheckCommandEvidence,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
    },
    /// No re-test ran: the card lands as it is.
    NotRun {
        reason: RetestNotRun,
    },
}

/// Why a card's re-test did not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum RetestNotRun {
    /// The folder has no check command.
    NoCheckCommand,
    /// The card's checkout could not take the landed work: it is missing, not the card's own,
    /// holds changes to tracked files, or has files where the landed work goes.
    WorktreeInUse,
}

/// What a folder's check command did. Gathered by the daemon, judged by the pure check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CheckCommandEvidence {
    pub command: String,
    /// `None` when the command was ended by a signal or by its timeout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// The end of what it printed, enough to explain a failure.
    pub output_tail: String,
}

/// What Git shows about the folder an agent worked in, after its run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GitEvidence {
    /// Commits made after the run started.
    pub commits_after_start: u32,
    /// No uncommitted change is left in the folder.
    pub tree_clean: bool,
}

/// Facts about a submitted output that only I/O can gather. The daemon collects them; the
/// pure [`crate::OutputCheck`] judges them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OutputEvidence {
    /// Paths the agent changed, relative to its working folder.
    pub changed_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_command: Option<CheckCommandEvidence>,
    pub assets: Vec<AssetHandle>,
    pub card_drafts: Vec<StructuredCardDraft>,
    /// Missing when the folder is not a Git repository or nothing was collected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitEvidence>,
    /// Files or folders the agent may change, relative to its working folder. `None` means
    /// no limit; every changed file must fall under one of them otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owned_paths: Option<Vec<String>>,
    /// The owners a card may get, one entry per folder. A Cards output with a card no route
    /// of its folder takes is refused. `None`: owners are not checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_routes: Option<Vec<AvailableRoutesResponse>>,
    /// What the look under an asset worker's output folders found. `None`: nothing was looked
    /// for, and the Asset check answers from `assets` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_output: Option<AssetOutputEvidence>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct OutputCheckContext {
    pub contract: OutputContract,
    /// What the agent submitted. `None` when it submitted nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<FlowValue>,
    pub evidence: OutputEvidence,
}

/// What a check found. The output passes when no finding is an error.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OutputCheckResult {
    pub findings: Vec<OutputFinding>,
}

impl OutputCheckResult {
    #[must_use]
    pub fn passed(&self) -> bool {
        !self
            .findings
            .iter()
            .any(|finding| finding.severity == FindingSeverity::Error)
    }
}

/// How a delivery into the user's branch ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum DeliveryOutcome {
    Delivered {
        /// The commit the target branch pointed at before, so the delivery can be taken back.
        previous_head: String,
        delivered_head: String,
    },
    Conflict {
        files: Vec<String>,
    },
    /// Nothing was changed, for the stated reason (uncommitted work in the target's checkout,
    /// an ignored file in the way, no Git).
    Refused {
        reason: String,
        /// The files in the way, when files are the reason.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        files: Option<Vec<String>>,
    },
}

/// Something that happened in a session. Past tense, never a request. The session it belongs
/// to and its sequence number are on the [`StoredEvent`] that carries it.
///
/// The log alone must be enough to rebuild a session, so an event carries the facts it
/// establishes and never points at something that can change later. Rounds count from 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    SessionStarted {
        flow_id: FlowId,
        /// The flow definition as it was when the session started, kept among the
        /// workspace's assets. The session runs this copy, so editing the flow later does not
        /// change it.
        flow_hash: Blake3Hash,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<ProjectId>,
        /// The project settings file as it was when the session started (agent overrides,
        /// switched-off nodes), kept among the workspace's assets. `None` when the project
        /// has no settings file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_settings_hash: Option<Blake3Hash>,
        /// The settings in force: the flow's, with the project's and the session's changes,
        /// resolved as `FlowSettings` describes, so a replay never depends on a default that
        /// code may change later.
        settings: FlowSettings,
    },
    /// The user changed how the session runs (for example which gates resolve by themselves).
    /// `settings` replaces the earlier ones in full and is resolved the same way.
    SettingsChanged {
        settings: FlowSettings,
        by: Actor,
    },
    /// Pause was asked for while CLI runs were going: no new run starts and these
    /// `finishing_runs_count` runs finish first, then `SessionPaused` follows.
    SessionPausing {
        reason: PauseReason,
        finishing_runs_count: u32,
    },
    SessionPaused {
        reason: PauseReason,
    },
    SessionResumed {
        by: Actor,
    },
    SessionFinished {
        status: SessionStatus,
    },
    /// A `Completed` session goes on again, with `max_rounds` as its limit, for the reason
    /// given: a conflict brought in from a target branch (one more round than before), or
    /// cards put back on the Backlog after a take-back (`requeued_cards`: a round it had left,
    /// the limit unchanged, runs them and waits for no selection gate). Logged before the session's status changes; a rebuild treats the
    /// session as ended only when a `SessionFinished` follows it.
    SessionReopened {
        session_id: SessionId,
        max_rounds: NonZeroU32,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requeued_cards: Option<Vec<CardId>>,
    },
    RoundStarted {
        round: u32,
    },
    /// A round ended, and how. `reason` is the sentence of the rule or the stop that ended it.
    RoundEnded {
        round: u32,
        ending: RoundEnding,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Someone asked a session that repeats to stop, after the round going on or now.
    StopAsked {
        when: StopWhen,
        round: u32,
        by: Actor,
    },
    TurnStarted {
        turn_id: TurnId,
        step_id: StepId,
        round: u32,
    },
    TurnFinished {
        turn_id: TurnId,
        status: TurnStatus,
    },
    /// A turn waits and has not finished: for the user, a prerequisite output, cards or a
    /// gate. `reason` says what it waits for.
    TurnHeld {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// A turn started running its step's part of the flow graph.
    StepRunStarted {
        turn_id: TurnId,
        run_id: RunId,
    },
    StepRunFinished {
        turn_id: TurnId,
        run_id: RunId,
        status: RunStatus,
    },
    RunCut {
        run_id: RunId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<NodeId>,
        reason: CutRunReason,
    },
    OutputSubmitted {
        turn_id: TurnId,
        node_id: NodeId,
        output_name: String,
        kind: OutputKind,
        value: FlowValue,
    },
    OutputChecked {
        turn_id: TurnId,
        node_id: NodeId,
        result: OutputCheckResult,
    },
    /// The step's `check_by` checker judged the turn's output. A failed check sends the
    /// output back for revision or, past the step's retry cap, to a person.
    SpecChecked {
        turn_id: TurnId,
        attempt: SpecCheckAttempt,
        /// The documents this passing check made read-only for later steps, as they were.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        locked: Option<Vec<ProtectedDocumentSnapshot>>,
    },
    GateOpened {
        gate_id: GateId,
        kind: GateKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        /// What the user is asked to decide, in one sentence.
        prompt: String,
    },
    GateResolved {
        gate_id: GateId,
        decision: GateDecision,
        by: Actor,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        /// The gate version the decision was made against.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<NonZeroU32>,
    },
    CardCreated {
        card_id: CardId,
        turn_id: TurnId,
        /// The code the card was given (`C-7`).
        code: String,
        draft: StructuredCardDraft,
    },
    CardMoved {
        card_id: CardId,
        from: BoardColumn,
        to: BoardColumn,
        by: Actor,
        /// The head of the card's own branch, deleted as the card went back to the Backlog
        /// after a take-back (it starts on a fresh branch from the session's head).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_branch_head: Option<String>,
        /// Why the card moved; absent on a move logged before reasons existed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<CardMoveReason>,
        /// What the person who moved the card wrote about it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
    },
    CardRunStarted {
        card_id: CardId,
        run_id: RunId,
        agent_id: AgentId,
    },
    CardRunFinished {
        card_id: CardId,
        run_id: RunId,
        status: RunStatus,
    },
    /// A card's work was merged into the session branch, or could not be.
    CardMerged {
        card_id: CardId,
        outcome: MergeOutcome,
    },
    /// Cards landed on the session branch while this card was built: their work was (or is
    /// being) merged into the card's own branch in `folder_id`, and the folder's check command
    /// runs on that combined code. `session_head` and `card_head` are the heads before the
    /// merge; `with_cards` the codes of the cards that landed meanwhile (empty: other changes).
    CardRetestStarted {
        card_id: CardId,
        folder_id: String,
        with_cards: Vec<String>,
        session_head: String,
        card_head: String,
    },
    /// How the re-test of a card on the combined code of `folder_id` ended: passed, failed
    /// (the card goes back to its builder), or not run (it lands as it is, said so).
    CardRetestFinished {
        card_id: CardId,
        folder_id: String,
        with_cards: Vec<String>,
        outcome: RetestOutcome,
    },
    /// A question was recorded (`question.asked` in the product's words). For an agent's
    /// question to the person (FTR-QUESTIONS) one event per question of the asking, committed
    /// in the transaction that stores the questions: `from` is the asking agent
    /// ([`Actor::Agent`]), `to` is [`QuestionTarget::User`], and the event is scoped to the
    /// turn, card, node and invocation that asked.
    QuestionAsked {
        question_id: QuestionId,
        from: Actor,
        to: QuestionTarget,
        text: String,
        /// Answers offered to pick from. Empty for a free answer.
        choices: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        /// The question as stored and as the API gives it, pending. `None` in events written
        /// before FTR-QUESTIONS; always set since.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<Box<crate::questions::UserQuestion>>,
    },
    /// The question was handed to someone other than whom it was asked of (the flow lets an
    /// agent answer for the user).
    QuestionRouted {
        question_id: QuestionId,
        to: QuestionTarget,
    },
    /// A question got its answer (`question.answered`), committed in the transaction that
    /// stores it. `by` is [`Actor::User`] for the person, the answering agent
    /// ([`Actor::Agent`]) when it answered for the person, and [`Actor::System`] when the
    /// default was taken because nobody could answer; `text` is the answer, empty when the
    /// person left the decision to the agent.
    QuestionAnswered {
        question_id: QuestionId,
        by: Actor,
        text: String,
        /// The question as stored after the answer: who answered, how and why. `None` in
        /// events written before FTR-QUESTIONS; always set since.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<Box<crate::questions::UserQuestion>>,
    },
    /// A step without a card moved the session branch of a folder: its change set is kept in
    /// the workspace store, its diff beside it. The counts are those of the change set's
    /// summary.
    ChangeSetRecorded {
        change_set_id: ChangeSetId,
        turn_id: TurnId,
        folder_id: String,
        files: u32,
        insertions: u32,
        deletions: u32,
    },
    DeliveryStarted {
        delivery_id: DeliveryId,
        /// The linked folder being delivered to (`LinkedFolder::id`).
        folder_id: String,
        target_branch: String,
    },
    /// `Refused` or `Conflict` leaves the work waiting on the session branch; trying again is
    /// a new delivery.
    DeliveryFinished {
        delivery_id: DeliveryId,
        outcome: DeliveryOutcome,
    },
    /// The record of a delivery that moved its target was kept, after its `DeliveryFinished`:
    /// what it brought reads from the store from now on (a status read then sees it).
    DeliveryRecorded {
        delivery_id: DeliveryId,
    },
    /// Taking the delivery back is about to write Git: a stop before its record is kept is
    /// reconciled from this at the next start.
    DeliveryTakeBackStarted {
        delivery_id: DeliveryId,
    },
    DeliveryTakenBack {
        delivery_id: DeliveryId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revert_commit: Option<String>,
        /// The cards marked taken back; they stay in Done.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cards: Option<Vec<CardId>>,
    },
    /// The folder's target branch was merged into the session branch, or could not be.
    TargetBroughtIn {
        folder_id: String,
        outcome: MergeOutcome,
    },
    /// A card was added to the Backlog, already selected, to fix these conflicting files on
    /// its own branch. Follows that card's `CardCreated`.
    ConflictFixCardAdded {
        card_id: CardId,
        folder_id: String,
        files: Vec<String>,
    },
    /// An Integration card was added for `round` to check and fix `related_card_ids` together
    /// on its own branch. Follows that card's `CardCreated`.
    IntegrationCardAdded {
        card_id: CardId,
        round: u32,
        related_card_ids: Vec<CardId>,
    },
    /// A follow-up card was added to the Backlog from work or findings on `from_card_id`.
    /// Follows that card's `CardCreated`.
    FollowUpCardAdded {
        card_id: CardId,
        from_card_id: CardId,
    },
    /// A round's Integration card was not fixed and became a preselected Regression card for
    /// the next round, carrying the unresolved `finding`.
    CardBecameRegression {
        card_id: CardId,
        round: u32,
        finding: String,
    },
    /// App branches proven merged into the folder's target were deleted.
    BranchesTidied {
        folder_id: String,
        deleted: Vec<String>,
    },
    /// The stored Git state of these cards changed (their branch went or came back, or their
    /// commits not yet in the session's branches changed): read the session again.
    CardGitUpdated {
        card_ids: Vec<CardId>,
    },
    /// The first Done card of this top-level session reached a target branch. Recorded once.
    FirstVersionDelivered {
        delivery_id: DeliveryId,
    },
    /// The session's estimate was computed again, from its cards still to do. The first one
    /// logged is the session's `first_estimate`; the latest is its `current_estimate`.
    PlanEstimated {
        estimate: SessionEstimate,
    },
    /// The session's active work went past its appetite. Logged once; work goes on.
    AppetiteExceeded {
        /// The resolved size, never `Auto`.
        appetite: crate::AppetiteChoice,
        appetite_minutes: u32,
        #[specta(type = specta_typescript::Number)]
        active_secs: u64,
    },
    /// Git commits as someone else in this folder than when the session started (compared in
    /// memory); the merge went ahead with the identity from `source`. Stored in the session's
    /// event log like any event, with only `folder_id` and `source`: never a name or address
    /// (the commit records those).
    GitIdentityChanged {
        folder_id: String,
        source: GitIdentitySource,
    },
    /// Documents of record were copied between the session and a linked folder. A Git error
    /// does not fail the turn; it is reported here.
    DocumentsSynced {
        folder_id: String,
        direction: DocumentSyncDirection,
        written: Vec<String>,
        /// Not copied: uncommitted user changes or a link out of the repository in the way.
        skipped: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    LimitReached {
        kind: LimitKind,
        detail: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
    },
    /// Tokens one agent invocation spent in total, recorded once when it ends. This is the
    /// figure usage views add up; `RunEvent::NodeTelemetry` is live progress and is not added.
    UsageRecorded {
        run_id: RunId,
        node_id: NodeId,
        harness_id: HarnessId,
        usage: TokenUsage,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<AgentId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        cached_input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        reasoning_tokens: Option<u64>,
        /// The cost the CLI itself reported, in US dollars.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        cost_usd: Option<f64>,
    },
    /// The harness named the conversation of an agent's run. An agent whose context mode is
    /// resume continues it the next time it runs, also after a restart.
    ConversationRecorded {
        run_id: RunId,
        node_id: NodeId,
        harness_id: HarnessId,
        conversation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<AgentId>,
    },
    /// The user changed one agent for this session only (the session layer of the overrides).
    /// `changes` replaces any earlier change of the same agent in this session.
    AgentOverrideChanged {
        agent_id: AgentId,
        changes: AgentOverride,
        by: Actor,
    },
    /// A node waits for a place to run. Sent when it joins the line and whenever its place in
    /// line changes; `position` 1 is next.
    NodeQueueUpdated {
        run_id: RunId,
        node_id: NodeId,
        position: NonZeroU32,
        lane: ExecutionLane,
    },
    /// A node got its place (or ran without one, for `bypass`) after waiting `waited_ms`. The
    /// wait is shown as a queue span and left out of the node's working time.
    NodeQueueAdmitted {
        run_id: RunId,
        node_id: NodeId,
        lane: ExecutionLane,
        #[specta(type = specta_typescript::Number)]
        waited_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bypass: Option<PermitBypassReason>,
    },
    /// A node holds at a breakpoint before it runs, until the person decides. Recorded
    /// before the hold waits.
    BreakpointReached {
        breakpoint_id: BreakpointId,
        run_id: RunId,
        node_id: NodeId,
        target: BreakpointTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        /// The session round the hold was in; `None` on a hold logged before rounds were kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        round: Option<u32>,
        /// The attempt of its unit the hold was in, the first one where a pause, stop now or
        /// restart cut the run and its next attempt goes on with it; `None` on a hold logged
        /// before attempts were kept.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<NonZeroU32>,
    },
    /// A hold ended. With `action` the person decided (`override_audit` is set when they
    /// changed the node's brief, inputs or output); without it nobody decided and `released`
    /// says why the hold ended: the session was stopped, cancelled or finished, the
    /// breakpoint was removed while the session was paused, or the hold's run ended.
    BreakpointResolved {
        breakpoint_id: BreakpointId,
        run_id: RunId,
        node_id: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<BreakpointActionRequest>,
        by: Actor,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        override_audit: Option<RunOverrideAudit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        released: Option<BreakpointRelease>,
    },
    /// A verified leftover work process or process group from a stopped or crashed run was
    /// terminated by an orphan sweep. Never holds command-line arguments or env values (HC2).
    OrphanProcessTerminated {
        process_id: String,
        pid: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pgid: Option<u32>,
        executable: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<RunId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<NodeId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<AgentId>,
    },
    TurnSkipped {
        turn_id: TurnId,
        step_id: StepId,
        round: u32,
        reason: String,
    },
    TurnProgress {
        turn_id: TurnId,
        done: u32,
        total: u32,
    },
    CardUpdated {
        card_id: CardId,
        changed_fields: Vec<String>,
        /// The card's column when the person changed it; missing in events older than it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        column: Option<BoardColumn>,
    },
    /// The card's work runs again instead of moving on: what it asks (its brief or acceptance
    /// criteria) changed after its work read it, say. `reason` is its line on the card and its
    /// turn; `note` what its next run is told (a rebuilt driver hands it on).
    CardRunsAgain {
        card_id: CardId,
        reason: String,
        note: String,
    },
    /// The person chose how many cards the session runs at once (`Session::max_parallel_cards`),
    /// or went back to each step's own number (`count` missing).
    CardsAtOnceChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<NonZeroU32>,
        by: Actor,
    },
    CardDeleted {
        card_id: CardId,
        code: String,
    },
    LoopIteration {
        run_id: RunId,
        loop_id: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        iteration: u32,
        max_iterations: u32,
    },
    InvocationStarted {
        invocation_id: String,
        kind: InvocationKind,
        run_id: RunId,
        node_id: NodeId,
        agent_id: AgentId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        iteration: u32,
        harness_id: HarnessId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_output: Option<OutputKind>,
    },
    InvocationFinished {
        invocation_id: String,
        run_id: RunId,
        node_id: NodeId,
        succeeded: bool,
        #[specta(type = specta_typescript::Number)]
        duration_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_class: Option<AdapterErrorClass>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_summary: Option<String>,
    },
    ToolCalled {
        invocation_id: String,
        call_id: String,
        seq: u32,
        tool: AgentToolName,
        args_preview: String,
    },
    ToolReturned {
        invocation_id: String,
        call_id: String,
        seq: u32,
        tool: AgentToolName,
        result_preview: String,
        is_error: bool,
        #[specta(type = specta_typescript::Number)]
        duration_ms: u64,
    },
    ConsultAsked {
        conversation_id: String,
        thread_id: String,
        from_node: NodeId,
        to_node: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_invocation_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        consult_invocation_id: Option<String>,
        preview: String,
    },
    ConsultAnswered {
        conversation_id: String,
        thread_id: String,
        from_node: NodeId,
        to_node: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        consult_invocation_id: Option<String>,
        preview: String,
    },
    HandoffSent {
        run_id: RunId,
        from_node: NodeId,
        to_node: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        mode: HandoffMode,
        preview: String,
    },
    IntegrationResult {
        round: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        passed: bool,
        fix_iterations_used: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    ArtifactCreated {
        artifact: ArtifactRecord,
    },
    AssetSaved {
        asset: AssetHandle,
        /// The try that made the file, when an asset worker's tools made it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        made: Option<Box<AssetTry>>,
    },
    /// An agent asked the person to make a picture.
    PictureRequested {
        request: Box<PictureRequest>,
    },
    /// The person handed the picture in.
    PictureFulfilled {
        request: Box<PictureRequest>,
    },
    /// The files a node run made were kept; `kept` new rows. A page reads the list again.
    AssetsCollected {
        node_id: NodeId,
        kept: u32,
    },
    LimitHit {
        harness_id: HarnessId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        reset_at_utc_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    LimitCleared {
        harness_id: HarnessId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// A CLI started a sub-agent inside the invocation `parent_invocation_id` (FTR-INSIDE).
    /// `subagent_id` is its `SubRunId` and `label` its name.
    SubagentStarted {
        parent_invocation_id: String,
        subagent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// The sub-agent as it stood when the event was written, without prompt and result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sub_run: Option<Box<crate::inside::SubRunRecord>>,
    },
    /// A sub-agent ended, or its run ended while it was at work (`sub_run.state` says which).
    SubagentEnded {
        parent_invocation_id: String,
        subagent_id: String,
        succeeded: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        duration_ms: Option<u64>,
        /// The sub-agent as it ended, without prompt and result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sub_run: Option<Box<crate::inside::SubRunRecord>>,
    },
    /// A flow step of this session started its child session, or found the one of its work
    /// (`Session.child_of` links them). Logged in the parent.
    ChildSessionStarted {
        node_id: NodeId,
        child_session_id: SessionId,
        /// The text of the flow step's `RunKey`.
        run_key: String,
        attempt: NonZeroU32,
    },
    /// The child session of a flow step ended; logged in the parent.
    ChildSessionEnded {
        node_id: NodeId,
        child_session_id: SessionId,
        status: SessionStatus,
        /// Why it stopped or failed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The child session of a flow step handed its work over ([`crate::HandoverRecord`]);
    /// logged in the parent, in the transaction that stores the record.
    HandoverMade {
        node_id: NodeId,
        child_session_id: SessionId,
        status: crate::ChildHandoverStatus,
    },
    /// A process that ran below the invocation's CLI was still alive when the run ended.
    ProcessLeftRunning {
        invocation_id: String,
        process: Box<crate::inside::RunProcessRecord>,
    },
    ErrorOccurred {
        scope: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        details: Option<String>,
    },
    /// A message was added to one of the session's chat threads, by the user, the coordinator,
    /// an agent or the app. Carries the message as the API gives it and is stored in the same
    /// transaction as the message's row. The session engine does not act on it.
    ChatMessage {
        message: crate::chat::ChatMessage,
    },
    /// The texts a workspace stored before masking were cleaned at its store's upgrade
    /// (FTR-MASKING): key-shaped values replaced by the mark in its records and run logs, and the
    /// raw logs and stored blobs that held one removed. Logged once, in the workspace's system
    /// session; it gives numbers only, never a value, a path or a pattern.
    OldTextsCleaned {
        records_changed: u32,
        logs_changed: u32,
        logs_removed: u32,
        blobs_removed: u32,
        /// `false` while the cleaning is not finished (a file could not be written): the next
        /// write open goes on with it and the copies of the store taken before the upgrade stay.
        finished: bool,
    },
}

/// What the session engine wants done next. The engine only decides; the driver
/// ([`crate::SessionCommandRunner`]) does it, and what it did comes back as events.
///
/// A command that creates something carries its id. The engine derives that id from what it
/// already knows (step, round, kind), so deciding twice names the same thing and the driver
/// can tell a repeat from a new request.
#[cfg_attr(
    doc,
    expect(
        rustdoc::broken_intra_doc_links,
        reason = "Specta emits this doc comment verbatim into frozen bindings.ts; update when TS bindings are next regenerated"
    )
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionCommand {
    /// Open the turn of this step and run the step's part of the flow graph.
    StartStepRun {
        turn_id: TurnId,
        step_id: StepId,
        round: u32,
    },
    CutRun {
        run_id: RunId,
        reason: CutRunReason,
    },
    /// Gather the evidence for a submitted output and check it against its contract.
    CheckOutput {
        turn_id: TurnId,
        node_id: NodeId,
    },
    OpenGate {
        gate_id: GateId,
        kind: GateKind,
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
    },
    /// Resolve a gate without the user, because the flow's settings allow it.
    ResolveGate {
        gate_id: GateId,
        decision: GateDecision,
    },
    DispatchCard {
        card_id: CardId,
        agent_id: AgentId,
    },
    MoveCard {
        card_id: CardId,
        to: BoardColumn,
    },
    /// Merge a finished card's work into the session branch.
    MergeCard {
        card_id: CardId,
    },
    /// Put the session branch's work into the user's branch of this linked folder.
    Deliver {
        delivery_id: DeliveryId,
        folder_id: String,
    },
    /// Merge the folder's target branch into the session branch, after a delivery conflicted.
    BringTargetIn {
        folder_id: String,
    },
    /// Delete the folder's app branches that are proven merged into its target.
    TidyBranches {
        folder_id: String,
    },
    /// Delete the card with its own worktree and its own branch in every Git folder of the
    /// session. Refused while the card runs or is about to, and while its branch holds commits
    /// not yet in the session or its checkout holds uncommitted changes, unless the user
    /// confirmed losing them (`confirm_delete_commits`).
    DeleteCard {
        card_id: CardId,
        confirm_delete_commits: bool,
    },
    /// A person (or the chat coordinator when `from_chat` is `true`) returns the card to the
    /// Backlog, with an optional comment kept on its move.
    ReturnCard {
        card_id: CardId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_chat: Option<bool>,
    },
    /// A person edits the card (the body of `PATCH .../cards/{card_id}`, or a dependency
    /// added or taken off): refused, with nothing changed, while the run holds the card.
    EditCard {
        card_id: CardId,
        // Boxed: every command stays as small as before.
        edit: Box<crate::UpdateSessionCardRequest>,
        /// One dependency added or taken off, applied to the card as the driver reads it, so
        /// two such edits close together both hold.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dependency: Option<CardDependencyEdit>,
    },
    /// Take the delivery back with one revert commit on its target and session branch, then
    /// mark its Done cards taken back. Refused, with nothing changed, as
    /// `DeliveryDriver::take_back` refuses, or while a run will merge onto the session branch.
    TakeBack {
        delivery_id: DeliveryId,
    },
    /// Put taken-back cards (every one when `card_ids` is `None`) from Done back on the
    /// Backlog; a running session picks them up in its next round, never the one going on.
    RequeueTakenBack {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_ids: Option<Vec<CardId>>,
    },
    /// The user changed the session's delivery timing: deliver each writable Git folder whose
    /// new timing says its Done cards are due now (`DeliveryTrigger::TimingChanged`), as the
    /// delivery status bar would show them waiting. Nothing else changes.
    DeliveryTimingChanged,
    /// Answer whether card or step work of the session has not settled: a run going (a card's,
    /// a step's or a step check's) or a card's run about to start. Changes nothing; a spec
    /// revision is refused while it has.
    CheckWorkSettled,
    /// Commit the session's changed documents of record onto its own branch, when the project
    /// syncs them (DOCUMENTS-04); a failure is said on `turn_id` and never fails anything.
    CommitDocuments {
        turn_id: TurnId,
        title: String,
    },
    /// Hand a question to whoever must answer it.
    RouteQuestion {
        question_id: QuestionId,
        to: QuestionTarget,
    },
    /// Tell the user that something needs them.
    Notify {
        kind: AttentionKind,
        text: String,
    },
    PauseRuns {
        reason: PauseReason,
    },
    ResumeRuns,
    /// End every run of the session now.
    StopAll,
    FinishSession {
        status: SessionStatus,
    },
    /// The run of `node_id` for this turn (and card) ended after it asked `question_ids`: keep
    /// what the unit did (its worktree, branch and checkpoints), free its place among the cards
    /// run at once, and start nothing for it until [`Self::ResumeAfterQuestions`]. Nothing
    /// times out. The session says that it waits only when nothing else of it can move.
    HoldForQuestions {
        turn_id: TurnId,
        /// `None`: the run worked on the step as a whole ([`Self::OpenAnswerGate`] follows).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        node_id: NodeId,
        question_ids: Vec<QuestionId>,
    },
    /// The turn waits for the person's answers to `question_ids`, which belong to no card:
    /// set it waiting for the person and say why. The answers are given on the turn; no
    /// [`OpenGate`] is stored for it, the pending questions are the gate.
    OpenAnswerGate {
        turn_id: TurnId,
        question_ids: Vec<QuestionId>,
    },
    /// Hand the pending questions of one asking to the agent that answers for the person: one
    /// run for all of them. Decided only while the session's `auto_answer_questions` is on and
    /// the session is neither paused nor ended; never decided twice for the same asking.
    DispatchAutoAnswer {
        /// The run that asked: its questions are the asking.
        invocation_id: String,
        question_ids: Vec<QuestionId>,
    },
    /// No question of the unit's asking is pending any more: run `node_id` again as the unit's
    /// next attempt, told the questions and their answers. The answer route hands it to the
    /// session's driver after it stored the answers; a driver that starts later finds the same
    /// in the store. A paused or ended session starts nothing for it.
    ResumeAfterQuestions {
        turn_id: TurnId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_id: Option<CardId>,
        node_id: NodeId,
    },
}

/// One dependency of a card changed by a person ([`SessionCommand::EditCard`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "op", content = "code", rename_all = "snake_case")]
pub enum CardDependencyEdit {
    /// The card waits for the card with this code (nothing changes when it already does).
    Add(String),
    /// The card no longer waits for the card with this code.
    Remove(String),
}

/// The two streams of the durable log.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "stream", content = "event", rename_all = "snake_case")]
pub enum EventPayload {
    /// Graph execution: node states, telemetry, logs, loop breaks.
    Run(RunEvent),
    Session(SessionEvent),
}

/// An event about to be stored. The store gives it its sequence number and time. Built only
/// through [`NewEvent::session`] and [`NewEvent::run`], so a session event always names its
/// session.
#[derive(Clone, Debug, PartialEq)]
pub struct NewEvent {
    session_id: Option<SessionId>,
    run_id: Option<RunId>,
    turn_id: Option<TurnId>,
    card_id: Option<CardId>,
    node_id: Option<NodeId>,
    invocation_id: Option<String>,
    top_session_id: Option<SessionId>,
    session_path: Option<Vec<SessionId>>,
    payload: EventPayload,
}

impl NewEvent {
    /// `run_id` is the run the event is about, when it is about one.
    #[must_use]
    pub fn session(session_id: SessionId, run_id: Option<RunId>, event: SessionEvent) -> Self {
        Self {
            session_id: Some(session_id),
            run_id,
            turn_id: None,
            card_id: None,
            node_id: None,
            invocation_id: None,
            top_session_id: None,
            session_path: None,
            payload: EventPayload::Session(event),
        }
    }

    /// `session_id` is the session the run belongs to, when it belongs to one.
    #[must_use]
    pub fn run(run_id: RunId, session_id: Option<SessionId>, event: RunEvent) -> Self {
        Self {
            session_id,
            run_id: Some(run_id),
            turn_id: None,
            card_id: None,
            node_id: None,
            invocation_id: None,
            top_session_id: None,
            session_path: None,
            payload: EventPayload::Run(event),
        }
    }

    #[must_use]
    pub fn with_turn(mut self, turn_id: TurnId) -> Self {
        self.turn_id = Some(turn_id);
        self
    }

    #[must_use]
    pub fn with_card(mut self, card_id: CardId) -> Self {
        self.card_id = Some(card_id);
        self
    }

    #[must_use]
    pub fn with_node(mut self, node_id: NodeId) -> Self {
        self.node_id = Some(node_id);
        self
    }

    #[must_use]
    pub fn with_invocation(mut self, invocation_id: impl Into<String>) -> Self {
        self.invocation_id = Some(invocation_id.into());
        self
    }

    #[must_use]
    pub fn with_top_session(mut self, top_session_id: SessionId) -> Self {
        self.top_session_id = Some(top_session_id);
        self
    }

    #[must_use]
    pub fn with_session_path(mut self, session_path: Vec<SessionId>) -> Self {
        self.session_path = Some(session_path);
        self
    }

    #[must_use]
    pub fn session_id(&self) -> Option<&SessionId> {
        self.session_id.as_ref()
    }

    #[must_use]
    pub fn run_id(&self) -> Option<&RunId> {
        self.run_id.as_ref()
    }

    #[must_use]
    pub fn turn_id(&self) -> Option<&TurnId> {
        self.turn_id.as_ref()
    }

    #[must_use]
    pub fn card_id(&self) -> Option<&CardId> {
        self.card_id.as_ref()
    }

    #[must_use]
    pub fn node_id(&self) -> Option<&NodeId> {
        self.node_id.as_ref()
    }

    #[must_use]
    pub fn invocation_id(&self) -> Option<&str> {
        self.invocation_id.as_deref()
    }

    #[must_use]
    pub fn top_session_id(&self) -> Option<&SessionId> {
        self.top_session_id.as_ref()
    }

    #[must_use]
    pub fn session_path(&self) -> Option<&[SessionId]> {
        self.session_path.as_deref()
    }

    #[must_use]
    pub fn payload(&self) -> &EventPayload {
        &self.payload
    }

    #[must_use]
    pub fn into_payload(self) -> EventPayload {
        self.payload
    }
}

/// An event as stored and as sent to clients. `seq` grows by one per workspace store, so a
/// client that remembers the last `seq` it saw there can ask for exactly what it missed.
/// `session_id` and `run_id` are what the log is filtered by; a run event repeats its run id
/// inside the payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct StoredEvent {
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    #[specta(type = specta_typescript::Number)]
    pub ts_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_path: Option<Vec<SessionId>>,
    pub payload: EventPayload,
}

/// High-frequency live payloads sent over WebSocket without being written to SQLite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EphemeralPayload {
    TextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    Log {
        stream: LogStream,
        line: String,
    },
    /// The live picture of the invocation (the spec's `invocation.progress`): at most two a
    /// second per invocation, never stored. On the wire its fields sit next to `type`, so a
    /// frame that holds only `last_action` and `elapsed_ms` still decodes.
    Progress(crate::live::InvocationProgressEvent),
    /// The inside of the invocation changed (the spec's `inside.changed`): a sub-agent started,
    /// moved or ended, or a process was kept. Never stored. On the wire its fields sit next to
    /// `type`.
    InsideChanged(crate::inside::InsideChangedEvent),
    /// Sent once on a session stream, after its last replayed event (at once to a subscriber
    /// that tails). Its `invocation_id` is empty. Every start before it is covered by
    /// `GET /api/sessions/{id}/invocations/running`, so a client builds its running list from
    /// that read and from the starts and ends that come after this frame.
    ReplayDone,
    /// The whole answer streamed so far, sent only in answer to a `follow`: it replaces the
    /// text a client holds, where a `text_delta` adds to it.
    TextSoFar {
        text: String,
    },
    /// The whole reasoning so far, as [`EphemeralPayload::TextSoFar`] is the answer.
    ReasoningSoFar {
        text: String,
    },
}

/// An ephemeral streaming frame (`seq` is always `0` so clients tell it apart from durable
/// [`StoredEvent`] frames). Never stored in SQLite and never replayed on reconnect.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EphemeralEvent {
    #[specta(type = specta_typescript::Number)]
    pub seq: u64,
    #[specta(type = specta_typescript::Number)]
    pub ts_utc_ms: i64,
    pub invocation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_path: Option<Vec<SessionId>>,
    pub payload: EphemeralPayload,
}

impl EphemeralEvent {
    /// Builds an ephemeral streaming frame with `seq` fixed at `0`.
    #[must_use]
    pub fn new(
        ts_utc_ms: i64,
        invocation_id: impl Into<String>,
        payload: EphemeralPayload,
    ) -> Self {
        Self {
            seq: 0,
            ts_utc_ms,
            invocation_id: invocation_id.into(),
            session_id: None,
            run_id: None,
            turn_id: None,
            card_id: None,
            node_id: None,
            top_session_id: None,
            session_path: None,
            payload,
        }
    }
}

/// Control messages a WebSocket client sends to follow or unfollow an invocation's ephemeral stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WsClientCommand {
    Follow(String),
    Unfollow(String),
}

/// Which events to replay. An empty filter means all of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EventFilter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
}

/// Whether an invocation does the node's work or answers another agent's `ask_agent` question.
/// A consult is read-only and counts against its parent's consult cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum InvocationKind {
    Work,
    Consult,
}

/// Everything the invocation runner needs to run one agent once. Built before the run starts and
/// kept with its record, so the trace shows exactly what the agent was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InvocationPlan {
    pub invocation_id: String,
    pub kind: InvocationKind,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub agent_id: AgentId,
    /// Round of the node's loop, from 1.
    pub iteration: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// The work invocation that asked, for a consult.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_invocation_id: Option<String>,
    /// The talk-line conversation this invocation belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    /// The agent as resolved when the invocation was planned.
    pub agent_snapshot: AgentConfigFile,
    pub prompt: ComposedPromptBundle,
    pub invocation: AgentInvocation,
    pub budgets: InvocationBudgets,
    pub grants: ToolGrantSet,
    /// The output kind the agent must submit; `None` when the step asks for no output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_output: Option<OutputKind>,
    /// Git commit the agent's folder was at when it started, to read its changes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ref: Option<String>,
}

/// Tokens and cost one model spent in an invocation, summed over its usage reports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InvocationModelUsage {
    pub model: String,
    pub usage: TokenUsage,
    #[specta(type = specta_typescript::Number)]
    pub cached_input_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub cache_write_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub reasoning_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cost_usd: Option<f64>,
}

/// How one invocation ended. `error_class` is `None` exactly when it succeeded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InvocationResult {
    pub invocation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_class: Option<AdapterErrorClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub first_output_at_utc_ms: Option<i64>,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    /// The session id the CLI reported, to resume or fork the conversation later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_text: Option<String>,
    /// One record per output attempt (the first and, after a failure, the repair).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_validation: Vec<OutputValidationRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<InvocationModelUsage>,
    /// The harness the agent was meant to run on, when a fallback ran instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meant_harness_id: Option<HarnessId>,
    /// The model the agent was meant to run with, when a fallback ran instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meant_model: Option<String>,
    /// Why the work moved to a fallback: the failure class of the attempt before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_reason: Option<AdapterErrorClass>,
    /// Which try of the node's work this was, from 1. Missing means the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<NonZeroU32>,
    /// The run was cut before the CLI reported all of its usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_incomplete: Option<bool>,
    /// The artifact holding the patch a cut run left behind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut_patch_artifact_id: Option<String>,
    /// Why the guard stopped it, when `error_class` is `Stuck`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stuck: Option<StuckDetails>,
    /// What the CLI's stream reported of its usage, "not reported" kept (FTR-USAGE). `usage`
    /// holds the sums; a count no report held is `None` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<crate::ReportedUsage>,
    /// What it cost and how it was paid, frozen on its usage record (FTR-PRICING).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<crate::RunCostSnapshot>,
}

/// What made the guard step in: the same tool calls repeated without progress, or silence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum StuckReason {
    RepeatedCalls,
    Silence,
}

/// One tool call an agent kept making, and how many times in a row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RepeatedToolCall {
    pub name: String,
    pub summary: String,
    pub count: NonZeroU32,
}

/// A guard counting toward its limit on a running invocation, shown live on its node before it
/// trips. `count` is repeats seen so far, or silent minutes; the guard trips at `limit`.
/// `count: 0` says the warning is over: the agent made progress again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GuardWarningEvent {
    pub run_id: RunId,
    pub node_id: NodeId,
    pub invocation_id: String,
    pub reason: StuckReason,
    pub count: u32,
    pub limit: NonZeroU32,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    /// The tool the agent keeps calling (the tools of a cycle, comma-separated); none for
    /// silence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
}

/// Why an invocation was stopped as stuck, with the patch it left behind.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StuckDetails {
    pub reason: StuckReason,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeated_calls: Vec<RepeatedToolCall>,
    /// The artifact holding the agent's changes when it was stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch_artifact_id: Option<String>,
    /// Patches of earlier stopped tries of the same invocation, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_patch_artifact_ids: Vec<String>,
}

/// Why a CLI is held and takes no work for now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LimitHoldReason {
    Quota,
    Outage,
    LoginGone,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LimitWaitingInvocation {
    pub invocation_id: String,
    pub agent_id: AgentId,
}

/// A held CLI in one workspace (`GET /api/limits`): its next try and the agents it stopped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LimitHoldSummary {
    pub harness_id: HarnessId,
    pub workspace_root: String,
    pub why: LimitHoldReason,
    #[specta(type = Option<specta_typescript::Number>)]
    pub reset_at_utc_ms: Option<i64>,
    #[specta(type = specta_typescript::Number)]
    pub next_try_at_utc_ms: i64,
    /// Milliseconds until the next try when the list was read; 0 when it is due.
    #[specta(type = specta_typescript::Number)]
    pub retry_in_ms: i64,
    pub tries: u32,
    pub affected_agents: Vec<AgentId>,
    pub moved_agents: Vec<AgentId>,
    pub waiting: Vec<LimitWaitingInvocation>,
}

/// What one message of a talk-line conversation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AgentMessageKind {
    Question,
    Answer,
}

/// The messages two nodes exchanged along one talk line in a run. It has no closed state of
/// its own: it is closed once `used` reaches `max_messages`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConversationRecord {
    /// `talk_…`
    pub id: String,
    pub run_id: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    pub talk_line_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<StepId>,
    pub from_node: NodeId,
    pub to_node: NodeId,
    /// The agent of `from_node` when the conversation started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_agent_id: Option<AgentId>,
    /// The agent of `to_node` when the conversation started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_agent_id: Option<AgentId>,
    pub max_messages: u32,
    pub used: u32,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

impl ConversationRecord {
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.used >= self.max_messages
    }
}

/// What `GET /api/conversations` answers: the conversations and all their messages in order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConversationsResponse {
    pub conversations: Vec<ConversationRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<AgentMessageRecord>,
}

/// One message of a conversation. A question and its answer share a `conv_…` thread id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentMessageRecord {
    pub id: String,
    /// The `talk_…` conversation.
    pub conversation_id: String,
    /// `conv_…`
    pub thread_id: String,
    pub sender: NodeId,
    pub recipient: NodeId,
    pub kind: AgentMessageKind,
    pub content: String,
    /// The invocation that wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub created_at_utc_ms: i64,
}

/// How a linked folder's preview is served.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PreviewMode {
    Command,
    StaticFiles,
}

/// Lifecycle state of a running or recently ended preview instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PreviewStatus {
    Starting,
    Running,
    Stopped,
    Failed,
}

/// A live or recently stopped preview instance for a linked folder worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PreviewInstance {
    pub id: String,
    pub folder_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    pub worktree_key: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub mode: PreviewMode,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub last_active_utc_ms: i64,
    pub status: PreviewStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Request body to start a preview for a linked folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StartPreviewRequest {
    pub folder_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledge_first_start_warning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_on_start: Option<bool>,
}

/// Preview instance metadata paired with its buffered stdout/stderr logs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PreviewLogResponse {
    pub preview: PreviewInstance,
    pub logs: String,
}

/// Pointer to an oversized CAS-backed text or log blob served lazily by the inspector.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InspectableBlobRef {
    pub blake3_hash: Blake3Hash,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    pub mime: String,
    pub truncated: bool,
    pub download_url: String,
}

/// Logged tool call enriched with linked consultation invocation and oversized blob refs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InspectedToolCall {
    pub id: String,
    pub invocation_id: String,
    pub seq: u32,
    pub tool: AgentToolName,
    pub args_json: String,
    pub result_preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_blob_hash: Option<Blake3Hash>,
    pub is_error: bool,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consult_invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_blob: Option<InspectableBlobRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_blob: Option<InspectableBlobRef>,
}

impl From<ToolCallRecord> for InspectedToolCall {
    fn from(record: ToolCallRecord) -> Self {
        Self {
            id: record.id,
            invocation_id: record.invocation_id,
            seq: record.seq,
            tool: record.tool,
            args_json: record.args_json,
            result_preview: record.result_preview,
            result_blob_hash: record.result_blob_hash,
            is_error: record.is_error,
            started_at_utc_ms: record.started_at_utc_ms,
            duration_ms: record.duration_ms,
            module_tool: record.module_tool,
            plugin_tool: record.plugin_tool,
            coordinator_command: record.coordinator_command,
            consult_invocation_id: None,
            args_blob: None,
            result_blob: None,
        }
    }
}

/// Immutable resolved agent definition snapshot captured at invocation start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentDefinitionSnapshot {
    pub agent_id: AgentId,
    pub name: String,
    pub role: String,
    pub harness_id: HarnessId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    pub system_prompt: String,
    pub main_prompt: String,
    pub output_contract: OutputContract,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<AgentConfigFile>,
}

/// Full invocation inspection payload (`GET /api/invocations/{id}`). Wire-compatible superset
/// of [`crate::InvocationRecord`] with additive inspector fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InvocationDetailResponse {
    pub id: String,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub agent_id: AgentId,
    pub iteration: u32,
    pub is_demo: bool,
    pub succeeded: bool,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[specta(type = specta_typescript::Number)]
    pub input_tokens: u64,
    #[specta(type = specta_typescript::Number)]
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cost_usd: Option<f64>,
    pub incomplete_metrics: bool,
    /// The counts as the CLI reported them, from the usage record (see
    /// [`crate::InvocationRecord::reported_tokens`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_tokens: Option<crate::ReportedTokens>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reported_tool_calls: Vec<CustomAgentReportedToolCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_kpis: Vec<CustomAgentKpi>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<ComposedPromptBundle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output_validation: Vec<OutputValidationRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub usage: Vec<InvocationModelUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_class: Option<AdapterErrorClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stuck: Option<StuckDetails>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved: Option<InvocationMove>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<InvocationKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_short_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_definition_snapshot: Option<AgentDefinitionSnapshot>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_agent_names: BTreeMap<AgentId, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_parts: Vec<PromptPartRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_blob: Option<InspectableBlobRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<InspectedToolCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consultation_messages: Vec<AgentMessageRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_blob: Option<InspectableBlobRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_blob: Option<InspectableBlobRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_blob: Option<InspectableBlobRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<ArtifactRecord>,
    /// The names of the user's environment variables the invocation's process was given and
    /// those held back, with the reason; never a value. Of the attempt that ran last. `None`
    /// for an invocation recorded before the environment filter, or one that started no
    /// process. Stored as `invocations.env_audit_json` in the workspace store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_audit: Option<crate::environment::EnvAuditSummary>,
    /// As [`crate::InvocationRecord::sub_agent_count`]: the detail holds what its record holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agent_count: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_sessions_and_moves_read_and_a_move_keeps_its_reason_and_comment()
    -> Result<(), serde_json::Error> {
        let session = r#"{"id":"ses_1","project_id":null,"project_name":"A","title":"T",
            "brief":"","status":"Paused","yolo_enabled":false,"delivered_round":0,
            "current_round":1,"delivery_policy":"Manual","commit_author_mode":"KeepAgentName",
            "active_turn_id":null,"linked_run_id":null,"turns":[{"id":"trn_1",
            "session_id":"ses_1","order_index":1,"round":1,"title":"Build","requires":"",
            "output_spec":{"requirement":"Required","expected_kind":"Code","description":""},
            "human_gate":false,"loop_label":null,"status":"Running","started_at_utc_ms":null,
            "ended_at_utc_ms":null,"duration_ms":0,"tokens":{"input_tokens":0,
            "output_tokens":0},"agents":[],"outputs":[],"conversation":[],"activity":[]}],
            "cards":[{"id":"crd_1",
            "session_id":"ses_1","code":"C-1","title":"t","brief":"b","column":"Done",
            "group_name":null,"tags":[],"depends_on_codes":[],"assigned_agent_name":null,
            "author_name":"me","round":1,"iteration":0,"max_iterations":3,"size":"M",
            "branch_name":null,"commits_count":0,"passed_qa_first_try":true,
            "sent_back_count":0,"total_tokens":0,"updated_at_utc_ms":1}],"timeline":[],
            "assets":[],"created_at_utc_ms":1,"updated_at_utc_ms":2}"#;
        let session: crate::Session = serde_json::from_str(session)?;
        let entered = session.cards.iter().map(|c| c.column_entered_at_utc_ms);
        assert_eq!(entered.collect::<Vec<_>>(), vec![None]);
        // WORK-01: the card's new marks and the read-only views are absent, and stay unwritten.
        assert_eq!(session.active_nodes, None);
        let progress = session.turns.iter().map(|t| t.card_progress);
        assert_eq!(progress.collect::<Vec<_>>(), vec![None]);
        for card in &session.cards {
            let marks = (card.conflict_retry_used, &card.folder_commits);
            assert_eq!(marks, (None, &None));
            let json = serde_json::to_string(card)?;
            for key in ["conflict_retry_used", "folder_commits"] {
                assert!(!json.contains(key), "{key} in {json}");
            }
        }
        let written = serde_json::to_string(&session)?;
        for key in ["active_nodes", "card_progress"] {
            assert!(!written.contains(key), "{key} in {written}");
        }
        let old = r#"{"type":"card_moved","card_id":"crd_1","from":"InProgress","to":"Done","by":{"kind":"system"}}"#;
        let parsed: SessionEvent = serde_json::from_str(old)?;
        assert!(matches!(
            parsed,
            SessionEvent::CardMoved {
                reason: None,
                comment: None,
                ..
            }
        ));
        assert_eq!(serde_json::to_string(&parsed)?, old);
        let returned = r#"{"type":"card_moved","card_id":"crd_1","from":"ToTest","to":"Backlog","by":{"kind":"user"},"reason":"returned","comment":"Split it"}"#;
        let parsed: SessionEvent = serde_json::from_str(returned)?;
        assert_eq!(serde_json::to_string(&parsed)?, returned);
        let reason = serde_json::to_string(&CardMoveReason::SentBackToFix)?;
        assert_eq!(reason, r#""sent_back_to_fix""#);
        Ok(())
    }

    #[test]
    fn plan_estimated_and_pre_run_estimates_round_trip_with_their_provenance()
    -> Result<(), serde_json::Error> {
        let event = r#"{"type":"plan_estimated","estimate":{"duration_secs":{"min":600,"max":1800},"tokens":{"min":20000,"max":60000},"usd":{"min":0.4,"max":1.2},"cards":{"crd_1":{"size":"M","duration_secs":{"min":600,"max":1800},"tokens":{"min":20000,"max":60000},"provenance":{"source":"history","sample_count":7,"model":"m-1"}},"crd_2":{"size":"S","duration_secs":{"min":60,"max":300},"provenance":{"source":"history","sample_count":5}}},"unestimated_card_ids":["crd_3"],"computed_at_utc_ms":1}}"#;
        let pre_run = r#"{"sizes":[{"size":"S","duration_secs":{"min":60,"max":300},"tokens":{"min":1000,"max":5000},"usd":{"min":0.01,"max":0.05},"provenance":{"source":"harness_defaults","harness_id":"claude"}}]}"#;
        let parsed: SessionEvent = serde_json::from_str(event)?;
        assert_eq!(serde_json::to_string(&parsed)?, event);
        let parsed: PreRunEstimateResponse = serde_json::from_str(pre_run)?;
        assert_eq!(serde_json::to_string(&parsed)?, pre_run);
        Ok(())
    }

    #[test]
    fn plan_dtos_read_their_wire_form_and_waves_count_from_one() -> Result<(), serde_json::Error> {
        let plan = r#"{"session_id":"ses_1","waves":[{"number":1,"card_codes":["A-1"]},{"number":2,"card_codes":["A-2"]}],"edges":[{"prerequisite_code":"A-1","card_code":"A-2"}],"critical_path_codes":["A-1","A-2"],"max_parallel_cards":2,"later_codes":["A-3"],"waiting_on_blocked_codes":["A-2"]}"#;
        let uncapped = r#"{"session_id":"ses_1","waves":[],"edges":[],"critical_path_codes":[],"later_codes":[],"waiting_on_blocked_codes":[]}"#;
        // (wire form, whether it reads): a wave numbered 0 is refused; no cap writes no key.
        for (json, reads) in [
            (plan, true),
            (uncapped, true),
            (
                r#"{"session_id":"ses_1","waves":[{"number":0,"card_codes":[]}],"edges":[],"critical_path_codes":[],"later_codes":[],"waiting_on_blocked_codes":[]}"#,
                false,
            ),
        ] {
            let parsed = serde_json::from_str::<SessionPlanResponse>(json);
            assert_eq!(parsed.is_ok(), reads, "{json}");
            if let Ok(parsed) = parsed {
                assert_eq!(serde_json::to_string(&parsed)?, json);
            }
        }
        let req: AddCardDependencyRequest = serde_json::from_str(r#"{"prerequisite_code":"A-1"}"#)?;
        assert_eq!(req.prerequisite_code, "A-1");
        Ok(())
    }

    #[test]
    fn restart_policy_banner_and_continuation_read_their_wire_form() -> Result<(), serde_json::Error>
    {
        assert_eq!(
            AfterRestartPolicy::default(),
            AfterRestartPolicy::WaitPaused
        );
        for (raw, policy) in [
            (r#""wait_paused""#, AfterRestartPolicy::WaitPaused),
            (r#""auto_resume""#, AfterRestartPolicy::AutoResume),
        ] {
            assert_eq!(serde_json::from_str::<AfterRestartPolicy>(raw)?, policy);
        }
        let settings: crate::AppSettings = serde_json::from_str("{}")?;
        assert_eq!(settings.after_restart, None);

        let banner: RecoveryBannerSummary = serde_json::from_str(
            r#"{"sessions":[{"session_id":"ses_1","title":"Build","pause_reason":{"reason":"restart"},
                "stopped_at_utc_ms":9}],"triggers_suspended":true}"#,
        )?;
        assert_eq!(
            (
                banner.sessions.first().map(|s| &s.pause_reason),
                banner.triggers_suspended
            ),
            (Some(&PauseReason::Restart), true)
        );

        for (raw, mode) in [
            (
                r#"{"mode":"resume_cli_session","cli_session_id":"cli-7","recovery_brief":"The app restarted."}"#,
                NodeContinuationMode::ResumeCliSession {
                    cli_session_id: "cli-7".to_owned(),
                    recovery_brief: "The app restarted.".to_owned(),
                },
            ),
            (
                r#"{"mode":"replay_from_patch","patch_asset_hash":"abc","base_checkpoint_ref":"refs/flows/r/n/iter_1"}"#,
                NodeContinuationMode::ReplayFromPatch {
                    patch_asset_hash: Blake3Hash::new("abc"),
                    base_checkpoint_ref: "refs/flows/r/n/iter_1".to_owned(),
                },
            ),
        ] {
            assert_eq!(serde_json::from_str::<NodeContinuationMode>(raw)?, mode);
            assert_eq!(serde_json::to_string(&mode)?, raw);
        }
        Ok(())
    }

    #[test]
    fn open_gate_and_decision_record_round_trip() -> Result<(), serde_json::Error> {
        let gate: OpenGate = serde_json::from_str(
            r#"{"gate_id":"gat_1","session_id":"ses_1","kind":"node_human_review","version":3,
                "prompt":"Ship it?","node_id":"review","opened_at_utc_ms":9}"#,
        )?;
        assert_eq!(
            (gate.kind, gate.version.get()),
            (GateKind::NodeHumanReview, 3)
        );
        assert_eq!(gate.node_id, Some(NodeId::new("review")));
        assert_eq!(
            serde_json::from_str::<OpenGate>(&serde_json::to_string(&gate)?)?,
            gate
        );
        let zero = r#"{"gate_id":"g","session_id":"s","kind":"pre_turn_wait_for_me",
            "version":0,"prompt":"p","opened_at_utc_ms":1}"#;
        assert!(serde_json::from_str::<OpenGate>(zero).is_err());
        let record: GateDecisionRecord = serde_json::from_str(
            r#"{"gate_id":"gat_1","session_id":"ses_1","version":3,"decision":{"decision":"stop"},
                "by":{"kind":"user"},"decided_at_utc_ms":10}"#,
        )?;
        assert_eq!(record.decision, GateDecision::Stop);
        assert_eq!(
            serde_json::from_str::<GateDecisionRecord>(&serde_json::to_string(&record)?)?,
            record
        );
        Ok(())
    }

    #[test]
    fn stuck_details_and_guard_warning_round_trip() -> Result<(), serde_json::Error> {
        let stuck: InvocationResult = serde_json::from_str(
            r#"{"invocation_id":"inv_4","started_at_utc_ms":1,"duration_ms":2,
                "error_class":"stuck","stuck":{"reason":"repeated_calls",
                "repeated_calls":[{"name":"Read","summary":"a.rs","count":6}],
                "patch_artifact_id":"art_2"}}"#,
        )?;
        let details = stuck.stuck.clone();
        assert_eq!(
            details.as_ref().map(|d| d.reason),
            Some(StuckReason::RepeatedCalls)
        );
        assert_eq!(
            details
                .as_ref()
                .and_then(|d| d.repeated_calls.first())
                .map(|c| c.count.get()),
            Some(6)
        );
        assert_eq!(
            details.and_then(|d| d.patch_artifact_id).as_deref(),
            Some("art_2")
        );
        let again: InvocationResult = serde_json::from_str(&serde_json::to_string(&stuck)?)?;
        assert_eq!(again, stuck);
        let silent: StuckDetails = serde_json::from_str(r#"{"reason":"silence"}"#)?;
        assert!(silent.repeated_calls.is_empty() && silent.patch_artifact_id.is_none());
        let warning: GuardWarningEvent = serde_json::from_str(
            r#"{"run_id":"r","node_id":"n","invocation_id":"i","reason":"silence",
                "count":4,"limit":15,"at_utc_ms":9}"#,
        )?;
        assert_eq!((warning.count, warning.limit.get()), (4, 15));
        Ok(())
    }

    #[test]
    fn invocation_result_carries_fallback_provenance() -> Result<(), serde_json::Error> {
        let moved: InvocationResult = serde_json::from_str(
            r#"{"invocation_id":"inv_3","started_at_utc_ms":1,"duration_ms":2,
                "meant_harness_id":"ClaudeCode","meant_model":"m1","moved_reason":"rate_limit",
                "attempt":2,"usage_incomplete":true,"cut_patch_artifact_id":"art_1"}"#,
        )?;
        assert_eq!(moved.meant_harness_id, Some(HarnessId::new("ClaudeCode")));
        assert_eq!(moved.meant_model.as_deref(), Some("m1"));
        assert_eq!(moved.moved_reason, Some(AdapterErrorClass::RateLimit));
        assert_eq!(moved.attempt.map(NonZeroU32::get), Some(2));
        assert_eq!(moved.usage_incomplete, Some(true));
        assert_eq!(moved.cut_patch_artifact_id.as_deref(), Some("art_1"));
        let again: InvocationResult = serde_json::from_str(&serde_json::to_string(&moved)?)?;
        assert_eq!(again, moved);
        let zero = r#"{"invocation_id":"i","started_at_utc_ms":1,"duration_ms":2,"attempt":0}"#;
        assert!(serde_json::from_str::<InvocationResult>(zero).is_err());
        Ok(())
    }

    #[test]
    fn invocation_result_reads_a_minimal_and_a_failed_record() -> Result<(), serde_json::Error> {
        let ok: InvocationResult = serde_json::from_str(
            r#"{"invocation_id":"inv_1","started_at_utc_ms":1,"duration_ms":2}"#,
        )?;
        assert_eq!(ok.error_class, None);
        assert!(ok.usage.is_empty() && ok.output_validation.is_empty());

        let failed: InvocationResult = serde_json::from_str(
            r#"{"invocation_id":"inv_2","error_class":"invalid_output","started_at_utc_ms":1,
                "first_output_at_utc_ms":5,"duration_ms":9,"cli_session_id":"abc",
                "usage":[{"model":"m","usage":{"input_tokens":3,"output_tokens":4},
                "cached_input_tokens":1,"cache_write_tokens":0,"reasoning_tokens":2}]}"#,
        )?;
        assert_eq!(failed.error_class, Some(AdapterErrorClass::InvalidOutput));
        assert_eq!(failed.first_output_at_utc_ms, Some(5));
        assert_eq!(failed.usage.first().map(|u| u.usage.total()), Some(7));
        let again: InvocationResult = serde_json::from_str(&serde_json::to_string(&failed)?)?;
        assert_eq!(again, failed);
        Ok(())
    }

    #[test]
    fn emergency_stop_report_reads_its_wire_form_without_secrets() -> Result<(), serde_json::Error>
    {
        for (raw, workspace_root) in [
            (
                r#"{"stopped_session_ids":["ses_1"],"cut_run_count":1,"triggers_suspended":true,
                    "elapsed_ms":420,"stopped_at_utc_ms":9}"#,
                None,
            ),
            (
                r#"{"stopped_session_ids":["ses_1"],"cut_run_count":1,"triggers_suspended":true,
                    "elapsed_ms":420,"stopped_at_utc_ms":9,"workspace_root":"/w"}"#,
                Some("/w".to_owned()),
            ),
        ] {
            let report: EmergencyStopReport = serde_json::from_str(raw)?;
            assert_eq!(
                report,
                EmergencyStopReport {
                    stopped_session_ids: vec![SessionId::from("ses_1")],
                    cut_run_count: 1,
                    triggers_suspended: true,
                    elapsed_ms: 420,
                    stopped_at_utc_ms: 9,
                    workspace_root,
                    unfinished_hooks: None,
                }
            );
            let wire = serde_json::to_value(&report)?;
            let keys: Vec<&str> = wire
                .as_object()
                .map_or_default(|fields| fields.keys().map(String::as_str).collect());
            assert!(keys.iter().all(|key| {
                !["key", "token", "secret", "credential", "password"]
                    .iter()
                    .any(|word| key.contains(word))
            }));
        }
        Ok(())
    }

    #[test]
    fn concurrency_settings_default_and_key_caps_by_any_harness_id() -> Result<(), serde_json::Error>
    {
        let cases = [
            ("{}", 4, 1, None),
            (
                r#"{"global_max_workers":8,"per_harness_caps":{"my-own-cli":2}}"#,
                8,
                1,
                Some(("my-own-cli", 2)),
            ),
        ];
        for (raw, global, local, cap) in cases {
            let settings: ConcurrencySettings = serde_json::from_str(raw)?;
            assert_eq!(settings.global_max_workers.get(), global, "{raw}");
            assert_eq!(settings.local_model_max_workers.get(), local, "{raw}");
            let got = settings
                .per_harness_caps
                .iter()
                .next()
                .map(|(id, n)| (id.0.as_str(), n.get()));
            assert_eq!(got, cap, "{raw}");
        }
        assert_eq!(
            serde_json::from_str::<crate::AppSettings>("{}")?.concurrency_or_default(),
            ConcurrencySettings::default()
        );
        assert!(
            serde_json::from_str::<ConcurrencySettings>(r#"{"global_max_workers":0}"#).is_err()
        );
        Ok(())
    }

    #[test]
    fn queue_events_and_queue_wait_span_read_their_wire_form() -> Result<(), serde_json::Error> {
        let cases = [
            (
                r#"{"type":"node_queue_updated","run_id":"r","node_id":"n","position":2,"lane":"judge"}"#,
                SessionEvent::NodeQueueUpdated {
                    run_id: RunId::from("r"),
                    node_id: NodeId::from("n"),
                    position: NonZeroU32::MIN.saturating_add(1),
                    lane: ExecutionLane::Judge,
                },
            ),
            (
                r#"{"type":"node_queue_admitted","run_id":"r","node_id":"n","lane":"normal","waited_ms":0,"bypass":"consultation"}"#,
                SessionEvent::NodeQueueAdmitted {
                    run_id: RunId::from("r"),
                    node_id: NodeId::from("n"),
                    lane: ExecutionLane::Normal,
                    waited_ms: 0,
                    bypass: Some(PermitBypassReason::Consultation),
                },
            ),
        ];
        for (raw, event) in cases {
            assert_eq!(serde_json::from_str::<SessionEvent>(raw)?, event);
            assert_eq!(serde_json::to_string(&event)?, raw);
        }
        assert_eq!(
            serde_json::from_str::<crate::TimelineSpanKind>(r#""QueueWait""#)?,
            crate::TimelineSpanKind::QueueWait
        );
        Ok(())
    }

    #[test]
    fn breakpoint_actions_and_held_state_read_their_wire_form() -> Result<(), serde_json::Error> {
        let edited = BTreeMap::from([("spec".to_owned(), "v2".to_owned())]);
        for (raw, action) in [
            (
                r#"{"action":"run"}"#,
                BreakpointActionRequest::Run {
                    brief: None,
                    named_values: None,
                },
            ),
            (
                r#"{"action":"step","brief":"b","named_values":{"spec":"v2"}}"#,
                BreakpointActionRequest::Step {
                    brief: Some("b".to_owned()),
                    named_values: Some(edited),
                },
            ),
            (
                r#"{"action":"skip_with_manual_output","output":{"Text":"done"}}"#,
                BreakpointActionRequest::SkipWithManualOutput {
                    output: FlowValue::Text("done".to_owned()),
                },
            ),
            (
                r#"{"action":"continue_removing_breakpoint"}"#,
                BreakpointActionRequest::ContinueRemovingBreakpoint,
            ),
        ] {
            assert_eq!(
                serde_json::from_str::<BreakpointActionRequest>(raw)?,
                action
            );
            assert_eq!(serde_json::to_string(&action)?, raw);
        }
        let held: HeldBreakpointState = serde_json::from_str(
            r#"{"session_id":"ses_1","target":{"target":"card","card_id":"crd_1"},
            "node_id":"n1","brief":"b","named_values":{"spec":"v1"},"resolved_prompt":"p",
            "expected_output_kind":"Code","can_manual_replace":false,"held_at_utc_ms":3}"#,
        )?;
        assert_eq!(
            held.target,
            BreakpointTarget::Card {
                card_id: CardId::new("crd_1")
            }
        );
        assert_eq!(held.expected_output_kind, OutputKind::Code);
        assert!(!held.can_manual_replace && held.turn_id.is_none());
        Ok(())
    }

    #[test]
    fn integration_card_events_read_their_wire_form() -> Result<(), serde_json::Error> {
        let cases = [
            (
                r#"{"type":"integration_card_added","card_id":"crd_int","round":2,"related_card_ids":["crd_1","crd_2"]}"#,
                SessionEvent::IntegrationCardAdded {
                    card_id: CardId::new("crd_int"),
                    round: 2,
                    related_card_ids: vec![CardId::new("crd_1"), CardId::new("crd_2")],
                },
            ),
            (
                r#"{"type":"follow_up_card_added","card_id":"crd_fu","from_card_id":"crd_1"}"#,
                SessionEvent::FollowUpCardAdded {
                    card_id: CardId::new("crd_fu"),
                    from_card_id: CardId::new("crd_1"),
                },
            ),
            (
                r#"{"type":"card_became_regression","card_id":"crd_int","round":2,"finding":"auth test failed"}"#,
                SessionEvent::CardBecameRegression {
                    card_id: CardId::new("crd_int"),
                    round: 2,
                    finding: "auth test failed".to_owned(),
                },
            ),
        ];
        for (raw, event) in cases {
            assert_eq!(serde_json::from_str::<SessionEvent>(raw)?, event);
            assert_eq!(serde_json::to_string(&event)?, raw);
        }
        Ok(())
    }

    #[test]
    fn preview_dtos_round_trip_and_carry_zero_credential_fields() -> Result<(), serde_json::Error> {
        for (raw, mode) in [
            (r#""command""#, PreviewMode::Command),
            (r#""static_files""#, PreviewMode::StaticFiles),
        ] {
            assert_eq!(serde_json::from_str::<PreviewMode>(raw)?, mode);
            assert_eq!(serde_json::to_string(&mode)?, raw);
        }

        for (raw, status) in [
            (r#""starting""#, PreviewStatus::Starting),
            (r#""running""#, PreviewStatus::Running),
            (r#""stopped""#, PreviewStatus::Stopped),
            (r#""failed""#, PreviewStatus::Failed),
        ] {
            assert_eq!(serde_json::from_str::<PreviewStatus>(raw)?, status);
            assert_eq!(serde_json::to_string(&status)?, raw);
        }

        let minimal_preview = PreviewInstance {
            id: "prv_1".to_owned(),
            folder_id: "fld_1".to_owned(),
            session_id: None,
            card_id: None,
            worktree_key: "main".to_owned(),
            url: "file:///tmp/site/index.html".to_owned(),
            port: None,
            mode: PreviewMode::StaticFiles,
            started_at_utc_ms: 1_700_000_000_000,
            last_active_utc_ms: 1_700_000_005_000,
            status: PreviewStatus::Running,
            exit_code: None,
            error: None,
        };
        let minimal_json = serde_json::to_string(&minimal_preview)?;
        for omitted in ["session_id", "card_id", "port", "exit_code", "error"] {
            assert!(
                !minimal_json.contains(omitted),
                "unexpected {omitted} in {minimal_json}"
            );
        }
        assert_eq!(
            serde_json::from_str::<PreviewInstance>(&minimal_json)?,
            minimal_preview
        );

        let full_preview = PreviewInstance {
            id: "prv_2".to_owned(),
            folder_id: "fld_2".to_owned(),
            session_id: Some(SessionId::new("ses_1")),
            card_id: Some(CardId::new("crd_1")),
            worktree_key: "ses_1:crd_1:fld_2".to_owned(),
            url: "http://127.0.0.1:4173".to_owned(),
            port: Some(4173),
            mode: PreviewMode::Command,
            started_at_utc_ms: 1_700_000_010_000,
            last_active_utc_ms: 1_700_000_020_000,
            status: PreviewStatus::Failed,
            exit_code: Some(1),
            error: Some("port closed".to_owned()),
        };
        let full_json = serde_json::to_string(&full_preview)?;
        assert_eq!(
            serde_json::from_str::<PreviewInstance>(&full_json)?,
            full_preview
        );

        let minimal_req: StartPreviewRequest = serde_json::from_str(r#"{"folder_id":"fld_1"}"#)?;
        assert_eq!(
            minimal_req,
            StartPreviewRequest {
                folder_id: "fld_1".to_owned(),
                session_id: None,
                card_id: None,
                acknowledge_first_start_warning: None,
                open_on_start: None,
            }
        );
        assert_eq!(
            serde_json::to_string(&minimal_req)?,
            r#"{"folder_id":"fld_1"}"#
        );

        let full_req = StartPreviewRequest {
            folder_id: "fld_2".to_owned(),
            session_id: Some(SessionId::new("ses_1")),
            card_id: Some(CardId::new("crd_1")),
            acknowledge_first_start_warning: Some(true),
            open_on_start: Some(false),
        };
        assert_eq!(
            serde_json::from_str::<StartPreviewRequest>(&serde_json::to_string(&full_req)?)?,
            full_req
        );

        let log_resp = PreviewLogResponse {
            preview: full_preview.clone(),
            logs: "listening on http://127.0.0.1:4173\n".to_owned(),
        };
        assert_eq!(
            serde_json::from_str::<PreviewLogResponse>(&serde_json::to_string(&log_resp)?)?,
            log_resp
        );

        // HC2: preview wire DTOs carry zero credential fields.
        for wire in [
            serde_json::to_value(&full_preview)?,
            serde_json::to_value(&full_req)?,
            serde_json::to_value(&log_resp)?,
        ] {
            let keys: Vec<&str> = wire
                .as_object()
                .map_or_default(|fields| fields.keys().map(String::as_str).collect());
            assert!(keys.iter().all(|key| {
                ![
                    "token",
                    "secret",
                    "credential",
                    "password",
                    "auth",
                    "bearer",
                ]
                .iter()
                .any(|word| key.contains(word))
            }));
        }

        Ok(())
    }

    #[test]
    fn expanded_session_events_round_trip_on_the_wire() -> Result<(), serde_json::Error> {
        let cases = [
            r#"{"type":"turn_skipped","turn_id":"trn_1","step_id":"spec","round":1,"reason":"input_is_spec"}"#,
            r#"{"type":"turn_progress","turn_id":"trn_2","done":2,"total":5}"#,
            r#"{"type":"card_updated","card_id":"crd_1","changed_fields":["title","brief"]}"#,
            r#"{"type":"card_deleted","card_id":"crd_2","code":"C-2"}"#,
            r#"{"type":"loop_iteration","run_id":"run_1","loop_id":"loop_1","card_id":"crd_1","iteration":2,"max_iterations":4}"#,
            r#"{"type":"invocation_started","invocation_id":"inv_1","kind":"work","run_id":"run_1","node_id":"dev","agent_id":"coder","turn_id":"trn_2","card_id":"crd_1","iteration":1,"harness_id":"claude","model":"m1","expected_output":"Code"}"#,
            r#"{"type":"invocation_finished","invocation_id":"inv_1","run_id":"run_1","node_id":"dev","succeeded":false,"duration_ms":4200,"error_class":"timeout","output_summary":"timed out"}"#,
            r#"{"type":"tool_called","invocation_id":"inv_1","call_id":"call_1","seq":1,"tool":"ask_agent","args_preview":"q"}"#,
            r#"{"type":"tool_returned","invocation_id":"inv_1","call_id":"call_1","seq":1,"tool":"ask_agent","result_preview":"a","is_error":false,"duration_ms":150}"#,
            r#"{"type":"consult_asked","conversation_id":"talk_1","thread_id":"conv_1","from_node":"dev","to_node":"arch","from_invocation_id":"inv_1","consult_invocation_id":"inv_2","preview":"api?"}"#,
            r#"{"type":"consult_answered","conversation_id":"talk_1","thread_id":"conv_1","from_node":"arch","to_node":"dev","consult_invocation_id":"inv_2","preview":"ok"}"#,
            r#"{"type":"handoff_sent","run_id":"run_1","from_node":"dev","to_node":"qa","card_id":"crd_1","mode":"brief","preview":"ready"}"#,
            r#"{"type":"integration_result","round":1,"card_id":"crd_int","passed":true,"fix_iterations_used":1,"summary":"green"}"#,
            r#"{"type":"artifact_created","artifact":{"id":"art_1","session_id":"ses_1","turn_id":"trn_1","invocation_id":"inv_1","producer":"dev","iteration":1,"name":"spec.md","relative_path":"artifacts/spec.md","type":"document","mime":"text/markdown","blake3_hash":"abc","size_bytes":128,"created_at_utc_ms":10}}"#,
            r#"{"type":"asset_saved","asset":{"hash":"def","kind":"Image","mime":"image/png","size_bytes":512,"filename":"out.png","producer_node":"art"}}"#,
            r#"{"type":"limit_hit","harness_id":"claude","reset_at_utc_ms":9000,"detail":"rate limited"}"#,
            r#"{"type":"limit_cleared","harness_id":"claude","detail":"resumed"}"#,
            r#"{"type":"subagent_started","parent_invocation_id":"inv_1","subagent_id":"sub_1","label":"search"}"#,
            r#"{"type":"subagent_ended","parent_invocation_id":"inv_1","subagent_id":"sub_1","succeeded":true,"duration_ms":320}"#,
            r#"{"type":"process_left_running","invocation_id":"inv_1","process":{"pid":4242,"kind":"server","command":"vite","first_seen_utc_ms":1,"last_seen_utc_ms":9,"left_running":true}}"#,
            r#"{"type":"error_occurred","scope":"runner","message":"boom","details":"stderr"}"#,
        ];
        for raw in cases {
            let parsed: SessionEvent = serde_json::from_str(raw)?;
            assert_eq!(serde_json::to_string(&parsed)?, raw);
        }
        Ok(())
    }

    #[test]
    fn asset_and_picture_events_round_trip_on_the_wire() -> Result<(), serde_json::Error> {
        let file = r#"{"hash":"def","kind":"Image","mime":"image/png","size_bytes":512,"filename":"logo.png","producer_node":"art"}"#;
        let scope = r#""session_id":"ses_1","turn_id":"trn_1","card_id":null,"run_id":"run_1","node_id":"art","invocation_id":"inv_1","agent_id":"agt_1""#;
        let made = format!(
            r#"{{"id":"ast_1",{scope},"name":"logo","try_number":1,"source":{{"from":"code"}},"taken":{{"relative_path":"assets/logo.png","candidates":[{file}],"taken_index":0,"at_utc_ms":20}},"started_at_utc_ms":10}}"#
        );
        let request = |state: &str| {
            format!(
                r#"{{"id":"pic_1",{scope},"try_id":"ast_1","name":"logo","prompt":"a fox","size":{{"width":512,"height":512}},"references":[],"watch_folder":"inbox","target_stem":"assets/logo","asked_at_utc_ms":10,"state":{state}}}"#
            )
        };
        let fulfilled = format!(
            r#"{{"state":"fulfilled","file":{file},"by":"watched_folder","original_name":"fox.png","at_utc_ms":30}}"#
        );
        let cases = [
            format!(r#"{{"type":"asset_saved","asset":{file},"made":{made}}}"#),
            format!(
                r#"{{"type":"picture_requested","request":{}}}"#,
                request(r#"{"state":"pending"}"#)
            ),
            format!(
                r#"{{"type":"picture_fulfilled","request":{}}}"#,
                request(&fulfilled)
            ),
        ];
        for raw in cases {
            let parsed: SessionEvent = serde_json::from_str(&raw)?;
            assert_eq!(serde_json::to_string(&parsed)?, raw);
        }
        Ok(())
    }

    #[test]
    fn stored_event_backward_compat_nested_scope_and_new_event_builders()
    -> Result<(), serde_json::Error> {
        let legacy = r#"{"seq":7,"ts_utc_ms":100,"session_id":"ses_1","payload":{"stream":"session","event":{"type":"round_started","round":1}}}"#;
        let parsed: StoredEvent = serde_json::from_str(legacy)?;
        assert_eq!(
            (
                &parsed.turn_id,
                &parsed.card_id,
                &parsed.node_id,
                &parsed.invocation_id,
                &parsed.top_session_id,
                &parsed.session_path,
            ),
            (&None, &None, &None, &None, &None, &None)
        );
        assert_eq!(serde_json::to_string(&parsed)?, legacy);

        let path = vec![SessionId::new("ses_root"), SessionId::new("ses_child")];
        let scoped = StoredEvent {
            seq: 8,
            ts_utc_ms: 200,
            session_id: Some(SessionId::new("ses_child")),
            run_id: Some(RunId::new("run_1")),
            turn_id: Some(TurnId::new("trn_1")),
            card_id: Some(CardId::new("crd_1")),
            node_id: Some(NodeId::new("dev")),
            invocation_id: Some("inv_1".to_owned()),
            top_session_id: Some(SessionId::new("ses_root")),
            session_path: Some(path.clone()),
            payload: EventPayload::Session(SessionEvent::RoundStarted { round: 2 }),
        };
        assert_eq!(
            serde_json::from_str::<StoredEvent>(&serde_json::to_string(&scoped)?)?,
            scoped
        );

        let built = NewEvent::session(
            SessionId::new("ses_child"),
            Some(RunId::new("run_1")),
            SessionEvent::RoundStarted { round: 2 },
        )
        .with_turn(TurnId::new("trn_1"))
        .with_card(CardId::new("crd_1"))
        .with_node(NodeId::new("dev"))
        .with_invocation("inv_1")
        .with_top_session(SessionId::new("ses_root"))
        .with_session_path(path.clone());
        assert_eq!(built.turn_id(), Some(&TurnId::new("trn_1")));
        assert_eq!(built.card_id(), Some(&CardId::new("crd_1")));
        assert_eq!(built.node_id(), Some(&NodeId::new("dev")));
        assert_eq!(built.invocation_id(), Some("inv_1"));
        assert_eq!(built.top_session_id(), Some(&SessionId::new("ses_root")));
        assert_eq!(built.session_path(), Some(path.as_slice()));
        Ok(())
    }

    #[test]
    fn ephemeral_events_and_ws_client_commands_round_trip() -> Result<(), serde_json::Error> {
        let payloads = [
            (
                "text_delta",
                EphemeralPayload::TextDelta {
                    text: "hi".to_owned(),
                },
            ),
            (
                "reasoning_delta",
                EphemeralPayload::ReasoningDelta {
                    text: "hmm".to_owned(),
                },
            ),
            (
                "log",
                EphemeralPayload::Log {
                    stream: LogStream::Stderr,
                    line: "warn".to_owned(),
                },
            ),
            (
                "progress",
                EphemeralPayload::Progress(crate::live::InvocationProgressEvent {
                    last_action: Some("reading".to_owned()),
                    ..crate::live::InvocationProgressEvent::at(900)
                }),
            ),
            (
                "inside_changed",
                EphemeralPayload::InsideChanged(crate::inside::InsideChangedEvent {
                    active_subagents: 2,
                    ..Default::default()
                }),
            ),
            ("replay_done", EphemeralPayload::ReplayDone),
            (
                "text_so_far",
                EphemeralPayload::TextSoFar {
                    text: "hi there".to_owned(),
                },
            ),
            (
                "reasoning_so_far",
                EphemeralPayload::ReasoningSoFar {
                    text: "hmm".to_owned(),
                },
            ),
        ];
        for (expected_tag, payload) in payloads {
            let mut frame = EphemeralEvent::new(1234, "inv_1", payload);
            assert_eq!(frame.seq, 0);
            let bare = serde_json::to_string(&frame)?;
            for absent in ["top_session_id", "session_path", "turn_id", "card_id"] {
                assert!(!bare.contains(absent), "{absent} in {bare}");
            }
            frame.top_session_id = Some(SessionId::new("ses_root"));
            frame.session_path = Some(vec![SessionId::new("ses_root")]);
            let value = serde_json::to_value(&frame)?;
            assert_eq!(value["seq"], 0);
            assert_eq!(value["payload"]["type"], expected_tag);
            assert_eq!(serde_json::from_value::<EphemeralEvent>(value)?, frame);
        }

        for (raw, cmd) in [
            (
                r#"{"follow":"inv_1"}"#,
                WsClientCommand::Follow("inv_1".to_owned()),
            ),
            (
                r#"{"unfollow":"inv_1"}"#,
                WsClientCommand::Unfollow("inv_1".to_owned()),
            ),
        ] {
            assert_eq!(serde_json::to_string(&cmd)?, raw);
            assert_eq!(serde_json::from_str::<WsClientCommand>(raw)?, cmd);
        }
        Ok(())
    }

    #[test]
    fn invocation_detail_response_round_trips_and_decodes_as_invocation_record()
    -> Result<(), Box<dyn std::error::Error>> {
        let raw_call: ToolCallRecord = serde_json::from_str(
            r#"{"id":"tc_1","invocation_id":"inv_1","seq":1,"tool":"ask_agent",
                "args_json":"{\"agent_id\":\"agt_arch\",\"question\":\"API?\"}",
                "result_preview":"Use REST","result_blob_hash":"h_res","is_error":false,
                "started_at_utc_ms":1700000000100,"duration_ms":420}"#,
        )?;
        let from_call = InspectedToolCall::from(raw_call.clone());
        assert_eq!(
            (
                &from_call.id,
                &from_call.consult_invocation_id,
                &from_call.args_blob,
                &from_call.result_blob
            ),
            (&raw_call.id, &None, &None, &None)
        );
        let from_call_json = serde_json::to_string(&from_call)?;
        for absent in [
            r#""coordinator_command":"#,
            r#""consult_invocation_id":"#,
            r#""args_blob":"#,
            r#""result_blob":"#,
        ] {
            assert!(
                !from_call_json.contains(absent),
                "{absent} in {from_call_json}"
            );
        }

        let shipped: AgentConfigFile = serde_json::from_str(include_str!(
            "../../../definitions/agents/agt_cli_claude.json"
        ))?;
        let mut detail: InvocationDetailResponse = serde_json::from_str(
            r#"{
                "id":"inv_1","run_id":"run_1","node_id":"dev","agent_id":"agt_dev",
                "iteration":2,"is_demo":false,"succeeded":true,"started_at_utc_ms":1700000000000,
                "duration_ms":1250,"input_tokens":1200,"output_tokens":450,"cost_usd":0.024,
                "incomplete_metrics":false,"reasoning_text":"Checked wire parity",
                "reported_tool_calls":[{"name":"cargo_test","summary":"ok","duration_ms":300}],
                "custom_kpis":[{"label":"coverage","value":98.5,"unit":"%"}],
                "prompt":{"system_parts":[{"origin":"AgentSystem","source":"Coder","content":"Write clean Rust."}],"main_parts":[{"origin":"PeerQuestion","source":"Reviewer","content":"Backward compatible?"}]},
                "output_validation":[{"expected_kind":"Code","delivered_kind":"Code","passed":true,"errors":[],"attempt":1}],
                "usage":[{"model":"claude-sonnet-4-6","usage":{"input_tokens":1200,"output_tokens":450},"cached_input_tokens":100,"cache_write_tokens":0,"reasoning_tokens":80,"cost_usd":0.024}],
                "moved":{"meant_harness_id":"ClaudeCode","meant_model":"claude-opus-4-6","harness_id":"ClaudeCode","model":"claude-sonnet-4-6","reason":"rate_limit"},
                "kind":"work","session_id":"ses_1","turn_id":"trn_1","card_id":"crd_1",
                "card_short_id":"C-1","parent_invocation_id":"inv_parent","conversation_id":"talk_1",
                "harness_id":"ClaudeCode","model":"claude-sonnet-4-6","effort":"high",
                "agent_definition_snapshot":{"agent_id":"agt_dev","name":"Developer","role":"Implements","harness_id":"ClaudeCode","model":"claude-sonnet-4-6","effort":"high","system_prompt":"Clean Rust.","main_prompt":"Build","output_contract":{"kind":"code","check_command":null}},
                "session_agent_names":{"agt_dev":"Developer"},
                "prompt_parts":[{"section":"system","origin":"AgentSystem","source":"Coder","content":"Write clean Rust.","size_bytes":17},{"section":"main","origin":"PeerQuestion","source":"Reviewer","content":"Backward compatible?","truncated":true,"size_bytes":70000,"blob_hash":"h_pp"}],
                "prompt_blob":{"blake3_hash":"h_prompt","size_bytes":90000,"mime":"text/plain","truncated":true,"download_url":"/api/blobs/h_prompt"},
                "tool_calls":[{"id":"tc_1","invocation_id":"inv_1","seq":1,"tool":"ask_agent","args_json":"{}","result_preview":"Use REST","result_blob_hash":"h_res","is_error":false,"started_at_utc_ms":1700000000100,"duration_ms":420,"consult_invocation_id":"inv_consult_1","args_blob":{"blake3_hash":"h_args","size_bytes":70000,"mime":"application/json","truncated":true,"download_url":"/api/blobs/h_args"},"result_blob":{"blake3_hash":"h_res","size_bytes":80000,"mime":"text/plain","truncated":true,"download_url":"/api/blobs/h_res"}}],
                "consultation_messages":[{"id":"msg_1","conversation_id":"talk_1","thread_id":"conv_1","sender":"dev","recipient":"arch","kind":"question","content":"API?","invocation_id":"inv_1","created_at_utc_ms":1700000000200}],
                "reasoning_blob":{"blake3_hash":"h_reason","size_bytes":66000,"mime":"text/plain","truncated":true,"download_url":"/api/blobs/h_reason"},
                "output_text":"Implemented",
                "output_blob":{"blake3_hash":"h_out","size_bytes":72000,"mime":"text/markdown","truncated":true,"download_url":"/api/blobs/h_out"},
                "log_blob":{"blake3_hash":"h_log","size_bytes":120000,"mime":"text/plain","truncated":true,"download_url":"/api/blobs/h_log"},
                "artifacts":[{"id":"art_1","session_id":"ses_1","turn_id":"trn_1","card_id":"crd_1","invocation_id":"inv_1","producer":"dev","iteration":2,"name":"diff.patch","relative_path":"artifacts/diff.patch","type":"code_diff","mime":"text/x-diff","blake3_hash":"h_diff","size_bytes":512,"created_at_utc_ms":1700000001000}]
            }"#,
        )?;
        if let Some(snapshot) = detail.agent_definition_snapshot.as_mut() {
            snapshot.config = Some(shipped);
        }

        let encoded = serde_json::to_string(&detail)?;
        let decoded: InvocationDetailResponse = serde_json::from_str(&encoded)?;
        assert_eq!(decoded, detail);
        assert_eq!(
            decoded.tool_calls[0].consult_invocation_id.as_deref(),
            Some("inv_consult_1")
        );
        assert_eq!(
            decoded
                .prompt_blob
                .as_ref()
                .map(|b| (b.truncated, b.size_bytes)),
            Some((true, 90_000))
        );

        let base: crate::InvocationRecord = serde_json::from_str(&encoded)?;
        assert_eq!(
            (
                &base.id,
                &base.run_id,
                &base.node_id,
                &base.agent_id,
                base.iteration
            ),
            (
                &detail.id,
                &detail.run_id,
                &detail.node_id,
                &detail.agent_id,
                detail.iteration
            )
        );
        assert_eq!(
            (
                &base.cost_usd,
                &base.reasoning_text,
                &base.prompt,
                &base.output_validation,
                &base.usage,
                &base.moved
            ),
            (
                &detail.cost_usd,
                &detail.reasoning_text,
                &detail.prompt,
                &detail.output_validation,
                &detail.usage,
                &detail.moved
            )
        );

        let minimal_json = serde_json::to_string(&base)?;
        let from_minimal: InvocationDetailResponse = serde_json::from_str(&minimal_json)?;
        assert_eq!(
            (from_minimal.kind, from_minimal.agent_definition_snapshot),
            (Some(InvocationKind::Work), None)
        );
        let mut bare_base = base;
        bare_base.kind = None;
        let from_bare: InvocationDetailResponse =
            serde_json::from_str(&serde_json::to_string(&bare_base)?)?;
        assert_eq!(
            (from_bare.kind, from_bare.agent_definition_snapshot),
            (None, None)
        );
        assert!(
            from_minimal.session_agent_names.is_empty()
                && from_minimal.prompt_parts.is_empty()
                && from_minimal.tool_calls.is_empty()
                && from_minimal.consultation_messages.is_empty()
                && from_minimal.artifacts.is_empty()
        );
        Ok(())
    }
}
