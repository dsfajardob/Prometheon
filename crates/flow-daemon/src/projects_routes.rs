#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, CopySpecToProjectRequest, CopySpecToProjectResponse,
    CreateAgentProfileRequest, CreateProjectRequest, CreateProjectSpecRequest,
    DEFAULT_CORE_INSTRUCTION, DetectedProvider, FieldValidationError, FlowConfigFile, FlowId,
    FlowTemplate, FlowTemplateId, FolderAccessMode, LinkedFolder, NodeKind, OutputKind, Project,
    ProjectFlowBinding, ProjectFlowView, ProjectId, ProjectSpecDetail, ProjectSpecStatus,
    ProjectSpecSummary, ProjectSpecVersion, RunProjectFlowRequest, SpecId, StartRunResponse,
    UpdateAgentProfileRequest, UpdateFlowBindingRequest, UpdateProjectRequest,
    UpdateProjectSpecRequest, generate_linked_folder_id, generate_spec_version_id, now_utc_ms,
};
use flow_engine::{
    bind_flow_config, evaluate_flow_binding, flow_template_from_config,
    validate_agent_profile_fields, validate_asset_output_subdir, validate_flow,
};
use serde::Deserialize;

use crate::{
    agent_configs::{
        delete_agent_config_file_on_disk, preconfigured_agent_profiles_with_registry,
        sync_agent_config_file_on_disk,
    },
    definitions::harness_model_to_catalog_model,
    error::{DaemonError, Spec002ApiError},
    flow_configs::list_valid_flow_configs,
    folder_probe::{
        atomic_write_spec_to_project, inspect_folder, inspect_folder_for_field,
        inspect_folder_readonly_for_field, probe_existing_folder_status,
    },
    projects_db::{WorkspaceListEntry, WorkspaceProjectRecord},
    routes::AppState,
    workspace_stores::{
        WorkspaceLookup, WorkspaceSearch, WorkspaceStore, validate_workspace_dir,
        workspace_open_error,
    },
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
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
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
        .route(
            "/projects/{id}/flows/{flow_id}/runs",
            post(run_project_flow),
        )
        .route("/agents", get(list_agents).post(create_agent))
        .route(
            "/agents/{id}",
            get(get_agent).put(update_agent).delete(delete_agent),
        )
}

fn default_root_folder(project_id: &ProjectId, root_path: &Path) -> LinkedFolder {
    LinkedFolder {
        id: format!("fld_root_{project_id}"),
        path: root_path.to_path_buf(),
        label: "Project Root".to_owned(),
        is_primary_output: true,
        access: FolderAccessMode::ReadWrite,
        is_writable_on_disk: false,
        git_branch: None,
        description: String::new(),
    }
}

fn default_workspace_record(root_path: &Path, updated_at_utc_ms: i64, id: &ProjectId) -> WorkspaceProjectRecord {
    WorkspaceProjectRecord {
        description: String::new(),
        asset_output_subdir: ".".to_owned(),
        core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
        linked_folders: vec![default_root_folder(id, root_path)],
        updated_at_utc_ms,
    }
}

fn build_project_from_parts(
    entry: WorkspaceListEntry,
    record: WorkspaceProjectRecord,
    available: bool,
) -> Project {
    let linked_folders = if record.linked_folders.is_empty() {
        vec![default_root_folder(&entry.id, &entry.root_path)]
    } else {
        record.linked_folders
    };
    Project {
        id: entry.id,
        name: entry.name,
        description: record.description,
        root_path: entry.root_path,
        asset_output_subdir: record.asset_output_subdir,
        linked_folders,
        core_instruction: record.core_instruction,
        created_at_utc_ms: entry.created_at_utc_ms,
        updated_at_utc_ms: entry.updated_at_utc_ms.max(record.updated_at_utc_ms),
        available: Some(available),
    }
}

pub(crate) async fn open_project_store_for_write(
    state: &AppState,
    root_path: &Path,
) -> Result<Arc<WorkspaceStore>, Spec002ApiError> {
    state
        .workspaces
        .open(root_path)
        .await
        .map_err(|err| workspace_open_error(root_path, err))
}

async fn hydrate_project_readonly(
    state: &AppState,
    entry: WorkspaceListEntry,
) -> Result<Project, Spec002ApiError> {
    match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Unavailable(_) => {
            let record = default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id);
            Ok(build_project_from_parts(entry, record, false))
        }
        WorkspaceLookup::Uninitialized(_) => {
            let record = default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id);
            let mut project = build_project_from_parts(entry, record, true);
            refresh_project_folders_readonly(&mut project).await;
            Ok(project)
        }
        WorkspaceLookup::Open(store) => {
            let record = store
                .db()
                .get_workspace_project()
                .await?
                .unwrap_or_else(|| {
                    default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id)
                });
            let mut project = build_project_from_parts(entry, record, true);
            refresh_project_folders_readonly(&mut project).await;
            Ok(project)
        }
    }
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

pub(crate) async fn list_agents_for_scope(
    state: &AppState,
    project_id: Option<&ProjectId>,
) -> Result<Vec<AgentProfile>, Spec002ApiError> {
    let mut agents = state.db.list_agents().await?;
    if let Some(pid) = project_id
        && let Some(entry) = state.db.get_workspace(pid).await?
        && let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await?
    {
        agents.extend(store.db().list_project_agents(pid).await?);
        agents.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    Ok(agents)
}

async fn find_spec_across_workspaces(
    state: &AppState,
    spec_id: &SpecId,
) -> Result<WorkspaceSearch<(WorkspaceListEntry, ProjectSpecDetail)>, Spec002ApiError> {
    let mut unavailable = Vec::new();
    for entry in state.db.list_workspaces().await? {
        match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => {
                if let Some(detail) = store.db().get_project_spec_detail(spec_id, &entry.id).await?
                {
                    return Ok(WorkspaceSearch::Found((entry, detail)));
                }
            }
            WorkspaceLookup::Unavailable(reason) => unavailable.push(reason),
            WorkspaceLookup::Uninitialized(_) => {}
        }
    }
    if unavailable.is_empty() {
        Ok(WorkspaceSearch::NotFound)
    } else {
        Ok(WorkspaceSearch::Unavailable(unavailable))
    }
}

// ─── PROVIDERS ──────────────────────────────────────────────────────────────

fn apply_harness_catalog(
    state: &AppState,
    mut detected: Vec<DetectedProvider>,
) -> Vec<DetectedProvider> {
    for provider in &mut detected {
        if let Some(desc) = state.harness_registry.descriptor(&provider.id) {
            provider.catalog_models = desc
                .models
                .iter()
                .map(harness_model_to_catalog_model)
                .collect();
        }
    }
    detected
}

async fn get_providers(State(state): State<AppState>) -> Json<Vec<DetectedProvider>> {
    Json(apply_harness_catalog(
        &state,
        state.provider_cache.get().await,
    ))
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
    let entries = state.db.list_workspaces().await?;
    let mut projects = Vec::with_capacity(entries.len());
    for entry in entries {
        projects.push(hydrate_project_readonly(&state, entry).await?);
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
            } else if let Err(err) =
                validate_workspace_dir(&inspection.canonical_path, state.workspaces.data_dir())
                    .await
            {
                let message = if let DaemonError::Unprocessable(msg) = err {
                    msg
                } else {
                    err.to_string()
                };
                errors.push(FieldValidationError {
                    field: "root_path".to_owned(),
                    code: "invalid_directory".to_owned(),
                    message,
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
    let entry = WorkspaceListEntry {
        id: ProjectId::generate(),
        name: trimmed_name.to_owned(),
        root_path: inspection.canonical_path.clone(),
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
    };

    state.db.create_workspace(&entry).await?;

    let store = match open_project_store_for_write(&state, &entry.root_path).await {
        Ok(store) => store,
        Err(err) => {
            let _ = state.db.delete_workspace(&entry.id).await;
            return Err(err);
        }
    };

    let record = match store.db().get_workspace_project().await {
        Ok(Some(stored)) => stored,
        Ok(None) => {
            let record = WorkspaceProjectRecord {
                description: req.description,
                asset_output_subdir,
                core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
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
                updated_at_utc_ms: now,
            };
            if let Err(err) = store.db().upsert_workspace_project(&record).await {
                drop(store);
                state.workspaces.evict(&entry.root_path).await;
                let _ = state.db.delete_workspace(&entry.id).await;
                return Err(err.into());
            }
            record
        }
        Err(err) => {
            drop(store);
            state.workspaces.evict(&entry.root_path).await;
            let _ = state.db.delete_workspace(&entry.id).await;
            return Err(err.into());
        }
    };

    let mut project = build_project_from_parts(entry, record, true);
    refresh_project_folders_live(&mut project).await;
    Ok((StatusCode::CREATED, Json(project)))
}

async fn get_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Project>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };
    Ok(Json(hydrate_project_readonly(&state, entry).await?))
}

async fn update_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateProjectRequest>,
) -> Result<Json<Project>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(mut entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let existing_record = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => store.db().get_workspace_project().await?,
        WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Uninitialized(_) => None,
    }
    .unwrap_or_else(|| default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id));

    let mut project = build_project_from_parts(entry.clone(), existing_record, true);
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

    let store = open_project_store_for_write(&state, &project.root_path).await?;
    if !folders_replaced {
        refresh_project_folders_live(&mut project).await;
    }

    let now = now_utc_ms();
    entry.name = project.name.clone();
    entry.root_path = project.root_path.clone();
    entry.updated_at_utc_ms = now;

    let Some(updated_entry) = state.db.update_workspace(&entry).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let record = WorkspaceProjectRecord {
        description: project.description,
        asset_output_subdir: project.asset_output_subdir,
        core_instruction: project.core_instruction,
        linked_folders: project.linked_folders,
        updated_at_utc_ms: now,
    };
    store.db().upsert_workspace_project(&record).await?;

    Ok(Json(build_project_from_parts(updated_entry, record, true)))
}

async fn delete_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };
    if let Err(active_run_id) = state.run_manager.evict_workspace(&entry.root_path).await {
        let message = format!(
            "Project '{}' has an active run ('{active_run_id}') and cannot be deleted until the run finishes or is cancelled",
            entry.name
        );
        return Err(Spec002ApiError::conflict(
            message.clone(),
            vec![FieldValidationError {
                field: "id".to_owned(),
                code: "project_has_active_run".to_owned(),
                message,
            }],
        ));
    }
    let deleted = state.db.delete_workspace(&project_id).await?;
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    }
    state.workspaces.evict(&entry.root_path).await;
    Ok(StatusCode::NO_CONTENT)
}

// ─── PROJECT SPECS ──────────────────────────────────────────────────────────

async fn list_project_specs(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ListSpecsQuery>,
) -> Result<Json<Vec<ProjectSpecSummary>>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

    let specs = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Unavailable(reason) => return Err(reason.into_api_error()),
        WorkspaceLookup::Uninitialized(_) => Vec::new(),
        WorkspaceLookup::Open(store) => {
            store
                .db()
                .list_project_specs(&project_id, query.include_archived)
                .await?
        }
    };
    Ok(Json(specs))
}

async fn create_project_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateProjectSpecRequest>,
) -> Result<(StatusCode, Json<ProjectSpecDetail>), Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };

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

    let store = open_project_store_for_write(&state, &entry.root_path).await?;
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

    let detail = store.db().create_project_spec(&summary, &version1).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

async fn get_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ProjectSpecDetail>, Spec002ApiError> {
    let spec_id = SpecId::new(id);
    let WorkspaceSearch::Found((_, detail)) = find_spec_across_workspaces(&state, &spec_id).await?
    else {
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

    let (entry, _) = find_spec_across_workspaces(&state, &spec_id)
        .await?
        .into_write_result(format!("Spec '{spec_id}' not found"))?;
    let store = open_project_store_for_write(&state, &entry.root_path).await?;

    let new_markdown = req
        .markdown_body
        .map(|body| (body, normalize_author_label(req.author_label.as_deref())));

    let Some(detail) = store
        .db()
        .update_project_spec(
            &spec_id,
            &entry.id,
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
    let (entry, detail) = find_spec_across_workspaces(&state, &spec_id)
        .await?
        .into_write_result(format!("Spec '{spec_id}' not found"))?;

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
        atomic_write_spec_to_project(&entry.root_path, &selected.markdown_body)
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
                                entry.root_path.display()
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
    list_valid_flow_configs(&state.db, &state.data_dir)
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to load flow definitions: {err}")))
}

fn template_agents_map(
    state: &AppState,
    live_agents: &HashMap<AgentId, AgentProfile>,
) -> HashMap<AgentId, AgentProfile> {
    let mut map: HashMap<AgentId, AgentProfile> =
        preconfigured_agent_profiles_with_registry(None, state.harness_registry.as_ref())
            .into_iter()
            .map(|agent| (agent.id.clone(), agent))
            .collect();
    for (id, agent) in live_agents {
        map.insert(id.clone(), agent.clone());
    }
    map
}

async fn list_flow_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<FlowTemplate>>, Spec002ApiError> {
    let agents_map: HashMap<AgentId, AgentProfile> = list_agents_for_scope(&state, None)
        .await?
        .into_iter()
        .map(|agent| (agent.id.clone(), agent))
        .collect();
    let template_agents = template_agents_map(&state, &agents_map);
    let templates = load_flow_definition_configs(&state)
        .await?
        .iter()
        .map(|config| flow_template_from_config(config, &template_agents))
        .collect();
    Ok(Json(templates))
}

async fn list_project_flows(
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
        list_agents_for_scope(&state, Some(&project_id))
            .await?
            .into_iter()
            .map(|agent| (agent.id.clone(), agent))
            .collect();
    let template_agents = template_agents_map(&state, &agents_map);

    let templates: Vec<FlowTemplate> = load_flow_definition_configs(&state)
        .await?
        .iter()
        .map(|config| flow_template_from_config(config, &template_agents))
        .collect();
    let bindings = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => {
            store.db().get_project_flow_bindings(&project_id).await?
        }
        WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Uninitialized(_) => Vec::new(),
    };
    let mut bindings_by_id: HashMap<FlowTemplateId, ProjectFlowBinding> = bindings
        .into_iter()
        .map(|binding| (binding.flow_template_id.clone(), binding))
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
                updated_at_utc_ms: entry.updated_at_utc_ms,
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
    let agents_map: HashMap<AgentId, AgentProfile> =
        list_agents_for_scope(&state, Some(&project_id))
            .await?
            .into_iter()
            .map(|agent| (agent.id.clone(), agent))
            .collect();
    let template_agents = template_agents_map(&state, &agents_map);
    let template = flow_template_from_config(&config, &template_agents);

    let store = open_project_store_for_write(&state, &entry.root_path).await?;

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

    let saved = store.db().upsert_project_flow_binding(&binding).await?;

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

    let store_opt = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => Some(store),
        WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Uninitialized(_) => None,
    };
    let record = match &store_opt {
        Some(store) => store.db().get_workspace_project().await?,
        None => None,
    }
    .unwrap_or_else(|| default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id));

    let mut project = build_project_from_parts(entry, record, store_opt.is_some());
    refresh_project_folders_live(&mut project).await;
    let effective_brief = resolve_effective_brief(&state, &project_id, &req).await?;
    let template_id = FlowTemplateId::new(config.flow_id.as_str());

    let binding = match &store_opt {
        Some(store) => {
            store
                .db()
                .get_project_flow_bindings(&project_id)
                .await?
                .into_iter()
                .find(|b| b.flow_template_id == template_id)
        }
        None => None,
    }
    .unwrap_or_else(|| ProjectFlowBinding {
        project_id: project_id.clone(),
        flow_template_id: template_id,
        slot_assignments: HashMap::new(),
        updated_at_utc_ms: project.updated_at_utc_ms,
    });

    let agents_map: HashMap<AgentId, AgentProfile> =
        list_agents_for_scope(&state, Some(&project_id))
            .await?
            .into_iter()
            .map(|agent| (agent.id.clone(), agent))
            .collect();

    let detected_providers =
        apply_harness_catalog(&state, resolve_providers_for_mutation(&state).await);
    let mut flow_graph = bind_flow_config(
        &config,
        &binding,
        &agents_map,
        &detected_providers,
        state.harness_registry.as_ref(),
        &project,
        &effective_brief,
    )
    .map_err(|fields| {
        Spec002ApiError::unprocessable(
            format!("Flow '{}' is not ready to run", config.name),
            fields,
        )
    })?;
    flow_graph.id = FlowId::from(format!("{}_{}", config.flow_id, project.id));
    validate_flow(&flow_graph).map_err(DaemonError::Validation)?;

    let harness_nodes: Vec<_> = flow_graph
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Harness { .. }))
        .collect();
    let effective_output_kind = if !harness_nodes.is_empty()
        && harness_nodes.iter().all(|node| match &node.kind {
            NodeKind::Harness { agent_id, .. } | NodeKind::Agent { agent_id, .. } => agent_id
                .as_ref()
                .and_then(|id| agents_map.get(id))
                .is_some_and(|profile| profile.output_contract.kind() == OutputKind::Asset),
            NodeKind::Start {}
            | NodeKind::End {}
            | NodeKind::Input { .. }
            | NodeKind::LoopController { .. } => false,
        })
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

    let workspace_root = inspected_root.canonical_path;
    let _ = open_project_store_for_write(&state, &workspace_root).await?;
    let response = state
        .run_manager
        .start_run_with_workdir(
            flow_graph,
            workspace_root,
            inspected_workdir.canonical_path,
        )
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

    let (_, detail) = find_spec_across_workspaces(state, spec_id)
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
        | OutputKind::Cards => Ok(project.root_path.clone()),
    }
}

// ─── AGENT PROFILES ─────────────────────────────────────────────────────────

async fn find_agent_location(
    state: &AppState,
    agent_id: &AgentId,
) -> Result<WorkspaceSearch<(Option<WorkspaceListEntry>, AgentProfile)>, Spec002ApiError> {
    if let Some(global) = state.db.get_agent(agent_id).await? {
        return Ok(WorkspaceSearch::Found((None, global)));
    }
    let mut unavailable = Vec::new();
    for entry in state.db.list_workspaces().await? {
        match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => {
                if let Some(scoped) = store.db().get_agent(agent_id, &entry.id).await? {
                    return Ok(WorkspaceSearch::Found((Some(entry), scoped)));
                }
            }
            WorkspaceLookup::Unavailable(reason) => unavailable.push(reason),
            WorkspaceLookup::Uninitialized(_) => {}
        }
    }
    if unavailable.is_empty() {
        Ok(WorkspaceSearch::NotFound)
    } else {
        Ok(WorkspaceSearch::Unavailable(unavailable))
    }
}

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

    let agents = list_agents_for_scope(&state, project_id.as_ref()).await?;
    Ok(Json(agents))
}

async fn create_agent(
    State(state): State<AppState>,
    Json(req): Json<CreateAgentProfileRequest>,
) -> Result<(StatusCode, Json<AgentProfile>), Spec002ApiError> {
    let target_store = match &req.project_id {
        Some(project_id) => {
            let Some(entry) = state.db.get_workspace(project_id).await? else {
                return Err(Spec002ApiError::not_found(format!(
                    "Project '{project_id}' not found"
                )));
            };
            Some(open_project_store_for_write(&state, &entry.root_path).await?)
        }
        None => None,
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

    let created = match target_store {
        Some(store) => store.db().create_agent(&profile).await?,
        None => state.db.create_agent(&profile).await?,
    };
    if created.project_id.is_none() {
        sync_agent_config_file_on_disk(&state.data_dir, &created, state.harness_registry.as_ref())
            .await
            .map_err(|err| {
                Spec002ApiError::internal(format!("Failed to write agent config file: {err}"))
            })?;
    }
    Ok((StatusCode::CREATED, Json(created)))
}

async fn get_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentProfile>, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let WorkspaceSearch::Found((_, agent)) = find_agent_location(&state, &agent_id).await? else {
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
    let (entry_opt, existing) = find_agent_location(&state, &agent_id)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let store_opt = match entry_opt {
        Some(entry) => Some(open_project_store_for_write(&state, &entry.root_path).await?),
        None => None,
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

    let saved_opt = match store_opt {
        Some(store) => store.db().update_agent(&updated_profile).await?,
        None => state.db.update_agent(&updated_profile).await?,
    };
    let Some(saved) = saved_opt else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };

    if saved.project_id.is_none() {
        sync_agent_config_file_on_disk(&state.data_dir, &saved, state.harness_registry.as_ref())
            .await
            .map_err(|err| {
                Spec002ApiError::internal(format!("Failed to write agent config file: {err}"))
            })?;
    }

    Ok(Json(saved))
}

async fn delete_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let (entry_opt, existing) = find_agent_location(&state, &agent_id)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let store_opt = match entry_opt {
        Some(entry) => Some(open_project_store_for_write(&state, &entry.root_path).await?),
        None => None,
    };

    let loaded_flow_ids: HashSet<String> = load_flow_definition_configs(&state)
        .await?
        .into_iter()
        .map(|cfg| cfg.flow_id.0)
        .collect();

    let mut all_usages = Vec::new();
    let mut entries = state.db.list_workspaces().await?;
    entries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    for entry in entries {
        if let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? {
            all_usages.extend(
                store
                    .db()
                    .find_agent_flow_usages(&entry.id, &entry.name, &agent_id)
                    .await?,
            );
        }
    }
    let usages: Vec<_> = all_usages
        .into_iter()
        .filter(|usage| loaded_flow_ids.contains(usage.flow_template_id.as_str()))
        .collect();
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

    let deleted = match store_opt {
        Some(store) => store.db().delete_agent(&agent_id).await?,
        None => state.db.delete_agent(&agent_id).await?,
    };
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    }

    if existing.project_id.is_none() {
        delete_agent_config_file_on_disk(&state.data_dir, &agent_id)
            .await
            .map_err(|err| {
                Spec002ApiError::internal(format!("Failed to delete agent config file: {err}"))
            })?;
    }

    Ok(StatusCode::NO_CONTENT)
}
