#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    AgentId, AgentOverride, AgentProfile, DisabledNodeEffect, EffortId, FieldValidationError,
    FlowId, FlowNode, HarnessDescriptor, HarnessId, NodeId, NodeKind, OverrideLayer,
    PredictDisabledEffectsRequest, ProjectAgentOverrideRow, ProjectAgentOverrideUpdate,
    ProjectAgentOverridesResponse, ProjectId, ResolvedAgentSettings,
    UpsertProjectAgentOverridesRequest, now_utc_ms,
};
use flow_engine::{
    agent_profile_rules::validate_env_names, predict_disabled_node_effects, resolve_agent_settings,
};
use serde::Deserialize;

use crate::{
    definitions::{
        agent_cli_id_errors, ensure_no_secret, output_path_errors, typed_fallback_id_errors,
    },
    error::{DaemonError, Spec002ApiError},
    overrides_db::{
        ALL_AGENTS_SCOPE_KEY, OverrideRevisionConflict, UpsertOverrideError, is_empty_override,
        merge_agent_override, read_settings_file_overrides,
    },
    projects_routes::open_project_store_for_write,
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceUnavailable},
};

#[derive(Debug, Deserialize)]
struct ResolvedAgentQuery {
    flow_id: Option<String>,
    node_id: Option<String>,
}

/// Builds the sub-router for project agent overrides and disabled-node impact prediction
/// (nested under `/api`).
pub fn overrides_router() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{id}/agent-overrides",
            get(get_project_agent_overrides).put(put_project_agent_overrides),
        )
        .route(
            "/projects/{id}/agents/{agent_id}/resolved",
            get(get_resolved_project_agent),
        )
        .route(
            "/flows/{id}/disabled-effects",
            post(predict_disabled_effects),
        )
}

async fn harness_context(
    state: &AppState,
) -> (BTreeMap<HarnessId, HarnessDescriptor>, BTreeSet<HarnessId>) {
    let harnesses = state
        .harness_registry
        .descriptors()
        .into_iter()
        .map(|d| (d.harness_id.clone(), d))
        .collect();
    let installed = state
        .detection_cache
        .get()
        .await
        .into_iter()
        .filter(|d| d.installed)
        .map(|d| d.harness_id)
        .collect();
    (harnesses, installed)
}

async fn load_overrides_readonly(
    state: &AppState,
    project_id: &ProjectId,
    root_path: &Path,
) -> Result<
    (
        Option<ProjectAgentOverrideRow>,
        Vec<ProjectAgentOverrideRow>,
        Vec<AgentProfile>,
    ),
    Spec002ApiError,
> {
    match state.workspaces.lookup(root_path).await? {
        WorkspaceLookup::Open(store) => {
            let (mut all, mut rows) = store.db().list_project_agent_overrides().await?;
            if let Some(row) = all.as_mut() {
                let _ = crate::plugin_context::migrate_legacy_for_installed(
                    &state.data_dir,
                    &mut row.override_patch.legacy_fields,
                    &mut row.override_patch.plugins,
                );
            }
            for row in &mut rows {
                let _ = crate::plugin_context::migrate_legacy_for_installed(
                    &state.data_dir,
                    &mut row.override_patch.legacy_fields,
                    &mut row.override_patch.plugins,
                );
            }
            let project_agents = store.db().list_project_agents(project_id).await?;
            Ok((all, rows, project_agents))
        }
        WorkspaceLookup::Uninitialized(paths) => {
            let (mut all, mut rows) = read_settings_file_overrides(&paths.settings_file).await?;
            if let Some(row) = all.as_mut() {
                let _ = crate::plugin_context::migrate_legacy_for_installed(
                    &state.data_dir,
                    &mut row.override_patch.legacy_fields,
                    &mut row.override_patch.plugins,
                );
            }
            for row in &mut rows {
                let _ = crate::plugin_context::migrate_legacy_for_installed(
                    &state.data_dir,
                    &mut row.override_patch.legacy_fields,
                    &mut row.override_patch.plugins,
                );
            }
            Ok((all, rows, Vec::new()))
        }
        WorkspaceLookup::Outdated(paths) => {
            Err(WorkspaceUnavailable::outdated(&paths.workspace_root).into_api_error())
        }
        WorkspaceLookup::Unavailable(reason) => Err(reason.into_api_error()),
    }
}

async fn build_overrides_response(
    state: &AppState,
    all_agents: Option<ProjectAgentOverrideRow>,
    agent_overrides: Vec<ProjectAgentOverrideRow>,
    project_agents: Vec<AgentProfile>,
) -> Result<ProjectAgentOverridesResponse, Spec002ApiError> {
    let mut agents = state.db.list_agents().await?;
    agents.extend(project_agents);
    agents.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });

    let by_agent: BTreeMap<AgentId, &AgentOverride> = agent_overrides
        .iter()
        .filter_map(|row| row.agent_id.clone().map(|id| (id, &row.override_patch)))
        .collect();
    let (harnesses, installed) = harness_context(state).await;
    let resolved_agents = agents
        .iter()
        .map(|agent| {
            let mut layers = Vec::with_capacity(2);
            if let Some(ref all) = all_agents {
                layers.push((OverrideLayer::ProjectAllAgents, &all.override_patch));
            }
            if let Some(proj) = by_agent.get(&agent.id) {
                layers.push((OverrideLayer::Project, *proj));
            }
            resolve_agent_settings(agent, &layers, &harnesses, &installed)
        })
        .collect();

    Ok(ProjectAgentOverridesResponse {
        all_agents,
        agent_overrides,
        resolved_agents,
    })
}

fn validate_override_update(
    idx: usize,
    upd: &ProjectAgentOverrideUpdate,
) -> Result<(), Spec002ApiError> {
    if let Some(agent_id) = &upd.agent_id {
        let trimmed = agent_id.as_str().trim();
        if trimmed.is_empty() || trimmed == ALL_AGENTS_SCOPE_KEY {
            let msg = format!(
                "Invalid agent_id '{}' in override update {idx}",
                agent_id.as_str()
            );
            return Err(Spec002ApiError::unprocessable(
                msg.clone(),
                vec![FieldValidationError {
                    field: format!("updates[{idx}].agent_id"),
                    code: "invalid_agent_id".to_owned(),
                    message: msg,
                }],
            ));
        }
    }

    ensure_no_secret(&upd.override_patch)?;

    let prefix = format!("updates[{idx}].override_patch");
    let errors = agent_override_option_errors(&prefix, &upd.override_patch);
    if let Some(first) = errors.first() {
        return Err(Spec002ApiError::unprocessable(
            first.message.clone(),
            errors,
        ));
    }
    Ok(())
}

/// The CLI-option checks of an agent change: a model, effort or fallback id that could be
/// read as an option, environment variable names, and an output path a run cannot use. Fields
/// are named under `prefix`.
pub(crate) fn agent_override_option_errors(
    prefix: &str,
    patch: &AgentOverride,
) -> Vec<FieldValidationError> {
    let mut errors = agent_cli_id_errors(
        prefix,
        prefix,
        patch.model.as_deref(),
        patch.effort.as_ref().map(EffortId::as_str),
        patch.fallback_models.as_deref().unwrap_or(&[]),
    );
    let typed = patch.fallbacks.as_ref().map_or(&[][..], |f| f.entries());
    errors.extend(typed_fallback_id_errors(prefix, typed));
    if let Some(env_names) = patch.env_names.as_deref() {
        errors.extend(validate_env_names(env_names));
    }
    errors.extend(output_path_errors(prefix, patch));
    errors
}

fn extract_flow_node_override(node: &FlowNode) -> Option<AgentOverride> {
    let mut merged = AgentOverride::default();
    if let NodeKind::Agent {
        overrides: Some(ov),
        ..
    } = &node.kind
    {
        merged = merge_agent_override(&merged, ov);
    }
    if let Some(ui) = &node.ui_meta {
        if let Some(patch) = &ui.override_patch {
            merged = merge_agent_override(&merged, patch);
        }
        if let Some(enabled) = ui.enabled
            && (merged.enabled.is_none() || !enabled)
        {
            merged.enabled = Some(enabled);
        }
    }
    (!is_empty_override(&merged)).then_some(merged)
}

async fn get_project_agent_overrides(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ProjectAgentOverridesResponse>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let entry =
        state.db.get_workspace(&project_id).await?.ok_or_else(|| {
            Spec002ApiError::not_found(format!("Project '{project_id}' not found"))
        })?;

    let (all_agents, agent_overrides, project_agents) =
        load_overrides_readonly(&state, &project_id, &entry.root_path).await?;
    Ok(Json(
        build_overrides_response(&state, all_agents, agent_overrides, project_agents).await?,
    ))
}

async fn put_project_agent_overrides(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(mut req): Json<UpsertProjectAgentOverridesRequest>,
) -> Result<Response, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let entry =
        state.db.get_workspace(&project_id).await?.ok_or_else(|| {
            Spec002ApiError::not_found(format!("Project '{project_id}' not found"))
        })?;

    for upd in &mut req.updates {
        let _ = crate::plugin_context::migrate_legacy_for_installed(
            &state.data_dir,
            &mut upd.override_patch.legacy_fields,
            &mut upd.override_patch.plugins,
        );
    }
    for (idx, upd) in req.updates.iter().enumerate() {
        validate_override_update(idx, upd)?;
    }

    let store = open_project_store_for_write(&state, &entry.root_path).await?;
    let settings_file = store.lock_settings_file().await;
    let upserted = store
        .db()
        .upsert_project_agent_overrides(&req.updates, now_utc_ms(), &store.paths().settings_file)
        .await;
    drop(settings_file);
    let (all_agents, agent_overrides) = match upserted {
        Ok(res) => res,
        Err(UpsertOverrideError::RevisionConflict(conflict)) => {
            let OverrideRevisionConflict {
                scope_key,
                expected_revision,
                current_revision,
                current_row,
            } = *conflict;
            return Ok((
                StatusCode::CONFLICT,
                Json(serde_json::json!({
                    "status": 409,
                    "code": "revision_conflict",
                    "detail": format!(
                        "Override revision conflict for '{scope_key}': expected {expected_revision}, current is {current_revision}"
                    ),
                    "scope_key": scope_key,
                    "expected_revision": expected_revision,
                    "current_revision": current_revision,
                    "current_row": current_row,
                })),
            )
                .into_response());
        }
        Err(UpsertOverrideError::Db(err)) => return Err(err.into()),
    };

    let project_agents = store.db().list_project_agents(&project_id).await?;
    Ok(
        Json(build_overrides_response(&state, all_agents, agent_overrides, project_agents).await?)
            .into_response(),
    )
}

async fn get_resolved_project_agent(
    State(state): State<AppState>,
    AxumPath((id, agent_id_raw)): AxumPath<(String, String)>,
    Query(query): Query<ResolvedAgentQuery>,
) -> Result<Json<ResolvedAgentSettings>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let agent_id = AgentId::new(agent_id_raw);
    let entry =
        state.db.get_workspace(&project_id).await?.ok_or_else(|| {
            Spec002ApiError::not_found(format!("Project '{project_id}' not found"))
        })?;

    let (all_agents, agent_overrides, project_agents) =
        load_overrides_readonly(&state, &project_id, &entry.root_path).await?;
    let agent =
        match project_agents.into_iter().find(|a| a.id == agent_id) {
            Some(found) => found,
            None => state.db.get_agent(&agent_id).await?.ok_or_else(|| {
                Spec002ApiError::not_found(format!("Agent '{agent_id}' not found"))
            })?,
        };

    let flow_id_opt = query
        .flow_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let node_id_opt = query
        .node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let flow_node_override = match (flow_id_opt, node_id_opt) {
        (Some(fid), Some(nid)) => {
            let flow_id = FlowId::new(fid);
            let flow =
                state.db.get_flow(&flow_id).await?.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Flow '{flow_id}' not found"))
                })?;
            let node = flow
                .nodes
                .iter()
                .find(|n| n.id.as_str() == nid)
                .ok_or_else(|| {
                    Spec002ApiError::not_found(format!(
                        "Node '{nid}' not found in flow '{flow_id}'"
                    ))
                })?;
            extract_flow_node_override(node)
        }
        (None, None) => None,
        _ => {
            return Err(Spec002ApiError::bad_request(
                "Both flow_id and node_id are required when resolving a flow node override",
            ));
        }
    };

    let project_override = agent_overrides
        .iter()
        .find(|row| row.agent_id.as_ref() == Some(&agent_id));
    let mut layers = Vec::with_capacity(3);
    if let Some(ref flow_ov) = flow_node_override {
        layers.push((OverrideLayer::FlowNode, flow_ov));
    }
    if let Some(ref all) = all_agents {
        layers.push((OverrideLayer::ProjectAllAgents, &all.override_patch));
    }
    if let Some(proj) = project_override {
        layers.push((OverrideLayer::Project, &proj.override_patch));
    }

    let (harnesses, installed) = harness_context(&state).await;
    Ok(Json(resolve_agent_settings(
        &agent, &layers, &harnesses, &installed,
    )))
}

async fn predict_disabled_effects(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PredictDisabledEffectsRequest>,
) -> Result<Json<Vec<DisabledNodeEffect>>, DaemonError> {
    let flow_id = FlowId::new(id);
    let graph = state
        .db
        .get_flow(&flow_id)
        .await?
        .ok_or_else(|| DaemonError::NotFound(format!("flow '{flow_id}' not found")))?;
    let disabled: BTreeSet<NodeId> = req.disabled_node_ids.into_iter().collect();
    Ok(Json(predict_disabled_node_effects(&graph, &disabled)))
}
