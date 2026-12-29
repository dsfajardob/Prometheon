//! Pre-launch workspace validation, disabled-node resolution, and plain-run guards.

use std::{collections::BTreeSet, path::Path};

use flow_contracts::{
    AgentId, FieldValidationError, FlowConfigFile, FlowGraph, NodeId, NodeKind,
    ValidationDiagnostic, ValidationError, WorkspacePaths,
};
use flow_engine::executors::subflow::SUBFLOW_NEEDS_SESSION;

use crate::{
    error::Spec002ApiError,
    folder_probe::inspect_workspace_folder,
    workspace_stores::{is_blank_or_relative_path, validate_workspace_dir},
};

use super::{RunLaunch, StartRunError};

fn root_path_validation_error(code: &str, message: String) -> StartRunError {
    StartRunError::Spec002(Spec002ApiError::unprocessable(
        message.clone(),
        vec![FieldValidationError {
            field: "root_path".to_owned(),
            code: code.to_owned(),
            message,
        }],
    ))
}

pub(super) fn plain_graph_disabled_ids(
    flow: &FlowGraph,
    disabled_nodes: &BTreeSet<NodeId>,
) -> BTreeSet<NodeId> {
    flow.nodes
        .iter()
        .filter(|n| {
            let ui = n.ui_meta.as_ref();
            let ov_off = matches!(
                &n.kind,
                NodeKind::Agent {
                    overrides: Some(ov),
                    ..
                } if ov.enabled == Some(false)
            );
            disabled_nodes.contains(&n.id)
                || ov_off
                || ui.is_some_and(|m| {
                    m.enabled == Some(false)
                        || (m.override_patch.as_ref()).is_some_and(|o| o.enabled == Some(false))
                })
        })
        .map(|n| n.id.clone())
        .collect()
}

pub(super) fn plain_config_disabled_ids(
    config: &FlowConfigFile,
    disabled_nodes: &BTreeSet<NodeId>,
) -> BTreeSet<NodeId> {
    let agent_off = config
        .agents
        .iter()
        .filter(|a| {
            disabled_nodes.contains(&a.node_id)
                || a.enabled == Some(false)
                || a.overrides
                    .as_ref()
                    .is_some_and(|o| o.enabled == Some(false))
                || (a.override_patch.as_ref()).is_some_and(|o| o.enabled == Some(false))
        })
        .map(|a| a.node_id.clone());
    let code_off = config
        .code_nodes
        .iter()
        .flatten()
        .filter(|c| disabled_nodes.contains(&c.node_id) || c.enabled == Some(false))
        .map(|c| c.node_id.clone());
    let router_off = config
        .routers
        .iter()
        .flatten()
        .filter(|r| disabled_nodes.contains(&r.node_id) || r.enabled == Some(false))
        .map(|r| r.node_id.clone());
    disabled_nodes
        .iter()
        .cloned()
        .chain(agent_off)
        .chain(code_off)
        .chain(router_off)
        .collect()
}

/// Why a plain run of a flow (outside a session) does not start: it asks no one and narrows
/// nothing, so a flow with a step or review node that waits for the person, or a step that
/// takes less than all of a value, runs only as a session. `None` for a session's run and any
/// other flow.
pub(super) fn plain_run_refusal(
    launch: &RunLaunch,
    disabled_nodes: &BTreeSet<NodeId>,
) -> Option<String> {
    const WAITS_MSG: &str = "This flow has a step that waits for you. Start it as a session.";
    const ROUNDS_MSG: &str =
        "This flow hands work on to its next round or talks back. Start it as a session.";
    let (steps, has_human_review, runs_flow, waits_forever) = match launch {
        RunLaunch::Graph {
            flow,
            session: None,
            ..
        } => {
            let steps = flow
                .ui_meta
                .as_ref()
                .map_or(&[][..], |m| m.turns.as_slice());
            let off = plain_graph_disabled_ids(flow, disabled_nodes);
            let review = flow.nodes.iter().any(|n| {
                !off.contains(&n.id)
                    && n.ui_meta.as_ref().and_then(|m| m.gate_role)
                        == Some(flow_contracts::FlowGateRole::HumanReview)
            });
            let runs_flow = (flow.nodes.iter())
                .any(|n| !off.contains(&n.id) && matches!(n.kind, NodeKind::SubFlow { .. }));
            let on = |e: &&flow_contracts::FlowEdge| {
                e.kind == flow_contracts::EdgeKind::Forward
                    && !off.contains(&e.source_node)
                    && !off.contains(&e.target_node)
            };
            let links: Vec<_> = (flow.edges.iter().filter(on))
                .map(|e| {
                    (
                        &e.source_node,
                        &e.target_node,
                        e.interaction.unwrap_or_default(),
                    )
                })
                .collect();
            let waits = flow_engine::plain_run_waits_forever(&links);
            (steps, review, runs_flow, waits)
        }
        RunLaunch::Config { config, .. } => {
            let off = plain_config_disabled_ids(config, disabled_nodes);
            let review = config.agents.iter().any(|a| {
                !off.contains(&a.node_id)
                    && a.gate_role == Some(flow_contracts::FlowGateRole::HumanReview)
            });
            let runs_flow = (config.subflow_nodes.iter().flatten())
                .any(|s| s.enabled != Some(false) && !off.contains(&s.node_id));
            let on = |c: &&flow_contracts::FlowConnectionDef| {
                c.kind == flow_contracts::EdgeKind::Forward
                    && !off.contains(&c.from_node)
                    && !off.contains(&c.to_node)
            };
            let links: Vec<_> = (config.connections.iter().filter(on))
                .map(|c| (&c.from_node, &c.to_node, c.interaction))
                .collect();
            let waits = flow_engine::plain_run_waits_forever(&links);
            (config.turns.as_slice(), review, runs_flow, waits)
        }
        RunLaunch::Graph {
            session: Some(_), ..
        }
        | RunLaunch::Trial { .. } => (&[][..], false, false, false),
    };
    // A flow step's child needs a session to be its parent.
    if runs_flow {
        return Some(SUBFLOW_NEEDS_SESSION.to_owned());
    }
    // Only a session's rounds and conversations take what a next-round link or a talk back
    // hands on: a plain run would wait for it for good.
    if waits_forever {
        return Some(ROUNDS_MSG.to_owned());
    }
    if has_human_review || steps.iter().any(flow_contracts::FlowTurnDef::waits_for_me) {
        return Some(WAITS_MSG.to_owned());
    }
    let narrows = |s: &&flow_contracts::FlowTurnDef| {
        let mut entries = s.inputs.iter().flatten();
        entries.any(|i| !matches!(i, flow_contracts::StepInputDef::Whole { .. }))
    };
    steps.iter().find(narrows).map(|s| {
        format!(
            "Step '{}' takes only part of what it is handed. Start it as a session.",
            s.title
        )
    })
}

pub(super) fn is_legacy_unauthored_only_code(code: &str) -> bool {
    matches!(
        code,
        "missing_start_node"
            | "missing_node_turn"
            | "invalid_verdict_source"
            | "non_exhaustive_conditional_branches"
    )
}

pub(super) fn diagnostic_to_validation_error(
    diag: &ValidationDiagnostic,
    flow: &FlowGraph,
) -> Option<ValidationError> {
    match diag.code.as_str() {
        "agent_not_chosen" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::AgentNotChosen { node_id }),
        "unknown_agent" => diag.node_id.clone().map(|node_id| {
            let agent_id = flow
                .nodes
                .iter()
                .find(|n| n.id == node_id)
                .and_then(|n| match &n.kind {
                    NodeKind::Agent {
                        agent_id: Some(id), ..
                    } => Some(id.clone()),
                    NodeKind::Start {}
                    | NodeKind::End {}
                    | NodeKind::Input { .. }
                    | NodeKind::Code { .. }
                    | NodeKind::Agent { agent_id: None, .. }
                    | NodeKind::Harness { .. }
                    | NodeKind::LoopController { .. }
                    | NodeKind::Router { .. }
                    | NodeKind::SubFlow { .. } => None,
                })
                .unwrap_or_else(|| AgentId::new(""));
            ValidationError::UnknownAgent { node_id, agent_id }
        }),
        "duplicate_node_id" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::DuplicateNodeId { node_id }),
        "duplicate_edge_id" => diag
            .edge_id
            .clone()
            .map(|edge_id| ValidationError::DuplicateEdgeId { edge_id }),
        "invalid_end_connection" => diag
            .edge_id
            .clone()
            .zip(diag.node_id.clone())
            .map(|(edge_id, node_id)| ValidationError::InvalidEndConnection { edge_id, node_id }),
        "unguarded_cycle" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::UnguardedCycle {
                nodes: vec![node_id],
            }),
        "raw_command_node" => diag
            .node_id
            .clone()
            .map(|node_id| ValidationError::RawCommandNode { node_id }),
        _ => None,
    }
}

pub(super) fn diagnostic_to_field_error(diag: ValidationDiagnostic) -> FieldValidationError {
    let field = diag
        .node_id
        .as_ref()
        .map(|id| format!("nodes.{id}"))
        .or_else(|| diag.edge_id.as_ref().map(|id| format!("edges.{id}")))
        .or_else(|| diag.turn_id.as_ref().map(|id| format!("turns.{id}")))
        .or_else(|| diag.loop_id.as_ref().map(|id| format!("loops.{id}")))
        .unwrap_or_else(|| "graph".to_owned());
    FieldValidationError {
        field,
        code: diag.code,
        message: diag.message,
    }
}

pub(super) async fn validate_run_workspace(
    raw: &Path,
    data_dir: Option<&Path>,
) -> Result<WorkspacePaths, StartRunError> {
    if is_blank_or_relative_path(raw) {
        return Err(root_path_validation_error(
            "invalid_directory",
            format!(
                "workspace folder '{}' must be an explicit absolute directory path",
                raw.display()
            ),
        ));
    }
    let workspace = validate_workspace_dir(raw, data_dir)
        .await
        .map_err(|err| root_path_validation_error("invalid_directory", err.to_string()))?;
    let inspected = inspect_workspace_folder(&workspace.workspace_root)
        .await
        .map_err(|err| {
            StartRunError::Spec002(Spec002ApiError::unprocessable(
                err.message.clone(),
                vec![err],
            ))
        })?;
    if !inspected.is_writable_on_disk {
        return Err(root_path_validation_error(
            "folder_not_writable",
            format!(
                "workspace folder '{}' is not writable on disk",
                inspected.canonical_path.display()
            ),
        ));
    }
    Ok(workspace)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_plain_run_of_a_flow_that_hands_on_to_the_next_round_or_talks_back_is_refused() {
        let launch = |connections: serde_json::Value| -> RunLaunch {
            let config = serde_json::json!({
                "schema_version": 1, "flow_id": "flw_r", "name": "R", "description": "",
                "is_template": false, "engine_class": "TurnRoundFlowEngine",
                "start_node": {"node_id": "start", "label": "Start", "position": {"x": 0, "y": 0}},
                "end_node": {"node_id": "end", "label": "End", "position": {"x": 9, "y": 0}},
                "turns": [{"id": "s", "order_index": 1, "title": "S", "description": ""}],
                "inputs": [], "loops": [],
                "agents": [
                    {"node_id": "a", "label": "a", "agent_id": "agt_a", "turn_id": "s", "position": {"x": 1, "y": 0}},
                    {"node_id": "b", "label": "b", "agent_id": "agt_b", "turn_id": "s", "position": {"x": 2, "y": 0}}
                ],
                "connections": connections,
            });
            let config = serde_json::from_value(config).unwrap_or_else(|e| panic!("config: {e}"));
            RunLaunch::Config {
                config: Box::new(config),
                workspace_root: PathBuf::from("/w"),
                brief: String::new(),
            }
        };
        let link = |from: &str, to: &str, interaction: &str| {
            serde_json::json!({"id": format!("{from}>{to}"), "from_node": from, "from_port": "text",
                "to_node": to, "to_port": "prompt", "kind": "Forward", "interaction": interaction})
        };
        let off = BTreeSet::new();
        let handoff = link("a", "b", "OutputHandoff");
        let alone = launch(serde_json::json!([handoff]));
        assert_eq!(plain_run_refusal(&alone, &off), None);
        let one_way_talk = link("a", "b", "Conversation");
        assert_eq!(
            plain_run_refusal(&launch(serde_json::json!([one_way_talk])), &off),
            None
        );
        for back in [
            link("b", "a", "NextRound"),
            link("b", "b", "NextRound"),
            link("b", "a", "Conversation"),
        ] {
            let both = launch(serde_json::json!([handoff.clone(), back]));
            let refused = plain_run_refusal(&both, &off);
            let refused = refused.unwrap_or_default();
            assert!(
                refused.ends_with("Start it as a session."),
                "{back}: {refused}"
            );
        }
    }
}
