//! SPEC-002 REST routes for projects, linked folders, project specs, flow definitions/bindings,
//! and agent profiles (nested under `/api`).

mod agents;
mod flows;
mod folders;
mod projects;
mod specs;

use std::{path::Path, sync::Arc};

use axum::{
    Router,
    routing::{get, post, put},
};
use flow_contracts::{
    DEFAULT_CORE_INSTRUCTION, FieldValidationError, FolderAccessMode, LinkedFolder, Project,
    ProjectId,
};
use serde::Deserialize;

use crate::{
    error::Spec002ApiError,
    projects_db::{WorkspaceListEntry, WorkspaceProjectRecord},
    routes::AppState,
    workspace_stores::{WorkspaceStore, workspace_open_error},
};

pub(crate) use agents::{
    agent_validation_error, find_agent_location, list_agents_for_scope, locked_agent_runtime,
    save_agent,
};
pub(crate) use folders::{find_folder_across_workspaces, resolve_folder_write};
pub(crate) use projects::create_project;

#[derive(Debug, Deserialize)]
pub(super) struct ListSpecsQuery {
    #[serde(default)]
    pub(super) include_archived: bool,
}

/// Builds the sub-router containing all SPEC-002 REST endpoints (nested under `/api`).
pub fn spec002_router() -> Router<AppState> {
    Router::new()
        .merge(crate::context_files::context_files_router())
        .route(
            "/projects",
            get(projects::list_projects).post(create_project),
        )
        .route(
            "/projects/{id}",
            get(projects::get_project)
                .patch(projects::update_project)
                .delete(projects::delete_project),
        )
        .route("/projects/{id}/forget", post(projects::forget_project))
        .route(
            "/projects/{id}/folders",
            get(folders::list_project_folders).post(folders::create_project_folder),
        )
        .route(
            "/projects/{id}/folders/{folder_id}",
            put(folders::update_project_folder).delete(folders::delete_project_folder),
        )
        .route(
            "/folders/{id}",
            put(folders::update_folder).delete(folders::delete_folder),
        )
        .route("/folders/{id}/branches", get(folders::list_folder_branches))
        .route(
            "/folders/{id}/preflight",
            get(folders::get_folder_preflight),
        )
        .route(
            "/projects/{id}/specs",
            get(specs::list_project_specs).post(specs::create_project_spec),
        )
        .route(
            "/projects/{id}/specs/import",
            post(specs::import_project_spec),
        )
        .route(
            "/specs/{id}",
            get(specs::get_spec).patch(specs::update_spec),
        )
        .route(
            "/specs/{id}/versions/{a}/diff/{b}",
            get(specs::diff_spec_versions),
        )
        .route("/specs/{id}/progress", get(specs::get_spec_progress))
        .route(
            "/specs/{id}/copy-to-project",
            post(specs::copy_spec_to_project),
        )
        .route("/flow-templates", get(flows::list_flow_templates))
        .route("/projects/{id}/flows", get(flows::list_project_flows))
        .route(
            "/projects/{id}/flows/{flow_id}",
            put(flows::update_project_flow_binding),
        )
        .route(
            "/projects/{id}/flows/{flow_id}/runs",
            post(flows::run_project_flow),
        )
        .route(
            "/agents",
            get(agents::list_agents).post(agents::create_agent),
        )
        .route(
            "/agents/{id}",
            get(agents::get_agent)
                .put(agents::update_agent)
                .delete(agents::delete_agent),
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

pub(super) fn default_root_folder(project_id: &ProjectId, root_path: &Path) -> LinkedFolder {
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

pub(super) fn opt_trimmed(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

pub(super) fn f_err(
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

pub(super) async fn get_workspace_entry(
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
