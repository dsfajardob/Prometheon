//! Project lifecycle routes (`/api/projects`, `/api/projects/{id}`, `/api/projects/{id}/forget`).

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
};
use flow_contracts::{
    Actor, CreateProjectRequest, DEFAULT_CORE_INSTRUCTION, EventStore, FieldValidationError,
    FlowSettings, FolderAccessMode, LinkedFolder, LinkedFolderInput, NewEvent, Project, ProjectId,
    ProjectSettings, SessionEvent, UpdateProjectRequest, generate_linked_folder_id, now_utc_ms,
};
use flow_engine::{validate_asset_output_subdir, validate_project_settings};

use crate::{
    definitions::ensure_no_secret,
    error::{DaemonError, Spec002ApiError},
    folder_probe::{
        AutoGitInitOutcome, FolderInspection, detect_git_branch, detect_git_repo_readonly,
        ensure_initial_commit_if_unborn, init_empty_git_repo, inspect_folder,
        probe_existing_folder,
    },
    projects_db::{WorkspaceListEntry, WorkspaceProjectRecord},
    routes::AppState,
    stored_files::prepare_project_settings_file,
    workspace_stores::{WorkspaceLookup, WorkspaceStore, validate_workspace_dir},
};

use super::{
    ListSpecsQuery, build_project_from_parts, default_workspace_record, folders,
    open_project_store_for_write,
};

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

async fn refresh_project_folders_live(project: &mut Project) {
    for folder in &mut project.linked_folders {
        probe_existing_folder(folder, true).await;
    }
}

async fn refresh_project_folders_readonly(project: &mut Project) {
    for folder in &mut project.linked_folders {
        probe_existing_folder(folder, false).await;
    }
}

/// The projects; an archived one only with `include_archived=true`.
pub(super) async fn list_projects(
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

fn default_primary_linked_folder(inspection: &FolderInspection) -> LinkedFolder {
    LinkedFolder {
        id: generate_linked_folder_id(),
        path: inspection.canonical_path.clone(),
        label: "Project Root".to_owned(),
        is_primary_output: true,
        access: FolderAccessMode::ReadWrite,
        is_writable_on_disk: inspection.is_writable_on_disk,
        git_branch: inspection.git_branch.clone(),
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

/// Reconciles a pre-existing workspace store's primary linked folder when the folder was moved
/// or copied to a new canonical root path so it is not stuck pointing at a stale/missing path.
async fn reconcile_primary_folder_path(
    stored: &mut WorkspaceProjectRecord,
    inspection: &FolderInspection,
    now: i64,
) -> bool {
    for folder in &stored.linked_folders {
        if folder.path == inspection.canonical_path {
            return false;
        }
        if tokio::fs::canonicalize(&folder.path).await.ok().as_deref()
            == Some(inspection.canonical_path.as_path())
        {
            return false;
        }
    }

    let primary = if let Some(primary) = stored
        .linked_folders
        .iter_mut()
        .find(|f| f.is_primary_output)
    {
        Some(primary)
    } else if stored.linked_folders.len() == 1 {
        stored.linked_folders.first_mut()
    } else {
        None
    };

    if let Some(primary) = primary {
        primary.path.clone_from(&inspection.canonical_path);
        primary.is_writable_on_disk = inspection.is_writable_on_disk;
        primary.git_branch.clone_from(&inspection.git_branch);
        stored.updated_at_utc_ms = now;
        true
    } else if stored.linked_folders.is_empty() {
        stored
            .linked_folders
            .push(default_primary_linked_folder(inspection));
        stored.updated_at_utc_ms = now;
        true
    } else {
        false
    }
}

/// Also the last step of copying an example (`crate::examples`).
pub(crate) async fn create_project(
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

    let Some(mut inspection) = inspected else {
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
    let entry = if let Some(entry) = &readded {
        // Answers written while it was removed (a grant answered as it was being removed,
        // or a project forgotten by retention) are not carried back: the user is asked again.
        drop_grant_answers(&state, &entry.id);
        entry.clone()
    } else {
        let entry = WorkspaceListEntry {
            id: ProjectId::generate(),
            name: trimmed_name.to_owned(),
            root_path: root.clone(),
            created_at_utc_ms: now,
            updated_at_utc_ms: now,
        };
        state.db.create_workspace(&entry).await?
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

    if req.init_git == Some(true) {
        let identity_env = state.workspaces.identity_env();
        let outcome = if detect_git_repo_readonly(&inspection.canonical_path) {
            ensure_initial_commit_if_unborn(&inspection.canonical_path, identity_env).await
        } else {
            init_empty_git_repo(&inspection.canonical_path, identity_env).await
        };
        if matches!(
            outcome,
            AutoGitInitOutcome::Initialized | AutoGitInitOutcome::SeededUnbornHead
        ) {
            inspection.git_branch = detect_git_branch(&inspection.canonical_path).await;
        }
    }

    let record = match store.db().get_workspace_project().await {
        Ok(Some(mut stored)) => {
            if reconcile_primary_folder_path(&mut stored, &inspection, now).await
                && let Err(err) = store.db().upsert_workspace_project(&stored).await
            {
                drop(store);
                state.workspaces.evict(&entry.root_path).await;
                undo(&state).await;
                return Err(err.into());
            }
            stored
        }
        Ok(None) => {
            let record = WorkspaceProjectRecord {
                description: req.description,
                asset_output_subdir,
                core_instruction: DEFAULT_CORE_INSTRUCTION.to_owned(),
                linked_folders: vec![default_primary_linked_folder(&inspection)],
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

pub(super) async fn get_project(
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

/// Validates and applies scalar project fields (`name`, `description`, `asset_output_subdir`,
/// `core_instruction`, `settings`) onto `project`, returning whether `settings` was updated.
fn apply_project_scalar_updates(
    project: &mut Project,
    req: &mut UpdateProjectRequest,
    state: &AppState,
    errors: &mut Vec<FieldValidationError>,
) -> bool {
    if let Some(raw_name) = req.name.take() {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            errors.push(FieldValidationError {
                field: "name".to_owned(),
                code: "required".to_owned(),
                message: "Project name must not be empty".to_owned(),
            });
        } else {
            trimmed.clone_into(&mut project.name);
        }
    }

    if let Some(description) = req.description.take() {
        project.description = description;
    }

    if let Some(raw_subdir) = req.asset_output_subdir.take() {
        match validate_asset_output_subdir(&raw_subdir) {
            Ok(valid) => project.asset_output_subdir = valid,
            Err(err) => errors.push(err),
        }
    }

    if let Some(core_instruction) = req.core_instruction.take() {
        project.core_instruction = core_instruction;
    }

    let Some(settings) = req.settings.take() else {
        return false;
    };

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
    true
}

/// Validates a full replacement list of `linked_folders`, returning the validated folders and any
/// new primary root path when all entries pass validation.
async fn validate_replacement_folders(
    folder_inputs: Vec<LinkedFolderInput>,
    prev_folders: &[LinkedFolder],
    errors: &mut Vec<FieldValidationError>,
) -> Option<(Vec<LinkedFolder>, Option<PathBuf>)> {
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
        if let Some(folder) = folders::validate_folder_input(
            folder_id,
            input,
            &[],
            prev_folders,
            Some(&prefix),
            errors,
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
        for (idx, folder) in validated_folders.iter().enumerate() {
            if !seen_labels.insert(folder.label.to_ascii_lowercase()) {
                errors.push(FieldValidationError {
                    field: format!("linked_folders.{idx}.label"),
                    code: "duplicate_label".to_owned(),
                    message: format!("Folder label '{}' is already in use", folder.label),
                });
            }
        }
    }

    errors
        .is_empty()
        .then_some((validated_folders, new_primary_root))
}

/// Persists the updated project settings file (when changed), global workspace index row, and
/// workspace project record under the caller's settings file lock, restoring the settings file if
/// any store write fails.
async fn persist_project_update(
    state: &AppState,
    store: &WorkspaceStore,
    project_id: &ProjectId,
    entry: &WorkspaceListEntry,
    record: &WorkspaceProjectRecord,
    settings_updated: bool,
) -> Result<WorkspaceListEntry, Spec002ApiError> {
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
        let Some(updated_entry) = state.db.update_workspace(entry).await? else {
            return Err(Spec002ApiError::not_found(format!(
                "Project '{project_id}' not found"
            )));
        };
        store.db().upsert_workspace_project(record).await?;
        Ok(updated_entry)
    }
    .await;
    match stored {
        Ok(updated_entry) => Ok(updated_entry),
        Err(err) => {
            if let Some(write) = &settings_write {
                write.restore().await;
            }
            Err(err)
        }
    }
}

async fn notify_active_sessions_of_instruction_change(
    store: &WorkspaceStore,
    project_id: &ProjectId,
    now: i64,
) -> Result<(), Spec002ApiError> {
    let active_sessions = store
        .db()
        .record_instruction_updated_for_active_sessions(project_id, now)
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
    Ok(())
}

pub(super) async fn update_project(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(mut req): Json<UpdateProjectRequest>,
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

    let settings_updated =
        apply_project_scalar_updates(&mut project, &mut req, &state, &mut errors);

    let folders_replaced = req.linked_folders.is_some();
    if let Some(folder_inputs) = req.linked_folders.take()
        && let Some((validated_folders, new_primary_root)) =
            validate_replacement_folders(folder_inputs, &project.linked_folders, &mut errors).await
    {
        if let Some(root_path) = new_primary_root {
            project.root_path = root_path;
        }
        project.linked_folders = validated_folders;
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
    let updated_entry = persist_project_update(
        &state,
        &store,
        &project_id,
        &entry,
        &record,
        settings_updated,
    )
    .await?;
    drop(new_root_settings_file);
    drop(settings_file);

    if core_instruction_sent && record.core_instruction != previous_core_instruction {
        notify_active_sessions_of_instruction_change(&store, &updated_entry.id, now).await?;
    }

    Ok(Json(build_project_from_parts(updated_entry, record, true)))
}

/// Removes a project (Recently Deleted); the body may choose undelivered branches of the
/// delete preview for its purge (`SoftDeleteRequest`).
pub(super) async fn delete_project(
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
pub(super) async fn forget_project(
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

/// Drops every plugin's grant answers for the project `id`, kept on the install records only.
/// Best effort: a registry that cannot be read keeps no project from being removed or added.
fn drop_grant_answers(state: &AppState, id: &ProjectId) {
    let store = crate::library_db::LibraryConfigStore::new(&state.data_dir);
    if let Err(e) = store.drop_project_grants(id) {
        tracing::warn!(project = %id, error = %e, "the project's plugin grant answers were not dropped");
    }
}
