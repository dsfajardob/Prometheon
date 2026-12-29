//! Project settings validation, code-flow detection, RAG strategy catalog, and fallback folding.

use std::collections::{BTreeMap, BTreeSet};

use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, FallbackList, FieldValidationError, FlowAgentBindingDef,
    FlowGraph, FlowNode, NodeId, NodeKind, OutputContract, OutputKind, OverrideLayer,
    ProjectSettings, RagStrategyInfo, StepId, documents_of_record_paths, is_safe_relative_path,
};

use crate::{custom_program::is_valid_env_var_name, flow_portability::collect_secret_pattern_hits};

use super::validation::field_err;

// ─── 7. PROJECT SETTINGS, CODE FLOW DETECTION & RAG STRATEGIES ──────────────

const MAX_PROJECT_NOTE_LIMIT: u32 = 100_000;

fn push_secret_hit_error(field: &str, value: &str, errors: &mut Vec<FieldValidationError>) {
    let hits = collect_secret_pattern_hits(value);
    if !hits.is_empty() {
        errors.push(field_err(
            field,
            "forbidden_secret",
            format!(
                "Field must not contain credentials or secret patterns ({})",
                hits.join(", ")
            ),
        ));
    }
}

/// Pure validator for [`ProjectSettings`], enforcing safe relative `documents_folder` paths,
/// bounded `note_limit` values, bare POSIX `env_names`, and zero-credential secret checks.
pub fn validate_project_settings(
    settings: &ProjectSettings,
) -> Result<(), Vec<FieldValidationError>> {
    let mut errors = Vec::new();

    if let Some(folder) = &settings.documents_folder {
        if !is_safe_relative_path(folder) {
            errors.push(field_err(
                "documents_folder",
                "invalid_relative_path",
                "Documents folder must be a safe relative path without '..' or absolute prefixes",
            ));
        }
        push_secret_hit_error("documents_folder", folder, &mut errors);
    }

    if let Some(limit) = settings.note_limit
        && (limit == 0 || limit > MAX_PROJECT_NOTE_LIMIT)
    {
        errors.push(field_err(
            "note_limit",
            "invalid_note_limit",
            format!("Note limit must be between 1 and {MAX_PROJECT_NOTE_LIMIT}"),
        ));
    }

    if let Some(env_names) = &settings.env_names {
        for (idx, name) in env_names.iter().enumerate() {
            let field = format!("env_names[{idx}]");
            if !is_valid_env_var_name(name) {
                errors.push(field_err(
                    field.as_str(),
                    "invalid_env_name",
                    format!(
                        "Environment variable name '{name}' must be a bare ASCII identifier without '=' or whitespace"
                    ),
                ));
            }
            push_secret_hit_error(&field, name, &mut errors);
        }
    }

    if let Some(git_name) = &settings.git_name {
        push_secret_hit_error("git_name", git_name, &mut errors);
    }
    if let Some(git_email) = &settings.git_email {
        push_secret_hit_error("git_email", git_email, &mut errors);
    }
    if let Some(patterns) = &settings.clean_code_patterns {
        for (idx, pattern) in patterns.iter().enumerate() {
            push_secret_hit_error(&format!("clean_code_patterns[{idx}]"), pattern, &mut errors);
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn is_flow_node_disabled(node: &FlowNode, disabled_nodes: &BTreeSet<NodeId>) -> bool {
    let ui = node.ui_meta.as_ref();
    let override_disabled = matches!(
        &node.kind,
        NodeKind::Agent {
            overrides: Some(ov),
            ..
        } if ov.enabled == Some(false)
    );
    disabled_nodes.contains(&node.id)
        || ui.is_some_and(|m| {
            m.enabled == Some(false)
                || m.override_patch
                    .as_ref()
                    .is_some_and(|o| o.enabled == Some(false))
        })
        || override_disabled
}

/// Purely determines whether `graph` declares or actively produces [`OutputKind::Code`]
/// via declarative step metadata, active `Agent` nodes/profiles, or active `Code` nodes.
#[must_use]
pub fn flow_outputs_code(
    graph: &FlowGraph,
    agents: &BTreeMap<AgentId, AgentProfile>,
    disabled_nodes: &BTreeSet<NodeId>,
) -> bool {
    if graph.ui_meta.as_ref().is_some_and(|meta| {
        meta.turns
            .iter()
            .any(|turn| turn.output_kind == Some(OutputKind::Code))
    }) {
        return true;
    }

    graph
        .nodes
        .iter()
        .filter(|node| !is_flow_node_disabled(node, disabled_nodes))
        .any(|node| match &node.kind {
            NodeKind::Agent {
                agent_id,
                required_output,
                ..
            } => {
                *required_output == Some(OutputKind::Code)
                    || node
                        .ui_meta
                        .as_ref()
                        .and_then(|meta| meta.turn_tasks.as_ref())
                        .is_some_and(|tasks| {
                            tasks
                                .iter()
                                .any(|task| task.output_kind == Some(OutputKind::Code))
                        })
                    || agent_id
                        .as_ref()
                        .and_then(|id| agents.get(id))
                        .is_some_and(|profile| {
                            matches!(profile.output_contract, OutputContract::Code { .. })
                        })
            }
            NodeKind::Code {
                output_kind,
                writes_code,
                ..
            } => *output_kind == OutputKind::Code || *writes_code,
            NodeKind::SubFlow { output_kind, .. } => *output_kind == OutputKind::Code,
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::Harness { .. }
            | NodeKind::LoopController { .. }
            | NodeKind::Router { .. } => false,
        })
}

/// The documents of record a step's own agents declare now (`OutputContract::Text` files),
/// which a passing step check may lock. `agents` are the known agents; one not found declares
/// none.
#[must_use]
pub fn step_documents_of_record(
    bindings: &[FlowAgentBindingDef],
    step_id: &StepId,
    agents: &[AgentProfile],
) -> Vec<String> {
    documents_of_record_paths(
        bindings
            .iter()
            .filter(|binding| binding.turn_id.as_ref() == Some(step_id))
            .filter_map(|binding| binding.agent_id.as_ref())
            .filter_map(|id| agents.iter().find(|agent| &agent.id == id))
            .map(|agent| &agent.output_contract),
    )
}

/// Validates whether a session may run without scoped project folders.
/// Folderless sessions are permitted only when the flow does not produce code.
pub fn validate_folderless_session(
    has_scoped_folders: bool,
    flow_returns_code: bool,
) -> Result<(), String> {
    if !has_scoped_folders && flow_returns_code {
        return Err(
            "Flows that produce code require at least one scoped project folder".to_owned(),
        );
    }
    Ok(())
}

/// Returns the deterministic catalog of retrieval strategies and their host availability.
#[must_use]
pub fn list_rag_strategies(
    local_embeddings_available: bool,
    graph_rag_plugin_enabled: bool,
) -> Vec<RagStrategyInfo> {
    [
        ("none", "None", "Disable retrieval-augmented context and rely only on explicit project files and prompts.", true, ""),
        ("fts", "Keyword Search (FTS)", "Local full-text keyword search across project notes and documents without external models.", true, ""),
        ("embeddings", "Local Embeddings", "Semantic vector similarity search across indexed project documents and notes.", local_embeddings_available, "No local embeddings model or vector index runtime is available on this host."),
        ("graph_rag", "Graph RAG", "Entity and relationship graph retrieval powered by the Graph RAG library plugin.", graph_rag_plugin_enabled, "Enable the Graph RAG plugin in the Library to use graph-based retrieval."),
    ]
    .into_iter()
    .map(|(id, label, description, available, reason)| RagStrategyInfo {
        id: id.to_owned(),
        label: label.to_owned(),
        description: description.to_owned(),
        available,
        unavailable_reason: (!available).then(|| reason.to_owned()),
    })
    .collect()
}

/// An agent's typed fallbacks and whether it may move while it judges, every layer applied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedFallbacks {
    pub fallbacks: FallbackList,
    pub fallback_when_judging: bool,
}

/// Folds the override layers over the agent's own fallbacks in [`OverrideLayer`] order: a
/// layer that sets a list replaces the one below, and so does a layer that sets the judging
/// switch.
#[must_use]
pub fn resolve_agent_fallbacks(
    profile: &AgentProfile,
    layers: &[(OverrideLayer, &AgentOverride)],
) -> ResolvedFallbacks {
    let ui = profile.ui_meta.as_ref();
    let mut fallbacks = ui.and_then(|m| m.fallbacks.as_ref());
    let mut fallback_when_judging = ui.is_some_and(|m| m.fallback_when_judging);
    let mut sorted = layers.to_vec();
    sorted.sort_by_key(|(layer, _)| *layer);
    for (_, ov) in sorted {
        if let Some(list) = &ov.fallbacks {
            fallbacks = Some(list);
        }
        if let Some(judging) = ov.fallback_when_judging {
            fallback_when_judging = judging;
        }
    }
    ResolvedFallbacks {
        fallbacks: fallbacks.cloned().unwrap_or_default(),
        fallback_when_judging,
    }
}
