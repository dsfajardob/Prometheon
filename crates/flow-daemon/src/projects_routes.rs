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
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use flow_contracts::{
    AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, CopySpecToProjectRequest,
    CopySpecToProjectResponse, CreateAgentProfileRequest, CreateProjectRequest,
    CreateProjectSpecRequest, DEFAULT_CORE_INSTRUCTION, FieldValidationError, FlowConfigFile,
    FlowTemplate, FlowTemplateId, FolderAccessMode, LinkedFolder, Project, ProjectFlowBinding,
    ProjectFlowView, ProjectId, ProjectSettings, ProjectSettingsFile, ProjectSpecDetail,
    ProjectSpecStatus, ProjectSpecSummary, ProjectSpecVersion, RunProjectFlowRequest, SpecId,
    StartRunResponse, UpdateAgentProfileRequest, UpdateFlowBindingRequest, UpdateProjectRequest,
    UpdateProjectSpecRequest, generate_linked_folder_id, generate_spec_version_id, now_utc_ms,
};
use flow_engine::{
    evaluate_flow_binding, flow_template_from_config, validate_agent_profile_fields,
    validate_asset_output_subdir, validate_project_settings,
};
use serde::Deserialize;

use crate::{
    agent_configs::{
        build_harness_overviews, export_agent_config_file, persist_global_agent_profile_file_first,
    },
    definition_history::{
        agent_history_dir_for, check_if_match_response, current_revision, etag_header,
        lock_definition_writes, record_version_best_effort,
    },
    definitions::{agent_runtime_cli_id_errors, atomic_write_file, ensure_no_secret},
    error::{DaemonError, Spec002ApiError},
    flow_configs::list_valid_flow_configs,
    folder_probe::{
        atomic_write_spec_to_project, inspect_folder, inspect_folder_for_field,
        inspect_folder_readonly_for_field, probe_existing_folder_status,
    },
    projects_db::{WorkspaceListEntry, WorkspaceProjectRecord},
    routes::AppState,
    run_manager::RunLaunch,
    workspace_stores::{
        WorkspaceLookup, WorkspaceSearch, WorkspaceStore, WorkspaceUnavailable,
        validate_workspace_dir, workspace_open_error,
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
        default_target_branch: None,
        check_command: None,
        hooks_enabled: None,
        allow_submodule_commits: None,
        ignored_files_to_copy: None,
        is_git_repo: None,
        link_status: None,
    }
}

pub(crate) fn default_workspace_record(
    root_path: &Path,
    updated_at_utc_ms: i64,
    id: &ProjectId,
) -> WorkspaceProjectRecord {
    WorkspaceProjectRecord {
        description: String::new(),
        asset_output_subdir: ".".to_owned(),
        core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
        linked_folders: vec![default_root_folder(id, root_path)],
        settings: None,
        updated_at_utc_ms,
    }
}

pub(crate) fn build_project_from_parts(
    entry: WorkspaceListEntry,
    record: WorkspaceProjectRecord,
    available: bool,
) -> Project {
    Project {
        id: entry.id,
        name: entry.name,
        description: record.description,
        root_path: entry.root_path,
        asset_output_subdir: record.asset_output_subdir,
        linked_folders: record.linked_folders,
        core_instruction: record.core_instruction,
        created_at_utc_ms: entry.created_at_utc_ms,
        updated_at_utc_ms: entry.updated_at_utc_ms.max(record.updated_at_utc_ms),
        available: Some(available),
        settings: record.settings,
    }
}

async fn sync_settings_file_project_settings(
    settings_path: &Path,
    settings: &ProjectSettings,
) -> Result<(), DaemonError> {
    let mut file = match tokio::fs::read_to_string(settings_path).await {
        Ok(raw) => serde_json::from_str::<ProjectSettingsFile>(&raw)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => ProjectSettingsFile::default(),
        Err(err) => return Err(DaemonError::Io(err)),
    };
    file.schema_version = file.schema_version.or(Some(1));
    file.delivery_policy = settings.delivery_policy;
    file.commit_author_mode = settings.commit_author_mode;
    file.documents_folder.clone_from(&settings.documents_folder);
    file.env_names.clone_from(&settings.env_names);
    let pretty = format!("{}\n", serde_json::to_string_pretty(&file)?);
    atomic_write_file(settings_path, &pretty).await?;
    Ok(())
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
        WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Outdated(_) => {
            let record =
                default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id);
            Ok(build_project_from_parts(entry, record, false))
        }
        WorkspaceLookup::Uninitialized(_) => {
            let record =
                default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id);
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

pub(crate) async fn refresh_project_folders_live(project: &mut Project) {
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

pub(crate) fn normalize_runtime_config(runtime: AgentRuntimeConfig) -> AgentRuntimeConfig {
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
            library_item_id,
            entry_rel_path,
            declared_env_names,
            declared_timeout_secs,
            model_hint,
            declaration_hash,
            declared_inputs,
            declared_outputs,
        } => AgentRuntimeConfig::CustomProgram {
            source_path,
            approved_hash,
            recognized_framework,
            enabled,
            library_item_id,
            entry_rel_path,
            declared_env_names,
            declared_timeout_secs,
            model_hint,
            declaration_hash,
            declared_inputs,
            declared_outputs,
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
    for_write: bool,
) -> Result<WorkspaceSearch<(WorkspaceListEntry, ProjectSpecDetail)>, Spec002ApiError> {
    state
        .workspaces
        .search(&state.db, for_write, |entry, store| async move {
            Ok(store
                .db()
                .get_project_spec_detail(spec_id, &entry.id)
                .await?
                .map(|d| (entry, d)))
        })
        .await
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
                    default_target_branch: None,
                    check_command: None,
                    hooks_enabled: None,
                    allow_submodule_commits: None,
                    ignored_files_to_copy: None,
                    is_git_repo: None,
                    link_status: None,
                }],
                settings: None,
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

    let existing_store = open_project_store_for_write(&state, &entry.root_path).await?;
    let existing_record = existing_store
        .db()
        .get_workspace_project()
        .await?
        .unwrap_or_else(|| {
            default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id)
        });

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

    let settings_updated = req.settings.as_ref().is_some();
    if let Some(settings) = req.settings {
        if let Err(mut settings_errors) = validate_project_settings(&settings) {
            errors.append(&mut settings_errors);
        }
        if let Err(secret_err) = ensure_no_secret(&settings)
            && !errors
                .iter()
                .any(|e| e.code == "forbidden_secret" && e.field == secret_err.field)
        {
            errors.push(secret_err);
        }
        project.settings = Some(settings);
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
                        default_target_branch: None,
                        check_command: None,
                        hooks_enabled: None,
                        allow_submodule_commits: None,
                        ignored_files_to_copy: None,
                        is_git_repo: None,
                        link_status: None,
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

    let store = if project.root_path == entry.root_path {
        existing_store
    } else {
        open_project_store_for_write(&state, &project.root_path).await?
    };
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
        settings: project.settings,
        updated_at_utc_ms: now,
    };
    store.db().upsert_workspace_project(&record).await?;
    if settings_updated && let Some(ref settings) = record.settings {
        sync_settings_file_project_settings(&store.paths().settings_file, settings).await?;
    }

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
        WorkspaceLookup::Outdated(paths) => {
            return Err(WorkspaceUnavailable::outdated(&paths.workspace_root).into_api_error());
        }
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
        documents: None,
    };

    let detail = store.db().create_project_spec(&summary, &version1).await?;
    Ok((StatusCode::CREATED, Json(detail)))
}

async fn get_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ProjectSpecDetail>, Spec002ApiError> {
    let spec_id = SpecId::new(id);
    let WorkspaceSearch::Found((_, detail)) =
        find_spec_across_workspaces(&state, &spec_id, false).await?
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

    let (entry, _) = find_spec_across_workspaces(&state, &spec_id, true)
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
    let (entry, detail) = find_spec_across_workspaces(&state, &spec_id, true)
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

async fn list_flow_templates(
    State(state): State<AppState>,
) -> Result<Json<Vec<FlowTemplate>>, Spec002ApiError> {
    let agents_map: HashMap<AgentId, AgentProfile> = list_agents_for_scope(&state, None)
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
    let store = open_project_store_for_write(&state, &entry.root_path).await?;
    let agents_map: HashMap<AgentId, AgentProfile> =
        list_agents_for_scope(&state, Some(&project_id))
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

    let effective_brief = resolve_effective_brief(&state, &project_id, &req).await?;
    let response = state
        .run_manager
        .start_run(RunLaunch::Config {
            config,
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

    let (_, detail) = find_spec_across_workspaces(state, spec_id, true)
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

// ─── AGENT PROFILES ─────────────────────────────────────────────────────────

pub(crate) async fn find_agent_location(
    state: &AppState,
    agent_id: &AgentId,
    for_write: bool,
) -> Result<WorkspaceSearch<(Option<WorkspaceListEntry>, AgentProfile)>, Spec002ApiError> {
    if let Some(global) = state.db.get_agent(agent_id).await? {
        return Ok(WorkspaceSearch::Found((None, global)));
    }
    state
        .workspaces
        .search(&state.db, for_write, |entry, store| async move {
            Ok(store
                .db()
                .get_agent(agent_id, &entry.id)
                .await?
                .map(|a| (Some(entry), a)))
        })
        .await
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

pub(crate) fn append_agent_security_errors<T: serde::Serialize>(
    payload: &T,
    runtime: &AgentRuntimeConfig,
    ui_meta: Option<&AgentUiMetadata>,
    errors: &mut Vec<FieldValidationError>,
) {
    if let Err(err) = ensure_no_secret(payload) {
        errors.push(err);
    }
    errors.extend(agent_runtime_cli_id_errors(runtime, ui_meta));
    if let Some(env_names) = ui_meta.and_then(|meta| meta.env_names.as_deref()) {
        errors.extend(flow_engine::agent_profile_rules::validate_env_names(
            env_names,
        ));
    }
}

pub(crate) fn agent_validation_error(errors: Vec<FieldValidationError>) -> Spec002ApiError {
    let detail = if errors.len() == 1 {
        errors[0].message.clone()
    } else {
        "Agent profile validation failed".to_owned()
    };
    Spec002ApiError::unprocessable(detail, errors)
}

pub(crate) async fn save_agent(
    state: &AppState,
    entry_opt: Option<&WorkspaceListEntry>,
    mut profile: AgentProfile,
    is_update: bool,
    restored_from: Option<u32>,
) -> Result<(AgentProfile, u32), Spec002ApiError> {
    if entry_opt.is_none() && matches!(profile.runtime, AgentRuntimeConfig::CustomProgram { .. }) {
        let msg = format!(
            "Global agent '{}' uses an unsupported agent kind for /api/agents; use /api/agents/custom",
            profile.id
        );
        return Err(Spec002ApiError::unprocessable(
            msg.clone(),
            vec![FieldValidationError {
                field: "runtime.runtime_kind".to_owned(),
                code: "unsupported_agent_kind".to_owned(),
                message: msg,
            }],
        ));
    }
    let harnesses = build_harness_overviews(
        state.harness_registry.descriptors(),
        state.detection_cache.get().await,
    );
    let mut errors = validate_agent_profile_fields(
        &profile.name,
        &profile.role,
        &profile.runtime,
        &profile.output_contract,
        &harnesses,
    );
    append_agent_security_errors(
        &profile,
        &profile.runtime,
        profile.ui_meta.as_ref(),
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(agent_validation_error(errors));
    }
    profile.name = profile.name.trim().to_owned();
    profile.role = profile.role.trim().to_owned();
    profile.runtime = normalize_runtime_config(profile.runtime);

    match entry_opt {
        Some(entry) => {
            let store = open_project_store_for_write(state, &entry.root_path).await?;
            let saved = if is_update {
                store.db().update_agent(&profile).await?.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Agent '{}' not found", profile.id))
                })?
            } else {
                store.db().create_agent(&profile).await?
            };
            let def_val = export_agent_config_file(&saved, state.harness_registry.as_ref())
                .or_else(|| crate::agent_configs::export_custom_program_config_file(&saved))
                .map_or_else(
                    || serde_json::to_value(&saved),
                    |cfg| serde_json::to_value(&cfg),
                );
            let rev = record_version_best_effort(
                agent_history_dir_for(&state.data_dir, Some(entry), &saved.id),
                def_val,
                restored_from,
            )
            .await;
            Ok((saved, rev))
        }
        None => {
            persist_global_agent_profile_file_first(
                &state.db,
                &state.data_dir,
                &profile,
                state.harness_registry.as_ref(),
                is_update,
                restored_from,
            )
            .await
        }
    }
}

async fn create_agent(
    State(state): State<AppState>,
    Json(req): Json<CreateAgentProfileRequest>,
) -> Result<(StatusCode, HeaderMap, Json<AgentProfile>), Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let target_entry =
        match &req.project_id {
            Some(id) => {
                Some(state.db.get_workspace(id).await?.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Project '{id}' not found"))
                })?)
            }
            None => None,
        };
    crate::library_routes::check_agent_lib_ids(&state, req.project_id.as_ref(), &req.runtime)
        .await?;

    let now = now_utc_ms();
    let profile = AgentProfile {
        id: AgentId::generate(),
        project_id: req.project_id,
        name: req.name,
        role: req.role,
        avatar_cas_hash: req.avatar_cas_hash,
        runtime: req.runtime,
        output_contract: req.output_contract,
        budgets: req.budgets,
        ui_meta: req.ui_meta,
        created_at_utc_ms: now,
        updated_at_utc_ms: now,
    };

    let (created, rev) = save_agent(&state, target_entry.as_ref(), profile, false, None).await?;
    Ok((StatusCode::CREATED, etag_header(rev), Json(created)))
}

async fn get_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(HeaderMap, Json<AgentProfile>), Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let WorkspaceSearch::Found((entry_opt, agent)) =
        find_agent_location(&state, &agent_id, false).await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    };
    let rev = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &agent.id)
        .map(|dir| current_revision(&dir))
        .unwrap_or(0);
    Ok((etag_header(rev), Json(agent)))
}

async fn update_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateAgentProfileRequest>,
) -> Result<Response, Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let agent_id = AgentId::new(id);
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let history_dir = agent_history_dir_for(&state.data_dir, entry_opt.as_ref(), &existing.id)
        .map_err(|err| Spec002ApiError::internal(err.to_string()))?;
    if let Some(conflict) = check_if_match_response(
        &headers,
        &history_dir,
        flow_contracts::VersionedEntityKind::Agent,
    ) {
        return Ok(conflict);
    }
    crate::library_routes::check_agent_lib_ids(&state, existing.project_id.as_ref(), &req.runtime)
        .await?;

    let existing_avatar_file = existing
        .ui_meta
        .as_ref()
        .and_then(|meta| meta.avatar_file.clone());
    let ui_meta = match req.ui_meta {
        Some(mut next) => {
            next.avatar_file = existing_avatar_file;
            Some(next)
        }
        None => existing.ui_meta,
    };

    let updated_profile = AgentProfile {
        id: existing.id,
        project_id: existing.project_id,
        name: req.name,
        role: req.role,
        avatar_cas_hash: req.avatar_cas_hash,
        runtime: req.runtime,
        output_contract: req.output_contract,
        budgets: req.budgets,
        ui_meta,
        created_at_utc_ms: existing.created_at_utc_ms,
        updated_at_utc_ms: now_utc_ms().max(existing.created_at_utc_ms.saturating_add(1)),
    };

    let (saved, new_rev) =
        save_agent(&state, entry_opt.as_ref(), updated_profile, true, None).await?;
    Ok((etag_header(new_rev), Json(saved)).into_response())
}

/// Deletes an agent profile. For global agents, removes `{data_dir}/agents/{id}.json` first and
/// then the SQLite index row; a shipped definition in `definitions/agents/` deleted through this
/// route comes back at the next daemon start.
async fn delete_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let _write_guard = lock_definition_writes().await;
    let agent_id = AgentId::new(id);
    let (entry_opt, existing) = find_agent_location(&state, &agent_id, true)
        .await?
        .into_write_result(format!("Agent '{agent_id}' not found"))?;
    let store_opt = match entry_opt.as_ref() {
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
        if let WorkspaceLookup::Open(store) = state
            .workspaces
            .lookup_for_write_search(&entry.root_path)
            .await?
        {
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

    let trashed = if existing.project_id.is_none() {
        crate::definition_trash::trash_global_agent(
            &state.data_dir,
            &agent_id,
            &existing.name,
            now_utc_ms(),
        )
        .await
        .map_err(|err| Spec002ApiError::internal(format!("Failed to trash agent files: {err}")))?
    } else {
        false
    };

    let deleted = match store_opt {
        Some(store) => store.db().delete_agent(&agent_id).await?,
        None => state.db.delete_agent(&agent_id).await?,
    };
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Agent '{agent_id}' not found"
        )));
    }

    if !trashed
        && let Err(err) = crate::avatar::remove_agent_avatar_files(
            &state.data_dir,
            entry_opt.as_ref().map(|entry| entry.root_path.as_path()),
            &agent_id,
        )
        .await
    {
        tracing::warn!(
            agent_id = %agent_id,
            error = %err,
            "agent deleted, but failed to remove avatar file"
        );
    }

    if let Some(entry) = entry_opt.as_ref()
        && let Some(history_dir) =
            flow_contracts::WorkspacePaths::of(&entry.root_path).agent_history_dir(&agent_id)
        && let Err(err) = tokio::fs::remove_dir_all(&history_dir).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            agent_id = %agent_id,
            path = %history_dir.display(),
            error = %err,
            "project agent deleted, but failed to remove history directory"
        );
    }

    Ok(StatusCode::NO_CONTENT)
}
