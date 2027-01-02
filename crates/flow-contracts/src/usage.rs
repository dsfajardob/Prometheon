//! Run usage (FTR-USAGE): one record per finished invocation, with what its CLI reported. A
//! count the CLI did not report is `None` ("not reported"), never 0, and no total or percentage
//! is made up from it. Usage records are workspace records (HC8): METER and CONSUMPTION sum them
//! over the known workspaces on request, there is no central usage table.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, BoardColumn, CardId, CustomAgentKpi, EffortId, FlowId, GateId, HarnessId, NodeId,
    RunId, SessionId, TokenUsage, TurnId,
};

/// What a CLI reported of one invocation's usage, as its stream showed it: the counts with
/// "not reported" kept, its agent turns and the tool calls seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReportedUsage {
    pub tokens: ReportedTokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_turns: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u32>,
}

/// The token counts as a CLI reported them: each one `None` when it was not reported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReportedTokens {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub output_tokens: Option<u64>,
    /// Input tokens read from the CLI's prompt cache (`cached_tokens`, `cache_read_input_tokens`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub cached_tokens: Option<u64>,
}

impl ReportedTokens {
    /// Input and output were both reported (cached tokens are not reported by every CLI).
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.input_tokens.is_some() && self.output_tokens.is_some()
    }
}

/// The counted totals kept before FTR-USAGE: both counts reported.
impl From<TokenUsage> for ReportedTokens {
    fn from(tokens: TokenUsage) -> Self {
        Self {
            input_tokens: Some(tokens.input_tokens),
            output_tokens: Some(tokens.output_tokens),
            cached_tokens: None,
        }
    }
}

/// One finished invocation's usage, as the store's `usage_records` row holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct UsageRecord {
    /// The invocation's id (`invocations.id`): one record per invocation.
    pub invocation_id: String,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub agent_id: AgentId,
    /// The CLI harness that ran it; `None` for a custom program.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_id: Option<HarnessId>,
    #[serde(default)]
    pub source: UsageSource,
    /// What it cost, frozen when it finished (FTR-PRICING); `None` before a cost was set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<crate::RunCostSnapshot>,
    /// It used a tool from the user's library (a library skill or agent).
    #[serde(default)]
    pub used_library_tool: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<EffortId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    /// The session round it ran in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    /// The loop iteration of its node, from 1.
    pub iteration: u32,
    /// A consult's asker: the invocation whose agent asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_invocation_id: Option<String>,
    /// Set on a consult: the node that was asked (with `parent_invocation_id`, one cell of the
    /// consult matrix).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consult_target: Option<NodeId>,
    pub tokens: ReportedTokens,
    /// When it was queued to run; `None` when it started at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub queued_at_utc_ms: Option<i64>,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub first_output_at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub finished_at_utc_ms: Option<i64>,
    /// The agent turns the CLI reported (`num_turns`); `None` when not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_turns: Option<u32>,
    /// The tool calls seen; `None` when the CLI's output shows none it could count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u32>,
    /// The output passed its check; `None` when no check ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_output: Option<bool>,
    /// It ended on a CLI usage limit.
    pub limit_hit: bool,
    /// A demo run's record: kept, never counted in the totals.
    pub is_demo: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_kpis: Vec<CustomAgentKpi>,
}

/// What usage totals are grouped by: one SQL view each (`usage_by_<group>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum UsageGroupBy {
    Agent,
    /// The CLI harness (`group_by=provider` on `GET /api/usage`).
    Harness,
    Card,
    Turn,
    Round,
    Session,
    Flow,
    /// What started it: a run or session, or an agent's test run (`UsageSource`).
    Source,
}

/// What started an invocation whose usage is recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    /// A flow run or a session.
    #[default]
    Run,
    /// An agent's test run: real tokens, no session.
    Trial,
}

impl UsageGroupBy {
    pub const ALL: [Self; 8] = [
        Self::Agent,
        Self::Harness,
        Self::Card,
        Self::Turn,
        Self::Round,
        Self::Session,
        Self::Flow,
        Self::Source,
    ];
}

/// The totals of one group of usage records. A sum is `None` when no record of the group reported
/// that count; the `*_not_reported` counts say how many records left it out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct UsageTotals {
    /// The group's key (agent id, harness id, card id, turn id, `<session id>:<round>`, session
    /// id or flow id); `None` for records without one (a run outside a session, say).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub invocations: u32,
    pub tokens: ReportedTokens,
    pub input_not_reported: u32,
    pub output_not_reported: u32,
    pub cached_not_reported: u32,
    /// Summed over the records that finished.
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<u32>,
    /// Outputs checked, and how many of them passed.
    pub checked_outputs: u32,
    pub valid_outputs: u32,
    pub limit_hits: u32,
    /// What the records cost, billed apart from the plan's API-equivalent (FTR-PRICING).
    #[serde(default)]
    pub money: crate::MoneyBreakdown,
    /// Records whose billing is not known: counted in the API-equivalent ("billing not
    /// confirmed").
    #[serde(default)]
    pub unknown_billing: u32,
    /// Records that used a tool from the user's library.
    #[serde(default)]
    pub library_tool_runs: u32,
    /// The latest price day (`YYYY-MM-DD`) a counted record was priced at from the catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priced_as_of: Option<String>,
}

/// `GET /api/usage`: the totals of the usage records that match, over the known workspaces,
/// and, with `group_by`, one row per group (largest token count first).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct UsageResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<UsageGroupBy>,
    pub totals: UsageTotals,
    pub groups: Vec<UsageTotals>,
    /// The groups past the read's limit, summed as one row; absent when none were left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest: Option<UsageTotals>,
    /// Projects whose store could not be read (older than this Prometheon, unavailable or
    /// failing): their usage is not in these totals. Absent when every store was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stores_left_out: Option<u32>,
}

/// One cell of a session's consult matrix: the consults one agent asked of another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ConsultCell {
    pub asker_agent_id: AgentId,
    pub target_agent_id: AgentId,
    pub consults: u32,
    pub tokens: ReportedTokens,
}

/// How long the session's cards stayed in one board column, counted from their recorded moves
/// (a card's time before its first move is not known, so it is not counted).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ColumnDuration {
    pub column: BoardColumn,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
    /// The cards that spent time there.
    pub cards: u32,
}

/// How long one gate of the session waited for a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct GateWaitTime {
    pub gate_id: GateId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[specta(type = specta_typescript::Number)]
    pub waited_ms: u64,
    /// Still waiting: `waited_ms` runs to the time of the read.
    pub open: bool,
}

/// Where the time of some runs went: from the first start to the end, the time when at least
/// one agent worked, every run's time added up, each agent's time and each step's. A figure
/// that still grows (`ticking`, `running`, a step going on) is counted up to `at_utc_ms`; a
/// screen adds the time since it read them at the same pace.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TimeFigures {
    /// When the figures were counted, in Unix milliseconds.
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    /// From the first start to the last end, or to `at_utc_ms` while `ticking`. `None` when
    /// nothing started, and across sessions (each has its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub wall_ms: Option<u64>,
    /// The session goes on (not paused, not between rounds, not ended): its wall time grows.
    pub ticking: bool,
    /// The time when at least one agent was working (the union of the runs, those of the
    /// sessions inside too): waiting for the person, a run held on a CLI limit and idle gaps
    /// are left out.
    #[specta(type = specta_typescript::Number)]
    pub worked_ms: u64,
    /// Every run's time added up (those of the sessions inside too): three agents working ten
    /// minutes each make thirty.
    #[specta(type = specta_typescript::Number)]
    pub agent_ms: u64,
    /// Runs every run in `agent_ms` was made of.
    pub runs: u32,
    /// Runs working at `at_utc_ms` (those of the sessions inside too): the worked time grows
    /// while one does, the agent time by each of them.
    pub running: u32,
    /// Each agent's own time, the longest first: in a session, its own runs only.
    pub agents: Vec<AgentTime>,
    /// Each step's time, in the session's order; empty across sessions.
    pub steps: Vec<StepTime>,
    /// The round the steps are of, once the session has had more than one: the steps of the
    /// rounds before are not in `steps`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_round: Option<u32>,
}

/// One agent's time: every run of it added up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentTime {
    pub agent_id: AgentId,
    /// Its name where the daemon knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub ms: u64,
    pub runs: u32,
    /// Of `runs`, those working at the figures' time: its time grows by each.
    pub running: u32,
}

/// Where a step stands for its time: it grows only while `Running` or `WaitingForYou`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum StepState {
    /// Ended (or the session did): its time stands.
    #[default]
    Done,
    Running,
    /// Going on, waiting for the person: its time grows, no agent works.
    WaitingForYou,
    /// Going on in a paused session: its time stands at the pause.
    Paused,
}

/// One step's time: from its start to its end, or to the figures' time while it goes on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StepTime {
    /// The turn's id.
    pub key: String,
    pub label: String,
    #[specta(type = specta_typescript::Number)]
    pub ms: u64,
    pub state: StepState,
}

/// `GET /api/sessions/{id}/usage`: a session's usage, read from its workspace's records.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SessionUsageReport {
    pub session_id: SessionId,
    /// The header: the session's totals.
    pub totals: UsageTotals,
    /// The agents with a record whose input or output count was not reported, or that never
    /// finished: their totals fall short.
    pub incomplete_agents: Vec<AgentId>,
    pub by_agent: Vec<UsageTotals>,
    pub by_harness: Vec<UsageTotals>,
    pub by_turn: Vec<UsageTotals>,
    /// Keyed `<session id>:<round>`.
    pub by_round: Vec<UsageTotals>,
    /// The ten cards that used the most tokens.
    pub top_cards: Vec<UsageTotals>,
    pub consults: Vec<ConsultCell>,
    pub column_durations: Vec<ColumnDuration>,
    pub gate_waits: Vec<GateWaitTime>,
    /// Its runs' sub-agents ("of which sub-agents"); `None` when no run started one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_agents: Option<crate::inside::SubAgentShare>,
    /// Where its time went, its running runs counted to the time of the read. Absent from an
    /// older daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<TimeFigures>,
}
