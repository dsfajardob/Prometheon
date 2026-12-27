#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Pure template instantiation planner: resolves template starter agents against existing local
//! agents (case-insensitive name reuse) or binds cloned agents to installed CLI harnesses.

use std::collections::{BTreeSet, HashMap, HashSet};

use flow_contracts::{
    AgentBackingKind, AgentConfigFile, AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata,
    EffortId, FlowConfigFile, FlowEngineBackend, FlowGraph, FlowId, HarnessDescriptor, HarnessId,
    NodeId, generate_prefixed_ulid,
};
use thiserror::Error;

use crate::TurnRoundFlowEngine;

/// Errors returned by [`plan_template_instantiation`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TemplateInstantiateError {
    #[error("no installed CLI harness is available to bind new template agent '{agent_name}'")]
    NoInstalledHarnesses { agent_name: String },
    #[error("template node '{node_id}' references unknown agent '{agent_id}'")]
    UnknownTemplateAgent { node_id: NodeId, agent_id: AgentId },
    #[error("failed to compile instantiated flow: {0}")]
    Compile(String),
}

/// Newly created agent definition + compiled profile produced during template instantiation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedAgentCreation {
    pub config: AgentConfigFile,
    pub profile: AgentProfile,
}

/// Inputs required by [`plan_template_instantiation`].
#[derive(Debug, Clone)]
pub struct TemplateInstantiationInput<'a> {
    pub template: &'a FlowConfigFile,
    pub starter_agents: &'a [AgentConfigFile],
    pub existing_agents: &'a [AgentProfile],
    pub custom_name: Option<&'a str>,
    pub default_harness_id: Option<&'a HarnessId>,
    pub installed_harnesses: &'a BTreeSet<HarnessId>,
    pub harness_descriptors: &'a [HarnessDescriptor],
    pub now_utc_ms: i64,
}

/// Pure output of [`plan_template_instantiation`].
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedTemplateInstantiation {
    pub flow_config: FlowConfigFile,
    pub flow: FlowGraph,
    pub created_agents: Vec<PlannedAgentCreation>,
    pub reused_agent_ids: Vec<AgentId>,
}

fn normalize_name(raw: &str) -> String {
    raw.trim().to_lowercase()
}

fn select_installed_harness<'a>(
    default_harness_id: Option<&HarnessId>,
    template_provider: &HarnessId,
    installed: &BTreeSet<HarnessId>,
    descriptors: &'a [HarnessDescriptor],
) -> Option<&'a HarnessDescriptor> {
    let find_installed = |target: &HarnessId| -> Option<&'a HarnessDescriptor> {
        installed
            .contains(target)
            .then(|| descriptors.iter().find(|d| &d.harness_id == target))
            .flatten()
    };

    default_harness_id
        .and_then(find_installed)
        .or_else(|| find_installed(template_provider))
        .or_else(|| {
            descriptors
                .iter()
                .find(|d| installed.contains(&d.harness_id))
        })
}

fn select_model_and_effort(
    desc: &HarnessDescriptor,
    template_effort: Option<&EffortId>,
    fallback_model: &str,
) -> (String, Option<EffortId>) {
    let model = desc
        .default_model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            desc.models
                .first()
                .map(|m| m.id.trim().to_owned())
                .filter(|m| !m.is_empty())
        })
        .unwrap_or_else(|| {
            let trimmed = fallback_model.trim();
            if trimmed.is_empty() {
                "default".to_owned()
            } else {
                trimmed.to_owned()
            }
        });

    let effort = match desc.models.iter().find(|m| m.id == model) {
        Some(model_def) => {
            if let Some(eff) = template_effort
                && model_def.efforts.iter().any(|s| s == eff)
            {
                Some(eff.clone())
            } else if model_def.efforts.is_empty() {
                None
            } else {
                model_def
                    .default_effort
                    .clone()
                    .or_else(|| model_def.efforts.first().cloned())
            }
        }
        None => template_effort.cloned(),
    };

    (model, effort)
}

fn build_cloned_agent(
    template_agent: &AgentConfigFile,
    desc: &HarnessDescriptor,
    new_id: AgentId,
    ts_ms: i64,
) -> PlannedAgentCreation {
    let (model, effort) =
        select_model_and_effort(desc, template_agent.effort.as_ref(), &template_agent.model);
    let capabilities = if template_agent.provider == desc.harness_id {
        template_agent.capabilities.clone()
    } else {
        Vec::new()
    };
    let name = template_agent.name.trim().to_owned();
    let role = template_agent.role.trim().to_owned();

    let config = AgentConfigFile {
        schema_version: 1,
        agent_id: new_id.clone(),
        name: name.clone(),
        role: role.clone(),
        backing_kind: Some(AgentBackingKind::ConfigFile),
        harness_class: desc.harness_class.clone(),
        provider: desc.harness_id.clone(),
        model: model.clone(),
        effort: effort.clone(),
        fallback_models: Vec::new(),
        fallback_when_judging: false,
        capabilities: capabilities.clone(),
        ..template_agent.clone()
    };

    let profile = AgentProfile {
        id: new_id.clone(),
        project_id: None,
        name,
        role,
        avatar_cas_hash: None,
        runtime: AgentRuntimeConfig::CliHarness {
            provider: config.provider.clone(),
            model,
            effort,
            system_prompt: config.system_prompt.clone(),
            main_prompt: config.main_prompt.clone(),
            tools: config.tools.clone(),
            asset_worker: None,
        },
        output_contract: config.output_contract.clone(),
        budgets: config.budgets.clone(),
        ui_meta: Some(AgentUiMetadata {
            category: config.category,
            archived: false,
            icon_glyph: config.icon_glyph.clone(),
            icon_color: config.icon_color.clone(),
            brain_write: config.brain_write.unwrap_or(false),
            knowledge_enabled: config.knowledge_enabled,
            stop_on_repeat: true,
            fallback_models: Vec::new(),
            fallback_when_judging: false,
            fallbacks: None,
            quota_windows: Vec::new(),
            backing_kind: Some(AgentBackingKind::ConfigFile),
            harness_class: Some(config.harness_class.clone()),
            config_file_path: Some(format!("agents/{new_id}.json")),
            capabilities: (!capabilities.is_empty()).then_some(capabilities),
            context_mode: config.context_mode,
            env_names: config.env_names.clone(),
            sort_index: config.sort_index,
            avatar_file: None,
            plugins: None,
            source_plugin_id: None,
            coordinator_commands: config.coordinator_commands.clone(),
        }),
        created_at_utc_ms: ts_ms,
        updated_at_utc_ms: ts_ms,
        loop_guard: None,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };

    PlannedAgentCreation { config, profile }
}

/// Plans template instantiation into a non-template [`FlowGraph`] without mutating the source
/// template or starter agent definitions.
pub fn plan_template_instantiation(
    input: TemplateInstantiationInput<'_>,
) -> Result<PlannedTemplateInstantiation, TemplateInstantiateError> {
    let starter_by_id: HashMap<&str, &AgentConfigFile> = input
        .starter_agents
        .iter()
        .map(|cfg| (cfg.agent_id.as_str(), cfg))
        .collect();
    let existing_by_id: HashMap<&str, &AgentProfile> = input
        .existing_agents
        .iter()
        .map(|prof| (prof.id.as_str(), prof))
        .collect();

    // Prefer global agents when matching by case-insensitive name.
    let mut existing_by_name: HashMap<String, &AgentProfile> = HashMap::new();
    for profile in input.existing_agents {
        let key = normalize_name(&profile.name);
        if key.is_empty() {
            continue;
        }
        existing_by_name
            .entry(key)
            .and_modify(|current| {
                if current.project_id.is_some() && profile.project_id.is_none() {
                    *current = profile;
                }
            })
            .or_insert(profile);
    }

    let mut flow_config = input.template.clone();
    flow_config.flow_id = FlowId::new(generate_prefixed_ulid("flw"));
    flow_config.is_template = false;
    flow_config.template_badge = None;
    flow_config.sort_index = None;
    flow_config.prerequisites = None;
    if let Some(custom) = input
        .custom_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        flow_config.name = custom.to_owned();
    }

    let mut resolved_by_source_id: HashMap<AgentId, AgentId> = HashMap::new();
    let mut created_by_name: HashMap<String, AgentId> = HashMap::new();
    let mut created_agents: Vec<PlannedAgentCreation> = Vec::new();
    let mut reused_agent_ids: Vec<AgentId> = Vec::new();
    let mut reused_seen: HashSet<AgentId> = HashSet::new();

    for binding in &mut flow_config.agents {
        let Some(source_id) = binding.agent_id.clone() else {
            continue;
        };

        if let Some(mapped_id) = resolved_by_source_id.get(&source_id) {
            binding.agent_id = Some(mapped_id.clone());
            continue;
        }

        let starter_opt = starter_by_id.get(source_id.as_str()).copied();
        let template_name = starter_opt
            .map(|cfg| cfg.name.as_str())
            .or_else(|| {
                existing_by_id
                    .get(source_id.as_str())
                    .map(|p| p.name.as_str())
            })
            .ok_or_else(|| TemplateInstantiateError::UnknownTemplateAgent {
                node_id: binding.node_id.clone(),
                agent_id: source_id.clone(),
            })?;
        let name_key = normalize_name(template_name);

        let target_id = if let Some(existing) = existing_by_name
            .get(&name_key)
            .copied()
            .or_else(|| existing_by_id.get(source_id.as_str()).copied())
        {
            if reused_seen.insert(existing.id.clone()) {
                reused_agent_ids.push(existing.id.clone());
            }
            existing.id.clone()
        } else if let Some(already_created_id) = created_by_name.get(&name_key) {
            already_created_id.clone()
        } else {
            let Some(starter_cfg) = starter_opt else {
                return Err(TemplateInstantiateError::UnknownTemplateAgent {
                    node_id: binding.node_id.clone(),
                    agent_id: source_id,
                });
            };
            let desc = select_installed_harness(
                input.default_harness_id,
                &starter_cfg.provider,
                input.installed_harnesses,
                input.harness_descriptors,
            )
            .ok_or_else(|| TemplateInstantiateError::NoInstalledHarnesses {
                agent_name: starter_cfg.name.clone(),
            })?;
            let new_id = AgentId::generate();
            let planned = build_cloned_agent(starter_cfg, desc, new_id.clone(), input.now_utc_ms);
            created_by_name.insert(name_key, new_id.clone());
            created_agents.push(planned);
            new_id
        };

        resolved_by_source_id.insert(source_id, target_id.clone());
        binding.agent_id = Some(target_id);
    }

    let flow = TurnRoundFlowEngine
        .compile_config_to_graph(&flow_config)
        .map_err(|err| TemplateInstantiateError::Compile(err.to_string()))?;

    Ok(PlannedTemplateInstantiation {
        flow_config,
        flow,
        created_agents,
        reused_agent_ids,
    })
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentCategory, EffortId, FlowAgentBindingDef, FlowConnectionDef, FlowEndpointNodeDef,
        FlowTurnDef, HarnessCapabilities, HarnessModelDef, InvocationBudgets, NodePosition,
        OutputContract, OutputKind, PortId, StepId, ToolPermissions,
    };

    use super::*;

    fn default_tools() -> ToolPermissions {
        ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: false,
            library_item_ids: Vec::new(),
        }
    }

    fn default_budgets() -> InvocationBudgets {
        InvocationBudgets {
            timeout_secs: NonZeroU32::MIN,
            max_turns: None,
            max_consults: None,
        }
    }

    fn sample_descriptors() -> Vec<HarnessDescriptor> {
        vec![
            HarnessDescriptor {
                harness_id: HarnessId::new("ClaudeCode"),
                harness_class: "ClaudeCodeHarness".to_owned(),
                display_name: "Claude Code".to_owned(),
                binary_name: "claude".to_owned(),
                capabilities: HarnessCapabilities::default(),
                commands: Vec::new(),
                models: vec![HarnessModelDef {
                    id: "claude-sonnet-4-6".to_owned(),
                    label: "Claude Sonnet 4.6".to_owned(),
                    efforts: vec![EffortId::new("medium"), EffortId::new("high")],
                    default_effort: Some(EffortId::new("high")),
                    price_per_mtok: None,
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                }],
                default_model: Some("claude-sonnet-4-6".to_owned()),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
            },
            HarnessDescriptor {
                harness_id: HarnessId::new("Codex"),
                harness_class: "CodexHarness".to_owned(),
                display_name: "Codex".to_owned(),
                binary_name: "codex".to_owned(),
                capabilities: HarnessCapabilities::default(),
                commands: Vec::new(),
                models: vec![HarnessModelDef {
                    id: "gpt-5.4".to_owned(),
                    label: "GPT-5.4".to_owned(),
                    efforts: vec![EffortId::new("high"), EffortId::new("xhigh")],
                    default_effort: Some(EffortId::new("high")),
                    price_per_mtok: None,
                    supports_vision: None,
                    local: None,
                    tokenizer: None,
                }],
                default_model: Some("gpt-5.4".to_owned()),
                install_hint: None,
                checked_versions: None,
                polling_tools: Vec::new(),
            },
        ]
    }

    fn starter_agent(id: &str, name: &str, provider: &str, model: &str) -> AgentConfigFile {
        AgentConfigFile {
            knowledge_enabled: None,
            definition_version: None,
            extra: Default::default(),
            plugins: None,
            coordinator_commands: None,
            schema_version: 1,
            agent_id: AgentId::new(id),
            name: name.to_owned(),
            role: format!("{name} Role"),
            category: AgentCategory::Dev,
            backing_kind: Some(AgentBackingKind::ConfigFile),
            harness_class: if provider == "Codex" {
                "CodexHarness".to_owned()
            } else {
                "ClaudeCodeHarness".to_owned()
            },
            provider: HarnessId::new(provider),
            model: model.to_owned(),
            effort: Some(EffortId::new("high")),
            system_prompt: format!("System for {name}"),
            main_prompt: format!("Main for {name}"),
            output_contract: OutputContract::Text {
                expected_files: Vec::new(),
            },
            tools: default_tools(),
            fallback_models: vec!["legacy-fallback".to_owned()],
            fallback_when_judging: true,
            fallbacks: None,
            capabilities: vec!["slash-commands".to_owned()],
            budgets: default_budgets(),
            icon_glyph: Some("DV".to_owned()),
            icon_color: Some("sky".to_owned()),
            context_mode: None,
            env_names: None,
            sort_index: None,
            brain_write: None,
            runtime_kind: None,
            source_path: None,
            approved_hash: None,
            recognized_framework: None,
            custom_program_enabled: None,
            library_item_id: None,
            entry_rel_path: None,
            declared_env_names: None,
            declared_timeout_secs: None,
            model_hint: None,
            declaration_hash: None,
            declared_inputs: None,
            declared_outputs: None,
            loop_guard: None,
            asset_worker: None,
        }
    }

    fn sample_template() -> FlowConfigFile {
        FlowConfigFile {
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
            flow_id: FlowId::new("tpl_sample"),
            name: "Sample Template".to_owned(),
            description: "Sample".to_owned(),
            is_template: true,
            template_badge: Some("2-Step".to_owned()),
            engine_class: "TurnRoundFlowEngine".to_owned(),
            start_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 20.0, y: 120.0 },
            },
            end_node: FlowEndpointNodeDef {
                node_id: NodeId::from("node-end"),
                label: "End".to_owned(),
                position: NodePosition { x: 800.0, y: 120.0 },
            },
            rounds: Vec::new(),
            turns: vec![FlowTurnDef {
                wait_for_me: None,
                segment: None,
                after_cadence: None,
                inputs: None,
                allow_subflow: None,
                allow_off_round_consults: None,
                question_policy: None,
                id: StepId::from("turn_1"),
                order_index: 1,
                title: "1 Build".to_owned(),
                description: "Build".to_owned(),
                output_name: Some("code".to_owned()),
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
            inputs: Vec::new(),
            agents: vec![
                FlowAgentBindingDef {
                    node_id: NodeId::from("agent-a"),
                    label: "Planner".to_owned(),
                    agent_id: Some(AgentId::new("agt_starter_planner")),
                    output_kind: Some(OutputKind::Text),
                    turn_id: Some(StepId::from("turn_1")),
                    round_id: None,
                    parent_loop_id: None,
                    gate_role: None,
                    consult_agent_names: None,
                    output_globs: None,
                    position: NodePosition { x: 220.0, y: 120.0 },
                    overrides: None,
                    override_patch: None,
                    enabled: None,
                    turn_tasks: None,
                    owned_paths: None,
                    stops_yolo: None,
                },
                FlowAgentBindingDef {
                    node_id: NodeId::from("agent-b"),
                    label: "Builder".to_owned(),
                    agent_id: Some(AgentId::new("agt_starter_builder")),
                    output_kind: Some(OutputKind::Code),
                    turn_id: Some(StepId::from("turn_1")),
                    round_id: None,
                    parent_loop_id: None,
                    gate_role: None,
                    consult_agent_names: None,
                    output_globs: None,
                    position: NodePosition { x: 460.0, y: 120.0 },
                    overrides: None,
                    override_patch: None,
                    enabled: None,
                    turn_tasks: None,
                    owned_paths: None,
                    stops_yolo: None,
                },
                FlowAgentBindingDef {
                    node_id: NodeId::from("agent-b-2"),
                    label: "Builder Verify".to_owned(),
                    agent_id: Some(AgentId::new("agt_starter_builder")),
                    output_kind: Some(OutputKind::Code),
                    turn_id: Some(StepId::from("turn_1")),
                    round_id: None,
                    parent_loop_id: None,
                    gate_role: None,
                    consult_agent_names: None,
                    output_globs: None,
                    position: NodePosition { x: 640.0, y: 120.0 },
                    overrides: None,
                    override_patch: None,
                    enabled: None,
                    turn_tasks: None,
                    owned_paths: None,
                    stops_yolo: None,
                },
            ],
            loops: Vec::new(),
            routers: None,
            code_nodes: None,
            subflow_nodes: None,
            connections: vec![FlowConnectionDef {
                id: "edge-1".to_owned(),
                from_node: NodeId::from("agent-a"),
                from_port: PortId::from(flow_contracts::ports::HARNESS_OUT_TEXT),
                to_node: NodeId::from("agent-b"),
                to_port: PortId::from(flow_contracts::ports::HARNESS_IN_PROMPT),
                kind: flow_contracts::EdgeKind::Forward,
                interaction: flow_contracts::EdgeInteraction::OutputHandoff,
                when: None,
                is_default: None,
                fan_out: None,
                handoff_mode: None,
            }],
            talk_lines: None,
            prerequisites: Some(vec!["Git workspace".to_owned()]),
            settings: None,
            sort_index: Some(15),
        }
    }

    #[test]
    fn reuses_case_insensitive_name_matched_agents_and_binds_new_agents_to_installed_harness()
    -> Result<(), Box<dyn std::error::Error>> {
        let template = sample_template();
        let starters = vec![
            starter_agent(
                "agt_starter_planner",
                "Planner",
                "ClaudeCode",
                "claude-sonnet-4-6",
            ),
            starter_agent(
                "agt_starter_builder",
                "Builder",
                "ClaudeCode",
                "claude-sonnet-4-6",
            ),
        ];
        let existing_planner = AgentProfile {
            id: AgentId::new("agt_local_planner"),
            project_id: None,
            name: "  planner ".to_owned(),
            role: "Local Planner".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider: HarnessId::new("Codex"),
                model: "gpt-5.4".to_owned(),
                effort: Some(EffortId::new("high")),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
                asset_worker: None,
            },
            output_contract: OutputContract::Text {
                expected_files: Vec::new(),
            },
            budgets: default_budgets(),
            ui_meta: None,
            created_at_utc_ms: 1,
            updated_at_utc_ms: 1,
            loop_guard: None,
            archived_at_utc_ms: None,
            deleted_at_utc_ms: None,
        };
        let descriptors = sample_descriptors();
        let installed = BTreeSet::from([HarnessId::new("Codex")]);
        let preferred_uninstalled = HarnessId::new("ClaudeCode");

        let plan = plan_template_instantiation(TemplateInstantiationInput {
            template: &template,
            starter_agents: &starters,
            existing_agents: &[existing_planner],
            custom_name: Some("  Fix Login Race "),
            default_harness_id: Some(&preferred_uninstalled),
            installed_harnesses: &installed,
            harness_descriptors: &descriptors,
            now_utc_ms: 42,
        })?;

        assert_ne!(plan.flow.id, template.flow_id);
        assert_eq!(plan.flow.name, "Fix Login Race");
        assert_eq!(
            plan.flow.ui_meta.as_ref().map(|m| m.is_template),
            Some(false)
        );
        assert_eq!(
            plan.reused_agent_ids,
            vec![AgentId::new("agt_local_planner")]
        );
        assert_eq!(plan.created_agents.len(), 1);

        let created = &plan.created_agents[0];
        assert_eq!(created.config.name, "Builder");
        assert_eq!(created.config.provider, HarnessId::new("Codex"));
        assert_eq!(created.config.harness_class, "CodexHarness");
        assert_eq!(created.config.model, "gpt-5.4");
        assert!(created.config.fallback_models.is_empty());
        assert!(!created.config.fallback_when_judging);
        assert_eq!(
            created
                .profile
                .ui_meta
                .as_ref()
                .map(|m| m.fallback_models.clone()),
            Some(Vec::new())
        );

        // Both nodes referencing agt_starter_builder map to the same newly created agent ID.
        let agent_a_id = plan.flow_config.agents[0].agent_id.clone();
        let agent_b1_id = plan.flow_config.agents[1].agent_id.clone();
        let agent_b2_id = plan.flow_config.agents[2].agent_id.clone();
        assert_eq!(agent_a_id, Some(AgentId::new("agt_local_planner")));
        assert_eq!(agent_b1_id, Some(created.config.agent_id.clone()));
        assert_eq!(agent_b2_id, Some(created.config.agent_id.clone()));

        // Source template remains untouched.
        assert!(template.is_template);
        assert_eq!(template.name, "Sample Template");
        Ok(())
    }

    #[test]
    fn errors_when_zero_clis_are_installed_and_new_agent_is_needed()
    -> Result<(), Box<dyn std::error::Error>> {
        let template = sample_template();
        let starters = vec![
            starter_agent(
                "agt_starter_planner",
                "Planner",
                "ClaudeCode",
                "claude-sonnet-4-6",
            ),
            starter_agent(
                "agt_starter_builder",
                "Builder",
                "ClaudeCode",
                "claude-sonnet-4-6",
            ),
        ];
        let descriptors = sample_descriptors();
        let installed = BTreeSet::new();

        let err = match plan_template_instantiation(TemplateInstantiationInput {
            template: &template,
            starter_agents: &starters,
            existing_agents: &[],
            custom_name: None,
            default_harness_id: None,
            installed_harnesses: &installed,
            harness_descriptors: &descriptors,
            now_utc_ms: 42,
        }) {
            Ok(_) => return Err("expected error when zero CLIs are installed".into()),
            Err(err) => err,
        };

        assert!(matches!(
            err,
            TemplateInstantiateError::NoInstalledHarnesses { .. }
        ));
        Ok(())
    }
}
