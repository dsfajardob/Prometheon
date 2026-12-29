//! Project spec routes (`/api/projects/{id}/specs*`, `/api/specs/{id}*`).

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use axum::{
    Json,
    extract::{Path as AxumPath, Query, State},
    http::StatusCode,
};
use flow_contracts::{
    CopySpecToProjectRequest, CopySpecToProjectResponse, CreateProjectSpecRequest,
    FieldValidationError, FolderAccessMode, ImportProjectSpecRequest, ProjectId, ProjectSpecDetail,
    ProjectSpecStatus, ProjectSpecSummary, ProjectSpecVersion, SpecDocument, SpecId,
    SpecProgressReport, SpecVersionDiff, UpdateProjectSpecRequest, generate_spec_version_id,
    now_utc_ms,
};
use flow_engine::{
    DEFAULT_SPEC_DOC_PATH, compute_spec_progress, compute_spec_version_diff,
    validate_spec_documents,
};

use crate::{
    definitions::ensure_no_secret,
    error::Spec002ApiError,
    folder_probe::{atomic_write_spec_documents_to_folder, inspect_folder_for_field},
    projects_db::WorkspaceListEntry,
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceSearch, WorkspaceStore, WorkspaceUnavailable},
};

use super::{
    ListSpecsQuery, default_root_folder, f_err, get_workspace_entry, open_project_store_for_write,
};

fn normalize_author_label(raw: Option<&str>) -> String {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("user")
        .to_owned()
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

pub(super) async fn find_spec_across_workspaces(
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

pub(super) async fn list_project_specs(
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
        "title".clone_into(&mut err.field);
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
        "markdown_body".clone_into(&mut secret_err.field);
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

pub(super) async fn create_project_spec(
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

pub(super) async fn import_project_spec(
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

pub(super) async fn get_spec(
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

pub(super) async fn update_spec(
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

pub(super) async fn diff_spec_versions(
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

pub(super) async fn get_spec_progress(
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

pub(super) async fn copy_spec_to_project(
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
