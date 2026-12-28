use std::collections::HashSet;

use flow_contracts::{
    AssetKind, ContractError, ContractResult, FlowAgentBindingDef, FlowCodeBindingDef,
    FlowConfigFile, FlowConnectionDef, FlowEndpointNodeDef, FlowEngineBackend, FlowGraph,
    FlowGraphUiMeta, FlowInputBindingDef, FlowInputMediaKind, FlowLoopBindingDef, FlowNode,
    FlowNodeUiMeta, FlowRouterBindingDef, FlowSettings, FlowSubFlowBindingDef, FlowValue, NodeId,
    NodeKind, NodePosition, YoloConfig, default_ports_for_kind,
};

/// The YOLO switches a flow's settings turn on by default, carried on its graph
/// (`FlowGraphUiMeta::default_yolo`) so every reader of the graph sees the launch defaults.
fn flow_default_yolo(config: &FlowConfigFile) -> Option<YoloConfig> {
    let settings = config.settings.as_ref()?;
    let yolo = YoloConfig {
        auto_resolve_gates: settings.auto_resolve_gates.clone(),
        auto_answer_questions: settings.auto_answer_questions,
    };
    (yolo != YoloConfig::default()).then_some(yolo)
}

/// The settings a graph carries back into its flow file: only the YOLO switches
/// (`FlowGraphUiMeta::default_yolo`). The other settings are not on the graph; whoever writes
/// the file over a stored one keeps them from it.
fn graph_flow_settings(meta: Option<&FlowGraphUiMeta>) -> Option<FlowSettings> {
    let yolo = meta?.default_yolo.as_ref()?;
    (*yolo != YoloConfig::default()).then(|| FlowSettings {
        auto_resolve_gates: yolo.auto_resolve_gates.clone(),
        auto_answer_questions: yolo.auto_answer_questions,
        ..FlowSettings::default()
    })
}

const ENGINE_CLASS_NAME: &str = "TurnRoundFlowEngine";
const DEFAULT_START_NODE_ID: &str = "node-start";
const DEFAULT_END_NODE_ID: &str = "node-end";
const DEFAULT_START_POS: NodePosition = NodePosition { x: 40.0, y: 220.0 };
const DEFAULT_END_OFFSET_X: f64 = 260.0;
const DEFAULT_END_Y: f64 = 220.0;

/// Pure-code flow engine class encapsulating Turn & Round graph lifecycle,
/// config extraction, and config-to-graph compilation.
#[derive(Clone, Copy, Debug, Default)]
pub struct TurnRoundFlowEngine;

/// Returns the default concrete [`TurnRoundFlowEngine`] instance.
#[must_use]
pub fn default_flow_engine() -> TurnRoundFlowEngine {
    TurnRoundFlowEngine
}

fn unique_node_id(nodes: &[FlowNode], base: &str) -> NodeId {
    let existing: HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    if !existing.contains(base) {
        return NodeId::from(base);
    }
    let mut suffix = 2_u32;
    loop {
        let candidate = format!("{base}-{suffix}");
        if !existing.contains(candidate.as_str()) {
            return NodeId::from(candidate);
        }
        suffix = suffix.saturating_add(1);
    }
}

fn rightmost_node_x(nodes: &[FlowNode]) -> f64 {
    nodes
        .iter()
        .map(|node| node.position.x)
        .reduce(f64::max)
        .unwrap_or(DEFAULT_START_POS.x)
}

fn infer_media_kind(value: &FlowValue) -> FlowInputMediaKind {
    match value {
        FlowValue::Workspace(_) => FlowInputMediaKind::Workspace,
        FlowValue::Asset(handle) => match handle.kind {
            AssetKind::Video => FlowInputMediaKind::Video,
            AssetKind::Code => FlowInputMediaKind::Code,
            AssetKind::Text | AssetKind::Log | AssetKind::Data => FlowInputMediaKind::Text,
            AssetKind::Image
            | AssetKind::Model3d
            | AssetKind::Binary
            | AssetKind::Audio
            | AssetKind::Font
            | AssetKind::Scene => FlowInputMediaKind::Image,
        },
        FlowValue::Text(_) | FlowValue::Json(_) | FlowValue::Skip => FlowInputMediaKind::Text,
    }
}

fn build_start_node(id: NodeId, label: String, position: NodePosition) -> FlowNode {
    let kind = NodeKind::Start {};
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id,
        label,
        position,
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

fn build_end_node(id: NodeId, label: String, position: NodePosition) -> FlowNode {
    let kind = NodeKind::End {};
    let (inputs, outputs) = default_ports_for_kind(&kind);
    FlowNode {
        id,
        label,
        position,
        kind,
        inputs,
        outputs,
        ui_meta: None,
    }
}

impl FlowEngineBackend for TurnRoundFlowEngine {
    fn class_name(&self) -> &'static str {
        ENGINE_CLASS_NAME
    }

    fn ensure_start_and_end_nodes(&self, graph: &mut FlowGraph) {
        let has_start = graph
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::Start {}));
        if !has_start {
            let start_id = unique_node_id(&graph.nodes, DEFAULT_START_NODE_ID);
            let start_node = build_start_node(start_id, "Start".to_owned(), DEFAULT_START_POS);
            graph.nodes.insert(0, start_node);
        }

        let has_end = graph
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::End {}));
        if !has_end {
            let end_id = unique_node_id(&graph.nodes, DEFAULT_END_NODE_ID);
            let end_x = rightmost_node_x(&graph.nodes) + DEFAULT_END_OFFSET_X;
            let end_node = build_end_node(
                end_id,
                "End".to_owned(),
                NodePosition {
                    x: end_x,
                    y: DEFAULT_END_Y,
                },
            );
            graph.nodes.push(end_node);
        }
    }

    fn extract_config_file(
        &self,
        graph: &FlowGraph,
        is_template: bool,
    ) -> ContractResult<FlowConfigFile> {
        let mut start_node: Option<FlowEndpointNodeDef> = None;
        let mut end_node: Option<FlowEndpointNodeDef> = None;
        let mut inputs = Vec::new();
        let mut agents = Vec::new();
        let mut loops = Vec::new();
        let mut routers = Vec::new();
        let mut code_nodes = Vec::new();
        let mut subflow_nodes = Vec::new();

        for node in &graph.nodes {
            let ui_meta = node.ui_meta.as_ref();
            match &node.kind {
                NodeKind::Start {} => {
                    if start_node.is_none() {
                        start_node = Some(FlowEndpointNodeDef {
                            node_id: node.id.clone(),
                            label: node.label.clone(),
                            position: node.position,
                        });
                    }
                }
                NodeKind::End {} => {
                    if end_node.is_none() {
                        end_node = Some(FlowEndpointNodeDef {
                            node_id: node.id.clone(),
                            label: node.label.clone(),
                            position: node.position,
                        });
                    }
                }
                NodeKind::Input { value } => {
                    let media_kind = ui_meta
                        .and_then(|meta| meta.input_media_kind)
                        .unwrap_or_else(|| infer_media_kind(value));
                    inputs.push(FlowInputBindingDef {
                        node_id: node.id.clone(),
                        label: node.label.clone(),
                        media_kind,
                        value: value.clone(),
                        turn_id: ui_meta.and_then(|meta| meta.turn_id.clone()),
                        position: node.position,
                    });
                }
                NodeKind::Agent {
                    agent_id,
                    overrides,
                    output_globs,
                    required_output,
                } => {
                    agents.push(FlowAgentBindingDef {
                        node_id: node.id.clone(),
                        label: node.label.clone(),
                        agent_id: agent_id.clone(),
                        output_kind: *required_output,
                        turn_id: ui_meta.and_then(|meta| meta.turn_id.clone()),
                        round_id: ui_meta.and_then(|meta| meta.round_id.clone()),
                        parent_loop_id: ui_meta.and_then(|meta| meta.parent_loop_id.clone()),
                        gate_role: ui_meta.and_then(|meta| meta.gate_role),
                        consult_agent_names: ui_meta
                            .and_then(|meta| meta.consult_agent_names.clone()),
                        output_globs: if output_globs.is_empty() {
                            None
                        } else {
                            Some(output_globs.clone())
                        },
                        position: node.position,
                        overrides: overrides.clone(),
                        override_patch: ui_meta.and_then(|meta| meta.override_patch.clone()),
                        enabled: ui_meta.and_then(|meta| meta.enabled),
                        owned_paths: ui_meta.and_then(|meta| meta.owned_paths.clone()),
                        stops_yolo: ui_meta.and_then(|meta| meta.stops_yolo),
                        turn_tasks: ui_meta.and_then(|meta| meta.turn_tasks.clone()),
                    });
                }
                NodeKind::Code {
                    language,
                    script,
                    output_kind,
                    writes_code,
                    timeout_secs,
                    env_names,
                    reviewed,
                    data_fields,
                } => {
                    code_nodes.push(FlowCodeBindingDef {
                        node_id: node.id.clone(),
                        label: node.label.clone(),
                        language: *language,
                        script: script.clone(),
                        output_kind: *output_kind,
                        writes_code: *writes_code,
                        timeout_secs: *timeout_secs,
                        env_names: env_names.clone(),
                        reviewed: *reviewed,
                        data_fields: data_fields.clone(),
                        turn_id: ui_meta.and_then(|meta| meta.turn_id.clone()),
                        round_id: ui_meta.and_then(|meta| meta.round_id.clone()),
                        parent_loop_id: ui_meta.and_then(|meta| meta.parent_loop_id.clone()),
                        position: node.position,
                        enabled: ui_meta.and_then(|meta| meta.enabled),
                    });
                }
                NodeKind::Harness { .. } => {
                    return Err(ContractError::InvalidInput(format!(
                        "cannot extract FlowConfigFile: node '{}' ('{}') is a raw Harness node",
                        node.id, node.label
                    )));
                }
                NodeKind::LoopController { policy } => {
                    loops.push(FlowLoopBindingDef {
                        node_id: node.id.clone(),
                        label: node.label.clone(),
                        turn_id: ui_meta.and_then(|meta| meta.turn_id.clone()),
                        round_id: ui_meta.and_then(|meta| meta.round_id.clone()),
                        member_node_ids: ui_meta
                            .and_then(|meta| meta.loop_member_ids.clone())
                            .unwrap_or_default(),
                        policy: policy.clone(),
                        position: node.position,
                    });
                }
                NodeKind::Router {
                    route_field,
                    routes,
                } => {
                    routers.push(FlowRouterBindingDef {
                        node_id: node.id.clone(),
                        label: node.label.clone(),
                        turn_id: ui_meta.and_then(|meta| meta.turn_id.clone()),
                        round_id: ui_meta.and_then(|meta| meta.round_id.clone()),
                        parent_loop_id: ui_meta.and_then(|meta| meta.parent_loop_id.clone()),
                        route_field: route_field.clone(),
                        routes: routes.clone(),
                        position: node.position,
                        enabled: ui_meta.and_then(|meta| meta.enabled),
                    });
                }
                NodeKind::SubFlow {
                    flow_id,
                    pinned_version,
                    output_kind,
                    input_template,
                    given_bindings,
                    folder_access,
                    yolo,
                    limits,
                    skip_spec_if_card_is_spec,
                } => {
                    subflow_nodes.push(FlowSubFlowBindingDef {
                        node_id: node.id.clone(),
                        label: node.label.clone(),
                        flow_id: flow_id.clone(),
                        pinned_version: *pinned_version,
                        output_kind: *output_kind,
                        input_template: input_template.clone(),
                        given_bindings: given_bindings.clone(),
                        folder_access: folder_access.clone(),
                        yolo: *yolo,
                        limits: *limits,
                        skip_spec_if_card_is_spec: *skip_spec_if_card_is_spec,
                        turn_id: ui_meta.and_then(|meta| meta.turn_id.clone()),
                        round_id: ui_meta.and_then(|meta| meta.round_id.clone()),
                        parent_loop_id: ui_meta.and_then(|meta| meta.parent_loop_id.clone()),
                        position: node.position,
                        enabled: ui_meta.and_then(|meta| meta.enabled),
                    });
                }
            }
        }

        let start_node = start_node.unwrap_or_else(|| FlowEndpointNodeDef {
            node_id: unique_node_id(&graph.nodes, DEFAULT_START_NODE_ID),
            label: "Start".to_owned(),
            position: DEFAULT_START_POS,
        });

        let end_node = end_node.unwrap_or_else(|| FlowEndpointNodeDef {
            node_id: unique_node_id(&graph.nodes, DEFAULT_END_NODE_ID),
            label: "End".to_owned(),
            position: NodePosition {
                x: rightmost_node_x(&graph.nodes) + DEFAULT_END_OFFSET_X,
                y: DEFAULT_END_Y,
            },
        });

        let end_ids: HashSet<&NodeId> = graph
            .nodes
            .iter()
            .filter_map(|node| match node.kind {
                NodeKind::End {} => Some(&node.id),
                NodeKind::Start {}
                | NodeKind::Input { .. }
                | NodeKind::Agent { .. }
                | NodeKind::Code { .. }
                | NodeKind::Harness { .. }
                | NodeKind::LoopController { .. }
                | NodeKind::Router { .. }
                | NodeKind::SubFlow { .. } => None,
            })
            .collect();

        let connections = graph
            .edges
            .iter()
            .filter(|edge| {
                !end_ids.contains(&edge.source_node) && !end_ids.contains(&edge.target_node)
            })
            .map(|edge| FlowConnectionDef {
                id: edge.id.clone(),
                from_node: edge.source_node.clone(),
                from_port: edge.source_port.clone(),
                to_node: edge.target_node.clone(),
                to_port: edge.target_port.clone(),
                kind: edge.kind,
                interaction: edge.interaction.unwrap_or_default(),
                when: edge.when.clone(),
                is_default: edge.is_default,
                fan_out: edge.fan_out,
                handoff_mode: edge.handoff_mode,
            })
            .collect();

        let graph_ui = graph.ui_meta.as_ref();

        Ok(FlowConfigFile {
            // The graph carries neither the appetite policy nor the definition version; whoever
            // writes the file keeps them.
            appetite: None,
            default_pins: graph_ui.and_then(|meta| meta.default_pins.clone()),
            default_responder_agent_id: graph_ui
                .and_then(|meta| meta.default_responder_agent_id.clone()),
            question_policy: graph_ui.and_then(|meta| meta.question_policy),
            max_questions_per_asking: graph_ui.and_then(|meta| meta.max_questions_per_asking),
            repeat: graph_ui.and_then(|meta| meta.repeat.clone()),
            interface: graph_ui.and_then(|meta| meta.interface.clone()),
            archived_at_utc_ms: graph_ui.and_then(|meta| meta.archived_at_utc_ms),
            definition_version: None,
            extra: Default::default(),
            schema_version: flow_contracts::FLOW_FILE_SCHEMA_VERSION,
            flow_id: graph.id.clone(),
            name: graph.name.clone(),
            description: graph.description.clone(),
            is_template,
            template_badge: graph_ui.and_then(|meta| meta.template_badge.clone()),
            engine_class: self.class_name().to_owned(),
            start_node,
            end_node,
            rounds: graph_ui
                .and_then(|meta| meta.rounds.clone())
                .unwrap_or_default(),
            turns: graph_ui.map(|meta| meta.turns.clone()).unwrap_or_default(),
            inputs,
            agents,
            loops,
            routers: if routers.is_empty() {
                None
            } else {
                Some(routers)
            },
            code_nodes: if code_nodes.is_empty() {
                None
            } else {
                Some(code_nodes)
            },
            subflow_nodes: (!subflow_nodes.is_empty()).then_some(subflow_nodes),
            connections,
            talk_lines: graph_ui.and_then(|meta| meta.talk_lines.clone()),
            prerequisites: graph_ui.and_then(|meta| meta.prerequisites.clone()),
            settings: graph_flow_settings(graph_ui),
            sort_index: graph_ui.and_then(|meta| meta.sort_index),
        })
    }

    fn compile_config_to_graph(&self, config: &FlowConfigFile) -> ContractResult<FlowGraph> {
        if config.schema_version != flow_contracts::FLOW_FILE_SCHEMA_VERSION {
            return Err(ContractError::InvalidInput(format!(
                "unsupported flow config schema_version {}; expected {}",
                config.schema_version,
                flow_contracts::FLOW_FILE_SCHEMA_VERSION
            )));
        }

        let mut nodes = Vec::with_capacity(
            2 + config.inputs.len()
                + config.agents.len()
                + config.loops.len()
                + config.routers.as_ref().map_or(0, Vec::len)
                + config.code_nodes.as_ref().map_or(0, Vec::len)
                + config.subflow_nodes.as_ref().map_or(0, Vec::len),
        );

        nodes.push(build_start_node(
            config.start_node.node_id.clone(),
            config.start_node.label.clone(),
            config.start_node.position,
        ));

        for input in &config.inputs {
            let kind = NodeKind::Input {
                value: input.value.clone(),
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            nodes.push(FlowNode {
                id: input.node_id.clone(),
                label: input.label.clone(),
                position: input.position,
                kind,
                inputs,
                outputs,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: input.turn_id.clone(),
                    input_media_kind: Some(input.media_kind),
                    ..Default::default()
                }),
            });
        }

        for lp in &config.loops {
            let kind = NodeKind::LoopController {
                policy: lp.policy.clone(),
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            nodes.push(FlowNode {
                id: lp.node_id.clone(),
                label: lp.label.clone(),
                position: lp.position,
                kind,
                inputs,
                outputs,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: lp.turn_id.clone(),
                    round_id: lp.round_id.clone(),
                    loop_member_ids: Some(lp.member_node_ids.clone()),
                    ..Default::default()
                }),
            });
        }

        for agent in &config.agents {
            let kind = NodeKind::Agent {
                agent_id: agent.agent_id.clone(),
                overrides: agent.overrides.clone(),
                output_globs: agent.output_globs.clone().unwrap_or_default(),
                required_output: agent.output_kind,
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            nodes.push(FlowNode {
                id: agent.node_id.clone(),
                label: agent.label.clone(),
                position: agent.position,
                kind,
                inputs,
                outputs,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: agent.turn_id.clone(),
                    round_id: agent.round_id.clone(),
                    parent_loop_id: agent.parent_loop_id.clone(),
                    gate_role: agent.gate_role,
                    consult_agent_names: agent.consult_agent_names.clone(),
                    override_patch: agent.override_patch.clone(),
                    enabled: agent.enabled,
                    turn_tasks: agent.turn_tasks.clone(),
                    owned_paths: agent.owned_paths.clone(),
                    stops_yolo: agent.stops_yolo,
                    ..Default::default()
                }),
            });
        }

        if let Some(routers) = &config.routers {
            for router in routers {
                let kind = NodeKind::Router {
                    route_field: router.route_field.clone(),
                    routes: router.routes.clone(),
                };
                let (inputs, outputs) = default_ports_for_kind(&kind);
                nodes.push(FlowNode {
                    id: router.node_id.clone(),
                    label: router.label.clone(),
                    position: router.position,
                    kind,
                    inputs,
                    outputs,
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: router.turn_id.clone(),
                        round_id: router.round_id.clone(),
                        parent_loop_id: router.parent_loop_id.clone(),
                        enabled: router.enabled,
                        ..Default::default()
                    }),
                });
            }
        }

        if let Some(code_nodes) = &config.code_nodes {
            for code in code_nodes {
                let kind = NodeKind::Code {
                    language: code.language,
                    script: code.script.clone(),
                    output_kind: code.output_kind,
                    writes_code: code.writes_code,
                    timeout_secs: code.timeout_secs,
                    env_names: code.env_names.clone(),
                    reviewed: code.reviewed,
                    data_fields: code.data_fields.clone(),
                };
                let (inputs, outputs) = default_ports_for_kind(&kind);
                nodes.push(FlowNode {
                    id: code.node_id.clone(),
                    label: code.label.clone(),
                    position: code.position,
                    kind,
                    inputs,
                    outputs,
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: code.turn_id.clone(),
                        round_id: code.round_id.clone(),
                        parent_loop_id: code.parent_loop_id.clone(),
                        enabled: code.enabled,
                        ..Default::default()
                    }),
                });
            }
        }

        for sub in config.subflow_nodes.iter().flatten() {
            let kind = NodeKind::SubFlow {
                flow_id: sub.flow_id.clone(),
                pinned_version: sub.pinned_version,
                output_kind: sub.output_kind,
                input_template: sub.input_template.clone(),
                given_bindings: sub.given_bindings.clone(),
                folder_access: sub.folder_access.clone(),
                yolo: sub.yolo,
                limits: sub.limits,
                skip_spec_if_card_is_spec: sub.skip_spec_if_card_is_spec,
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            nodes.push(FlowNode {
                id: sub.node_id.clone(),
                label: sub.label.clone(),
                position: sub.position,
                kind,
                inputs,
                outputs,
                ui_meta: Some(FlowNodeUiMeta {
                    turn_id: sub.turn_id.clone(),
                    round_id: sub.round_id.clone(),
                    parent_loop_id: sub.parent_loop_id.clone(),
                    enabled: sub.enabled,
                    ..Default::default()
                }),
            });
        }

        nodes.push(build_end_node(
            config.end_node.node_id.clone(),
            config.end_node.label.clone(),
            config.end_node.position,
        ));

        let edges = config
            .connections
            .iter()
            .filter(|conn| {
                conn.from_node != config.end_node.node_id && conn.to_node != config.end_node.node_id
            })
            .map(|conn| flow_contracts::FlowEdge {
                id: conn.id.clone(),
                source_node: conn.from_node.clone(),
                source_port: conn.from_port.clone(),
                target_node: conn.to_node.clone(),
                target_port: conn.to_port.clone(),
                kind: conn.kind,
                interaction: Some(conn.interaction),
                when: conn.when.clone(),
                is_default: conn.is_default,
                fan_out: conn.fan_out,
                handoff_mode: conn.handoff_mode,
            })
            .collect();

        let subdir = if config.is_template {
            "flow-templates"
        } else {
            "flows"
        };
        let active_round_id = config.rounds.last().map(|round| round.id.clone());
        let rounds = if config.rounds.is_empty() {
            None
        } else {
            Some(config.rounds.clone())
        };

        let graph = FlowGraph {
            id: config.flow_id.clone(),
            name: config.name.clone(),
            description: config.description.clone(),
            nodes,
            edges,
            ui_meta: Some(FlowGraphUiMeta {
                default_yolo: flow_default_yolo(config),
                unapproved_write_switch_node_ids: None,
                turns: config.turns.clone(),
                is_template: config.is_template,
                template_badge: config.template_badge.clone(),
                rounds,
                active_round_id,
                engine_class: Some(config.engine_class.clone()),
                config_file_path: Some(format!("{subdir}/{}.json", config.flow_id)),
                talk_lines: config.talk_lines.clone(),
                prerequisites: config.prerequisites.clone(),
                sort_index: config.sort_index,
                default_pins: config.default_pins.clone(),
                default_responder_agent_id: config.default_responder_agent_id.clone(),
                question_policy: config.question_policy,
                max_questions_per_asking: config.max_questions_per_asking,
                repeat: config.repeat.clone(),
                interface: config.interface.clone(),
                archived_at_utc_ms: config.archived_at_utc_ms,
                given: None,
                deleted_at_utc_ms: None,
            }),
        };

        if let Err(errors) = crate::validate_flow(&graph) {
            return Err(ContractError::InvalidInput(format!(
                "compiled flow '{}' failed validation: {errors:?}",
                graph.id
            )));
        }

        Ok(graph)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        num::NonZeroU32,
        path::{Path, PathBuf},
        sync::Arc,
    };

    use async_trait::async_trait;
    use flow_contracts::{
        AgentId, AgentOverride, AssetHandle, AssetKind, AssetStore, Blake3Hash, EdgeInteraction,
        EdgeKind, FlowEdge, FlowGateRole, FlowId, FlowRoundDef, FlowTurnDef, GitSnapshot,
        HarnessAdapter, HarnessOutcome, HarnessRequest, LoopPolicy, NodeRunStatus, OutputKind,
        PortId, QuotaStatus, RawLogChunk, RunId, RunStatus, StepId, TokenUsage, WorkspacePaths,
        WorktreeDriver, ports,
    };
    use tempfile::TempDir;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use crate::{CoordinatorConfig, CoordinatorServices, FlowCoordinator, NoopEventSink};

    use super::*;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    struct StubWorktreeDriver {
        root: PathBuf,
    }

    #[async_trait]
    impl WorktreeDriver for StubWorktreeDriver {
        async fn acquire(
            &self,
            _run_id: &RunId,
            _node_id: &NodeId,
            _base: &GitSnapshot,
            dest: &Path,
            _exclusive_handoff: bool,
        ) -> ContractResult<PathBuf> {
            Ok(dest.to_path_buf())
        }

        async fn checkpoint(
            &self,
            _worktree: &Path,
            hidden_ref: &str,
        ) -> ContractResult<GitSnapshot> {
            Ok(GitSnapshot {
                repo_root: self.root.clone(),
                commit_sha: "deadbeef".to_owned(),
                hidden_ref: hidden_ref.to_owned(),
                diff_asset: None,
                folder_heads: None,
            })
        }

        async fn rollback(&self, _worktree: &Path, _hidden_ref: &str) -> ContractResult<()> {
            Ok(())
        }

        async fn release(&self, _run_id: &RunId, _node_id: &NodeId) -> ContractResult<()> {
            Ok(())
        }

        async fn prune_expired_leases(&self) -> ContractResult<()> {
            Ok(())
        }
    }

    struct StubAssetStore;

    #[async_trait]
    impl AssetStore for StubAssetStore {
        async fn put_file(
            &self,
            path: &Path,
            kind: AssetKind,
            mime: &str,
            producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            Ok(AssetHandle {
                hash: Blake3Hash::new("0".repeat(64)),
                kind,
                mime: mime.to_owned(),
                size_bytes: 0,
                filename: path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("file.bin")
                    .to_owned(),
                producer_node: producer.clone(),
            })
        }

        async fn put_bytes(
            &self,
            bytes: &[u8],
            filename: &str,
            kind: AssetKind,
            mime: &str,
            producer: &NodeId,
        ) -> ContractResult<AssetHandle> {
            Ok(AssetHandle {
                hash: Blake3Hash::new("1".repeat(64)),
                kind,
                mime: mime.to_owned(),
                size_bytes: u64::try_from(bytes.len()).unwrap_or(0),
                filename: filename.to_owned(),
                producer_node: producer.clone(),
            })
        }

        async fn open_read(&self, _hash: &Blake3Hash) -> ContractResult<tokio::fs::File> {
            Err(ContractError::Cas("stub asset store".to_owned()))
        }

        fn blob_path(&self, _hash: &Blake3Hash) -> ContractResult<PathBuf> {
            Err(ContractError::Cas("stub asset store".to_owned()))
        }

        async fn materialize(&self, _hash: &Blake3Hash, _dest_path: &Path) -> ContractResult<()> {
            Ok(())
        }
    }

    struct StubHarnessAdapter;

    #[async_trait]
    impl HarnessAdapter for StubHarnessAdapter {
        async fn execute(
            &self,
            _req: HarnessRequest,
            _log_tx: mpsc::Sender<RawLogChunk>,
            _cancel: CancellationToken,
        ) -> ContractResult<HarnessOutcome> {
            Ok(HarnessOutcome {
                exit_code: 0,
                token_usage: TokenUsage {
                    input_tokens: 12,
                    output_tokens: 8,
                },
                quota_status: QuotaStatus::Healthy,
                stdout_json: Some(serde_json::json!({ "approved": true })),
                stdout_text: "done".to_owned(),
                captured_files: Vec::new(),
            })
        }
    }

    #[test]
    fn ensure_start_and_end_nodes_inserts_missing_endpoints_without_duplicating() {
        let engine = default_flow_engine();
        assert_eq!(engine.class_name(), "TurnRoundFlowEngine");

        let harness_kind = NodeKind::Agent {
            agent_id: Some(AgentId::new("agt_starter_backend")),
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        let (h_in, h_out) = default_ports_for_kind(&harness_kind);

        let mut graph = FlowGraph {
            id: FlowId::from("flw_test"),
            name: "Test".to_owned(),
            description: "desc".to_owned(),
            nodes: vec![FlowNode {
                id: NodeId::from("agent_1"),
                label: "Agent".to_owned(),
                position: NodePosition { x: 400.0, y: 180.0 },
                kind: harness_kind,
                inputs: h_in,
                outputs: h_out,
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };

        engine.ensure_start_and_end_nodes(&mut graph);
        assert_eq!(graph.nodes.len(), 3);
        assert!(matches!(
            graph.nodes.first().map(|n| &n.kind),
            Some(NodeKind::Start {})
        ));
        assert!(matches!(
            graph.nodes.last().map(|n| &n.kind),
            Some(NodeKind::End {})
        ));
        assert_eq!(graph.nodes[0].id, NodeId::from("node-start"));
        assert_eq!(graph.nodes[2].id, NodeId::from("node-end"));
        assert!((graph.nodes[2].position.x - 660.0).abs() < f64::EPSILON);

        // Calling again is a no-op.
        engine.ensure_start_and_end_nodes(&mut graph);
        assert_eq!(graph.nodes.len(), 3);
    }

    #[test]
    fn extract_and_compile_round_trip_preserves_structure_rounds_turns_and_validates() -> TestResult
    {
        let engine = TurnRoundFlowEngine;

        let start_kind = NodeKind::Start {};
        let (s_in, s_out) = default_ports_for_kind(&start_kind);
        let in_kind = NodeKind::Input {
            value: FlowValue::Text("hello".to_owned()),
        };
        let (i_in, i_out) = default_ports_for_kind(&in_kind);
        let agent_kind = NodeKind::Agent {
            agent_id: Some(AgentId::new("agt_starter_backend")),
            overrides: Some(AgentOverride {
                main_prompt: Some("Step-specific task".to_owned()),
                ..AgentOverride::default()
            }),
            output_globs: Vec::new(),
            required_output: Some(OutputKind::Verdict),
        };
        let (a_in, a_out) = default_ports_for_kind(&agent_kind);
        let loop_kind = NodeKind::LoopController {
            policy: LoopPolicy {
                max_iterations: NonZeroU32::MIN.saturating_add(2),
                max_duration_ms: Some(60_000),
                max_loop_tokens: None,
                max_run_tokens: None,
                break_on_quota_warning: true,
                until_data: Vec::new(),
                exit_when: None,
            },
        };
        let (l_in, l_out) = default_ports_for_kind(&loop_kind);
        let end_kind = NodeKind::End {};
        let (e_in, e_out) = default_ports_for_kind(&end_kind);

        let original = FlowGraph {
            id: FlowId::from("flw_roundtrip"),
            name: "Round Trip".to_owned(),
            description: "Round-trip config test".to_owned(),
            nodes: vec![
                FlowNode {
                    id: NodeId::from("node_start"),
                    label: "Start".to_owned(),
                    position: NodePosition { x: 40.0, y: 200.0 },
                    kind: start_kind,
                    inputs: s_in,
                    outputs: s_out,
                    ui_meta: None,
                },
                FlowNode {
                    id: NodeId::from("in_prompt"),
                    label: "Prompt".to_owned(),
                    position: NodePosition { x: 180.0, y: 120.0 },
                    kind: in_kind,
                    inputs: i_in,
                    outputs: i_out,
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_1")),
                        input_media_kind: Some(FlowInputMediaKind::Text),
                        ..Default::default()
                    }),
                },
                FlowNode {
                    id: NodeId::from("node_loop"),
                    label: "Loop".to_owned(),
                    position: NodePosition { x: 400.0, y: 200.0 },
                    kind: loop_kind,
                    inputs: l_in,
                    outputs: l_out,
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_1")),
                        round_id: Some("round_1".to_owned()),
                        loop_member_ids: Some(vec![NodeId::from("node_dev")]),
                        ..Default::default()
                    }),
                },
                FlowNode {
                    id: NodeId::from("node_dev"),
                    label: "Backend Dev".to_owned(),
                    position: NodePosition { x: 640.0, y: 200.0 },
                    kind: agent_kind,
                    inputs: a_in,
                    outputs: a_out,
                    ui_meta: Some(FlowNodeUiMeta {
                        turn_id: Some(StepId::from("turn_1")),
                        round_id: Some("round_1".to_owned()),
                        parent_loop_id: Some(NodeId::from("node_loop")),
                        gate_role: Some(FlowGateRole::AutoDecision),
                        consult_agent_names: Some(vec!["QA".to_owned()]),
                        ..Default::default()
                    }),
                },
                FlowNode {
                    id: NodeId::from("node_end"),
                    label: "End".to_owned(),
                    position: NodePosition { x: 900.0, y: 200.0 },
                    kind: end_kind,
                    inputs: e_in,
                    outputs: e_out,
                    ui_meta: None,
                },
            ],
            edges: vec![
                FlowEdge {
                    id: "e1".to_owned(),
                    source_node: NodeId::from("node_start"),
                    source_port: PortId::from(ports::START_OUT),
                    target_node: NodeId::from("node_loop"),
                    target_port: PortId::from(ports::LOOP_IN),
                    kind: EdgeKind::Forward,
                    interaction: Some(EdgeInteraction::OutputHandoff),
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
                FlowEdge {
                    id: "e2".to_owned(),
                    source_node: NodeId::from("node_loop"),
                    source_port: PortId::from(ports::LOOP_CONTINUE),
                    target_node: NodeId::from("node_dev"),
                    target_port: PortId::from(ports::HARNESS_IN_FEEDBACK),
                    kind: EdgeKind::Forward,
                    interaction: Some(EdgeInteraction::OutputHandoff),
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
                FlowEdge {
                    id: "e3".to_owned(),
                    source_node: NodeId::from("in_prompt"),
                    source_port: PortId::from(ports::INPUT_OUT),
                    target_node: NodeId::from("node_dev"),
                    target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                    kind: EdgeKind::Forward,
                    interaction: Some(EdgeInteraction::OutputHandoff),
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
                FlowEdge {
                    id: "e4".to_owned(),
                    source_node: NodeId::from("node_dev"),
                    source_port: PortId::from(ports::HARNESS_OUT_TEXT),
                    target_node: NodeId::from("node_loop"),
                    target_port: PortId::from(ports::LOOP_FEEDBACK),
                    kind: EdgeKind::LoopBack,
                    interaction: Some(EdgeInteraction::Conversation),
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
            ],
            ui_meta: Some(FlowGraphUiMeta {
                default_yolo: None,
                unapproved_write_switch_node_ids: None,
                turns: vec![FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("turn_1"),
                    order_index: 0,
                    title: "Turn 1".to_owned(),
                    description: "Build".to_owned(),
                    output_name: Some("build_artifact".to_owned()),
                    output_kind: Some(OutputKind::Code),
                    conversation_turns: None,
                    gate: None,
                    requires: None,
                    app_tools: None,
                    optional: None,
                    parallel_fan_out: None,
                    conversations_allowed: None,
                    skippable_when: None,
                    step_mode: None,
                    prerequisite_outputs: None,
                    max_parallel_cards: None,
                    check_by: None,
                    max_check_retries: None,
                    protected_documents: None,
                    forbid_protected_doc_edits: None,
                }],
                is_template: true,
                template_badge: Some("Loop".to_owned()),
                rounds: Some(vec![FlowRoundDef {
                    id: "round_1".to_owned(),
                    order_index: 0,
                    short_label: "R1".to_owned(),
                    title: "Round 1".to_owned(),
                    turn_ids: vec![StepId::from("turn_1")],
                    auto_advance: false,
                }]),
                active_round_id: Some("round_1".to_owned()),
                engine_class: Some("TurnRoundFlowEngine".to_owned()),
                config_file_path: Some("flow-templates/flw_roundtrip.json".to_owned()),
                talk_lines: None,
                prerequisites: None,
                sort_index: None,
                default_pins: None,
                default_responder_agent_id: None,
                question_policy: None,
                max_questions_per_asking: None,
                repeat: None,
                interface: None,
                archived_at_utc_ms: None,
                given: None,
                deleted_at_utc_ms: None,
            }),
        };

        let config = engine.extract_config_file(&original, true)?;
        assert_eq!(config.schema_version, 1);
        assert_eq!(config.engine_class, "TurnRoundFlowEngine");
        assert_eq!(config.rounds.len(), 1);
        assert_eq!(config.turns.len(), 1);
        assert_eq!(config.inputs.len(), 1);
        assert_eq!(config.agents.len(), 1);
        assert_eq!(config.agents[0].output_kind, Some(OutputKind::Verdict));
        assert_eq!(
            config.agents[0]
                .overrides
                .as_ref()
                .and_then(|o| o.main_prompt.as_deref()),
            Some("Step-specific task")
        );
        assert_eq!(config.loops.len(), 1);
        assert_eq!(config.connections.len(), 4);

        let compiled = engine.compile_config_to_graph(&config)?;
        assert_eq!(compiled, original);

        // Extracting a graph containing a raw Harness node fails naming the node.
        let mut raw_harness_graph = original.clone();
        raw_harness_graph.nodes[3].kind = NodeKind::Harness {
            cli_bin: "claude".to_owned(),
            args_template: Vec::new(),
            prompt_template: "raw".to_owned(),
            output_globs: Vec::new(),
            agent_id: None,
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };
        let raw_err = engine.extract_config_file(&raw_harness_graph, false);
        assert!(matches!(
            raw_err,
            Err(ContractError::InvalidInput(msg)) if msg.contains("node_dev")
        ));

        // Legacy End connections in either FlowGraph or FlowConfigFile are stripped automatically.
        let mut legacy_graph = original.clone();
        legacy_graph.edges.push(FlowEdge {
            id: "e_legacy_end".to_owned(),
            source_node: NodeId::from("node_loop"),
            source_port: PortId::from(ports::LOOP_EXIT),
            target_node: NodeId::from("node_end"),
            target_port: PortId::from(ports::END_IN),
            kind: EdgeKind::Forward,
            interaction: Some(EdgeInteraction::OutputHandoff),
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        });
        let extracted_legacy = engine.extract_config_file(&legacy_graph, true)?;
        assert_eq!(extracted_legacy.connections.len(), 4);

        let mut legacy_config = config.clone();
        legacy_config.connections.push(FlowConnectionDef {
            id: "e_legacy_end".to_owned(),
            from_node: NodeId::from("node_loop"),
            from_port: PortId::from(ports::LOOP_EXIT),
            to_node: NodeId::from("node_end"),
            to_port: PortId::from(ports::END_IN),
            kind: EdgeKind::Forward,
            interaction: EdgeInteraction::OutputHandoff,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        });
        let compiled_legacy = engine.compile_config_to_graph(&legacy_config)?;
        assert_eq!(compiled_legacy.edges.len(), 4);

        // Compiling an invalid config (missing node referenced by connection) returns Err(InvalidInput).
        let mut bad_config = config.clone();
        bad_config.connections[0].to_node = NodeId::from("nonexistent");
        let err = engine.compile_config_to_graph(&bad_config);
        assert!(matches!(err, Err(ContractError::InvalidInput(_))));

        Ok(())
    }

    #[tokio::test]
    async fn coordinator_executes_start_agent_end_graph() -> TestResult {
        let tmp = TempDir::new()?;
        let engine = default_flow_engine();

        let config = FlowConfigFile {
            appetite: None,
            default_pins: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            repeat: None,
            interface: None,
            archived_at_utc_ms: None,
            definition_version: None,
            extra: Default::default(),
            schema_version: 1,
            flow_id: FlowId::from("flw_start_agent_end"),
            name: "Start Agent End".to_owned(),
            description: "Executes Start -> Agent -> End".to_owned(),
            is_template: false,
            template_badge: None,
            engine_class: engine.class_name().to_owned(),
            start_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node_start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 40.0, y: 200.0 },
            },
            end_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node_end"),
                label: "End".to_owned(),
                position: NodePosition { x: 640.0, y: 200.0 },
            },
            rounds: vec![FlowRoundDef {
                id: "round_1".to_owned(),
                order_index: 0,
                short_label: "R1".to_owned(),
                title: "Direct".to_owned(),
                turn_ids: vec![StepId::from("turn_1")],
                auto_advance: false,
            }],
            turns: vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: StepId::from("turn_1"),
                order_index: 0,
                title: "Execute".to_owned(),
                description: "Run agent".to_owned(),
                output_name: None,
                output_kind: None,
                conversation_turns: None,
                gate: None,
                requires: None,
                app_tools: None,
                optional: None,
                parallel_fan_out: None,
                conversations_allowed: None,
                skippable_when: None,
                step_mode: None,
                prerequisite_outputs: None,
                max_parallel_cards: None,
                check_by: None,
                max_check_retries: None,
                protected_documents: None,
                forbid_protected_doc_edits: None,
            }],
            inputs: Vec::new(),
            agents: vec![FlowAgentBindingDef {
                node_id: NodeId::from("node_agent"),
                label: "Worker".to_owned(),
                agent_id: Some(AgentId::new("agt_worker")),
                output_kind: None,
                turn_id: Some(StepId::from("turn_1")),
                round_id: Some("round_1".to_owned()),
                parent_loop_id: None,
                gate_role: None,
                consult_agent_names: None,
                output_globs: None,
                position: NodePosition { x: 340.0, y: 200.0 },
                overrides: None,
                override_patch: None,
                enabled: None,
                turn_tasks: None,
                owned_paths: None,
                stops_yolo: None,
            }],
            loops: Vec::new(),
            routers: None,
            code_nodes: None,
            subflow_nodes: None,
            connections: vec![FlowConnectionDef {
                id: "e_start_agent".to_owned(),
                from_node: NodeId::from("node_start"),
                from_port: PortId::from(ports::START_OUT),
                to_node: NodeId::from("node_agent"),
                to_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: EdgeKind::Forward,
                interaction: EdgeInteraction::OutputHandoff,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            }],
            talk_lines: None,
            prerequisites: None,
            settings: None,
            sort_index: None,
        };

        let mut graph = engine.compile_config_to_graph(&config)?;
        graph.nodes[1].kind = NodeKind::Harness {
            cli_bin: "fake".to_owned(),
            args_template: Vec::new(),
            prompt_template: "hello".to_owned(),
            output_globs: Vec::new(),
            agent_id: Some(AgentId::new("agt_worker")),
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };

        let coordinator = FlowCoordinator::new(
            CoordinatorConfig {
                max_concurrency: 2,
                ..CoordinatorConfig::default()
            },
            CoordinatorServices {
                worktree_driver: Arc::new(StubWorktreeDriver {
                    root: tmp.path().to_path_buf(),
                }),
                asset_store: Arc::new(StubAssetStore),
                harness_adapter: Arc::new(StubHarnessAdapter),
                event_sink: Arc::new(NoopEventSink),
            },
        );

        let report = coordinator
            .execute_flow(
                RunId::new("run_start_agent_end"),
                WorkspacePaths::of(tmp.path()),
                graph,
                CancellationToken::new(),
            )
            .await?;

        assert_eq!(report.status, RunStatus::Succeeded);
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("node_start"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        assert_eq!(
            report
                .nodes
                .get(&NodeId::from("node_agent"))
                .map(|s| s.status),
            Some(NodeRunStatus::Succeeded)
        );
        assert!(!report.nodes.contains_key(&NodeId::from("node_end")));

        Ok(())
    }

    #[test]
    fn legacy_flow_config_file_with_removed_display_copies_loads_and_compiles() -> TestResult {
        let legacy_json = serde_json::json!({
            "schema_version": 1,
            "flow_id": "flw_legacy_cfg",
            "name": "Legacy Config",
            "description": "Contains pre-FND-26 agent_name/agent_role/output_kind copies",
            "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 20.0, "y": 100.0 } },
            "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 520.0, "y": 100.0 } },
            "rounds": [],
            "turns": [
                { "id": "turn_1", "order_index": 1, "title": "1 Run", "description": "Run" }
            ],
            "inputs": [],
            "agents": [
                {
                    "node_id": "agent-1",
                    "label": "Stale Label",
                    "agent_id": "agt_starter_backend",
                    "agent_name": "Stale Name",
                    "agent_role": "Stale Role",
                    "output_kind": "Code",
                    "turn_id": "turn_1",
                    "position": { "x": 240.0, "y": 100.0 }
                }
            ],
            "loops": [],
            "connections": [
                {
                    "id": "e1",
                    "from_node": "node-start",
                    "from_port": "out",
                    "to_node": "agent-1",
                    "to_port": "prompt",
                    "kind": "Forward",
                    "interaction": "OutputHandoff"
                }
            ]
        })
        .to_string();

        let config: FlowConfigFile = serde_json::from_str(&legacy_json)?;
        assert_eq!(config.agents.len(), 1);
        assert_eq!(
            config.agents[0].agent_id.as_ref().map(|id| id.as_str()),
            Some("agt_starter_backend")
        );
        assert_eq!(config.agents[0].output_kind, Some(OutputKind::Code));

        let graph = default_flow_engine().compile_config_to_graph(&config)?;
        let agent_node = graph
            .nodes
            .iter()
            .find(|n| n.id.as_str() == "agent-1")
            .ok_or("missing compiled agent node")?;
        assert!(matches!(
            &agent_node.kind,
            NodeKind::Agent {
                agent_id: Some(id),
                required_output: Some(OutputKind::Code),
                ..
            } if id.as_str() == "agt_starter_backend"
        ));
        let re_extracted = default_flow_engine().extract_config_file(&graph, false)?;
        assert_eq!(re_extracted.agents[0].output_kind, Some(OutputKind::Code));

        Ok(())
    }

    #[test]
    fn the_compiled_graph_carries_the_flows_default_yolo_switches() -> TestResult {
        let mut config: FlowConfigFile = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "flow_id": "flw_yolo", "name": "Y", "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 500.0, "y": 0.0 } },
            "turns": [], "inputs": [], "agents": [], "loops": [], "connections": [],
            "settings": { "max_rounds": 3 }
        }))?;
        let yolo = |c: &FlowConfigFile| -> ContractResult<Option<YoloConfig>> {
            Ok(default_flow_engine()
                .compile_config_to_graph(c)?
                .ui_meta
                .and_then(|m| m.default_yolo))
        };
        assert_eq!(yolo(&config)?, None);
        let gates = vec![flow_contracts::GateKind::ApproveOutput];
        if let Some(settings) = config.settings.as_mut() {
            settings.auto_resolve_gates = Some(gates.clone());
        }
        assert_eq!(
            yolo(&config)?.and_then(|y| y.auto_resolve_gates),
            Some(gates.clone())
        );
        // Extracting the graph gives back only the YOLO part of the settings.
        let graph = default_flow_engine().compile_config_to_graph(&config)?;
        assert_eq!(
            default_flow_engine()
                .extract_config_file(&graph, false)?
                .settings,
            Some(flow_contracts::FlowSettings {
                auto_resolve_gates: Some(gates),
                ..Default::default()
            })
        );
        Ok(())
    }

    /// The flow's chat default responder is on the compiled graph and comes back when the graph
    /// is written to a file again, so saving a flow from the editor keeps it.
    #[test]
    fn the_default_responder_survives_compiling_and_extracting() -> TestResult {
        let config: FlowConfigFile = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "flow_id": "flw_chat", "name": "C", "description": "", "is_template": false,
            "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "node-start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "node-end", "label": "End", "position": { "x": 500.0, "y": 0.0 } },
            "turns": [{ "id": "spec", "order_index": 0, "title": "Spec", "description": "",
                "question_policy": "never" }],
            "inputs": [], "agents": [], "loops": [], "connections": [],
            "default_responder_agent_id": "agt_lead",
            "question_policy": "when_unclear", "max_questions_per_asking": 3
        }))?;
        let lead = Some(flow_contracts::AgentId::from("agt_lead"));
        let graph = default_flow_engine().compile_config_to_graph(&config)?;
        let on_graph = graph
            .ui_meta
            .as_ref()
            .and_then(|m| m.default_responder_agent_id.clone());
        assert_eq!(on_graph, lead);
        let file = default_flow_engine().extract_config_file(&graph, false)?;
        assert_eq!(file.default_responder_agent_id, lead);
        // QUESTIONS-01: who may ask, and how much, survives both ways too (flow and step).
        use flow_contracts::QuestionAskingPolicy::{Never, WhenUnclear};
        let meta = graph.ui_meta.as_ref();
        for (policy, cap, steps) in [
            (
                meta.and_then(|m| m.question_policy),
                meta.and_then(|m| m.max_questions_per_asking),
                meta.map(|m| &m.turns),
            ),
            (
                file.question_policy,
                file.max_questions_per_asking,
                Some(&file.turns),
            ),
        ] {
            assert_eq!((policy, cap), (Some(WhenUnclear), NonZeroU32::new(3)));
            let step = steps.and_then(|turns| turns.first());
            assert_eq!(step.and_then(|t| t.question_policy), Some(Never));
        }
        Ok(())
    }

    #[test]
    fn round_trips_routers_talk_lines_turn_tasks_prerequisites_sort_index_exit_when_repeat_and_flow_steps()
    -> TestResult {
        use flow_contracts::{
            FlowConfigFile, FlowNodeTurnTask, FlowRouterBindingDef, FlowTalkLineDef, HandoffMode,
            RouterBranchRule, TalkDirection,
        };

        let engine = default_flow_engine();
        let config = FlowConfigFile {
            appetite: None,
            default_pins: None,
            default_responder_agent_id: None,
            question_policy: None,
            max_questions_per_asking: None,
            // File to graph to file keeps the whole repeat (ROUND-01).
            repeat: Some(flow_contracts::FlowRepeat {
                mode: flow_contracts::RepeatMode::UntilStopped {
                    max_rounds: NonZeroU32::MIN.saturating_add(19),
                },
                delay_secs: Some(30),
                on_failed_step: Some(flow_contracts::OnFailedStep::GoOn),
                rules: Some(vec![flow_contracts::BreakRule {
                    when: "execution.stocks <= 0".to_owned(),
                    ends: flow_contracts::RuleEnds::Session,
                    reason: Some("Nothing left to sell.".to_owned()),
                }]),
                max_duration_ms: Some(3_600_000),
                max_tokens: Some(50_000),
            }),
            // And what the flow takes and returns (HANDOVER-01).
            interface: Some(Box::new(flow_contracts::FlowInterfaceDef {
                takes: vec![flow_contracts::projects_agents::DataFieldDef {
                    name: "way".to_owned(),
                    field_type: flow_contracts::projects_agents::DataFieldType::Text,
                    required: true,
                    description: Some("How to draw it".to_owned()),
                }],
                returns: vec![flow_contracts::FlowReturnDef {
                    name: "verdict".to_owned(),
                    source: "agent-1.verdict".to_owned(),
                    field_type: flow_contracts::projects_agents::DataFieldType::Text,
                    description: None,
                }],
            })),
            // And when it was archived (TREE-01).
            archived_at_utc_ms: Some(1_700_000_000_000),
            definition_version: None,
            extra: Default::default(),
            schema_version: 1,
            flow_id: FlowId::from("flw_v2_roundtrip"),
            name: "V2 Round Trip".to_owned(),
            description: "Covers routers, talk_lines, turn_tasks, exit_when".to_owned(),
            is_template: false,
            template_badge: None,
            engine_class: engine.class_name().to_owned(),
            start_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 20.0, y: 120.0 },
            },
            end_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-end"),
                label: "End".to_owned(),
                position: NodePosition { x: 960.0, y: 120.0 },
            },
            rounds: Vec::new(),
            turns: vec![
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("turn_1"),
                    order_index: 1,
                    title: "Draft".to_owned(),
                    description: "Draft".to_owned(),
                    output_name: Some("draft".to_owned()),
                    output_kind: Some(OutputKind::Cards),
                    conversation_turns: Some(2),
                    gate: None,
                    requires: None,
                    app_tools: None,
                    optional: None,
                    parallel_fan_out: Some(true),
                    conversations_allowed: None,
                    skippable_when: None,
                    step_mode: None,
                    prerequisite_outputs: None,
                    max_parallel_cards: None,
                    check_by: None,
                    max_check_retries: None,
                    protected_documents: None,
                    forbid_protected_doc_edits: None,
                },
                FlowTurnDef {
                    wait_for_me: None,
                    segment: None,
                    after_cadence: None,
                    inputs: None,
                    allow_subflow: None,
                    allow_off_round_consults: None,
                    question_policy: None,
                    id: StepId::from("turn_2"),
                    order_index: 2,
                    title: "Review".to_owned(),
                    description: "Review".to_owned(),
                    output_name: Some("verdict".to_owned()),
                    output_kind: Some(OutputKind::Verdict),
                    conversation_turns: None,
                    gate: None,
                    requires: Some(vec![StepId::from("turn_1")]),
                    app_tools: None,
                    optional: None,
                    parallel_fan_out: None,
                    conversations_allowed: None,
                    skippable_when: None,
                    step_mode: None,
                    prerequisite_outputs: None,
                    max_parallel_cards: None,
                    check_by: None,
                    max_check_retries: None,
                    protected_documents: None,
                    forbid_protected_doc_edits: None,
                },
            ],
            inputs: Vec::new(),
            agents: vec![FlowAgentBindingDef {
                node_id: NodeId::from("agent-1"),
                label: "Lead".to_owned(),
                agent_id: Some(AgentId::new("agt_lead")),
                output_kind: Some(OutputKind::Verdict),
                turn_id: Some(StepId::from("turn_1")),
                round_id: None,
                parent_loop_id: Some(NodeId::from("loop-1")),
                gate_role: None,
                consult_agent_names: None,
                output_globs: None,
                position: NodePosition { x: 260.0, y: 120.0 },
                overrides: None,
                override_patch: None,
                enabled: Some(true),
                turn_tasks: Some(vec![
                    FlowNodeTurnTask {
                        turn_id: StepId::from("turn_1"),
                        task_prompt: Some("Draft plan".to_owned()),
                        output_kind: Some(OutputKind::Cards),
                        position: Some(NodePosition { x: 260.0, y: 120.0 }),
                        parent_loop_id: None,
                    },
                    FlowNodeTurnTask {
                        turn_id: StepId::from("turn_2"),
                        task_prompt: Some("Approve".to_owned()),
                        output_kind: Some(OutputKind::Verdict),
                        position: Some(NodePosition { x: 260.0, y: 260.0 }),
                        parent_loop_id: Some(NodeId::from("loop-1")),
                    },
                ]),
                owned_paths: Some(vec!["src/api".to_owned()]),
                stops_yolo: None,
            }],
            loops: vec![FlowLoopBindingDef {
                node_id: NodeId::from("loop-1"),
                label: "Review Loop".to_owned(),
                turn_id: Some(StepId::from("turn_2")),
                round_id: None,
                member_node_ids: vec![NodeId::from("agent-1")],
                policy: LoopPolicy {
                    max_iterations: NonZeroU32::MIN.saturating_add(2),
                    max_duration_ms: None,
                    max_loop_tokens: None,
                    max_run_tokens: None,
                    break_on_quota_warning: false,
                    until_data: Vec::new(),
                    exit_when: Some("verdict == 'approved'".to_owned()),
                },
                position: NodePosition { x: 140.0, y: 120.0 },
            }],
            routers: Some(vec![FlowRouterBindingDef {
                node_id: NodeId::from("router-1"),
                label: "Decision".to_owned(),
                turn_id: Some(StepId::from("turn_2")),
                round_id: None,
                parent_loop_id: Some(NodeId::from("loop-1")),
                route_field: Some("verdict".to_owned()),
                routes: vec![
                    RouterBranchRule {
                        id: "approved".to_owned(),
                        label: Some("Approved".to_owned()),
                        when: Some("verdict == 'approved'".to_owned()),
                        is_default: false,
                        target_port: Some(PortId::from("pass")),
                    },
                    RouterBranchRule {
                        id: "fallback".to_owned(),
                        label: Some("Fallback".to_owned()),
                        when: None,
                        is_default: true,
                        target_port: None,
                    },
                ],
                position: NodePosition { x: 520.0, y: 120.0 },
                enabled: Some(true),
            }]),
            connections: vec![
                FlowConnectionDef {
                    id: "c_start".to_owned(),
                    from_node: NodeId::from("node-start"),
                    from_port: PortId::from(ports::START_OUT),
                    to_node: NodeId::from("loop-1"),
                    to_port: PortId::from(ports::LOOP_IN),
                    kind: EdgeKind::Forward,
                    interaction: EdgeInteraction::OutputHandoff,
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
                FlowConnectionDef {
                    id: "c_loop_agent".to_owned(),
                    from_node: NodeId::from("loop-1"),
                    from_port: PortId::from(ports::LOOP_CONTINUE),
                    to_node: NodeId::from("agent-1"),
                    to_port: PortId::from(ports::HARNESS_IN_FEEDBACK),
                    kind: EdgeKind::Forward,
                    interaction: EdgeInteraction::OutputHandoff,
                    when: None,
                    is_default: None,
                    fan_out: Some(true),
                    handoff_mode: Some(HandoffMode::Summary),
                },
                FlowConnectionDef {
                    id: "c_agent_router".to_owned(),
                    from_node: NodeId::from("agent-1"),
                    from_port: PortId::from(ports::HARNESS_OUT_RESULT),
                    to_node: NodeId::from("router-1"),
                    to_port: PortId::from(ports::ROUTER_IN),
                    kind: EdgeKind::Forward,
                    interaction: EdgeInteraction::OutputHandoff,
                    when: Some("output.ready == true".to_owned()),
                    is_default: Some(false),
                    fan_out: Some(false),
                    handoff_mode: Some(HandoffMode::DataOnly),
                },
                FlowConnectionDef {
                    id: "c_router_loop".to_owned(),
                    from_node: NodeId::from("router-1"),
                    from_port: PortId::from("pass"),
                    to_node: NodeId::from("loop-1"),
                    to_port: PortId::from(ports::LOOP_FEEDBACK),
                    kind: EdgeKind::LoopBack,
                    interaction: EdgeInteraction::OutputHandoff,
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
            ],
            talk_lines: Some(vec![FlowTalkLineDef {
                id: "talk-1".to_owned(),
                from_node: NodeId::from("agent-1"),
                to_node: NodeId::from("router-1"),
                direction: Some(TalkDirection::TwoWay),
                turn_id: Some(StepId::from("turn_1")),
                enabled: None,
                max_messages: None,
                purpose: None,
                step_overrides: None,
            }]),
            prerequisites: Some(vec!["git".to_owned()]),
            settings: None,
            sort_index: Some(7),
            code_nodes: Some(vec![FlowCodeBindingDef {
                node_id: NodeId::from("code-1"),
                label: "Lint Check".to_owned(),
                language: flow_contracts::CodeLanguage::Python,
                script: "print('{\"warnings\": 0}')".to_owned(),
                output_kind: OutputKind::Data,
                writes_code: false,
                timeout_secs: 120,
                env_names: vec!["CI".to_owned()],
                reviewed: true,
                data_fields: Some(vec![flow_contracts::projects_agents::DataFieldDef {
                    name: "warnings".to_owned(),
                    field_type: flow_contracts::projects_agents::DataFieldType::Number,
                    required: true,
                    description: Some("How many warnings the linter gave".to_owned()),
                }]),
                turn_id: Some(StepId::from("turn_1")),
                round_id: Some("round_1".to_owned()),
                parent_loop_id: None,
                position: NodePosition { x: 480.0, y: 360.0 },
                enabled: Some(true),
            }]),
            // A flow step keeps every field of its node, from file to graph to file (NESTED-01).
            subflow_nodes: Some(vec![flow_contracts::FlowSubFlowBindingDef {
                node_id: NodeId::from("sub-1"),
                label: "Make the art".to_owned(),
                flow_id: FlowId::from("flw_art"),
                pinned_version: NonZeroU32::new(4),
                output_kind: OutputKind::Asset,
                input_template: Some("Draw {input}".to_owned()),
                given_bindings: Some(vec![
                    flow_contracts::SubFlowGiven {
                        name: "brief".to_owned(),
                        value: flow_contracts::SubFlowGivenValue::Context {
                            source: "agent-1.text".to_owned(),
                        },
                    },
                    flow_contracts::SubFlowGiven {
                        name: "tone".to_owned(),
                        value: flow_contracts::SubFlowGivenValue::Text {
                            text: "calm".to_owned(),
                        },
                    },
                ]),
                folder_access: Some(vec![flow_contracts::SubFlowFolderAccess {
                    folder_id: "fld_1".to_owned(),
                    access: flow_contracts::FolderAccessMode::ReadOnly,
                }]),
                yolo: Some(flow_contracts::SubFlowYolo::Off),
                limits: Some(flow_contracts::session_runtime::SessionGuardLimits {
                    max_rounds: NonZeroU32::new(2),
                    ..Default::default()
                }),
                skip_spec_if_card_is_spec: Some(true),
                turn_id: Some(StepId::from("turn_1")),
                round_id: Some("round_1".to_owned()),
                parent_loop_id: None,
                position: NodePosition { x: 720.0, y: 360.0 },
                enabled: Some(false),
            }]),
        };

        let graph = engine.compile_config_to_graph(&config)?;
        let sub = graph.nodes.iter().find(|n| n.id.as_str() == "sub-1");
        assert!(sub.is_some_and(|n| matches!(n.kind, NodeKind::SubFlow { .. })));
        let on_graph = graph.ui_meta.as_ref().and_then(|m| m.interface.as_ref());
        assert_eq!(on_graph, config.interface.as_ref());
        let extracted = engine.extract_config_file(&graph, false)?;
        assert_eq!(extracted, config);

        // No default executor runs a flow step yet: a run refuses the node before it starts.
        let coordinator = FlowCoordinator::new(
            CoordinatorConfig::default(),
            CoordinatorServices {
                worktree_driver: Arc::new(StubWorktreeDriver {
                    root: PathBuf::new(),
                }),
                asset_store: Arc::new(StubAssetStore),
                harness_adapter: Arc::new(StubHarnessAdapter),
                event_sink: Arc::new(NoopEventSink),
            },
        );
        let refused = coordinator
            .validate_graph(&graph)
            .err()
            .map(|e| e.to_string());
        let refused = refused.unwrap_or_default();
        assert!(
            refused.contains("node 'sub-1' of kind 'SubFlow'"),
            "{refused}"
        );
        Ok(())
    }
}
