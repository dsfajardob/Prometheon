#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use flow_contracts::{
    AgentConfigFile, AgentId, AgentProfile, DashboardPinSource, FLOW_FILE_SCHEMA_VERSION,
    FieldValidationError, FlowAppetitePolicy, FlowConfigFile, FlowConfigFileDocument,
    FlowEngineBackend, FlowGraph, FlowGraphUiMeta, FlowId, FlowNode, FlowRoundDef, FlowSettings,
    FlowTemplateListEntry, FlowTurnDef, FlowValue, HarnessDescriptor, HarnessId,
    ImportFlowResponse, ImportQuarantineReport, InstantiateTemplateRequest,
    InstantiateTemplateResponse, MAX_CHECK_RETRIES, NodeId, NodeKind, NodePosition, OutputContract,
    OutputKind, PluginId, ProjectSettingsFile, QUESTIONS_PER_ASKING_MAX, RouterBranchRule, StepId,
    ValidateFlowResponse, ValidationError, WorkspacePaths, YoloConfig, default_ports_for_kind,
    documents_of_record_paths, generate_prefixed_ulid, now_utc_ms,
};
use flow_contracts::{FrozenTreeFlow, MAX_CHILD_DEPTH, MAX_TREE_FLOWS, ValidationDiagnostic};
use flow_engine::session_engine::tree::{lookup_frozen_flow, resolve_frozen_tree};
use flow_engine::subflow_validation::{flow_uses, subflow_given_warnings, validate_subflow_tree};
use flow_engine::{
    TemplateInstantiateError, TemplateInstantiationInput, TurnRoundFlowEngine, ValidationContext,
    conditions::{ConditionError, parse_condition},
    plan_template_instantiation, prepare_flow_export, quarantine_imported_flow_with_switches,
    session_engine::spec_check::protectable_documents,
    validate_authored_flow, validate_flow_diagnostics,
};
use serde::Deserialize;

use crate::{
    agent_configs::{
        agent_profile_from_config_file, persist_global_agent_config_file_first,
        preconfigured_flow_template_configs_from,
    },
    db::DaemonDb,
    definitions::{
        atomic_write_file, collect_definition_sources, content_hash, definition_sort_key,
        ensure_flow_config_cli_ids, ensure_flow_graph_cli_ids, ensure_no_secret, json_stem,
        load_agent_definition_entries_from, load_flow_definition_entries_from, parse_json_defs,
        rollback_file, validate_definition_source, write_legacy_export_file,
    },
    error::{DaemonError, Spec002ApiError},
    plugin_definitions,
    routes::AppState,
    stored_files::definition_file_body,
    workspace_stores::{WorkspaceLookup, is_blank_or_relative_path},
};

pub const FLOWS_SUBDIR: &str = "flows";
pub const FLOW_TEMPLATES_SUBDIR: &str = "flow-templates";
pub(crate) const FLOW_TEMPLATES_SEEDED_MARKER: &str = ".seeded";
const FLOW_TEMPLATES_SEEDED_V2_HEADER: &str = "seeded-v2";
const FLOW_TEMPLATES_SEEDED_V3_HEADER: &str = "seeded-v3";
const FLOW_TEMPLATES_LAYOUT_V5_MARKER: &str = ".layout-v5";

/// Validates that `flow_id` contains only safe ASCII alphanumeric, `_`, or `-` characters,
/// preventing directory traversal in config file paths.
pub fn validate_safe_flow_id(flow_id: &FlowId) -> std::io::Result<&str> {
    let raw = flow_id.as_str();
    if !raw.is_empty()
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        Ok(raw)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("Invalid flow id '{raw}' for config file path"),
        ))
    }
}

fn safe_stem_or_sanitized(flow_id: &FlowId) -> String {
    match validate_safe_flow_id(flow_id) {
        Ok(valid) => valid.to_owned(),
        Err(_) => {
            let sanitized: String = flow_id
                .as_str()
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            if sanitized.is_empty() {
                "invalid_flow".to_owned()
            } else {
                sanitized
            }
        }
    }
}

/// Returns `{data_dir}/flows/{flow_id}.json`, neutralizing unsafe characters.
#[must_use]
pub fn flow_config_path(data_dir: &Path, flow_id: &FlowId) -> PathBuf {
    let safe_stem = safe_stem_or_sanitized(flow_id);
    data_dir
        .join(FLOWS_SUBDIR)
        .join(format!("{safe_stem}.json"))
}

/// Returns `{data_dir}/flow-templates/{template_id}.json`, neutralizing unsafe characters.
#[must_use]
pub fn flow_template_config_path(data_dir: &Path, template_id: &FlowId) -> PathBuf {
    let safe_stem = safe_stem_or_sanitized(template_id);
    data_dir
        .join(FLOW_TEMPLATES_SUBDIR)
        .join(format!("{safe_stem}.json"))
}

fn map_safe_id_err(err: std::io::Error) -> DaemonError {
    if err.kind() == std::io::ErrorKind::InvalidInput {
        DaemonError::BadRequest(err.to_string())
    } else {
        DaemonError::Io(err)
    }
}

/// Validates a [`FlowGraph`] once before persisting it to disk and SQLite (zero-credential
/// check, flag-safe override CLI IDs, and authored graph validation).
pub(crate) fn validate_flow_for_write(graph: &FlowGraph) -> Result<(), DaemonError> {
    ensure_no_secret(graph)?;
    ensure_flow_graph_cli_ids(graph)?;
    let cap = graph
        .ui_meta
        .as_ref()
        .and_then(|m| m.max_questions_per_asking);
    check_question_cap(cap.map(|cap| cap.get().into()).as_ref())?;
    validate_authored_flow(graph).map_err(DaemonError::Validation)?;
    check_router_routes(graph.nodes.iter().filter_map(|node| match &node.kind {
        NodeKind::Router { routes, .. } => Some((&node.id, routes.as_slice())),
        NodeKind::Start {}
        | NodeKind::End {}
        | NodeKind::Input { .. }
        | NodeKind::Agent { .. }
        | NodeKind::Code { .. }
        | NodeKind::Harness { .. }
        | NodeKind::LoopController { .. }
        | NodeKind::SubFlow { .. } => None,
    }))?;
    let checked = graph.ui_meta.as_ref().is_some_and(|meta| {
        meta.turns.iter().any(|turn| {
            turn.check_by.is_some()
                || turn.max_check_retries.is_some()
                || turn.protected_documents.is_some()
                || turn.forbid_protected_doc_edits.is_some()
        })
    });
    let has_default_pins = graph
        .ui_meta
        .as_ref()
        .and_then(|meta| meta.default_pins.as_ref())
        .is_some();
    if checked || has_default_pins {
        let extracted = TurnRoundFlowEngine.extract_config_file(graph, false)?;
        if checked {
            validate_step_checks(&extracted)?;
        }
        if has_default_pins {
            validate_default_pins(&extracted)?;
        }
    }
    validate_default_responder(
        (graph.ui_meta.as_ref()).and_then(|meta| meta.default_responder_agent_id.as_ref()),
    )
}

/// `default_responder_agent_id` must be a safe agent id. Whether that agent exists is not
/// checked: a flow may be written before its agents, and one that names nobody known falls back
/// to the app's coordinator.
fn validate_default_responder(agent_id: Option<&AgentId>) -> Result<(), DaemonError> {
    match agent_id {
        Some(id) if crate::agent_configs::validate_safe_agent_id(id).is_err() => {
            Err(DaemonError::Unprocessable(format!(
                "default_responder_agent_id '{id}' must be a safe agent id (letters, digits, '_' and '-')"
            )))
        }
        Some(_) | None => Ok(()),
    }
}

/// Refuses a flow's `max_questions_per_asking` outside 1 to [`QUESTIONS_PER_ASKING_MAX`], naming
/// the field. A flow file is checked as JSON before it is parsed as well: a zero never parses
/// (`NonZeroU32`), and the parser's refusal would not name the field.
fn check_question_cap(cap: Option<&serde_json::Value>) -> Result<(), DaemonError> {
    let max = u64::from(QUESTIONS_PER_ASKING_MAX);
    match cap {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(cap) if cap.as_u64().is_some_and(|n| (1..=max).contains(&n)) => Ok(()),
        Some(cap) => Err(DaemonError::Unprocessable(format!(
            "max_questions_per_asking must be an integer from 1 to {max} (got {cap})"
        ))),
    }
}

/// Validates declarative `default_pins` on a flow config: unique non-empty names, non-blank
/// optional label/unit, and valid KPI / step / node output sources.
fn validate_default_pins(config: &FlowConfigFile) -> Result<(), DaemonError> {
    let Some(pins) = &config.default_pins else {
        return Ok(());
    };
    let turn_ids: HashSet<&str> = config.turns.iter().map(|t| t.id.as_str()).collect();
    let producing_node_ids: HashSet<&str> = config
        .agents
        .iter()
        .map(|a| a.node_id.as_str())
        .chain(config.loops.iter().map(|l| l.node_id.as_str()))
        .chain(config.routers.iter().flatten().map(|r| r.node_id.as_str()))
        .chain(
            config
                .code_nodes
                .iter()
                .flatten()
                .map(|c| c.node_id.as_str()),
        )
        .collect();
    let mut seen_names: HashSet<&str> = HashSet::with_capacity(pins.len());
    for (idx, pin) in pins.iter().enumerate() {
        let name = pin.name.trim();
        if name.is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "default_pins[{idx}].name must not be empty"
            )));
        }
        if !seen_names.insert(name) {
            return Err(DaemonError::Unprocessable(format!(
                "Duplicate default_pins name '{name}'"
            )));
        }
        if pin.label.as_deref().is_some_and(|l| l.trim().is_empty()) {
            return Err(DaemonError::Unprocessable(format!(
                "default_pins '{name}' label must not be empty"
            )));
        }
        if pin.unit.as_deref().is_some_and(|u| u.trim().is_empty()) {
            return Err(DaemonError::Unprocessable(format!(
                "default_pins '{name}' unit must not be empty"
            )));
        }
        match &pin.source {
            DashboardPinSource::Kpi { kpi_name } => {
                if kpi_name.trim().is_empty() {
                    return Err(DaemonError::Unprocessable(format!(
                        "default_pins '{name}' source.kpi_name must not be empty"
                    )));
                }
            }
            DashboardPinSource::StepOutput {
                step_id,
                field_path,
            } => {
                if !turn_ids.contains(step_id.as_str()) {
                    return Err(DaemonError::Unprocessable(format!(
                        "default_pins '{name}' references unknown step_id '{step_id}'"
                    )));
                }
                if field_path.trim().is_empty() {
                    return Err(DaemonError::Unprocessable(format!(
                        "default_pins '{name}' source.field_path must not be empty"
                    )));
                }
            }
            DashboardPinSource::NodeOutput {
                node_id,
                field_path,
            } => {
                if !producing_node_ids.contains(node_id.as_str()) {
                    return Err(DaemonError::Unprocessable(format!(
                        "default_pins '{name}' references unknown node_id '{node_id}'"
                    )));
                }
                if field_path.trim().is_empty() {
                    return Err(DaemonError::Unprocessable(format!(
                        "default_pins '{name}' source.field_path must not be empty"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Refuses step check fields that point nowhere: a `check_by` that is not an agent node of the
/// flow answering with a verdict, a retry cap above [`MAX_CHECK_RETRIES`], the other check
/// fields without a checker, and a protected document that is not one concrete file inside the
/// documents folder (the rule of [`documents_of_record_paths`]). The error names the field.
fn validate_step_checks(config: &FlowConfigFile) -> Result<(), DaemonError> {
    for turn in &config.turns {
        let tid = turn.id.as_str();
        if let Some(checker) = &turn.check_by {
            let Some(agent) = config.agents.iter().find(|a| &a.node_id == checker) else {
                return refuse_step(
                    tid,
                    "check_by",
                    &format!("names unknown agent node '{checker}'"),
                );
            };
            let step_kind = || {
                let step = config
                    .turns
                    .iter()
                    .find(|t| agent.turn_id.as_ref() == Some(&t.id));
                step.and_then(|t| t.output_kind)
            };
            if agent.output_kind.or_else(step_kind) != Some(OutputKind::Verdict) {
                return refuse_step(
                    tid,
                    "check_by",
                    &format!("names '{checker}', which outputs no Verdict"),
                );
            }
        }
        let needs_checker = [
            ("max_check_retries", turn.max_check_retries.is_some()),
            ("protected_documents", turn.protected_documents.is_some()),
            (
                "forbid_protected_doc_edits",
                turn.forbid_protected_doc_edits.is_some(),
            ),
        ];
        if let Some((field, _)) = needs_checker
            .iter()
            .find(|(_, set)| *set && turn.check_by.is_none())
        {
            return refuse_step(tid, field, "needs check_by");
        }
        if turn
            .max_check_retries
            .is_some_and(|cap| cap.get() > MAX_CHECK_RETRIES)
        {
            return refuse_step(
                tid,
                "max_check_retries",
                &format!("must be at most {MAX_CHECK_RETRIES}"),
            );
        }
        for path in turn.protected_documents.iter().flatten() {
            let one = OutputContract::Text {
                expected_files: vec![path.clone()],
            };
            if documents_of_record_paths([&one]).is_empty() {
                return refuse_step(
                    tid,
                    "protected_documents",
                    &format!(
                        "path '{path}' must name one file inside the documents folder, not a pattern"
                    ),
                );
            }
        }
    }
    Ok(())
}

/// Refuses a protected document that its own step may not protect
/// ([`protectable_documents`]): neither a document of record its agents declare (`agents` are
/// the known agents; one not found declares none) nor an exact path its agent nodes capture.
fn validate_protected_documents_declared(
    config: &FlowConfigFile,
    agents: &[AgentProfile],
) -> Result<(), DaemonError> {
    for turn in &config.turns {
        let Some(protected) = &turn.protected_documents else {
            continue;
        };
        let declared =
            flow_engine::project_rules::step_documents_of_record(&config.agents, &turn.id, agents);
        let nodes = (config.agents.iter()).filter(|a| a.turn_id.as_ref() == Some(&turn.id));
        let captured = nodes.flat_map(|a| a.output_globs.iter().flatten());
        let may = protectable_documents(&declared, captured);
        if let Some(path) = protected.iter().find(|path| !may.contains(path)) {
            return refuse_step(
                turn.id.as_str(),
                "protected_documents",
                &format!(
                    "path '{path}' is not a document of record this step declares or captures by an exact path"
                ),
            );
        }
    }
    Ok(())
}

/// Refuses a router route condition that is off the condition whitelist or does not parse
/// ([`parse_condition`]). The same prefix and whitelist text as the router check of
/// `packages/domain/src/definitionRegistry.ts` and `scripts/sync-definitions.mjs`. A blank
/// condition means "always" and passes. An owner route reads a card as the router reads an
/// output: `tag` is the card's tag and `card.folder_id` its folder.
fn check_router_routes<'a>(
    routers: impl IntoIterator<Item = (&'a NodeId, &'a [RouterBranchRule])>,
) -> Result<(), DaemonError> {
    for (node_id, routes) in routers {
        for route in routes {
            let Some(raw) = route.when.as_deref().filter(|w| !w.trim().is_empty()) else {
                continue;
            };
            let problem = match parse_condition(raw) {
                Err(ConditionError::TooLong { len, max }) => {
                    format!("is {len} characters long; at most {max}")
                }
                Err(ConditionError::UnknownIdentifier { name }) => {
                    format!("uses unknown name '{name}'")
                }
                Err(ConditionError::UnknownOperator { op }) => {
                    format!("uses unknown operator '{op}'")
                }
                Err(ConditionError::Syntax { message }) => format!("is not valid: {message}"),
                Err(ConditionError::Empty) | Ok(_) => continue,
            };
            return Err(DaemonError::Unprocessable(format!(
                "Router '{node_id}' route '{}' condition {problem}",
                route.id
            )));
        }
    }
    Ok(())
}

fn refuse_step(tid: &str, field: &str, why: &str) -> Result<(), DaemonError> {
    Err(DaemonError::Unprocessable(format!(
        "Turn '{tid}' {field} {why}"
    )))
}

/// Reads `<workspace>/.prometheon/settings.json` strictly read-only and returns node IDs
/// disabled for `flow_id`. Missing or unreadable settings files yield an empty set.
pub(crate) async fn read_disabled_nodes_for_flow(
    settings_path: &Path,
    flow_id: &FlowId,
) -> BTreeSet<NodeId> {
    let settings: ProjectSettingsFile = tokio::fs::read_to_string(settings_path)
        .await
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    settings
        .disabled_nodes
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| &entry.flow_id == flow_id)
        .map(|entry| entry.node_id)
        .collect()
}

async fn collect_workspace_project_agents(
    state: &AppState,
    ws_roots: &[PathBuf],
    disabled_flow_id: Option<&FlowId>,
) -> Result<(Vec<AgentProfile>, BTreeSet<NodeId>), DaemonError> {
    let mut project_agents = Vec::new();
    let mut disabled_nodes = BTreeSet::new();
    if ws_roots.is_empty() {
        return Ok((project_agents, disabled_nodes));
    }
    let entries = state
        .db
        .list_workspaces()
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?;
    for raw_root in ws_roots {
        let canonical_root = tokio::fs::canonicalize(raw_root)
            .await
            .unwrap_or_else(|_| raw_root.clone());
        for entry in &entries {
            let entry_canonical = tokio::fs::canonicalize(&entry.root_path)
                .await
                .unwrap_or_else(|_| entry.root_path.clone());
            if entry.root_path == *raw_root || entry_canonical == canonical_root {
                if let WorkspaceLookup::Open(store) =
                    state.workspaces.lookup(&entry.root_path).await?
                {
                    project_agents.extend(
                        store
                            .db()
                            .list_project_agents(&entry.id)
                            .await
                            .map_err(|err| DaemonError::Database(err.to_string()))?,
                    );
                }
                break;
            }
        }
        if let Some(flow_id) = disabled_flow_id {
            let settings_path = WorkspacePaths::of(&canonical_root).settings_file;
            disabled_nodes.extend(read_disabled_nodes_for_flow(&settings_path, flow_id).await);
        }
    }
    Ok((project_agents, disabled_nodes))
}

/// Runs [`validate_flow_diagnostics`] against daemon state strictly read-only (using cached
/// harness detections, stored agents, and optional workspace project agents / disabled-node
/// overrides without spawning CLI probes or mutating disk/DB).
pub(crate) async fn validate_flow_graph_with_state(
    state: &AppState,
    graph: &FlowGraph,
) -> Result<ValidateFlowResponse, DaemonError> {
    let mut agents: BTreeMap<AgentId, AgentProfile> = state
        .db
        .list_agents()
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?
        .into_iter()
        .map(|profile| (profile.id.clone(), profile))
        .collect();

    let ws_roots: Vec<PathBuf> = graph
        .nodes
        .iter()
        .filter_map(|node| {
            let NodeKind::Input {
                value: FlowValue::Workspace(snap),
            } = &node.kind
            else {
                return None;
            };
            (!is_blank_or_relative_path(&snap.repo_root)).then(|| snap.repo_root.clone())
        })
        .collect();

    let (project_agents, disabled_nodes) =
        collect_workspace_project_agents(state, &ws_roots, Some(&graph.id)).await?;
    for profile in project_agents {
        agents.insert(profile.id.clone(), profile);
    }

    let harnesses: BTreeMap<HarnessId, HarnessDescriptor> = state
        .harness_registry
        .descriptors()
        .into_iter()
        .map(|desc| (desc.harness_id.clone(), desc))
        .collect();
    let installed_harnesses: BTreeSet<HarnessId> = state
        .detection_cache
        .get()
        .await
        .into_iter()
        .filter(|det| det.installed)
        .map(|det| det.harness_id)
        .collect();

    let ctx = ValidationContext {
        agents: &agents,
        harnesses: &harnesses,
        installed_harnesses: &installed_harnesses,
        disabled_nodes: &disabled_nodes,
    };
    let mut response = validate_flow_diagnostics(graph, &ctx);
    // A graph that is no flow file yet has its own errors above.
    if (graph.nodes.iter()).any(|n| matches!(n.kind, NodeKind::SubFlow { .. }))
        && let Ok(config) = TurnRoundFlowEngine.extract_config_file(graph, false)
    {
        let loaded = load_subflow_tree(&state.db, &state.data_dir, &config).await?;
        let load = |id: &FlowId, at: Option<NonZeroU32>| loaded.get(&(id.clone(), at));
        let found = validate_subflow_tree(&config, &load);
        response.valid &= found.is_empty();
        response.errors.extend(found);
        // A value a step hands that its flow does not take is only a warning (HANDOVER-03C).
        response
            .warnings
            .extend(subflow_given_warnings(&config, &load));
    }
    Ok(response)
}

/// A flow as a flow step names it: its id and the version it pins, if any.
pub(crate) type FlowAt = (FlowId, Option<NonZeroU32>);

/// The flow a flow step names: at `pinned`, that version of its history; else as it is now (a
/// created flow, else a template). `None` when there is none.
pub(crate) async fn load_flow_at(
    db: &DaemonDb,
    data_dir: &Path,
    (flow_id, pinned): &FlowAt,
) -> Result<Option<FlowConfigFile>, DaemonError> {
    if let Some(rev) = pinned {
        let dir = crate::definition_history::flow_history_dir(data_dir, flow_id).ok();
        let kept = dir.and_then(|d| crate::definition_history::stored_version(&d, rev.get()));
        let restored = kept.map(|v| compile_restored_flow_config(flow_id, v.definition));
        return Ok(restored.transpose()?.map(|(config, _)| config));
    }
    if let Some(graph) = db.get_flow(flow_id).await? {
        let doc = load_flow_config_document(data_dir, &graph).await?;
        return Ok(Some(doc.config));
    }
    match load_flow_template_config_document(data_dir, flow_id).await {
        Ok(doc) => Ok(Some(doc.config)),
        Err(DaemonError::NotFound(_)) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Every flow of the tree below `top` (itself included), read level by level as far as its
/// checks look: one level past the deepest allowed, one flow past the most allowed.
async fn load_subflow_tree(
    db: &DaemonDb,
    data_dir: &Path,
    top: &FlowConfigFile,
) -> Result<BTreeMap<FlowAt, FlowConfigFile>, DaemonError> {
    let mut loaded = BTreeMap::from([((top.flow_id.clone(), None), top.clone())]);
    let mut level = vec![top.clone()];
    for _ in 0..=MAX_CHILD_DEPTH {
        let mut next = Vec::new();
        for (_, id, pinned) in level.iter().flat_map(flow_uses) {
            let at = (id.clone(), pinned);
            if loaded.len() <= MAX_TREE_FLOWS + 1
                && !loaded.contains_key(&at)
                && let Some(flow) = load_flow_at(db, data_dir, &at).await?
            {
                loaded.insert(at, flow.clone());
                next.push(flow);
            }
        }
        level = next;
    }
    Ok(loaded)
}

/// What is wrong with the tree of flows `flow`'s steps run, checked when it is saved and by
/// `/validate`; nothing for a flow without a flow step.
pub(crate) async fn check_subflow_tree(
    db: &DaemonDb,
    data_dir: &Path,
    flow: &FlowConfigFile,
) -> Result<Vec<ValidationDiagnostic>, DaemonError> {
    if flow_uses(flow).is_empty() {
        return Ok(Vec::new());
    }
    let loaded = load_subflow_tree(db, data_dir, flow).await?;
    let found = validate_subflow_tree(flow, &|id, at| loaded.get(&(id.clone(), at)));
    Ok(found)
}

/// [`check_subflow_tree`] for `flows`, written together (a bundle, a Builder draft): a flow step
/// finds a flow of `flows` as it is about to be written (at a pin `pinned` names, the flow it
/// gives), else a saved one; refused (422) on the first problem, before anything is written.
pub(crate) async fn refuse_broken_flow_trees(
    db: &DaemonDb,
    data_dir: &Path,
    flows: &[FlowConfigFile],
    pinned: Vec<(FlowAt, FlowConfigFile)>,
) -> Result<(), DaemonError> {
    let mut loaded = BTreeMap::new();
    for flow in flows.iter().filter(|f| !flow_uses(f).is_empty()) {
        loaded.extend(load_subflow_tree(db, data_dir, flow).await?);
    }
    loaded.extend((flows.iter()).map(|f| ((f.flow_id.clone(), None), f.clone())));
    loaded.extend(pinned);
    for flow in flows {
        refuse_first(validate_subflow_tree(flow, &|id, at| {
            loaded.get(&(id.clone(), at))
        }))?;
    }
    Ok(())
}

/// The first problem of `found` (each is an error) as a refusal (422).
fn refuse_first(found: Vec<ValidationDiagnostic>) -> Result<(), DaemonError> {
    let first = found.into_iter().next();
    first.map_or(Ok(()), |d| Err(DaemonError::Unprocessable(d.message)))
}

/// Every flow the tree of `top` runs, as its top session freezes them at its start
/// (`SessionLaunchSnapshot.tree_flows`), the set checked again as a tree.
pub(crate) async fn freeze_subflow_tree(
    db: &DaemonDb,
    data_dir: &Path,
    top: &FlowConfigFile,
) -> Result<Vec<FrozenTreeFlow>, DaemonError> {
    let loaded = load_subflow_tree(db, data_dir, top).await?;
    let frozen = resolve_frozen_tree(top, |id, at| loaded.get(&(id.clone(), at)).cloned());
    let frozen = frozen.map_err(DaemonError::Unprocessable)?;
    let found = validate_subflow_tree(top, &|id, at| lookup_frozen_flow(&frozen, id, at));
    refuse_first(found)?;
    Ok(frozen)
}

/// The settings of a stored flow file (its current text, if any); None when it has none.
pub(crate) fn stored_flow_settings(stored_file: Option<&str>) -> Option<FlowSettings> {
    stored_file
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|mut value| value.get_mut("settings").map(serde_json::Value::take))
        .and_then(|value| serde_json::from_value::<FlowSettings>(value).ok())
}

/// The appetite policy of a stored flow file (its current text, if any); None when it has none.
/// It travels with the file like its settings: the graph does not carry it.
pub(crate) fn stored_flow_appetite(stored_file: Option<&str>) -> Option<FlowAppetitePolicy> {
    stored_file
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|mut value| value.get_mut("appetite").map(serde_json::Value::take))
        .and_then(|value| serde_json::from_value::<FlowAppetitePolicy>(value).ok())
}

/// The `definition_version` of a stored flow or agent file (its current text, if any); None when
/// it has none. A write whose config carries no version keeps this one.
pub(crate) fn stored_definition_version(stored_file: Option<&str>) -> Option<NonZeroU32> {
    stored_file
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .and_then(|mut value| {
            value
                .get_mut("definition_version")
                .map(serde_json::Value::take)
        })
        .and_then(|value| flow_contracts::deserialize_definition_version(value).ok())
        .flatten()
}

/// What a flow file carries that its graph does not: the settings beyond the YOLO part, the
/// appetite policy and the definition version. Taken from the file a flow is made from (import,
/// duplicate, template, restored version), or else from the stored file being written over.
pub(crate) struct FlowFileSource {
    pub(crate) settings: Option<FlowSettings>,
    pub(crate) appetite: Option<FlowAppetitePolicy>,
    pub(crate) definition_version: Option<NonZeroU32>,
}

impl FlowFileSource {
    /// The settings (whole), the appetite policy and the definition version of `config`.
    pub(crate) fn of(config: &FlowConfigFile) -> Self {
        Self {
            settings: Some(config.settings.clone().unwrap_or_default()),
            appetite: config.appetite,
            definition_version: config.definition_version,
        }
    }

    /// The settings, the appetite policy and the definition version of a stored flow file's text.
    pub(crate) fn stored(stored_file: Option<&str>) -> Self {
        Self {
            settings: stored_flow_settings(stored_file),
            appetite: stored_flow_appetite(stored_file),
            definition_version: stored_definition_version(stored_file),
        }
    }
}

/// Raise when what the `flows` index keeps of a flow file changes (`2`: the graph carries the
/// flow's default YOLO switches). It is mixed into the hash stored with each row, so a row indexed
/// before the change no longer matches its file and is brought up to date once at start.
const FLOW_INDEX_VERSION: &str = "flow-index-2";

/// The hash the `flows` index keeps for a flow file's text `body`.
pub(crate) fn flow_index_hash(body: &str) -> String {
    content_hash(&format!("{FLOW_INDEX_VERSION}\n{body}"))
}

/// [`flow_index_hash`] mixed with installed plugins' declared `agent_switches` signature so
/// legacy flow files indexed before a switch plugin was installed re-index and migrate on install.
pub(crate) fn flow_index_hash_for(data_dir: &Path, body: &str) -> String {
    let sig = crate::plugin_context::installed_plugin_switches_signature(data_dir);
    if sig.is_empty() {
        flow_index_hash(body)
    } else {
        content_hash(&format!("{FLOW_INDEX_VERSION}\n{body}\n#switches:{sig}"))
    }
}

/// Puts the YOLO switches of `settings` on `graph` (`FlowGraphUiMeta::default_yolo`), the way
/// compiling a flow file with those settings does.
pub(crate) fn set_graph_default_yolo(graph: &mut FlowGraph, settings: Option<&FlowSettings>) {
    let yolo = settings
        .map(|s| YoloConfig {
            auto_resolve_gates: s.auto_resolve_gates.clone(),
            auto_answer_questions: s.auto_answer_questions,
        })
        .filter(|yolo| *yolo != YoloConfig::default());
    match (&mut graph.ui_meta, yolo) {
        (Some(meta), yolo) => meta.default_yolo = yolo,
        (None, Some(yolo)) => {
            graph.ui_meta = Some(FlowGraphUiMeta {
                default_yolo: Some(yolo),
                unapproved_write_switch_node_ids: None,
                ..FlowGraphUiMeta::default()
            });
        }
        (None, None) => {}
    }
}

/// The flow file to write for `graph`. A graph carries only the YOLO part of the flow's
/// settings, so the other settings (rounds cap, delivery, commit author) come from `base`: the
/// stored file being written over, or the file a flow is imported or duplicated from. The YOLO
/// switches are the graph's. The appetite policy and the definition version come from the same
/// place as `base`.
pub(crate) fn flow_config_for_save(
    graph: &FlowGraph,
    source: FlowFileSource,
) -> Result<FlowConfigFile, DaemonError> {
    let mut config = TurnRoundFlowEngine.extract_config_file(graph, false)?;
    config.appetite = source.appetite;
    config.definition_version = source.definition_version;
    if let Some(base) = source.settings {
        let from_graph = config.settings.take().unwrap_or_default();
        let merged = FlowSettings {
            auto_resolve_gates: from_graph.auto_resolve_gates,
            auto_answer_questions: from_graph.auto_answer_questions,
            ..base
        };
        config.settings = (merged != FlowSettings::default()).then_some(merged);
    }
    Ok(config)
}

/// The flow file a builder draft saves for `graph`. Settings the draft writes (`written`) are
/// taken as written: its graph carries the same YOLO part. A draft without settings keeps the
/// stored file's settings (`stored_file`) whole, YOLO included, and `graph` gets that YOLO part.
/// The appetite policy and the definition version likewise: the draft's (`written_appetite`,
/// `written_version`), or else the stored file's.
pub(crate) fn builder_flow_config_for_save(
    graph: &mut FlowGraph,
    written: Option<FlowSettings>,
    written_appetite: Option<FlowAppetitePolicy>,
    written_version: Option<NonZeroU32>,
    stored_file: Option<&str>,
) -> Result<FlowConfigFile, DaemonError> {
    let settings = match written {
        Some(written) => written,
        None => {
            let kept = stored_flow_settings(stored_file).unwrap_or_default();
            set_graph_default_yolo(graph, Some(&kept));
            kept
        }
    };
    let source = FlowFileSource {
        settings: Some(settings),
        appetite: written_appetite.or_else(|| stored_flow_appetite(stored_file)),
        definition_version: written_version.or_else(|| stored_definition_version(stored_file)),
    };
    flow_config_for_save(graph, source)
}

/// [`builder_flow_config_for_save`] and the text to write over the stored file `stored_file`
/// (see [`flow_file_body`]).
pub(crate) fn builder_flow_file_for_save(
    graph: &mut FlowGraph,
    written: Option<FlowSettings>,
    written_appetite: Option<FlowAppetitePolicy>,
    written_version: Option<NonZeroU32>,
    stored_file: Option<&str>,
) -> Result<(FlowConfigFile, String), DaemonError> {
    let config = builder_flow_config_for_save(
        graph,
        written,
        written_appetite,
        written_version,
        stored_file,
    )?;
    let body = flow_file_body(&config, stored_file)?;
    Ok((config, body))
}

/// The text to write for `config` over the stored flow file (`stored`: its text, when there is
/// one); every write over a user's flow file goes through here (see
/// [`definition_file_body`]): a newer file is refused, the keys this writer does not own are kept.
pub(crate) fn flow_file_body(
    config: &FlowConfigFile,
    stored: Option<&str>,
) -> Result<String, DaemonError> {
    definition_file_body(
        config,
        stored,
        &format!("flow '{}'", config.flow_id),
        FLOW_FILE_SCHEMA_VERSION,
    )
}

/// `stored` is the text of the file being written over (see [`flow_file_body`]).
fn build_flow_config(
    graph: &FlowGraph,
    source: FlowFileSource,
    stored: Option<&str>,
) -> Result<(FlowConfigFile, String), DaemonError> {
    let _ = validate_safe_flow_id(&graph.id).map_err(map_safe_id_err)?;
    ensure_no_secret(graph)?;
    ensure_flow_graph_cli_ids(graph)?;
    let config = flow_config_for_save(graph, source)?;
    let body = flow_file_body(&config, stored)?;
    Ok((config, body))
}

fn render_flow_config_json(graph: &FlowGraph) -> Result<String, DaemonError> {
    let source = FlowFileSource {
        settings: None,
        appetite: None,
        definition_version: None,
    };
    Ok(build_flow_config(graph, source, None)?.1)
}

/// Writes `{data_dir}/flows/{flow_id}.json` first, upserts the SQLite index row (rolling back on
/// DB failure), and records an immutable version in `{data_dir}/flows/.history/{flow_id}/`.
/// The settings and the appetite policy the graph does not carry stay as the stored file has them.
pub async fn persist_flow_file_first(
    db: &DaemonDb,
    data_dir: &Path,
    graph: &FlowGraph,
    restored_from: Option<u32>,
) -> Result<u32, DaemonError> {
    persist_flow_file_with_settings(db, data_dir, graph, restored_from, None, None).await
}

/// [`persist_flow_file_first`] for a flow made from another file (import, duplicate, template,
/// restored version): the settings and the appetite policy the graph does not carry come from
/// `source` instead of the stored file.
pub(crate) async fn persist_flow_file_with_settings(
    db: &DaemonDb,
    data_dir: &Path,
    graph: &FlowGraph,
    restored_from: Option<u32>,
    source: Option<FlowFileSource>,
    origin: Option<flow_contracts::VersionOrigin>,
) -> Result<u32, DaemonError> {
    let path = flow_config_path(data_dir, &graph.id);
    let previous = tokio::fs::read_to_string(&path).await.ok();
    let history = crate::definition_history::flow_history_dir(data_dir, &graph.id);
    // A flow changed for the first time (shipped, or from a plugin) keeps how it was as its
    // original version: its graph, with what its stored file carries beyond the graph.
    let original = if crate::definition_history::history_is_empty(&history) {
        db.get_flow(&graph.id).await?.map(|old| {
            flow_config_for_save(&old, FlowFileSource::stored(previous.as_deref()))
                .map_err(|err| serde::ser::Error::custom(err.to_string()))
                .and_then(|config| serde_json::to_value(&config))
        })
    } else {
        None
    };
    let mut source = source.unwrap_or_else(|| FlowFileSource::stored(previous.as_deref()));
    // A restore writes the restored version's own definition version, none included. Otherwise a
    // source without one keeps the stored file's (none included), and only a first copy of a
    // shipped flow takes the shipped one.
    if restored_from.is_none() {
        source.definition_version = crate::definition_updates::version_to_write(
            crate::definition_updates::ShippedKind::FlowTemplates,
            graph.id.as_str(),
            source.definition_version,
            previous.as_deref(),
            None,
        );
    }
    let (config, body) = build_flow_config(graph, source, previous.as_deref())?;
    refuse_first(check_subflow_tree(db, data_dir, &config).await?)?;
    let hash = flow_index_hash_for(data_dir, &body);
    atomic_write_file(&path, &body).await?;
    if let Err(err) = db.upsert_flow_with_hash(graph, &hash).await {
        rollback_file(&path, previous.as_deref()).await;
        return Err(err);
    }
    if let Some(original) = original {
        crate::definition_history::record_original(&history, original).await;
    }
    let rev = crate::definition_history::record_version_with_origin(
        history,
        serde_json::to_value(&config),
        restored_from,
        None,
        origin,
    )
    .await;
    Ok(rev)
}

/// Removes `{data_dir}/flows/{flow_id}.json` if present.
pub async fn delete_flow_config_file_on_disk(
    data_dir: &Path,
    flow_id: &FlowId,
) -> Result<(), DaemonError> {
    let _ = validate_safe_flow_id(flow_id).map_err(map_safe_id_err)?;
    let path = flow_config_path(data_dir, flow_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DaemonError::Io(err)),
    }
}

fn sanitize_flow_document(
    flow_id: FlowId,
    is_template: bool,
    file_path: String,
    config: FlowConfigFile,
) -> Result<FlowConfigFileDocument, DaemonError> {
    let (sanitized, warnings) = prepare_flow_export(&config);
    let raw_json = format!("{}\n", serde_json::to_string_pretty(&sanitized)?);
    Ok(FlowConfigFileDocument {
        flow_id,
        is_template,
        engine_class: sanitized.engine_class.clone(),
        file_path,
        config: sanitized,
        raw_json,
        secret_warnings: Some(warnings),
        source_plugin_id: None,
        update_available_version: None,
    })
}

/// Loads the [`FlowConfigFileDocument`] for a persisted created flow, rendering in memory
/// without writing to disk when `{data_dir}/flows/{id}.json` is absent.
pub async fn load_flow_config_document(
    data_dir: &Path,
    graph: &FlowGraph,
) -> Result<FlowConfigFileDocument, DaemonError> {
    let safe_id = validate_safe_flow_id(&graph.id)
        .map_err(map_safe_id_err)?
        .to_owned();
    let path = flow_config_path(data_dir, &graph.id);

    let config: FlowConfigFile = match tokio::fs::read_to_string(&path).await {
        Ok(text) => serde_json::from_str(&text)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            TurnRoundFlowEngine.extract_config_file(graph, false)?
        }
        Err(err) => return Err(DaemonError::Io(err)),
    };

    sanitize_flow_document(
        graph.id.clone(),
        false,
        format!("{FLOWS_SUBDIR}/{safe_id}.json"),
        config,
    )
}

pub(crate) fn parse_seeded_marker(contents: &str) -> Option<HashMap<String, Option<String>>> {
    let mut lines = contents.lines().map(str::trim).filter(|l| !l.is_empty());
    match lines.next()? {
        FLOW_TEMPLATES_SEEDED_V2_HEADER => Some(lines.map(|id| (id.to_owned(), None)).collect()),
        FLOW_TEMPLATES_SEEDED_V3_HEADER => Some(
            lines
                .map(|line| match line.split_once('\t') {
                    Some((id, hash)) => {
                        (id.to_owned(), (!hash.is_empty()).then(|| hash.to_owned()))
                    }
                    None => (line.to_owned(), None),
                })
                .collect(),
        ),
        _ => None,
    }
}

pub(crate) fn format_seeded_marker(seeded: &HashMap<String, Option<String>>) -> String {
    let mut sorted: Vec<(&str, Option<&str>)> = seeded
        .iter()
        .map(|(id, hash)| (id.as_str(), hash.as_deref()))
        .collect();
    sorted.sort_unstable_by_key(|(id, _)| *id);
    let mut out = String::from(FLOW_TEMPLATES_SEEDED_V3_HEADER);
    out.push('\n');
    for (id, hash_opt) in sorted {
        out.push_str(id);
        if let Some(hash) = hash_opt {
            out.push('\t');
            out.push_str(hash);
        }
        out.push('\n');
    }
    out
}

/// The text the seeding writes for the shipped template `config` (its hash is the one `.seeded`
/// keeps for an unedited copy). Split out of [`ensure_flow_templates_seeded_from`].
pub(crate) fn seeded_template_body(config: &FlowConfigFile) -> Result<String, serde_json::Error> {
    Ok(format!("{}\n", serde_json::to_string_pretty(config)?))
}

/// The one rule that tells an unedited copy of a shipped template: the hash of its parsed
/// config as the seeding writes it ([`seeded_template_body`]), so any serialisation of the same
/// config (key order, spacing, as a re-import writes it) has the hash `.seeded` keeps. `None`
/// for a text that is not a flow config (an edited copy).
pub(crate) fn template_content_hash(text: &str) -> Option<String> {
    let config: FlowConfigFile = serde_json::from_str(text).ok()?;
    seeded_template_body(&config)
        .ok()
        .map(|body| content_hash(&body))
}

/// Reconciles `{data_dir}/flow-templates/*.json` from `custom_definitions_root` (or the resolved
/// definitions root / build-time embedded fallback). Records `(flow_id, seeded_hash)` in `.seeded`
/// so user-deleted or user-edited templates win, while updated or newly added shipped templates in
/// `definitions/flows/` take effect automatically at the next start.
///
/// Known limit of installs from before `seeded-v3` (where `.seeded` entries had no hash): an older
/// seeded copy on disk that differs from the current shipped version cannot be distinguished from a
/// user edit once `.layout-v5` is present, so that copy is kept. Deleting only the `.json` copy
/// keeps it deleted (because its id remains in `.seeded`); removing both the `.json` copy and its
/// entry in `.seeded` (or `.seeded` itself) restores the shipped template at the next start.
pub async fn ensure_flow_templates_seeded_from(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> Result<(), DaemonError> {
    let templates_dir = data_dir.join(FLOW_TEMPLATES_SUBDIR);
    let marker_path = templates_dir.join(FLOW_TEMPLATES_SEEDED_MARKER);
    let layout_v5_path = templates_dir.join(FLOW_TEMPLATES_LAYOUT_V5_MARKER);
    let shipped_stems: HashSet<String> = load_flow_definition_entries_from(custom_definitions_root)
        .into_iter()
        .filter_map(|(name, _)| {
            Path::new(&name)
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
        })
        .collect();
    let templates = preconfigured_flow_template_configs_from(custom_definitions_root);
    let first_seed = !marker_path.exists();
    let layout_v5_exists = layout_v5_path.exists();

    tokio::fs::create_dir_all(&templates_dir).await?;
    let (mut seeded, mut marker_dirty) = if first_seed {
        (HashMap::with_capacity(templates.len()), true)
    } else {
        let raw_marker = tokio::fs::read_to_string(&marker_path)
            .await
            .unwrap_or_default();
        match parse_seeded_marker(&raw_marker) {
            Some(map) => (
                map,
                !raw_marker.starts_with(FLOW_TEMPLATES_SEEDED_V3_HEADER),
            ),
            None => (HashMap::new(), true),
        }
    };

    let known_seeded: Vec<(String, Option<String>)> =
        seeded.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (id, last_hash_opt) in known_seeded {
        if !shipped_stems.contains(&id) {
            let path = flow_template_config_path(data_dir, &FlowId::new(id.clone()));
            if let Some(last_hash) = last_hash_opt {
                if let Ok(disk_text) = tokio::fs::read_to_string(&path).await
                    && template_content_hash(&disk_text) == Some(last_hash)
                {
                    let _ = tokio::fs::remove_file(&path).await;
                    seeded.remove(&id);
                    marker_dirty = true;
                }
            } else if !path.exists() {
                seeded.remove(&id);
                marker_dirty = true;
            }
        }
    }

    for (config, _graph) in &templates {
        let id_str = config.flow_id.as_str();
        let path = flow_template_config_path(data_dir, &config.flow_id);
        let body = seeded_template_body(config)?;
        let shipped_hash = template_content_hash(&body).unwrap_or_else(|| content_hash(&body));

        match seeded.get(id_str).cloned() {
            None => {
                let recorded_hash = if !path.exists() {
                    atomic_write_file(&path, &body).await?;
                    Some(shipped_hash)
                } else {
                    None
                };
                seeded.insert(id_str.to_owned(), recorded_hash);
                marker_dirty = true;
            }
            Some(last_seeded_hash) if path.exists() => {
                if !first_seed && !layout_v5_exists {
                    atomic_write_file(&path, &body).await?;
                    seeded.insert(id_str.to_owned(), Some(shipped_hash));
                    marker_dirty = true;
                } else if let Ok(disk_text) = tokio::fs::read_to_string(&path).await {
                    let disk_hash = template_content_hash(&disk_text);
                    if disk_hash.is_some()
                        && last_seeded_hash == disk_hash
                        && disk_hash.as_ref() != Some(&shipped_hash)
                    {
                        atomic_write_file(&path, &body).await?;
                        seeded.insert(id_str.to_owned(), Some(shipped_hash));
                        marker_dirty = true;
                    } else if last_seeded_hash.is_none()
                        && disk_hash.as_ref() == Some(&shipped_hash)
                    {
                        seeded.insert(id_str.to_owned(), Some(shipped_hash));
                        marker_dirty = true;
                    }
                }
            }
            Some(_) => {}
        }
    }

    if first_seed || !layout_v5_exists {
        atomic_write_file(&layout_v5_path, "layout-v5\n").await?;
    }
    if marker_dirty {
        atomic_write_file(&marker_path, &format_seeded_marker(&seeded)).await?;
    }

    Ok(())
}

/// Seeds `{data_dir}/flow-templates/*.json` once when `.seeded` is absent, and migrates
/// existing template files once when `.layout-v4` is absent without restoring deleted templates.
pub async fn ensure_flow_templates_seeded(data_dir: &Path) -> Result<(), DaemonError> {
    ensure_flow_templates_seeded_from(data_dir, None).await
}

fn validate_flow_config_structure(
    config: &FlowConfigFile,
    require_one_based_order: bool,
) -> Result<(), DaemonError> {
    if config.schema_version != FLOW_FILE_SCHEMA_VERSION {
        return Err(DaemonError::Unprocessable(format!(
            "Unsupported flow schema_version {}; expected {FLOW_FILE_SCHEMA_VERSION}",
            config.schema_version
        )));
    }

    if let Err(err) = validate_safe_flow_id(&config.flow_id) {
        return Err(DaemonError::Unprocessable(err.to_string()));
    }

    if config.name.trim().is_empty() {
        return Err(DaemonError::Unprocessable(
            "Flow 'name' must not be empty".to_owned(),
        ));
    }

    let expected_engine = TurnRoundFlowEngine.class_name();
    if config.engine_class != expected_engine {
        return Err(DaemonError::Unprocessable(format!(
            "Unsupported flow engine_class '{}'; expected '{expected_engine}'",
            config.engine_class
        )));
    }

    if config.start_node.node_id.as_str().trim().is_empty() {
        return Err(DaemonError::Unprocessable(
            "Flow 'start_node.node_id' must not be empty".to_owned(),
        ));
    }
    if config.end_node.node_id.as_str().trim().is_empty() {
        return Err(DaemonError::Unprocessable(
            "Flow 'end_node.node_id' must not be empty".to_owned(),
        ));
    }
    if config.start_node.node_id == config.end_node.node_id {
        return Err(DaemonError::Unprocessable(format!(
            "Flow 'start_node.node_id' and 'end_node.node_id' must be distinct (both are '{}')",
            config.start_node.node_id
        )));
    }
    let cap = config.max_questions_per_asking;
    check_question_cap(cap.map(|cap| cap.get().into()).as_ref())?;

    // Explicitly reject any connection touching end_node BEFORE compile_config_to_graph strips legacy edges.
    let end_errors: Vec<ValidationError> = config
        .connections
        .iter()
        .filter(|conn| {
            conn.from_node == config.end_node.node_id || conn.to_node == config.end_node.node_id
        })
        .map(|conn| ValidationError::InvalidEndConnection {
            edge_id: conn.id.clone(),
            node_id: config.end_node.node_id.clone(),
        })
        .collect();
    if !end_errors.is_empty() {
        return Err(DaemonError::Validation(end_errors));
    }

    let mut turn_ids: HashSet<&str> = HashSet::with_capacity(config.turns.len());
    for (idx, turn) in config.turns.iter().enumerate() {
        let tid = turn.id.as_str();
        if tid.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "turns[{idx}].id must not be empty"
            )));
        }
        if !turn_ids.insert(tid) {
            return Err(DaemonError::Unprocessable(format!(
                "Duplicate turn id '{tid}' in flow config"
            )));
        }
        if require_one_based_order && turn.order_index < 1 {
            return Err(DaemonError::Unprocessable(format!(
                "Turn '{tid}' order_index must be >= 1 (got {})",
                turn.order_index
            )));
        }
        if turn.title.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "Turn '{tid}' title must not be empty"
            )));
        }
    }

    let mut round_ids: HashSet<&str> = HashSet::with_capacity(config.rounds.len());
    for (idx, round) in config.rounds.iter().enumerate() {
        let rid = round.id.as_str();
        if rid.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "rounds[{idx}].id must not be empty"
            )));
        }
        if !round_ids.insert(rid) {
            return Err(DaemonError::Unprocessable(format!(
                "Duplicate round id '{rid}' in flow config"
            )));
        }
        if require_one_based_order && round.order_index < 1 {
            return Err(DaemonError::Unprocessable(format!(
                "Round '{rid}' order_index must be >= 1 (got {})",
                round.order_index
            )));
        }
        if round.title.trim().is_empty() {
            return Err(DaemonError::Unprocessable(format!(
                "Round '{rid}' title must not be empty"
            )));
        }
        for turn_id in &round.turn_ids {
            if !turn_ids.contains(turn_id.as_str()) {
                return Err(DaemonError::Unprocessable(format!(
                    "Round '{rid}' references unknown turn_id '{turn_id}'"
                )));
            }
        }
    }

    let agent_node_ids: HashSet<&str> = config
        .agents
        .iter()
        .map(|agent| agent.node_id.as_str())
        .collect();
    let loop_node_ids: HashSet<&str> = config.loops.iter().map(|lp| lp.node_id.as_str()).collect();

    for input in &config.inputs {
        if let Some(ref tid) = input.turn_id
            && !turn_ids.contains(tid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Input node '{}' references unknown turn_id '{tid}'",
                input.node_id
            )));
        }
    }

    for agent in &config.agents {
        if let Some(ref tid) = agent.turn_id
            && !turn_ids.contains(tid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Agent node '{}' references unknown turn_id '{tid}'",
                agent.node_id
            )));
        }
        if let Some(ref rid) = agent.round_id
            && !round_ids.contains(rid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Agent node '{}' references unknown round_id '{rid}'",
                agent.node_id
            )));
        }
        if let Some(ref lid) = agent.parent_loop_id
            && !loop_node_ids.contains(lid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Agent node '{}' references unknown parent_loop_id '{lid}'",
                agent.node_id
            )));
        }
    }

    for lp in &config.loops {
        if let Some(ref tid) = lp.turn_id
            && !turn_ids.contains(tid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Loop node '{}' references unknown turn_id '{tid}'",
                lp.node_id
            )));
        }
        if let Some(ref rid) = lp.round_id
            && !round_ids.contains(rid.as_str())
        {
            return Err(DaemonError::Unprocessable(format!(
                "Loop node '{}' references unknown round_id '{rid}'",
                lp.node_id
            )));
        }
        for member_id in &lp.member_node_ids {
            if !agent_node_ids.contains(member_id.as_str()) {
                return Err(DaemonError::Unprocessable(format!(
                    "Loop node '{}' references unknown member_node_id '{member_id}'",
                    lp.node_id
                )));
            }
        }
    }

    check_router_routes(
        (config.routers.iter().flatten()).map(|r| (&r.node_id, r.routes.as_slice())),
    )?;
    validate_step_checks(config)?;
    validate_default_pins(config)?;
    validate_default_responder(config.default_responder_agent_id.as_ref())?;
    ensure_flow_config_cli_ids(config)?;
    Ok(())
}

/// Detects raw command nodes (`NodeKind::Harness` in `"nodes"`) in an untyped flow JSON payload so
/// imports, template duplicates, and definition loaders refuse them naming every offending node.
#[must_use]
pub fn detect_raw_command_nodes_in_json(raw_value: &serde_json::Value) -> Vec<ValidationError> {
    let Some(obj) = raw_value.as_object() else {
        return Vec::new();
    };
    let mut errors = Vec::new();

    if let Some(nodes) = obj.get("nodes").and_then(serde_json::Value::as_array) {
        for (idx, item) in nodes.iter().enumerate() {
            let is_harness = item
                .get("kind")
                .is_some_and(|k| k.as_str() == Some("Harness") || k.get("Harness").is_some());
            if is_harness {
                let id = item
                    .get("id")
                    .or_else(|| item.get("node_id"))
                    .and_then(serde_json::Value::as_str)
                    .map_or_else(|| format!("nodes[{idx}]"), str::to_owned);
                errors.push(ValidationError::RawCommandNode {
                    node_id: NodeId::new(id),
                });
            }
        }
    }

    errors
}

fn parse_valid_flow_config(config: FlowConfigFile) -> Result<(FlowConfigFile, FlowGraph), String> {
    validate_flow_config_structure(&config, false).map_err(|err| err.to_string())?;
    let graph = TurnRoundFlowEngine
        .compile_config_to_graph(&config)
        .map_err(|err| err.to_string())?;
    validate_authored_flow(&graph).map_err(|errs| format!("{errs:?}"))?;
    Ok((config, graph))
}

fn migrate_flow_config_legacy_switches(data_dir: &Path, config: &mut FlowConfigFile) {
    for agent in &mut config.agents {
        for ov in [&mut agent.overrides, &mut agent.override_patch]
            .into_iter()
            .flatten()
        {
            let _ = crate::plugin_context::migrate_legacy_for_installed(
                data_dir,
                &mut ov.legacy_fields,
                &mut ov.plugins,
            );
        }
    }
}

pub(crate) fn parse_valid_flow_config_value(
    raw_value: serde_json::Value,
    force_is_template: Option<bool>,
) -> Result<(FlowConfigFile, FlowGraph), String> {
    parse_valid_flow_config_value_with_dir(None, raw_value, force_is_template)
}

fn parse_valid_flow_config_value_with_dir(
    data_dir: Option<&Path>,
    raw_value: serde_json::Value,
    force_is_template: Option<bool>,
) -> Result<(FlowConfigFile, FlowGraph), String> {
    let raw_errors = detect_raw_command_nodes_in_json(&raw_value);
    if !raw_errors.is_empty() {
        return Err(format!("raw command node(s) refused: {raw_errors:?}"));
    }
    let mut config: FlowConfigFile =
        serde_json::from_value(raw_value).map_err(|err| err.to_string())?;
    if let Some(dir) = data_dir {
        migrate_flow_config_legacy_switches(dir, &mut config);
    }
    if let Some(is_template) = force_is_template {
        config.is_template = is_template;
    }
    parse_valid_flow_config(config)
}

fn json_flow_id(val: &serde_json::Value) -> &str {
    val.get("flow_id")
        .or_else(|| val.get("id"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
}

/// Rebuilds the SQLite `flows` index from `{data_dir}/flows/*.json` on startup: upserts rows whose
/// file content hash changed, skips invalid files with one warning (keeping any previous row), and
/// deletes rows whose `content_hash` is non-null when their file was removed (skipping prune when
/// `{data_dir}/flows` cannot be read).
///
/// Pre-upgrade rows (`content_hash IS NULL`) follow D-060 ("the row wins once"): never pruned and
/// never rebuilt from disk, exported once to `{data_dir}/flows/{id}.json` (renaming any differing
/// existing file to `.{id}.json.pre-upgrade`) and hash-stamped.
///
/// Known limit when a flow row is rebuilt from an edited file: because [`FlowConfigFile`] does not
/// hold custom node port specs or the active round yet, custom port specs reset to their defaults
/// and `active_round_id` is set to the last round.
pub async fn sync_disk_flows_into_db(db: &DaemonDb, data_dir: &Path) -> Result<(), DaemonError> {
    let existing = db.list_flow_hashes().await?;
    let (sources, can_prune) =
        collect_definition_sources(Vec::new(), Some(&data_dir.join(FLOWS_SUBDIR)));

    if can_prune {
        for (id, hash_opt) in &existing {
            if hash_opt.is_some() && !sources.contains_key(id) {
                let _ = db.delete_flow(&FlowId::new(id.clone())).await?;
            }
        }
    }

    let mut skip_rebuild: HashSet<String> = HashSet::new();
    for (id, hash_opt) in &existing {
        if hash_opt.is_none() {
            skip_rebuild.insert(id.clone());
            if !can_prune {
                continue;
            }
            let flow_id = FlowId::new(id.clone());
            if let Some(graph) = db.get_flow(&flow_id).await? {
                let export_res = match render_flow_config_json(&graph) {
                    Ok(body) => {
                        write_legacy_export_file(&flow_config_path(data_dir, &flow_id), &body)
                            .await
                            .map(|_| flow_index_hash(&body))
                            .map_err(DaemonError::Io)
                    }
                    Err(err) => Err(err),
                };
                match export_res {
                    Ok(hash) => db.set_flow_content_hash(&flow_id, &hash).await?,
                    Err(err) => {
                        tracing::warn!(flow_id = %flow_id, error = %err, "leaving legacy flow row unexported")
                    }
                }
            }
        }
    }

    let switch_sig = crate::plugin_context::installed_plugin_switches_signature(data_dir);
    for (stem, source_opt) in sources {
        if skip_rebuild.contains(&stem) {
            continue;
        }
        let Some((label, raw_json)) = source_opt else {
            continue;
        };
        let hash = if switch_sig.is_empty() {
            flow_index_hash(&raw_json)
        } else {
            content_hash(&format!(
                "{FLOW_INDEX_VERSION}\n{raw_json}\n#switches:{switch_sig}"
            ))
        };
        let stored_hash = existing.get(&stem).and_then(Option::as_deref);
        if stored_hash == Some(hash.as_str()) {
            continue;
        }
        // A row indexed from this very text before the index version changed (with no switch
        // migration pending): the row is still the richer graph (custom ports, active round), so
        // only the default YOLO switches the older index left off are added, from the file's
        // settings.
        if switch_sig.is_empty() && stored_hash == Some(content_hash(&raw_json).as_str()) {
            let flow_id = FlowId::new(stem.clone());
            if let Some(mut graph) = db.get_flow(&flow_id).await? {
                set_graph_default_yolo(&mut graph, stored_flow_settings(Some(&raw_json)).as_ref());
                let _ = db.upsert_flow_with_hash(&graph, &hash).await?;
                continue;
            }
        }
        if let Some(graph) = validate_definition_source(
            &stem,
            &label,
            &raw_json,
            json_flow_id,
            |raw_val: serde_json::Value| {
                parse_valid_flow_config_value_with_dir(Some(data_dir), raw_val, Some(false))
                    .map(|(_, g)| g)
            },
        ) {
            let _ = db.upsert_flow_with_hash(&graph, &hash).await?;
        }
    }

    Ok(())
}

/// Reads and compiles all `{data_dir}/flow-templates/*.json` files via [`TurnRoundFlowEngine`],
/// seeding from `custom_definitions_root` if provided, ordered by optional `sort_index` then
/// ascending `flow_id`.
pub async fn list_flow_template_graphs_from(
    data_dir: &Path,
    custom_definitions_root: Option<&Path>,
) -> Result<Vec<FlowGraph>, DaemonError> {
    ensure_flow_templates_seeded_from(data_dir, custom_definitions_root).await?;
    list_flow_template_graphs(data_dir).await
}

/// Reads and compiles all `{data_dir}/flow-templates/*.json` files on disk via
/// [`TurnRoundFlowEngine`], sorted deterministically without writing to disk.
pub async fn list_flow_template_graphs(data_dir: &Path) -> Result<Vec<FlowGraph>, DaemonError> {
    let entries = list_flow_template_entries(data_dir).await?;
    Ok(entries.into_iter().map(|e| e.graph).collect())
}

/// [`list_flow_template_graphs`], each with the plugin a contributed template comes from.
pub async fn list_flow_template_entries(
    data_dir: &Path,
) -> Result<Vec<FlowTemplateListEntry>, DaemonError> {
    let mut graphs: Vec<(Option<u32>, FlowTemplateListEntry)> = valid_flow_templates(data_dir)
        .await?
        .into_iter()
        .map(|(cfg, graph, source_plugin_id)| {
            let entry = FlowTemplateListEntry {
                graph,
                source_plugin_id,
            };
            (cfg.sort_index, entry)
        })
        .collect();

    graphs.sort_by(|(sort_a, a), (sort_b, b)| {
        definition_sort_key(*sort_a, a.graph.id.as_str())
            .cmp(&definition_sort_key(*sort_b, b.graph.id.as_str()))
    });
    Ok(graphs.into_iter().map(|(_, entry)| entry).collect())
}

/// The flow template sources: the templates plugins on at app level contribute, then the
/// `{data_dir}/flow-templates/*.json` files on top (a file wins by id), keyed by id.
fn flow_template_sources(data_dir: &Path) -> BTreeMap<String, Option<(String, String)>> {
    let contributed = plugin_definitions::layer(data_dir, plugin_definitions::DefKind::Flows);
    collect_definition_sources(contributed, Some(&data_dir.join(FLOW_TEMPLATES_SUBDIR))).0
}

/// Every valid flow template of [`flow_template_sources`] (a file whose name is not its id, or
/// that does not validate, is skipped with a warning), with the plugin a contributed one comes
/// from (`None` for a user file, which wins by id).
/// The packages and files are read off the async workers.
async fn valid_flow_templates(
    data_dir: &Path,
) -> Result<Vec<(FlowConfigFile, FlowGraph, Option<PluginId>)>, DaemonError> {
    let data_dir = data_dir.to_path_buf();
    let read = tokio::task::spawn_blocking(move || {
        let sources = flow_template_sources(&data_dir).into_iter();
        let valid = sources.filter_map(|(stem, source)| {
            let (label, raw) = source?;
            let (cfg, graph) =
                validate_definition_source(&stem, &label, &raw, json_flow_id, |v| {
                    parse_valid_flow_config_value_with_dir(Some(&data_dir), v, None)
                })?;
            Some((cfg, graph, plugin_definitions::source_plugin_id(&label)))
        });
        valid.collect()
    });
    read.await.map_err(|e| DaemonError::Internal(e.to_string()))
}

/// The text of template `id` and the path it shows: its `{data_dir}/flow-templates` file, else
/// the template a plugin on at app level contributes.
async fn read_flow_template(data_dir: &Path, id: &FlowId) -> Result<(String, String), DaemonError> {
    let safe_id = validate_safe_flow_id(id)
        .map_err(map_safe_id_err)?
        .to_owned();
    match tokio::fs::read_to_string(flow_template_config_path(data_dir, id)).await {
        Ok(text) => Ok((format!("{FLOW_TEMPLATES_SUBDIR}/{safe_id}.json"), text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let dir = data_dir.to_path_buf();
            let kind = plugin_definitions::DefKind::Flows;
            let read = tokio::task::spawn_blocking(move || plugin_definitions::layer(&dir, kind));
            let contributed = read
                .await
                .map_err(|e| DaemonError::Internal(e.to_string()))?;
            (contributed.into_iter())
                .find(|(label, _)| json_stem(label) == Some(safe_id.as_str()))
                .ok_or_else(|| DaemonError::NotFound(format!("flow template '{id}' not found")))
        }
        Err(err) => Err(DaemonError::Io(err)),
    }
}

/// Lists all structurally and semantically valid [`FlowConfigFile`] definitions from seeded
/// `{data_dir}/flow-templates/*.json` and the SQLite created-flows index without writing to disk.
pub async fn list_valid_flow_configs(
    db: &DaemonDb,
    data_dir: &Path,
) -> Result<Vec<FlowConfigFile>, DaemonError> {
    let mut by_id: HashMap<String, FlowConfigFile> = HashMap::new();
    for (cfg, _, _) in valid_flow_templates(data_dir).await? {
        by_id.insert(cfg.flow_id.as_str().to_owned(), cfg);
    }
    for summary in db.list_flows().await? {
        if let Some(graph) = db.get_flow(&summary.id).await?
            && let Ok(extracted) = TurnRoundFlowEngine.extract_config_file(&graph, false)
            && let Ok((cfg, _)) = parse_valid_flow_config(extracted)
        {
            by_id.insert(cfg.flow_id.as_str().to_owned(), cfg);
        }
    }

    let mut configs: Vec<FlowConfigFile> = by_id.into_values().collect();
    configs.sort_by(|a, b| {
        definition_sort_key(a.sort_index, a.flow_id.as_str())
            .cmp(&definition_sort_key(b.sort_index, b.flow_id.as_str()))
    });
    Ok(configs)
}

/// Loads the [`FlowConfigFileDocument`] for a template under `{data_dir}/flow-templates/{id}.json`
/// directly from disk without writing.
pub async fn load_flow_template_config_document(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<FlowConfigFileDocument, DaemonError> {
    let (file_path, raw_json) = read_flow_template(data_dir, template_id).await?;
    let config: FlowConfigFile = serde_json::from_str(&raw_json)?;
    let source_plugin_id = plugin_definitions::source_plugin_id(&file_path);
    // A template a plugin contributes follows that plugin, not the shipped definitions.
    let update_available_version = source_plugin_id.is_none().then(|| {
        let kind = crate::definition_updates::ShippedKind::FlowTemplates;
        crate::definition_updates::offered_version(
            kind,
            template_id.as_str(),
            config.definition_version,
        )
    });
    let doc = sanitize_flow_document(template_id.clone(), true, file_path, config)?;
    Ok(FlowConfigFileDocument {
        source_plugin_id,
        update_available_version: update_available_version.flatten(),
        ..doc
    })
}

/// Duplicates `{data_dir}/flow-templates/{id}.json` to `{data_dir}/flow-templates/{copy_id}.json`
/// and returns the compiled [`FlowGraph`].
pub async fn duplicate_flow_template_on_disk(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<FlowGraph, DaemonError> {
    ensure_flow_templates_seeded(data_dir).await?;
    let (_, raw_json) = read_flow_template(data_dir, template_id).await?;
    let raw_val: serde_json::Value = serde_json::from_str(&raw_json)?;
    let raw_errors = detect_raw_command_nodes_in_json(&raw_val);
    if !raw_errors.is_empty() {
        return Err(DaemonError::Validation(raw_errors));
    }
    let mut config: FlowConfigFile = serde_json::from_value(raw_val)?;
    ensure_no_secret(&config)?;
    ensure_flow_config_cli_ids(&config)?;
    let copy_id = FlowId::new(generate_prefixed_ulid("tpl"));
    config.flow_id = copy_id.clone();
    config.name = format!("{} Copy", config.name);
    config.is_template = true;

    let compiled = TurnRoundFlowEngine.compile_config_to_graph(&config)?;
    let dest_path = flow_template_config_path(data_dir, &copy_id);
    let pretty = serde_json::to_string_pretty(&config)?;
    atomic_write_file(&dest_path, &format!("{pretty}\n")).await?;

    Ok(compiled)
}

/// Deletes `{data_dir}/flow-templates/{id}.json` permanently.
pub async fn delete_flow_template_on_disk(
    data_dir: &Path,
    template_id: &FlowId,
) -> Result<(), DaemonError> {
    let _ = validate_safe_flow_id(template_id).map_err(map_safe_id_err)?;
    let path = flow_template_config_path(data_dir, template_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(DaemonError::NotFound(format!(
                "flow template '{template_id}' not found"
            )));
        }
        Err(err) => return Err(DaemonError::Io(err)),
    }
    // Its kept revisions go with it: a later template under the same id starts a history of its own.
    let history = (data_dir.join(FLOW_TEMPLATES_SUBDIR))
        .join(crate::definition_history::HISTORY_DIR)
        .join(template_id.as_str());
    if let Err(err) = tokio::fs::remove_dir_all(&history).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %history.display(), error = %err, "could not remove a deleted template's history");
    }
    Ok(())
}

// ─── REST ROUTER & HANDLERS ─────────────────────────────────────────────────

/// Sub-router for declarative flow & flow-template config files, import/export, duplication,
/// and deletion (nested under `/api`).
pub fn flow_configs_router() -> Router<AppState> {
    Router::new()
        .route("/flows/import", post(import_flow))
        .route("/flows/{id}/export", get(export_flow))
        .route("/flows/{id}/config-file", get(get_flow_config_file))
        .route("/flows/{id}/duplicate", post(duplicate_flow))
        .route("/flow-graph-templates", get(list_flow_graph_templates))
        .route("/flow-graph-templates/import", post(import_flow_template))
        .route(
            "/flow-graph-templates/{id}/export",
            get(export_flow_template),
        )
        .route(
            "/flow-graph-templates/{id}/config-file",
            get(get_flow_template_config_file),
        )
        .route(
            "/flow-graph-templates/{id}/duplicate",
            post(duplicate_flow_template),
        )
        .route(
            "/flow-graph-templates/{id}/instantiate",
            post(instantiate_flow_template),
        )
        .route("/flow-graph-templates/{id}", delete(delete_flow_template))
}

/// Compiles a stored version of a flow for a restore: the version's file and its graph.
pub(crate) fn compile_restored_flow_config(
    flow_id: &FlowId,
    mut raw_value: serde_json::Value,
) -> Result<(FlowConfigFile, FlowGraph), DaemonError> {
    if let Some(obj) = raw_value.as_object_mut() {
        obj.insert("flow_id".to_owned(), serde_json::json!(flow_id.as_str()));
    }
    let (config, graph) = validate_and_compile_imported_flow(raw_value, false, false)?;
    Ok((config, flow_engine::authored_graph(graph)))
}

fn validate_and_compile_imported_flow(
    raw_value: serde_json::Value,
    is_template: bool,
    require_one_based_order: bool,
) -> Result<(FlowConfigFile, FlowGraph), DaemonError> {
    ensure_no_secret(&raw_value)?;

    let raw_errors = detect_raw_command_nodes_in_json(&raw_value);
    if !raw_errors.is_empty() {
        return Err(DaemonError::Validation(raw_errors));
    }

    check_question_cap(raw_value.get("max_questions_per_asking"))?;
    let mut config: FlowConfigFile = serde_json::from_value(raw_value).map_err(|err| {
        DaemonError::Unprocessable(format!("Invalid FlowConfigFile schema: {err}"))
    })?;

    validate_flow_config_structure(&config, require_one_based_order)?;

    config.is_template = is_template;
    let graph = TurnRoundFlowEngine
        .compile_config_to_graph(&config)
        .map_err(|err| DaemonError::Unprocessable(err.to_string()))?;

    if let Err(errors) = validate_authored_flow(&graph) {
        return Err(DaemonError::Validation(errors));
    }

    Ok((config, graph))
}

#[derive(Debug, Default, Deserialize)]
struct ImportFlowQuery {
    #[serde(default)]
    include_quarantine: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ExportFlowQuery {
    #[serde(default)]
    include_warnings: bool,
    /// The flow with every flow it runs (`FlowTreeBundle`).
    #[serde(default)]
    bundle: bool,
}

fn extract_raw_agent_names(raw_value: &serde_json::Value) -> Vec<Option<String>> {
    let Some(items) = raw_value
        .get("agents")
        .and_then(serde_json::Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            item.get("agent_name")
                .and_then(serde_json::Value::as_str)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .collect()
}

async fn collect_local_agents_for_flow_inputs(
    state: &AppState,
    config: &FlowConfigFile,
) -> Result<Vec<AgentProfile>, DaemonError> {
    let mut agents = state
        .db
        .list_agents()
        .await
        .map_err(|err| DaemonError::Database(err.to_string()))?;
    let ws_roots: Vec<PathBuf> = config
        .inputs
        .iter()
        .filter_map(|input| {
            let FlowValue::Workspace(snap) = &input.value else {
                return None;
            };
            (!is_blank_or_relative_path(&snap.repo_root)).then(|| snap.repo_root.clone())
        })
        .collect();
    let (project_agents, _) = collect_workspace_project_agents(state, &ws_roots, None).await?;
    agents.extend(project_agents);
    Ok(agents)
}

fn resolve_imported_agent_refs(
    config: &mut FlowConfigFile,
    raw_agent_names: &[Option<String>],
    local_agents: &[AgentProfile],
) -> Vec<String> {
    let known_ids: HashSet<&str> = local_agents.iter().map(|a| a.id.as_str()).collect();
    let mut name_to_id: HashMap<String, AgentId> = HashMap::new();
    for profile in local_agents {
        let key = profile.name.trim().to_lowercase();
        if !key.is_empty() {
            name_to_id.entry(key).or_insert_with(|| profile.id.clone());
        }
    }

    let mut unresolved = Vec::new();
    for (idx, agent) in config.agents.iter_mut().enumerate() {
        let has_known_id = agent
            .agent_id
            .as_ref()
            .is_some_and(|id| !id.as_str().trim().is_empty() && known_ids.contains(id.as_str()));
        if has_known_id {
            continue;
        }
        let explicit_name = raw_agent_names.get(idx).and_then(Option::as_deref);
        let fallback_label = (!agent.label.trim().is_empty()).then_some(agent.label.trim());
        let lookup_name = explicit_name.or(fallback_label);
        if let Some(name) = lookup_name {
            if let Some(matched_id) = name_to_id.get(&name.to_lowercase()) {
                agent.agent_id = Some(matched_id.clone());
            } else {
                let _ = agent.agent_id.take();
                if !unresolved.iter().any(|existing| existing == name) {
                    unresolved.push(name.to_owned());
                }
            }
        } else if let Some(missing_id) = agent.agent_id.take() {
            let raw_id = missing_id.as_str().to_owned();
            if !raw_id.trim().is_empty() && !unresolved.iter().any(|existing| existing == &raw_id) {
                unresolved.push(raw_id);
            }
        }
    }
    unresolved
}

pub(crate) async fn prepare_imported_flow(
    state: &AppState,
    raw_value: serde_json::Value,
    is_template: bool,
) -> Result<(FlowConfigFile, FlowGraph, ImportQuarantineReport), DaemonError> {
    ensure_no_secret(&raw_value)?;

    let raw_errors = detect_raw_command_nodes_in_json(&raw_value);
    if !raw_errors.is_empty() {
        return Err(DaemonError::Validation(raw_errors));
    }

    let raw_agent_names = extract_raw_agent_names(&raw_value);
    check_question_cap(raw_value.get("max_questions_per_asking"))?;
    let mut config: FlowConfigFile = serde_json::from_value(raw_value).map_err(|err| {
        DaemonError::Unprocessable(format!("Invalid FlowConfigFile schema: {err}"))
    })?;
    validate_flow_config_structure(&config, true)?;

    let local_agents = collect_local_agents_for_flow_inputs(state, &config).await?;
    let unresolved = resolve_imported_agent_refs(&mut config, &raw_agent_names, &local_agents);
    validate_protected_documents_declared(&config, &local_agents)?;
    migrate_flow_config_legacy_switches(&state.data_dir, &mut config);
    let declared_switches = crate::plugin_context::installed_plugin_switches(&state.data_dir);
    let declared_refs: Vec<(
        &flow_contracts::PluginId,
        &[flow_contracts::PluginAgentSwitchDef],
    )> = declared_switches
        .iter()
        .map(|(id, defs)| (id, defs.as_slice()))
        .collect();
    let (mut quarantined, mut report) =
        quarantine_imported_flow_with_switches(&config, &declared_refs);
    if !unresolved.is_empty() {
        report.unresolved_agent_names = Some(unresolved);
    }
    // HC2: Check host presence as booleans only; never read or return env var values.
    let missing_env_names: Vec<String> = report
        .required_env_names
        .iter()
        .filter(|name| std::env::var_os(name.as_str()).is_none())
        .cloned()
        .collect();
    report.missing_env_names = Some(missing_env_names);

    quarantined.is_template = is_template;
    let mut graph = TurnRoundFlowEngine
        .compile_config_to_graph(&quarantined)
        .map_err(|err| DaemonError::Unprocessable(err.to_string()))?;
    if !report.requested_write_switch_node_ids.is_empty() {
        graph
            .ui_meta
            .get_or_insert_with(Default::default)
            .unapproved_write_switch_node_ids =
            Some(report.requested_write_switch_node_ids.clone());
    }
    if let Err(errors) = validate_authored_flow(&graph) {
        return Err(DaemonError::Validation(errors));
    }

    Ok((quarantined, graph, report))
}

fn import_flow_http_response(
    graph: FlowGraph,
    quarantine: ImportQuarantineReport,
    include_quarantine: bool,
    renamed_from: Option<String>,
) -> Response {
    if include_quarantine {
        (
            StatusCode::CREATED,
            Json(ImportFlowResponse {
                flow: graph,
                quarantine,
                renamed_from,
            }),
        )
            .into_response()
    } else {
        (StatusCode::CREATED, Json(graph)).into_response()
    }
}

async fn import_flow(
    State(state): State<AppState>,
    Query(query): Query<ImportFlowQuery>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<Response, DaemonError> {
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    if crate::flow_tree_routes::is_flow_bundle(&raw_value) {
        return crate::flow_tree_routes::import_flow_bundle(&state, raw_value).await;
    }
    let (mut config, mut graph, report) = prepare_imported_flow(&state, raw_value, false).await?;
    // A taken name becomes `Name 2`, `Name 3`, … instead of a second flow with the same name.
    let existing: Vec<String> = (state.db.list_flows().await?.into_iter())
        .filter(|f| f.id != graph.id)
        .map(|f| f.name)
        .collect();
    let name = flow_engine::resolve_import_collision_name(&graph.name, &existing);
    let renamed_from = (name != graph.name.trim()).then(|| graph.name.clone());
    if renamed_from.is_some() {
        graph.name.clone_from(&name);
        config.name = name;
    }
    let source = FlowFileSource::of(&config);
    persist_flow_file_with_settings(&state.db, &state.data_dir, &graph, None, Some(source), None)
        .await?;
    Ok(import_flow_http_response(
        graph,
        report,
        query.include_quarantine,
        renamed_from,
    ))
}

async fn export_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ExportFlowQuery>,
) -> Result<Response, DaemonError> {
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let Some(graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };
    let doc = load_flow_config_document(&state.data_dir, &graph).await?;
    if query.bundle {
        let bundle = crate::flow_tree_routes::flow_tree_bundle(&state, &doc.config).await?;
        return Ok(Json(bundle).into_response());
    }
    if query.include_warnings {
        Ok(Json(doc).into_response())
    } else {
        Ok(Json(doc.config).into_response())
    }
}

async fn import_flow_template(
    State(state): State<AppState>,
    Query(query): Query<ImportFlowQuery>,
    Json(raw_value): Json<serde_json::Value>,
) -> Result<Response, DaemonError> {
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    ensure_flow_templates_seeded(&state.data_dir).await?;
    let (mut config, graph, report) = prepare_imported_flow(&state, raw_value, true).await?;
    let path = flow_template_config_path(&state.data_dir, &config.flow_id);
    let stored = tokio::fs::read_to_string(&path).await.ok();
    config.definition_version = config
        .definition_version
        .or_else(|| stored_definition_version(stored.as_deref()));
    atomic_write_file(&path, &flow_file_body(&config, stored.as_deref())?).await?;
    Ok(import_flow_http_response(
        graph,
        report,
        query.include_quarantine,
        None,
    ))
}

async fn export_flow_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ExportFlowQuery>,
) -> Result<Response, DaemonError> {
    let template_id = FlowId::new(id);
    let doc = load_flow_template_config_document(&state.data_dir, &template_id).await?;
    if query.include_warnings {
        Ok(Json(doc).into_response())
    } else {
        Ok(Json(doc.config).into_response())
    }
}

/// Parses a `POST /api/flows` JSON payload, accepting either a full [`FlowGraph`] or a
/// lightweight `{ name, description? }` stub (generating `flw_<12 hex>` when `id` is omitted or
/// blank and building a default 1-step `Start -> End` graph when `nodes` is omitted).
pub(crate) fn parse_create_flow_payload(
    raw_value: serde_json::Value,
) -> Result<FlowGraph, DaemonError> {
    ensure_no_secret(&raw_value)?;
    let obj = raw_value
        .as_object()
        .ok_or_else(|| DaemonError::BadRequest("flow payload must be a JSON object".to_owned()))?;

    let flow_id = obj
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(
            || {
                FlowId::new(format!(
                    "flw_{}",
                    &uuid::Uuid::new_v4().simple().to_string()[..12]
                ))
            },
            FlowId::new,
        );
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;

    if obj.contains_key("nodes") {
        let raw_errors = detect_raw_command_nodes_in_json(&raw_value);
        if !raw_errors.is_empty() {
            return Err(DaemonError::Validation(raw_errors));
        }
        let mut normalized = obj.clone();
        normalized.insert(
            "id".to_owned(),
            serde_json::Value::String(flow_id.as_str().to_owned()),
        );
        if !normalized
            .get("description")
            .is_some_and(serde_json::Value::is_string)
        {
            normalized.insert(
                "description".to_owned(),
                serde_json::Value::String(String::new()),
            );
        }
        if !normalized
            .get("edges")
            .is_some_and(serde_json::Value::is_array)
        {
            normalized.insert("edges".to_owned(), serde_json::Value::Array(Vec::new()));
        }
        return serde_json::from_value::<FlowGraph>(serde_json::Value::Object(normalized))
            .map_err(|err| DaemonError::BadRequest(format!("invalid FlowGraph payload: {err}")));
    }

    let name = obj
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| DaemonError::BadRequest("flow name must not be empty".to_owned()))?
        .to_owned();
    let description = obj
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();

    let ui_meta = match obj.get("ui_meta") {
        Some(value) if !value.is_null() => {
            Some(serde_json::from_value::<FlowGraphUiMeta>(value.clone())?)
        }
        _ => {
            let step_id = StepId::from("turn_1");
            Some(FlowGraphUiMeta {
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
                    id: step_id.clone(),
                    order_index: 1,
                    title: "Step 1".to_owned(),
                    description: String::new(),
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
                is_template: false,
                template_badge: None,
                rounds: Some(vec![FlowRoundDef {
                    id: "round_1".to_owned(),
                    order_index: 1,
                    short_label: "R1".to_owned(),
                    title: "Round 1".to_owned(),
                    turn_ids: vec![step_id],
                    auto_advance: true,
                }]),
                active_round_id: Some("round_1".to_owned()),
                engine_class: Some(TurnRoundFlowEngine.class_name().to_owned()),
                config_file_path: Some(format!("{FLOWS_SUBDIR}/{flow_id}.json")),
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
            })
        }
    };

    let (start_in, start_out) = default_ports_for_kind(&NodeKind::Start {});
    let (end_in, end_out) = default_ports_for_kind(&NodeKind::End {});
    Ok(FlowGraph {
        id: flow_id,
        name,
        description,
        nodes: vec![
            FlowNode {
                id: NodeId::from("start"),
                label: "Start".to_owned(),
                position: NodePosition { x: 80.0, y: 180.0 },
                kind: NodeKind::Start {},
                inputs: start_in,
                outputs: start_out,
                ui_meta: None,
            },
            FlowNode {
                id: NodeId::from("end"),
                label: "End".to_owned(),
                position: NodePosition { x: 640.0, y: 180.0 },
                kind: NodeKind::End {},
                inputs: end_in,
                outputs: end_out,
                ui_meta: None,
            },
        ],
        edges: Vec::new(),
        ui_meta,
    })
}

/// Deletes a created flow's `{data_dir}/flows/{id}.json` config file first and then its SQLite
/// index row. Refuses with `409 Conflict` if another flow or template runs it, or if any session
/// in any known workspace references the flow.
/// (Shipped definitions are templates rather than rows in `flows`; a deleted shipped global
/// definition reappears at the next start unless recorded as hidden.)
pub async fn delete_flow_handler(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let Some(existing) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")).into());
    };
    let used_by = crate::flow_tree_routes::flow_used_by(&state, &flow_id).await?;
    if !used_by.is_empty() {
        let names: Vec<String> = (used_by.iter())
            .map(|f| format!("{} ({})", f.name, f.flow_id))
            .collect();
        let message = format!(
            "Flow '{}' ({flow_id}) is run by other flow(s) and cannot be deleted: {}",
            existing.name,
            names.join(", ")
        );
        return Err(Spec002ApiError::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "id".to_owned(),
                code: "flow_in_use_by_flow".to_owned(),
                message,
            }],
        ));
    }

    let mut referencing_sessions = Vec::new();
    let mut entries = state.db.list_workspaces().await?;
    entries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    for entry in entries {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            for (session_id, session_title) in
                store.db().list_sessions_referencing_flow(&flow_id).await?
            {
                referencing_sessions.push(format!("{session_title} ({session_id})"));
            }
        }
    }
    if !referencing_sessions.is_empty() {
        let message = format!(
            "Flow '{}' ({flow_id}) is referenced by session(s) and cannot be deleted: {}",
            existing.name,
            referencing_sessions.join(", ")
        );
        return Err(Spec002ApiError::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "id".to_owned(),
                code: "flow_in_use_by_session".to_owned(),
                message,
            }],
        ));
    }

    crate::definition_trash::trash_flow(
        &state.data_dir,
        &flow_id,
        &existing.name,
        flow_contracts::now_utc_ms(),
    )
    .await
    .map_err(DaemonError::from)?;
    let deleted = state
        .db
        .delete_flow(&flow_id)
        .await
        .map_err(DaemonError::from)?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")).into())
    }
}

async fn get_flow_config_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowConfigFileDocument>, DaemonError> {
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let Some(graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };
    let doc = load_flow_config_document(&state.data_dir, &graph).await?;
    Ok(Json(doc))
}

async fn duplicate_flow(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(StatusCode, Json<FlowGraph>), DaemonError> {
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    let flow_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&flow_id).map_err(map_safe_id_err)?;
    let Some(mut graph) = state.db.get_flow(&flow_id).await? else {
        return Err(DaemonError::NotFound(format!("flow '{flow_id}' not found")));
    };

    let new_id = FlowId::new(generate_prefixed_ulid("flw"));
    graph.id = new_id.clone();
    graph.name = format!("{} Copy", graph.name);
    if let Some(ref mut ui_meta) = graph.ui_meta {
        ui_meta.is_template = false;
        ui_meta.engine_class = Some(TurnRoundFlowEngine.class_name().to_owned());
        ui_meta.config_file_path = Some(format!("{FLOWS_SUBDIR}/{new_id}.json"));
    }

    validate_flow_for_write(&graph)?;
    // The source's file: a created flow, or else a template.
    let source_file = match tokio::fs::read_to_string(flow_config_path(&state.data_dir, &flow_id))
        .await
    {
        Ok(text) => Some(text),
        Err(_) => tokio::fs::read_to_string(flow_template_config_path(&state.data_dir, &flow_id))
            .await
            .ok(),
    };
    let source = FlowFileSource::stored(source_file.as_deref());
    let source = FlowFileSource {
        settings: Some(source.settings.unwrap_or_default()),
        ..source
    };
    persist_flow_file_with_settings(&state.db, &state.data_dir, &graph, None, Some(source), None)
        .await?;

    Ok((StatusCode::CREATED, Json(graph)))
}

async fn list_flow_graph_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<FlowTemplateListEntry>>, DaemonError> {
    let templates = list_flow_template_entries(&state.data_dir).await?;
    Ok(Json(templates))
}

async fn get_flow_template_config_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FlowConfigFileDocument>, DaemonError> {
    let template_id = FlowId::new(id);
    let doc = load_flow_template_config_document(&state.data_dir, &template_id).await?;
    Ok(Json(doc))
}

async fn duplicate_flow_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(StatusCode, Json<FlowGraph>), DaemonError> {
    let template_id = FlowId::new(id);
    let duplicated = duplicate_flow_template_on_disk(&state.data_dir, &template_id).await?;
    Ok((StatusCode::CREATED, Json(duplicated)))
}

async fn instantiate_flow_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<InstantiateTemplateRequest>>,
) -> Result<(StatusCode, Json<InstantiateTemplateResponse>), Spec002ApiError> {
    let _write_guard = crate::definition_history::lock_definition_writes().await;
    let template_id = FlowId::new(id);
    let _ = validate_safe_flow_id(&template_id)
        .map_err(map_safe_id_err)
        .map_err(Spec002ApiError::from)?;
    ensure_flow_templates_seeded(&state.data_dir)
        .await
        .map_err(Spec002ApiError::from)?;

    let (_, raw_json) = read_flow_template(&state.data_dir, &template_id).await?;

    let raw_val: serde_json::Value = serde_json::from_str(&raw_json)
        .map_err(DaemonError::from)
        .map_err(Spec002ApiError::from)?;
    let raw_errors = detect_raw_command_nodes_in_json(&raw_val);
    if !raw_errors.is_empty() {
        return Err(DaemonError::Validation(raw_errors).into());
    }
    let template_config: FlowConfigFile = serde_json::from_value(raw_val)
        .map_err(DaemonError::from)
        .map_err(Spec002ApiError::from)?;
    ensure_no_secret(&template_config)?;
    ensure_flow_config_cli_ids(&template_config).map_err(DaemonError::from)?;

    let custom_name = body.and_then(|Json(req)| req.name);
    if let Some(ref name) = custom_name {
        ensure_no_secret(name)?;
    }

    let default_harness_id = crate::preferences_routes::chosen_default_harness(&state).await;

    let harness_descriptors = state.harness_registry.descriptors();
    let installed_harnesses: BTreeSet<HarnessId> = state
        .detection_cache
        .get()
        .await
        .into_iter()
        .filter(|det| det.installed)
        .map(|det| det.harness_id)
        .collect();

    let starter_agents: Vec<AgentConfigFile> = parse_json_defs(
        load_agent_definition_entries_from(None),
        |_file_name, cfg: AgentConfigFile| Ok(cfg),
    )
    .into_iter()
    .map(|(_, cfg, _)| cfg)
    .collect();
    let existing_agents = state.db.list_agents().await?;

    let ts_ms = now_utc_ms();
    let plan = plan_template_instantiation(TemplateInstantiationInput {
        template: &template_config,
        starter_agents: &starter_agents,
        existing_agents: &existing_agents,
        custom_name: custom_name.as_deref(),
        default_harness_id: default_harness_id.as_ref(),
        installed_harnesses: &installed_harnesses,
        harness_descriptors: &harness_descriptors,
        now_utc_ms: ts_ms,
    })
    .map_err(|err| match err {
        TemplateInstantiateError::NoInstalledHarnesses { .. } => Spec002ApiError::unprocessable(
            err.to_string(),
            vec![FieldValidationError {
                field: "harnesses".to_owned(),
                code: "no_installed_harnesses".to_owned(),
                message: err.to_string(),
            }],
        ),
        TemplateInstantiateError::UnknownTemplateAgent { .. }
        | TemplateInstantiateError::Compile(_) => {
            Spec002ApiError::unprocessable(err.to_string(), Vec::new())
        }
    })?;

    validate_flow_for_write(&plan.flow).map_err(Spec002ApiError::from)?;

    let mut created_profiles = Vec::with_capacity(plan.created_agents.len());
    for planned in &plan.created_agents {
        let profile =
            agent_profile_from_config_file(&planned.config, state.harness_registry.as_ref(), ts_ms)
                .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;
        let (saved, _rev) = persist_global_agent_config_file_first(
            &state.db,
            &state.data_dir,
            &profile,
            &planned.config,
            false,
            None,
            None,
            None,
        )
        .await?;
        created_profiles.push(saved);
    }

    // The template's settings come along whole, not only the YOLO part its graph carries, and
    // so does its appetite policy.
    persist_flow_file_with_settings(
        &state.db,
        &state.data_dir,
        &plan.flow,
        None,
        Some(FlowFileSource::of(&template_config)),
        None,
    )
    .await
    .map_err(Spec002ApiError::from)?;

    Ok((
        StatusCode::CREATED,
        Json(InstantiateTemplateResponse {
            flow: plan.flow,
            created_agents: created_profiles,
            reused_agent_ids: plan.reused_agent_ids,
        }),
    ))
}

async fn delete_flow_template(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, DaemonError> {
    let template_id = FlowId::new(id);
    delete_flow_template_on_disk(&state.data_dir, &template_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use crate::agent_configs::preconfigured_flow_graph_templates;

    use super::*;

    /// A small flow of its own for the step check and router cases: one step whose nodes are
    /// a writer declaring `docs/architecture.md` (Text), a planner (Cards) capturing
    /// `docs/product-spec.md` by an exact path and `notes/*.md` by a pattern, and a checker.
    fn checked_flow() -> serde_json::Value {
        let link = |id: &str, from: &str, port: &str, to: &str| {
            serde_json::json!({ "id": id, "from_node": from, "from_port": port, "to_node": to,
                "to_port": "prompt", "kind": "Forward", "interaction": "OutputHandoff" })
        };
        let node = |id: &str, agent: &str, y: f64| {
            serde_json::json!({ "node_id": id, "label": id, "agent_id": agent, "turn_id": "spec",
                "position": { "x": 300.0, "y": y } })
        };
        let mut pm = node("agent-pm", "agt_pm", 200.0);
        pm["output_globs"] = serde_json::json!(["docs/product-spec.md", "notes/*.md"]);
        let mut qa = node("agent-qa", "agt_qa", 400.0);
        qa["output_kind"] = serde_json::json!("Verdict");
        serde_json::json!({
            "schema_version": 1, "flow_id": "flw_checked", "name": "Checked", "description": "",
            "is_template": true, "engine_class": "TurnRoundFlowEngine",
            "start_node": { "node_id": "start", "label": "Start", "position": { "x": 0.0, "y": 0.0 } },
            "end_node": { "node_id": "end", "label": "End", "position": { "x": 900.0, "y": 0.0 } },
            "turns": [{ "id": "spec", "order_index": 1, "title": "Spec", "description": "",
                "output_kind": "Text" }],
            "agents": [node("agent-architect", "agt_architect", 0.0), pm, qa],
            "connections": [link("e1", "start", "out", "agent-architect"),
                link("e2", "agent-architect", "text", "agent-pm"),
                link("e3", "agent-pm", "text", "agent-qa")],
            "inputs": [], "loops": [],
        })
    }

    /// The agents of [`checked_flow`]: only the writer's contract is Text.
    fn checked_flow_agents() -> Result<Vec<AgentProfile>, Box<dyn std::error::Error>> {
        let base = (crate::agent_configs::preconfigured_agent_profiles()
            .into_iter()
            .next())
        .ok_or("no agent")?;
        let text = OutputContract::Text {
            expected_files: vec!["docs/architecture.md".to_owned()],
        };
        let agent = |id: &str, output_contract: OutputContract| AgentProfile {
            id: AgentId::new(id),
            output_contract,
            ..base.clone()
        };
        Ok(vec![
            agent("agt_architect", text),
            agent(
                "agt_pm",
                OutputContract::Cards {
                    placeholder_note: None,
                },
            ),
            agent("agt_qa", OutputContract::Verdict),
        ])
    }

    #[test]
    fn step_check_fields_are_optional_and_refused_when_they_point_nowhere()
    -> Result<(), Box<dyn std::error::Error>> {
        let shipped = checked_flow();
        // A flow without the fields loads as before and writes none of them back.
        let (config, _) = validate_and_compile_imported_flow(shipped.clone(), true, true)?;
        let written = serde_json::to_string(&config.turns)?;
        assert!(!written.contains("check_by") && !written.contains("protected_documents"));
        // (step fields of the first step, the refusal it gets; `None` is accepted).
        let cases: [(serde_json::Value, Option<&str>); 14] = [
            (
                serde_json::json!({ "check_by": "agent-qa", "max_check_retries": 5,
                    "protected_documents": [" docs/architecture.md "],
                    "forbid_protected_doc_edits": true }),
                None,
            ),
            (
                serde_json::json!({ "check_by": "agent-ghost" }),
                Some("check_by names unknown agent node 'agent-ghost'"),
            ),
            (
                serde_json::json!({ "check_by": "agent-pm" }),
                Some("check_by names 'agent-pm', which outputs no Verdict"),
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "max_check_retries": 6 }),
                Some("max_check_retries must be at most 5"),
            ),
            (
                serde_json::json!({ "max_check_retries": 2 }),
                Some("max_check_retries needs check_by"),
            ),
            (
                serde_json::json!({ "protected_documents": ["docs/architecture.md"] }),
                Some("protected_documents needs check_by"),
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": ["../outside.md"] }),
                Some("protected_documents path '../outside.md'"),
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": ["/etc/passwd"] }),
                Some("protected_documents path '/etc/passwd'"),
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": ["docs/*.md"] }),
                Some("protected_documents path 'docs/*.md' must name one file"),
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": ["docs/spec.md"] }),
                Some("protected_documents path 'docs/spec.md' is not a document of record"),
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": "docs/architecture.md" }),
                Some("Invalid FlowConfigFile schema"),
            ),
            // A path a node of the step captures: exactly, by a pattern only, by nobody.
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": ["docs/product-spec.md"] }),
                None,
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": ["notes/a.md"] }),
                Some("protected_documents path 'notes/a.md' is not a document of record"),
            ),
            (
                serde_json::json!({ "check_by": "agent-qa", "protected_documents": ["docs/other.md"] }),
                Some("protected_documents path 'docs/other.md' is not a document of record"),
            ),
        ];
        let agents = checked_flow_agents()?;
        let import = |raw: serde_json::Value| {
            let (config, graph) = validate_and_compile_imported_flow(raw, true, true)?;
            validate_protected_documents_declared(&config, &agents)?;
            Ok::<_, DaemonError>((config, graph))
        };
        for (fields, refusal) in cases {
            let mut raw = shipped.clone();
            for (key, value) in fields.as_object().ok_or("fields")? {
                raw["turns"][0][key] = value.clone();
            }
            match (refusal, import(raw.clone())) {
                (None, Ok((config, graph))) => {
                    let first = config.turns.first().ok_or("no step")?;
                    let path = fields["protected_documents"][0].as_str().ok_or("no path")?;
                    let kept = Some(vec![path.trim().to_owned()]);
                    assert_eq!(first.protected_documents, kept);
                    validate_flow_for_write(&graph)?;
                    let saved = TurnRoundFlowEngine.extract_config_file(&graph, true)?;
                    assert_eq!(saved.turns.first(), Some(first));
                }
                (Some(expected), Err(DaemonError::Unprocessable(message))) => {
                    assert!(message.contains(expected), "{message}");
                    // A shape refusal holds for a flow saved from the editor as well.
                    let Ok(config) = serde_json::from_value::<FlowConfigFile>(raw) else {
                        continue;
                    };
                    let graph = TurnRoundFlowEngine.compile_config_to_graph(&config)?;
                    let saved = validate_flow_for_write(&graph);
                    let declared = expected.contains("document of record");
                    assert!(
                        declared
                            || matches!(&saved, Err(DaemonError::Unprocessable(m)) if m.contains(expected)),
                        "{saved:?}"
                    );
                }
                (expected, other) => return Err(format!("{expected:?}: {other:?}").into()),
            }
        }
        Ok(())
    }

    #[test]
    fn question_fields_are_carried_and_a_cap_outside_one_to_eight_is_refused()
    -> Result<(), Box<dyn std::error::Error>> {
        let refused = "max_questions_per_asking must be an integer from 1 to 8";
        // (flow fields, the refusal they get; `None` is accepted).
        let cases: [(serde_json::Value, Option<&str>); 7] = [
            (serde_json::json!({}), None),
            (
                serde_json::json!({ "question_policy": "when_unclear", "max_questions_per_asking": 1 }),
                None,
            ),
            (
                serde_json::json!({ "question_policy": "always", "max_questions_per_asking": 8 }),
                None,
            ),
            (
                serde_json::json!({ "max_questions_per_asking": 0 }),
                Some(refused),
            ),
            (
                serde_json::json!({ "max_questions_per_asking": 9 }),
                Some(refused),
            ),
            (
                serde_json::json!({ "max_questions_per_asking": 2.5 }),
                Some(refused),
            ),
            (
                serde_json::json!({ "question_policy": "sometimes" }),
                Some("Invalid FlowConfigFile schema"),
            ),
        ];
        for (fields, refusal) in cases {
            let mut raw = checked_flow();
            raw["turns"][0]["question_policy"] = serde_json::json!("never");
            for (key, value) in fields.as_object().ok_or("fields")? {
                raw[key] = value.clone();
            }
            match (refusal, validate_and_compile_imported_flow(raw, true, true)) {
                (None, Ok((config, graph))) => {
                    validate_flow_for_write(&graph)?;
                    let saved = TurnRoundFlowEngine.extract_config_file(&graph, true)?;
                    let policy = fields.get("question_policy").cloned();
                    assert_eq!(
                        policy,
                        saved
                            .question_policy
                            .map(serde_json::to_value)
                            .transpose()?
                    );
                    assert_eq!(
                        saved.max_questions_per_asking,
                        config.max_questions_per_asking
                    );
                    let step = saved.turns.first().and_then(|t| t.question_policy);
                    assert_eq!(step, Some(flow_contracts::QuestionAskingPolicy::Never));
                }
                (Some(expected), Err(DaemonError::Unprocessable(message))) => {
                    assert!(message.contains(expected), "{message}");
                }
                (expected, other) => return Err(format!("{expected:?}: {other:?}").into()),
            }
        }
        // A flow saved from the editor with a cap above 8 is refused as well.
        let mut config: FlowConfigFile = serde_json::from_value(checked_flow())?;
        config.max_questions_per_asking = NonZeroU32::new(9);
        let saved = validate_flow_for_write(&TurnRoundFlowEngine.compile_config_to_graph(&config)?);
        assert!(
            matches!(&saved, Err(DaemonError::Unprocessable(m)) if m.contains(refused)),
            "{saved:?}"
        );
        Ok(())
    }

    #[test]
    fn router_route_conditions_are_whitelisted_on_import_and_save()
    -> Result<(), Box<dyn std::error::Error>> {
        let shipped = checked_flow();
        // (route condition, the refusal it gets; `None` is accepted).
        let cases: [(&str, Option<&str>); 6] = [
            ("tag == 'a' && card.folder_id in ['web', 'api']", None),
            ("verdict == 'approved' && iteration < 3", None),
            ("tag == 'needs_fix' && iteration < 3", None),
            ("card.folder_id == 'web' && card.title == 'x'", None),
            (
                "folder == 'web'",
                Some("condition uses unknown name 'folder'"),
            ),
            ("tag ~= 'a'", Some("condition uses unknown operator '~'")),
        ];
        for (when, refusal) in cases {
            let mut raw = shipped.clone();
            raw["routers"] = serde_json::json!([{ "node_id": "router-owner", "label": "Owner",
                "turn_id": raw["turns"][0]["id"].clone(), "position": { "x": 0.0, "y": 0.0 },
                "routes": [{ "id": "r1", "when": when, "is_default": false },
                    { "id": "rest", "is_default": true }] }]);
            let imported = validate_and_compile_imported_flow(raw.clone(), true, true);
            let config: FlowConfigFile = serde_json::from_value(raw)?;
            let saved =
                validate_flow_for_write(&TurnRoundFlowEngine.compile_config_to_graph(&config)?);
            match refusal {
                None => assert!(
                    imported.is_ok() && saved.is_ok(),
                    "{when}: {imported:?} {saved:?}"
                ),
                Some(expected) => {
                    let text = "Router 'router-owner' route 'r1' condition ";
                    for result in [imported.map(|_| ()), saved] {
                        assert!(
                            matches!(&result, Err(DaemonError::Unprocessable(m)) if m.starts_with(text) && m.contains(expected)),
                            "{when}: {result:?}"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn builder_save_keeps_future_keys_drops_cleared_ones_and_refuses_newer_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut graph =
            (preconfigured_flow_graph_templates().into_iter().next()).ok_or("no template")?;
        let (config, body) = builder_flow_file_for_save(&mut graph, None, None, None, None)?;
        let mut stored: serde_json::Value = serde_json::from_str(&body)?;
        let future = serde_json::json!({ "nested": [1, "two"] });
        stored["future_key"] = future.clone();
        // A field the stored file has and the new content clears (an optional key left out).
        let (cleared, old) = [
            ("template_badge", serde_json::json!("b")),
            ("prerequisites", serde_json::json!(["x"])),
            ("sort_index", serde_json::json!(3)),
            ("routers", serde_json::json!([])),
            ("code_nodes", serde_json::json!([])),
            ("talk_lines", serde_json::json!([])),
            ("settings", serde_json::json!({ "max_rounds": 3 })),
        ]
        .into_iter()
        .find(|(key, _)| stored.get(*key).is_none())
        .ok_or_else(|| format!("no optional key left out: {stored}"))?;
        stored[cleared] = old;
        stored["description"] = serde_json::json!("old");
        for written in [None, Some(FlowSettings::default())] {
            let (_, saved) = builder_flow_file_for_save(
                &mut graph.clone(),
                written,
                None,
                None,
                Some(&stored.to_string()),
            )?;
            let saved: serde_json::Value = serde_json::from_str(&saved)?;
            assert_eq!(saved.get("future_key"), Some(&future));
            assert_eq!(saved.get(cleared), None);
            assert_eq!(saved["description"], serde_json::json!(config.description));
        }
        // A secret put into a kept key by hand is refused, never written back by the app.
        let mut with_secret = stored.clone();
        with_secret["future_key"] =
            serde_json::json!({ "token": format!("sk-{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6") });
        let leaked = builder_flow_file_for_save(
            &mut graph.clone(),
            None,
            None,
            None,
            Some(&with_secret.to_string()),
        );
        assert!(
            leaked.is_err(),
            "a kept secret was written back: {leaked:?}"
        );
        stored["schema_version"] = serde_json::json!(2);
        let refused =
            builder_flow_file_for_save(&mut graph, None, None, None, Some(&stored.to_string()));
        assert!(matches!(refused, Err(DaemonError::NewerStore(_))));
        Ok(())
    }

    #[test]
    fn validates_safe_flow_ids_and_prevents_path_traversal() {
        assert!(validate_safe_flow_id(&FlowId::from("tpl_software_factory")).is_ok());
        assert!(validate_safe_flow_id(&FlowId::from("flow-alpha_01")).is_ok());
        assert!(validate_safe_flow_id(&FlowId::from("../escape")).is_err());
        assert!(validate_safe_flow_id(&FlowId::from("a/b")).is_err());
        assert!(validate_safe_flow_id(&FlowId::from("")).is_err());

        let base = Path::new("/tmp/prometheon-data");
        assert!(
            flow_config_path(base, &FlowId::from("../escape")).starts_with(base.join(FLOWS_SUBDIR))
        );
        assert!(
            flow_template_config_path(base, &FlowId::from("../escape"))
                .starts_with(base.join(FLOW_TEMPLATES_SUBDIR))
        );
    }

    /// A builder save takes the draft's settings as written, and a draft without settings keeps
    /// the stored file's settings whole, YOLO included (on the file and on the graph).
    #[test]
    fn builder_save_takes_written_settings_or_keeps_the_stored_ones_whole()
    -> Result<(), Box<dyn std::error::Error>> {
        let file = |settings: serde_json::Value| -> Result<FlowConfigFile, serde_json::Error> {
            serde_json::from_value(serde_json::json!({
                "schema_version": 1, "flow_id": "flw_b", "name": "B", "description": "",
                "is_template": false, "engine_class": "TurnRoundFlowEngine",
                "start_node": {"node_id": "node_start", "label": "Start", "position": {"x": 0.0, "y": 0.0}},
                "end_node": {"node_id": "node_end", "label": "End", "position": {"x": 600.0, "y": 0.0}},
                "turns": [{"id": "turn_exec", "order_index": 1, "title": "Execute", "description": ""}],
                "inputs": [], "loops": [], "connections": [],
                "agents": [{"node_id": "node_worker", "label": "Worker", "agent_id": "agt_cli_claude",
                    "turn_id": "turn_exec", "position": {"x": 300.0, "y": 0.0}}],
                "settings": settings
            }))
        };
        let stored: FlowSettings = serde_json::from_value(serde_json::json!({
            "auto_resolve_gates": ["approve_card"], "auto_answer_questions": true,
            "max_rounds": 3, "delivery_policy": "Manual", "commit_author_mode": "UseGitConfig"
        }))?;
        let stored_text = serde_json::to_string(&file(serde_json::to_value(&stored)?)?)?;
        let written: FlowSettings = serde_json::from_value(serde_json::json!({
            "auto_resolve_gates": ["approve_output"], "max_rounds": 7
        }))?;

        let draft = file(serde_json::to_value(&written)?)?;
        let mut graph = TurnRoundFlowEngine.compile_config_to_graph(&draft)?;
        let saved = builder_flow_config_for_save(
            &mut graph,
            draft.settings.clone(),
            None,
            None,
            Some(&stored_text),
        )?;
        assert_eq!(saved.settings, Some(written));

        let mut draft = file(serde_json::Value::Null)?;
        draft.settings = None;
        let mut graph = TurnRoundFlowEngine.compile_config_to_graph(&draft)?;
        let saved = builder_flow_config_for_save(&mut graph, None, None, None, Some(&stored_text))?;
        assert_eq!(saved.settings, Some(stored));
        let yolo = graph.ui_meta.clone().and_then(|m| m.default_yolo);
        assert_eq!(
            yolo.and_then(|y| y.auto_resolve_gates),
            Some(vec![flow_contracts::GateKind::ApproveCard])
        );

        // The appetite policy likewise: the draft's when it has one, else the stored file's.
        let kept = FlowAppetitePolicy {
            large_minutes: 480,
            ..FlowAppetitePolicy::default()
        };
        let mut with_policy = file(serde_json::Value::Null)?;
        with_policy.appetite = Some(kept);
        let stored_text = serde_json::to_string(&with_policy)?;
        let saved = builder_flow_config_for_save(&mut graph, None, None, None, Some(&stored_text))?;
        assert_eq!(saved.appetite, Some(kept));
        let drafted = FlowAppetitePolicy {
            overflow_ratio: 2.0,
            ..kept
        };
        let saved = builder_flow_config_for_save(
            &mut graph,
            None,
            Some(drafted),
            None,
            Some(&stored_text),
        )?;
        assert_eq!(saved.appetite, Some(drafted));

        // The definition version likewise.
        let (v2, v3) = (NonZeroU32::new(2), NonZeroU32::new(3));
        with_policy.definition_version = v2;
        let stored_text = serde_json::to_string(&with_policy)?;
        let saved = builder_flow_config_for_save(&mut graph, None, None, None, Some(&stored_text))?;
        assert_eq!(saved.definition_version, v2);
        let saved = builder_flow_config_for_save(&mut graph, None, None, v3, Some(&stored_text))?;
        assert_eq!(saved.definition_version, v3);
        Ok(())
    }

    #[tokio::test]
    async fn seeded_templates_persist_once_and_respect_deletion()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        ensure_flow_templates_seeded(tmp.path()).await?;
        let templates = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(templates.len(), 18);
        assert!(
            tmp.path()
                .join(FLOW_TEMPLATES_SUBDIR)
                .join(FLOW_TEMPLATES_SEEDED_MARKER)
                .exists()
        );
        assert!(
            tmp.path()
                .join(FLOW_TEMPLATES_SUBDIR)
                .join(FLOW_TEMPLATES_LAYOUT_V5_MARKER)
                .exists()
        );

        delete_flow_template_on_disk(tmp.path(), &FlowId::from("tpl_direct_cli_harness")).await?;
        ensure_flow_templates_seeded(tmp.path()).await?;
        let remaining = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(remaining.len(), 17);
        assert!(
            !remaining
                .iter()
                .any(|t| t.id.as_str() == "tpl_direct_cli_harness")
        );

        Ok(())
    }

    #[tokio::test]
    async fn layout_v4_migration_refreshes_existing_templates_without_restoring_deleted()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let templates_dir = tmp.path().join(FLOW_TEMPLATES_SUBDIR);
        tokio::fs::create_dir_all(&templates_dir).await?;

        let engine = TurnRoundFlowEngine;
        let all_templates = preconfigured_flow_graph_templates();
        let seeded_ids: HashSet<String> = all_templates
            .iter()
            .map(|t| t.id.as_str().to_owned())
            .collect();
        for mut template in all_templates {
            if template.id.as_str() == "tpl_direct_cli_harness" {
                // Simulate previously deleted built-in template.
                continue;
            }
            for node in &mut template.nodes {
                node.position.x = 0.0;
                node.position.y = 0.0;
            }
            let path = flow_template_config_path(tmp.path(), &template.id);
            let config = engine.extract_config_file(&template, true)?;
            let pretty = serde_json::to_string_pretty(&config)?;
            atomic_write_file(&path, &format!("{pretty}\n")).await?;
        }
        let mut legacy_v2 = String::from(FLOW_TEMPLATES_SEEDED_V2_HEADER);
        legacy_v2.push('\n');
        for id in &seeded_ids {
            legacy_v2.push_str(id);
            legacy_v2.push('\n');
        }
        atomic_write_file(
            &templates_dir.join(FLOW_TEMPLATES_SEEDED_MARKER),
            &legacy_v2,
        )
        .await?;

        ensure_flow_templates_seeded(tmp.path()).await?;
        let migrated = list_flow_template_graphs(tmp.path()).await?;
        assert_eq!(migrated.len(), 17);
        assert!(
            !migrated
                .iter()
                .any(|t| t.id.as_str() == "tpl_direct_cli_harness")
        );
        assert!(templates_dir.join(FLOW_TEMPLATES_LAYOUT_V5_MARKER).exists());

        let sf = migrated
            .iter()
            .find(|t| t.id.as_str() == "tpl_software_factory")
            .ok_or("missing tpl_software_factory")?;
        assert!(sf.nodes.iter().any(|n| n.position.x >= 640.0));

        Ok(())
    }

    fn shipped_flow_template_with(
        flow_id: &str,
        name: &str,
        sort_index: Option<u32>,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let base_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../definitions/flows/tpl_direct_cli_harness.json");
        let mut cfg: FlowConfigFile = serde_json::from_str(&std::fs::read_to_string(base_path)?)?;
        cfg.flow_id = FlowId::from(flow_id);
        cfg.name = name.to_owned();
        cfg.sort_index = sort_index;
        Ok(serde_json::to_string_pretty(&cfg)?)
    }

    #[tokio::test]
    async fn dropped_flow_template_in_definitions_or_data_dir_appears_after_restart_without_restoring_deleted()
    -> Result<(), Box<dyn std::error::Error>> {
        let defs = TempDir::new()?;
        let data_dir = TempDir::new()?;
        let defs_flows = defs.path().join("flows");
        let data_flows = data_dir.path().join(FLOW_TEMPLATES_SUBDIR);
        tokio::fs::create_dir_all(&defs_flows).await?;

        for (id, name, sort_index) in [
            ("tpl_one", "Shipped One", Some(10)),
            ("tpl_two", "Shipped Two", Some(20)),
        ] {
            tokio::fs::write(
                defs_flows.join(format!("{id}.json")),
                shipped_flow_template_with(id, name, sort_index)?,
            )
            .await?;
        }

        // Boot 1: seeds tpl_one and tpl_two while preserving sort_index on disk.
        let boot1 = list_flow_template_graphs_from(data_dir.path(), Some(defs.path())).await?;
        assert_eq!(
            boot1.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["tpl_one", "tpl_two"]
        );
        let seeded_cfg: FlowConfigFile = serde_json::from_str(
            &tokio::fs::read_to_string(flow_template_config_path(
                data_dir.path(),
                &FlowId::from("tpl_one"),
            ))
            .await?,
        )?;
        assert_eq!(seeded_cfg.sort_index, Some(10));

        // User deletes tpl_two.
        tokio::fs::remove_file(flow_template_config_path(
            data_dir.path(),
            &FlowId::from("tpl_two"),
        ))
        .await?;

        // Drop a new template into definitions/flows, another into {data_dir}/flow-templates,
        // a shipped + user pair with the same id (user file must win), and a mismatched-stem file.
        tokio::fs::write(
            defs_flows.join("tpl_from_defs.json"),
            shipped_flow_template_with("tpl_from_defs", "From Defs", Some(0))?,
        )
        .await?;
        tokio::fs::write(
            data_flows.join("tpl_from_data.json"),
            shipped_flow_template_with("tpl_from_data", "From Data", Some(1))?,
        )
        .await?;
        tokio::fs::write(
            defs_flows.join("tpl_override.json"),
            shipped_flow_template_with("tpl_override", "Shipped Override", Some(30))?,
        )
        .await?;
        tokio::fs::write(
            data_flows.join("tpl_override.json"),
            shipped_flow_template_with("tpl_override", "User Override", Some(2))?,
        )
        .await?;
        tokio::fs::write(
            data_flows.join("backup.json"),
            shipped_flow_template_with("tpl_one", "Stale Backup", Some(0))?,
        )
        .await?;

        // Boot 2 (restart): dropped templates appear in sort_index order, user override wins,
        // mismatched-stem backup is skipped, and deleted tpl_two stays deleted.
        let boot2 = list_flow_template_graphs_from(data_dir.path(), Some(defs.path())).await?;
        assert_eq!(
            boot2.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(),
            vec!["tpl_from_defs", "tpl_from_data", "tpl_override", "tpl_one"]
        );
        let overridden = boot2
            .iter()
            .find(|g| g.id.as_str() == "tpl_override")
            .ok_or("missing tpl_override")?;
        assert_eq!(overridden.name, "User Override");

        Ok(())
    }

    #[test]
    fn default_pins_are_optional_and_validated_on_import_and_save()
    -> Result<(), Box<dyn std::error::Error>> {
        let base = checked_flow();
        // Existing v1 flow without default_pins loads cleanly and omits the key on serialization.
        let (cfg, graph) = validate_and_compile_imported_flow(base.clone(), true, true)?;
        assert!(cfg.default_pins.is_none());
        assert!(!serde_json::to_string(&cfg)?.contains("default_pins"));
        validate_flow_for_write(&graph)?;

        // (default_pins JSON, expected error substring; None means accepted).
        let cases: [(serde_json::Value, Option<&str>); 9] = [
            (
                serde_json::json!([
                    { "name": "pass_rate", "label": "Pass Rate", "source": { "kind": "kpi", "kpi_name": "pass_rate" }, "value_kind": "number", "unit": "%" },
                    { "name": "risks", "source": { "kind": "step_output", "step_id": "spec", "field_path": "risks" }, "value_kind": "list" },
                    { "name": "qa_score", "source": { "kind": "node_output", "node_id": "agent-qa", "field_path": "/score" } }
                ]),
                None,
            ),
            (
                serde_json::json!([{ "name": "  ", "source": { "kind": "kpi", "kpi_name": "x" } }]),
                Some("default_pins[0].name must not be empty"),
            ),
            (
                serde_json::json!([
                    { "name": "dup", "source": { "kind": "kpi", "kpi_name": "a" } },
                    { "name": "dup", "source": { "kind": "kpi", "kpi_name": "b" } }
                ]),
                Some("Duplicate default_pins name 'dup'"),
            ),
            (
                serde_json::json!([{ "name": "k", "label": " ", "source": { "kind": "kpi", "kpi_name": "k" } }]),
                Some("default_pins 'k' label must not be empty"),
            ),
            (
                serde_json::json!([{ "name": "k", "unit": "", "source": { "kind": "kpi", "kpi_name": "k" } }]),
                Some("default_pins 'k' unit must not be empty"),
            ),
            (
                serde_json::json!([{ "name": "k", "source": { "kind": "kpi", "kpi_name": "" } }]),
                Some("source.kpi_name must not be empty"),
            ),
            (
                serde_json::json!([{ "name": "s", "source": { "kind": "step_output", "step_id": "missing_step", "field_path": "x" } }]),
                Some("references unknown step_id 'missing_step'"),
            ),
            (
                serde_json::json!([{ "name": "n", "source": { "kind": "node_output", "node_id": "end", "field_path": "x" } }]),
                Some("references unknown node_id 'end'"),
            ),
            (
                serde_json::json!([{ "name": "n", "source": { "kind": "node_output", "node_id": "agent-qa", "field_path": "  " } }]),
                Some("source.field_path must not be empty"),
            ),
        ];

        for (pins_json, expected_err) in cases {
            let mut raw = base.clone();
            raw["default_pins"] = pins_json;
            let imported = validate_and_compile_imported_flow(raw.clone(), true, true);
            match (expected_err, imported) {
                (None, Ok((parsed_cfg, parsed_graph))) => {
                    validate_flow_for_write(&parsed_graph)?;
                    let extracted = TurnRoundFlowEngine.extract_config_file(&parsed_graph, true)?;
                    assert_eq!(extracted.default_pins, parsed_cfg.default_pins);
                }
                (Some(want), Err(DaemonError::Unprocessable(msg))) => {
                    assert!(msg.contains(want), "expected '{want}' in '{msg}'");
                    let parsed_cfg: FlowConfigFile = serde_json::from_value(raw)?;
                    let compiled = TurnRoundFlowEngine.compile_config_to_graph(&parsed_cfg)?;
                    assert!(
                        matches!(validate_flow_for_write(&compiled), Err(DaemonError::Unprocessable(m)) if m.contains(want)),
                        "save path should also reject '{want}'"
                    );
                }
                (want, got) => return Err(format!("case {want:?}: got {got:?}").into()),
            }
        }
        Ok(())
    }

    /// The flow's default responder is a safe agent id on import and on save; the agent need not
    /// exist yet, and a key-shaped value is refused by the secret scan of the whole flow.
    #[test]
    fn default_responder_is_a_safe_agent_id_on_import_and_save()
    -> Result<(), Box<dyn std::error::Error>> {
        let secret = format!("sk-live-{}", "a1".repeat(12));
        let cases: [(&str, Option<&str>); 5] = [
            ("agt_not_in_this_flow", None),
            ("../escape", Some("default_responder_agent_id '../escape'")),
            ("agt lead", Some("default_responder_agent_id 'agt lead'")),
            ("", Some("default_responder_agent_id ''")),
            (&secret, Some("forbidden_secret")),
        ];
        for (agent_id, refusal) in cases {
            let mut raw = checked_flow();
            raw["default_responder_agent_id"] = serde_json::json!(agent_id);
            let config: FlowConfigFile = serde_json::from_value(raw.clone())?;
            let graph = TurnRoundFlowEngine.compile_config_to_graph(&config)?;
            let results = [
                validate_and_compile_imported_flow(raw, true, true).map(|_| ()),
                validate_flow_for_write(&graph),
            ];
            for result in results {
                match (refusal, result) {
                    (None, Ok(())) => {}
                    (Some(want), Err(DaemonError::Unprocessable(message))) => {
                        assert!(message.contains(want), "{message}");
                    }
                    (Some(want), Err(DaemonError::FieldValidation(errors))) => {
                        let first = errors.first().ok_or("no error")?;
                        assert_eq!(first.code, want);
                        assert!(first.field.ends_with("default_responder_agent_id"));
                    }
                    (want, got) => return Err(format!("{agent_id} {want:?}: {got:?}").into()),
                }
            }
            let saved = TurnRoundFlowEngine.extract_config_file(&graph, true)?;
            assert_eq!(
                saved.default_responder_agent_id,
                config.default_responder_agent_id
            );
        }
        Ok(())
    }
}
