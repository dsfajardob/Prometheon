#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::{
    collections::{BTreeMap, HashMap, HashSet},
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
    Actor, AgentId, AgentProfile, AgentRuntimeConfig, AgentUiMetadata, CopySpecToProjectRequest,
    CopySpecToProjectResponse, CreateAgentProfileRequest, CreateProjectRequest,
    CreateProjectSpecRequest, DEFAULT_CORE_INSTRUCTION, EventStore, FieldValidationError,
    FlowConfigFile, FlowSettings, FlowTemplate, FlowTemplateId, FolderAccessMode, FolderAssetRules,
    FolderPreflightReport, ImportProjectSpecRequest, LinkedFolder, LinkedFolderInput, NewEvent,
    Project, ProjectFlowBinding, ProjectFlowView, ProjectId, ProjectSettings, ProjectSpecDetail,
    ProjectSpecStatus, ProjectSpecSummary, ProjectSpecVersion, RunProjectFlowRequest, SessionEvent,
    SpecDocument, SpecId, SpecProgressReport, SpecVersionDiff, StartRunResponse,
    UpdateAgentProfileRequest, UpdateFlowBindingRequest, UpdateProjectRequest,
    UpdateProjectSpecRequest, generate_linked_folder_id, generate_spec_version_id, now_utc_ms,
};
use flow_engine::{
    DEFAULT_SPEC_DOC_PATH, asset_paths::validate_folder_asset_rules, compute_spec_progress,
    compute_spec_version_diff, evaluate_flow_binding, evaluate_folder_preflight,
    flow_template_from_config, validate_agent_profile_fields, validate_asset_output_subdir,
    validate_ignored_files_to_copy, validate_project_settings, validate_spec_documents,
};
use serde::Deserialize;

use crate::{
    agent_configs::{
        build_harness_overviews, export_agent_config_file, persist_global_agent_profile_with_origin,
    },
    definition_history::{
        agent_history_dir_for, check_if_match_response, current_revision, etag_header,
        history_is_empty, lock_definition_writes, record_original, record_version_with_origin,
        wire_origin_error,
    },
    definitions::{agent_runtime_cli_id_errors, ensure_no_secret},
    error::{DaemonError, Spec002ApiError},
    flow_configs::list_valid_flow_configs,
    folder_probe::{
        atomic_write_spec_documents_to_folder, derive_folder_link_status, detect_git_repo_readonly,
        inspect_folder, inspect_folder_for_field, list_branches_readonly, probe_existing_folder,
        probe_folder_preflight_facts_readonly,
    },
    git_init_routes::{init_folder, preview_folder, refuse_unless_writable},
    projects_db::{WorkspaceListEntry, WorkspaceProjectRecord},
    routes::AppState,
    run_manager::RunLaunch,
    stored_files::prepare_project_settings_file,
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
    #[serde(default)]
    include_archived: bool,
}

#[derive(Debug, Deserialize)]
struct CreateFolderRequest {
    #[serde(flatten)]
    input: LinkedFolderInput,
    #[serde(default)]
    init_git: Option<bool>,
}

/// Builds the sub-router containing all SPEC-002 REST endpoints (nested under `/api`).
pub fn spec002_router() -> Router<AppState> {
    Router::new()
        .merge(crate::context_files::context_files_router())
        .route("/projects", get(list_projects).post(create_project))
        .route(
            "/projects/{id}",
            get(get_project)
                .patch(update_project)
                .delete(delete_project),
        )
        .route("/projects/{id}/forget", post(forget_project))
        .route(
            "/projects/{id}/folders",
            get(list_project_folders).post(create_project_folder),
        )
        .route(
            "/projects/{id}/folders/{folder_id}",
            put(update_project_folder).delete(delete_project_folder),
        )
        .route("/folders/{id}", put(update_folder).delete(delete_folder))
        .route("/folders/{id}/branches", get(list_folder_branches))
        .route("/folders/{id}/preflight", get(get_folder_preflight))
        .route(
            "/projects/{id}/specs",
            get(list_project_specs).post(create_project_spec),
        )
        .route("/projects/{id}/specs/import", post(import_project_spec))
        .route("/specs/{id}", get(get_spec).patch(update_spec))
        .route("/specs/{id}/versions/{a}/diff/{b}", get(diff_spec_versions))
        .route("/specs/{id}/progress", get(get_spec_progress))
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
        .route(
            "/projects/{id}/environment",
            get(crate::env_policy::get_environment).put(crate::env_policy::put_environment),
        )
        .route(
            "/projects/{id}/environment/preview",
            get(crate::env_policy::get_environment_preview),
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
        junit_report_path: None,
        preview_command: None,
        preview_path: None,
        proposed_preview_command: None,
        preview_command_read_at_utc_ms: None,
        preview_first_start_warned_at_utc_ms: None,
        hooks_enabled: None,
        allow_submodule_commits: None,
        ignored_files_to_copy: None,
        is_git_repo: None,
        link_status: None,
        asset_rules: None,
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
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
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
        WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Outdated(_) => {
            let record =
                default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id);
            let mut project = build_project_from_parts(entry, record, false);
            refresh_project_folders_readonly(&mut project).await;
            Ok(project)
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
            project.archived_at_utc_ms = store.db().project_archived_at().await?;
            refresh_project_folders_readonly(&mut project).await;
            Ok(project)
        }
    }
}

pub(crate) async fn refresh_project_folders_live(project: &mut Project) {
    for folder in &mut project.linked_folders {
        probe_existing_folder(folder, true).await;
    }
}

async fn refresh_project_folders_readonly(project: &mut Project) {
    for folder in &mut project.linked_folders {
        probe_existing_folder(folder, false).await;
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
            asset_worker,
        } => AgentRuntimeConfig::CliHarness {
            provider,
            model: model.trim().to_owned(),
            effort,
            system_prompt,
            main_prompt,
            tools,
            asset_worker,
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
    // Every list of agents leaves out those of a plugin that is not listed On (a read; no reindex).
    crate::plugin_definitions::hide_inactive_agents(&state.data_dir, &mut agents).await;
    Ok(agents)
}

async fn find_spec_with_store(
    state: &AppState,
    spec_id: &SpecId,
    for_write: bool,
) -> Result<
    WorkspaceSearch<(WorkspaceListEntry, Arc<WorkspaceStore>, ProjectSpecDetail)>,
    Spec002ApiError,
> {
    state
        .workspaces
        .search(&state.db, for_write, |entry, store| async move {
            Ok(store
                .db()
                .get_project_spec_detail(spec_id, &entry.id)
                .await?
                .map(|d| (entry, store, d)))
        })
        .await
}

async fn find_spec_across_workspaces(
    state: &AppState,
    spec_id: &SpecId,
    for_write: bool,
) -> Result<WorkspaceSearch<(WorkspaceListEntry, ProjectSpecDetail)>, Spec002ApiError> {
    Ok(
        match find_spec_with_store(state, spec_id, for_write).await? {
            WorkspaceSearch::Found((entry, _, detail)) => WorkspaceSearch::Found((entry, detail)),
            WorkspaceSearch::NotFound => WorkspaceSearch::NotFound,
            WorkspaceSearch::Unavailable(items) => WorkspaceSearch::Unavailable(items),
        },
    )
}

// ─── PROJECTS ───────────────────────────────────────────────────────────────

/// The projects; an archived one only with `include_archived=true`.
async fn list_projects(
    State(state): State<AppState>,
    Query(query): Query<ListSpecsQuery>,
) -> Result<Json<Vec<Project>>, Spec002ApiError> {
    let entries = state.db.list_workspaces().await?;
    let mut projects = Vec::with_capacity(entries.len());
    for entry in entries {
        let project = hydrate_project_readonly(&state, entry).await?;
        if query.include_archived || project.archived_at_utc_ms.is_none() {
            projects.push(project);
        }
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
    // A removed project's folder added again comes back as itself, its totals with it.
    let root = &inspection.canonical_path;
    let readded = state
        .db
        .unremove_workspace_at(root, trimmed_name, now)
        .await?;
    let entry = match &readded {
        Some(entry) => {
            // Answers written while it was removed (a grant answered as it was being removed,
            // or a project forgotten by retention) are not carried back: the user is asked again.
            drop_grant_answers(&state, &entry.id);
            entry.clone()
        }
        None => {
            let entry = WorkspaceListEntry {
                id: ProjectId::generate(),
                name: trimmed_name.to_owned(),
                root_path: root.clone(),
                created_at_utc_ms: now,
                updated_at_utc_ms: now,
            };
            state.db.create_workspace(&entry).await?
        }
    };
    let undo = async |state: &AppState| {
        if readded.is_some() {
            let _ = state.db.mark_workspace_removed(&entry.id, now).await;
        } else {
            let _ = state.db.delete_workspace(&entry.id).await;
        }
    };

    let store = match open_project_store_for_write(&state, &entry.root_path).await {
        Ok(store) => store,
        Err(err) => {
            undo(&state).await;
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
                    junit_report_path: None,
                    preview_command: None,
                    preview_path: None,
                    proposed_preview_command: None,
                    preview_command_read_at_utc_ms: None,
                    preview_first_start_warned_at_utc_ms: None,
                    hooks_enabled: None,
                    allow_submodule_commits: None,
                    ignored_files_to_copy: None,
                    is_git_repo: None,
                    link_status: None,
                    asset_rules: None,
                }],
                settings: None,
                updated_at_utc_ms: now,
            };
            if let Err(err) = store.db().upsert_workspace_project(&record).await {
                drop(store);
                state.workspaces.evict(&entry.root_path).await;
                undo(&state).await;
                return Err(err.into());
            }
            record
        }
        Err(err) => {
            drop(store);
            state.workspaces.evict(&entry.root_path).await;
            undo(&state).await;
            return Err(err.into());
        }
    };

    drop(store);
    // A Git plugin on at app level gets its copy in the new project, best effort, in the
    // background (a failure is logged; turning it on again or updating it retries).
    let (st, root) = (state.clone(), entry.root_path.clone());
    tokio::spawn(async move {
        crate::plugins_routes::sync_copies_for_new_project(&st, &root).await;
    });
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

/// The preference fields a project write changes, as settings for `validate_preferences`: a
/// stored value the write leaves as it was never refuses it (D-065).
fn changed_preferences(
    stored: Option<&flow_contracts::ProjectPreferenceOverrides>,
    incoming: &flow_contracts::ProjectPreferenceOverrides,
) -> flow_contracts::AppSettings {
    let before = stored.cloned().unwrap_or_default();
    flow_contracts::AppSettings {
        default_cli: incoming
            .default_cli
            .clone()
            .filter(|cli| before.default_cli.as_ref() != Some(cli)),
        default_max_parallel_cards: incoming
            .default_max_parallel_cards
            .filter(|cap| before.default_max_parallel_cards != Some(*cap)),
        ..flow_contracts::AppSettings::default()
    }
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
    // The settings file lock is held from before the stored record is read until the file and
    // the stores are written: a concurrent PATCH can neither read a record this one replaces nor
    // write an older record over it.
    let settings_file = existing_store.lock_settings_file().await;
    let existing_record = existing_store
        .db()
        .get_workspace_project()
        .await?
        .unwrap_or_else(|| {
            default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id)
        });

    let mut project = build_project_from_parts(entry.clone(), existing_record, true);
    let previous_core_instruction = project.core_instruction.clone();
    let core_instruction_sent = req.core_instruction.is_some();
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
        if let Some(prefs) = &settings.preferences {
            let stored = project
                .settings
                .as_ref()
                .and_then(|s| s.preferences.as_ref());
            let wrapped = changed_preferences(stored, prefs);
            let descriptors = state.harness_registry.descriptors();
            errors.extend(
                flow_engine::validate_preferences(&wrapped, &descriptors)
                    .into_iter()
                    .map(|mut err| {
                        err.field = format!("preferences.{}", err.field);
                        err
                    }),
            );
        }
        if let Err(secret_err) = ensure_no_secret(&settings)
            && !errors
                .iter()
                .any(|e| e.code == "forbidden_secret" && e.field == secret_err.field)
        {
            errors.push(secret_err);
        }
        // The app keeps no Git name or address: commits use the repository's identity (D-069).
        project.settings = Some(ProjectSettings {
            git_name: None,
            git_email: None,
            ..settings
        });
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
            let prefix = format!("linked_folders.{idx}");
            let folder_id = input
                .id
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(generate_linked_folder_id);
            if let Some(folder) = validate_folder_input(
                folder_id,
                input,
                &[],
                &project.linked_folders,
                Some(&prefix),
                &mut errors,
            )
            .await
            {
                if folder.is_primary_output {
                    new_primary_root = Some(folder.path.clone());
                }
                validated_folders.push(folder);
            }
        }
        if errors.is_empty() {
            let mut seen_labels = HashSet::new();
            for (idx, f) in validated_folders.iter().enumerate() {
                if !seen_labels.insert(f.label.to_ascii_lowercase()) {
                    errors.push(FieldValidationError {
                        field: format!("linked_folders.{idx}.label"),
                        code: "duplicate_label".to_owned(),
                        message: format!("Folder label '{}' is already in use", f.label),
                    });
                }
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
        Arc::clone(&existing_store)
    } else {
        open_project_store_for_write(&state, &project.root_path).await?
    };
    // A new root has its own lock. It is only tried, never waited for, so two PATCHes moving
    // projects between the same folders in opposite directions cannot wait on each other.
    let new_root_settings_file = if Arc::ptr_eq(&store, &existing_store) {
        None
    } else {
        Some(store.try_lock_settings_file().ok_or_else(|| {
            Spec002ApiError::conflict(
                "The new project folder's settings are being changed; try again",
                Vec::new(),
            )
        })?)
    };
    if !folders_replaced {
        refresh_project_folders_live(&mut project).await;
    }

    let now = now_utc_ms();
    entry.name = project.name.clone();
    entry.root_path = project.root_path.clone();
    entry.updated_at_utc_ms = now;

    let record = WorkspaceProjectRecord {
        description: project.description,
        asset_output_subdir: project.asset_output_subdir,
        core_instruction: project.core_instruction,
        linked_folders: project.linked_folders,
        settings: project.settings,
        updated_at_utc_ms: now,
    };
    // Everything that can refuse the project settings file (a newer or broken file, a secret)
    // runs before any store write. The file is written first and put back when a store write
    // fails, all under the workspace's settings file lock.
    let settings_write = match (settings_updated, &record.settings) {
        (true, Some(settings)) => Some(
            prepare_project_settings_file(&store.paths().settings_file, |file| {
                file.delivery_policy = settings.delivery_policy;
                file.commit_author_mode = settings.commit_author_mode;
                file.documents_folder.clone_from(&settings.documents_folder);
                file.env_names.clone_from(&settings.env_names);
                Ok(())
            })
            .await?,
        ),
        (true | false, _) => None,
    };
    if let Some(write) = &settings_write {
        write.write().await?;
    }
    let stored: Result<_, Spec002ApiError> = async {
        let Some(updated_entry) = state.db.update_workspace(&entry).await? else {
            return Err(Spec002ApiError::not_found(format!(
                "Project '{project_id}' not found"
            )));
        };
        store.db().upsert_workspace_project(&record).await?;
        Ok(updated_entry)
    }
    .await;
    let updated_entry = match stored {
        Ok(updated_entry) => updated_entry,
        Err(err) => {
            if let Some(write) = &settings_write {
                write.restore().await;
            }
            return Err(err);
        }
    };
    drop(new_root_settings_file);
    drop(settings_file);
    if core_instruction_sent && record.core_instruction != previous_core_instruction {
        let active_sessions = store
            .db()
            .record_instruction_updated_for_active_sessions(&updated_entry.id, now)
            .await?;
        for (session_id, linked_run_id, delivery_policy, commit_author_mode) in active_sessions {
            store
                .db()
                .event_store()
                .append(NewEvent::session(
                    session_id,
                    linked_run_id,
                    SessionEvent::SettingsChanged {
                        settings: FlowSettings {
                            delivery_policy: Some(delivery_policy),
                            commit_author_mode: Some(commit_author_mode),
                            ..FlowSettings::default()
                        },
                        by: Actor::User,
                    },
                ))
                .await
                .map_err(|err| DaemonError::Database(err.to_string()))?;
        }
    }

    Ok(Json(build_project_from_parts(updated_entry, record, true)))
}

/// Removes a project (Recently Deleted); the body may choose undelivered branches of the
/// delete preview for its purge (`SoftDeleteRequest`).
async fn delete_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<StatusCode, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let Some(entry) = state.db.get_workspace(&project_id).await? else {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    };
    let chosen = crate::retention::parse_chosen(&body)?;
    match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) if !chosen.is_empty() => {
            let sessions = store.db().list_sessions(None).await?;
            let pid = Some(&project_id);
            crate::retention::check_chosen(&state, &store, pid, &sessions, true, &chosen).await?;
        }
        WorkspaceLookup::Open(_)
        | WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Uninitialized(_)
        | WorkspaceLookup::Outdated(_) => crate::retention::refuse_unlisted(&chosen, &[])?,
    }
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
    // A removed project that is added again comes back as itself, so its grant answers go now:
    // the user is asked again (the answers live on the plugins' install records only).
    drop_grant_answers(&state, &project_id);
    // The entry stays, marked removed: its store is still summed in the consumption dashboard
    // until it is forgotten for good.
    let removed = state
        .db
        .mark_workspace_removed(&project_id, now_utc_ms())
        .await?;
    if !removed {
        return Err(Spec002ApiError::not_found(format!(
            "Project '{project_id}' not found"
        )));
    }
    (state.db.set_removed_delete_branches(&project_id, &chosen)).await?;
    state.workspaces.evict(&entry.root_path).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Forgets a removed project for good (the UI asks first): its entry goes, and with it its
/// share of the consumption dashboard, and the branches chosen at its removal are deleted. Its
/// folder and store on disk are not touched.
async fn forget_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let removed = state.db.list_removed_workspaces().await?;
    let Some(entry) = removed.into_iter().find(|e| e.id == project_id) else {
        let why = format!("No removed project '{project_id}' to forget");
        return Err(Spec002ApiError::not_found(why));
    };
    crate::retention::delete_removed_project_branches(&state, &entry).await?;
    // Its plugins' grant answers go with it (also those of a project removed before they were
    // dropped at removal).
    drop_grant_answers(&state, &project_id);
    if state.db.forget_removed_workspace(&project_id).await? {
        state.workspaces.evict(&entry.root_path).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

// ─── LINKED FOLDERS ─────────────────────────────────────────────────────────

fn opt_trimmed(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn f_err(
    prefix: Option<&str>,
    field: &str,
    code: &str,
    msg: impl Into<String>,
) -> FieldValidationError {
    FieldValidationError {
        field: prefix.map_or_else(|| field.to_owned(), |p| format!("{p}.{field}")),
        code: code.to_owned(),
        message: msg.into(),
    }
}

async fn get_workspace_entry(
    state: &AppState,
    id: String,
) -> Result<WorkspaceListEntry, Spec002ApiError> {
    let pid = ProjectId::new(id);
    state
        .db
        .get_workspace(&pid)
        .await?
        .ok_or_else(|| Spec002ApiError::not_found(format!("Project '{pid}' not found")))
}

/// The asset rules stored for the folder `folder_id`: what a save that leaves them out keeps.
fn stored_asset_rules(stored: &[LinkedFolder], folder_id: &str) -> Option<FolderAssetRules> {
    let folder = stored.iter().find(|f| f.id == folder_id)?;
    folder.asset_rules.clone()
}

/// `prev_folders`: the folders stored before this save; the folder's stored asset rules are
/// kept when `input` leaves them out.
async fn validate_folder_input(
    folder_id: String,
    input: LinkedFolderInput,
    existing: &[LinkedFolder],
    prev_folders: &[LinkedFolder],
    prefix: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) -> Option<LinkedFolder> {
    if let Err(e) = ensure_no_secret(&input) {
        errors.push(f_err(prefix, &e.field, &e.code, e.message));
    }
    if let Some(rules) = &input.asset_rules {
        // The engine names the fields `linked_folders[0].asset_rules.…`; here they sit under
        // this route's own prefix, as every other field of the folder does.
        errors.extend(validate_folder_asset_rules(0, rules).into_iter().map(|e| {
            let field = e
                .field
                .strip_prefix("linked_folders[0].")
                .unwrap_or(&e.field);
            f_err(prefix, field, &e.code, e.message)
        }));
    }
    let asset_rules = input
        .asset_rules
        .clone()
        .or_else(|| stored_asset_rules(prev_folders, &folder_id));
    let label = input.label.trim().to_owned();
    if label.is_empty() {
        errors.push(f_err(
            prefix,
            "label",
            "required",
            "Folder label is required",
        ));
    } else if existing
        .iter()
        .any(|f| f.id != folder_id && f.label.trim().eq_ignore_ascii_case(&label))
    {
        errors.push(f_err(
            prefix,
            "label",
            "duplicate_label",
            format!("Folder label '{label}' is already in use"),
        ));
    }
    if input.is_primary_output && input.access != FolderAccessMode::ReadWrite {
        errors.push(f_err(
            prefix,
            "access",
            "primary_must_be_read_write",
            "Primary output folder must use ReadWrite access mode",
        ));
    } else if input.is_primary_output
        && existing
            .iter()
            .any(|f| f.id != folder_id && f.is_primary_output)
    {
        errors.push(f_err(
            prefix,
            "is_primary_output",
            "multiple_primary_folders",
            "At most one linked folder may be marked as primary output",
        ));
    }
    let ignored_files_to_copy = input.ignored_files_to_copy.and_then(|paths| {
        match validate_ignored_files_to_copy(&paths) {
            Ok(norm) => Some(norm),
            Err(bad) => {
                errors.push(f_err(
                    prefix,
                    "ignored_files_to_copy",
                    "invalid_relative_path",
                    format!("Unsafe ignored_files_to_copy path(s): {}", bad.join(", ")),
                ));
                None
            }
        }
    });
    let junit_report_path = opt_trimmed(input.junit_report_path);
    if let Some(ref p) = junit_report_path {
        let forbidden_segment = p
            .split(['/', '\\'])
            .any(|seg| seg.eq_ignore_ascii_case(".git") || seg.eq_ignore_ascii_case(".prometheon"));
        if p.chars().count() > 1024
            || p.chars().any(char::is_control)
            || forbidden_segment
            || !flow_contracts::is_safe_relative_path(p)
        {
            errors.push(f_err(
                prefix,
                "junit_report_path",
                "invalid_junit_report_path",
                "JUnit report path must be a safe relative path inside the folder.",
            ));
        }
        if let Err(err) = crate::definitions::ensure_no_secret(p) {
            errors.push(f_err(
                prefix,
                "junit_report_path",
                "secret_detected",
                err.message,
            ));
        }
    }
    let pc = opt_trimmed(input.preview_command);
    let pp = opt_trimmed(input.preview_path);
    let ppc = opt_trimmed(input.proposed_preview_command);
    let mut p_err = |f, c: &str, m| errors.push(f_err(prefix, f, c, m));
    for (f, v) in [
        ("preview_command", &pc),
        ("preview_path", &pp),
        ("proposed_preview_command", &ppc),
    ] {
        if let Some(s) = v {
            if s.chars().count() > 2048 || s.chars().any(char::is_control) {
                p_err(f, &format!("invalid_{f}"), format!("{f} invalid."));
            }
            if let Err(e) = ensure_no_secret(s) {
                p_err(f, "secret_detected", e.message);
            }
        }
    }
    if let Some(ref p) = pp {
        let part = p.split(['?', '#']).next().unwrap_or(p);
        let bad = part.split(['/', '\\']).any(|s| {
            s == ".." || s.eq_ignore_ascii_case(".git") || s.eq_ignore_ascii_case(".prometheon")
        });
        if p.contains('\\') || p.contains("://") || p.contains("//") || bad {
            let m = "Unsafe preview path.".into();
            p_err("preview_path", "invalid_preview_path", m);
        }
    }
    let same = prev_folders
        .iter()
        .find(|f| f.id == folder_id && pc.is_some() && pc == f.preview_command);
    let in_r = input.preview_command_read_at_utc_ms;
    let read_at = pc
        .as_ref()
        .and_then(|_| in_r.or_else(|| same.and_then(|f| f.preview_command_read_at_utc_ms)));
    let warned_at = same.and_then(|f| f.preview_first_start_warned_at_utc_ms);
    let path_field = prefix.map_or_else(|| "path".to_owned(), |p| format!("{p}.path"));
    let inspected = match inspect_folder_for_field(&input.path, &path_field).await {
        Ok(ok) => ok,
        Err(err) => {
            errors.push(err);
            return None;
        }
    };
    if (input.is_primary_output || input.access == FolderAccessMode::ReadWrite)
        && !inspected.is_writable_on_disk
    {
        errors.push(f_err(
            prefix,
            "path",
            "folder_not_writable",
            format!(
                "Folder '{}' is not writable on disk",
                inspected.canonical_path.display()
            ),
        ));
    }
    if existing
        .iter()
        .any(|f| f.id != folder_id && f.path == inspected.canonical_path)
    {
        errors.push(f_err(
            prefix,
            "path",
            "duplicate_path",
            format!(
                "Folder '{}' is already linked to this project",
                inspected.canonical_path.display()
            ),
        ));
    }
    let is_git = detect_git_repo_readonly(&inspected.canonical_path);
    Some(LinkedFolder {
        id: folder_id,
        path: inspected.canonical_path,
        label,
        is_primary_output: input.is_primary_output,
        access: input.access,
        is_writable_on_disk: inspected.is_writable_on_disk,
        git_branch: inspected.git_branch,
        description: input.description,
        default_target_branch: opt_trimmed(input.default_target_branch),
        check_command: opt_trimmed(input.check_command),
        junit_report_path,
        preview_command: pc,
        preview_path: pp,
        proposed_preview_command: ppc,
        preview_command_read_at_utc_ms: read_at,
        preview_first_start_warned_at_utc_ms: warned_at,
        hooks_enabled: input.hooks_enabled,
        allow_submodule_commits: input.allow_submodule_commits,
        ignored_files_to_copy,
        is_git_repo: Some(is_git),
        link_status: Some(derive_folder_link_status(
            true,
            input.access,
            inspected.is_writable_on_disk,
            is_git,
        )),
        asset_rules,
    })
}

pub(crate) async fn find_folder_across_workspaces(
    state: &AppState,
    folder_id: &str,
    for_write: bool,
) -> Result<WorkspaceSearch<(WorkspaceListEntry, Arc<WorkspaceStore>, LinkedFolder)>, Spec002ApiError>
{
    let fid = folder_id.to_owned();
    state
        .workspaces
        .search(&state.db, for_write, |entry, store| {
            let fid = fid.clone();
            async move {
                Ok(store
                    .db()
                    .get_linked_folder(&fid)
                    .await?
                    .map(|f| (entry, store, f)))
            }
        })
        .await
}

pub(crate) async fn resolve_folder_write(
    state: &AppState,
    project_id: Option<String>,
    folder_id: Option<&str>,
) -> Result<(WorkspaceListEntry, Arc<WorkspaceStore>, Vec<LinkedFolder>), Spec002ApiError> {
    let (entry, store) = match (project_id, folder_id) {
        (Some(pid), _) => {
            let entry = get_workspace_entry(state, pid).await?;
            let store = open_project_store_for_write(state, &entry.root_path).await?;
            (entry, store)
        }
        (None, Some(fid)) => {
            let (e, s, _) = find_folder_across_workspaces(state, fid, true)
                .await?
                .into_write_result(format!("Folder '{fid}' not found"))?;
            (e, s)
        }
        (None, None) => return Err(Spec002ApiError::internal("Missing folder lookup key")),
    };
    if store.db().get_workspace_project().await?.is_none() {
        store
            .db()
            .upsert_workspace_project(&default_workspace_record(
                &entry.root_path,
                entry.updated_at_utc_ms,
                &entry.id,
            ))
            .await?;
    }
    let existing = store.db().list_linked_folders().await?;
    if let Some(fid) = folder_id
        && !existing.iter().any(|f| f.id == fid)
    {
        return Err(Spec002ApiError::not_found(format!(
            "Folder '{fid}' not found"
        )));
    }
    Ok((entry, store, existing))
}

async fn save_folder_in_store(
    identity: &crate::git_identity_cache::GitIdentityCache,
    store: &WorkspaceStore,
    existing: &[LinkedFolder],
    folder_id: String,
    input: LinkedFolderInput,
    init_git: Option<bool>,
    status_on_save: StatusCode,
) -> Result<Response, Spec002ApiError> {
    let confirm = input.confirm_git_init;
    let mut errors = Vec::new();
    let folder_opt =
        validate_folder_input(folder_id, input, existing, existing, None, &mut errors).await;
    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Folder validation failed",
            errors,
        ));
    }
    let Some(mut folder) = folder_opt else {
        return Err(Spec002ApiError::internal(
            "Folder validation produced no result",
        ));
    };
    if folder.is_git_repo != Some(true) && (init_git == Some(true) || confirm.is_some()) {
        refuse_unless_writable(&folder)?;
        if confirm != Some(true) {
            let preview = preview_folder(&folder.path).await?;
            return Ok((StatusCode::OK, Json(preview)).into_response());
        }
        init_folder(&mut folder, None).await?;
    }
    store.db().upsert_linked_folder(&folder).await?;
    // A linked Git folder is read again: its identity may differ from the global one.
    if folder.is_git_repo == Some(true) {
        identity.reread(Some(&folder.path)).await;
    }
    Ok((status_on_save, Json(folder)).into_response())
}

async fn list_project_folders(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<LinkedFolder>>, Spec002ApiError> {
    let entry = get_workspace_entry(&state, id).await?;
    let mut folders = match state.workspaces.lookup(&entry.root_path).await? {
        WorkspaceLookup::Open(store) => store
            .db()
            .get_workspace_project()
            .await?
            .map(|r| r.linked_folders),
        WorkspaceLookup::Unavailable(_)
        | WorkspaceLookup::Outdated(_)
        | WorkspaceLookup::Uninitialized(_) => None,
    }
    .unwrap_or_else(|| {
        default_workspace_record(&entry.root_path, entry.updated_at_utc_ms, &entry.id)
            .linked_folders
    });
    for folder in &mut folders {
        probe_existing_folder(folder, false).await;
    }
    Ok(Json(folders))
}

async fn create_project_folder(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateFolderRequest>,
) -> Result<Response, Spec002ApiError> {
    let (_, store, existing) = resolve_folder_write(&state, Some(id), None).await?;
    let fid = req
        .input
        .id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(generate_linked_folder_id);
    save_folder_in_store(
        &state.git_identity,
        &store,
        &existing,
        fid,
        req.input,
        req.init_git,
        StatusCode::CREATED,
    )
    .await
}

async fn update_folder(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<LinkedFolderInput>,
) -> Result<Response, Spec002ApiError> {
    let (_, store, existing) = resolve_folder_write(&state, None, Some(&id)).await?;
    save_folder_in_store(
        &state.git_identity,
        &store,
        &existing,
        id,
        input,
        None,
        StatusCode::OK,
    )
    .await
}

async fn update_project_folder(
    State(state): State<AppState>,
    AxumPath((pid, fid)): AxumPath<(String, String)>,
    Json(input): Json<LinkedFolderInput>,
) -> Result<Response, Spec002ApiError> {
    let (_, store, existing) = resolve_folder_write(&state, Some(pid), Some(&fid)).await?;
    save_folder_in_store(
        &state.git_identity,
        &store,
        &existing,
        fid,
        input,
        None,
        StatusCode::OK,
    )
    .await
}

async fn delete_folder(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let (_, store, _) = resolve_folder_write(&state, None, Some(&id)).await?;
    store.db().delete_linked_folder(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_project_folder(
    State(state): State<AppState>,
    AxumPath((pid, fid)): AxumPath<(String, String)>,
) -> Result<StatusCode, Spec002ApiError> {
    let (_, store, _) = resolve_folder_write(&state, Some(pid), Some(&fid)).await?;
    store.db().delete_linked_folder(&fid).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn find_folder_readonly(
    state: &AppState,
    folder_id: &str,
) -> Result<LinkedFolder, Spec002ApiError> {
    match find_folder_across_workspaces(state, folder_id, false).await? {
        WorkspaceSearch::Found((_, _, folder)) => Ok(folder),
        WorkspaceSearch::NotFound | WorkspaceSearch::Unavailable(_) => Err(
            Spec002ApiError::not_found(format!("Folder '{folder_id}' not found")),
        ),
    }
}

async fn list_folder_branches(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<String>>, Spec002ApiError> {
    Ok(Json(list_branches_readonly(
        &find_folder_readonly(&state, &id).await?.path,
    )))
}

async fn get_folder_preflight(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FolderPreflightReport>, Spec002ApiError> {
    Ok(Json(evaluate_folder_preflight(
        &probe_folder_preflight_facts_readonly(&find_folder_readonly(&state, &id).await?),
    )))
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

fn err_422(field: &str, code: &str, msg: impl Into<String>) -> Spec002ApiError {
    let message = msg.into();
    Spec002ApiError::unprocessable(message.clone(), vec![f_err(None, field, code, message)])
}

fn validate_spec_title(raw_title: &str, empty_msg: &str) -> Result<String, FieldValidationError> {
    let trimmed = raw_title.trim();
    if trimmed.is_empty() {
        return Err(f_err(None, "title", "required", empty_msg));
    }
    if let Err(mut err) = ensure_no_secret(&trimmed) {
        err.field = "title".to_owned();
        return Err(err);
    }
    Ok(trimmed.to_owned())
}

fn resolve_validated_spec_content(
    documents: Option<&[SpecDocument]>,
    markdown_body: Option<&str>,
) -> Result<(String, Vec<SpecDocument>), Vec<FieldValidationError>> {
    let mut errors = Vec::new();
    let docs = validate_spec_documents(documents, markdown_body).unwrap_or_else(|mut errs| {
        errors.append(&mut errs);
        Vec::new()
    });
    if documents.is_some()
        && let Some(body) = markdown_body
        && !body.is_empty()
        && let Err(mut secret_err) = ensure_no_secret(&body)
    {
        secret_err.field = "markdown_body".to_owned();
        errors.push(secret_err);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let effective_markdown = match markdown_body {
        Some(body) if !body.trim().is_empty() => body.to_owned(),
        Some(_) | None => docs
            .iter()
            .find(|d| d.path == DEFAULT_SPEC_DOC_PATH)
            .or_else(|| docs.first())
            .map_or_else(String::new, |d| d.content.clone()),
    };
    Ok((effective_markdown, docs))
}

fn version_docs_or_fallback(version: &ProjectSpecVersion) -> Vec<SpecDocument> {
    match &version.documents {
        Some(docs) if !docs.is_empty() => docs.clone(),
        Some(_) | None => vec![SpecDocument {
            path: DEFAULT_SPEC_DOC_PATH.to_owned(),
            content: version.markdown_body.clone(),
        }],
    }
}

async fn create_spec_in_project(
    state: &AppState,
    id: String,
    raw_title: String,
    status: ProjectSpecStatus,
    markdown_body: Option<String>,
    documents: Option<Vec<SpecDocument>>,
    author_label: Option<String>,
) -> Result<(StatusCode, Json<ProjectSpecDetail>), Spec002ApiError> {
    let entry = get_workspace_entry(state, id).await?;
    let mut errors = Vec::new();
    let trimmed_title =
        validate_spec_title(&raw_title, "Spec title is required").unwrap_or_else(|e| {
            errors.push(e);
            String::new()
        });
    let content = resolve_validated_spec_content(documents.as_deref(), markdown_body.as_deref())
        .unwrap_or_else(|mut errs| {
            errors.append(&mut errs);
            (String::new(), Vec::new())
        });
    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Project spec validation failed",
            errors,
        ));
    }
    let (effective_markdown, validated_docs) = content;

    let store = open_project_store_for_write(state, &entry.root_path).await?;
    let now = now_utc_ms();
    let spec_id = SpecId::generate();
    let summary = ProjectSpecSummary {
        id: spec_id.clone(),
        project_id: entry.id,
        title: trimmed_title,
        status,
        current_version: 1,
        updated_at_utc_ms: now,
    };
    let version1 = ProjectSpecVersion {
        id: generate_spec_version_id(),
        spec_id,
        version: 1,
        markdown_body: effective_markdown,
        author_label: normalize_author_label(author_label.as_deref()),
        created_at_utc_ms: now,
        documents: Some(validated_docs),
    };
    Ok((
        StatusCode::CREATED,
        Json(store.db().create_project_spec(&summary, &version1).await?),
    ))
}

async fn create_project_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CreateProjectSpecRequest>,
) -> Result<(StatusCode, Json<ProjectSpecDetail>), Spec002ApiError> {
    create_spec_in_project(
        &state,
        id,
        req.title,
        ProjectSpecStatus::Draft,
        Some(req.markdown_body),
        req.documents,
        req.author_label,
    )
    .await
}

async fn import_project_spec(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ImportProjectSpecRequest>,
) -> Result<(StatusCode, Json<ProjectSpecDetail>), Spec002ApiError> {
    create_spec_in_project(
        &state,
        id,
        req.title,
        req.status.unwrap_or(ProjectSpecStatus::Draft),
        req.markdown_body,
        req.documents,
        req.author_label,
    )
    .await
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
    let mut errors = Vec::new();
    let normalized_title = req.title.and_then(|raw| {
        validate_spec_title(&raw, "Spec title must not be empty")
            .map_err(|e| errors.push(e))
            .ok()
    });
    let new_content = (req.documents.is_some() || req.markdown_body.is_some())
        .then(|| {
            resolve_validated_spec_content(req.documents.as_deref(), req.markdown_body.as_deref())
                .map(|(body, docs)| {
                    (
                        body,
                        Some(docs),
                        normalize_author_label(req.author_label.as_deref()),
                    )
                })
                .map_err(|mut errs| errors.append(&mut errs))
                .ok()
        })
        .flatten();
    if !errors.is_empty() {
        return Err(Spec002ApiError::unprocessable(
            "Project spec validation failed",
            errors,
        ));
    }

    let (entry, _) = find_spec_across_workspaces(&state, &spec_id, true)
        .await?
        .into_write_result(format!("Spec '{spec_id}' not found"))?;
    let store = open_project_store_for_write(&state, &entry.root_path).await?;
    let detail = store
        .db()
        .update_project_spec(
            &spec_id,
            &entry.id,
            normalized_title,
            req.status,
            new_content,
            now_utc_ms(),
        )
        .await?
        .ok_or_else(|| Spec002ApiError::not_found(format!("Spec '{spec_id}' not found")))?;
    Ok(Json(detail))
}

async fn diff_spec_versions(
    State(state): State<AppState>,
    AxumPath((id, ver_a, ver_b)): AxumPath<(String, u32, u32)>,
) -> Result<Json<SpecVersionDiff>, Spec002ApiError> {
    let spec_id = SpecId::new(id);
    let WorkspaceSearch::Found((_, _, detail)) =
        find_spec_with_store(&state, &spec_id, false).await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Spec '{spec_id}' not found"
        )));
    };
    let find_ver = |v: u32| -> Result<&ProjectSpecVersion, Spec002ApiError> {
        detail
            .versions
            .iter()
            .find(|item| item.version == v)
            .ok_or_else(|| {
                Spec002ApiError::new(
                    StatusCode::NOT_FOUND,
                    format!("Spec '{spec_id}' version {v} not found"),
                    vec![f_err(
                        None,
                        "version",
                        "version_not_found",
                        format!("Version {v} does not exist for spec '{spec_id}'"),
                    )],
                )
            })
    };
    let (docs_a, docs_b) = (
        version_docs_or_fallback(find_ver(ver_a)?),
        version_docs_or_fallback(find_ver(ver_b)?),
    );
    Ok(Json(compute_spec_version_diff(
        ver_a, &docs_a, ver_b, &docs_b,
    )))
}

async fn get_spec_progress(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SpecProgressReport>, Spec002ApiError> {
    let spec_id = SpecId::new(id);
    let WorkspaceSearch::Found((_, store, detail)) =
        find_spec_with_store(&state, &spec_id, false).await?
    else {
        return Err(Spec002ApiError::not_found(format!(
            "Spec '{spec_id}' not found"
        )));
    };
    let sessions = store.db().list_sessions_for_spec(&spec_id).await?;
    Ok(Json(compute_spec_progress(
        &spec_id,
        detail.spec.current_version,
        &sessions,
        &BTreeMap::new(),
    )))
}

async fn resolve_copy_target_root(
    entry: &WorkspaceListEntry,
    store: &WorkspaceStore,
    folder_id: Option<&str>,
) -> Result<PathBuf, Spec002ApiError> {
    let Some(raw_fid) = folder_id else {
        return Ok(entry.root_path.clone());
    };
    let fid = raw_fid.trim();
    if fid.is_empty() {
        return Err(err_422(
            "folder_id",
            "invalid_folder_id",
            "Target folder ID must not be empty",
        ));
    }
    let folder = match store.db().get_linked_folder(fid).await? {
        Some(f) => Some(f),
        None if store.db().get_workspace_project().await?.is_none()
            && fid == format!("fld_root_{}", entry.id) =>
        {
            Some(default_root_folder(&entry.id, &entry.root_path))
        }
        None => None,
    };
    let Some(folder) = folder else {
        return Err(err_422(
            "folder_id",
            "folder_not_found",
            format!(
                "Linked folder '{fid}' does not belong to project '{}'",
                entry.id
            ),
        ));
    };
    match folder.access {
        FolderAccessMode::ReadOnly => {
            return Err(err_422(
                "folder_id",
                "folder_read_only",
                format!(
                    "Linked folder '{}' is ReadOnly and cannot be written to",
                    folder.label
                ),
            ));
        }
        FolderAccessMode::ReadWrite => {}
    }
    let inspection = inspect_folder_for_field(&folder.path, "folder_id")
        .await
        .map_err(|err| {
            Spec002ApiError::unprocessable("Target linked folder is unavailable on disk", vec![err])
        })?;
    if !inspection.is_writable_on_disk {
        return Err(err_422(
            "folder_id",
            "folder_not_writable",
            format!(
                "Target folder '{}' is not writable on disk",
                inspection.canonical_path.display()
            ),
        ));
    }
    Ok(inspection.canonical_path)
}

async fn copy_spec_to_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<CopySpecToProjectRequest>>,
) -> Result<Json<CopySpecToProjectResponse>, Spec002ApiError> {
    let spec_id = SpecId::new(id);
    let (entry, store, detail) = find_spec_with_store(&state, &spec_id, true)
        .await?
        .into_write_result(format!("Spec '{spec_id}' not found"))?;
    let req = body.map(|Json(r)| r);
    let target_version = req
        .as_ref()
        .and_then(|r| r.version)
        .unwrap_or(detail.spec.current_version);
    let folder_id = req.and_then(|r| r.folder_id);
    let Some(selected) = detail.versions.iter().find(|v| v.version == target_version) else {
        return Err(Spec002ApiError::new(
            StatusCode::NOT_FOUND,
            format!("Spec '{spec_id}' version {target_version} not found"),
            vec![f_err(
                None,
                "version",
                "version_not_found",
                format!("Version {target_version} does not exist for spec '{spec_id}'"),
            )],
        ));
    };
    let target_root = resolve_copy_target_root(&entry, &store, folder_id.as_deref()).await?;
    let docs = version_docs_or_fallback(selected);
    let (written_path, bytes_written) = atomic_write_spec_documents_to_folder(&target_root, &docs)
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                err_422(
                    folder_id.as_ref().map_or("root_path", |_| "folder_id"),
                    "folder_not_writable",
                    format!("Cannot write spec to '{}': {err}", target_root.display()),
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

    let mut agents = list_agents_for_scope(&state, project_id.as_ref()).await?;
    agents.retain(|a| query.include_archived || a.archived_at_utc_ms.is_none());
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

/// The runtime a save over the `stored` agent writes (an update, an import over its id, a
/// restore): a missing `asset_worker` block is kept, and another kind is refused with 422
/// `runtime.runtime_kind` / `agent_kind_fixed`.
pub(crate) fn locked_agent_runtime(
    stored: &AgentRuntimeConfig,
    asked: AgentRuntimeConfig,
) -> Result<AgentRuntimeConfig, Spec002ApiError> {
    let runtime = flow_engine::asset_worker::keep_asset_worker(stored, asked);
    flow_engine::asset_worker::immutable_agent_kind(stored, &runtime)
        .map_err(|err| agent_validation_error(vec![err]))?;
    Ok(runtime)
}

/// An agent as its history keeps it: its config file, or the profile when it has none.
fn agent_history_value(
    agent: &AgentProfile,
    registry: &dyn flow_contracts::HarnessRegistry,
) -> Result<serde_json::Value, serde_json::Error> {
    export_agent_config_file(agent, registry)
        .or_else(|| crate::agent_configs::export_custom_program_config_file(agent))
        .map_or_else(
            || serde_json::to_value(agent),
            |cfg| serde_json::to_value(&cfg),
        )
}

/// A global agent's original version with the definition version it really had: the stored
/// file's, else the shipped one (`version_to_write`). The profile export carries none, so a
/// restore of it would otherwise drop the version and offer an update to what it already is.
async fn with_global_definition_version(
    state: &AppState,
    id: &AgentId,
    original: Result<serde_json::Value, serde_json::Error>,
) -> Result<serde_json::Value, serde_json::Error> {
    let path = crate::agent_configs::agent_config_path(&state.data_dir, id);
    let stored = tokio::fs::read_to_string(&path).await.ok();
    let kind = crate::definition_updates::ShippedKind::Agents;
    let version = crate::definition_updates::version_to_write(
        kind,
        id.as_str(),
        None,
        stored.as_deref(),
        None,
    );
    original.map(|mut value| {
        if let (Some(version), Some(object)) = (version, value.as_object_mut()) {
            object.insert("definition_version".to_owned(), version.get().into());
        }
        value
    })
}

pub(crate) async fn save_agent(
    state: &AppState,
    entry_opt: Option<&WorkspaceListEntry>,
    mut profile: AgentProfile,
    is_update: bool,
    restored_from: Option<u32>,
    origin: Option<flow_contracts::VersionOrigin>,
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
    errors.extend(crate::definitions::profile_fallback_harness_errors(
        &profile.runtime,
        profile.ui_meta.as_ref(),
        state.harness_registry.as_ref(),
    ));
    errors.extend(flow_engine::agent_profile_rules::loop_guard_errors(
        profile.loop_guard.as_ref(),
    ));
    if !errors.is_empty() {
        return Err(agent_validation_error(errors));
    }
    profile.name = profile.name.trim().to_owned();
    profile.role = profile.role.trim().to_owned();
    profile.runtime = normalize_runtime_config(profile.runtime);
    let registry = state.harness_registry.as_ref();
    // An agent changed for the first time (shipped, or from a plugin) keeps how it was as its
    // original version.
    let history = agent_history_dir_for(&state.data_dir, entry_opt, &profile.id);
    let first_change = is_update && history_is_empty(&history);

    match entry_opt {
        Some(entry) => {
            let store = open_project_store_for_write(state, &entry.root_path).await?;
            let saved = if is_update {
                let before = if first_change {
                    store.db().get_agent(&profile.id, &entry.id).await?
                } else {
                    None
                };
                let saved = store.db().update_agent(&profile).await?.ok_or_else(|| {
                    Spec002ApiError::not_found(format!("Agent '{}' not found", profile.id))
                })?;
                if let Some(before) = before {
                    record_original(&history, agent_history_value(&before, registry)).await;
                }
                saved
            } else {
                store.db().create_agent(&profile).await?
            };
            let rev = record_version_with_origin(
                history,
                agent_history_value(&saved, registry),
                restored_from,
                None,
                origin,
            )
            .await;
            Ok((saved, rev))
        }
        None => {
            // The global save records the original baseline only after the write succeeds.
            let original_before = if first_change {
                match state.db.get_agent(&profile.id).await? {
                    Some(before) => {
                        let original = agent_history_value(&before, registry);
                        Some(with_global_definition_version(state, &profile.id, original).await)
                    }
                    None => None,
                }
            } else {
                None
            };
            persist_global_agent_profile_with_origin(
                &state.db,
                &state.data_dir,
                &profile,
                state.harness_registry.as_ref(),
                is_update,
                restored_from,
                origin,
                original_before,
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
    if let Some(hash) = req.avatar_cas_hash.as_deref() {
        check_avatar_blob(&state, target_entry.as_ref(), hash).await?;
    }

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
        loop_guard: req.loop_guard,
        archived_at_utc_ms: None,
        deleted_at_utc_ms: None,
    };

    let (created, rev) =
        save_agent(&state, target_entry.as_ref(), profile, false, None, None).await?;
    Ok((StatusCode::CREATED, etag_header(rev), Json(created)))
}

async fn get_agent(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<(HeaderMap, Json<AgentProfile>), Spec002ApiError> {
    let agent_id = AgentId::new(id);
    let not_found = || Spec002ApiError::not_found(format!("Agent '{agent_id}' not found"));
    let WorkspaceSearch::Found((entry_opt, agent)) =
        find_agent_location(&state, &agent_id, false).await?
    else {
        return Err(not_found());
    };
    let mut shown = vec![agent];
    crate::plugin_definitions::hide_inactive_agents(&state.data_dir, &mut shown).await;
    let agent = shown.pop().ok_or_else(not_found)?;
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
    if let Some(err) = wire_origin_error(req.origin.as_ref()) {
        return Err(Spec002ApiError::unprocessable(
            err.message.clone(),
            vec![err],
        ));
    }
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
    if let Some(hash) = (req.avatar_cas_hash.as_deref())
        .filter(|hash| existing.avatar_cas_hash.as_deref() != Some(*hash))
    {
        check_avatar_blob(&state, entry_opt.as_ref(), hash).await?;
    }
    let runtime = locked_agent_runtime(&existing.runtime, req.runtime)?;

    let existing_avatar_file = existing
        .ui_meta
        .as_ref()
        .and_then(|meta| meta.avatar_file.clone());
    let existing_commands =
        (existing.ui_meta.as_ref()).and_then(|m| m.coordinator_commands.clone());
    let ui_meta = match req.ui_meta {
        Some(mut next) => {
            next.avatar_file = existing_avatar_file;
            // The agent form sends no commands: left out keeps them, a list replaces them.
            if next.coordinator_commands.is_none() {
                next.coordinator_commands = existing_commands;
            }
            Some(next)
        }
        None => existing.ui_meta,
    };
    // An edit of a plugin's agent is the user's own copy (PLUGDEF-01).
    let ui_meta = ui_meta.map(|meta| AgentUiMetadata {
        source_plugin_id: None,
        ..meta
    });

    let updated_profile = AgentProfile {
        id: existing.id,
        project_id: existing.project_id,
        name: req.name,
        role: req.role,
        avatar_cas_hash: req.avatar_cas_hash,
        runtime,
        output_contract: req.output_contract,
        budgets: req.budgets,
        ui_meta,
        created_at_utc_ms: existing.created_at_utc_ms,
        updated_at_utc_ms: now_utc_ms().max(existing.created_at_utc_ms.saturating_add(1)),
        loop_guard: req.loop_guard.or(existing.loop_guard),
        archived_at_utc_ms: existing.archived_at_utc_ms,
        deleted_at_utc_ms: existing.deleted_at_utc_ms,
    };

    let (saved, new_rev) = save_agent(
        &state,
        entry_opt.as_ref(),
        updated_profile,
        true,
        None,
        req.origin,
    )
    .await?;
    Ok((etag_header(new_rev), Json(saved)).into_response())
}

/// A picture an agent names by its CAS address: only a project agent may name one, and only one
/// stored in its own project's workspace. A global agent's picture is part of its definition
/// (its picture file beside it), never a blob of some project. Anything else is a 422 on
/// `avatar_cas_hash`.
async fn check_avatar_blob(
    state: &AppState,
    entry_opt: Option<&WorkspaceListEntry>,
    hash: &str,
) -> Result<(), Spec002ApiError> {
    use flow_contracts::AssetStore as _;
    let refused = |code: &str, message: &str| {
        Spec002ApiError::unprocessable(
            message.to_owned(),
            vec![FieldValidationError {
                field: "avatar_cas_hash".to_owned(),
                code: code.to_owned(),
                message: message.to_owned(),
            }],
        )
    };
    let Some(entry) = entry_opt else {
        let message = "A global agent keeps its picture beside its definition: upload it as the agent's picture file instead.";
        return Err(refused("avatar_global_agent", message));
    };
    let store = open_project_store_for_write(state, &entry.root_path).await?;
    let hash = flow_contracts::Blake3Hash::new(hash);
    if store.asset_store().blob_path(&hash).is_ok() {
        return Ok(());
    }
    let message = "Upload the picture to this project first: it holds no picture at this address.";
    Err(refused("avatar_not_stored", message))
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

/// Drops every plugin's grant answers for the project `id`, kept on the install records only.
/// Best effort: a registry that cannot be read keeps no project from being removed or added.
fn drop_grant_answers(state: &AppState, id: &ProjectId) {
    let store = crate::library_db::LibraryConfigStore::new(&state.data_dir);
    if let Err(e) = store.drop_project_grants(id) {
        tracing::warn!(project = %id, error = %e, "the project's plugin grant answers were not dropped");
    }
}
