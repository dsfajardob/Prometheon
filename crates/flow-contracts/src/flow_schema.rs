//! Parts of the flow definition that steer a session (IMPLEMENTATION_PLAN.md §2.4): the gate a
//! step opens and the settings a flow runs with. They are data in `flows/<flow_id>.json`, so
//! when work waits for the user is decided by the flow and never by code.
//!
//! This module holds types only. No logic, no I/O.

use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    CommitAuthorMode, DeliveryPolicy, FlowId, GateKind, NodeId, NodePosition, OutputKind, PortId,
    StepId,
};

/// The decision a step waits for once its output is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StepGateDef {
    pub kind: GateKind,
    /// What the user is asked, in one sentence. A default wording is used when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// How a flow runs as a session. In a flow file every field is optional and a missing field
/// means "not set here". In a session's events the settings are resolved: every field is
/// present except `max_rounds`, where a missing value means one round, and an empty
/// `auto_resolve_gates` means no gate resolves by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowSettings {
    /// Gates that resolve as approved without the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_resolve_gates: Option<Vec<GateKind>>,
    /// Let an agent of the flow answer questions meant for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_answer_questions: Option<bool>,
    /// The most rounds a session runs while cards are left (it counts only for a flow with a
    /// per-card step); at the cap the session ends `StoppedAtLimit` and asks nothing. Missing
    /// means one round. A flow that repeats takes its rounds from `FlowConfigFile::repeat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery_policy: Option<DeliveryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_author_mode: Option<CommitAuthorMode>,
}

/// Alias for `FlowSettings` in flow schema definitions.
pub type FlowSettingsDef = FlowSettings;

/// How context and workspace state are handed off across an edge. An edge without a mode
/// hands off a brief (`Brief`); `PassThrough` forwards the upstream output unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    #[default]
    Brief,
    PassThrough,
    Full,
    Summary,
    WorkspaceOnly,
    DataOnly,
}

/// Who may ask whom along a talk line. Files may also write `forward` for `one_way` and `both`
/// for `two_way`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TalkDirection {
    /// `from_node` asks `to_node`.
    OneWay,
    /// Either side asks the other.
    TwoWay,
    /// `to_node` asks `from_node`.
    Reverse,
}

impl<'de> Deserialize<'de> for TalkDirection {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Written {
            #[serde(alias = "forward")]
            OneWay,
            #[serde(alias = "both")]
            TwoWay,
            Reverse,
        }
        Ok(match Written::deserialize(deserializer)? {
            Written::OneWay => Self::OneWay,
            Written::TwoWay => Self::TwoWay,
            Written::Reverse => Self::Reverse,
        })
    }
}

/// A single branch rule evaluated by a `Router` node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RouterBranchRule {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    pub is_default: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_port: Option<PortId>,
}

/// Declarative binding for a `Router` node in a `FlowConfigFile`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowRouterBindingDef {
    pub node_id: NodeId,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_loop_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_field: Option<String>,
    #[serde(default)]
    pub routes: Vec<RouterBranchRule>,
    pub position: NodePosition,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// Per-turn metadata for a shared node participating in multiple turns.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct FlowNodeTurnTask {
    pub turn_id: StepId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_kind: Option<OutputKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<NodePosition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_loop_id: Option<NodeId>,
}

/// Declarative talk-line connection between two nodes: who may consult whom, and how often.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowTalkLineDef {
    pub id: String,
    pub from_node: NodeId,
    pub to_node: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<TalkDirection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<StepId>,
    /// `None` means enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Messages the conversation may hold before it closes; `None` means the engine default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_messages: Option<NonZeroU32>,
    /// What the agents talk about, shown to both sides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Changes to this line in single steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_overrides: Option<Vec<TalkLineStepOverride>>,
}

/// A talk line's settings in one step. A field left `None` keeps the line's own value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TalkLineStepOverride {
    pub turn_id: StepId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_messages: Option<NonZeroU32>,
}

/// Per-turn summary returned inside `FlowOverviewResponse`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowOverviewTurnSummary {
    pub turn_id: StepId,
    pub title: String,
    pub active_node_ids: Vec<NodeId>,
    pub entry_node_ids: Vec<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_kind: Option<OutputKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<StepGateDef>,
}

/// High-level flow overview response summarizing turns, nodes, and talk lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FlowOverviewResponse {
    pub flow_id: FlowId,
    pub name: String,
    pub description: String,
    pub turns: Vec<FlowOverviewTurnSummary>,
    pub active_node_ids: Vec<NodeId>,
    pub entry_node_ids: Vec<NodeId>,
    pub input_node_ids: Vec<NodeId>,
    pub loop_node_ids: Vec<NodeId>,
    pub router_node_ids: Vec<NodeId>,
    pub talk_lines: Vec<FlowTalkLineDef>,
    /// The flow's flow steps and what the flows they run take and return; missing when it has
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subflow_nodes: Option<Vec<crate::FlowOverviewSubFlowSummary>>,
}
