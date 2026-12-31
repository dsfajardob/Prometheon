//! Pure agent override resolution, authored-graph migration, and run-start agent binding
//! (decision D-051). Zero I/O.

use std::{collections::BTreeMap, fmt::Write as _, path::PathBuf};

use flow_contracts::{
    AgentId, AgentInvocation, AgentNotRunnableReason, AgentOverride, AgentProfile,
    AgentRuntimeConfig, ContextMode, ConversationMode, EdgeKind, FieldValidationError, FlowEdge,
    FlowGateRole, FlowGraph, FlowNode, FlowValue, HarnessDescriptor, HarnessDetection, HarnessId,
    HarnessRegistry, NodeId, NodeKind, OutputKind, OverrideLayer, PortDataType, PortSpec,
    ResolvedAgent, SettingOrigins, ToolPermissions, ValidationError, is_safe_relative_path, ports,
    session_runtime::InvocationKind,
};
use serde::Deserialize;

use crate::{
    overrides::{RunAgentChanges, model_of_other_cli_reason, resolve_cli_choice},
    project_rules::{HANDED_BACK_SLOT, render_template_with_lookup},
};

/// The program a harness runs as: the absolute path detection found for it, and only when
/// detection says it is installed. The one rule for every CLI the daemon starts (flow nodes,
/// invocations, the limit probe, the builder, slash commands): a harness without one does not
/// run, and a bare binary name is never looked up on the daemon's own `PATH`.
#[must_use]
pub fn detected_binary(detections: &[HarnessDetection], harness_id: &HarnessId) -> Option<PathBuf> {
    detections
        .iter()
        .find(|d| &d.harness_id == harness_id)
        .and_then(detected_path)
}

/// [`detected_binary`] for every detected harness at once.
#[must_use]
pub fn detected_binaries(detections: &[HarnessDetection]) -> BTreeMap<HarnessId, PathBuf> {
    detections
        .iter()
        .filter_map(|d| Some((d.harness_id.clone(), detected_path(d)?)))
        .collect()
}

fn detected_path(detection: &HarnessDetection) -> Option<PathBuf> {
    (detection.resolved_path.clone()).filter(|path| detection.installed && path.is_absolute())
}

/// Every registered CLI's descriptor by id: what [`resolve_agent`] reads a CLI's models from.
#[must_use]
pub fn descriptors_by_id(registry: &dyn HarnessRegistry) -> BTreeMap<HarnessId, HarnessDescriptor> {
    (registry.descriptors().into_iter())
        .map(|d| (d.harness_id.clone(), d))
        .collect()
}

/// The agent nodes of a bound `flow` that would send their CLI a model of another CLI
/// ([`crate::overrides::CliChoice::model_of_other_cli`]) that a layer chose (the agent's own
/// CLI and model run as they are), each layered by `layers_of` (node,
/// agent) as the run lays it: such a run does not start, and each refusal names the node and
/// says what to change. Refused rather than swapped for the CLI's default so that nothing runs,
/// or is billed, on a model nobody chose.
#[must_use]
pub fn models_of_other_clis<'a>(
    flow: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    harnesses: &BTreeMap<HarnessId, HarnessDescriptor>,
    layers_of: impl Fn(&NodeId, &AgentId) -> Vec<(OverrideLayer, &'a AgentOverride)>,
) -> Vec<FieldValidationError> {
    (flow.nodes.iter())
        .filter_map(|node| {
            let (NodeKind::Harness {
                agent_id: Some(aid),
                ..
            }
            | NodeKind::Agent {
                agent_id: Some(aid),
                ..
            }) = &node.kind
            else {
                return None;
            };
            let profile = agents.get(aid)?;
            let AgentRuntimeConfig::CliHarness {
                provider,
                model,
                effort,
                ..
            } = &profile.runtime
            else {
                return None;
            };
            let base = (provider, Some(model.as_str()), effort.as_ref());
            let choice = resolve_cli_choice(base, &layers_of(&node.id, aid), harnesses);
            let reason = model_of_other_cli_reason(&choice, harnesses)?;
            let who = [node.label.trim(), profile.name.trim()]
                .into_iter()
                .find(|n| !n.is_empty())
                .unwrap_or(node.id.as_str());
            Some(FieldValidationError {
                field: format!("nodes.{}.model", node.id),
                code: "model_of_other_cli".to_owned(),
                message: format!("{who}: {reason}"),
            })
        })
        .collect()
}

/// The agent's switch for its CLI's own sub-agents as a run's request carries it
/// ([`AgentInvocation::sub_agents`]): what its merged override layers say when its CLI offers
/// the switch (`HarnessCapabilities::sub_agents`), else `None`: its CLI offers no switch, so
/// nothing is asked of it and nothing can be started while off. `None` from the layers: no
/// layer set it, so the CLI class's default applies.
#[must_use]
pub const fn invocation_sub_agents(
    layers_say: Option<bool>,
    cli_offers_switch: bool,
) -> Option<bool> {
    if cli_offers_switch { layers_say } else { None }
}

/// Whether a run's prompt ends with its CLI's Multi-agent line (`MultiAgentWay::prompt_line`):
/// only a work run, only on a CLI that has a way (`has_way`), only when the merged override
/// layers turned the node's switch on, and never when they turned the CLI's own sub-agents off.
/// It takes what the layers say, not [`invocation_sub_agents`]: that one forgets an off on a CLI
/// that offers no sub-agent switch (Codex, Antigravity, OpenCode), and the off wins there too.
/// The daemon applies it where a run's plan is built, from every layer, and puts the line at the
/// end of the prompt; the command line never changes with it, so the binder, which builds only
/// that, does not read the switch.
#[must_use]
pub const fn invocation_multi_agent(
    layers_multi: Option<bool>,
    layers_sub: Option<bool>,
    kind: InvocationKind,
    has_way: bool,
) -> bool {
    matches!(kind, InvocationKind::Work)
        && has_way
        && matches!(layers_multi, Some(true))
        && !matches!(layers_sub, Some(false))
}

/// Whether a node is one the Multi-agent switch reaches: only a worker (decision U3). A gate
/// decider (a node with a `gate_role`: it decides, routes or waits for the person) and a checker
/// (a node whose declared output kind is `Verdict`: it judges the others' work) are never told to
/// split their work, whatever a layer says; the flow editor hides the switch on the same nodes.
/// `declared_output` is the node's own kind (its step's task kind, else its `required_output`),
/// else its agent's.
#[must_use]
pub const fn multi_agent_reaches(
    gate_role: Option<FlowGateRole>,
    declared_output: Option<OutputKind>,
) -> bool {
    gate_role.is_none() && !matches!(declared_output, Some(OutputKind::Verdict))
}

/// Folds scoped [`AgentOverride`] layers over an [`AgentProfile`] into a [`ResolvedAgent`],
/// recording in [`SettingOrigins`] which [`OverrideLayer`] each field came from. Later layers win
/// field by field. The CLI, model and effort come from [`resolve_cli_choice`] over `harnesses`
/// (the CLIs' descriptors), as in [`crate::resolve_agent_settings`]: a layer may move the agent
/// to another CLI, and then the model and effort are the ones that CLI takes.
#[must_use]
pub fn resolve_agent(
    profile: &AgentProfile,
    layers: &[(OverrideLayer, &AgentOverride)],
    harnesses: &BTreeMap<HarnessId, HarnessDescriptor>,
) -> ResolvedAgent {
    let empty_tools = ToolPermissions {
        read: false,
        edit: false,
        shell: false,
        web: false,
        library_item_ids: Vec::new(),
    };
    let (harness_id, model, effort, mut system_prompt, mut main_prompt, mut tools) =
        match &profile.runtime {
            AgentRuntimeConfig::CliHarness {
                provider,
                model,
                effort,
                system_prompt,
                main_prompt,
                tools,
                asset_worker: _,
            } => (
                provider.clone(),
                (!model.trim().is_empty()).then_some(model.as_str()),
                effort.as_ref().filter(|e| !e.as_str().trim().is_empty()),
                system_prompt.as_str(),
                main_prompt.as_str(),
                tools,
            ),
            AgentRuntimeConfig::CustomProgram { .. } => (
                HarnessId::new(String::new()),
                None,
                None,
                "",
                "",
                &empty_tools,
            ),
        };

    let mut budgets = &profile.budgets;
    let mut fallback_models: &[String] = profile
        .ui_meta
        .as_ref()
        .map_or(&[], |meta| meta.fallback_models.as_slice());
    let mut context_mode = ContextMode::default();
    let mut env_names: &[String] = &[];

    let mut origins = SettingOrigins {
        model: OverrideLayer::Agent,
        effort: OverrideLayer::Agent,
        system_prompt: OverrideLayer::Agent,
        main_prompt: OverrideLayer::Agent,
        tools: OverrideLayer::Agent,
        budgets: OverrideLayer::Agent,
        fallback_models: OverrideLayer::Agent,
        context_mode: OverrideLayer::Agent,
        env_names: OverrideLayer::Agent,
    };

    let choice = resolve_cli_choice((&harness_id, model, effort), layers, harnesses);
    (origins.model, origins.effort) = (choice.model_layer, choice.effort_layer);

    for &(layer, ov) in layers {
        if let Some(sp) = &ov.system_prompt {
            system_prompt = sp.as_str();
            origins.system_prompt = layer;
        }
        if let Some(mp) = &ov.main_prompt {
            main_prompt = mp.as_str();
            origins.main_prompt = layer;
        }
        if let Some(t) = &ov.tools {
            tools = t;
            origins.tools = layer;
        }
        if let Some(b) = &ov.budgets {
            budgets = b;
            origins.budgets = layer;
        }
        if let Some(fb) = &ov.fallback_models {
            fallback_models = fb.as_slice();
            origins.fallback_models = layer;
        }
        if let Some(cm) = ov.context_mode {
            context_mode = cm;
            origins.context_mode = layer;
        }
        if let Some(en) = &ov.env_names {
            env_names = en.as_slice();
            origins.env_names = layer;
        }
    }

    ResolvedAgent {
        agent_id: profile.id.clone(),
        harness_id: choice.provider,
        name: profile.name.clone(),
        model: choice.model,
        effort: choice.effort,
        system_prompt: system_prompt.to_owned(),
        main_prompt: main_prompt.to_owned(),
        output_contract: profile.output_contract.clone(),
        tools: tools.clone(),
        budgets: budgets.clone(),
        fallback_models: fallback_models.to_vec(),
        context_mode,
        env_names: env_names.to_vec(),
        origins,
    }
}

/// Ensures `main_prompt` delivers the step's text input: keeps `main_prompt` unchanged when it
/// already names `"prompt"`, `"brief"`, `"requirement"`, or one of the node's
/// `PortDataType::Text` input ports; otherwise appends a blank line (or replaces an empty prompt)
/// with `incoming_text_port`'s placeholder when an edge targets one of the node's text input
/// ports, else `"{{brief}}"` when `has_brief` is `true`, else nothing.
#[must_use]
pub fn ensure_prompt_input_placeholder(
    main_prompt: &str,
    inputs: &[PortSpec],
    incoming_text_port: Option<&str>,
    has_brief: bool,
) -> String {
    let fallback = incoming_text_port.or_else(|| has_brief.then_some("brief"));
    if main_prompt.trim().is_empty() {
        return fallback.map_or_default(|key| format!("{{{{{key}}}}}"));
    }
    let mut has_input_placeholder = false;
    let _ = render_template_with_lookup(main_prompt, |key| {
        if matches!(key, "prompt" | "brief" | "requirement")
            || inputs
                .iter()
                .any(|port| port.data_type == PortDataType::Text && port.id.as_str() == key)
        {
            has_input_placeholder = true;
        }
        None
    });
    if has_input_placeholder {
        main_prompt.to_owned()
    } else if let Some(key) = fallback {
        format!("{}\n\n{{{{{key}}}}}", main_prompt.trim_end())
    } else {
        main_prompt.to_owned()
    }
}

/// Appends after a blank line the placeholder of the text input port of `node` that another
/// node hands text to when `template` does not name it: a connection the author drew always
/// reaches the prompt, also when the prompt names `brief` or `requirement`. The text is never
/// put in twice: the prompt port's text already fills a named `brief` or `requirement` that
/// `vars`, the node's static variables, does not set
/// ([`crate::project_rules::node_prompt_variables`]); and a connection from the Start node does
/// not count, nor one from the flow's own text input while the prompt names a brief that is
/// set: an Input the author placed (it carries its media kind, which an Input standing in for
/// an earlier step's output does not), or one whose text is that brief. A port is judged by its
/// last forward connection, whose value a run keeps. An empty template stays empty. The binder
/// applies it, and a session again once its own brief is in `vars`. Not guarded: when the
/// handing node is skipped at run time the port falls back to an earlier connection's value,
/// which may be the brief again (a flow with conditional edges).
fn template_placeholders(template: &str) -> Vec<String> {
    let mut named = Vec::new();
    let _ = render_template_with_lookup(template, |key| {
        named.push(key.to_owned());
        None
    });
    named
}

#[must_use]
pub fn with_handed_text_slot(
    graph: &FlowGraph,
    node: &FlowNode,
    template: &str,
    vars: &BTreeMap<String, String>,
) -> String {
    let named = template_placeholders(template);
    let names = |key: &str| named.iter().any(|k| k == key);
    let briefs: Vec<&str> = (["brief", "requirement"].iter())
        .filter(|key| names(key))
        .filter_map(|key| vars.get(*key).map(|v| v.trim()))
        .filter(|v| !v.is_empty())
        .collect();
    let authored =
        |src: &FlowNode| (src.ui_meta.as_ref()).is_some_and(|m| m.input_media_kind.is_some());
    let already_shown = |src: &FlowNode| match &src.kind {
        NodeKind::Start {} => true,
        NodeKind::Input {
            value: FlowValue::Text(text),
        } => !briefs.is_empty() && (authored(src) || briefs.contains(&text.trim())),
        NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Harness { .. }
        | NodeKind::Code { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::Router { .. }
        | NodeKind::SubFlow { .. }
        | NodeKind::End {} => false,
    };
    // A run keeps the last value delivered on a port, by the order of the forward edges.
    let handed = (node.inputs.iter())
        .filter(|port| port.data_type == PortDataType::Text)
        .find(|port| {
            (graph.edges.iter())
                .rfind(|e| {
                    e.kind == EdgeKind::Forward
                        && e.target_node == node.id
                        && e.target_port == port.id
                })
                .is_some_and(|edge| {
                    (graph.nodes.iter())
                        .any(|src| src.id == edge.source_node && !already_shown(src))
                })
        });
    let Some(port) = handed.map(|p| p.id.as_str()) else {
        return template.to_owned();
    };
    let fills_named = port == ports::HARNESS_IN_PROMPT
        && ["brief", "requirement"]
            .iter()
            .any(|key| names(key) && !vars.contains_key(*key));
    if names(port) || fills_named || template.trim().is_empty() {
        template.to_owned()
    } else {
        format!("{}\n\n{{{{{port}}}}}", template.trim_end())
    }
}

/// Gives `template` a slot for each input port of `node`, other than a Text port (which
/// [`with_handed_text_slot`] serves), that a loop's continue output feeds, when the template
/// names no slot for that port; the slot follows the template as it is, with no blank line of
/// its own (a `LoopBack` edge only ever reaches a loop controller, see the validator). Each slot's static variable is set empty in `vars`, so it shows nothing until a
/// check's answer comes back: from round 2 the port's value follows under one heading
/// ([`crate::project_rules::node_prompt_variables`], [`crate::project_rules::render_node_prompt`]).
/// Applying it again adds nothing. An empty template stays empty.
#[must_use]
pub fn with_handed_back_slots(
    graph: &FlowGraph,
    node: &FlowNode,
    template: &str,
    vars: &mut BTreeMap<String, String>,
) -> String {
    let named = template_placeholders(template);
    let from_loop = |edge: &FlowEdge| {
        edge.source_port.as_str() == ports::LOOP_CONTINUE
            && (graph.nodes.iter()).any(|src| {
                src.id == edge.source_node && matches!(src.kind, NodeKind::LoopController { .. })
            })
    };
    let mut out = template.to_owned();
    for port in node
        .inputs
        .iter()
        .filter(|p| p.data_type != PortDataType::Text)
    {
        let (port, slot) = (port.id.as_str(), format!("{HANDED_BACK_SLOT}{}", port.id));
        let fed = (graph.edges.iter())
            .any(|e| e.target_node == node.id && e.target_port.as_str() == port && from_loop(e));
        if fed && !template.trim().is_empty() && !named.iter().any(|k| k == port || *k == slot) {
            let _ = write!(out, "{{{{{slot}}}}}");
            vars.insert(slot, String::new());
        }
    }
    out
}

/// Sets empty in `vars` each input port of `node` that is not a text port, that `template`
/// names and that `vars` does not set: a port no value reaches in a run (an edge from a node
/// that is off, gone in the bypass) puts nothing in the prompt, never its raw placeholder. A
/// text handed on the port at run time still fills it
/// ([`crate::project_rules::node_prompt_variables`]).
fn with_empty_port_slots(node: &FlowNode, template: &str, vars: &mut BTreeMap<String, String>) {
    let named = template_placeholders(template);
    for port in (node.inputs.iter()).filter(|p| p.data_type != PortDataType::Text) {
        if named.iter().any(|k| k == port.id.as_str()) {
            vars.entry(port.id.as_str().to_owned()).or_default();
        }
    }
}

fn incoming_text_port<'a>(graph: &'a FlowGraph, node: &'a FlowNode) -> Option<&'a str> {
    node.inputs
        .iter()
        .filter(|port| port.data_type == PortDataType::Text)
        .find(|port| {
            graph.edges.iter().any(|edge| {
                edge.target_node == node.id
                    && edge.target_port == port.id
                    && !graph.nodes.iter().any(|src| {
                        src.id == edge.source_node && matches!(src.kind, NodeKind::Start {})
                    })
            })
        })
        .map(|port| port.id.as_str())
}

/// Pure run-start binder rewriting every [`NodeKind::Agent`] in `graph` into a bound
/// [`NodeKind::Harness`] via its [`HarnessRegistry`] class and detected binary path. When
/// `project_system_prompt` is `Some` and non-empty, it is appended after each agent's own
/// resolved system prompt (separated by a blank line when both are non-empty). Leaves all
/// placeholders unrendered in the bound templates while attaching `static_vars` plus per-node
/// `max_iterations` (from the enclosing `LoopController`'s policy, or `""` outside any loop) on
/// the bound node so `AgentExecutor` renders every placeholder in a single pass. Rejects any raw
/// [`NodeKind::Harness`] in `graph` with [`ValidationError::RawCommandNode`] and collects all
/// validation errors across all nodes.
pub fn bind_agent_nodes(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    registry: &dyn HarnessRegistry,
    binaries: &BTreeMap<HarnessId, PathBuf>,
    project_system_prompt: Option<&str>,
    static_vars: &BTreeMap<String, String>,
) -> Result<FlowGraph, Vec<ValidationError>> {
    let (prompt, vars) = (project_system_prompt, static_vars);
    bind_agent_nodes_under(
        graph,
        agents,
        registry,
        binaries,
        prompt,
        vars,
        RunAgentChanges::default(),
    )
}

/// [`bind_agent_nodes`], each agent resolved from its node's change with `changes` (the
/// project's and the session's) laid over it ([`RunAgentChanges::layers`]).
pub fn bind_agent_nodes_under(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    registry: &dyn HarnessRegistry,
    binaries: &BTreeMap<HarnessId, PathBuf>,
    project_system_prompt: Option<&str>,
    static_vars: &BTreeMap<String, String>,
    changes: RunAgentChanges<'_>,
) -> Result<FlowGraph, Vec<ValidationError>> {
    bind_agent_nodes_with_lookup(
        graph,
        |id| agents.get(id),
        registry,
        binaries,
        project_system_prompt,
        static_vars,
        changes,
    )
}

pub(crate) fn bind_agent_nodes_with_lookup<'a>(
    graph: &FlowGraph,
    agent_lookup: impl Fn(&AgentId) -> Option<&'a AgentProfile>,
    registry: &dyn HarnessRegistry,
    binaries: &BTreeMap<HarnessId, PathBuf>,
    project_system_prompt: Option<&str>,
    static_vars: &BTreeMap<String, String>,
    changes: RunAgentChanges<'_>,
) -> Result<FlowGraph, Vec<ValidationError>> {
    let mut errors = Vec::new();
    let mut bound_nodes = Vec::with_capacity(graph.nodes.len());
    let trimmed_project_sys = project_system_prompt
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let has_brief = static_vars
        .get("brief")
        .is_some_and(|b| !b.trim().is_empty());
    let harnesses = descriptors_by_id(registry);

    let mut loop_max_by_id: BTreeMap<&NodeId, u32> = BTreeMap::new();
    let mut loop_max_by_member: BTreeMap<&NodeId, u32> = BTreeMap::new();
    for n in &graph.nodes {
        if let NodeKind::LoopController { policy } = &n.kind {
            let cap = policy.max_iterations.get();
            loop_max_by_id.insert(&n.id, cap);
            if let Some(members) = n.ui_meta.as_ref().and_then(|m| m.loop_member_ids.as_ref()) {
                for member_id in members {
                    loop_max_by_member.insert(member_id, cap);
                }
            }
        }
    }

    for node in &graph.nodes {
        match &node.kind {
            NodeKind::Agent {
                agent_id,
                overrides,
                output_globs,
                required_output: _,
            } => {
                let Some(chosen_id) = agent_id
                    .as_ref()
                    .filter(|id| !id.as_str().trim().is_empty())
                else {
                    errors.push(ValidationError::AgentNotChosen {
                        node_id: node.id.clone(),
                    });
                    continue;
                };

                let Some(profile) = agent_lookup(chosen_id) else {
                    errors.push(ValidationError::UnknownAgent {
                        node_id: node.id.clone(),
                        agent_id: chosen_id.clone(),
                    });
                    continue;
                };

                if matches!(profile.runtime, AgentRuntimeConfig::CustomProgram { .. }) {
                    errors.push(ValidationError::AgentNotRunnable {
                        node_id: node.id.clone(),
                        agent_id: chosen_id.clone(),
                        reason: AgentNotRunnableReason::CustomProgram,
                    });
                    continue;
                }

                let layers = changes.layers(&node.id, Some(chosen_id), overrides.as_ref());
                let resolved = resolve_agent(profile, &layers, &harnesses);

                let Some(harness) = registry.get(&resolved.harness_id) else {
                    errors.push(ValidationError::AgentNotRunnable {
                        node_id: node.id.clone(),
                        agent_id: chosen_id.clone(),
                        reason: AgentNotRunnableReason::UnknownHarness {
                            harness_id: resolved.harness_id,
                        },
                    });
                    continue;
                };

                let Some(binary_path) = binaries.get(&resolved.harness_id) else {
                    errors.push(ValidationError::AgentNotRunnable {
                        node_id: node.id.clone(),
                        agent_id: chosen_id.clone(),
                        reason: AgentNotRunnableReason::HarnessNotInstalled {
                            harness_id: resolved.harness_id,
                        },
                    });
                    continue;
                };

                let max_iterations_str = match node
                    .ui_meta
                    .as_ref()
                    .and_then(|m| m.parent_loop_id.as_ref())
                    .filter(|lid| !lid.as_str().trim().is_empty())
                {
                    Some(lid) => loop_max_by_id.get(lid).copied(),
                    None => loop_max_by_member.get(&node.id).copied(),
                }
                .map_or_default(|n| n.to_string());

                let trimmed_sys = resolved.system_prompt.trim();
                let combined_sys = match (trimmed_sys.is_empty(), trimmed_project_sys) {
                    (true, Some(extra)) => extra.to_owned(),
                    (false, Some(extra)) => format!("{trimmed_sys}\n\n{extra}"),
                    (true, None) => String::new(),
                    (false, None) => resolved.system_prompt,
                };
                let invocation = AgentInvocation {
                    read_only_dirs: None,
                    model: resolved.model,
                    effort: resolved.effort,
                    system_prompt: combined_sys,
                    prompt: "{{prompt}}".to_owned(),
                    conversation: ConversationMode::Fresh,
                    permissions: resolved.tools,
                    working_dir: PathBuf::new(),
                    extra_dirs: Vec::new(),
                    mcp_servers: Vec::new(),
                    scratch_dir: PathBuf::new(),
                    resume_session_id: None,
                    fork_session: None,
                    stdin_prompt: None,
                    workspace_root: None,
                    sub_agents: invocation_sub_agents(
                        layers.iter().rev().find_map(|(_, ov)| ov.sub_agents),
                        harness.harness_capabilities().sub_agents,
                    ),
                };
                let cmd = harness.build_invocation(&invocation);

                let prompt_template = with_handed_text_slot(
                    graph,
                    node,
                    &ensure_prompt_input_placeholder(
                        &resolved.main_prompt,
                        &node.inputs,
                        incoming_text_port(graph, node),
                        has_brief,
                    ),
                    static_vars,
                );
                let mut node_static_vars = static_vars.clone();
                let prompt_template =
                    with_handed_back_slots(graph, node, &prompt_template, &mut node_static_vars);
                with_empty_port_slots(node, &prompt_template, &mut node_static_vars);
                node_static_vars.insert("max_iterations".to_owned(), max_iterations_str);

                let env =
                    (!cmd.env.set.is_empty() || !cmd.env.remove.is_empty()).then_some(cmd.env);
                let scratch_files = (!cmd.scratch_files.is_empty()).then_some(cmd.scratch_files);

                bound_nodes.push(FlowNode {
                    id: node.id.clone(),
                    label: node.label.clone(),
                    position: node.position,
                    kind: NodeKind::Harness {
                        cli_bin: binary_path.to_string_lossy().into_owned(),
                        args_template: cmd.args,
                        prompt_template,
                        output_globs: output_globs.clone(),
                        agent_id: Some(chosen_id.clone()),
                        harness_id: Some(resolved.harness_id),
                        env,
                        scratch_files,
                        stdin: cmd.stdin,
                        static_vars: Some(node_static_vars),
                    },
                    inputs: node.inputs.clone(),
                    outputs: node.outputs.clone(),
                    ui_meta: node.ui_meta.clone(),
                });
            }
            NodeKind::Harness { .. } => {
                errors.push(ValidationError::RawCommandNode {
                    node_id: node.id.clone(),
                });
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => {
                bound_nodes.push(node.clone());
            }
        }
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(FlowGraph {
        id: graph.id.clone(),
        name: graph.name.clone(),
        description: graph.description.clone(),
        nodes: bound_nodes,
        edges: graph.edges.clone(),
        ui_meta: graph.ui_meta.clone(),
    })
}

#[derive(Deserialize)]
struct LegacyNodeUiMeta {
    #[serde(default)]
    agent_id: Option<AgentId>,
    #[serde(default)]
    agent_output_kind: Option<OutputKind>,
}

#[derive(Deserialize)]
struct LegacyFlowNode {
    #[serde(default)]
    ui_meta: Option<LegacyNodeUiMeta>,
}

#[derive(Deserialize)]
struct LegacyFlowGraphMeta {
    #[serde(default)]
    nodes: Vec<LegacyFlowNode>,
}

fn non_empty_agent_id(id: Option<AgentId>) -> Option<AgentId> {
    id.filter(|value| !value.as_str().trim().is_empty())
}

/// Normalizes an authored [`FlowGraph`] on read: converts every legacy [`NodeKind::Harness`] into
/// [`NodeKind::Agent`] (preserving any non-empty `agent_id` on the node and dropping copied
/// `cli_bin`, `args_template`, and `prompt_template`), and drops any `output_globs` pattern that
/// escapes the workspace.
#[must_use]
pub fn authored_graph(mut graph: FlowGraph) -> FlowGraph {
    for node in &mut graph.nodes {
        match &mut node.kind {
            NodeKind::Harness {
                agent_id,
                output_globs,
                ..
            } => {
                let preserved_id = non_empty_agent_id(agent_id.take());
                let globs = std::mem::take(output_globs)
                    .into_iter()
                    .filter(|pattern| is_safe_relative_path(pattern))
                    .collect();
                node.kind = NodeKind::Agent {
                    agent_id: preserved_id,
                    overrides: None,
                    output_globs: globs,
                    required_output: None,
                };
            }
            NodeKind::Agent { output_globs, .. } => {
                output_globs.retain(|pattern| is_safe_relative_path(pattern));
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => {}
        }
    }
    graph
}

/// Deserializes a stored [`FlowGraph`] JSON payload and normalizes it with [`authored_graph`],
/// also preserving any legacy `ui_meta.agent_id` (on pre-FND-26 `Harness` nodes) and
/// `ui_meta.agent_output_kind` (into `required_output`) while ignoring removed display-copy fields.
pub fn authored_graph_from_json(json: &str) -> Result<FlowGraph, serde_json::Error> {
    let mut graph: FlowGraph = serde_json::from_str(json)?;
    let legacy: LegacyFlowGraphMeta = serde_json::from_str(json)?;
    let was_harness: Vec<bool> = graph
        .nodes
        .iter()
        .map(|node| matches!(node.kind, NodeKind::Harness { .. }))
        .collect();
    graph = authored_graph(graph);
    for ((node, legacy_node), is_legacy_harness) in
        graph.nodes.iter_mut().zip(legacy.nodes).zip(was_harness)
    {
        let Some(meta) = legacy_node.ui_meta else {
            continue;
        };
        if let NodeKind::Agent {
            agent_id,
            required_output,
            ..
        } = &mut node.kind
        {
            if is_legacy_harness
                && agent_id
                    .as_ref()
                    .is_none_or(|id| id.as_str().trim().is_empty())
            {
                *agent_id = non_empty_agent_id(meta.agent_id);
            }
            if required_output.is_none() {
                *required_output = meta.agent_output_kind;
            }
        }
    }
    Ok(graph)
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, sync::Arc};

    use flow_contracts::{
        AgentUiMetadata, CliHarnessBackend, EdgeKind, EffortId, EnvChanges, FlowEdge, FlowId,
        FlowNodeUiMeta, FlowValue, HarnessCapabilities, HarnessCommandLine, HarnessDescriptor,
        InvocationBudgets, LoopPolicy, NodePosition, OutputContract, PortId, ScratchFile,
        default_ports_for_kind, ports,
    };

    use super::*;

    #[test]
    fn a_cli_runs_only_from_an_absolute_path_detection_found_installed() {
        let at = |installed: bool, path: Option<&str>| HarnessDetection {
            harness_id: HarnessId::new("ClaudeCode"),
            installed,
            version: None,
            resolved_path: path.map(PathBuf::from),
            login: flow_contracts::LoginState::Unknown,
            checked_versions: None,
            checked_version_notice: None,
        };
        let id = HarnessId::new("ClaudeCode");
        let found = [at(true, Some("/opt/fake/claude"))];
        assert_eq!(
            detected_binary(&found, &id),
            Some(PathBuf::from("/opt/fake/claude"))
        );
        assert_eq!(detected_binaries(&found).len(), 1);
        // A bare name would be looked up on the daemon's PATH; a relative path, in a run's folder.
        for none in [
            at(true, Some("claude")),
            at(true, Some("bin/claude")),
            at(false, Some("/opt/fake/claude")),
            at(true, None),
        ] {
            assert_eq!(detected_binary(std::slice::from_ref(&none), &id), None);
            assert!(detected_binaries(&[none]).is_empty());
        }
        assert_eq!(detected_binary(&found, &HarnessId::new("Codex")), None);
    }

    fn nz(val: u32) -> NonZeroU32 {
        NonZeroU32::new(val).unwrap_or(NonZeroU32::MIN)
    }

    fn base_profile(id: &str, provider: &str) -> AgentProfile {
        AgentProfile {
            id: AgentId::new(id),
            project_id: None,
            name: format!("Agent {id}"),
            role: "Engineer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new(provider),
                model: "base-model".to_owned(),
                effort: Some(EffortId::new("medium")),
                system_prompt: "Base system".to_owned(),
                main_prompt: "Run iter {{iteration}}: {{brief}}".to_owned(),
                tools: ToolPermissions {
                    read: true,
                    edit: false,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
                asset_worker: None,
            },
            output_contract: OutputContract::Code {
                check_command: None,
            },
            budgets: InvocationBudgets {
                timeout_secs: nz(120),
                max_turns: Some(nz(4)),
                max_consults: Some(1),
            },
            ui_meta: Some(AgentUiMetadata {
                fallback_models: vec!["fallback-1".to_owned()],
                ..AgentUiMetadata::default()
            }),
            created_at_utc_ms: 1,
            updated_at_utc_ms: 1,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        }
    }

    struct FakeHarness;

    impl CliHarnessBackend for FakeHarness {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new("FakeCli")
        }

        fn class_name(&self) -> &'static str {
            "FakeHarness"
        }

        fn display_name(&self) -> &'static str {
            "Fake CLI"
        }

        fn binary_name(&self) -> &'static str {
            "fake-cli"
        }

        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }

        fn build_agent_invocation_args(
            &self,
            _model: &str,
            _effort: Option<EffortId>,
            _system_prompt: &str,
            _rendered_main_prompt: &str,
            _capabilities: &[String],
        ) -> Vec<String> {
            Vec::new()
        }

        fn harness_capabilities(&self) -> HarnessCapabilities {
            HarnessCapabilities {
                sub_agents: true,
                ..HarnessCapabilities::default()
            }
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut env = EnvChanges::default();
            env.set
                .insert("FAKE_MODE".to_owned(), "headless".to_owned());
            if let Some(on) = invocation.sub_agents {
                env.set.insert("FAKE_SUB_AGENTS".to_owned(), on.to_string());
            }
            HarnessCommandLine {
                program: self.binary_name().to_owned(),
                args: vec![
                    "--model".to_owned(),
                    invocation.model.clone().unwrap_or_default(),
                    "--sys".to_owned(),
                    invocation.system_prompt.clone(),
                    "--prompt".to_owned(),
                    invocation.prompt.clone(),
                ],
                env,
                scratch_files: vec![ScratchFile {
                    relative_path: "cfg/task.txt".to_owned(),
                    contents: format!("task={}", invocation.prompt),
                }],
                stdin: Some(format!("stdin:{}", invocation.prompt)),
            }
        }
    }

    /// [`FakeHarness`] without the sub-agent switch.
    struct NoSwitch;

    impl CliHarnessBackend for NoSwitch {
        fn harness_id(&self) -> HarnessId {
            FakeHarness.harness_id()
        }

        fn class_name(&self) -> &'static str {
            "NoSwitch"
        }

        fn display_name(&self) -> &'static str {
            "No switch"
        }

        fn binary_name(&self) -> &'static str {
            FakeHarness.binary_name()
        }

        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }

        fn build_agent_invocation_args(
            &self,
            _model: &str,
            _effort: Option<EffortId>,
            _system_prompt: &str,
            _rendered_main_prompt: &str,
            _capabilities: &[String],
        ) -> Vec<String> {
            Vec::new()
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            FakeHarness.build_invocation(invocation)
        }
    }

    struct FakeRegistry(Option<Arc<dyn CliHarnessBackend>>);

    impl HarnessRegistry for FakeRegistry {
        fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
            self.0.as_ref().filter(|h| h.harness_id() == *id).cloned()
        }

        fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
            self.0.iter().cloned().collect()
        }

        fn descriptor(&self, _id: &HarnessId) -> Option<HarnessDescriptor> {
            None
        }
    }

    /// A CLI named by its id, whose command line names its model and effort.
    struct Cli(&'static str);

    impl CliHarnessBackend for Cli {
        fn harness_id(&self) -> HarnessId {
            HarnessId::new(self.0)
        }

        fn class_name(&self) -> &'static str {
            "Cli"
        }

        fn display_name(&self) -> &'static str {
            self.0
        }

        fn binary_name(&self) -> &'static str {
            self.0
        }

        fn capabilities(&self) -> Vec<String> {
            Vec::new()
        }

        fn build_agent_invocation_args(
            &self,
            _model: &str,
            _effort: Option<EffortId>,
            _system_prompt: &str,
            _rendered_main_prompt: &str,
            _capabilities: &[String],
        ) -> Vec<String> {
            Vec::new()
        }

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let effort = invocation.effort.as_ref().map(EffortId::as_str);
            HarnessCommandLine {
                program: self.0.to_owned(),
                args: vec![
                    format!("--model={}", invocation.model.as_deref().unwrap_or("")),
                    format!("--effort={}", effort.unwrap_or("")),
                ],
                ..HarnessCommandLine::default()
            }
        }
    }

    /// Two CLIs, `Claude` and `Codex`, each with its own model catalogue.
    struct TwoClis;

    impl HarnessRegistry for TwoClis {
        fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
            self.all().into_iter().find(|h| h.harness_id() == *id)
        }

        fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
            vec![Arc::new(Cli("Claude")), Arc::new(Cli("Codex"))]
        }

        fn descriptor(&self, id: &HarnessId) -> Option<HarnessDescriptor> {
            let model = |id: &str, efforts: &[&str]| flow_contracts::HarnessModelDef {
                id: id.to_owned(),
                label: id.to_owned(),
                efforts: efforts.iter().map(|e| EffortId::new(*e)).collect(),
                default_effort: None,
                price_per_mtok: None,
                supports_vision: None,
                local: None,
                tokenizer: None,
            };
            let (models, default) = match id.as_str() {
                "Claude" => (vec![model("opus", &["high", "max"])], "opus"),
                "Codex" => (vec![model("gpt-6", &["low", "high"])], "gpt-6"),
                _ => return None,
            };
            Some(HarnessDescriptor {
                multi_agent: None,
                harness_id: id.clone(),
                harness_class: "Cli".to_owned(),
                display_name: format!("{id} CLI"),
                binary_name: id.as_str().to_owned(),
                capabilities: HarnessCapabilities::default(),
                commands: Vec::new(),
                models,
                default_model: Some(default.to_owned()),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
            })
        }
    }

    /// The effort the binder hands a CLI (ENGINE2 review, major 1): a CLI whose catalogue lists
    /// efforts for no model (Pi, Antigravity) keeps the agent's; a change of CLI never carries
    /// the old CLI's effort, catalogue loaded or not; a model whose entry lists none while
    /// another model of its CLI lists some gets none.
    #[test]
    fn the_effort_a_cli_gets_follows_what_its_catalogue_says() {
        let model = |id: &str, efforts: &[&str]| flow_contracts::HarnessModelDef {
            id: id.to_owned(),
            label: id.to_owned(),
            efforts: efforts.iter().map(|e| EffortId::new(*e)).collect(),
            default_effort: None,
            price_per_mtok: None,
            supports_vision: None,
            local: None,
            tokenizer: None,
        };
        let desc =
            |id: &str, models: Vec<flow_contracts::HarnessModelDef>, default: Option<&str>| {
                (
                    HarnessId::new(id),
                    HarnessDescriptor {
                        multi_agent: None,
                        harness_id: HarnessId::new(id),
                        harness_class: "Cli".to_owned(),
                        display_name: id.to_owned(),
                        binary_name: id.to_owned(),
                        capabilities: HarnessCapabilities::default(),
                        commands: Vec::new(),
                        models,
                        default_model: default.map(str::to_owned),
                        install_hint: None,
                        checked_versions: None,
                        polling_tools: Vec::new(),
                    },
                )
            };
        // Pi as its probe reports it: models without efforts, no default. Codex before its
        // warm-up probe answered: no models, no default. Claude: one model without efforts.
        let harnesses = BTreeMap::from([
            desc("Pi", vec![model("anthropic/claude-opus", &[])], None),
            desc(
                "Claude",
                vec![model("opus", &["high", "max"]), model("haiku", &[])],
                Some("opus"),
            ),
            desc("Codex", Vec::new(), None),
        ]);
        let with = |provider: &str, m: &str, e: &str| {
            let mut profile = base_profile("agt_p", provider);
            if let AgentRuntimeConfig::CliHarness { model, effort, .. } = &mut profile.runtime {
                m.clone_into(model);
                *effort = Some(EffortId::new(e));
            }
            profile
        };
        let effort = |r: &ResolvedAgent| r.effort.as_ref().map(EffortId::as_str).map(str::to_owned);
        // The shipped Pi agents: model empty or listed, effort high, no change at all.
        for m in ["", "anthropic/claude-opus"] {
            let pi = resolve_agent(&with("Pi", m, "high"), &[], &harnesses);
            assert_eq!(effort(&pi).as_deref(), Some("high"), "Pi, model '{m}'");
        }
        // A Claude agent (opus, max) moved to Codex by the session, Codex catalogue not loaded.
        let to_codex = AgentOverride {
            provider: Some(HarnessId::new("Codex")),
            ..AgentOverride::default()
        };
        let layers = [(OverrideLayer::Session, &to_codex)];
        let moved = resolve_agent(&with("Claude", "opus", "max"), &layers, &harnesses);
        assert_eq!(
            (
                moved.harness_id.as_str(),
                moved.model.as_deref(),
                effort(&moved)
            ),
            ("Codex", None, None)
        );
        // An effort the same layer names goes to the new CLI.
        let with_effort = AgentOverride {
            effort: Some(EffortId::new("high")),
            ..to_codex.clone()
        };
        let layers = [(OverrideLayer::Session, &with_effort)];
        let moved = resolve_agent(&with("Claude", "opus", "max"), &layers, &harnesses);
        assert_eq!(effort(&moved).as_deref(), Some("high"));
        // A Claude model without efforts beside one with: no effort.
        let haiku = resolve_agent(&with("Claude", "haiku", "high"), &[], &harnesses);
        assert_eq!(effort(&haiku), None);
    }

    #[test]
    fn a_session_change_of_cli_runs_that_cli_with_its_own_model_and_refuses_a_foreign_one() {
        let mut profile = base_profile("agt_1", "Claude");
        if let AgentRuntimeConfig::CliHarness { model, effort, .. } = &mut profile.runtime {
            *model = "opus".to_owned();
            *effort = Some(EffortId::new("max"));
        }
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let binaries = BTreeMap::from([
            (HarnessId::new("Claude"), PathBuf::from("/opt/claude")),
            (HarnessId::new("Codex"), PathBuf::from("/opt/codex")),
        ]);
        let kind = NodeKind::Agent {
            agent_id: Some(AgentId::new("agt_1")),
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        let graph = FlowGraph {
            id: FlowId::from("flw_cli"),
            name: "Cli".to_owned(),
            description: String::new(),
            nodes: vec![FlowNode {
                id: NodeId::from("worker"),
                label: "Worker".to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };
        let session = |change: AgentOverride| BTreeMap::from([(NodeId::from("worker"), change)]);
        let bind = |by_node: &BTreeMap<NodeId, AgentOverride>| {
            let changes = RunAgentChanges {
                session: Some(by_node),
                ..RunAgentChanges::default()
            };
            let vars = BTreeMap::new();
            let bound =
                bind_agent_nodes_under(&graph, &agents, &TwoClis, &binaries, None, &vars, changes);
            match bound.map(|g| g.nodes.into_iter().next().map(|n| n.kind)) {
                Ok(Some(NodeKind::Harness {
                    cli_bin,
                    args_template,
                    harness_id,
                    ..
                })) => (cli_bin, args_template, harness_id),
                other => panic!("expected one bound node, got {other:?}"),
            }
        };
        let to_codex = AgentOverride {
            provider: Some(HarnessId::new("Codex")),
            ..AgentOverride::default()
        };
        // The session's CLI runs, with that CLI's default model; Claude's effort `max` is not
        // one Codex's model takes, so none is sent.
        let (bin, args, harness) = bind(&session(to_codex.clone()));
        assert_eq!(bin, "/opt/codex");
        assert_eq!(harness, Some(HarnessId::new("Codex")));
        assert_eq!(args, ["--model=gpt-6", "--effort="]);
        // An effort the new CLI's model takes goes with it.
        let with_effort = AgentOverride {
            effort: Some(EffortId::new("high")),
            ..to_codex.clone()
        };
        assert_eq!(
            bind(&session(with_effort)).1,
            ["--model=gpt-6", "--effort=high"]
        );
        // What the app says the node uses is what it runs.
        let harnesses = descriptors_by_id(&TwoClis);
        let installed: std::collections::BTreeSet<HarnessId> = binaries.keys().cloned().collect();
        let (agent, layers) = (
            &agents[&AgentId::new("agt_1")],
            [(OverrideLayer::Session, &to_codex)],
        );
        let said = crate::resolve_agent_settings(agent, &layers, &harnesses, &installed);
        assert_eq!(
            (said.provider.as_str(), said.model.as_deref()),
            ("Codex", Some("gpt-6"))
        );
        assert!(said.runnable);

        // A model of the other CLI is refused, with the node and what to change.
        let foreign = AgentOverride {
            model: Some("opus".to_owned()),
            ..to_codex
        };
        let by_node = session(foreign.clone());
        let refused = models_of_other_clis(&graph, &agents, &harnesses, |nid, _| {
            by_node
                .get(nid)
                .map(|ov| (OverrideLayer::Session, ov))
                .into_iter()
                .collect()
        });
        let messages: Vec<&str> = refused.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "Worker: The model 'opus' is a Claude CLI model, and Codex CLI cannot run it. \
              Choose a Codex CLI model, or leave the model empty to use Codex CLI's default."
            ]
        );
        assert_eq!(
            refused.first().map(|f| f.code.as_str()),
            Some("model_of_other_cli")
        );
        let said = crate::resolve_agent_settings(
            agent,
            &[(OverrideLayer::Session, &foreign)],
            &harnesses,
            &installed,
        );
        assert!(!said.runnable);
        assert_eq!(
            said.not_runnable_reason.as_deref(),
            messages.first().and_then(|m| m.strip_prefix("Worker: "))
        );
        // The agent's own CLI and model are no refusal, even with a model only the other CLI
        // lists (its CLI may still run it), nor is a model no catalogue knows.
        let mut own_foreign = agents.clone();
        for profile in own_foreign.values_mut() {
            if let AgentRuntimeConfig::CliHarness {
                provider, model, ..
            } = &mut profile.runtime
            {
                *provider = HarnessId::new("Codex");
                *model = "opus".to_owned();
            }
        }
        let none = models_of_other_clis(&graph, &own_foreign, &harnesses, |_, _| Vec::new());
        assert!(none.is_empty(), "{none:?}");
        let unknown = AgentOverride {
            model: Some("gpt-7-preview".to_owned()),
            provider: Some(HarnessId::new("Codex")),
            ..AgentOverride::default()
        };
        for by_node in [BTreeMap::new(), session(unknown)] {
            let none = models_of_other_clis(&graph, &agents, &harnesses, |nid, _| {
                by_node
                    .get(nid)
                    .map(|ov| (OverrideLayer::Session, ov))
                    .into_iter()
                    .collect()
            });
            assert!(none.is_empty(), "{none:?}");
        }
    }

    #[test]
    fn resolve_agent_applies_layers_in_order_and_tracks_field_origins() {
        let profile = base_profile("agt_1", "FakeCli");

        let flow_layer = AgentOverride {
            main_prompt: Some("Step task {{iteration}}".to_owned()),
            effort: Some(EffortId::new("high")),
            ..AgentOverride::default()
        };
        let project_layer = AgentOverride {
            model: Some("proj-model".to_owned()),
            env_names: Some(vec!["CARGO_HOME".to_owned()]),
            ..AgentOverride::default()
        };
        let session_layer = AgentOverride {
            effort: Some(EffortId::new("low")),
            context_mode: Some(ContextMode::Resume),
            ..AgentOverride::default()
        };

        struct Case<'a> {
            layers: &'a [(OverrideLayer, &'a AgentOverride)],
            exp_model: Option<&'a str>,
            exp_effort: Option<&'a str>,
            exp_prompt: &'a str,
            orig_model: OverrideLayer,
            orig_effort: OverrideLayer,
            orig_prompt: OverrideLayer,
        }

        let cases = [
            Case {
                layers: &[],
                exp_model: Some("base-model"),
                exp_effort: Some("medium"),
                exp_prompt: "Run iter {{iteration}}: {{brief}}",
                orig_model: OverrideLayer::Agent,
                orig_effort: OverrideLayer::Agent,
                orig_prompt: OverrideLayer::Agent,
            },
            Case {
                layers: &[(OverrideLayer::FlowNode, &flow_layer)],
                exp_model: Some("base-model"),
                exp_effort: Some("high"),
                exp_prompt: "Step task {{iteration}}",
                orig_model: OverrideLayer::Agent,
                orig_effort: OverrideLayer::FlowNode,
                orig_prompt: OverrideLayer::FlowNode,
            },
            Case {
                layers: &[
                    (OverrideLayer::FlowNode, &flow_layer),
                    (OverrideLayer::Project, &project_layer),
                    (OverrideLayer::Session, &session_layer),
                ],
                exp_model: Some("proj-model"),
                exp_effort: Some("low"),
                exp_prompt: "Step task {{iteration}}",
                orig_model: OverrideLayer::Project,
                orig_effort: OverrideLayer::Session,
                orig_prompt: OverrideLayer::FlowNode,
            },
        ];

        for Case {
            layers,
            exp_model,
            exp_effort,
            exp_prompt,
            orig_model,
            orig_effort,
            orig_prompt,
        } in cases
        {
            let resolved = resolve_agent(&profile, layers, &BTreeMap::new());
            assert_eq!(resolved.model.as_deref(), exp_model);
            assert_eq!(resolved.effort.as_ref().map(EffortId::as_str), exp_effort);
            assert_eq!(resolved.main_prompt, exp_prompt);
            assert_eq!(resolved.origins.model, orig_model);
            assert_eq!(resolved.origins.effort, orig_effort);
            assert_eq!(resolved.origins.main_prompt, orig_prompt);
        }
    }

    #[test]
    fn ensure_prompt_input_placeholder_appends_prompt_only_when_no_input_placeholder_is_present() {
        let mut inputs = default_ports_for_kind(&NodeKind::Agent {
            agent_id: None,
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        })
        .0;
        inputs.push(PortSpec {
            id: PortId::from("topic"),
            label: "Topic".to_owned(),
            data_type: PortDataType::Text,
            required: false,
            is_loop_feedback: false,
        });

        let cases: &[(&str, Option<&str>, bool, &str)] = &[
            ("", Some("prompt"), false, "{{prompt}}"),
            ("   \n ", Some("prompt"), true, "{{prompt}}"),
            ("", None, true, "{{brief}}"),
            ("", None, false, ""),
            (
                "Review the code and emit findings.",
                Some("prompt"),
                true,
                "Review the code and emit findings.\n\n{{prompt}}",
            ),
            (
                "Review the code and emit findings.",
                Some("topic"),
                false,
                "Review the code and emit findings.\n\n{{topic}}",
            ),
            (
                "Review the code and emit findings.",
                None,
                true,
                "Review the code and emit findings.\n\n{{brief}}",
            ),
            (
                "Review the code and emit findings.",
                None,
                false,
                "Review the code and emit findings.",
            ),
            (
                "Verify round {{iteration}} in {{workdir}}",
                Some("prompt"),
                false,
                "Verify round {{iteration}} in {{workdir}}\n\n{{prompt}}",
            ),
            (
                "Handle {{prompt}} cleanly",
                Some("prompt"),
                true,
                "Handle {{prompt}} cleanly",
            ),
            ("Implement {{ brief }}", None, true, "Implement {{ brief }}"),
            (
                "Audit {{requirement}} now",
                Some("prompt"),
                false,
                "Audit {{requirement}} now",
            ),
            ("Summarize {{topic}}", None, true, "Summarize {{topic}}"),
            (
                "Inspect {{workspace}}",
                None,
                true,
                "Inspect {{workspace}}\n\n{{brief}}",
            ),
            (
                "Inspect {{workspace}}",
                None,
                false,
                "Inspect {{workspace}}",
            ),
        ];

        for &(raw, incoming_text_port, has_brief, expected) in cases {
            assert_eq!(
                ensure_prompt_input_placeholder(raw, &inputs, incoming_text_port, has_brief),
                expected,
                "case raw={raw:?} edge={incoming_text_port:?} brief={has_brief}"
            );
        }
    }

    /// Start, a text input ("Ship it") as a session's step stands in for an earlier output, an
    /// architect, a checker whose prompt port the edges named by their source feed, and a text
    /// input the author placed ("Launch value").
    fn handoff_graph(sources: &[&str]) -> FlowGraph {
        let mk = |id: &str, kind: NodeKind| {
            let (inputs, outputs) = default_ports_for_kind(&kind);
            let (id, label) = (NodeId::from(id), id.to_owned());
            let position = NodePosition::default();
            FlowNode {
                id,
                label,
                position,
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }
        };
        let agent = || NodeKind::Agent {
            agent_id: None,
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        let text = FlowValue::Text("Ship it".to_owned());
        let launch = FlowValue::Text("Launch value".to_owned());
        let edges = (sources.iter())
            .map(|src| FlowEdge {
                id: format!("e_{src}"),
                source_node: NodeId::from(*src),
                source_port: PortId::from("out"),
                target_node: NodeId::from("check"),
                target_port: PortId::from(ports::HARNESS_IN_PROMPT),
                kind: EdgeKind::Forward,
                interaction: None,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            })
            .collect();
        FlowGraph {
            id: FlowId::from("flw_handoff"),
            name: "Handoff".to_owned(),
            description: String::new(),
            nodes: vec![
                mk("start", NodeKind::Start {}),
                mk("input", NodeKind::Input { value: text }),
                mk("arch", agent()),
                mk("check", agent()),
                FlowNode {
                    ui_meta: Some(FlowNodeUiMeta {
                        input_media_kind: Some(flow_contracts::FlowInputMediaKind::Text),
                        ..FlowNodeUiMeta::default()
                    }),
                    ..mk("authored", NodeKind::Input { value: launch })
                },
            ],
            edges,
            ui_meta: None,
        }
    }

    #[test]
    fn a_text_handed_on_a_port_reaches_a_prompt_that_names_the_brief_and_never_twice() {
        let slot = "Check it. {{brief}}\n\n{{prompt}}";
        let cases: &[(&str, &[&str], Option<&str>, &str)] = &[
            ("Check it. {{brief}}", &["arch"], Some("Ship it"), slot),
            (
                "Audit {{ requirement }}",
                &["start", "arch"],
                Some("Ship it"),
                "Audit {{ requirement }}",
            ),
            (
                "Check {{prompt}}, {{brief}}",
                &["arch"],
                Some("Ship it"),
                "Check {{prompt}}, {{brief}}",
            ),
            (
                "Check it. {{brief}}",
                &["arch"],
                None,
                "Check it. {{brief}}",
            ),
            (
                "Check it. {{brief}}",
                &["input"],
                Some("Ship it"),
                "Check it. {{brief}}",
            ),
            (
                "Check it. {{brief}}",
                &["start"],
                Some("Ship it"),
                "Check it. {{brief}}",
            ),
            ("Check it. {{brief}}", &["input"], Some("Other"), slot),
            (
                "Check it. {{brief}}",
                &["arch", "input"],
                Some("Ship it"),
                "Check it. {{brief}}",
            ),
            (
                "Check it. {{brief}}",
                &["input", "arch"],
                Some("Ship it"),
                slot,
            ),
            (
                "Check it. {{brief}}",
                &["arch", "start"],
                Some("Ship it"),
                "Check it. {{brief}}",
            ),
            (
                "Check it. {{brief}}",
                &["authored"],
                Some("Other"),
                "Check it. {{brief}}",
            ),
            ("", &["arch"], Some("Ship it"), ""),
            (
                "Check it. {{brief}}",
                &[],
                Some("Ship it"),
                "Check it. {{brief}}",
            ),
        ];
        for &(raw, sources, brief, expected) in cases {
            let graph = handoff_graph(sources);
            let statics = brief.map(|b| BTreeMap::from([("brief".to_owned(), b.to_owned())]));
            let vars = statics.clone().unwrap_or_default();
            let got = with_handed_text_slot(&graph, &graph.nodes[3], raw, &vars);
            assert_eq!(
                got, expected,
                "case {raw:?} from {sources:?} brief={brief:?}"
            );
            // What the CLI is given holds the brief and the handed text at most once each.
            let handed = (sources.last()).map_or_default(|src| match *src {
                "arch" => "ARCH-1",
                "authored" => "Launch value",
                "start" => "start",
                _ => "Ship it",
            });
            let inputs = (!sources.is_empty()).then(|| {
                (
                    PortId::from(ports::HARNESS_IN_PROMPT),
                    FlowValue::Text(handed.into()),
                )
            });
            let inputs: BTreeMap<_, _> = inputs.into_iter().collect();
            let vars = crate::project_rules::node_prompt_variables(statics.as_ref(), &inputs);
            let shown = crate::project_rules::render_node_prompt(&got, &vars);
            for text in ["Ship it", "ARCH-1", "Other", "Launch value"] {
                assert!(shown.matches(text).count() <= 1, "{text} twice: {shown:?}");
            }
            assert_eq!(
                shown.contains("ARCH-1"),
                sources.last() == Some(&"arch"),
                "{shown:?}"
            );
            assert!(!shown.contains("start"), "{shown:?}");
        }
    }

    #[test]
    fn a_skip_on_the_handed_port_leaves_nothing_in_the_prompt() {
        let statics = BTreeMap::from([("brief".to_owned(), "Ship it".to_owned())]);
        let inputs = BTreeMap::from([(PortId::from(ports::HARNESS_IN_PROMPT), FlowValue::Skip)]);
        let vars = crate::project_rules::node_prompt_variables(Some(&statics), &inputs);
        for (template, expected) in [
            ("Check it. {{brief}}\n\n{{prompt}}", "Check it. Ship it"),
            (
                "{{prompt}}\r\n\r\n  Check it. {{brief}}  ",
                "  Check it. Ship it  ",
            ),
        ] {
            let shown = crate::project_rules::render_node_prompt(template, &vars);
            assert_eq!(shown, expected);
        }
    }

    #[test]
    fn a_value_a_loop_hands_back_gets_one_slot_shown_only_from_round_two() {
        let slot = "Check it. {{brief}}{{handed_back.feedback}}";
        let fwd = EdgeKind::Forward;
        let (feedback, prompt) = (ports::HARNESS_IN_FEEDBACK, ports::HARNESS_IN_PROMPT);
        let text_slot = "Check it. {{brief}}\n\n{{prompt}}";
        type Edge<'a> = (&'a str, &'a str, &'a str, EdgeKind);
        // Template, edges, whether the binder's pass knows the brief, prompt after both passes.
        let cases: &[(&str, &[Edge], bool, &str)] = &[
            // An Any port the loop's continue output feeds, also after a route into it.
            (
                "Check it. {{brief}}",
                &[
                    ("arch", "out", feedback, fwd),
                    ("rounds", ports::LOOP_CONTINUE, feedback, fwd),
                ],
                true,
                slot,
            ),
            // A Text port the loop feeds is as before: one slot from the text rule, also when
            // only the session's pass knows the brief.
            (
                "Check it. {{brief}}",
                &[("rounds", ports::LOOP_CONTINUE, prompt, fwd)],
                true,
                text_slot,
            ),
            (
                "Check it. {{brief}}",
                &[("rounds", ports::LOOP_CONTINUE, prompt, fwd)],
                false,
                text_slot,
            ),
            (
                "Fix [{{ feedback }}]",
                &[("rounds", ports::LOOP_CONTINUE, feedback, fwd)],
                true,
                "Fix [{{ feedback }}]",
            ),
            // No loop hands anything back on the port.
            (
                "Check it. {{brief}}",
                &[
                    ("arch", "out", feedback, fwd),
                    ("rounds", ports::LOOP_EXIT, feedback, fwd),
                ],
                true,
                "Check it. {{brief}}",
            ),
            (
                "",
                &[("rounds", ports::LOOP_CONTINUE, feedback, fwd)],
                true,
                "",
            ),
        ];
        let mut graph = handoff_graph(&[]);
        let policy = LoopPolicy {
            max_iterations: nz(3),
            max_duration_ms: None,
            max_loop_tokens: None,
            max_run_tokens: None,
            break_on_quota_warning: false,
            until_data: Vec::new(),
            exit_when: None,
        };
        let kind = NodeKind::LoopController { policy };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        graph.nodes.push(FlowNode {
            id: NodeId::from("rounds"),
            label: "rounds".to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        });
        for &(raw, edges, knows_brief, expected) in cases {
            graph.edges = (edges.iter().enumerate())
                .map(|(i, (src, src_port, port, kind))| FlowEdge {
                    id: format!("e{i}"),
                    source_node: NodeId::from(*src),
                    source_port: PortId::from(*src_port),
                    target_node: NodeId::from("check"),
                    target_port: PortId::from(*port),
                    kind: *kind,
                    interaction: None,
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                })
                .collect();
            let check = &graph.nodes[3];
            let mut vars = BTreeMap::new();
            if knows_brief {
                vars.insert("brief".to_owned(), "Ship it".to_owned());
            }
            let text = with_handed_text_slot(&graph, check, raw, &vars);
            let bound = with_handed_back_slots(&graph, check, &text, &mut vars);
            // The session's pass, with its brief, then once more: nothing more.
            vars.insert("brief".to_owned(), "Ship it".to_owned());
            let mut got = bound;
            for _ in 0..2 {
                let text = with_handed_text_slot(&graph, check, &got, &vars);
                got = with_handed_back_slots(&graph, check, &text, &mut vars);
                assert_eq!(got, expected, "case {raw:?} {edges:?} brief={knows_brief}");
            }
            assert_eq!(vars.contains_key("handed_back.feedback"), got == slot);
            // Round 1 of a Text port shows the loop's start value, as before.
            if got == text_slot {
                let port = PortId::from(prompt);
                let inputs = BTreeMap::from([(port, FlowValue::Text("Plan".into()))]);
                let mut shown = crate::project_rules::node_prompt_variables(Some(&vars), &inputs);
                shown.insert("iteration", "1".to_owned());
                let shown = crate::project_rules::render_node_prompt(&got, &shown);
                assert_eq!(shown, "Check it. Ship it\n\nPlan");
            }
        }

        // Round 1 holds the loop's start value: no heading and no empty line. From round 2 the
        // value follows under its heading, a text as it is and anything else as compact JSON.
        let statics = BTreeMap::from([
            ("brief".to_owned(), "Ship it".to_owned()),
            ("handed_back.feedback".to_owned(), String::new()),
        ]);
        let heading = "Check it. Ship it\n\n## What the check of the last round found\n";
        let json = serde_json::json!({"approved": false, "finding": "No test."});
        for (round, value, expected) in [
            (
                "1",
                Some(FlowValue::Text("Plan".into())),
                "Check it. Ship it".to_owned(),
            ),
            ("2", None, "Check it. Ship it".to_owned()),
            ("2", Some(FlowValue::Skip), "Check it. Ship it".to_owned()),
            (
                "2",
                Some(FlowValue::Text(" rejected\nNo test.\n".into())),
                format!("{heading}rejected\nNo test."),
            ),
            (
                "3",
                Some(FlowValue::Json(json)),
                format!("{heading}{{\"approved\":false,\"finding\":\"No test.\"}}"),
            ),
        ] {
            let port = PortId::from(ports::HARNESS_IN_FEEDBACK);
            let inputs: BTreeMap<_, _> = value.clone().map(|v| (port, v)).into_iter().collect();
            let mut vars = crate::project_rules::node_prompt_variables(Some(&statics), &inputs);
            vars.insert("iteration", round.to_owned());
            let shown = crate::project_rules::render_node_prompt(slot, &vars);
            assert_eq!(shown, expected, "round {round} {value:?}");
        }
    }

    /// A port the prompt names but no value reaches (its feeder off) shows nothing; a text
    /// handed on it at run time shows as before.
    #[test]
    fn a_named_port_no_value_reaches_puts_nothing_in_the_prompt() {
        let kind = NodeKind::Agent {
            agent_id: Some(AgentId::new("agt_qa")),
            overrides: None,
            output_globs: Vec::new(),
            required_output: None,
        };
        let (inputs, outputs) = default_ports_for_kind(&kind);
        let node = FlowNode {
            id: NodeId::from("check"),
            label: "check".to_owned(),
            position: NodePosition::default(),
            kind,
            inputs,
            outputs,
            ui_meta: None,
        };
        let template = "Check it.\n\n{{prompt}}\n\n{{feedback}}";
        let mut vars = BTreeMap::new();
        with_empty_port_slots(&node, template, &mut vars);
        assert_eq!(
            vars,
            BTreeMap::from([("feedback".to_owned(), String::new())])
        );
        let text = |s: &str| FlowValue::Text(s.to_owned());
        let report = (PortId::from(ports::HARNESS_IN_PROMPT), text("Report"));
        let findings = (PortId::from(ports::HARNESS_IN_FEEDBACK), text("Findings"));
        for (inputs, want) in [
            (vec![report.clone()], "Check it.\n\nReport"),
            (vec![report, findings], "Check it.\n\nReport\n\nFindings"),
        ] {
            let inputs: BTreeMap<PortId, FlowValue> = inputs.into_iter().collect();
            let shown = crate::project_rules::node_prompt_variables(Some(&vars), &inputs);
            assert_eq!(
                crate::project_rules::render_node_prompt(template, &shown),
                want
            );
        }
    }

    #[test]
    fn incoming_text_port_skips_start_edges_and_falls_back_to_brief_or_nothing() {
        let profile = base_profile("agt_pm", "FakeCli");
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let registry = FakeRegistry(Some(Arc::new(FakeHarness)));
        let binaries = BTreeMap::from([(
            HarnessId::new("FakeCli"),
            PathBuf::from("/opt/bin/fake-cli"),
        )]);

        let mk_node = |id: &str, kind: NodeKind| {
            let (inputs, outputs) = default_ports_for_kind(&kind);
            FlowNode {
                id: NodeId::from(id),
                label: id.to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }
        };
        let nodes = vec![
            mk_node("node-start", NodeKind::Start {}),
            mk_node(
                "input-text",
                NodeKind::Input {
                    value: FlowValue::Text("Upstream prompt".to_owned()),
                },
            ),
            mk_node(
                "agent-pm",
                NodeKind::Agent {
                    agent_id: Some(AgentId::new("agt_pm")),
                    overrides: Some(AgentOverride {
                        main_prompt: Some("Break direction into asset cards.".to_owned()),
                        ..AgentOverride::default()
                    }),
                    output_globs: Vec::new(),
                    required_output: None,
                },
            ),
        ];
        let mk_edge = |id: &str, src: &str, src_port: &str| FlowEdge {
            id: id.to_owned(),
            source_node: NodeId::from(src),
            source_port: PortId::from(src_port),
            target_node: NodeId::from("agent-pm"),
            target_port: PortId::from("prompt"),
            kind: EdgeKind::Forward,
            interaction: None,
            when: None,
            is_default: None,
            fan_out: None,
            handoff_mode: None,
        };
        let start_edge = mk_edge("e_start_pm", "node-start", ports::START_OUT);
        let input_edge = mk_edge("e_text_pm", "input-text", "out");

        struct Case<'a> {
            label: &'a str,
            edges: Vec<FlowEdge>,
            brief: Option<&'a str>,
            expected_port: Option<&'a str>,
            expected_prompt: &'a str,
        }

        let cases = [
            Case {
                label: "start-only with brief",
                edges: vec![start_edge.clone()],
                brief: Some("Hero banner"),
                expected_port: None,
                expected_prompt: "Break direction into asset cards.\n\n{{brief}}",
            },
            Case {
                label: "start-only without brief",
                edges: vec![start_edge.clone()],
                brief: None,
                expected_port: None,
                expected_prompt: "Break direction into asset cards.",
            },
            Case {
                label: "start plus real text input",
                edges: vec![start_edge, input_edge.clone()],
                brief: Some("Hero banner"),
                expected_port: Some("prompt"),
                expected_prompt: "Break direction into asset cards.\n\n{{prompt}}",
            },
            Case {
                label: "real text input without brief",
                edges: vec![input_edge],
                brief: None,
                expected_port: Some("prompt"),
                expected_prompt: "Break direction into asset cards.\n\n{{prompt}}",
            },
        ];

        for Case {
            label,
            edges,
            brief,
            expected_port,
            expected_prompt,
        } in cases
        {
            let graph = FlowGraph {
                id: FlowId::from("flw_start_edge"),
                name: "Start Edge".to_owned(),
                description: String::new(),
                nodes: nodes.clone(),
                edges,
                ui_meta: None,
            };
            assert_eq!(
                incoming_text_port(&graph, &graph.nodes[2]),
                expected_port,
                "case {label}"
            );
            let static_vars =
                brief.map_or_default(|b| BTreeMap::from([("brief".to_owned(), b.to_owned())]));
            let Ok(bound) =
                bind_agent_nodes(&graph, &agents, &registry, &binaries, None, &static_vars)
            else {
                panic!("expected successful bind for case {label}");
            };
            assert!(
                matches!(
                    &bound.nodes[2].kind,
                    NodeKind::Harness { prompt_template, static_vars: Some(sv), .. }
                        if prompt_template == expected_prompt
                            && sv.get("brief").map(String::as_str) == brief
                ),
                "case {label}"
            );
        }
    }

    #[test]
    fn a_sub_agent_switch_reaches_the_request_and_a_cli_without_one_is_asked_nothing() {
        let profile = base_profile("agt_1", "FakeCli");
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let binaries = BTreeMap::from([(HarnessId::new("FakeCli"), PathBuf::from("/opt/fake"))]);
        let switch_of = |harness: Arc<dyn CliHarnessBackend>, setting: Option<bool>| {
            let registry = FakeRegistry(Some(harness));
            let kind = NodeKind::Agent {
                agent_id: Some(AgentId::new("agt_1")),
                overrides: Some(AgentOverride {
                    sub_agents: setting,
                    ..AgentOverride::default()
                }),
                output_globs: Vec::new(),
                required_output: None,
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            let node = FlowNode {
                id: NodeId::from("n_agent"),
                label: "Agent".to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            };
            let graph = FlowGraph {
                id: FlowId::from("flw_switch"),
                name: "Switch".to_owned(),
                description: String::new(),
                nodes: vec![node],
                edges: Vec::new(),
                ui_meta: None,
            };
            let vars = BTreeMap::new();
            let bound = bind_agent_nodes(&graph, &agents, &registry, &binaries, None, &vars);
            match bound.as_ref().map(|g| g.nodes.first().map(|n| &n.kind)) {
                Ok(Some(NodeKind::Harness { env, .. })) => env
                    .as_ref()
                    .and_then(|e| e.set.get("FAKE_SUB_AGENTS"))
                    .cloned(),
                other => panic!("expected one bound node, got {other:?}"),
            }
        };
        // The layers' value reaches a CLI that offers the switch; one that offers none is asked
        // nothing, whatever the layers say.
        for setting in [Some(false), Some(true), None] {
            let want = setting.map(|on| on.to_string());
            assert_eq!(switch_of(Arc::new(FakeHarness), setting), want);
            assert_eq!(switch_of(Arc::new(NoSwitch), setting), None);
            assert_eq!(invocation_sub_agents(setting, false), None);
        }
    }

    #[test]
    fn the_multi_agent_line_is_for_a_work_run_with_a_way_turned_on_and_sub_agents_not_off() {
        use InvocationKind::{Consult, Work};
        let cases = [
            // (layers' Multi-agent, layers' sub-agents, kind, the CLI has a way) -> the line
            ((Some(true), None, Work, true), true),
            ((Some(true), Some(true), Work, true), true),
            // A Codex node (no sub-agent switch to offer) whose sub-agents are off: off wins,
            // though the CLI is asked nothing about them.
            ((Some(true), Some(false), Work, true), false),
            ((None, None, Work, true), false),
            ((Some(false), Some(true), Work, true), false),
            ((Some(true), None, Consult, true), false),
            ((Some(true), None, Work, false), false),
        ];
        for ((multi, sub, kind, way), want) in cases {
            let got = invocation_multi_agent(multi, sub, kind, way);
            assert_eq!(got, want, "{multi:?} {sub:?} {kind:?} {way}");
        }
        // What the request carries for the sub-agents does not decide it: Codex's off is
        // forgotten there.
        assert_eq!(invocation_sub_agents(Some(false), false), None);
    }

    #[test]
    fn the_multi_agent_switch_reaches_workers_only_never_a_gate_or_a_checker() {
        use FlowGateRole::{AutoDecision, HumanReview, LoopRouter};
        let cases = [
            // (gate role, declared output kind) -> the switch reaches it
            ((None, None), true),
            ((None, Some(OutputKind::Code)), true),
            ((None, Some(OutputKind::Any)), true),
            ((None, Some(OutputKind::Cards)), true),
            // A checker: it judges the work of others.
            ((None, Some(OutputKind::Verdict)), false),
            // A gate decider, whatever it hands in.
            ((Some(AutoDecision), Some(OutputKind::Verdict)), false),
            ((Some(LoopRouter), Some(OutputKind::Text)), false),
            ((Some(HumanReview), None), false),
        ];
        for ((role, kind), want) in cases {
            assert_eq!(multi_agent_reaches(role, kind), want, "{role:?} {kind:?}");
        }
    }

    #[test]
    fn bind_agent_nodes_binds_with_overrides_carries_static_vars_and_rejects_raw_harness() {
        let mut profile = base_profile("agt_1", "FakeCli");
        if let AgentRuntimeConfig::CliHarness { system_prompt, .. } = &mut profile.runtime {
            *system_prompt = "Base system for {{project.name}}".to_owned();
        }
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let registry = FakeRegistry(Some(Arc::new(FakeHarness)));
        let binaries = BTreeMap::from([(
            HarnessId::new("FakeCli"),
            PathBuf::from("/opt/bin/fake-cli"),
        )]);

        let agent_kind = NodeKind::Agent {
            agent_id: Some(AgentId::new("agt_1")),
            overrides: Some(AgentOverride {
                model: Some("step-model".to_owned()),
                main_prompt: Some(
                    "Verify {{project.name}} ({{project.root_path}}) round {{iteration}} in {{workdir}}"
                        .to_owned(),
                ),
                ..AgentOverride::default()
            }),
            output_globs: vec!["out/*.json".to_owned()],
            required_output: None,
        };
        let (a_in, a_out) = default_ports_for_kind(&agent_kind);
        let agent_node = FlowNode {
            id: NodeId::from("n_agent"),
            label: "Step Agent".to_owned(),
            position: NodePosition::default(),
            kind: agent_kind,
            inputs: a_in,
            outputs: a_out,
            ui_meta: None,
        };

        let graph = FlowGraph {
            id: FlowId::from("flw_bind"),
            name: "Bind".to_owned(),
            description: String::new(),
            nodes: vec![agent_node.clone()],
            edges: Vec::new(),
            ui_meta: None,
        };

        let static_vars = BTreeMap::from([
            ("project.name".to_owned(), "Apollo".to_owned()),
            ("project.root_path".to_owned(), "/ws/apollo".to_owned()),
        ]);
        let Ok(bound) = bind_agent_nodes(
            &graph,
            &agents,
            &registry,
            &binaries,
            Some("Project rules for {{project.name}}"),
            &static_vars,
        ) else {
            panic!("expected successful bind");
        };

        match &bound.nodes[0].kind {
            NodeKind::Harness {
                cli_bin,
                args_template,
                prompt_template,
                output_globs,
                agent_id,
                harness_id,
                env,
                scratch_files,
                stdin,
                static_vars: bound_static_vars,
            } => {
                assert_eq!(agent_id.as_ref(), Some(&AgentId::new("agt_1")));
                assert_eq!(cli_bin, "/opt/bin/fake-cli");
                assert_eq!(
                    args_template,
                    &vec![
                        "--model".to_owned(),
                        "step-model".to_owned(),
                        "--sys".to_owned(),
                        "Base system for {{project.name}}\n\nProject rules for {{project.name}}"
                            .to_owned(),
                        "--prompt".to_owned(),
                        "{{prompt}}".to_owned(),
                    ]
                );
                assert_eq!(
                    prompt_template,
                    "Verify {{project.name}} ({{project.root_path}}) round {{iteration}} in {{workdir}}"
                );
                assert_eq!(output_globs, &vec!["out/*.json".to_owned()]);
                assert_eq!(harness_id.as_ref(), Some(&HarnessId::new("FakeCli")));
                assert_eq!(
                    env.as_ref()
                        .and_then(|e| e.set.get("FAKE_MODE"))
                        .map(String::as_str),
                    Some("headless")
                );
                assert_eq!(
                    scratch_files
                        .as_ref()
                        .and_then(|s| s.first())
                        .map(|f| f.contents.as_str()),
                    Some("task={{prompt}}")
                );
                assert_eq!(stdin.as_deref(), Some("stdin:{{prompt}}"));
                assert_eq!(
                    bound_static_vars.as_ref(),
                    Some(&BTreeMap::from([
                        ("max_iterations".to_owned(), String::new()),
                        ("project.name".to_owned(), "Apollo".to_owned()),
                        ("project.root_path".to_owned(), "/ws/apollo".to_owned()),
                    ]))
                );
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Agent { .. }
            | NodeKind::Code { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. }
            | NodeKind::SubFlow { .. } => panic!("expected bound Harness kind"),
        }

        // Passing a raw Harness node into bind_agent_nodes fails with RawCommandNode.
        let raw_harness_kind = NodeKind::Harness {
            cli_bin: "/bin/already-bound".to_owned(),
            args_template: vec!["--ok".to_owned()],
            prompt_template: "keep".to_owned(),
            output_globs: Vec::new(),
            agent_id: None,
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };
        let (h_in, h_out) = default_ports_for_kind(&raw_harness_kind);
        let graph_with_raw = FlowGraph {
            id: FlowId::from("flw_bind_raw"),
            name: "Bind Raw".to_owned(),
            description: String::new(),
            nodes: vec![
                agent_node,
                FlowNode {
                    id: NodeId::from("n_raw"),
                    label: "Raw Command".to_owned(),
                    position: NodePosition::default(),
                    kind: raw_harness_kind,
                    inputs: h_in,
                    outputs: h_out,
                    ui_meta: None,
                },
            ],
            edges: Vec::new(),
            ui_meta: None,
        };
        assert_eq!(
            bind_agent_nodes(
                &graph_with_raw,
                &agents,
                &registry,
                &binaries,
                None,
                &static_vars
            ),
            Err(vec![ValidationError::RawCommandNode {
                node_id: NodeId::from("n_raw"),
            }])
        );
    }

    #[test]
    fn bind_agent_nodes_renders_max_iterations_from_own_enclosing_loop_including_nested_loops() {
        let mut profile = base_profile("agt_qa", "FakeCli");
        if let AgentRuntimeConfig::CliHarness { main_prompt, .. } = &mut profile.runtime {
            *main_prompt = "Audit {{iteration}} of {{max_iterations}}: {{brief}}".to_owned();
        }
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let registry = FakeRegistry(Some(Arc::new(FakeHarness)));
        let binaries = BTreeMap::from([(
            HarnessId::new("FakeCli"),
            PathBuf::from("/opt/bin/fake-cli"),
        )]);

        let mk_loop = |id: &str, max_iter: u32, parent: Option<&str>, members: &[&str]| {
            let kind = NodeKind::LoopController {
                policy: LoopPolicy {
                    max_iterations: nz(max_iter),
                    max_duration_ms: None,
                    max_loop_tokens: None,
                    max_run_tokens: None,
                    break_on_quota_warning: true,
                    until_data: Vec::new(),
                    exit_when: None,
                },
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            FlowNode {
                id: NodeId::from(id),
                label: id.to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: Some(FlowNodeUiMeta {
                    parent_loop_id: parent.map(NodeId::from),
                    loop_member_ids: Some(members.iter().map(|m| NodeId::from(*m)).collect()),
                    ..FlowNodeUiMeta::default()
                }),
            }
        };
        let mk_agent = |id: &str, parent: Option<&str>| {
            let kind = NodeKind::Agent {
                agent_id: Some(AgentId::new("agt_qa")),
                overrides: None,
                output_globs: Vec::new(),
                required_output: None,
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            FlowNode {
                id: NodeId::from(id),
                label: id.to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: parent.map(|p| FlowNodeUiMeta {
                    parent_loop_id: Some(NodeId::from(p)),
                    ..FlowNodeUiMeta::default()
                }),
            }
        };

        // Inner loop precedes outer loop in node order, and outer loop also lists `qa_inner`:
        // `qa_inner`'s own `parent_loop_id` must win over the outer loop's membership list;
        // `qa_member_only` has no `parent_loop_id` and falls back to `loop_member_ids`;
        // `qa_outside` is outside all loops even though reachable via forward edges.
        let graph = FlowGraph {
            id: FlowId::from("flw_loop_max"),
            name: "Loop Max".to_owned(),
            description: String::new(),
            nodes: vec![
                mk_loop("inner_loop", 2, Some("outer_loop"), &["qa_inner"]),
                mk_loop(
                    "outer_loop",
                    5,
                    None,
                    &["inner_loop", "qa_inner", "qa_member_only"],
                ),
                mk_agent("qa_inner", Some("inner_loop")),
                mk_agent("qa_member_only", None),
                mk_agent("qa_outside", None),
            ],
            edges: vec![
                FlowEdge {
                    id: "e_outer_continue".to_owned(),
                    source_node: NodeId::from("outer_loop"),
                    source_port: PortId::from(ports::LOOP_CONTINUE),
                    target_node: NodeId::from("qa_member_only"),
                    target_port: PortId::from("feedback"),
                    kind: EdgeKind::Forward,
                    interaction: None,
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
                FlowEdge {
                    id: "e_after_loop".to_owned(),
                    source_node: NodeId::from("qa_member_only"),
                    source_port: PortId::from("result"),
                    target_node: NodeId::from("qa_outside"),
                    target_port: PortId::from("feedback"),
                    kind: EdgeKind::Forward,
                    interaction: None,
                    when: None,
                    is_default: None,
                    fan_out: None,
                    handoff_mode: None,
                },
            ],
            ui_meta: None,
        };
        let static_vars = BTreeMap::from([("brief".to_owned(), "Ship safely".to_owned())]);
        let Ok(bound) = bind_agent_nodes(&graph, &agents, &registry, &binaries, None, &static_vars)
        else {
            panic!("expected successful bind");
        };
        // The member the outer loop's continue output feeds gets the slot for what it hands back.
        let audit = "Audit {{iteration}} of {{max_iterations}}: {{brief}}";
        let handed = format!("{audit}{{{{handed_back.feedback}}}}");
        let expected = [(2, "2", audit), (3, "5", handed.as_str()), (4, "", audit)];
        for (idx, want_max, want_prompt) in expected {
            assert!(
                matches!(
                    &bound.nodes[idx].kind,
                    NodeKind::Harness {
                        prompt_template,
                        static_vars: Some(sv),
                        ..
                    } if prompt_template == want_prompt
                        && sv.get("max_iterations").map(String::as_str) == Some(want_max)
                        && sv.get("brief").map(String::as_str) == Some("Ship safely")
                ),
                "node[{idx}] expected max_iterations={want_max:?}"
            );
        }
    }

    #[test]
    fn bind_agent_nodes_collects_all_errors_across_nodes() {
        let uninstalled = base_profile("agt_uninstalled", "FakeCli");
        let unknown_harness = base_profile("agt_bad_harness", "GhostHarness");
        let mut custom_prog = base_profile("agt_custom", "FakeCli");
        custom_prog.runtime = AgentRuntimeConfig::CustomProgram {
            source_path: PathBuf::from("worker.py"),
            approved_hash: None,
            recognized_framework: None,
            enabled: true,
            library_item_id: None,
            entry_rel_path: None,
            declared_env_names: None,
            declared_timeout_secs: None,
            model_hint: None,
            declaration_hash: None,
            declared_inputs: None,
            declared_outputs: None,
        };

        let agents = BTreeMap::from([
            (uninstalled.id.clone(), uninstalled),
            (unknown_harness.id.clone(), unknown_harness),
            (custom_prog.id.clone(), custom_prog),
        ]);
        let registry = FakeRegistry(Some(Arc::new(FakeHarness)));
        let binaries = BTreeMap::new();

        let mk_node = |id: &str, agent_id: Option<&str>| {
            let kind = NodeKind::Agent {
                agent_id: agent_id.map(AgentId::new),
                overrides: None,
                output_globs: Vec::new(),
                required_output: None,
            };
            let (inputs, outputs) = default_ports_for_kind(&kind);
            FlowNode {
                id: NodeId::from(id),
                label: id.to_owned(),
                position: NodePosition::default(),
                kind,
                inputs,
                outputs,
                ui_meta: None,
            }
        };

        let graph = FlowGraph {
            id: FlowId::from("flw_errs"),
            name: "Errors".to_owned(),
            description: String::new(),
            nodes: vec![
                mk_node("n_unchosen", None),
                mk_node("n_missing", Some("agt_missing")),
                mk_node("n_uninstalled", Some("agt_uninstalled")),
                mk_node("n_unknown_harness", Some("agt_bad_harness")),
                mk_node("n_custom", Some("agt_custom")),
            ],
            edges: Vec::new(),
            ui_meta: None,
        };

        let Err(errors) = bind_agent_nodes(
            &graph,
            &agents,
            &registry,
            &binaries,
            None,
            &BTreeMap::new(),
        ) else {
            panic!("expected collected validation errors");
        };
        assert_eq!(errors.len(), 5);
        assert_eq!(
            errors[0],
            ValidationError::AgentNotChosen {
                node_id: NodeId::from("n_unchosen"),
            }
        );
        assert_eq!(
            errors[1],
            ValidationError::UnknownAgent {
                node_id: NodeId::from("n_missing"),
                agent_id: AgentId::new("agt_missing"),
            }
        );
        assert_eq!(
            errors[2],
            ValidationError::AgentNotRunnable {
                node_id: NodeId::from("n_uninstalled"),
                agent_id: AgentId::new("agt_uninstalled"),
                reason: AgentNotRunnableReason::HarnessNotInstalled {
                    harness_id: HarnessId::new("FakeCli"),
                },
            }
        );
        assert_eq!(
            errors[3],
            ValidationError::AgentNotRunnable {
                node_id: NodeId::from("n_unknown_harness"),
                agent_id: AgentId::new("agt_bad_harness"),
                reason: AgentNotRunnableReason::UnknownHarness {
                    harness_id: HarnessId::new("GhostHarness"),
                },
            }
        );
        assert_eq!(
            errors[4],
            ValidationError::AgentNotRunnable {
                node_id: NodeId::from("n_custom"),
                agent_id: AgentId::new("agt_custom"),
                reason: AgentNotRunnableReason::CustomProgram,
            }
        );
    }

    #[test]
    fn authored_graph_converts_every_legacy_harness_into_agent() {
        let bound_kind = NodeKind::Harness {
            cli_bin: "claude".to_owned(),
            args_template: vec!["--print".to_owned()],
            prompt_template: "old".to_owned(),
            output_globs: vec!["docs/*.md".to_owned()],
            agent_id: Some(AgentId::new("agt_starter_architect")),
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };
        let (in1, out1) = default_ports_for_kind(&bound_kind);
        let raw_kind = NodeKind::Harness {
            cli_bin: "fake-harness".to_owned(),
            args_template: vec!["--exec".to_owned()],
            prompt_template: "raw".to_owned(),
            output_globs: vec!["raw/*.out".to_owned()],
            agent_id: None,
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };
        let (in2, out2) = default_ports_for_kind(&raw_kind);
        let blank_kind = NodeKind::Harness {
            cli_bin: "   ".to_owned(),
            args_template: Vec::new(),
            prompt_template: String::new(),
            output_globs: vec!["draft/*.txt".to_owned()],
            agent_id: None,
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
            static_vars: None,
        };
        let (in3, out3) = default_ports_for_kind(&blank_kind);

        let graph = FlowGraph {
            id: FlowId::from("flw_legacy"),
            name: "Legacy".to_owned(),
            description: String::new(),
            nodes: vec![
                FlowNode {
                    id: NodeId::from("legacy_agent"),
                    label: "Architect".to_owned(),
                    position: NodePosition::default(),
                    kind: bound_kind,
                    inputs: in1,
                    outputs: out1,
                    ui_meta: None,
                },
                FlowNode {
                    id: NodeId::from("raw_cmd"),
                    label: "Raw".to_owned(),
                    position: NodePosition::default(),
                    kind: raw_kind,
                    inputs: in2,
                    outputs: out2,
                    ui_meta: None,
                },
                FlowNode {
                    id: NodeId::from("blank_legacy"),
                    label: "Blank Draft".to_owned(),
                    position: NodePosition::default(),
                    kind: blank_kind,
                    inputs: in3,
                    outputs: out3,
                    ui_meta: None,
                },
            ],
            edges: Vec::new(),
            ui_meta: None,
        };

        let migrated = authored_graph(graph);
        assert!(
            !migrated
                .nodes
                .iter()
                .any(|n| matches!(n.kind, NodeKind::Harness { .. }))
        );
        assert_eq!(
            migrated.nodes[0].kind,
            NodeKind::Agent {
                agent_id: Some(AgentId::new("agt_starter_architect")),
                overrides: None,
                output_globs: vec!["docs/*.md".to_owned()],
                required_output: None,
            }
        );
        assert_eq!(
            migrated.nodes[1].kind,
            NodeKind::Agent {
                agent_id: None,
                overrides: None,
                output_globs: vec!["raw/*.out".to_owned()],
                required_output: None,
            }
        );
        assert_eq!(
            migrated.nodes[2].kind,
            NodeKind::Agent {
                agent_id: None,
                overrides: None,
                output_globs: vec!["draft/*.txt".to_owned()],
                required_output: None,
            }
        );
    }

    #[test]
    fn authored_graph_from_json_loads_legacy_ui_meta_fields_and_converts_agent_id() {
        let legacy_json = serde_json::json!({
            "id": "flw_legacy_json",
            "name": "Legacy JSON",
            "description": "",
            "nodes": [
                {
                    "id": "legacy_node",
                    "label": "Old Architect",
                    "position": { "x": 100.0, "y": 100.0 },
                    "kind": {
                        "Harness": {
                            "cli_bin": "claude",
                            "args_template": ["--print"],
                            "prompt_template": "stale",
                            "output_globs": ["docs/*.md", "../escape.txt"]
                        }
                    },
                    "inputs": [],
                    "outputs": [],
                    "ui_meta": {
                        "turn_id": "turn_1",
                        "agent_id": "agt_starter_architect",
                        "agent_name": "Stale Architect",
                        "agent_role": "Stale Role",
                        "agent_output_kind": "Text"
                    }
                }
            ],
            "edges": []
        })
        .to_string();

        let Ok(migrated) = authored_graph_from_json(&legacy_json) else {
            panic!("expected legacy graph JSON to deserialize and migrate");
        };
        assert_eq!(migrated.nodes.len(), 1);
        assert_eq!(
            migrated.nodes[0].kind,
            NodeKind::Agent {
                agent_id: Some(AgentId::new("agt_starter_architect")),
                overrides: None,
                output_globs: vec!["docs/*.md".to_owned()],
                required_output: Some(OutputKind::Text),
            }
        );
        assert_eq!(
            migrated.nodes[0]
                .ui_meta
                .as_ref()
                .and_then(|m| m.turn_id.as_ref())
                .map(flow_contracts::StepId::as_str),
            Some("turn_1")
        );
    }
}
