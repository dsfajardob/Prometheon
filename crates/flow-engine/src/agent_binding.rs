//! Pure agent override resolution, authored-graph migration, and run-start agent binding
//! (decision D-051). Zero I/O.

use std::{collections::BTreeMap, path::PathBuf};

use flow_contracts::{
    AgentId, AgentInvocation, AgentNotRunnableReason, AgentOverride, AgentProfile,
    AgentRuntimeConfig, ContextMode, ConversationMode, FlowGraph, FlowNode, FlowNodeUiMeta,
    HarnessId, HarnessRegistry, NodeKind, OverrideLayer, PortDataType, PortSpec, ResolvedAgent,
    SettingOrigins, ToolPermissions, ValidationError,
};

use crate::project_rules::{render_static_vars, render_template_with_lookup};

/// Folds scoped [`AgentOverride`] layers over an [`AgentProfile`] into a [`ResolvedAgent`],
/// recording in [`SettingOrigins`] which [`OverrideLayer`] each field came from. Later layers win
/// field by field.
#[must_use]
pub fn resolve_agent(
    profile: &AgentProfile,
    layers: &[(OverrideLayer, &AgentOverride)],
) -> ResolvedAgent {
    let (harness_id, mut model, mut effort, mut system_prompt, mut main_prompt, mut tools) =
        match &profile.runtime {
            AgentRuntimeConfig::CliHarness {
                provider,
                model,
                effort,
                system_prompt,
                main_prompt,
                tools,
            } => (
                provider.clone(),
                (!model.trim().is_empty()).then(|| model.clone()),
                effort
                    .as_ref()
                    .filter(|e| !e.as_str().trim().is_empty())
                    .cloned(),
                system_prompt.clone(),
                main_prompt.clone(),
                tools.clone(),
            ),
            AgentRuntimeConfig::CustomProgram { .. } => (
                HarnessId::new(String::new()),
                None,
                None,
                String::new(),
                String::new(),
                ToolPermissions {
                    read: false,
                    edit: false,
                    shell: false,
                    web: false,
                    library_item_ids: Vec::new(),
                },
            ),
        };

    let mut budgets = profile.budgets.clone();
    let mut fallback_models = profile
        .ui_meta
        .as_ref()
        .map(|meta| meta.fallback_models.clone())
        .unwrap_or_default();
    let mut context_mode = ContextMode::default();
    let mut env_names = Vec::new();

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

    for (layer, ov) in layers {
        if let Some(m) = &ov.model {
            model = (!m.trim().is_empty()).then(|| m.clone());
            origins.model = *layer;
        }
        if let Some(e) = &ov.effort {
            effort = (!e.as_str().trim().is_empty()).then(|| e.clone());
            origins.effort = *layer;
        }
        if let Some(sp) = &ov.system_prompt {
            system_prompt.clone_from(sp);
            origins.system_prompt = *layer;
        }
        if let Some(mp) = &ov.main_prompt {
            main_prompt.clone_from(mp);
            origins.main_prompt = *layer;
        }
        if let Some(t) = &ov.tools {
            tools.clone_from(t);
            origins.tools = *layer;
        }
        if let Some(b) = &ov.budgets {
            budgets.clone_from(b);
            origins.budgets = *layer;
        }
        if let Some(fb) = &ov.fallback_models {
            fallback_models.clone_from(fb);
            origins.fallback_models = *layer;
        }
        if let Some(cm) = ov.context_mode {
            context_mode = cm;
            origins.context_mode = *layer;
        }
        if let Some(en) = &ov.env_names {
            env_names.clone_from(en);
            origins.env_names = *layer;
        }
    }

    ResolvedAgent {
        agent_id: profile.id.clone(),
        harness_id,
        name: profile.name.clone(),
        model,
        effort,
        system_prompt,
        main_prompt,
        output_contract: profile.output_contract.clone(),
        tools,
        budgets,
        fallback_models,
        context_mode,
        env_names,
        origins,
    }
}

/// Ensures `main_prompt` delivers the step's text input: returns `"{{prompt}}"` when empty, keeps
/// `main_prompt` unchanged if it already names `"prompt"`, `"brief"`, `"requirement"`, or any of
/// the node's `PortDataType::Text` input ports, and otherwise appends a blank line and
/// `"{{prompt}}"`.
#[must_use]
pub fn ensure_prompt_input_placeholder(main_prompt: &str, inputs: &[PortSpec]) -> String {
    if main_prompt.trim().is_empty() {
        return "{{prompt}}".to_owned();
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
    } else {
        format!("{}\n\n{{{{prompt}}}}", main_prompt.trim_end())
    }
}

/// Pure run-start binder rewriting every [`NodeKind::Agent`] in `graph` into a bound
/// [`NodeKind::Harness`] via its [`HarnessRegistry`] class and detected binary path, rendering
/// `static_vars` (known at run start) into the resolved system and main prompts while leaving
/// runtime variables (`{{prompt}}`, `{{iteration}}`, `{{workdir}}`, etc.) unrendered for
/// per-execution expansion in `AgentExecutor`. Collects all validation errors across all nodes.
pub fn bind_agent_nodes(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    registry: &dyn HarnessRegistry,
    binaries: &BTreeMap<HarnessId, PathBuf>,
    system_prompt_prefix: Option<&str>,
    static_vars: &BTreeMap<String, String>,
) -> Result<FlowGraph, Vec<ValidationError>> {
    let mut errors = Vec::new();
    let mut bound_nodes = Vec::with_capacity(graph.nodes.len());
    let trimmed_prefix = system_prompt_prefix.map(str::trim).filter(|s| !s.is_empty());

    for node in &graph.nodes {
        match &node.kind {
            NodeKind::Agent {
                agent_id,
                overrides,
                output_globs,
            } => {
                let Some(chosen_id) = agent_id.as_ref().filter(|id| !id.as_str().trim().is_empty())
                else {
                    errors.push(ValidationError::AgentNotChosen {
                        node_id: node.id.clone(),
                    });
                    continue;
                };

                let Some(profile) = agents.get(chosen_id) else {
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

                let mut layers: Vec<(OverrideLayer, &AgentOverride)> = Vec::new();
                if let Some(node_ov) = overrides.as_ref() {
                    layers.push((OverrideLayer::FlowNode, node_ov));
                }
                let resolved = resolve_agent(profile, &layers);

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

                let trimmed_sys = resolved.system_prompt.trim();
                let combined_sys = match (trimmed_sys.is_empty(), trimmed_prefix) {
                    (true, Some(extra)) => extra.to_owned(),
                    (false, Some(extra)) => format!("{trimmed_sys}\n\n{extra}"),
                    (true, None) => String::new(),
                    (false, None) => resolved.system_prompt.clone(),
                };
                let effective_system_prompt = render_static_vars(&combined_sys, static_vars);

                let invocation = AgentInvocation {
                    model: resolved.model.clone(),
                    effort: resolved.effort.clone(),
                    system_prompt: effective_system_prompt,
                    prompt: "{{prompt}}".to_owned(),
                    conversation: ConversationMode::Fresh,
                    permissions: resolved.tools.clone(),
                    working_dir: PathBuf::new(),
                    extra_dirs: Vec::new(),
                    mcp_servers: Vec::new(),
                    scratch_dir: PathBuf::new(),
                };
                let cmd = harness.build_invocation(&invocation);

                let prompt_with_input =
                    ensure_prompt_input_placeholder(&resolved.main_prompt, &node.inputs);
                let prompt_template = render_static_vars(&prompt_with_input, static_vars);

                let env = (!cmd.env.set.is_empty() || !cmd.env.remove.is_empty()).then_some(cmd.env);
                let scratch_files =
                    (!cmd.scratch_files.is_empty()).then_some(cmd.scratch_files);

                let mut bound_node: FlowNode = node.clone();
                bound_node
                    .ui_meta
                    .get_or_insert_with(FlowNodeUiMeta::default)
                    .agent_id = Some(chosen_id.clone());
                bound_node.kind = NodeKind::Harness {
                    cli_bin: binary_path.to_string_lossy().into_owned(),
                    args_template: cmd.args,
                    prompt_template,
                    output_globs: output_globs.clone(),
                    harness_id: Some(resolved.harness_id),
                    env,
                    scratch_files,
                    stdin: cmd.stdin,
                };
                bound_nodes.push(bound_node);
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. } => {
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

/// Normalizes an authored [`FlowGraph`]: any legacy [`NodeKind::Harness`] carrying
/// `ui_meta.agent_id` or an empty `cli_bin` becomes [`NodeKind::Agent`] with `ui_meta.agent_id`
/// cleared, and any [`NodeKind::Agent`] also has `ui_meta.agent_id` cleared. Raw
/// [`NodeKind::Harness`] nodes with a non-empty `cli_bin` and no `ui_meta.agent_id` stay raw.
#[must_use]
pub fn authored_graph(mut graph: FlowGraph) -> FlowGraph {
    for node in &mut graph.nodes {
        match &mut node.kind {
            NodeKind::Harness {
                cli_bin,
                output_globs,
                ..
            } => {
                let legacy_id = node
                    .ui_meta
                    .as_mut()
                    .and_then(|meta| meta.agent_id.take())
                    .filter(|id| !id.as_str().trim().is_empty());
                if legacy_id.is_some() || cli_bin.trim().is_empty() {
                    let globs = std::mem::take(output_globs);
                    node.kind = NodeKind::Agent {
                        agent_id: legacy_id,
                        overrides: None,
                        output_globs: globs,
                    };
                }
            }
            NodeKind::Agent { .. } => {
                if let Some(meta) = &mut node.ui_meta {
                    meta.agent_id = None;
                }
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::LoopController { .. } => {}
        }
    }
    graph
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, sync::Arc};

    use flow_contracts::{
        AgentUiMetadata, CliHarnessBackend, EffortId, EnvChanges, FlowId, FlowNodeUiMeta,
        HarnessCommandLine, HarnessDescriptor, InvocationBudgets, NodeId, NodePosition,
        OutputContract, ScratchFile, default_ports_for_kind,
    };

    use super::*;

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

        fn build_invocation(&self, invocation: &AgentInvocation) -> HarnessCommandLine {
            let mut env = EnvChanges::default();
            env.set
                .insert("FAKE_MODE".to_owned(), "headless".to_owned());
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

    struct FakeRegistry(Option<Arc<dyn CliHarnessBackend>>);

    impl HarnessRegistry for FakeRegistry {
        fn get(&self, id: &HarnessId) -> Option<Arc<dyn CliHarnessBackend>> {
            self.0
                .as_ref()
                .filter(|h| h.harness_id() == *id)
                .cloned()
        }

        fn all(&self) -> Vec<Arc<dyn CliHarnessBackend>> {
            self.0.iter().cloned().collect()
        }

        fn descriptor(&self, _id: &HarnessId) -> Option<HarnessDescriptor> {
            None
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
            let resolved = resolve_agent(&profile, layers);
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
        })
        .0;
        inputs.push(PortSpec {
            id: flow_contracts::PortId::from("topic"),
            label: "Topic".to_owned(),
            data_type: PortDataType::Text,
            required: false,
            is_loop_feedback: false,
        });

        let cases = [
            ("", "{{prompt}}"),
            ("   \n ", "{{prompt}}"),
            (
                "Review the code and emit findings.",
                "Review the code and emit findings.\n\n{{prompt}}",
            ),
            (
                "Verify round {{iteration}} in {{workdir}}",
                "Verify round {{iteration}} in {{workdir}}\n\n{{prompt}}",
            ),
            ("Handle {{prompt}} cleanly", "Handle {{prompt}} cleanly"),
            ("Implement {{ brief }}", "Implement {{ brief }}"),
            ("Audit {{requirement}} now", "Audit {{requirement}} now"),
            ("Summarize {{topic}}", "Summarize {{topic}}"),
            (
                "Inspect {{workspace}}",
                "Inspect {{workspace}}\n\n{{prompt}}",
            ),
        ];

        for (raw, expected) in cases {
            assert_eq!(
                ensure_prompt_input_placeholder(raw, &inputs),
                expected,
                "case raw={raw:?}"
            );
        }
    }

    #[test]
    fn bind_agent_nodes_binds_with_overrides_leaves_runtime_vars_unrendered_and_passes_bound_harness() {
        let mut profile = base_profile("agt_1", "FakeCli");
        if let AgentRuntimeConfig::CliHarness { system_prompt, .. } = &mut profile.runtime {
            *system_prompt = "Base system for {{project.name}}".to_owned();
        }
        let agents = BTreeMap::from([(profile.id.clone(), profile)]);
        let registry = FakeRegistry(Some(Arc::new(FakeHarness)));
        let binaries =
            BTreeMap::from([(HarnessId::new("FakeCli"), PathBuf::from("/opt/bin/fake-cli"))]);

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
        };
        let (a_in, a_out) = default_ports_for_kind(&agent_kind);
        let raw_harness_kind = NodeKind::Harness {
            cli_bin: "/bin/already-bound".to_owned(),
            args_template: vec!["--ok".to_owned()],
            prompt_template: "keep".to_owned(),
            output_globs: Vec::new(),
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
        };
        let (h_in, h_out) = default_ports_for_kind(&raw_harness_kind);

        let graph = FlowGraph {
            id: FlowId::from("flw_bind"),
            name: "Bind".to_owned(),
            description: String::new(),
            nodes: vec![
                FlowNode {
                    id: NodeId::from("n_agent"),
                    label: "Step Agent".to_owned(),
                    position: NodePosition::default(),
                    kind: agent_kind,
                    inputs: a_in,
                    outputs: a_out,
                    ui_meta: None,
                },
                FlowNode {
                    id: NodeId::from("n_bound"),
                    label: "Already Bound".to_owned(),
                    position: NodePosition::default(),
                    kind: raw_harness_kind.clone(),
                    inputs: h_in,
                    outputs: h_out,
                    ui_meta: None,
                },
            ],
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

        assert_eq!(bound.nodes[1].kind, raw_harness_kind);
        assert_eq!(
            bound.nodes[0]
                .ui_meta
                .as_ref()
                .and_then(|m| m.agent_id.as_ref()),
            Some(&AgentId::new("agt_1"))
        );
        match &bound.nodes[0].kind {
            NodeKind::Harness {
                cli_bin,
                args_template,
                prompt_template,
                output_globs,
                harness_id,
                env,
                scratch_files,
                stdin,
            } => {
                assert_eq!(cli_bin, "/opt/bin/fake-cli");
                assert_eq!(
                    args_template,
                    &vec![
                        "--model".to_owned(),
                        "step-model".to_owned(),
                        "--sys".to_owned(),
                        "Base system for Apollo\n\nProject rules for Apollo".to_owned(),
                        "--prompt".to_owned(),
                        "{{prompt}}".to_owned(),
                    ]
                );
                assert_eq!(
                    prompt_template,
                    "Verify Apollo (/ws/apollo) round {{iteration}} in {{workdir}}\n\n{{prompt}}"
                );
                assert_eq!(output_globs, &vec!["out/*.json".to_owned()]);
                assert_eq!(harness_id.as_ref(), Some(&HarnessId::new("FakeCli")));
                assert_eq!(
                    env.as_ref().and_then(|e| e.set.get("FAKE_MODE")).map(String::as_str),
                    Some("headless")
                );
                assert_eq!(
                    scratch_files.as_ref().and_then(|s| s.first()).map(|f| f.contents.as_str()),
                    Some("task={{prompt}}")
                );
                assert_eq!(stdin.as_deref(), Some("stdin:{{prompt}}"));
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Agent { .. }
            | NodeKind::LoopController { .. } => panic!("expected bound Harness kind"),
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

        let Err(errors) =
            bind_agent_nodes(&graph, &agents, &registry, &binaries, None, &BTreeMap::new())
        else {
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
    fn authored_graph_migrates_legacy_agent_backed_or_blank_harness_and_preserves_raw_harness() {
        let legacy_kind = NodeKind::Harness {
            cli_bin: "claude".to_owned(),
            args_template: vec!["--print".to_owned()],
            prompt_template: "old".to_owned(),
            output_globs: vec!["docs/*.md".to_owned()],
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
        };
        let (in1, out1) = default_ports_for_kind(&legacy_kind);
        let raw_kind = NodeKind::Harness {
            cli_bin: "fake-harness".to_owned(),
            args_template: Vec::new(),
            prompt_template: "raw".to_owned(),
            output_globs: Vec::new(),
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
        };
        let (in2, out2) = default_ports_for_kind(&raw_kind);
        let blank_kind = NodeKind::Harness {
            cli_bin: "   ".to_owned(),
            args_template: Vec::new(),
            prompt_template: String::new(),
            output_globs: vec!["draft/*.txt".to_owned()],
            harness_id: None,
            env: None,
            scratch_files: None,
            stdin: None,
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
                    kind: legacy_kind,
                    inputs: in1,
                    outputs: out1,
                    ui_meta: Some(FlowNodeUiMeta {
                        agent_id: Some(AgentId::new("agt_starter_architect")),
                        agent_name: Some("Architect".to_owned()),
                        ..FlowNodeUiMeta::default()
                    }),
                },
                FlowNode {
                    id: NodeId::from("raw_cmd"),
                    label: "Raw".to_owned(),
                    position: NodePosition::default(),
                    kind: raw_kind.clone(),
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
        assert_eq!(
            migrated.nodes[0].kind,
            NodeKind::Agent {
                agent_id: Some(AgentId::new("agt_starter_architect")),
                overrides: None,
                output_globs: vec!["docs/*.md".to_owned()],
            }
        );
        assert_eq!(
            migrated.nodes[0].ui_meta.as_ref().and_then(|m| m.agent_id.as_ref()),
            None
        );
        assert_eq!(migrated.nodes[1].kind, raw_kind);
        assert_eq!(
            migrated.nodes[2].kind,
            NodeKind::Agent {
                agent_id: None,
                overrides: None,
                output_globs: vec!["draft/*.txt".to_owned()],
            }
        );
    }
}
