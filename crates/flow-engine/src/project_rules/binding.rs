//! Flow template extraction, slot binding evaluation, and pure flow graph/config binding.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentId, AgentNotRunnableReason, AgentProfile, AgentRuntimeConfig, EdgeInteraction, EdgeKind,
    FieldValidationError, FlowConfigFile, FlowEngineBackend, FlowGraph, FlowRoleSlot, FlowSlotEdge,
    FlowSlotLoopBack, FlowTemplate, FlowTemplateId, FlowValue, HarnessDetection, HarnessId,
    HarnessOverview, HarnessRegistry, NodeId, NodeKind, OutputContract, OutputKind, Project,
    ProjectFlowBinding, SlotReadiness, ValidationError, is_safe_relative_path, ports,
};

use crate::{
    TurnRoundFlowEngine, agent_binding::bind_agent_nodes_with_lookup, overrides::RunAgentChanges,
};

use super::{
    prompts::compose_system_prompt_inner,
    validation::{field_err, provider_not_installed_message},
};

/// Result of evaluating a project's Base Flow slot bindings against a template,
/// the available agent roster, and host-detected CLI providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowBindingEvaluation {
    pub validation_errors: Vec<FieldValidationError>,
    pub slot_readiness: Vec<SlotReadiness>,
    pub ready_to_run: bool,
}

// ─── 6. BASE FLOW BINDING VALIDATOR & PREFLIGHT READINESS ───────────────────

/// Evaluates `slot_assignments` for a [`FlowTemplate`], producing both save-time
/// `validation_errors` and per-slot runtime preflight `slot_readiness`.
///
/// When `strict_provider_installed` is `true` (e.g., on `PUT` binding updates),
/// assigning an agent whose CLI provider is missing also pushes a
/// `provider_not_installed` entry into `validation_errors` (causing `422`).
/// When `false` (e.g., on `GET` workspace readiness checks), missing CLIs only
/// mark the slot invalid in `slot_readiness` so existing configurations remain
/// inspectable with an amber `"CLI Missing"` warning.
#[must_use]
pub fn evaluate_flow_binding(
    template: &FlowTemplate,
    slot_assignments: &HashMap<String, AgentId>,
    agents: &HashMap<AgentId, AgentProfile>,
    harnesses: &[HarnessOverview],
    strict_provider_installed: bool,
) -> FlowBindingEvaluation {
    let mut validation_errors = Vec::new();
    let known_slots: BTreeSet<&str> = template
        .role_slots
        .iter()
        .map(|slot| slot.slot_key.as_str())
        .collect();

    let mut unknown_keys: Vec<&str> = slot_assignments
        .keys()
        .map(String::as_str)
        .filter(|key| !known_slots.contains(key))
        .collect();
    unknown_keys.sort_unstable();

    for key in unknown_keys {
        validation_errors.push(field_err(
            format!("slot_assignments.{key}"),
            "unknown_slot",
            format!(
                "Slot '{key}' does not exist in flow template '{}'",
                template.id
            ),
        ));
    }

    let mut slot_readiness = Vec::with_capacity(template.role_slots.len());

    for slot in &template.role_slots {
        let field = format!("slot_assignments.{}", slot.slot_key);
        let Some(agent_id) = slot_assignments.get(&slot.slot_key) else {
            let issues = if slot.required {
                vec![field_err(
                    field,
                    "unassigned_slot",
                    format!("Required role slot '{}' has no assigned agent", slot.label),
                )]
            } else {
                Vec::new()
            };
            slot_readiness.push(SlotReadiness {
                slot_key: slot.slot_key.clone(),
                agent_id: None,
                valid: !slot.required,
                issues,
            });
            continue;
        };

        let mut issues = Vec::new();
        let Some(agent) = agents.get(agent_id) else {
            let err = field_err(
                field,
                "agent_not_found",
                format!("Assigned agent '{agent_id}' does not exist"),
            );
            validation_errors.push(err.clone());
            issues.push(err);
            slot_readiness.push(SlotReadiness {
                slot_key: slot.slot_key.clone(),
                agent_id: Some(agent_id.clone()),
                valid: false,
                issues,
            });
            continue;
        };

        if let Some(required_kind) = slot.required_output {
            let actual_kind = agent.output_contract.kind();
            if actual_kind != required_kind && actual_kind != OutputKind::Any {
                let err = field_err(
                    field.clone(),
                    "incompatible_output_contract",
                    format!(
                        "Slot '{}' requires output kind '{required_kind:?}', but agent '{}' outputs '{actual_kind:?}'",
                        slot.slot_key, agent.name
                    ),
                );
                validation_errors.push(err.clone());
                issues.push(err);
            }
        }

        match &agent.runtime {
            AgentRuntimeConfig::CliHarness { provider, .. } => {
                let matched = harnesses
                    .iter()
                    .find(|h| h.descriptor.harness_id == *provider);
                if matched.is_none_or(|h| !h.detection.installed) {
                    let err = field_err(
                        field,
                        "provider_not_installed",
                        provider_not_installed_message(Some(&agent.name), provider, harnesses),
                    );
                    if strict_provider_installed {
                        validation_errors.push(err.clone());
                    }
                    issues.push(err);
                }
            }
            AgentRuntimeConfig::CustomProgram {
                enabled,
                approved_hash,
                ..
            } => {
                let has_approved_hash = approved_hash
                    .as_deref()
                    .is_some_and(|hash| !hash.trim().is_empty());
                if !*enabled || !has_approved_hash {
                    let err = field_err(
                        field,
                        "custom_program_not_enabled",
                        format!(
                            "Custom program agent '{}' must be enabled and approved before running",
                            agent.name
                        ),
                    );
                    validation_errors.push(err.clone());
                    issues.push(err);
                }
            }
        }

        let valid = issues.is_empty();
        slot_readiness.push(SlotReadiness {
            slot_key: slot.slot_key.clone(),
            agent_id: Some(agent_id.clone()),
            valid,
            issues,
        });
    }

    let ready_to_run = slot_readiness.iter().all(|slot| slot.valid);

    FlowBindingEvaluation {
        validation_errors,
        slot_readiness,
        ready_to_run,
    }
}

/// Projects a declarative [`FlowConfigFile`] into a [`FlowTemplate`] view whose role slots,
/// forward handoff edges, and loop-backs derive strictly from the definition.
#[must_use]
pub fn flow_template_from_config<'a>(
    config: &'a FlowConfigFile,
    agents: &HashMap<AgentId, AgentProfile>,
) -> FlowTemplate {
    let turn_meta: HashMap<&str, (&str, &str, Option<OutputKind>)> = config
        .turns
        .iter()
        .map(|turn| {
            (
                turn.id.as_str(),
                (
                    turn.title.as_str(),
                    turn.description.as_str(),
                    turn.output_kind,
                ),
            )
        })
        .collect();
    let loop_members: HashSet<&str> = config
        .loops
        .iter()
        .flat_map(|lp| lp.member_node_ids.iter().map(NodeId::as_str))
        .collect();
    let agent_ids: HashSet<&str> = config
        .agents
        .iter()
        .map(|agent| agent.node_id.as_str())
        .collect();

    let role_slots: Vec<FlowRoleSlot> = config
        .agents
        .iter()
        .map(|agent| {
            let profile = agent.agent_id.as_ref().and_then(|id| agents.get(id));
            let label = if !agent.label.trim().is_empty() {
                agent.label.clone()
            } else if let Some(found) = profile {
                found.name.clone()
            } else {
                agent.node_id.as_str().to_owned()
            };
            let turn_entry = agent
                .turn_id
                .as_ref()
                .and_then(|tid| turn_meta.get(tid.as_str()).copied());
            let turn_title = turn_entry.map(|(title, _, _)| title.to_owned());
            let description = turn_entry
                .map(|(_, desc, _)| desc.trim())
                .filter(|desc| !desc.is_empty())
                .map_or_else(|| label.clone(), str::to_owned);
            let required_output = agent
                .output_kind
                .or_else(|| turn_entry.and_then(|(_, _, kind)| kind))
                .filter(|kind| *kind != OutputKind::Any);
            let in_loop =
                agent.parent_loop_id.is_some() || loop_members.contains(agent.node_id.as_str());

            FlowRoleSlot {
                slot_key: agent.node_id.as_str().to_owned(),
                label,
                description,
                required_output,
                // A node that is off in the flow file is shown but needs no agent.
                required: agent.enabled != Some(false),
                turn_title,
                is_loop_member: if in_loop { Some(true) } else { None },
            }
        })
        .collect();

    let loop_ids: HashSet<&str> = config.loops.iter().map(|lp| lp.node_id.as_str()).collect();
    let mut slot_edges: Vec<FlowSlotEdge> = Vec::new();
    let mut seen_edges: HashSet<(&str, &str)> = HashSet::new();
    let mut push_slot_edge = |from: &'a str, to: &'a str| {
        if from != to && seen_edges.insert((from, to)) {
            slot_edges.push(FlowSlotEdge {
                from_slot_key: from.to_owned(),
                to_slot_key: to.to_owned(),
            });
        }
    };

    for conn in &config.connections {
        if conn.kind != EdgeKind::Forward || conn.interaction != EdgeInteraction::OutputHandoff {
            continue;
        }
        let from = conn.from_node.as_str();
        let to = conn.to_node.as_str();
        if agent_ids.contains(from) && agent_ids.contains(to) {
            push_slot_edge(from, to);
        } else if agent_ids.contains(from) && loop_ids.contains(to) {
            for c in &config.connections {
                if c.kind == EdgeKind::Forward
                    && c.from_node.as_str() == to
                    && c.from_port.as_str() == ports::LOOP_CONTINUE
                    && agent_ids.contains(c.to_node.as_str())
                {
                    push_slot_edge(from, c.to_node.as_str());
                }
            }
        } else if loop_ids.contains(from)
            && conn.from_port.as_str() == ports::LOOP_EXIT
            && agent_ids.contains(to)
        {
            for c in &config.connections {
                if c.kind == EdgeKind::LoopBack
                    && c.to_node.as_str() == from
                    && agent_ids.contains(c.from_node.as_str())
                {
                    push_slot_edge(c.from_node.as_str(), to);
                }
            }
        }
    }

    let loop_backs: Vec<FlowSlotLoopBack> = config
        .loops
        .iter()
        .filter_map(|lp| {
            let members: Vec<&str> = lp
                .member_node_ids
                .iter()
                .map(NodeId::as_str)
                .filter(|id| agent_ids.contains(id))
                .collect();
            let first = *members.first()?;
            let last = *members.last()?;
            Some(FlowSlotLoopBack {
                from_slot_key: last.to_owned(),
                to_slot_key: first.to_owned(),
                label: lp.label.clone(),
            })
        })
        .collect();

    FlowTemplate {
        id: FlowTemplateId::new(config.flow_id.as_str()),
        name: config.name.clone(),
        summary: config.description.clone(),
        role_slots,
        slot_edges: Some(slot_edges),
        loop_backs: if loop_backs.is_empty() {
            None
        } else {
            Some(loop_backs)
        },
    }
}

fn compose_run_project_system_prompt(project: &Project) -> String {
    compose_system_prompt_inner(
        "",
        None,
        project,
        &[],
        Some(Path::new("{{project.root_path}}")),
    )
    .rendered
}

/// Puts on each agent node of `graph` the agent its project's binding for `graph`'s flow (the
/// one of `bindings` whose template id is the graph's id) assigns to it, and returns that
/// binding. The node keeps its own overrides. A run start and every estimate of the cards a run
/// will work apply it, so both name the agent that really starts.
pub fn apply_slot_assignments<'a>(
    graph: &mut FlowGraph,
    bindings: &'a [ProjectFlowBinding],
) -> Option<&'a ProjectFlowBinding> {
    let binding = (bindings.iter()).find(|b| b.flow_template_id.as_str() == graph.id.as_str())?;
    for node in &mut graph.nodes {
        if let NodeKind::Agent { agent_id, .. } = &mut node.kind
            && let Some(assigned_id) = binding.slot_assignments.get(node.id.as_str())
        {
            *agent_id = Some(assigned_id.clone());
        }
    }
    Some(binding)
}

struct BindGraphEnv<'a, F> {
    workspace_root: &'a Path,
    project: Option<&'a Project>,
    binding: Option<&'a ProjectFlowBinding>,
    agent_lookup: F,
    binaries: &'a BTreeMap<HarnessId, PathBuf>,
    registry: &'a dyn HarnessRegistry,
    brief: Option<&'a str>,
    changes: RunAgentChanges<'a>,
}

fn bind_flow_graph_with_lookup<'a, F>(
    mut graph: FlowGraph,
    env: BindGraphEnv<'a, F>,
) -> Result<FlowGraph, Vec<ValidationError>>
where
    F: Fn(&AgentId) -> Option<&'a AgentProfile>,
{
    if let Some(b) = env.binding {
        for node in &mut graph.nodes {
            let NodeKind::Agent {
                agent_id,
                output_globs,
                ..
            } = &mut node.kind
            else {
                continue;
            };
            if let Some(assigned_id) = b.slot_assignments.get(node.id.as_str()) {
                *agent_id = Some(assigned_id.clone());
            }
            if let Some(profile) = agent_id.as_ref().and_then(&env.agent_lookup) {
                if b.slot_assignments.contains_key(node.id.as_str()) {
                    node.label.clone_from(&profile.name);
                }
                if output_globs.is_empty()
                    && let OutputContract::Text { expected_files } = &profile.output_contract
                {
                    *output_globs = expected_files
                        .iter()
                        .map(|s| s.trim())
                        .filter(|s| is_safe_relative_path(s))
                        .map(str::to_owned)
                        .collect();
                }
            }
        }
    }

    let mut static_vars = BTreeMap::new();
    if let Some(proj) = env.project {
        static_vars.insert("project.name".to_owned(), proj.name.clone());
    } else if let Some(name) = env
        .workspace_root
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|n| !n.is_empty())
    {
        static_vars.insert("project.name".to_owned(), name.to_owned());
    }

    let resolved_brief = if let Some(explicit) = env.brief {
        Some(explicit)
    } else {
        let mut text_inputs = graph.nodes.iter().filter_map(|node| {
            if let NodeKind::Input {
                value: FlowValue::Text(text),
            } = &node.kind
            {
                Some(text.as_str())
            } else {
                None
            }
        });
        match (text_inputs.next(), text_inputs.next()) {
            (Some(single), None) => Some(single),
            _ => None,
        }
    };
    if let Some(b) = resolved_brief {
        static_vars.insert("brief".to_owned(), b.to_owned());
        static_vars.insert("requirement".to_owned(), b.to_owned());
    }

    let project_sys = env.project.map(compose_run_project_system_prompt);
    bind_agent_nodes_with_lookup(
        &graph,
        env.agent_lookup,
        env.registry,
        env.binaries,
        project_sys.as_deref(),
        &static_vars,
        env.changes,
    )
}

/// Shared pure binder applying optional project slot assignments, project system prompt (naming the
/// node's runtime working directory rather than the user's checkout), static variables, and cached
/// CLI provider binaries to an authored [`FlowGraph`] in one [`bind_agent_nodes_under`] pass, each
/// agent under the run's project and session `changes`.
#[expect(
    clippy::too_many_arguments,
    reason = "frozen public binding API consumed across flow-daemon"
)]
pub fn bind_flow_graph(
    graph: FlowGraph,
    workspace_root: &Path,
    project: Option<&Project>,
    binding: Option<&ProjectFlowBinding>,
    agents: &BTreeMap<AgentId, AgentProfile>,
    detections: &[HarnessDetection],
    registry: &dyn HarnessRegistry,
    brief: Option<&str>,
    changes: RunAgentChanges<'_>,
) -> Result<FlowGraph, Vec<ValidationError>> {
    let binaries = crate::agent_binding::detected_binaries(detections);
    bind_flow_graph_with_lookup(
        graph,
        BindGraphEnv {
            workspace_root,
            project,
            binding,
            agent_lookup: |id: &AgentId| agents.get(id),
            binaries: &binaries,
            registry,
            brief,
            changes,
        },
    )
}

/// Pure binder rewriting a [`FlowConfigFile`] with a project's assigned slot agents, composed
/// 3-layer system prompts, brief text, and workspace root, then delegating agent CLI invocation
/// binding to [`bind_flow_graph`] while preserving agent-to-agent handoff edges.
#[expect(
    clippy::too_many_arguments,
    reason = "frozen public binding API consumed across flow-daemon"
)]
pub fn bind_flow_config(
    config: &FlowConfigFile,
    binding: &ProjectFlowBinding,
    agents: &HashMap<AgentId, AgentProfile>,
    harnesses: &[HarnessOverview],
    registry: &dyn HarnessRegistry,
    project: &Project,
    brief: &str,
    changes: RunAgentChanges<'_>,
) -> Result<FlowGraph, Vec<FieldValidationError>> {
    let template = flow_template_from_config(config, agents);
    let evaluation = evaluate_flow_binding(
        &template,
        &binding.slot_assignments,
        agents,
        harnesses,
        true,
    );
    if !evaluation.ready_to_run {
        let mut fields = evaluation.validation_errors;
        for slot in evaluation.slot_readiness {
            for issue in slot.issues {
                if !fields.contains(&issue) {
                    fields.push(issue);
                }
            }
        }
        return Err(fields);
    }

    let mut staged = config.clone();
    let project_has_git = project.linked_folders.iter().any(|folder| {
        (folder.is_primary_output || folder.path == project.root_path)
            && folder.git_branch.is_some()
    });
    let mut skipped_ws_inputs: HashSet<NodeId> = HashSet::new();
    for input in &mut staged.inputs {
        match &mut input.value {
            FlowValue::Text(text) => {
                brief.clone_into(text);
            }
            FlowValue::Workspace(snap) => {
                if project_has_git {
                    snap.repo_root.clone_from(&project.root_path);
                } else {
                    input.value = FlowValue::Skip;
                    skipped_ws_inputs.insert(input.node_id.clone());
                }
            }
            FlowValue::Asset(_) | FlowValue::Json(_) | FlowValue::Skip => {}
        }
    }
    if !skipped_ws_inputs.is_empty() {
        staged.connections.retain(|conn| {
            !(skipped_ws_inputs.contains(&conn.from_node)
                && conn.to_port.as_str() == ports::HARNESS_IN_WORKSPACE)
        });
    }

    let authored = TurnRoundFlowEngine
        .compile_config_to_graph(&staged)
        .map_err(|err| {
            vec![FieldValidationError {
                field: "flow".to_owned(),
                code: "invalid_flow_config".to_owned(),
                message: err.to_string(),
            }]
        })?;

    let binaries: BTreeMap<HarnessId, PathBuf> = harnesses
        .iter()
        .filter_map(|h| {
            let path = h
                .detection
                .resolved_path
                .as_ref()
                .filter(|p| h.detection.installed && p.is_absolute())?;
            Some((h.detection.harness_id.clone(), path.clone()))
        })
        .collect();
    bind_flow_graph_with_lookup(
        authored,
        BindGraphEnv {
            workspace_root: &project.root_path,
            project: Some(project),
            binding: Some(binding),
            agent_lookup: |id: &AgentId| agents.get(id),
            binaries: &binaries,
            registry,
            brief: Some(brief),
            changes,
        },
    )
    .map_err(|errs| {
        errs.into_iter()
            .map(|err| match err {
                ValidationError::AgentNotChosen { node_id } => FieldValidationError {
                    field: format!("slot_assignments.{node_id}"),
                    code: "unassigned_slot".to_owned(),
                    message: format!("Required role slot '{node_id}' has no assigned agent"),
                },
                ValidationError::UnknownAgent { node_id, agent_id } => FieldValidationError {
                    field: format!("slot_assignments.{node_id}"),
                    code: "agent_not_found".to_owned(),
                    message: format!("Assigned agent '{agent_id}' does not exist"),
                },
                ValidationError::AgentNotRunnable {
                    node_id,
                    agent_id,
                    reason,
                } => {
                    let (code, message) = match reason {
                        AgentNotRunnableReason::UnknownHarness { harness_id } => (
                            "unknown_harness",
                            format!(
                                "Agent '{agent_id}' references unknown CLI harness '{harness_id}'"
                            ),
                        ),
                        AgentNotRunnableReason::HarnessNotInstalled { harness_id } => {
                            let subject = agents
                                .get(&agent_id)
                                .map_or(agent_id.as_str(), |agent| agent.name.as_str());
                            (
                                "provider_not_installed",
                                provider_not_installed_message(
                                    Some(subject),
                                    &harness_id,
                                    harnesses,
                                ),
                            )
                        }
                        AgentNotRunnableReason::CustomProgram => (
                            "unsupported_runtime_kind",
                            "CustomProgram execution arrives in SPEC-003".to_owned(),
                        ),
                    };
                    FieldValidationError {
                        field: format!("slot_assignments.{node_id}"),
                        code: code.to_owned(),
                        message,
                    }
                }
                ValidationError::DuplicateNodeId { .. }
                | ValidationError::DuplicateEdgeId { .. }
                | ValidationError::MissingNode { .. }
                | ValidationError::MissingPort { .. }
                | ValidationError::IncompatiblePortTypes { .. }
                | ValidationError::InvalidLoopBackTarget { .. }
                | ValidationError::InvalidEndConnection { .. }
                | ValidationError::UnguardedCycle { .. }
                | ValidationError::RawCommandNode { .. }
                | ValidationError::InvalidOutputGlob { .. }
                | ValidationError::InvalidStopsYolo { .. } => FieldValidationError {
                    field: "flow".to_owned(),
                    code: "validation_failed".to_owned(),
                    message: format!("{err:?}"),
                },
            })
            .collect::<Vec<_>>()
    })
}
