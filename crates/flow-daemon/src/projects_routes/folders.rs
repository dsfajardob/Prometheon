//! Linked folder routes (`/api/projects/{id}/folders`, `/api/folders/{id}`, branches, preflight).

use std::sync::Arc;

use axum::{
    Json,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use flow_contracts::{
    APP_BRANCH_PREFIX, FieldValidationError, FolderAccessMode, FolderAssetRules,
    FolderPreflightReport, LinkedFolder, LinkedFolderInput, generate_linked_folder_id,
};
use flow_engine::{
    asset_paths::validate_folder_asset_rules, evaluate_folder_preflight,
    validate_ignored_files_to_copy,
};
use serde::Deserialize;

use crate::{
    definitions::ensure_no_secret,
    error::Spec002ApiError,
    folder_probe::{
        derive_folder_link_status, detect_git_repo_readonly, inspect_folder_for_field,
        list_branches_readonly, probe_existing_folder, probe_folder_preflight_facts_readonly,
    },
    git_init_routes::{init_folder, preview_folder, refuse_unless_writable},
    projects_db::WorkspaceListEntry,
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceSearch, WorkspaceStore},
};

use super::{
    default_workspace_record, f_err, get_workspace_entry, open_project_store_for_write, opt_trimmed,
};

#[derive(Debug, Deserialize)]
pub(super) struct CreateFolderRequest {
    #[serde(flatten)]
    input: LinkedFolderInput,
    #[serde(default)]
    init_git: Option<bool>,
}

/// The asset rules stored for the folder `folder_id`: what a save that leaves them out keeps.
fn stored_asset_rules(stored: &[LinkedFolder], folder_id: &str) -> Option<FolderAssetRules> {
    let folder = stored.iter().find(|f| f.id == folder_id)?;
    folder.asset_rules.clone()
}

/// Validates folder secrets, asset rules, label uniqueness, and primary-output invariants,
/// returning the trimmed folder label.
fn validate_folder_metadata_rules(
    folder_id: &str,
    input: &LinkedFolderInput,
    existing: &[LinkedFolder],
    prefix: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) -> String {
    if let Err(e) = ensure_no_secret(input) {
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
    label
}

fn validate_folder_ignored_files(
    paths: Option<Vec<String>>,
    prefix: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) -> Option<Vec<String>> {
    paths.and_then(|paths| match validate_ignored_files_to_copy(&paths) {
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
    })
}

fn validate_folder_junit_path(
    raw: Option<String>,
    prefix: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) -> Option<String> {
    let junit_report_path = opt_trimmed(raw);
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
        if let Err(err) = ensure_no_secret(p) {
            errors.push(f_err(
                prefix,
                "junit_report_path",
                "secret_detected",
                err.message,
            ));
        }
    }
    junit_report_path
}

struct ValidatedPreviewFields {
    preview_command: Option<String>,
    preview_path: Option<String>,
    proposed_preview_command: Option<String>,
    read_at: Option<i64>,
    warned_at: Option<i64>,
}

fn validate_folder_preview_fields(
    folder_id: &str,
    input: &mut LinkedFolderInput,
    prev_folders: &[LinkedFolder],
    prefix: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) -> ValidatedPreviewFields {
    let pc = opt_trimmed(input.preview_command.take());
    let pp = opt_trimmed(input.preview_path.take());
    let ppc = opt_trimmed(input.proposed_preview_command.take());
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
    let read_at = pc.as_ref().and_then(|_| {
        input
            .preview_command_read_at_utc_ms
            .or_else(|| same.and_then(|f| f.preview_command_read_at_utc_ms))
    });
    let warned_at = same.and_then(|f| f.preview_first_start_warned_at_utc_ms);
    ValidatedPreviewFields {
        preview_command: pc,
        preview_path: pp,
        proposed_preview_command: ppc,
        read_at,
        warned_at,
    }
}

/// `prev_folders`: the folders stored before this save; the folder's stored asset rules are
/// kept when `input` leaves them out.
pub(super) async fn validate_folder_input(
    folder_id: String,
    mut input: LinkedFolderInput,
    existing: &[LinkedFolder],
    prev_folders: &[LinkedFolder],
    prefix: Option<&str>,
    errors: &mut Vec<FieldValidationError>,
) -> Option<LinkedFolder> {
    let label = validate_folder_metadata_rules(&folder_id, &input, existing, prefix, errors);
    let asset_rules = input
        .asset_rules
        .take()
        .or_else(|| stored_asset_rules(prev_folders, &folder_id));
    let ignored_files_to_copy =
        validate_folder_ignored_files(input.ignored_files_to_copy.take(), prefix, errors);
    let junit_report_path =
        validate_folder_junit_path(input.junit_report_path.take(), prefix, errors);
    let preview =
        validate_folder_preview_fields(&folder_id, &mut input, prev_folders, prefix, errors);
    let check_command = opt_trimmed(input.check_command.take());
    // The rules a README's offered test command meets too (`readme_test_command`); its secrets
    // are refused with the whole folder's above.
    let problem =
        (check_command.as_deref()).and_then(flow_engine::readme_check::check_command_problem);
    if let Some(problem) = problem {
        errors.push(f_err(
            prefix,
            "check_command",
            problem.code(),
            problem.message(),
        ));
    }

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
        check_command,
        junit_report_path,
        preview_command: preview.preview_command,
        preview_path: preview.preview_path,
        proposed_preview_command: preview.proposed_preview_command,
        preview_command_read_at_utc_ms: preview.read_at,
        preview_first_start_warned_at_utc_ms: preview.warned_at,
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

pub(super) async fn list_project_folders(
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

pub(super) async fn create_project_folder(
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

pub(super) async fn update_folder(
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

pub(super) async fn update_project_folder(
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

pub(super) async fn delete_folder(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let (_, store, _) = resolve_folder_write(&state, None, Some(&id)).await?;
    store.db().delete_linked_folder(&id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(super) async fn delete_project_folder(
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

pub(super) async fn list_folder_branches(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<String>>, Spec002ApiError> {
    let branches = list_branches_readonly(&find_folder_readonly(&state, &id).await?.path)
        .into_iter()
        .filter(|b| !b.starts_with(APP_BRANCH_PREFIX))
        .collect();
    Ok(Json(branches))
}

pub(super) async fn get_folder_preflight(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<FolderPreflightReport>, Spec002ApiError> {
    Ok(Json(evaluate_folder_preflight(
        &probe_folder_preflight_facts_readonly(&find_folder_readonly(&state, &id).await?),
    )))
}
