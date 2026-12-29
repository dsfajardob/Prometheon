//! A project's context files (EPC-010 FTR-FILES): their store rows, the text read from them, the
//! routes, and the `open_context` tool. The bytes live in the workspace
//! (`WorkspacePaths::context_files_dir`) and the text in the workspace store, never in the data
//! directory (HC8). Removing a project from the list removes none of them.

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, Query, State},
    http::StatusCode,
    routing::{get, patch},
};
use flow_contracts::{
    ContextFileId, ContextFileListResponse, ContextFileRecord, ContextFileSource, ContextFileType,
    ContextTextExtractor, ContractError, ContractResult, FieldValidationError, OpenContextToolArgs,
    ProjectId, ProjectSettings, SessionId, UpdateContextFileRequest, generate_prefixed_ulid,
    now_utc_ms,
};
use flow_engine::context_files::{
    CONTEXT_FILE_MAX_BYTES, PINNED_TEXT_MAX_BYTES, check_context_upload, check_pinned_budget,
    context_specs,
};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sqlx::{Row, SqlitePool, sqlite::SqliteRow};

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    workspace_stores::{WorkspaceLookup, WorkspaceStore},
};

/// The most text `open_context` answers at once.
const OPEN_CONTEXT_MAX_BYTES: usize = 200 * 1024;
const COLS: &str = "id, filename, file_type, source_json, size_bytes, text_size, extraction_error, \
                    pinned, created_at_utc_ms, updated_at_utc_ms";

pub fn context_files_router() -> Router<AppState> {
    let body = usize::try_from(CONTEXT_FILE_MAX_BYTES)
        .unwrap_or(usize::MAX)
        .saturating_add(64 * 1024);
    Router::new()
        .route(
            "/projects/{id}/context-files",
            get(list_files)
                .post(upload_file)
                .layer(DefaultBodyLimit::max(body)),
        )
        .route(
            "/context-files/{id}",
            patch(update_file).delete(delete_file),
        )
}

/// Reads the text of the accepted types: UTF-8 for text-like files, our own bounded reader for
/// PDFs.
pub struct ContextTextReader;

impl ContextTextExtractor for ContextTextReader {
    fn extract(&self, file_type: ContextFileType, bytes: &[u8]) -> ContractResult<String> {
        match file_type {
            ContextFileType::Pdf => {
                extract_pdf_text(bytes, PDF_LIMITS).map_err(ContractError::InvalidInput)
            }
            ContextFileType::Markdown
            | ContextFileType::Text
            | ContextFileType::Code
            | ContextFileType::Csv
            | ContextFileType::Json => {
                let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
                String::from_utf8(bytes.to_vec())
                    .map_err(|_| ContractError::InvalidInput("the file is not UTF-8 text".into()))
            }
        }
    }
}

fn word<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn to_record(row: &SqliteRow, project_id: &ProjectId) -> Option<ContextFileRecord> {
    let num = |col: &str| u64::try_from(row.try_get::<i64, _>(col).ok()?).ok();
    Some(ContextFileRecord {
        id: ContextFileId(row.try_get("id").ok()?),
        project_id: project_id.clone(),
        filename: row.try_get("filename").ok()?,
        file_type: serde_json::from_value(serde_json::Value::String(
            row.try_get("file_type").ok()?,
        ))
        .ok()?,
        source: serde_json::from_str(&row.try_get::<String, _>("source_json").ok()?).ok()?,
        size_bytes: num("size_bytes")?,
        text_bytes: num("text_size")?,
        pinned: row.try_get::<i64, _>("pinned").ok()? != 0,
        extraction_error: row.try_get("extraction_error").ok()?,
        created_at_utc_ms: row.try_get("created_at_utc_ms").ok()?,
        updated_at_utc_ms: row.try_get("updated_at_utc_ms").ok()?,
    })
}

/// Every context file of the store, by name.
pub async fn list_context_files<'e, E: sqlx::SqliteExecutor<'e>>(
    exec: E,
    project_id: &ProjectId,
) -> Result<Vec<ContextFileRecord>, DaemonError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM context_files ORDER BY filename"
    )))
    .fetch_all(exec)
    .await?;
    Ok(rows
        .iter()
        .filter_map(|r| to_record(r, project_id))
        .collect())
}

/// The pinned files as `(file name, text)`, by name: what opens a worker's main prompt.
pub async fn pinned_context_texts(pool: &SqlitePool) -> Result<Vec<(String, String)>, DaemonError> {
    let rows = sqlx::query(
        "SELECT filename, text_body FROM context_files WHERE pinned = 1 ORDER BY filename",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .iter()
        .filter_map(|r| Some((r.try_get("filename").ok()?, r.try_get("text_body").ok()?)))
        .collect())
}

fn invalid(field: &str, message: impl Into<String>) -> Spec002ApiError {
    let message = message.into();
    let fields = vec![FieldValidationError {
        field: field.into(),
        code: "invalid".into(),
        message: message.clone(),
    }];
    Spec002ApiError::unprocessable(message, fields)
}

fn contract_err(field: &str, err: ContractError) -> Spec002ApiError {
    if let ContractError::InvalidInput(msg) = err {
        invalid(field, msg)
    } else {
        Spec002ApiError::internal(err.to_string())
    }
}

async fn project_root(state: &AppState, id: &ProjectId) -> Result<PathBuf, Spec002ApiError> {
    match state.db.get_workspace(id).await? {
        Some(entry) => Ok(entry.root_path),
        None => Err(Spec002ApiError::not_found(format!(
            "Project '{id}' not found"
        ))),
    }
}

async fn include_specs(store: &WorkspaceStore) -> bool {
    let settings = store
        .db()
        .get_workspace_project()
        .await
        .ok()
        .flatten()
        .and_then(|r| r.settings);
    settings
        .as_ref()
        .is_none_or(ProjectSettings::includes_specs_as_context)
}

async fn list_files(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ContextFileListResponse>, Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let root = project_root(&state, &project_id).await?;
    let (files, include) = match state.workspaces.lookup(&root).await? {
        WorkspaceLookup::Open(store) => (
            list_context_files(store.db().pool(), &project_id).await?,
            include_specs(&store).await,
        ),
        WorkspaceLookup::Uninitialized(_) => (Vec::new(), true),
        WorkspaceLookup::Outdated(_) | WorkspaceLookup::Unavailable(_) => {
            return Err(Spec002ApiError::conflict(
                "The project's folder cannot be read now",
                Vec::new(),
            ));
        }
    };
    let pinned_text_bytes = files
        .iter()
        .filter(|f| f.pinned)
        .map(|f| f.text_bytes)
        .sum();
    Ok(Json(ContextFileListResponse {
        files,
        pinned_text_bytes,
        pinned_text_cap_bytes: PINNED_TEXT_MAX_BYTES,
        include_specs_as_context: include,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UploadQuery {
    filename: String,
    #[serde(default)]
    pinned: Option<bool>,
    #[serde(default)]
    session_id: Option<String>,
}

/// The most text kept of one file: `open_context` answers 200 KB and pins hold 200 KB in all, and
/// a scan over more would hold a worker for long (FILES review 1).
const TEXT_KEEP_MAX_BYTES: usize = 1024 * 1024;

/// A file's text as it is kept: read by its type, without NUL (it cannot be passed to a CLI), at
/// most [`TEXT_KEEP_MAX_BYTES`], then scanned for a key. Blocking: called off the async workers.
fn read_text(
    file_type: ContextFileType,
    bytes: &[u8],
    filename: &str,
) -> Result<(String, Option<String>), FieldValidationError> {
    let (mut text, mut why) = match ContextTextReader.extract(file_type, bytes) {
        Ok(text) => (text, None),
        Err(ContractError::InvalidInput(why)) => (String::new(), Some(why)),
        Err(other) => (String::new(), Some(other.to_string())),
    };
    text.retain(|c| c != '\0');
    if text.len() > TEXT_KEEP_MAX_BYTES {
        let end = (0..=TEXT_KEEP_MAX_BYTES)
            .rev()
            .find(|i| text.is_char_boundary(*i))
            .unwrap_or(0);
        text.truncate(end);
        why = why.or_else(|| Some("Only the first 1 MB of text is kept".to_owned()));
    }
    // The text goes straight into prompts: no credential is kept or passed on (HC2).
    crate::secret_scan::ensure_no_secret(&text)
        .map_err(|found| secret_in("file", filename, found))?;
    Ok((text, why))
}

fn secret_in(field: &str, filename: &str, mut found: FieldValidationError) -> FieldValidationError {
    field.clone_into(&mut found.field);
    found.message = format!(
        "`{filename}` holds what looks like a secret: {}",
        found.message
    );
    found
}

fn refused(found: FieldValidationError) -> Spec002ApiError {
    Spec002ApiError::unprocessable(found.message.clone(), vec![found])
}

/// A file name is shown in prompts and to `open_context`: it may not hold a key either.
fn check_name(name: &str) -> Result<(), Spec002ApiError> {
    crate::secret_scan::ensure_no_secret(&name)
        .map_err(|found| refused(secret_in("filename", name, found)))
}

fn io_err(err: &std::io::Error) -> Spec002ApiError {
    Spec002ApiError::internal(err.to_string())
}

/// The context folder, made when `create` and missing, refusing a link at `.prometheon`,
/// `documents`, `context` or at the file `name` itself: a write never leaves the folder (FILES
/// review 3).
async fn context_dir(
    store: &WorkspaceStore,
    name: &str,
    create: bool,
) -> Result<PathBuf, Spec002ApiError> {
    let paths = store.paths();
    let dir = paths.context_files_dir();
    let refuse = |at: &Path| {
        Spec002ApiError::conflict(
            format!(
                "`{}` is a link or not a folder; context files are not written through it",
                at.display()
            ),
            Vec::new(),
        )
    };
    for step in [paths.root.clone(), paths.documents.clone(), dir.clone()] {
        match tokio::fs::symlink_metadata(&step).await {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(refuse(&step));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                match tokio::fs::create_dir(&step).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(io_err(&e)),
                }
                let made = tokio::fs::symlink_metadata(&step)
                    .await
                    .map_err(|e| io_err(&e))?;
                if made.file_type().is_symlink() || !made.is_dir() {
                    return Err(refuse(&step));
                }
            }
            // Nothing to write through: a remove or rename finds no file there.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(io_err(&e)),
        }
    }
    let target = dir.join(name);
    if tokio::fs::symlink_metadata(&target)
        .await
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(refuse(&target));
    }
    Ok(dir)
}

/// Writes `bytes` to a new hidden file in `dir` (never through a link: it must not exist), to be
/// renamed into place once the row is written.
async fn write_temp(dir: &Path, bytes: &[u8]) -> Result<PathBuf, Spec002ApiError> {
    use tokio::io::AsyncWriteExt as _;
    let tmp = dir.join(format!(".{}.upload", generate_prefixed_ulid("tmp")));
    let mut file = (tokio::fs::OpenOptions::new().write(true).create_new(true))
        .open(&tmp)
        .await
        .map_err(|e| io_err(&e))?;
    let written = async {
        file.write_all(bytes).await?;
        file.sync_all().await
    };
    if let Err(e) = written.await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(io_err(&e));
    }
    Ok(tmp)
}

/// `POST /api/projects/{id}/context-files?filename=…`: the body is the file. A file of the same
/// name (in any case) is replaced and keeps its id, its pin and its name.
async fn upload_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> Result<(StatusCode, Json<ContextFileRecord>), Spec002ApiError> {
    let project_id = ProjectId::new(id);
    let root = project_root(&state, &project_id).await?;
    let size = u64::try_from(body.len()).unwrap_or(u64::MAX);
    let file_type =
        check_context_upload(&q.filename, size).map_err(|e| contract_err("filename", e))?;
    check_name(&q.filename)?;
    let (name, bytes) = (q.filename.clone(), body.clone());
    let read = tokio::task::spawn_blocking(move || read_text(file_type, &bytes, &name));
    let (text, extraction_error) = (read.await)
        .map_err(|e| Spec002ApiError::internal(e.to_string()))?
        .map_err(refused)?;
    let text_bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
    let source = match q.session_id {
        Some(session_id) => ContextFileSource::Session {
            session_id: SessionId::new(session_id),
        },
        None => ContextFileSource::Upload,
    };
    let store = state.workspaces.open(&root).await?;
    let mut tx = store
        .db()
        .pool()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(DaemonError::from)?;
    let existing = sqlx::query(
        "SELECT id, filename, pinned, created_at_utc_ms FROM context_files WHERE filename = ?1",
    )
    .bind(&q.filename)
    .fetch_optional(&mut *tx)
    .await
    .map_err(DaemonError::from)?;
    let now = now_utc_ms();
    let (file_id, filename, was_pinned, created) = match &existing {
        Some(row) => (
            ContextFileId(row.try_get("id").map_err(DaemonError::from)?),
            row.try_get::<String, _>("filename")
                .map_err(DaemonError::from)?,
            row.try_get::<i64, _>("pinned").map_err(DaemonError::from)? != 0,
            row.try_get::<i64, _>("created_at_utc_ms")
                .map_err(DaemonError::from)?,
        ),
        None => (
            ContextFileId(generate_prefixed_ulid("ctx")),
            q.filename.clone(),
            false,
            now,
        ),
    };
    let pinned = q.pinned.unwrap_or(was_pinned);
    if pinned {
        let files = list_context_files(&mut *tx, &project_id).await?;
        check_pinned_budget(&files, &file_id, text_bytes, true)
            .map_err(|e| contract_err("pinned", e))?;
    }
    let dir = context_dir(&store, &filename, true).await?;
    let tmp = write_temp(&dir, &body).await?;
    let saved = sqlx::query(
        "INSERT INTO context_files (id, filename, file_type, source_json, blake3, size_bytes,
            text_size, extraction_error, pinned, indexed_at_utc_ms, created_at_utc_ms,
            updated_at_utc_ms, text_body)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?8, ?9, ?10, ?11, ?12, ?11, ?7)
         ON CONFLICT(id) DO UPDATE SET file_type = ?3, source_json = ?4, blake3 = ?5, size_bytes = ?6,
            text_body = ?7, text_size = ?8, extraction_error = ?9, pinned = ?10,
            indexed_at_utc_ms = ?11, updated_at_utc_ms = ?11",
    )
    .bind(&file_id.0)
    .bind(&filename)
    .bind(word(&file_type))
    .bind(serde_json::to_string(&source).unwrap_or_default())
    .bind(blake3::hash(&body).to_hex().to_string())
    .bind(i64::try_from(size).unwrap_or(i64::MAX))
    .bind(&text)
    .bind(i64::try_from(text_bytes).unwrap_or(i64::MAX))
    .bind(&extraction_error)
    .bind(i64::from(pinned))
    .bind(now)
    .bind(created)
    .execute(&mut *tx)
    .await;
    // The bytes go into place once the row is written; either failing leaves the old file.
    let placed = match saved {
        Ok(_) => tokio::fs::rename(&tmp, dir.join(&filename))
            .await
            .map_err(|e| io_err(&e)),
        Err(e) => Err(DaemonError::from(e).into()),
    };
    if let Err(e) = placed {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    tx.commit().await.map_err(DaemonError::from)?;
    let record = find_in(store.db().pool(), &project_id, &file_id).await?;
    let status = if existing.is_some() {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(record)))
}

async fn find_in<'e, E: sqlx::SqliteExecutor<'e>>(
    exec: E,
    project_id: &ProjectId,
    id: &ContextFileId,
) -> Result<ContextFileRecord, Spec002ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM context_files WHERE id = ?1"
    )))
    .bind(&id.0)
    .fetch_optional(exec)
    .await
    .map_err(DaemonError::from)?;
    row.as_ref()
        .and_then(|r| to_record(r, project_id))
        .ok_or_else(|| Spec002ApiError::not_found(format!("Context file '{}' not found", id.0)))
}

/// The project and the open store that hold a context file; read-only lookups until it is found.
async fn locate(
    state: &AppState,
    id: &ContextFileId,
) -> Result<(ProjectId, std::sync::Arc<WorkspaceStore>), Spec002ApiError> {
    for entry in state.db.list_workspaces().await? {
        let WorkspaceLookup::Open(store) = state.workspaces.lookup(&entry.root_path).await? else {
            continue;
        };
        let held = sqlx::query("SELECT 1 FROM context_files WHERE id = ?1")
            .bind(&id.0)
            .fetch_optional(store.db().pool())
            .await
            .map_err(DaemonError::from)?;
        if held.is_some() {
            return Ok((entry.id, state.workspaces.open(&entry.root_path).await?));
        }
    }
    Err(Spec002ApiError::not_found(format!(
        "Context file '{}' not found",
        id.0
    )))
}

/// `PATCH /api/context-files/{id}`: pin, unpin or rename. A pin that would take the pinned text
/// over 200 KB answers 422.
async fn update_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateContextFileRequest>,
) -> Result<Json<ContextFileRecord>, Spec002ApiError> {
    let id = ContextFileId(id);
    let (project_id, store) = locate(&state, &id).await?;
    let mut tx =
        (store.db().pool().begin_with("BEGIN IMMEDIATE").await).map_err(DaemonError::from)?;
    let mut file = find_in(&mut *tx, &project_id, &id).await?;
    if let Some(pinned) = req.pinned {
        let files = list_context_files(&mut *tx, &project_id).await?;
        check_pinned_budget(&files, &id, file.text_bytes, pinned)
            .map_err(|e| contract_err("pinned", e))?;
        file.pinned = pinned;
    }
    let mut renamed = None;
    if let Some(name) = req.filename.filter(|n| *n != file.filename) {
        file.file_type = check_context_upload(&name, file.size_bytes)
            .map_err(|e| contract_err("filename", e))?;
        check_name(&name)?;
        context_dir(&store, &file.filename, false).await?;
        let dir = context_dir(&store, &name, false).await?;
        // Only the case changes: on a case-insensitive disk the new name is the file itself.
        let same = name.to_lowercase() == file.filename.to_lowercase();
        if !same
            && tokio::fs::try_exists(dir.join(&name))
                .await
                .unwrap_or(false)
        {
            return Err(invalid(
                "filename",
                format!("a context file named `{name}` exists"),
            ));
        }
        renamed = Some((dir.join(&file.filename), dir.join(&name)));
        file.filename = name;
    }
    let done = sqlx::query("UPDATE context_files SET pinned = ?2, filename = ?3, file_type = ?4, updated_at_utc_ms = ?5 WHERE id = ?1")
        .bind(&id.0)
        .bind(i64::from(file.pinned))
        .bind(&file.filename)
        .bind(word(&file.file_type))
        .bind(now_utc_ms())
        .execute(&mut *tx)
        .await;
    done.map_err(|e| invalid("filename", format!("the file could not be saved: {e}")))?;
    // The bytes move once the row has; a failed move rolls the row back.
    if let Some((from, to)) = renamed {
        tokio::fs::rename(from, to)
            .await
            .map_err(|e| Spec002ApiError::internal(e.to_string()))?;
    }
    let saved = find_in(&mut *tx, &project_id, &id).await?;
    tx.commit().await.map_err(DaemonError::from)?;
    Ok(Json(saved))
}

/// `DELETE /api/context-files/{id}`: the row and the file.
async fn delete_file(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, Spec002ApiError> {
    let id = ContextFileId(id);
    let (project_id, store) = locate(&state, &id).await?;
    let mut tx =
        (store.db().pool().begin_with("BEGIN IMMEDIATE").await).map_err(DaemonError::from)?;
    let file = find_in(&mut *tx, &project_id, &id).await?;
    let dir = context_dir(&store, &file.filename, false).await?;
    sqlx::query("DELETE FROM context_files WHERE id = ?1")
        .bind(&id.0)
        .execute(&mut *tx)
        .await
        .map_err(DaemonError::from)?;
    tx.commit().await.map_err(DaemonError::from)?;
    match tokio::fs::remove_file(dir.join(&file.filename)).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Spec002ApiError::internal(e.to_string())),
    }
    Ok(StatusCode::NO_CONTENT)
}

/// What `open_context` answers: with no name, the files and the specifications offered as
/// context; with a name, that file's text or that specification (by title or id). Only this
/// store's own, and never an archived specification.
pub async fn open_context(
    store: &WorkspaceStore,
    args: OpenContextToolArgs,
) -> Result<String, DaemonError> {
    // The store is one project's: the id only stamps the summaries read here.
    let project_id = ProjectId::new("prj_context");
    let files = list_context_files(store.db().pool(), &project_id).await?;
    let settings = store
        .db()
        .get_workspace_project()
        .await
        .ok()
        .flatten()
        .and_then(|r| r.settings);
    let all_specs = store
        .db()
        .list_project_specs(&project_id, false)
        .await
        .unwrap_or_default();
    let specs = context_specs(settings.as_ref(), &all_specs);
    let Some(name) = args
        .name
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
    else {
        use std::fmt::Write as _;

        let mut out = String::from("Context files:\n");
        for f in &files {
            let _ = writeln!(
                out,
                "- {}{}",
                f.filename,
                if f.pinned {
                    " (pinned, already in your prompt)"
                } else {
                    ""
                }
            );
        }
        out.push_str("Specifications:\n");
        for s in &specs {
            let _ = writeln!(out, "- {} ({})", s.title, s.id.0);
        }
        return Ok(cut(&out));
    };
    if let Some(f) = files.iter().find(|f| f.filename == name).or_else(|| {
        files
            .iter()
            .find(|f| f.filename.eq_ignore_ascii_case(&name))
    }) {
        let text: String = sqlx::query_scalar("SELECT text_body FROM context_files WHERE id = ?1")
            .bind(&f.id.0)
            .fetch_one(store.db().pool())
            .await?;
        if text.is_empty() {
            return Ok(format!(
                "`{}` has no text: {}",
                f.filename,
                f.extraction_error.as_deref().unwrap_or("it is empty")
            ));
        }
        return Ok(cut(&text));
    }
    let Some(spec) = specs
        .iter()
        .find(|s| s.id.0 == name || s.title.eq_ignore_ascii_case(&name))
    else {
        return Ok(format!(
            "No context file or specification is named `{name}`. Call open_context with no name for the list."
        ));
    };
    let detail = store
        .db()
        .get_project_spec_detail(&spec.id, &project_id)
        .await
        .ok()
        .flatten();
    let body = detail
        .and_then(|d| d.versions.into_iter().max_by_key(|v| v.version))
        .map_or_default(|v| {
            use std::fmt::Write as _;

            let docs = v.documents.unwrap_or_default();
            let mut text = v.markdown_body;
            for d in docs {
                let _ = write!(text, "\n\n## {}\n{}", d.path, d.content);
            }
            text
        });
    Ok(cut(&format!("# {}\n{}", spec.title, body)))
}

fn cut(text: &str) -> String {
    if text.len() <= OPEN_CONTEXT_MAX_BYTES {
        return text.to_owned();
    }
    let end = (0..=OPEN_CONTEXT_MAX_BYTES)
        .rev()
        .find(|i| text.is_char_boundary(*i))
        .unwrap_or(0);
    format!(
        "{}\n[Cut at {OPEN_CONTEXT_MAX_BYTES} bytes.]",
        text.get(..end).unwrap_or_default()
    )
}

// ─── PDF text (FILES-02, Line A ruling: our own bounded reader over flate2) ──────────────────

/// What a PDF may cost to read. The file is the person's own and untrusted: every loop is
/// bounded, nothing recurses, and a cap reached ends the read with an error, never a panic.
#[derive(Clone, Copy, Debug)]
pub struct PdfLimits {
    /// Bytes read at all.
    pub input_max: usize,
    /// Bytes unpacked from all streams together (a small file may unpack to gigabytes).
    pub inflated_max: usize,
    pub streams_max: usize,
    /// Tokens read from all content streams together.
    pub tokens_max: usize,
}

pub const PDF_LIMITS: PdfLimits = PdfLimits {
    input_max: 20 * 1024 * 1024,
    inflated_max: 64 * 1024 * 1024,
    streams_max: 4096,
    tokens_max: 2_000_000,
};

/// What `extraction_error` says when a PDF holds no text this reader can see.
pub const PDF_NO_TEXT: &str = "PDF text could not be read";

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let rest = hay.get(from..)?;
    rest.windows(needle.len())
        .position(|w| w == needle)
        .map(|at| at + from)
}

/// The text of a PDF's content streams: the strings shown by `Tj`, `TJ`, `'` and `"`, with a
/// line break where the text moves to a new line. Strings that are mostly not readable
/// characters (glyph ids of a CID font without a map) are left out.
///
/// # Errors
/// A sentence for `extraction_error`: not a PDF, a cap reached, or no text found.
pub fn extract_pdf_text(bytes: &[u8], limits: PdfLimits) -> Result<String, String> {
    if bytes.len() > limits.input_max {
        return Err("PDF is larger than 20 MB".into());
    }
    if find(bytes.get(..1024).unwrap_or(bytes), b"%PDF-", 0).is_none() {
        return Err("not a PDF file".into());
    }
    let (mut out, mut inflated, mut streams, mut tokens) = (String::new(), 0usize, 0usize, 0usize);
    let mut at = 0;
    while let Some(kw) = find(bytes, b"stream", at) {
        at = kw + 6;
        // `endstream` also holds `stream`; a stream keyword ends a dictionary.
        if bytes.get(kw.saturating_sub(3)..kw) == Some(b"end") {
            continue;
        }
        let start = match (bytes.get(at), bytes.get(at + 1)) {
            (Some(b'\r'), Some(b'\n')) => at + 2,
            (Some(b'\n' | b'\r'), _) => at + 1,
            _ => continue,
        };
        let Some(end) = find(bytes, b"endstream", start) else {
            break;
        };
        at = end + 9;
        streams += 1;
        if streams > limits.streams_max {
            return Err("PDF has too many streams".into());
        }
        let dict = bytes.get(kw.saturating_sub(1024)..kw).unwrap_or_default();
        let dict = find(dict, b"<<", 0).map_or(dict, |d| dict.get(d..).unwrap_or_default());
        let has = |key: &[u8]| find(dict, key, 0).is_some();
        // Pictures, fonts and cross-reference data hold no page text.
        if has(b"/Image")
            || has(b"/XRef")
            || has(b"/ObjStm")
            || has(b"/FontFile")
            || has(b"/Length1")
        {
            continue;
        }
        let raw = bytes.get(start..end).unwrap_or_default();
        let content: Vec<u8> = if has(b"/FlateDecode") {
            let budget = limits.inflated_max.saturating_sub(inflated);
            let mut buf = Vec::new();
            let reader = flate2::read::ZlibDecoder::new(raw);
            // A broken stream is skipped; what it unpacked before breaking still counts.
            let cap = u64::try_from(budget).unwrap_or(u64::MAX).saturating_add(1);
            let _ = std::io::Read::read_to_end(&mut std::io::Read::take(reader, cap), &mut buf);
            if buf.len() > budget {
                return Err(format!(
                    "PDF unpacks to more than {} MB",
                    limits.inflated_max / (1024 * 1024)
                ));
            }
            buf
        } else if has(b"/Filter") {
            continue;
        } else {
            raw.to_vec()
        };
        inflated += content.len();
        read_content(&content, &mut out, &mut tokens, limits.tokens_max)?;
    }
    let text: Vec<&str> = out
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    if text.is_empty() {
        return Err(PDF_NO_TEXT.into());
    }
    Ok(text.join("\n"))
}

/// Reads one content stream's text operators into `out`.
fn read_content(
    c: &[u8],
    out: &mut String,
    tokens: &mut usize,
    tokens_max: usize,
) -> Result<(), String> {
    let mut i = 0;
    // The strings since the last operator; `TJ` takes them all.
    let mut pending: Vec<Vec<u8>> = Vec::new();
    let mut word = Vec::new();
    while i < c.len() {
        *tokens += 1;
        if *tokens > tokens_max {
            return Err("PDF has too much content to read".into());
        }
        let b = c.get(i).copied().unwrap_or_default();
        match b {
            b'(' => {
                let (s, next) = literal_string(c, i + 1);
                pending.push(s);
                i = next;
            }
            b'<' if c.get(i + 1) != Some(&b'<') => {
                let end = find(c, b">", i).unwrap_or(c.len());
                pending.push(hex_string(c.get(i + 1..end).unwrap_or_default()));
                i = end + 1;
            }
            b'-' | b'0'..=b'9' | b'.' if !pending.is_empty() => {
                // A large negative kerning inside a `TJ` array is a word gap.
                let end = (i + 1..c.len())
                    .find(|&j| !matches!(c.get(j), Some(b'0'..=b'9' | b'.')))
                    .unwrap_or(c.len());
                let n: f64 = std::str::from_utf8(c.get(i..end).unwrap_or_default())
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0.0);
                if n < -200.0 {
                    pending.push(b" ".to_vec());
                }
                i = end;
            }
            b'%' => i = find(c, b"\n", i).unwrap_or(c.len()),
            b if b.is_ascii_alphabetic() || b == b'\'' || b == b'"' || b == b'*' => {
                word.clear();
                while let Some(&ch) = c.get(i) {
                    if !(ch.is_ascii_alphabetic() || matches!(ch, b'\'' | b'"' | b'*')) {
                        break;
                    }
                    word.push(ch);
                    i += 1;
                }
                match word.as_slice() {
                    b"Tj" | b"TJ" | b"'" | b"\"" => {
                        if matches!(word.as_slice(), b"'" | b"\"") {
                            newline(out);
                        }
                        let shown: Vec<u8> = pending.concat();
                        if readable(&shown) {
                            out.extend(shown.iter().map(|&b| char::from(b)));
                        }
                        pending.clear();
                    }
                    b"Td" | b"TD" | b"T*" | b"ET" => {
                        newline(out);
                        pending.clear();
                    }
                    _ => pending.clear(),
                }
            }
            _ => i += 1,
        }
    }
    Ok(())
}

fn newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Mostly printable: a CID font's glyph ids are not text.
fn readable(s: &[u8]) -> bool {
    let printable = s.iter().filter(|&&b| b >= 0x20 && b != 0x7f).count();
    !s.is_empty() && printable * 10 >= s.len() * 9
}

/// A `( ... )` string from `i` (past the opening bracket): its bytes and where it ends. Nested
/// brackets are counted, not recursed into.
fn literal_string(c: &[u8], mut i: usize) -> (Vec<u8>, usize) {
    let (mut s, mut depth) = (Vec::new(), 1usize);
    while let Some(&b) = c.get(i) {
        i += 1;
        match b {
            b'\\' => {
                let Some(&e) = c.get(i) else { break };
                i += 1;
                match e {
                    b'n' => s.push(b'\n'),
                    b'r' => s.push(b'\r'),
                    b't' => s.push(b'\t'),
                    b'b' | b'f' | b'\r' | b'\n' => {}
                    b'0'..=b'7' => {
                        let mut v = u32::from(e - b'0');
                        for _ in 0..2 {
                            match c.get(i) {
                                Some(&d @ b'0'..=b'7') => {
                                    v = v * 8 + u32::from(d - b'0');
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        s.push(u8::try_from(v & 0xff).unwrap_or_default());
                    }
                    other => s.push(other),
                }
            }
            b'(' => {
                depth += 1;
                s.push(b);
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                s.push(b);
            }
            _ => s.push(b),
        }
    }
    (s, i)
}

fn hex_string(h: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = (h.iter())
        .filter_map(|&b| {
            char::from(b)
                .to_digit(16)
                .and_then(|d| u8::try_from(d).ok())
        })
        .collect();
    digits
        .chunks(2)
        .map(|p| {
            p.first().copied().unwrap_or_default() * 16 + p.get(1).copied().unwrap_or_default()
        })
        .collect()
}
