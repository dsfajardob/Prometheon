//! Pure one-agent authored flow constructor for trial runs (FTR-TRIAL).

use flow_contracts::{
    AgentId, AgentOverride, EdgeInteraction, EdgeKind, FlowEdge, FlowGraph, FlowId, FlowNode,
    NodeId, NodeKind, NodePosition, PortId, default_ports_for_kind, ports,
};

pub const TRIAL_AGENT_NODE_ID: &str = "trial_agent";

fn mk_node(id: &str, label: &str, x: f64, kind: NodeKind) -> FlowNode {
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id: NodeId::from(id),
        label: label.to_owned(),
        position: NodePosition { x, y: 0.0 },
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

/// Builds a valid authored one-agent [`FlowGraph`] (`Start -> Agent(brief) -> End`) for a trial run.
#[must_use]
pub fn trial_flow(agent_id: &AgentId, brief: &str) -> FlowGraph {
    let agent_kind = NodeKind::Agent {
        agent_id: Some(agent_id.clone()),
        overrides: Some(AgentOverride {
            main_prompt: Some(brief.to_owned()),
            ..AgentOverride::default()
        }),
        output_globs: Vec::new(),
        required_output: None,
    };
    FlowGraph {
        id: FlowId::new(format!("trial_{agent_id}")),
        name: format!("Trial ({agent_id})"),
        description: String::new(),
        nodes: vec![
            mk_node("start", "Start", 0.0, NodeKind::Start {}),
            mk_node(TRIAL_AGENT_NODE_ID, agent_id.as_str(), 280.0, agent_kind),
            mk_node("end", "End", 560.0, NodeKind::End {}),
        ],
        edges: vec![FlowEdge {
            id: "e_start_trial".to_owned(),
            source_node: NodeId::from("start"),
            source_port: PortId::from(ports::START_OUT),
            target_node: NodeId::from(TRIAL_AGENT_NODE_ID),
            target_port: PortId::from(ports::HARNESS_IN_FEEDBACK),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        }],
        ui_meta: None,
    }
}
