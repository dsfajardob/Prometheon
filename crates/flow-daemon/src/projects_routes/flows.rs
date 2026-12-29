//! Flow template listing, project flow bindings, and project flow execution routes.

use std::collections::HashMap;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
};
use flow_contracts::{
    AgentId, AgentProfile, FieldValidationError, FlowConfigFile, FlowTemplate, FlowTemplateId,
    ProjectFlowBinding, ProjectFlowView, ProjectId, ProjectSpecStatus, RunProjectFlowRequest,
    StartRunResponse, UpdateFlowBindingRequest, now_utc_ms,
};
use flow_engine::{evaluate_flow_binding, flow_template_from_config};

use crate::{
    agent_configs::build_harness_overviews, error::Spec002ApiError,
    flow_configs::list_valid_flow_configs, routes::AppState, run_manager::RunLaunch,
    workspace_stores::WorkspaceLookup,
};

use super::{agents, open_project_store_for_write, specs};

pub(super) async fn load_flow_definition_configs(
    state: &AppState,
) -> Result<Vec<FlowConfigFile>, Spec002ApiError> {
    list_valid_flow_configs(&state.db, &state.data_dir)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to load flow definitions: {err}")))
}

pub(super) async fn list_flow_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<FlowTemplate>>, Spec002ApiError> {
    let agents_map: HashMap<AgentId, AgentProfile> = agents::list_agents_for_scope(&state, None)
        .await?
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();
    let templates = load_flow_definition_configs(&state)
        .await?
        .iter()
        .map(|config| flow_template_from_config(config, &agents_map))
        .collect();
    Ok(Json(templates))
}

pub(super) async fn list_project_flows(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<ProjectFlowView>>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let agents_map: HashMap<AgentId, AgentProfile> =
        agents::list_agents_for_scope(&state, Some(&project_id))
            .await?
            .into_iter()
            .map(|agent| (agent.id.clone(), agent))
            .collect();

    let templates: Vec<FlowTemplate> = load_flow_definition_configs(&state)
        .await?
        .iter()
        .map(|config| flow_template_from_config(config, &agents_map))
        .collect();
    let bindings = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => store.db().get_project_flow_bindings(&project_id).await?,
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_) => Vec::new(),
    };
    let mut bindings_by_id: HashMap<FlowTemplateId, ProjectFlowBinding> = bindings
        .into_iter()
        .map(|binding| (binding.flow_template_id.clone(), binding))
        .collect();

    let harnesses = build_harness_overviews(
        state.harness_registry.descriptors(),
        state.detection_cache.get().await,
    );

    let mut views = Vec::with_capacity(templates.len());
    for template in templates {
        let binding = bindings_by_id
            .remove(&template.id)
            .unwrap_or_else(|| ProjectFlowBinding {
                project_id: project_id.clone(),
                flow_template_id: template.id.clone(),
                slot_assignments: HashMap::new(),
                updated_at_utc_ms: entry.updated_at_utc_ms,
            });

        let evaluation = evaluate_flow_binding(
            &template,
            &binding.slot_assignments,
            &agents_map,
            &harnesses,
            false,
        );

        views.push(ProjectFlowView {
            template,
            binding,
            ready_to_run: evaluation.ready_to_run,
            slot_readiness: evaluation.slot_readiness,
        });
    }

    Ok(Json(views))
}

pub(super) async fn update_project_flow_binding(
    State(state): State<AppState>,
    AxumPath((id, flow_id)): AxumPath<(String, String)>,
    Json(req): Json<UpdateFlowBindingRequest>,
) -> Result<Json<ProjectFlowView>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let Some(config) = load_flow_definition_configs(&state)
        .await?
        .into_iter()
        .find(|candidate| candidate.flow_id.as_str() == flow_id)
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Flow template '{flow_id}' not found"
        )));
    };
    let store = open_project_store_for_write(&state, &entry.root_path).await?;
    let agents_map: HashMap<AgentId, AgentProfile> =
        agents::list_agents_for_scope(&state, Some(&project_id))
            .await?
            .into_iter()
            .map(|agent| (agent.id.clone(), agent))
            .collect();
    let template = flow_template_from_config(&config, &agents_map);

    let harnesses = build_harness_overviews(
        state.harness_registry.descriptors(),
        state.detection_cache.get().await,
    );

    let evaluation = evaluate_flow_binding(
        &template,
        &req.slot_assignments,
        &agents_map,
        &harnesses,
        true,
    );

    if !evaluation.validation_errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Flow slot binding validation failed",
            evaluation.validation_errors,
        ));
    }

    let binding = ProjectFlowBinding {
        project_id,
        flow_template_id: template.id.clone(),
        slot_assignments: req.slot_assignments,
        updated_at_utc_ms: now_utc_ms(),
    };

    let saved = store.db().upsert_project_flow_binding(&binding).await?;

    Ok(Json(ProjectFlowView {
        template,
        binding: saved,
        ready_to_run: evaluation.ready_to_run,
        slot_readiness: evaluation.slot_readiness,
    }))
}

pub(super) async fn run_project_flow(
    State(state): State<AppState>,
    AxumPath((id, flow_id)): AxumPath<(String, String)>,
    Json(req): Json<RunProjectFlowRequest>,
) -> Result<(StatusCode, Json<StartRunResponse>), Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let Some(config) = load_flow_definition_configs(&state)
        .await?
        .into_iter()
        .find(|candidate| candidate.flow_id.as_str() == flow_id)
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Flow template '{flow_id}' not found"
        )));
    };

    let effective_brief = resolve_effective_brief(&state, &project_id, &req).await?;
    let response = state
        .run_manager
        .start_run(RunLaunch::Config {
            config: Box::new(config),
            workspace_root: entry.root_path,
            brief: effective_brief,
        })
        .await?;

    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn resolve_effective_brief(
    state: &AppState,
    project_id: &ProjectId,
    req: &RunProjectFlowRequest,
) -> Result<String, Spec002ApiError> {
    let trimmed_brief = req.brief.trim();

    let Some(ref spec_id) = req.spec_id else {
        if trimmed_brief.is_empty() {
            return Err(Spec002ApiError::unprocessable(
                "A task brief or active spec is required",
                vec![FieldValidationError {
                    field: "brief".to_owned(),
                    code: "required".to_owned(),
                    message: "Provide a task brief or select an active project spec".to_owned(),
                }],
            ));
        }
        return Ok(trimmed_brief.to_owned());
    };

    let (_, detail) = specs::find_spec_across_workspaces(state, spec_id, true)
        .await?
        .into_write_result(format!("Spec '{spec_id}' not found"))?;

    if &detail.spec.project_id != project_id {
        return Err(Spec002ApiError::unprocessable(
            "Selected spec does not belong to this project",
            vec![FieldValidationError {
                field: "spec_id".to_owned(),
                code: "spec_wrong_project".to_owned(),
                message: format!("Spec '{spec_id}' belongs to a different project"),
            }],
        ));
    }

    if detail.spec.status == ProjectSpecStatus::Archived {
        return Err(Spec002ApiError::unprocessable(
            "Archived specs cannot be used to launch a flow run",
            vec![FieldValidationError {
                field: "spec_id".to_owned(),
                code: "archived_spec".to_owned(),
                message: format!(
                    "Spec '{}' is archived and cannot be selected to launch a flow run",
                    detail.spec.title
                ),
            }],
        ));
    }

    let spec_markdown = detail
        .versions
        .iter()
        .find(|version| version.version == detail.spec.current_version)
        .or_else(|| detail.versions.last())
        .map_or("", |version| version.markdown_body.as_str())
        .trim();

    if trimmed_brief.is_empty() && spec_markdown.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Task brief and selected spec body are both empty",
            vec![FieldValidationError {
                field: "brief".to_owned(),
                code: "required".to_owned(),
                message: "Provide a task brief or non-empty spec content".to_owned(),
            }],
        ));
    }

    if trimmed_brief.is_empty() {
        Ok(spec_markdown.to_owned())
    } else if spec_markdown.is_empty() {
        Ok(trimmed_brief.to_owned())
    } else {
        Ok(format!(
            "{trimmed_brief}\n\n## Specification: {} (v{})\n\n{spec_markdown}",
            detail.spec.title, detail.spec.current_version
        ))
    }
}
