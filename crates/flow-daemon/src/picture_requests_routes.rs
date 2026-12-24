#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The person sees a picture request and hands a file in (ASSET-04B): the session's requests,
//! one request with the pictures of its watched folder, the bytes of one of them, an upload and
//! a pick. The GETs only read: no lock, no process, no change. A handed-in file goes into the
//! workspace's store of files; the watched file is copied, never moved. The step that asked is
//! handed back to the session's driver (ASSET-04C), which runs its node again once nothing it
//! asked is pending; a paused session takes the file and starts nothing until it resumes.

use std::{
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::UNIX_EPOCH,
};

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Path as AxumPath, Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    AssetFolder, AssetStore, FieldValidationError, HANDED_IN_PICTURE_MAX_BYTES,
    PickWatchedFileRequest, PictureHandedInBy, PictureRequest, PictureRequestDetail,
    PictureRequestId, PictureRequestState, Session, SessionCommand, SessionId,
    SessionPictureRequestsResponse, WATCHED_FILES_LISTED_MAX, WatchedFile,
};
use flow_engine::{
    asset_probe::{ProbedFile, is_hand_in_picture, probe_file_type},
    session_engine::lifecycle::is_ended,
};
use tokio::io::AsyncReadExt;

use crate::{
    delivery_routes::refused,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    sessions_routes::find_session_store_for_write,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

/// The most characters of the name an uploaded file came with, kept as its label.
const LABEL_MAX_CHARS: usize = 120;
/// The longest plain file name taken by the watched-file routes.
const NAME_MAX_CHARS: usize = 255;
/// Enough of a file's first bytes to know a PNG, JPEG, GIF or WebP picture.
const HEAD_BYTES: u64 = 16;

pub fn picture_requests_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/picture-requests", get(list_requests))
        .route(
            "/sessions/{id}/picture-requests/{request_id}",
            get(get_request),
        )
        .route(
            "/sessions/{id}/picture-requests/{request_id}/watched/{name}",
            get(watched_file),
        )
        .route(
            "/sessions/{id}/picture-requests/{request_id}/file",
            post(upload_file),
        )
        .route(
            "/sessions/{id}/picture-requests/{request_id}/pick",
            post(pick_file),
        )
}

/// The store of the session `sid`, opened read-only: 404 for an unknown session.
async fn find_readonly(state: &AppState, sid: &SessionId) -> ApiResult<Arc<WorkspaceStore>> {
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                let session = store.db().get_session(&sid, project).await?;
                Ok(session.map(|_| store))
            }
        })
        .await?;
    found.into_write_result(format!("Session '{sid}' not found"))
}

/// The request `rid` of the session `sid`: 404 for an unknown one or one of another session.
async fn request_of(
    store: &WorkspaceStore,
    sid: &SessionId,
    rid: &str,
) -> ApiResult<PictureRequest> {
    let request = store
        .db()
        .get_picture_request(&PictureRequestId::new(rid))
        .await?;
    request
        .filter(|r| &r.session_id == sid)
        .ok_or_else(|| Spec002ApiError::not_found(format!("Picture request '{rid}' not found")))
}

/// The store, the session and the request a hand-in is for: 404 for an unknown session or
/// request, 409 for a session that has ended or a request already fulfilled.
async fn pending_for_write(
    state: &AppState,
    sid: &SessionId,
    rid: &str,
) -> ApiResult<(Arc<WorkspaceStore>, Session, PictureRequest)> {
    let (store, session) = find_session_store_for_write(state, sid).await?;
    if is_ended(session.status) {
        let why = "The session has ended.".to_owned();
        return Err(refused("session", "session_ended", why));
    }
    let request = request_of(&store, sid, rid).await?;
    match request.state {
        PictureRequestState::Pending => Ok((store, session, request)),
        PictureRequestState::Fulfilled { .. } => {
            let why = format!("The picture '{}' was already handed in.", request.name);
            Err(refused("request", "already_fulfilled", why))
        }
    }
}

/// One plain file name: no folder, no separator, not hidden (so never `.` or `..`), no control
/// character.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= NAME_MAX_CHARS
        && !name.starts_with('.')
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
}

fn plain_name(name: &str) -> ApiResult<()> {
    if is_plain_name(name) {
        return Ok(());
    }
    let message = "Name one file of the watched folder.".to_owned();
    Err(Spec002ApiError::new(
        StatusCode::BAD_REQUEST,
        message.clone(),
        vec![FieldValidationError {
            field: "name".to_owned(),
            code: "invalid_name".to_owned(),
            message,
        }],
    ))
}

/// The real location of the watched folder: `None` without one, when it is missing, or when it
/// leads (through a link) outside the project, into `.git` or `.prometheon`, or to the project
/// itself.
async fn watched_dir(project: &Path, folder: Option<&AssetFolder>) -> Option<PathBuf> {
    let root = tokio::fs::canonicalize(project).await.ok()?;
    let dir = tokio::fs::canonicalize(root.join(folder?.as_str()))
        .await
        .ok()?;
    let reserved = |part: Component<'_>| {
        let name = part.as_os_str().to_string_lossy();
        name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".prometheon")
    };
    let rel = dir.strip_prefix(&root).ok()?;
    (rel.components().next().is_some() && !rel.components().any(reserved)).then_some(dir)
}

/// Opens `path` once without following a link, and keeps it only when that handle is a regular
/// file of at most [`HANDED_IN_PICTURE_MAX_BYTES`]: what is checked is what is read.
async fn open_plain(path: &Path) -> Option<(tokio::fs::File, std::fs::Metadata)> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        options.custom_flags(i32::try_from(flags.bits()).ok()?);
    }
    #[cfg(windows)]
    {
        // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened itself, and is no regular file.
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    }
    let file = tokio::fs::OpenOptions::from(options)
        .open(path)
        .await
        .ok()?;
    let meta = file.metadata().await.ok()?;
    (meta.is_file() && meta.len() <= HANDED_IN_PICTURE_MAX_BYTES).then_some((file, meta))
}

fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    let since = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The pictures of the request's watched folder: regular files that are PNG, JPEG, GIF or WebP
/// by content, not hidden, not over the limit, newest first, at most
/// [`WATCHED_FILES_LISTED_MAX`]. Links are neither followed nor listed.
async fn list_watched(project: &Path, request: &PictureRequest) -> Vec<WatchedFile> {
    let Some(dir) = watched_dir(project, request.watch_folder.as_ref()).await else {
        return Vec::new();
    };
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return Vec::new();
    };
    let mut seen = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        // The entry's own metadata: a link is not followed.
        match entry.metadata().await {
            Ok(meta) if is_plain_name(&name) && meta.is_file() => {
                seen.push((modified_ms(&meta), name));
            }
            Ok(_) | Err(_) => {}
        }
    }
    seen.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut listed = Vec::new();
    for (_, name) in seen {
        if listed.len() >= WATCHED_FILES_LISTED_MAX as usize {
            break;
        }
        let Some((file, meta)) = open_plain(&dir.join(&name)).await else {
            continue;
        };
        let mut head = Vec::new();
        if file.take(HEAD_BYTES).read_to_end(&mut head).await.is_err() {
            continue;
        }
        if let Some(probed) = hand_in_type(&head) {
            listed.push(WatchedFile {
                name,
                mime: probed.mime.to_owned(),
                size_bytes: meta.len(),
                modified_at_utc_ms: modified_ms(&meta),
            });
        }
    }
    listed
}

fn hand_in_type(bytes: &[u8]) -> Option<ProbedFile> {
    probe_file_type(bytes).filter(is_hand_in_picture)
}

/// The bytes and the type of the watched picture `name`, read from one handle; `None` when it
/// is not one of the pictures [`list_watched`] would list.
async fn read_watched(
    project: &Path,
    request: &PictureRequest,
    name: &str,
) -> Option<(Vec<u8>, ProbedFile)> {
    let dir = watched_dir(project, request.watch_folder.as_ref()).await?;
    let (file, _) = open_plain(&dir.join(name)).await?;
    let mut bytes = Vec::new();
    let cap = HANDED_IN_PICTURE_MAX_BYTES + 1;
    file.take(cap).read_to_end(&mut bytes).await.ok()?;
    let within = u64::try_from(bytes.len()).is_ok_and(|n| n <= HANDED_IN_PICTURE_MAX_BYTES);
    let probed = hand_in_type(&bytes).filter(|_| within)?;
    Some((bytes, probed))
}

fn not_watched(name: &str) -> Spec002ApiError {
    Spec002ApiError::not_found(format!("'{name}' is not a picture of the watched folder"))
}

async fn list_requests(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<SessionPictureRequestsResponse>> {
    let sid = SessionId::new(id);
    let store = find_readonly(&state, &sid).await?;
    let requests = store.db().list_session_picture_requests(&sid).await?;
    Ok(Json(SessionPictureRequestsResponse { requests }))
}

async fn get_request(
    State(state): State<AppState>,
    AxumPath((id, rid)): AxumPath<(String, String)>,
) -> ApiResult<Json<PictureRequestDetail>> {
    let sid = SessionId::new(id);
    let store = find_readonly(&state, &sid).await?;
    let request = request_of(&store, &sid, &rid).await?;
    let watched_files = list_watched(&store.paths().workspace_root, &request).await;
    Ok(Json(PictureRequestDetail {
        request,
        watched_files,
    }))
}

/// The bytes of one watched picture, for its preview: `nosniff` and the `sandbox` policy, as
/// every file the daemon serves.
async fn watched_file(
    State(state): State<AppState>,
    AxumPath((id, rid, name)): AxumPath<(String, String, String)>,
) -> ApiResult<Response> {
    plain_name(&name)?;
    let sid = SessionId::new(id);
    let store = find_readonly(&state, &sid).await?;
    let request = request_of(&store, &sid, &rid).await?;
    let (bytes, probed) = read_watched(&store.paths().workspace_root, &request, &name)
        .await
        .ok_or_else(|| not_watched(&name))?;
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static(probed.mime)),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("sandbox"),
        ),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ];
    Ok((headers, bytes).into_response())
}

/// The label of an uploaded file: the last part of the name it came with, without control
/// characters, at most [`LABEL_MAX_CHARS`]; never a path. Without a usable one, the request's
/// name with the file's usual ending.
fn upload_label(raw: Option<&str>, request: &PictureRequest, probed: ProbedFile) -> String {
    let last = raw.unwrap_or_default().rsplit(['/', '\\']).next();
    let kept: String = (last.unwrap_or_default().chars())
        .filter(|c| !c.is_control())
        .take(LABEL_MAX_CHARS)
        .collect();
    let kept = kept.trim();
    if kept.chars().all(|c| c == '.') {
        let ending = probed.extensions.first().copied().unwrap_or("img");
        return format!("{}.{ending}", request.name);
    }
    kept.to_owned()
}

/// Keeps the picture in the workspace's store of files and fulfils the request with it, then
/// hands the step back to the session's driver.
async fn hand_in(
    state: &AppState,
    (store, session): (&Arc<WorkspaceStore>, &Session),
    request: &PictureRequest,
    picture: (&[u8], ProbedFile),
    by: PictureHandedInBy,
    label: String,
) -> ApiResult<Json<PictureRequest>> {
    let (bytes, probed) = picture;
    let file = store
        .asset_store()
        .put_bytes(bytes, &label, probed.kind, probed.mime, &request.node_id)
        .await
        .map_err(DaemonError::Contract)?;
    let done = (store.db())
        .fulfil_picture_request(&request.id, file, by, label)
        .await?;
    hand_back(state, store, session, &done).await;
    Ok(Json(done))
}

/// Asks the session's driver to run the asking node again: it does once nothing of that step
/// and card is pending any more. A paused session starts nothing: only a driver still draining
/// it is told, and the node runs after Resume. The picture is kept whatever the driver answers.
async fn hand_back(
    state: &AppState,
    store: &Arc<WorkspaceStore>,
    session: &Session,
    request: &PictureRequest,
) {
    let paused_idle = session.pause_reason.is_some() && !state.session_drivers.driving(&session.id);
    if session.launch_snapshot.is_none() || paused_idle {
        return;
    }
    let command = SessionCommand::ResumeAfterQuestions {
        turn_id: request.turn_id.clone(),
        card_id: request.card_id.clone(),
        node_id: request.node_id.clone(),
    };
    let runs = Arc::clone(&state.run_manager);
    let asked = (state.session_drivers)
        .ask(Arc::clone(store), runs, session.id.clone(), vec![command])
        .await;
    if let Err(err) = asked {
        tracing::warn!(session = %session.id, error = ?err, "the step that asked for a picture was not handed back");
    }
}

fn hand_in_refusal(status: StatusCode, code: &str, message: &str) -> Spec002ApiError {
    Spec002ApiError::new(
        status,
        message.to_owned(),
        vec![FieldValidationError {
            field: "file".to_owned(),
            code: code.to_owned(),
            message: message.to_owned(),
        }],
    )
}

#[derive(Debug, Default, serde::Deserialize)]
struct UploadQuery {
    #[serde(default)]
    name: Option<String>,
}

/// The raw body is the picture, cut at [`HANDED_IN_PICTURE_MAX_BYTES`] while it is read (413);
/// it must be a PNG, JPEG, GIF or WebP picture by content (422 `unsupported_picture`).
async fn upload_file(
    State(state): State<AppState>,
    AxumPath((id, rid)): AxumPath<(String, String)>,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> ApiResult<Json<PictureRequest>> {
    let sid = SessionId::new(id);
    let (store, session, request) = pending_for_write(&state, &sid, &rid).await?;
    let cap = usize::try_from(HANDED_IN_PICTURE_MAX_BYTES).unwrap_or(usize::MAX);
    let bytes = to_bytes(body, cap).await.map_err(|_| {
        let message = "The picture is larger than 20 MB.";
        hand_in_refusal(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large", message)
    })?;
    let probed = hand_in_type(&bytes).ok_or_else(|| {
        let message = "Hand in a PNG, JPEG, WebP or GIF picture.";
        hand_in_refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unsupported_picture",
            message,
        )
    })?;
    let label = upload_label(query.name.as_deref(), &request, probed);
    let by = PictureHandedInBy::Upload;
    hand_in(
        &state,
        (&store, &session),
        &request,
        (&bytes, probed),
        by,
        label,
    )
    .await
}

/// Takes one picture of the watched folder: it is copied into the store of files and stays
/// where it is.
async fn pick_file(
    State(state): State<AppState>,
    AxumPath((id, rid)): AxumPath<(String, String)>,
    Json(pick): Json<PickWatchedFileRequest>,
) -> ApiResult<Json<PictureRequest>> {
    let sid = SessionId::new(id);
    let (store, session, request) = pending_for_write(&state, &sid, &rid).await?;
    plain_name(&pick.name)?;
    let (bytes, probed) = read_watched(&store.paths().workspace_root, &request, &pick.name)
        .await
        .ok_or_else(|| not_watched(&pick.name))?;
    let by = PictureHandedInBy::WatchedFolder;
    let picture = (&bytes[..], probed);
    hand_in(&state, (&store, &session), &request, picture, by, pick.name).await
}
