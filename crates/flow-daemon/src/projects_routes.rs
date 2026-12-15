#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use flow_contracts::{
    AgentId, AgentInvocation, AgentProfile, AgentRuntimeConfig, AssetStore, BaseFlowKind,
    ConversationMode, CopySpecToProjectRequest, CopySpecToProjectResponse,
    CreateAgentProfileRequest, CreateProjectRequest, CreateProjectSpecRequest,
    DEFAULT_CORE_INSTRUCTION, DetectedProvider, EdgeInteraction, EdgeKind, FieldValidationError,
    FlowConfigFile, FlowConnectionDef, FlowEngineBackend, FlowId, FlowRoleSlot, FlowSlotLoopBack,
    FlowTemplate, FlowTemplateId, FlowValue, FolderAccessMode, HarnessId, LinkedFolder, NodeId,
    OutputContract, OutputKind, PortId, Project, ProjectFlowBinding, ProjectFlowView, ProjectId, ProjectSpecDetail, ProjectSpecStatus, ProjectSpecSummary,
    ProjectSpecVersion, RunSingleAgentFlowRequest, SpecId, StartRunResponse,
    UpdateAgentProfileRequest, UpdateFlowBindingRequest, UpdateProjectRequest,
    UpdateProjectSpecRequest, generate_linked_folder_id, generate_spec_version_id, now_utc_ms,
    ports,
};
use flow_engine::{
    TurnRoundFlowEngine, compose_system_prompt, evaluate_flow_binding, is_safe_relative_path,
    render_agent_main_prompt, validate_agent_profile_fields, validate_asset_output_subdir,
};
use flow_harnesses::harness_backend_for;
use serde::Deserialize;

use crate::{
    agent_configs::{
        delete_agent_config_file_on_disk, preconfigured_flow_template_configs_from,
        sync_agent_config_file_on_disk,
    },
    definitions::{
        definition_sort_key, harness_model_to_catalog_model, load_harness_definitions,
        scan_json_defs,
    },
    error::Spec002ApiError,
    flow_configs::{FLOW_TEMPLATES_SUBDIR, FLOWS_SUBDIR},
    folder_probe::{
        atomic_write_spec_to_project, inspect_folder, inspect_folder_for_field,
        inspect_folder_readonly_for_field, probe_existing_folder_status,
    },
    routes::AppState,
};

#[derive(Debug, Deserialize)]
struct ListSpecsQuery {
    #[serde(default)]
    include_archived: bool,
}

#[derive(Debug, Deserialize)]
struct ListAgentsQuery {
    project_id: Option<String>,
}

/// Builds the sub-router containing all SPEC-002 REST endpoints (nested under `/api`).
pub fn spec002_router() -> Router<AppState> {
    Router::new()
        .route("/providers", get(get_providers))
        .route("/providers/refresh", post(refresh_providers))
        .route("/projects", get(list_projects).post(create_project))
        .route(
            "/projects/{id}",
            get(get_project).patch(update_project).delete(delete_project),
        )
        .route(
            "/projects/{id}/specs",
            get(list_project_specs).post(create_project_spec),
        )
        .route("/specs/{id}", get(get_spec).patch(update_spec))
        .route("/specs/{id}/copy-to-project", post(copy_spec_to_project))
        .route("/flow-templates", get(list_flow_templates))
        .route("/projects/{id}/flows", get(list_project_flows))
        .route(
            "/projects/{id}/flows/{flow_id}",
            put(update_project_flow_binding),
        )
        .route("/projects/{id}/flows/{flow_id}/runs", post(run_project_flow))
        .route("/agents", get(list_agents).post(create_agent))
        .route(
            "/agents/{id}",
            get(get_agent).put(update_agent).delete(delete_agent),
        )
}

async fn refresh_project_folders_live(project: &mut Project) {
    for folder in &mut project.linked_folders {
        let (is_writable_on_disk, git_branch) = probe_existing_folder_status(&folder.path).await;
        folder.is_writable_on_disk = is_writable_on_disk;
        folder.git_branch = git_branch;
    }
}

async fn refresh_project_folders_readonly(project: &mut Project) {
    for folder in &mut project.linked_folders {
        let inspected = inspect_folder_readonly_for_field(&folder.path, "path")
            .await
            .ok();
        folder.is_writable_on_disk = inspected
            .as_ref()
            .is_some_and(|info| info.is_writable_on_disk);
        folder.git_branch = inspected.and_then(|info| info.git_branch);
    }
}

async fn resolve_providers_for_mutation(state: &AppState) -> Vec<DetectedProvider> {
    let detected = state.provider_detector.detect_providers(false).await;
    state.provider_cache.set(detected.clone());
    detected
}

fn normalize_runtime_config(runtime: AgentRuntimeConfig) -> AgentRuntimeConfig {
    match runtime {
        AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt,
            main_prompt,
            tools,
        } => AgentRuntimeConfig::CliHarness {
            provider,
            model: model.trim().to_owned(),
            effort,
            system_prompt,
            main_prompt,
            tools,
        },
        AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
        } => AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
        },
    }
}

fn normalize_author_label(raw: Option<&str>) -> String {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("user")
        .to_owned()
}

// ─── PROVIDERS ──────────────────────────────────────────────────────────────

fn apply_harness_catalog(
    state: &AppState,
    mut detected: Vec<DetectedProvider>,
) -> Vec<DetectedProvider> {
    let harnesses = load_harness_definitions(Some(&state.data_dir));
    for provider in &mut detected {
        let target_id = HarnessId::from(provider.id);
        if let Some(loaded) = harnesses
            .iter()
            .find(|entry| entry.definition.harness_id == target_id)
        {
            provider.catalog_models = loaded
                .definition
                .models
                .iter()
                .map(harness_model_to_catalog_model)
                .collect();
        }
    }
    detected
}

async fn get_providers(State(state): State<AppState>) -> Json<Vec<DetectedProvider>> {
    Json(apply_harness_catalog(&state, state.provider_cache.get().await))
}

async fn refresh_providers(State(state): State<AppState>) -> Json<Vec<DetectedProvider>> {
    let detected = state.provider_detector.detect_providers(true).await;
    state.provider_cache.set(detected.clone());
    Json(apply_harness_catalog(&state, detected))
}

// ─── PROJECTS ───────────────────────────────────────────────────────────────

async fn list_projects(
    State(state): State<AppState>,
) -> Result<Json<Vec<Project>>, Spec002ApiError> {
    let mut projects = state.db.list_projects().await?;
    for project in &mut projects {
        refresh_project_folders_readonly(project).await;
    }
    Ok(Json(projects))
}

async fn create_project(
    State(state): State<AppState>,
    Json(req): Json<CreateProjectRequest>,
) -> Result<(StatusCode, Json<Project>), Spec002ApiError> {
    let mut errors = Vec::new();

    let trimmed_name = req.name.trim();
    if trimmed_name.is_empty() {
        errors.push(FieldValidationError {
            field: "name".to_owned(),
            code: "required".to_owned(),
            message: "Project name is required".to_owned(),
        });
    }

    let asset_output_subdir = match req.asset_output_subdir.as_deref() {
        Some(raw) => match validate_asset_output_subdir(raw) {
            Ok(valid) => valid,
            Err(err) => {
                errors.push(err);
                ".".to_owned()
            }
        },
        None => ".".to_owned(),
    };

    let inspected = match inspect_folder(&req.root_path).await {
        Ok(inspection) => {
            if !inspection.is_writable_on_disk {
                errors.push(FieldValidationError {
                    field: "root_path".to_owned(),
                    code: "folder_not_writable".to_owned(),
                    message: format!(
                        "Project root folder '{}' is not writable on disk",
                        inspection.canonical_path.display()
                    ),
                });
            }
            Some(inspection)
        }
        Err(err) => {
            errors.push(err);
            None
        }
    };

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Project validation failed",
            errors,
        ));
    }

    let Some(inspection) = inspected else {
        return Err(Spec002ApiError::internal(
            "Folder inspection did not produce a result",
        ));
    };

    let now = now_utc_ms();
    let project = Project {
        id: ProjectId::generate(),
        name: trimmed_name.to_owned(),
        description: req.description,
        root_path: inspection.canonical_path.clone(),
        asset_output_subdir,
        linked_folders: vec![LinkedFolder {
            id: generate_linked_folder_id(),
            path: inspection.canonical_path,
            label: "Project Root".to_owned(),
            is_primary_output: true,
            access: FolderAccessMode::ReadWrite,
            is_writable_on_disk: inspection.is_writable_on_disk,
            git_branch: inspection.git_branch,
            description: String::new(),
        }],
        core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
    };

    let created = state.db.create_project(&project).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn get_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Project>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(mut project) = state.db.get_project(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    refresh_project_folders_readonly(&mut project).await;
    Ok(Json(project))
}

async fn update_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateProjectRequest>,
) -> Result<Json<Project>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(mut project) = state.db.get_project(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let mut errors = Vec::new();

    if let Some(raw_name) = req.name {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            errors.push(FieldValidationError {
                field: "name".to_owned(),
                code: "required".to_owned(),
                message: "Project name must not be empty".to_owned(),
            });
        } else {
            project.name = trimmed.to_owned();
        }
    }

    if let Some(description) = req.description {
        project.description = description;
    }

    if let Some(raw_subdir) = req.asset_output_subdir {
        match validate_asset_output_subdir(&raw_subdir) {
            Ok(valid) => project.asset_output_subdir = valid,
            Err(err) => errors.push(err),
        }
    }

    if let Some(core_instruction) = req.core_instruction {
        project.core_instruction = core_instruction;
    }

    let folders_replaced = req.linked_folders.is_some();
    if let Some(folder_inputs) = req.linked_folders {
        let primary_count = folder_inputs
            .iter()
            .filter(|folder| folder.is_primary_output)
            .count();
        if primary_count > 1 {
            errors.push(FieldValidationError {
                field: "linked_folders".to_owned(),
                code: "multiple_primary_folders".to_owned(),
                message: "At most one linked folder may be marked as primary output".to_owned(),
            });
        }

        let mut validated_folders = Vec::with_capacity(folder_inputs.len());
        let mut new_primary_root: Option<PathBuf> = None;

        for (idx, input) in folder_inputs.into_iter().enumerate() {
            let path_field = format!("linked_folders.{idx}.path");
            if input.is_primary_output && input.access != FolderAccessMode::ReadWrite {
                errors.push(FieldValidationError {
                    field: format!("linked_folders.{idx}.access"),
                    code: "primary_must_be_read_write".to_owned(),
                    message: "Primary output folder must use ReadWrite access mode".to_owned(),
                });
            }

            match inspect_folder_for_field(&input.path, &path_field).await {
                Ok(inspected) => {
                    if (input.is_primary_output || input.access == FolderAccessMode::ReadWrite)
                        && !inspected.is_writable_on_disk
                    {
                        errors.push(FieldValidationError {
                            field: path_field,
                            code: "folder_not_writable".to_owned(),
                            message: format!(
                                "Folder '{}' is not writable on disk",
                                inspected.canonical_path.display()
                            ),
                        });
                    }

                    if input.is_primary_output {
                        new_primary_root = Some(inspected.canonical_path.clone());
                    }

                    let folder_id = input
                        .id
                        .filter(|existing_id| !existing_id.trim().is_empty())
                        .unwrap_or_else(generate_linked_folder_id);

                    validated_folders.push(LinkedFolder {
                        id: folder_id,
                        path: inspected.canonical_path,
                        label: input.label.trim().to_owned(),
                        is_primary_output: input.is_primary_output,
                        access: input.access,
                        is_writable_on_disk: inspected.is_writable_on_disk,
                        git_branch: inspected.git_branch,
                        description: input.description,
                    });
                }
                Err(err) => errors.push(err),
            }
        }

        if errors.is_empty() {
            if let Some(root_path) = new_primary_root {
                project.root_path = root_path;
            }
            project.linked_folders = validated_folders;
        }
    }

    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Project update validation failed",
            errors,
        ));
    }

    if !folders_replaced {
        refresh_project_folders_live(&mut project).await;
    }

    project.updated_at_utc_ms = now_utc_ms();

    let Some(updated) = state.db.update_project(&project).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    Ok(Json(updated))
}

async fn delete_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let deleted = state.db.delete_project(&project_id).await?;
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ─── PROJECT SPECS ──────────────────────────────────────────────────────────

async fn list_project_specs(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ListSpecsQuery>,
) -> Result<Json<Vec<ProjectSpecSummary>>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    if state.db.get_project(&project_id).await?.is_none() {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    }

    let specs = state
        .db
        .list_project_specs(&project_id, query.include_archived)
        .await?;
    Ok(Json(specs))
}

async fn create_project_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateProjectSpecRequest>,
) -> Result<(StatusCode, Json<ProjectSpecDetail>), Spec002ApiError> {
    let project_id = ProjectId::new(id);
    if state.db.get_project(&project_id).await?.is_none() {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    }

    let trimmed_title = req.title.trim();
    if trimmed_title.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Project spec validation failed",
            vec![FieldValidationError {
                field: "title".to_owned(),
                code: "required".to_owned(),
                message: "Spec title is required".to_owned(),
            }],
        ));
    }

    let now = now_utc_ms();
    let spec_id = SpecId::generate();
    let author_label = normalize_author_label(req.author_label.as_deref());

    let summary = ProjectSpecSummary {
        id: spec_id.clone(),
        project_id,
        title: trimmed_title.to_owned(),
        status: ProjectSpecStatus::Draft,
        current_version: 1,
        updated_at_utc_ms: now,
    };

    let version1 = ProjectSpecVersion {
        id: generate_spec_version_id(),
        spec_id,
        version: 1,
        markdown_body: req.markdown_body,
        author_label,
        created_at_utc_ms: now,
    };

    let detail = state.db.create_project_spec(&summary, &version1).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

async fn get_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ProjectSpecDetail>, Spec002ApiError> {
    let spec_id = SpecId::new(id);
    let Some(detail) = state.db.get_project_spec_detail(&spec_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Spec '{spec_id}' not found"
        )));
    };
    Ok(Json(detail))
}

async fn update_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateProjectSpecRequest>,
) -> Result<Json<ProjectSpecDetail>, Spec002ApiError> {
    let spec_id = SpecId::new(id);

    let normalized_title = match req.title {
        Some(raw_title) => {
            let trimmed = raw_title.trim();
            if trimmed.is_empty() {
                return Err(Spec002ApiError::unprocessable(
                    "Project spec validation failed",
                    vec![FieldValidationError {
                        field: "title".to_owned(),
                        code: "required".to_owned(),
                        message: "Spec title must not be empty".to_owned(),
                    }],
                ));
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };

    let new_markdown = req
        .markdown_body
        .map(|body| (body, normalize_author_label(req.author_label.as_deref())));

    let Some(detail) = state
        .db
        .update_project_spec(
            &spec_id,
            normalized_title,
            req.status,
            new_markdown,
            now_utc_ms(),
        )
        .await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Spec '{spec_id}' not found"
        )));
    };

    Ok(Json(detail))
}

async fn copy_spec_to_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<CopySpecToProjectRequest>>,
) -> Result<Json<CopySpecToProjectResponse>, Spec002ApiError> {
    let spec_id = SpecId::new(id);
    let Some(detail) = state.db.get_project_spec_detail(&spec_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Spec '{spec_id}' not found"
        )));
    };

    let Some(project) = state.db.get_project(&detail.spec.project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{}' not found",
            detail.spec.project_id
        )));
    };

    let target_version = body
        .and_then(|Json(req)| req.version)
        .unwrap_or(detail.spec.current_version);

    let Some(selected) = detail
        .versions
        .iter()
        .find(|version| version.version == target_version)
    else {
        return Err(Spec002ApiError::new(
            StatusCode::NOT_FOUND,
            format!("Spec '{spec_id}' version {target_version} not found"),
            vec![FieldValidationError {
                field: "version".to_owned(),
                code: "version_not_found".to_owned(),
                message: format!("Version {target_version} does not exist for spec '{spec_id}'"),
            }],
        ));
    };

    let (written_path, bytes_written) =
        atomic_write_spec_to_project(&project.root_path, &selected.markdown_body)
            .await
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::PermissionDenied {
                    Spec002ApiError::unprocessable(
                        "Project root folder is not writable",
                        vec![FieldValidationError {
                            field: "root_path".to_owned(),
                            code: "folder_not_writable".to_owned(),
                            message: format!(
                                "Cannot write spec to '{}': {err}",
                                project.root_path.display()
                            ),
                        }],
                    )
                } else {
                    Spec002ApiError::internal(format!("Failed to write spec to project: {err}"))
                }
            })?;

    Ok(Json(CopySpecToProjectResponse {
        written_path,
        version: selected.version,
        bytes_written,
    }))
}

// ─── FLOW DEFINITIONS & PROJECT FLOW EXECUTION ──────────────────────────────

async fn load_flow_definition_configs(
    state: &AppState,
) -> Result<Vec<FlowConfigFile>, Spec002ApiError> {
    let engine = TurnRoundFlowEngine;
    let validate = |cfg: FlowConfigFile| {
        engine
            .compile_config_to_graph(&cfg)
            .map(|_| cfg)
            .map_err(|err| err.to_string())
    };
    let templates_dir = state.data_dir.join(FLOW_TEMPLATES_SUBDIR);
    let mut by_id: HashMap<String, FlowConfigFile> = HashMap::new();

    if !templates_dir.join(".seeded").exists() {
        for (config, _) in preconfigured_flow_template_configs_from(None) {
            by_id.insert(config.flow_id.as_str().to_owned(), config);
        }
    }
    for (_, cfg, _) in scan_json_defs(&templates_dir, |c: &FlowConfigFile| c.flow_id.as_str(), validate) {
        by_id.insert(cfg.flow_id.as_str().to_owned(), cfg);
    }
    for (_, cfg, _) in scan_json_defs(&state.data_dir.join(FLOWS_SUBDIR), |c: &FlowConfigFile| c.flow_id.as_str(), validate) {
        by_id.entry(cfg.flow_id.as_str().to_owned()).or_insert(cfg);
    }
    if let Ok(summaries) = state.db.list_flows().await {
        for summary in summaries {
            if !by_id.contains_key(summary.id.as_str())
                && let Ok(Some(graph)) = state.db.get_flow(&summary.id).await
            {
                let cfg = engine.extract_config_file(&graph, false);
                by_id.insert(cfg.flow_id.as_str().to_owned(), cfg);
            }
        }
    }

    let mut configs: Vec<FlowConfigFile> = by_id.into_values().collect();
    configs.sort_by(|a, b| {
        definition_sort_key(a.sort_index, a.flow_id.as_str())
            .cmp(&definition_sort_key(b.sort_index, b.flow_id.as_str()))
    });
    Ok(configs)
}

fn flow_template_from_config(config: &FlowConfigFile) -> FlowTemplate {
    let turn_titles: HashMap<&str, &str> = config
        .turns
        .iter()
        .map(|turn| (turn.id.as_str(), turn.title.as_str()))
        .collect();
    let loop_members: HashSet<&str> = config
        .loops
        .iter()
        .flat_map(|lp| lp.member_node_ids.iter().map(NodeId::as_str))
        .collect();
    let agent_ids: HashSet<&str> = config
        .agents
        .iter()
        .map(|agent| agent.node_id.as_str())
        .collect();

    let role_slots: Vec<FlowRoleSlot> = config
        .agents
        .iter()
        .map(|agent| {
            let label = if agent.label.trim().is_empty() {
                agent.agent_role.clone()
            } else {
                agent.label.clone()
            };
            let prompt_desc = agent.prompt_template.trim();
            let description = if prompt_desc.is_empty() || prompt_desc == "{{prompt}}" {
                agent.agent_role.clone()
            } else {
                prompt_desc.to_owned()
            };
            let required_output = if agent.output_kind == OutputKind::Any {
                None
            } else {
                Some(agent.output_kind)
            };
            let turn_title = agent
                .turn_id
                .as_deref()
                .and_then(|tid| turn_titles.get(tid).copied())
                .map(str::to_owned);
            let in_loop = agent.parent_loop_id.is_some()
                || loop_members.contains(agent.node_id.as_str());

            FlowRoleSlot {
                slot_key: agent.node_id.as_str().to_owned(),
                label,
                description,
                required_output,
                required: true,
                turn_title,
                is_loop_member: if in_loop { Some(true) } else { None },
            }
        })
        .collect();

    let loop_backs: Vec<FlowSlotLoopBack> = config
        .loops
        .iter()
        .filter_map(|lp| {
            let members: Vec<&str> = lp
                .member_node_ids
                .iter()
                .map(NodeId::as_str)
                .filter(|id| agent_ids.contains(id))
                .collect();
            let first = *members.first()?;
            let last = *members.last()?;
            Some(FlowSlotLoopBack {
                from_slot_key: last.to_owned(),
                to_slot_key: first.to_owned(),
                label: lp.label.clone(),
            })
        })
        .collect();

    let kind = if role_slots.len() <= 1 {
        BaseFlowKind::SingleAgent
    } else {
        BaseFlowKind::SoftwareTeam
    };

    FlowTemplate {
        id: FlowTemplateId::new(config.flow_id.as_str()),
        kind,
        name: config.name.clone(),
        summary: config.description.clone(),
        role_slots,
        runnable_in_current_tier: true,
        loop_backs: if loop_backs.is_empty() {
            None
        } else {
            Some(loop_backs)
        },
    }
}

async fn list_flow_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<FlowTemplate>>, Spec002ApiError> {
    let templates = load_flow_definition_configs(&state)
        .await?
        .iter()
        .map(flow_template_from_config)
        .collect();
    Ok(Json(templates))
}

async fn list_project_flows(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<ProjectFlowView>>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(project) = state.db.get_project(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let templates: Vec<FlowTemplate> = load_flow_definition_configs(&state)
        .await?
        .iter()
        .map(flow_template_from_config)
        .collect();
    let bindings = state.db.get_project_flow_bindings(&project_id).await?;
    let mut bindings_by_id: HashMap<FlowTemplateId, ProjectFlowBinding> = bindings
        .into_iter()
        .map(|binding| (binding.flow_template_id.clone(), binding))
        .collect();

    let agents_map: HashMap<AgentId, AgentProfile> = state
        .db
        .list_agents(Some(&project_id))
        .await?
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();

    let detected_providers = apply_harness_catalog(&state, state.provider_cache.get().await);

    let mut views = Vec::with_capacity(templates.len());
    for template in templates {
        let binding = bindings_by_id
            .remove(&template.id)
            .unwrap_or_else(|| ProjectFlowBinding {
                project_id: project_id.clone(),
                flow_template_id: template.id.clone(),
                slot_assignments: HashMap::new(),
                updated_at_utc_ms: project.updated_at_utc_ms,
            });

        let evaluation = evaluate_flow_binding(
            &template,
            &binding.slot_assignments,
            &agents_map,
            &detected_providers,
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

async fn update_project_flow_binding(
    State(state): State<AppState>,
    AxumPath((id, flow_id)): AxumPath<(String, String)>,
    Json(req): Json<UpdateFlowBindingRequest>,
) -> Result<Json<ProjectFlowView>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    if state.db.get_project(&project_id).await?.is_none() {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    }

    let Some(config) = load_flow_definition_configs(&state)
        .await?
        .into_iter()
        .find(|candidate| candidate.flow_id.as_str() == flow_id)
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Flow template '{flow_id}' not found"
        )));
    };
    let template = flow_template_from_config(&config);

    let agents_map: HashMap<AgentId, AgentProfile> = state
        .db
        .list_agents(Some(&project_id))
        .await?
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();

    let detected_providers =
        apply_harness_catalog(&state, resolve_providers_for_mutation(&state).await);

    let evaluation = evaluate_flow_binding(
        &template,
        &req.slot_assignments,
        &agents_map,
        &detected_providers,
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

    let saved = state.db.upsert_project_flow_binding(&binding).await?;

    Ok(Json(ProjectFlowView {
        template,
        binding: saved,
        ready_to_run: evaluation.ready_to_run,
        slot_readiness: evaluation.slot_readiness,
    }))
}

async fn run_project_flow(
    State(state): State<AppState>,
    AxumPath((id, flow_id)): AxumPath<(String, String)>,
    Json(req): Json<RunSingleAgentFlowRequest>,
) -> Result<(StatusCode, Json<StartRunResponse>), Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(mut project) = state.db.get_project(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let Some(mut bound_config) = load_flow_definition_configs(&state)
        .await?
        .into_iter()
        .find(|candidate| candidate.flow_id.as_str() == flow_id)
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Flow template '{flow_id}' not found"
        )));
    };

    refresh_project_folders_live(&mut project).await;
    let effective_brief = resolve_effective_brief(&state, &project_id, &req).await?;
    let template = flow_template_from_config(&bound_config);

    let binding = state
        .db
        .get_project_flow_bindings(&project_id)
        .await?
        .into_iter()
        .find(|b| b.flow_template_id == template.id)
        .unwrap_or_else(|| ProjectFlowBinding {
            project_id: project_id.clone(),
            flow_template_id: template.id.clone(),
            slot_assignments: HashMap::new(),
            updated_at_utc_ms: project.updated_at_utc_ms,
        });

    let agents_map: HashMap<AgentId, AgentProfile> = state
        .db
        .list_agents(Some(&project_id))
        .await?
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();

    let detected_providers =
        apply_harness_catalog(&state, resolve_providers_for_mutation(&state).await);
    let evaluation = evaluate_flow_binding(
        &template,
        &binding.slot_assignments,
        &agents_map,
        &detected_providers,
        true,
    );

    if !evaluation.ready_to_run {
        let mut fields = evaluation.validation_errors;
        for slot in evaluation.slot_readiness {
            for issue in slot.issues {
                if !fields.contains(&issue) {
                    fields.push(issue);
                }
            }
        }
        return Err(Spec002ApiError::unprocessable(
            format!("Flow '{}' is not ready to run", template.name),
            fields,
        ));
    }

    let loop_max_by_member: HashMap<NodeId, u32> = bound_config
        .loops
        .iter()
        .flat_map(|lp| {
            let cap = lp.policy.max_iterations.get();
            lp.member_node_ids.iter().cloned().map(move |m| (m, cap))
        })
        .collect();

    let mut bound_output_kinds = Vec::with_capacity(bound_config.agents.len());
    for agent_def in &mut bound_config.agents {
        let slot_key = agent_def.node_id.as_str();
        let assigned_id = binding
            .slot_assignments
            .get(slot_key)
            .ok_or_else(|| Spec002ApiError::internal(format!("Missing bound slot '{slot_key}'")))?;
        let agent_profile = agents_map.get(assigned_id).ok_or_else(|| {
            Spec002ApiError::internal(format!("Missing bound agent '{assigned_id}'"))
        })?;
        let AgentRuntimeConfig::CliHarness {
            provider,
            model,
            effort,
            system_prompt,
            main_prompt,
            tools,
        } = &agent_profile.runtime
        else {
            return Err(Spec002ApiError::unprocessable(
                "CustomProgram execution arrives in SPEC-003",
                vec![FieldValidationError {
                    field: format!("slot_assignments.{slot_key}"),
                    code: "unsupported_runtime_kind".to_owned(),
                    message: "CustomProgram execution arrives in SPEC-003".to_owned(),
                }],
            ));
        };
        let harness = harness_backend_for(*provider);
        let resolved_cli_path = detected_providers
            .iter()
            .find(|p| p.id == *provider && p.installed)
            .and_then(|p| p.resolved_path.as_ref())
            .ok_or_else(|| {
                Spec002ApiError::unprocessable(
                    "Assigned CLI provider is not installed",
                    vec![FieldValidationError {
                        field: format!("slot_assignments.{slot_key}"),
                        code: "provider_not_installed".to_owned(),
                        message: format!(
                            "Agent '{}' requires CLI provider '{}' ({}) which is not installed",
                            agent_profile.name,
                            harness.display_name(),
                            harness.binary_name()
                        ),
                    }],
                )
            })?;

        let max_iters = loop_max_by_member
            .get(&agent_def.node_id)
            .copied()
            .unwrap_or(1);
        let prompt_vars: HashMap<&str, String> = HashMap::from([
            ("brief", effective_brief.clone()),
            ("requirement", effective_brief.clone()),
            ("project.name", project.name.clone()),
            ("project.root_path", project.root_path.to_string_lossy().into_owned()),
            ("iteration", "1".to_owned()),
            ("max_iterations", max_iters.to_string()),
        ]);

        let composed_system = compose_system_prompt(system_prompt, &project);
        let rendered_main = render_agent_main_prompt(main_prompt, &prompt_vars);
        let task_prompt = if !rendered_main.trim().is_empty() {
            rendered_main.trim()
        } else {
            effective_brief.trim()
        };

        let invocation = AgentInvocation {
            model: (!model.is_empty()).then(|| model.clone()),
            effort: *effort,
            system_prompt: composed_system.rendered.clone(),
            prompt: task_prompt.to_owned(),
            conversation: ConversationMode::Fresh,
            // Only `args` is used today; FND-16 wires `permissions`, `working_dir` and
            // `scratch_dir` into the run.
            permissions: tools.clone(),
            working_dir: project.root_path.clone(),
            extra_dirs: Vec::new(),
            mcp_servers: Vec::new(),
            scratch_dir: PathBuf::new(),
            extra_args: Vec::new(),
        };
        let command_line = harness.build_invocation(&invocation);

        agent_def.agent_id = Some(agent_profile.id.clone());
        agent_def.agent_name = agent_profile.name.clone();
        agent_def.agent_role = agent_profile.role.clone();
        agent_def.label = agent_profile.name.clone();
        agent_def.cli_bin = resolved_cli_path.to_string_lossy().into_owned();
        agent_def.args_template = command_line.args;
        agent_def.prompt_template = if task_prompt.is_empty() {
            composed_system.rendered
        } else {
            format!("{}\n\n---\n\n{task_prompt}", composed_system.rendered)
        };
        agent_def.output_globs = match &agent_profile.output_contract {
            OutputContract::Text { expected_files } => Some(
                expected_files
                    .iter()
                    .map(|entry| entry.trim())
                    .filter(|entry| is_safe_relative_path(entry))
                    .map(str::to_owned)
                    .collect(),
            ),
            OutputContract::Any
            | OutputContract::Code { .. }
            | OutputContract::Data { .. }
            | OutputContract::Verdict
            | OutputContract::Asset { .. }
            | OutputContract::Cards { .. } => Some(Vec::new()),
        };
        bound_output_kinds.push(agent_profile.output_contract.kind());
    }

    let mut skipped_input_ids: HashSet<NodeId> = HashSet::new();
    for input in &mut bound_config.inputs {
        match &input.value {
            FlowValue::Text(_) => {
                input.value = FlowValue::Text(effective_brief.clone());
            }
            FlowValue::Workspace(_) => {
                input.value = FlowValue::Skip;
                skipped_input_ids.insert(input.node_id.clone());
            }
            FlowValue::Asset(handle) => {
                let exists = state
                    .asset_store
                    .blob_path(&handle.hash)
                    .is_ok_and(|path| path.exists());
                if !exists {
                    input.value = FlowValue::Skip;
                    skipped_input_ids.insert(input.node_id.clone());
                }
            }
            FlowValue::Json(_) | FlowValue::Skip => {}
        }
    }

    let loop_node_ids: HashSet<NodeId> = bound_config
        .loops
        .iter()
        .map(|lp| lp.node_id.clone())
        .collect();
    for conn in &mut bound_config.connections {
        if skipped_input_ids.contains(&conn.from_node) && !loop_node_ids.contains(&conn.to_node) {
            conn.to_port = PortId::from(ports::HARNESS_IN_FEEDBACK);
        } else if conn.from_port.as_str() == ports::HARNESS_OUT_WORKSPACE
            && conn.to_port.as_str() == ports::HARNESS_IN_WORKSPACE
        {
            conn.from_port = PortId::from(ports::HARNESS_OUT_TEXT);
            conn.to_port = PortId::from(ports::HARNESS_IN_FEEDBACK);
        }
    }

    let start_id = bound_config.start_node.node_id.clone();
    let executable_targets: Vec<(NodeId, bool)> = bound_config
        .agents
        .iter()
        .map(|a| (a.node_id.clone(), false))
        .chain(bound_config.loops.iter().map(|l| (l.node_id.clone(), true)))
        .collect();
    for (target_id, is_loop) in executable_targets {
        let forward_sources: Vec<&NodeId> = bound_config
            .connections
            .iter()
            .filter(|c| c.kind == EdgeKind::Forward && c.to_node == target_id)
            .map(|c| &c.from_node)
            .collect();
        if !forward_sources.is_empty()
            && forward_sources
                .iter()
                .all(|src| skipped_input_ids.contains(*src))
        {
            bound_config.connections.push(FlowConnectionDef {
                id: format!("edge-start-{target_id}"),
                from_node: start_id.clone(),
                from_port: PortId::from(ports::START_OUT),
                to_node: target_id,
                to_port: PortId::from(if is_loop {
                    ports::LOOP_IN
                } else {
                    ports::HARNESS_IN_PROMPT
                }),
                kind: EdgeKind::Forward,
                interaction: EdgeInteraction::OutputHandoff,
            });
        }
    }

    let mut flow_graph = TurnRoundFlowEngine
        .compile_config_to_graph(&bound_config)
        .map_err(|err| Spec002ApiError::internal(format!("Failed to compile bound flow: {err}")))?;
    flow_graph.id = FlowId::from(format!("{}_{}", bound_config.flow_id, project.id));

    let effective_output_kind = if !bound_output_kinds.is_empty()
        && bound_output_kinds.iter().all(|&k| k == OutputKind::Asset)
    {
        OutputKind::Asset
    } else {
        OutputKind::Any
    };
    if project.root_path.as_os_str().is_empty() || !project.root_path.is_absolute() {
        return Err(Spec002ApiError::unprocessable(
            "Project workspace folder must be an explicit absolute path",
            vec![FieldValidationError {
                field: "root_path".to_owned(),
                code: "invalid_directory".to_owned(),
                message: format!(
                    "Project workspace directory '{}' must be an explicit absolute path",
                    project.root_path.display()
                ),
            }],
        ));
    }
    let inspected_root = inspect_folder(&project.root_path).await.map_err(|err| {
        Spec002ApiError::unprocessable("Project workspace folder is unavailable", vec![err])
    })?;
    if !inspected_root.is_writable_on_disk {
        return Err(Spec002ApiError::unprocessable(
            "Project workspace folder is not writable",
            vec![FieldValidationError {
                field: "root_path".to_owned(),
                code: "folder_not_writable".to_owned(),
                message: format!(
                    "Project workspace directory '{}' is not writable on disk",
                    inspected_root.canonical_path.display()
                ),
            }],
        ));
    }

    let target_workdir = resolve_target_workdir(&project, effective_output_kind).await?;
    let inspected_workdir = if target_workdir == project.root_path {
        inspected_root.clone()
    } else {
        let inspected = inspect_folder(&target_workdir).await.map_err(|err| {
            Spec002ApiError::unprocessable("Project output folder is unavailable", vec![err])
        })?;
        if !inspected.is_writable_on_disk {
            return Err(Spec002ApiError::unprocessable(
                "Project output folder is not writable",
                vec![FieldValidationError {
                    field: "root_path".to_owned(),
                    code: "folder_not_writable".to_owned(),
                    message: format!(
                        "Target workspace directory '{}' is not writable on disk",
                        inspected.canonical_path.display()
                    ),
                }],
            ));
        }
        inspected
    };

    let response = state
        .run_manager
        .start_run_with_workdir(
            flow_graph,
            inspected_root.canonical_path,
            inspected_workdir.canonical_path,
        )
        .await?;

    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn resolve_effective_brief(
    state: &AppState,
    project_id: &ProjectId,
    req: &RunSingleAgentFlowRequest,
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

    let Some(detail) = state.db.get_project_spec_detail(spec_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Spec '{spec_id}' not found"
        )));
    };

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

async fn resolve_target_workdir(
    project: &Project,
    output_kind: OutputKind,
) -> Result<PathBuf, Spec002ApiError> {
    match output_kind {
        OutputKind::Asset => {
            let subdir = project.asset_output_subdir.trim();
            if subdir.is_empty() || subdir == "." {
                Ok(project.root_path.clone())
            } else {
                let target = project.root_path.join(subdir);
                tokio::fs::create_dir_all(&target).await.map_err(|err| {
                    if err.kind() == std::io::ErrorKind::PermissionDenied {
                        Spec002ApiError::unprocessable(
                            "Asset output subdirectory is not writable",
                            vec![FieldValidationError {
                                field: "root_path".to_owned(),
                                code: "folder_not_writable".to_owned(),
                                message: format!(
                                    "Cannot create asset output directory '{}': {err}",
                                    target.display()
                                ),
                            }],
                        )
                    } else {
                        Spec002ApiError::internal(format!(
                            "Failed to prepare asset output directory '{}': {err}",
                            target.display()
                        ))
                    }
                })?;
                Ok(target)
            }
        }
        OutputKind::Any
        | OutputKind::Code
        | OutputKind::Text
        | OutputKind::Data
        | OutputKind::Verdict
        | OutputKind::Cards => {
            Ok(project.root_path.clone())
        }
    }
}

// ─── AGENT PROFILES ─────────────────────────────────────────────────────────

async fn list_agents(
    State(state): State<AppState>,
    Query(query): Query<ListAgentsQuery>,
) -> Result<Json<Vec<AgentProfile>>, Spec002ApiError> {
    let project_id = query
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ProjectId::from);

    let agents = state.db.list_agents(project_id.as_ref()).await?;
    Ok(Json(agents))
}

async fn create_agent(
    State(state): State<AppState>,
    Json(req): Json<CreateAgentProfileRequest>,
) -> Result<(StatusCode, Json<AgentProfile>), Spec002ApiError> {
    if let Some(ref project_id) = req.project_id
        && state.db.get_project(project_id).await?.is_none()
    {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    }

    let detected_providers =
        apply_harness_catalog(&state, resolve_providers_for_mutation(&state).await);
    let validation_errors = validate_agent_profile_fields(
        &req.name,
        &req.role,
        &req.runtime,
        &req.output_contract,
        &detected_providers,
    );

    if !validation_errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Agent profile validation failed",
            validation_errors,
        ));
    }

    let now = now_utc_ms();
    let profile = AgentProfile {
        id: AgentId::generate(),
        project_id: req.project_id,
        name: req.name.trim().to_owned(),
        role: req.role.trim().to_owned(),
        avatar_cas_hash: req.avatar_cas_hash,
        runtime: normalize_runtime_config(req.runtime),
        output_contract: req.output_contract,
        budgets: req.budgets,
        ui_meta: req.ui_meta,
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
    };

    let created = state.db.create_agent(&profile).await?;
    sync_agent_config_file_on_disk(&state.data_dir, &created)
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write agent config file: {err}"))
        })?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn get_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentProfile>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let Some(agent) = state.db.get_agent(&agent_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };
    Ok(Json(agent))
}

async fn update_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateAgentProfileRequest>,
) -> Result<Json<AgentProfile>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let Some(existing) = state.db.get_agent(&agent_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    let detected_providers =
        apply_harness_catalog(&state, resolve_providers_for_mutation(&state).await);
    let validation_errors = validate_agent_profile_fields(
        &req.name,
        &req.role,
        &req.runtime,
        &req.output_contract,
        &detected_providers,
    );

    if !validation_errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Agent profile validation failed",
            validation_errors,
        ));
    }

    let updated_profile = AgentProfile {
        id: existing.id,
        project_id: existing.project_id,
        name: req.name.trim().to_owned(),
        role: req.role.trim().to_owned(),
        avatar_cas_hash: req.avatar_cas_hash,
        runtime: normalize_runtime_config(req.runtime),
        output_contract: req.output_contract,
        budgets: req.budgets,
        ui_meta: req.ui_meta.or(existing.ui_meta),
        created_at_utc_ms: existing.created_at_utc_ms,
        updated_at_utc_ms: now_utc_ms(),
    };

    let Some(saved) = state.db.update_agent(&updated_profile).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    sync_agent_config_file_on_disk(&state.data_dir, &saved)
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to write agent config file: {err}"))
        })?;

    Ok(Json(saved))
}

async fn delete_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let Some(existing) = state.db.get_agent(&agent_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    let usages = state.db.find_agent_flow_usages(&agent_id).await?;
    if !usages.is_empty() {
        let usage_summary = usages
            .iter()
            .map(|usage| {
                format!(
                    "{} ({} / {})",
                    usage.project_name, usage.flow_template_id, usage.slot_key
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let message = format!(
            "Agent '{}' is currently assigned to flow slot(s) and cannot be deleted: {usage_summary}",
            existing.name
        );

        return Err(Spec002ApiError::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "id".to_owned(),
                code: "agent_in_use".to_owned(),
                message,
            }],
        ));
    }

    let deleted = state.db.delete_agent(&agent_id).await?;
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    }

    delete_agent_config_file_on_disk(&state.data_dir, &agent_id)
        .await
        .map_err(|err| {
            Spec002ApiError::internal(format!("Failed to delete agent config file: {err}"))
        })?;

    Ok(StatusCode::NO_CONTENT)
}
