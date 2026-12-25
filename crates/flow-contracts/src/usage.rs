//! Run usage (FTR-USAGE): one record per finished invocation, with what its CLI reported. A
//! count the CLI did not report is `None` ("not reported"), never 0, and no total or percentage
//! is made up from it. Usage records are workspace records (HC8): METER and CONSUMPTION sum them
//! over the known workspaces on request, there is no central usage table.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, CardId, CustomAgentKpi, EffortId, FlowId, HarnessId, NodeId, RunId, SessionId,
    TokenUsage, TurnId,
};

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
    Harness,
    Card,
    Turn,
    Round,
    Session,
    Flow,
}

impl UsageGroupBy {
    pub const ALL: [Self; 7] = [
        Self::Agent,
        Self::Harness,
        Self::Card,
        Self::Turn,
        Self::Round,
        Self::Session,
        Self::Flow,
    ];

    /// The view that holds these totals.
    #[must_use]
    pub const fn view(self) -> &'static str {
        match self {
            Self::Agent => "usage_by_agent",
            Self::Harness => "usage_by_harness",
            Self::Card => "usage_by_card",
            Self::Turn => "usage_by_turn",
            Self::Round => "usage_by_round",
            Self::Session => "usage_by_session",
            Self::Flow => "usage_by_flow",
        }
    }
}

/// One row of a `usage_by_<group>` view. A sum is `None` when no record of the group reported
/// that count; the `*_not_reported` counts say how many records left it out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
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
}
