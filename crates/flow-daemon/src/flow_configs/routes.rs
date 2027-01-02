//! Axum REST router, import/export, creation payload parsing, duplication, template
//! instantiation, and deletion handlers for declarative flows and flow templates.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use flow_contracts::{
    AgentConfigFile, AgentId, AgentProfile, FieldValidationError, FlowConfigFile,
    FlowConfigFileDocument, FlowEngineBackend, FlowGraph, FlowGraphUiMeta, FlowId, FlowNode,
    FlowRoundDef, FlowTemplateListEntry, FlowTurnDef, FlowValue, HarnessId, ImportFlowResponse,
    ImportQuarantineReport, InstantiateTemplateRequest, InstantiateTemplateResponse, NodeId,
    NodeKind, NodePosition, PluginId, StepId, default_ports_for_kind, generate_prefixed_ulid,
    now_utc_ms,
};
use flow_engine::{
    TemplateInstantiateError, TemplateInstantiationInput, TurnRoundFlowEngine,
    plan_template_instantiation, quarantine_imported_flow_with_switches, validate_authored_flow,
};
use serde::Deserialize;

use crate::{
    agent_configs::{
        PersistAgentOptions, agent_profile_from_config_file, persist_global_agent_config_file_first,
    },
    definitions::{
        atomic_write_file, ensure_flow_config_cli_ids, ensure_no_secret,
        load_agent_definition_entries_from, parse_json_defs,
    },
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    workspace_stores::{WorkspaceLookup, is_blank_or_relative_path},
};

use super::{
    FLOWS_SUBDIR, flow_config_path, flow_template_config_path, map_safe_id_err,
    persistence::{
        FlowFileSource, flow_file_body, load_flow_config_document, persist_flow_file_with_settings,
        stored_definition_version,
    },
    templates::{
        delete_flow_template_on_disk, duplicate_flow_template_on_disk,
        ensure_flow_templates_seeded, list_flow_template_entries,
        load_flow_template_config_document, read_flow_template,
    },
    validate_safe_flow_id,
    validation::{
        check_question_cap, collect_workspace_project_agents, detect_raw_command_nodes_in_json,
        migrate_flow_config_legacy_switches, validate_flow_config_structure,
        validate_flow_for_write, validate_protected_documents_declared,
    },
};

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
    let declared_refs: Vec<(&PluginId, &[flow_contracts::PluginAgentSwitchDef])> =
        declared_switches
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
    raw_value: &serde_json::Value,
) -> Result<FlowGraph, DaemonError> {
    ensure_no_secret(raw_value)?;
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
        let raw_errors = detect_raw_command_nodes_in_json(raw_value);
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

    crate::definition_trash::trash_flow(&state.data_dir, &flow_id, &existing.name, now_utc_ms())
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
    for planned in plan.created_agents {
        let profile =
            agent_profile_from_config_file(&planned.config, state.harness_registry.as_ref(), ts_ms)
                .map_err(|msg| Spec002ApiError::unprocessable(msg, Vec::new()))?;
        let (saved, _rev) = persist_global_agent_config_file_first(
            &state.db,
            &state.data_dir,
            &profile,
            planned.config,
            PersistAgentOptions::default(),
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
