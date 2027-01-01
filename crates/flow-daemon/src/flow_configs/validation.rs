//! Structural, semantic, and subflow-tree validation for declarative flow definitions.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentId, AgentProfile, DashboardPinSource, FLOW_FILE_SCHEMA_VERSION, FlowConfigFile,
    FlowEngineBackend, FlowGraph, FlowId, FlowValue, FrozenTreeFlow, HarnessDescriptor, HarnessId,
    MAX_CHECK_RETRIES, MAX_CHILD_DEPTH, MAX_TREE_FLOWS, NodeId, NodeKind, OutputContract,
    OutputKind, ProjectSettingsFile, QUESTIONS_PER_ASKING_MAX, RouterBranchRule,
    ValidateFlowResponse, ValidationDiagnostic, ValidationError, WorkspacePaths,
    documents_of_record_paths,
};
use flow_engine::{
    TurnRoundFlowEngine, ValidationContext,
    conditions::{ConditionError, parse_condition},
    session_engine::{
        spec_check::protectable_documents,
        tree::{lookup_frozen_flow, resolve_frozen_tree},
    },
    subflow_validation::{flow_uses, subflow_given_warnings, validate_subflow_tree},
    validate_authored_flow, validate_flow_diagnostics,
};

use crate::{
    db::DaemonDb,
    definitions::{ensure_flow_config_cli_ids, ensure_flow_graph_cli_ids, ensure_no_secret},
    error::DaemonError,
    routes::AppState,
    workspace_stores::{WorkspaceLookup, is_blank_or_relative_path},
};

use super::{
    persistence::load_flow_config_document, templates::load_flow_template_config_document,
    validate_safe_flow_id,
};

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
pub(super) fn check_question_cap(cap: Option<&serde_json::Value>) -> Result<(), DaemonError> {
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
pub(super) fn validate_protected_documents_declared(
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

pub(super) async fn collect_workspace_project_agents(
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
pub(super) async fn check_subflow_tree(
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
pub(super) fn refuse_first(found: Vec<ValidationDiagnostic>) -> Result<(), DaemonError> {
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

pub(super) fn validate_flow_config_structure(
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

pub(super) fn parse_valid_flow_config(
    config: FlowConfigFile,
) -> Result<(FlowConfigFile, FlowGraph), String> {
    validate_flow_config_structure(&config, false).map_err(|err| err.to_string())?;
    let graph = TurnRoundFlowEngine
        .compile_config_to_graph(&config)
        .map_err(|err| err.to_string())?;
    validate_authored_flow(&graph).map_err(|errs| format!("{errs:?}"))?;
    Ok((config, graph))
}

pub(super) fn migrate_flow_config_legacy_switches(data_dir: &Path, config: &mut FlowConfigFile) {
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

pub(super) fn parse_valid_flow_config_value_with_dir(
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

pub(super) fn json_flow_id(val: &serde_json::Value) -> &str {
    val.get("flow_id")
        .or_else(|| val.get("id"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_in_a_code_programs_fixed_words_or_values_is_refused_where_the_flow_is_written() {
        let key = format!("sk-{}", "a1".repeat(12));
        let graph_of = |args: Vec<String>, value: &str| FlowGraph {
            id: FlowId::from("flw_program"),
            name: "Program".to_owned(),
            description: String::new(),
            nodes: vec![flow_contracts::FlowNode {
                id: NodeId::from("code-1"),
                label: "Fetch".to_owned(),
                position: flow_contracts::NodePosition { x: 0.0, y: 0.0 },
                kind: NodeKind::Code {
                    language: flow_contracts::CodeLanguage::Python,
                    script: String::new(),
                    output_kind: OutputKind::Data,
                    writes_code: false,
                    timeout_secs: 60,
                    env_names: Vec::new(),
                    reviewed: true,
                    data_fields: None,
                    program: Some(flow_contracts::CodeProgramDef {
                        file: Some("scripts/fetch.py".to_owned()),
                        runner: Some(flow_contracts::CodeRunner::Python),
                        args: Some(args),
                        inputs: Some(vec![flow_contracts::CodeInputDef {
                            name: "auth".to_owned(),
                            value: Some(serde_json::Value::String(value.to_owned())),
                            required: None,
                        }]),
                    }),
                },
                inputs: Vec::new(),
                outputs: Vec::new(),
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };
        let refused_field = |graph: &FlowGraph| match validate_flow_for_write(graph) {
            Err(DaemonError::FieldValidation(refused)) => {
                refused.first().map(|e| (e.code.clone(), e.field.clone()))
            }
            Ok(()) | Err(_) => None,
        };
        let secret = |field: &str| Some(("forbidden_secret".to_owned(), field.to_owned()));
        assert_eq!(
            refused_field(&graph_of(vec!["--key".to_owned(), key.clone()], "plain")),
            secret("nodes[0].kind.Code.program.args[1]")
        );
        assert_eq!(
            refused_field(&graph_of(vec!["--key".to_owned()], &key)),
            secret("nodes[0].kind.Code.program.inputs[0].value")
        );
        assert_eq!(
            refused_field(&graph_of(vec!["--rounds".to_owned()], "7")),
            None
        );
    }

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
