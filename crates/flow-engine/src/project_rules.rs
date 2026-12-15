use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
    path::{Component, Path},
};

use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, CatalogModel, ComposedPromptPart,
    ComposedSystemPrompt, DetectedProvider, EdgeKind, FLOW_TEMPLATE_SINGLE_AGENT,
    FieldValidationError, FlowEdge, FlowGraph, FlowId, FlowNode, FlowTemplate, FlowValue,
    FolderAccessMode, NodeId, NodeKind, NodePosition, OutputContract, OutputKind, PortId, Project,
    PromptPartOrigin, SlotReadiness, default_ports_for_kind, ports,
};

/// Character count threshold above which the Project Core System Instruction
/// editor displays a non-blocking token-budget warning banner.
pub const CORE_INSTRUCTION_WARN_CHARS: usize = 8_000;

/// Default Markdown headings seeded in every new Project's `core_instruction`.
pub const DEFAULT_INSTRUCTION_HEADINGS: [&str; 3] = [
    "## Global rules",
    "## Architecture guidelines",
    "## Working with the folders",
];

/// Supported template placeholder keys for agent `main_prompt` rendering.
pub const SUPPORTED_PROMPT_VARIABLES: [&str; 6] = [
    "brief",
    "requirement",
    "project.name",
    "project.root_path",
    "iteration",
    "max_iterations",
];

/// Result of evaluating a project's Base Flow slot bindings against a template,
/// the available agent roster, and host-detected CLI providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowBindingEvaluation {
    pub validation_errors: Vec<FieldValidationError>,
    pub slot_readiness: Vec<SlotReadiness>,
    pub ready_to_run: bool,
}

// ─── 1. CORE INSTRUCTION & TOKEN HELPERS ────────────────────────────────────

/// Returns `true` when `md` contains no user prose beyond whitespace and the
/// three seeded default Markdown headings (`## Global rules`,
/// `## Architecture guidelines`, `## Working with the folders`).
#[must_use]
pub fn is_effectively_empty_instruction(md: &str) -> bool {
    md.strip_prefix('\u{feff}')
        .unwrap_or(md)
        .lines()
        .map(str::trim)
        .all(|line| line.is_empty() || DEFAULT_INSTRUCTION_HEADINGS.contains(&line))
}

/// Estimates token count using the SPEC-002 heuristic (`chars / 4`).
#[must_use]
pub fn estimate_token_count(text: &str) -> usize {
    text.chars().count() / 4
}

// ─── 2. DETERMINISTIC 3-LAYER SYSTEM PROMPT COMPOSER ────────────────────────

/// Deterministically assembles a worker's system prompt in exact SPEC-002
/// 3-layer order:
/// 1. `PromptPartOrigin::AgentSystem` — `agent_system_prompt.trim()` (if non-empty)
/// 2. `PromptPartOrigin::ProjectInstruction` — `project.core_instruction.trim()`
///    (only when `!is_effectively_empty_instruction(&project.core_instruction)`)
/// 3. `PromptPartOrigin::ProjectFolders` — always included deterministic
///    Markdown summary of `root_path`, `asset_output_subdir`, and `linked_folders`.
#[must_use]
pub fn compose_system_prompt(agent_system_prompt: &str, project: &Project) -> ComposedSystemPrompt {
    let mut parts = Vec::with_capacity(3);

    let trimmed_agent = agent_system_prompt.trim();
    if !trimmed_agent.is_empty() {
        parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::AgentSystem,
            content: trimmed_agent.to_owned(),
        });
    }

    if !is_effectively_empty_instruction(&project.core_instruction) {
        parts.push(ComposedPromptPart {
            origin: PromptPartOrigin::ProjectInstruction,
            content: project.core_instruction.trim().to_owned(),
        });
    }

    parts.push(ComposedPromptPart {
        origin: PromptPartOrigin::ProjectFolders,
        content: render_project_folders_summary(project),
    });

    let rendered = parts
        .iter()
        .map(|part| part.content.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");

    ComposedSystemPrompt { parts, rendered }
}

fn render_project_folders_summary(project: &Project) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "## Project Folders");
    let _ = writeln!(out, "- Root path: `{}`", project.root_path.display());
    let subdir = project.asset_output_subdir.trim();
    let display_subdir = if subdir.is_empty() { "." } else { subdir };
    let _ = write!(out, "- Asset output subdir: `{display_subdir}`");

    if !project.linked_folders.is_empty() {
        let _ = write!(out, "\n- Linked folders:");
        for folder in &project.linked_folders {
            let access_str = match folder.access {
                FolderAccessMode::ReadWrite => "ReadWrite",
                FolderAccessMode::ReadOnly => "ReadOnly",
            };
            let label = folder.label.trim();
            if label.is_empty() {
                let _ = write!(out, "\n  - `{}` [{access_str}]", folder.path.display());
            } else {
                let _ = write!(
                    out,
                    "\n  - **{label}** (`{}`) [{access_str}]",
                    folder.path.display()
                );
            }
            if folder.is_primary_output {
                let _ = write!(out, " [primary output]");
            }
            if let Some(branch) = &folder.git_branch {
                let trimmed_branch = branch.trim();
                if !trimmed_branch.is_empty() {
                    let _ = write!(out, " (git branch: `{trimmed_branch}`)");
                }
            }
            let desc = folder.description.trim();
            if !desc.is_empty() {
                let _ = write!(out, " — {desc}");
            }
        }
    }

    out
}

// ─── 3. PROMPT TEMPLATE RENDERER ────────────────────────────────────────────

/// Pure single-pass `{{var}}` template renderer for agent `main_prompt` strings.
///
/// Substitutes keys found in `vars` (such as `brief`, `requirement`,
/// `project.name`, `project.root_path`, `iteration`, `max_iterations`), leaves
/// unknown placeholders verbatim, and never recursively re-expands substituted
/// values.
#[must_use]
pub fn render_agent_main_prompt(template: &str, vars: &HashMap<&str, String>) -> String {
    let mut output = String::with_capacity(template.len());
    let mut pos = 0;

    while let Some(tail) = template.get(pos..) {
        let Some(open_rel) = tail.find("{{") else {
            output.push_str(tail);
            break;
        };

        let open = pos + open_rel;
        if let Some(prefix) = template.get(pos..open) {
            output.push_str(prefix);
        }

        if template
            .get(open..)
            .is_some_and(|rest| rest.starts_with("{{{"))
        {
            output.push('{');
            pos = open + 1;
            continue;
        }

        let after_open = open + 2;
        let Some(close_rel) = template.get(after_open..).and_then(|rest| rest.find("}}")) else {
            if let Some(rest) = template.get(open..) {
                output.push_str(rest);
            }
            break;
        };

        let close = after_open + close_rel;
        if let Some(inner) = template.get(after_open..close) {
            if let Some(nested_open_rel) = inner.find("{{") {
                let nested_open = after_open + nested_open_rel;
                if let Some(literal) = template.get(open..nested_open) {
                    output.push_str(literal);
                }
                pos = nested_open;
                continue;
            }

            let key = inner.trim();
            if !key.is_empty()
                && let Some(value) = vars.get(key)
            {
                output.push_str(value);
            } else if let Some(raw_placeholder) = template.get(open..close + 2) {
                output.push_str(raw_placeholder);
            }
        }

        pos = close + 2;
    }

    output
}

// ─── 4. SAFE RELATIVE PATH VALIDATOR ────────────────────────────────────────

/// Validates that `raw` is a non-empty, cross-platform safe relative path with
/// at least one normal path segment.
///
/// Rejects empty/whitespace-only strings, NUL bytes, leading `/` or `\`,
/// Windows drive prefixes (`C:...`), any `..` traversal component across both
/// `/` and `\` separators, and current-directory-only paths such as `"."`.
#[must_use]
pub fn is_safe_relative_path(raw: &str) -> bool {
    if raw.contains('\0') {
        return false;
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }

    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }

    let bytes = trimmed.as_bytes();
    if let (Some(&first), Some(&second)) = (bytes.first(), bytes.get(1))
        && first.is_ascii_alphabetic()
        && second == b':'
    {
        return false;
    }

    for component in Path::new(trimmed).components() {
        match component {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
            Component::CurDir | Component::Normal(_) => {}
        }
    }

    let mut has_normal_segment = false;
    for segment in trimmed.split(['/', '\\']) {
        if segment == ".." {
            return false;
        }
        if !segment.is_empty() && segment != "." {
            has_normal_segment = true;
        }
    }

    has_normal_segment
}

/// Validates a project's `asset_output_subdir`, accepting `"."` or any safe
/// relative path (returned trimmed).
pub fn validate_asset_output_subdir(raw: &str) -> Result<String, FieldValidationError> {
    let trimmed = raw.trim();
    if trimmed == "." {
        return Ok(".".to_owned());
    }
    if is_safe_relative_path(trimmed) {
        return Ok(trimmed.to_owned());
    }
    Err(FieldValidationError {
        field: "asset_output_subdir".to_owned(),
        code: "invalid_relative_path".to_owned(),
        message: "Asset output subdirectory must be '.' or a safe relative path without '..' or absolute prefixes".to_owned(),
    })
}

// ─── 5. AGENT PROFILE FIELD VALIDATOR ───────────────────────────────────────

/// Pure field-level validator for creating or updating an [`AgentProfile`].
///
/// Collects all validation failures deterministically in a single pass.
#[must_use]
pub fn validate_agent_profile_fields(
    name: &str,
    role: &str,
    runtime: &AgentRuntimeConfig,
    output_contract: &OutputContract,
    detected_providers: &[DetectedProvider],
) -> Vec<FieldValidationError> {
    let mut errors = Vec::new();

    if name.trim().is_empty() {
        errors.push(FieldValidationError {
            field: "name".to_owned(),
            code: "required".to_owned(),
            message: "Agent name is required".to_owned(),
        });
    }

    if role.trim().is_empty() {
        errors.push(FieldValidationError {
            field: "role".to_owned(),
            code: "required".to_owned(),
            message: "Agent role is required".to_owned(),
        });
    }

    match runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt: _,
            main_prompt: _,
            tools: _,
        } => {
            let detected = detected_providers.iter().find(|p| p.id == *provider);
            if detected.is_none_or(|p| !p.installed) {
                errors.push(FieldValidationError {
                    field: "runtime.provider".to_owned(),
                    code: "provider_not_installed".to_owned(),
                    message: format!(
                        "CLI provider '{}' ({}) is not installed on this host",
                        provider.display_name(),
                        provider.binary_name()
                    ),
                });
            }

            let trimmed_model = model.trim();
            if trimmed_model.is_empty() {
                errors.push(FieldValidationError {
                    field: "runtime.model".to_owned(),
                    code: "required".to_owned(),
                    message: "Model is required".to_owned(),
                });
            } else {
                let catalog_models: &[CatalogModel] = detected
                    .map(|p| p.catalog_models.as_slice())
                    .unwrap_or(&[]);

                if let Some(catalog_model) = catalog_models.iter().find(|m| m.id == trimmed_model)
                    && let Some(requested_effort) = effort
                {
                    if catalog_model.supported_efforts.is_empty() {
                        errors.push(FieldValidationError {
                            field: "runtime.effort".to_owned(),
                            code: "unsupported_effort".to_owned(),
                            message: format!(
                                "Model '{}' does not support effort level selection",
                                catalog_model.id
                            ),
                        });
                    } else if !catalog_model.supported_efforts.contains(requested_effort) {
                        errors.push(FieldValidationError {
                            field: "runtime.effort".to_owned(),
                            code: "unsupported_effort".to_owned(),
                            message: format!(
                                "Effort level '{requested_effort:?}' is not supported by model '{}'",
                                catalog_model.id
                            ),
                        });
                    }
                }
            }
        }
        AgentRuntimeConfig::CustomProgram { .. } => {
            errors.push(FieldValidationError {
                field: "runtime.runtime_kind".to_owned(),
                code: "unsupported_runtime_kind".to_owned(),
                message: "CustomProgram execution arrives in SPEC-003".to_owned(),
            });
        }
    }

    match output_contract {
        OutputContract::Text { expected_files } => {
            for path in expected_files {
                if !is_safe_relative_path(path) {
                    errors.push(FieldValidationError {
                        field: "output_contract.expected_files".to_owned(),
                        code: "invalid_relative_path".to_owned(),
                        message: format!(
                            "Expected file '{path}' must be a safe relative path without '..' or absolute prefixes"
                        ),
                    });
                }
            }
        }
        OutputContract::Asset { accepted_mimes } => {
            for mime in accepted_mimes {
                if mime.trim().is_empty() {
                    errors.push(FieldValidationError {
                        field: "output_contract.accepted_mimes".to_owned(),
                        code: "invalid_mime".to_owned(),
                        message: "Accepted MIME types must not be empty".to_owned(),
                    });
                }
            }
        }
        OutputContract::Any
        | OutputContract::Code { .. }
        | OutputContract::Data { .. }
        | OutputContract::Verdict
        | OutputContract::Cards { .. } => {}
    }

    errors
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
    detected_providers: &[DetectedProvider],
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
        validation_errors.push(FieldValidationError {
            field: format!("slot_assignments.{key}"),
            code: "unknown_slot".to_owned(),
            message: format!(
                "Slot '{key}' does not exist in flow template '{}'",
                template.id
            ),
        });
    }

    let mut slot_readiness = Vec::with_capacity(template.role_slots.len());

    for slot in &template.role_slots {
        let field = format!("slot_assignments.{}", slot.slot_key);
        let Some(agent_id) = slot_assignments.get(&slot.slot_key) else {
            let issues = if slot.required {
                vec![FieldValidationError {
                    field,
                    code: "unassigned_slot".to_owned(),
                    message: format!("Required role slot '{}' has no assigned agent", slot.label),
                }]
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
            let err = FieldValidationError {
                field,
                code: "agent_not_found".to_owned(),
                message: format!("Assigned agent '{agent_id}' does not exist"),
            };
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
                let err = FieldValidationError {
                    field: field.clone(),
                    code: "incompatible_output_contract".to_owned(),
                    message: format!(
                        "Slot '{}' requires output kind '{required_kind:?}', but agent '{}' outputs '{actual_kind:?}'",
                        slot.slot_key, agent.name
                    ),
                };
                validation_errors.push(err.clone());
                issues.push(err);
            }
        }

        match &agent.runtime {
            AgentRuntimeConfig::CliHarness { provider, .. } => {
                let is_installed = detected_providers
                    .iter()
                    .any(|p| p.id == *provider && p.installed);
                if !is_installed {
                    let err = FieldValidationError {
                        field,
                        code: "provider_not_installed".to_owned(),
                        message: format!(
                            "Agent '{}' requires CLI provider '{}' ({}) which is not installed",
                            agent.name,
                            provider.display_name(),
                            provider.binary_name()
                        ),
                    };
                    if strict_provider_installed {
                        validation_errors.push(err.clone());
                    }
                    issues.push(err);
                }
            }
            AgentRuntimeConfig::CustomProgram { .. } => {
                let err = FieldValidationError {
                    field,
                    code: "unsupported_runtime_kind".to_owned(),
                    message: "CustomProgram execution arrives in SPEC-003".to_owned(),
                };
                validation_errors.push(err.clone());
                issues.push(err);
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

    let ready_to_run =
        template.runnable_in_current_tier && slot_readiness.iter().all(|slot| slot.valid);

    FlowBindingEvaluation {
        validation_errors,
        slot_readiness,
        ready_to_run,
    }
}

// ─── 7. SINGLE AGENT FLOW GRAPH BUILDER ─────────────────────────────────────

/// Constructs a validated SPEC-001 [`FlowGraph`] for a one-shot
/// `Single Agent Flow` execution (`input_brief` -> `worker`).
#[must_use]
pub fn build_single_agent_flow_graph(
    project: &Project,
    agent: &AgentProfile,
    brief: &str,
    resolved_cli_bin: &str,
    cli_args: Vec<String>,
) -> FlowGraph {
    let (agent_system_prompt, agent_main_prompt) = match &agent.runtime {
        AgentRuntimeConfig::CliHarness {
            system_prompt,
            main_prompt,
            ..
        } => (system_prompt.as_str(), main_prompt.as_str()),
        AgentRuntimeConfig::CustomProgram { .. } => ("", ""),
    };

    let composed_system = compose_system_prompt(agent_system_prompt, project);

    let mut vars: HashMap<&str, String> = HashMap::with_capacity(6);
    vars.insert("brief", brief.to_owned());
    vars.insert("requirement", brief.to_owned());
    vars.insert("project.name", project.name.clone());
    vars.insert(
        "project.root_path",
        project.root_path.to_string_lossy().into_owned(),
    );
    vars.insert("iteration", "1".to_owned());
    vars.insert("max_iterations", "1".to_owned());

    let rendered_main = render_agent_main_prompt(agent_main_prompt, &vars);
    let trimmed_main = rendered_main.trim();
    let trimmed_brief = brief.trim();

    let task_prompt = if !trimmed_main.is_empty() {
        trimmed_main
    } else {
        trimmed_brief
    };

    let prompt_template = if task_prompt.is_empty() {
        composed_system.rendered
    } else {
        format!("{}\n\n---\n\n{task_prompt}", composed_system.rendered)
    };

    let output_globs = match &agent.output_contract {
        OutputContract::Text { expected_files } => expected_files
            .iter()
            .map(|entry| entry.trim())
            .filter(|entry| is_safe_relative_path(entry))
            .map(str::to_owned)
            .collect(),
        OutputContract::Any
        | OutputContract::Code { .. }
        | OutputContract::Data { .. }
        | OutputContract::Verdict
        | OutputContract::Asset { .. }
        | OutputContract::Cards { .. } => Vec::new(),
    };

    let input_kind = NodeKind::Input {
        value: FlowValue::Text(brief.to_owned()),
    };
    let (input_in, input_out) = default_ports_for_kind(&input_kind);
    let input_node_id = NodeId::from("input_brief");

    let worker_kind = NodeKind::Harness {
        cli_bin: resolved_cli_bin.to_owned(),
        args_template: cli_args,
        prompt_template,
        output_globs,
    };
    let (worker_in, worker_out) = default_ports_for_kind(&worker_kind);
    let worker_node_id = NodeId::from("worker");

    FlowGraph {
        id: FlowId::from(format!("{FLOW_TEMPLATE_SINGLE_AGENT}_{}", project.id)),
        name: format!("Single Agent Flow — {}", project.name),
        description: format!("Single-agent run using '{}' ({})", agent.name, agent.role),
        nodes: vec![
            FlowNode {
                id: input_node_id.clone(),
                label: "Brief Input".to_owned(),
                position: NodePosition { x: 80.0, y: 160.0 },
                kind: input_kind,
                inputs: input_in,
                outputs: input_out,
                ui_meta: None,
            },
            FlowNode {
                id: worker_node_id.clone(),
                label: agent.name.clone(),
                position: NodePosition { x: 420.0, y: 160.0 },
                kind: worker_kind,
                inputs: worker_in,
                outputs: worker_out,
                ui_meta: None,
            },
        ],
        edges: vec![FlowEdge {
            id: "edge_brief_to_worker".to_owned(),
            source_node: input_node_id,
            source_port: PortId::from(ports::INPUT_OUT),
            target_node: worker_node_id,
            target_port: PortId::from(ports::HARNESS_IN_PROMPT),
            kind: EdgeKind::Forward,
            interaction: None,
        }],
        ui_meta: None,
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, path::PathBuf};

    use flow_contracts::{
        ALL_CLI_PROVIDERS, CliProviderId, DEFAULT_CORE_INSTRUCTION, EffortLevel,
        FLOW_TEMPLATE_SOFTWARE_TEAM, FlowRoleSlot, InvocationBudgets, LinkedFolder, OutputKind,
        ProjectId, ToolPermissions, seeded_flow_templates,
    };

    use super::*;
    use crate::validator::validate_flow;

    fn sample_project(core_instruction: &str) -> Project {
        Project {
            id: ProjectId::from("prj_01TESTPROJECT00000000000000"),
            name: "Prometheon".to_owned(),
            description: "Orchestrator workspace".to_owned(),
            root_path: PathBuf::from("/workspace/prometheon"),
            asset_output_subdir: "outputs".to_owned(),
            linked_folders: vec![
                LinkedFolder {
                    id: "fld_01PRIMARY00000000000000000".to_owned(),
                    path: PathBuf::from("/workspace/prometheon"),
                    label: "Main Repo".to_owned(),
                    is_primary_output: true,
                    access: FolderAccessMode::ReadWrite,
                    is_writable_on_disk: true,
                    git_branch: Some("feat/002-projects-flows-agents".to_owned()),
                    description: "Primary repository".to_owned(),
                },
                LinkedFolder {
                    id: "fld_01DESIGN000000000000000000".to_owned(),
                    path: PathBuf::from("/workspace/design-refs"),
                    label: "Design Refs".to_owned(),
                    is_primary_output: false,
                    access: FolderAccessMode::ReadOnly,
                    is_writable_on_disk: false,
                    git_branch: None,
                    description: String::new(),
                },
            ],
            core_instruction: core_instruction.to_owned(),
            created_at_utc_ms: 1_700_000_000_000,
            updated_at_utc_ms: 1_700_000_000_000,
        }
    }

    fn detected_provider(provider: CliProviderId, installed: bool) -> DetectedProvider {
        let catalog_models = match provider {
            CliProviderId::ClaudeCode => vec![
                CatalogModel {
                    id: "claude-opus-4-6".to_owned(),
                    label: "Claude Opus 4.6".to_owned(),
                    supported_efforts: vec![
                        EffortLevel::Low,
                        EffortLevel::Medium,
                        EffortLevel::High,
                        EffortLevel::Max,
                    ],
                },
                CatalogModel {
                    id: "claude-sonnet-4-6".to_owned(),
                    label: "Claude Sonnet 4.6".to_owned(),
                    supported_efforts: vec![
                        EffortLevel::Low,
                        EffortLevel::Medium,
                        EffortLevel::High,
                    ],
                },
                CatalogModel {
                    id: "claude-haiku-4-5".to_owned(),
                    label: "Claude Haiku 4.5".to_owned(),
                    supported_efforts: Vec::new(),
                },
            ],
            CliProviderId::Codex => vec![CatalogModel {
                id: "gpt-5.4".to_owned(),
                label: "GPT-5.4".to_owned(),
                supported_efforts: vec![
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Max,
                ],
            }],
            CliProviderId::Antigravity
            | CliProviderId::Pi
            | CliProviderId::Hermes
            | CliProviderId::OpenCode => Vec::new(),
        };
        DetectedProvider {
            id: provider,
            display_name: provider.display_name().to_owned(),
            binary_name: provider.binary_name().to_owned(),
            installed,
            version: installed.then(|| "1.0.0".to_owned()),
            resolved_path: installed
                .then(|| PathBuf::from(format!("/usr/local/bin/{}", provider.binary_name()))),
            catalog_models,
        }
    }

    fn all_installed_providers() -> Vec<DetectedProvider> {
        ALL_CLI_PROVIDERS
            .iter()
            .copied()
            .map(|p| detected_provider(p, true))
            .collect()
    }

    fn default_tools() -> ToolPermissions {
        ToolPermissions {
            read: true,
            edit: true,
            shell: true,
            web: false,
            library_item_ids: Vec::new(),
        }
    }

    fn sample_agent(
        id: &str,
        name: &str,
        provider: CliProviderId,
        model: &str,
        effort: Option<EffortLevel>,
        output_contract: OutputContract,
    ) -> AgentProfile {
        AgentProfile {
            id: AgentId::from(id),
            project_id: None,
            name: name.to_owned(),
            role: "Engineer".to_owned(),
            avatar_cas_hash: None,
            runtime: AgentRuntimeConfig::CliHarness {
                provider,
                model: model.to_owned(),
                effort,
                system_prompt: "You are a disciplined engineer.".to_owned(),
                main_prompt:
                    "Project {{project.name}} ({{project.root_path}}): complete {{brief}}."
                        .to_owned(),
                tools: default_tools(),
            },
            output_contract,
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(299),
                max_turns: None,
                max_consults: None,
            },
            ui_meta: None,
            created_at_utc_ms: 1_700_000_000_000,
            updated_at_utc_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn empty_instruction_detects_default_headings_whitespace_and_crlf() {
        assert!(is_effectively_empty_instruction(""));
        assert!(is_effectively_empty_instruction("   \t\r\n  \n"));
        assert!(is_effectively_empty_instruction(DEFAULT_CORE_INSTRUCTION));
        assert!(is_effectively_empty_instruction(
            "  ## Global rules  \r\n\r\n\t## Architecture guidelines\t\r\n## Working with the folders  \r\n"
        ));
        assert!(is_effectively_empty_instruction(
            "\u{feff}## Global rules\n## Working with the folders"
        ));

        assert!(!is_effectively_empty_instruction(
            "## Global rules\n- Prefer pure functions.\n## Architecture guidelines\n## Working with the folders"
        ));
        assert!(!is_effectively_empty_instruction(
            "## Global rules: extra text on same line"
        ));
        assert!(!is_effectively_empty_instruction("## Custom heading"));
    }

    #[test]
    fn estimate_token_count_uses_char_count_div_four() {
        assert_eq!(estimate_token_count(""), 0);
        assert_eq!(estimate_token_count("abc"), 0);
        assert_eq!(estimate_token_count("abcd"), 1);
        assert_eq!(estimate_token_count("a".repeat(8_000).as_str()), 2_000);
        // 4 multi-byte UTF-8 chars -> 1 token (char count, not byte length).
        assert_eq!(estimate_token_count("éééé"), 1);
        assert_eq!(CORE_INSTRUCTION_WARN_CHARS, 8_000);
    }

    #[test]
    fn compose_system_prompt_preserves_three_layer_order_and_omits_empty_instruction() {
        // 1. All 3 layers present when core_instruction contains prose.
        let project_with_rules = sample_project(
            "## Global rules\n- Never commit secrets.\n\n## Architecture guidelines\n\n## Working with the folders\n",
        );
        let composed = compose_system_prompt("  Follow strict typing.  ", &project_with_rules);
        assert_eq!(composed.parts.len(), 3);
        assert_eq!(composed.parts[0].origin, PromptPartOrigin::AgentSystem);
        assert_eq!(composed.parts[0].content, "Follow strict typing.");
        assert_eq!(
            composed.parts[1].origin,
            PromptPartOrigin::ProjectInstruction
        );
        assert!(composed.parts[1].content.contains("Never commit secrets."));
        assert_eq!(composed.parts[2].origin, PromptPartOrigin::ProjectFolders);
        assert!(composed.parts[2].content.contains("/workspace/prometheon"));
        assert!(composed.parts[2].content.contains("outputs"));
        assert!(composed.parts[2].content.contains("Main Repo"));
        assert!(composed.parts[2].content.contains("ReadWrite"));
        assert!(composed.parts[2].content.contains("[primary output]"));
        assert!(
            composed.parts[2]
                .content
                .contains("feat/002-projects-flows-agents")
        );
        assert!(composed.parts[2].content.contains("Primary repository"));
        assert!(composed.parts[2].content.contains("Design Refs"));
        assert!(composed.parts[2].content.contains("ReadOnly"));

        let expected_joined = format!(
            "{}\n\n{}\n\n{}",
            composed.parts[0].content, composed.parts[1].content, composed.parts[2].content
        );
        assert_eq!(composed.rendered, expected_joined);

        // 2. Empty default headings omit ProjectInstruction layer completely.
        let project_default = sample_project(DEFAULT_CORE_INSTRUCTION);
        let composed_no_instr = compose_system_prompt("Be concise.", &project_default);
        assert_eq!(composed_no_instr.parts.len(), 2);
        assert_eq!(
            composed_no_instr.parts[0].origin,
            PromptPartOrigin::AgentSystem
        );
        assert_eq!(
            composed_no_instr.parts[1].origin,
            PromptPartOrigin::ProjectFolders
        );
        assert!(!composed_no_instr.rendered.contains("## Global rules"));

        // 3. Empty agent prompt + default headings leaves only ProjectFolders.
        let composed_folders_only = compose_system_prompt("   \n\t ", &project_default);
        assert_eq!(composed_folders_only.parts.len(), 1);
        assert_eq!(
            composed_folders_only.parts[0].origin,
            PromptPartOrigin::ProjectFolders
        );

        // 4. Project with no linked folders still emits root_path and asset_output_subdir cleanly.
        let mut no_linked = sample_project(DEFAULT_CORE_INSTRUCTION);
        no_linked.linked_folders.clear();
        let composed_minimal = compose_system_prompt("", &no_linked);
        assert_eq!(composed_minimal.parts.len(), 1);
        assert!(composed_minimal.rendered.contains("/workspace/prometheon"));
        assert!(composed_minimal.rendered.contains("outputs"));
        assert!(!composed_minimal.rendered.contains("Linked folders:"));
    }

    #[test]
    fn render_agent_main_prompt_single_pass_no_recursive_expansion() {
        let mut vars = HashMap::new();
        vars.insert("brief", "Implement {{requirement}}".to_owned());
        vars.insert("requirement", "SPEC-002".to_owned());
        vars.insert("project.name", "Prometheon".to_owned());
        vars.insert("project.root_path", "/repo".to_owned());
        vars.insert("iteration", "2".to_owned());
        vars.insert("max_iterations", "5".to_owned());

        let template = "Brief: {{brief}} | Req: {{requirement}} | Proj: {{project.name}} @ {{project.root_path}} ({{iteration}}/{{max_iterations}}) | Keep: {{unknown}} | Empty: {{}}";
        let rendered = render_agent_main_prompt(template, &vars);

        assert_eq!(
            rendered,
            "Brief: Implement {{requirement}} | Req: SPEC-002 | Proj: Prometheon @ /repo (2/5) | Keep: {{unknown}} | Empty: {{}}"
        );

        // Unclosed, nested braces, and multi-byte UTF-8 characters do not panic.
        assert_eq!(
            render_agent_main_prompt(
                "🚀 {{{requirement}}} — 日本語 {{unclosed {{iteration}}",
                &vars
            ),
            "🚀 {SPEC-002} — 日本語 {{unclosed 2"
        );
    }

    #[test]
    fn safe_relative_path_and_asset_output_subdir_reject_traversals_and_absolutes() {
        assert!(is_safe_relative_path("docs/product-spec.md"));
        assert!(is_safe_relative_path("./docs/spec.md"));
        assert!(is_safe_relative_path("README.md"));
        assert!(is_safe_relative_path("a/b/c.txt"));

        // Invalid relative paths
        assert!(!is_safe_relative_path(""));
        assert!(!is_safe_relative_path("   \t "));
        assert!(!is_safe_relative_path("."));
        assert!(!is_safe_relative_path("./"));
        assert!(!is_safe_relative_path("../escape.md"));
        assert!(!is_safe_relative_path("docs/../../etc/passwd"));
        assert!(!is_safe_relative_path("docs\\..\\secret.txt"));
        assert!(!is_safe_relative_path("/etc/passwd"));
        assert!(!is_safe_relative_path("\\Windows\\System32\\cmd.exe"));
        assert!(!is_safe_relative_path("C:\\Users\\admin"));
        assert!(!is_safe_relative_path("c:/temp/file.txt"));
        assert!(!is_safe_relative_path("D:relative.txt"));
        assert!(!is_safe_relative_path("docs/spec\0.md"));

        // Asset output subdir accepts "." or safe relative paths (trimmed).
        assert_eq!(validate_asset_output_subdir("."), Ok(".".to_owned()));
        assert_eq!(validate_asset_output_subdir(" . "), Ok(".".to_owned()));
        assert_eq!(
            validate_asset_output_subdir("  outputs/assets  "),
            Ok("outputs/assets".to_owned())
        );

        for bad in ["", "  ", "../outside", "/tmp/out", "C:\\out", "out\0bad"] {
            let err = validate_asset_output_subdir(bad);
            assert!(err.is_err(), "expected error for '{bad}'");
            if let Err(e) = err {
                assert_eq!(e.field, "asset_output_subdir");
                assert_eq!(e.code, "invalid_relative_path");
            }
        }
    }

    #[test]
    fn validate_agent_profile_enforces_installed_provider_catalog_effort_and_custom_models() {
        let providers = vec![
            detected_provider(CliProviderId::ClaudeCode, true),
            detected_provider(CliProviderId::Codex, false),
        ];

        // 1. Valid catalog model + supported effort.
        let ok_errors = validate_agent_profile_fields(
            "Architect",
            "System Architect",
            &AgentRuntimeConfig::CliHarness {
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortLevel::High),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
            },
            &OutputContract::Text {
                expected_files: vec!["docs/design.md".to_owned()],
            },
            &providers,
        );
        assert!(ok_errors.is_empty(), "unexpected errors: {ok_errors:?}");

        // 2. Catalog model that does NOT support EffortLevel::Max rejects Max.
        let bad_effort = validate_agent_profile_fields(
            "Architect",
            "System Architect",
            &AgentRuntimeConfig::CliHarness {
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortLevel::Max),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
            },
            &OutputContract::Code {
                check_command: None,
            },
            &providers,
        );
        assert_eq!(bad_effort.len(), 1);
        assert_eq!(bad_effort[0].field, "runtime.effort");
        assert_eq!(bad_effort[0].code, "unsupported_effort");

        // 3. Catalog model with empty supported_efforts rejects any Some(effort), accepts None.
        let haiku_with_effort = validate_agent_profile_fields(
            "Fast Worker",
            "Helper",
            &AgentRuntimeConfig::CliHarness {
                provider: CliProviderId::ClaudeCode,
                model: "claude-haiku-4-5".to_owned(),
                effort: Some(EffortLevel::Low),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
            },
            &OutputContract::Verdict,
            &providers,
        );
        assert_eq!(haiku_with_effort.len(), 1);
        assert_eq!(haiku_with_effort[0].field, "runtime.effort");
        assert_eq!(haiku_with_effort[0].code, "unsupported_effort");

        let haiku_none_effort = validate_agent_profile_fields(
            "Fast Worker",
            "Helper",
            &AgentRuntimeConfig::CliHarness {
                provider: CliProviderId::ClaudeCode,
                model: "claude-haiku-4-5".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
            },
            &OutputContract::Verdict,
            &providers,
        );
        assert!(haiku_none_effort.is_empty());

        // 4. Custom free-text model allows any Option<EffortLevel>, including Max.
        let custom_model_ok = validate_agent_profile_fields(
            "Custom",
            "Researcher",
            &AgentRuntimeConfig::CliHarness {
                provider: CliProviderId::ClaudeCode,
                model: "my-custom-finetune-v2".to_owned(),
                effort: Some(EffortLevel::Max),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
            },
            &OutputContract::Data { json_schema: None },
            &providers,
        );
        assert!(custom_model_ok.is_empty());

        // 5. Uninstalled provider, empty name/role/model, traversal expected_files, empty mime, and CustomProgram.
        let uninstalled = validate_agent_profile_fields(
            "  ",
            "",
            &AgentRuntimeConfig::CliHarness {
                provider: CliProviderId::Codex,
                model: "  ".to_owned(),
                effort: None,
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
            },
            &OutputContract::Text {
                expected_files: vec!["../secret.md".to_owned(), "/abs/file.md".to_owned()],
            },
            &providers,
        );
        assert!(
            uninstalled
                .iter()
                .any(|e| e.field == "name" && e.code == "required")
        );
        assert!(
            uninstalled
                .iter()
                .any(|e| e.field == "role" && e.code == "required")
        );
        assert!(
            uninstalled
                .iter()
                .any(|e| e.field == "runtime.provider" && e.code == "provider_not_installed")
        );
        assert!(
            uninstalled
                .iter()
                .any(|e| e.field == "runtime.model" && e.code == "required")
        );
        assert_eq!(
            uninstalled
                .iter()
                .filter(|e| e.field == "output_contract.expected_files"
                    && e.code == "invalid_relative_path")
                .count(),
            2
        );

        let custom_program_err = validate_agent_profile_fields(
            "PyAgent",
            "Coder",
            &AgentRuntimeConfig::CustomProgram {
                source_path: PathBuf::from("agent.py"),
                approved_hash: None,
                recognized_framework: None,
                enabled: false,
            },
            &OutputContract::Asset {
                accepted_mimes: vec!["image/png".to_owned(), "   ".to_owned()],
            },
            &providers,
        );
        assert!(custom_program_err.iter().any(|e| {
            e.field == "runtime.runtime_kind"
                && e.code == "unsupported_runtime_kind"
                && e.message == "CustomProgram execution arrives in SPEC-003"
        }));
        assert!(
            custom_program_err.iter().any(|e| {
                e.field == "output_contract.accepted_mimes" && e.code == "invalid_mime"
            })
        );

        // 6. Uninstalled provider still checks effort against its supplied catalog_models (no static fallback when omitted).
        let uninstalled_with_catalog = vec![detected_provider(CliProviderId::ClaudeCode, false)];
        let fallback_err = validate_agent_profile_fields(
            "Fallback",
            "Engineer",
            &AgentRuntimeConfig::CliHarness {
                provider: CliProviderId::ClaudeCode,
                model: "claude-sonnet-4-6".to_owned(),
                effort: Some(EffortLevel::Max),
                system_prompt: String::new(),
                main_prompt: String::new(),
                tools: default_tools(),
            },
            &OutputContract::Code {
                check_command: None,
            },
            &uninstalled_with_catalog,
        );
        assert!(
            fallback_err
                .iter()
                .any(|e| { e.field == "runtime.provider" && e.code == "provider_not_installed" })
        );
        assert!(
            fallback_err
                .iter()
                .any(|e| { e.field == "runtime.effort" && e.code == "unsupported_effort" })
        );
    }

    #[test]
    fn evaluate_flow_binding_rejects_incompatible_output_and_handles_missing_cli_modes() {
        let templates = seeded_flow_templates();
        let single_tpl = &templates[0];
        let team_tpl = &templates[1];
        assert_eq!(single_tpl.id.as_str(), FLOW_TEMPLATE_SINGLE_AGENT);
        assert_eq!(team_tpl.id.as_str(), FLOW_TEMPLATE_SOFTWARE_TEAM);

        let text_agent = sample_agent(
            "agt_text",
            "Spec Writer",
            CliProviderId::ClaudeCode,
            "claude-sonnet-4-6",
            Some(EffortLevel::Medium),
            OutputContract::Text {
                expected_files: vec!["docs/spec.md".to_owned()],
            },
        );
        let data_agent = sample_agent(
            "agt_data",
            "Planner",
            CliProviderId::ClaudeCode,
            "claude-sonnet-4-6",
            Some(EffortLevel::Medium),
            OutputContract::Data { json_schema: None },
        );
        let code_agent = sample_agent(
            "agt_code",
            "Developer",
            CliProviderId::Codex,
            "gpt-5.4",
            Some(EffortLevel::High),
            OutputContract::Code {
                check_command: Some("cargo test".to_owned()),
            },
        );
        let verdict_agent = sample_agent(
            "agt_verdict",
            "QA Reviewer",
            CliProviderId::ClaudeCode,
            "claude-opus-4-6",
            Some(EffortLevel::High),
            OutputContract::Verdict,
        );

        let mut agents = HashMap::new();
        agents.insert(text_agent.id.clone(), text_agent.clone());
        agents.insert(data_agent.id.clone(), data_agent.clone());
        agents.insert(code_agent.id.clone(), code_agent.clone());
        agents.insert(verdict_agent.id.clone(), verdict_agent.clone());

        // 1. Assigning Text agent to Software Team `developer` slot (requires Code) fails validation.
        let mut bad_team = HashMap::new();
        bad_team.insert("developer".to_owned(), text_agent.id.clone());
        bad_team.insert("ghost_slot".to_owned(), text_agent.id.clone());
        bad_team.insert("qa_reviewer".to_owned(), AgentId::from("agt_missing"));

        let eval_bad = evaluate_flow_binding(
            team_tpl,
            &bad_team,
            &agents,
            &all_installed_providers(),
            true,
        );
        assert!(!eval_bad.ready_to_run);
        assert!(
            eval_bad
                .validation_errors
                .iter()
                .any(|e| { e.field == "slot_assignments.ghost_slot" && e.code == "unknown_slot" })
        );
        assert!(eval_bad.validation_errors.iter().any(|e| {
            e.field == "slot_assignments.developer" && e.code == "incompatible_output_contract"
        }));
        assert!(
            eval_bad.validation_errors.iter().any(|e| {
                e.field == "slot_assignments.qa_reviewer" && e.code == "agent_not_found"
            })
        );
        // Unassigned `spec_writer` and `planner` are readiness issues, NOT save validation errors.
        assert!(
            !eval_bad
                .validation_errors
                .iter()
                .any(|e| e.code == "unassigned_slot")
        );
        let spec_slot = eval_bad
            .slot_readiness
            .iter()
            .find(|s| s.slot_key == "spec_writer");
        assert!(spec_slot.is_some_and(|s| {
            !s.valid && s.agent_id.is_none() && s.issues.iter().any(|i| i.code == "unassigned_slot")
        }));

        // 2. Fully valid Software Team binding has all slots valid, yet ready_to_run is false in SPEC-002.
        let mut good_team = HashMap::new();
        good_team.insert("spec_writer".to_owned(), text_agent.id.clone());
        good_team.insert("planner".to_owned(), data_agent.id.clone());
        good_team.insert("developer".to_owned(), code_agent.id.clone());
        good_team.insert("qa_reviewer".to_owned(), verdict_agent.id.clone());

        let eval_good_team = evaluate_flow_binding(
            team_tpl,
            &good_team,
            &agents,
            &all_installed_providers(),
            true,
        );
        assert!(eval_good_team.validation_errors.is_empty());
        assert!(eval_good_team.slot_readiness.iter().all(|s| s.valid));
        assert!(!eval_good_team.ready_to_run);

        // 3. Single Agent Flow with installed worker is ready_to_run = true.
        let mut single_assign = HashMap::new();
        single_assign.insert("worker".to_owned(), code_agent.id.clone());
        let eval_single_ok = evaluate_flow_binding(
            single_tpl,
            &single_assign,
            &agents,
            &all_installed_providers(),
            true,
        );
        assert!(eval_single_ok.validation_errors.is_empty());
        assert!(eval_single_ok.ready_to_run);

        // 4. Missing CLI provider: strict=true rejects save (validation_errors), strict=false only marks readiness invalid.
        let codex_missing = vec![
            detected_provider(CliProviderId::ClaudeCode, true),
            detected_provider(CliProviderId::Codex, false),
        ];
        let eval_strict =
            evaluate_flow_binding(single_tpl, &single_assign, &agents, &codex_missing, true);
        assert!(!eval_strict.ready_to_run);
        assert!(eval_strict.validation_errors.iter().any(|e| {
            e.field == "slot_assignments.worker" && e.code == "provider_not_installed"
        }));
        assert!(!eval_strict.slot_readiness[0].valid);

        let eval_lenient =
            evaluate_flow_binding(single_tpl, &single_assign, &agents, &codex_missing, false);
        assert!(!eval_lenient.ready_to_run);
        assert!(eval_lenient.validation_errors.is_empty());
        assert!(!eval_lenient.slot_readiness[0].valid);
        assert!(
            eval_lenient.slot_readiness[0]
                .issues
                .iter()
                .any(|i| i.code == "provider_not_installed")
        );

        // 5. Optional unassigned slot remains valid and ready_to_run stays true.
        let mut optional_tpl = single_tpl.clone();
        optional_tpl.role_slots.push(FlowRoleSlot {
            slot_key: "reviewer".to_owned(),
            label: "Optional Reviewer".to_owned(),
            description: "Optional second opinion".to_owned(),
            required_output: Some(OutputKind::Verdict),
            required: false,
        });
        let eval_optional = evaluate_flow_binding(
            &optional_tpl,
            &single_assign,
            &agents,
            &all_installed_providers(),
            true,
        );
        assert!(eval_optional.validation_errors.is_empty());
        assert!(eval_optional.ready_to_run);
        assert_eq!(eval_optional.slot_readiness.len(), 2);
        assert!(eval_optional.slot_readiness[1].valid);
        assert!(eval_optional.slot_readiness[1].issues.is_empty());

        // 6. CustomProgram agent assigned to a slot is rejected as unsupported_runtime_kind.
        let mut custom_agent = code_agent.clone();
        custom_agent.id = AgentId::from("agt_custom_py");
        custom_agent.runtime = AgentRuntimeConfig::CustomProgram {
            source_path: PathBuf::from("agent.py"),
            approved_hash: None,
            recognized_framework: None,
            enabled: false,
        };
        agents.insert(custom_agent.id.clone(), custom_agent.clone());
        let mut custom_assign = HashMap::new();
        custom_assign.insert("worker".to_owned(), custom_agent.id.clone());
        let eval_custom = evaluate_flow_binding(
            single_tpl,
            &custom_assign,
            &agents,
            &all_installed_providers(),
            false,
        );
        assert!(!eval_custom.ready_to_run);
        assert!(eval_custom.validation_errors.iter().any(|e| {
            e.field == "slot_assignments.worker" && e.code == "unsupported_runtime_kind"
        }));
    }

    #[test]
    fn build_single_agent_flow_graph_produces_valid_spec_001_graph() {
        let project = sample_project(
            "## Global rules\n- Keep tests deterministic.\n\n## Architecture guidelines\n\n## Working with the folders\n",
        );
        let agent = sample_agent(
            "agt_worker",
            "Doc Writer",
            CliProviderId::ClaudeCode,
            "claude-sonnet-4-6",
            Some(EffortLevel::High),
            OutputContract::Text {
                expected_files: vec!["docs/output.md".to_owned(), "../ignored.md".to_owned()],
            },
        );

        let graph = build_single_agent_flow_graph(
            &project,
            &agent,
            "Draft architecture notes",
            "/usr/local/bin/claude",
            vec!["--print".to_owned(), "{{prompt}}".to_owned()],
        );

        assert_eq!(validate_flow(&graph), Ok(()));
        assert_eq!(graph.nodes.len(), 2);
        assert_eq!(graph.edges.len(), 1);

        let worker_node = &graph.nodes[1];
        match &worker_node.kind {
            NodeKind::Harness {
                cli_bin,
                args_template,
                prompt_template,
                output_globs,
            } => {
                assert_eq!(cli_bin, "/usr/local/bin/claude");
                assert_eq!(args_template, &vec!["--print", "{{prompt}}"]);
                assert!(prompt_template.contains("You are a disciplined engineer."));
                assert!(prompt_template.contains("Keep tests deterministic."));
                assert!(prompt_template.contains("/workspace/prometheon"));
                assert!(prompt_template.contains("Draft architecture notes"));
                assert_eq!(output_globs, &vec!["docs/output.md".to_owned()]);
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::LoopController { .. } => {
                panic!("expected Harness worker node");
            }
        }

        // Empty main_prompt falls back to raw brief and Code contract yields empty output_globs.
        let mut code_agent = sample_agent(
            "agt_coder",
            "Coder",
            CliProviderId::Codex,
            "gpt-5.4",
            Some(EffortLevel::Medium),
            OutputContract::Code {
                check_command: None,
            },
        );
        if let AgentRuntimeConfig::CliHarness { main_prompt, .. } = &mut code_agent.runtime {
            main_prompt.clear();
        }
        let code_graph = build_single_agent_flow_graph(
            &project,
            &code_agent,
            "Fix parser edge case",
            "/usr/local/bin/codex",
            vec!["exec".to_owned(), "{{prompt}}".to_owned()],
        );
        assert_eq!(validate_flow(&code_graph), Ok(()));
        match &code_graph.nodes[1].kind {
            NodeKind::Harness {
                prompt_template,
                output_globs,
                ..
            } => {
                assert!(prompt_template.contains("Fix parser edge case"));
                assert!(output_globs.is_empty());
            }
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::LoopController { .. } => {
                panic!("expected Harness worker node");
            }
        }
    }
}
