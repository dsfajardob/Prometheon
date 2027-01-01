//! Reading a session's change sets (CHANGES-04B): the rows a session's steps left, a page at a
//! time, oldest first, each with the delivery that brought it; and one change set's stored diff,
//! the masked `CardDiffResponse` its recorder wrote. Both GETs read the workspace store opened
//! read-only and that one file: no process, no lock, no write. A diff file that is gone, too large,
//! reached through a link or not valid JSON is never served: the answer names where the commits
//! are. Deleting a session removes its stored diffs with [`remove_session_changes`].
//! `POST …/diff/lines` reads a window of one of its files at one of its two commits from Git's
//! objects for the reviewer's whole-file view: it writes nothing, and is a POST because it runs Git.

use std::{collections::BTreeMap, path::Path};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State, rejection::QueryRejection},
    routing::{get, post},
};
use flow_contracts::{
    CHANGE_SET_FILE_MAX_BYTES, CardDiffResponse, ChangeSetDiffState, ChangeSetEntry, ChangeSetId,
    ChangeSetRecord, ChangeSetsResponse, DeliveryRecord, DiffLinesResponse, LinkedFolder,
    SessionId, WorkspacePaths,
};
use flow_engine::{
    mask_secrets,
    session_engine::change_sets::{delivered_change_sets, mask_lines},
};
use flow_git_cas::{MAX_WINDOW_LINES, file_lines};
use serde::Deserialize;
use tokio::io::AsyncReadExt as _;

use crate::{
    WorkspaceDb,
    delivery_routes::refused,
    diff_routes::{bad, git_err, read_query, require_git, safe_path},
    error::{DaemonError, Spec002ApiError},
    folder_probe::detect_git_repo_readonly,
    round_compaction::remove_inside,
    routes::AppState,
    session_driver::session_folders,
};

/// The most change sets one page lists.
const PAGE_MAX: u32 = 200;

pub fn change_sets_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/change-sets", get(list_change_sets))
        .route(
            "/sessions/{id}/change-sets/{change_set_id}/diff",
            get(get_change_set_diff),
        )
        .route(
            "/sessions/{id}/change-sets/{change_set_id}/diff/lines",
            post(post_change_set_lines),
        )
}

/// `?turn_id=&round=` narrow the list; `offset` and `limit` page it (oldest first, at most
/// [`PAGE_MAX`] a page).
#[derive(Debug, Deserialize)]
struct ListQuery {
    turn_id: Option<String>,
    round: Option<u32>,
    offset: Option<u32>,
    limit: Option<u32>,
}

/// A session's change sets, oldest first, with the delivery that brought each.
async fn list_change_sets(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ListQuery>,
) -> Result<Json<ChangeSetsResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| {
            let (sid, query) = (&sid, &query);
            async move {
                let db = store.db();
                if !session_here(db, sid).await? {
                    return Ok(None);
                }
                let rows = page(db, sid, query).await?;
                let deliveries = db.list_session_deliveries(sid).await?;
                Ok(Some(entries(rows, &deliveries)))
            }
        })
        .await?;
    let change_sets = found.into_write_result(format!("Session '{sid}' not found"))?;
    Ok(Json(ChangeSetsResponse { change_sets }))
}

/// One change set's stored diff, as its recorder wrote it.
async fn get_change_set_diff(
    State(state): State<AppState>,
    AxumPath((id, change_set_id)): AxumPath<(String, String)>,
) -> Result<Json<CardDiffResponse>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let missing = || Spec002ApiError::not_found(format!("Change set '{change_set_id}' not found"));
    let csid = change_set_id_of(change_set_id.clone()).ok_or_else(missing)?;
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| {
            let (sid, csid) = (&sid, &csid);
            async move {
                let db = store.db();
                if !session_here(db, sid).await? {
                    return Ok(None);
                }
                let record = one_change_set(db, sid, csid).await?;
                Ok(Some((store.paths().clone(), record)))
            }
        })
        .await?;
    let (paths, record) = found.into_write_result(format!("Session '{sid}' not found"))?;
    let record = record.ok_or_else(missing)?;
    let file = paths.session_change_file(&sid, &record.id);
    let kept = match (record.diff, file) {
        (ChangeSetDiffState::Stored | ChangeSetDiffState::Cut, Some(file)) => {
            read_kept(&paths, &file).await
        }
        (ChangeSetDiffState::Unavailable, _) | (_, None) => None,
    };
    kept.map(Json).ok_or_else(|| {
        let (branch, from, head) = (&record.branch, &record.review_base_sha, &record.head_sha);
        Spec002ApiError::not_found(format!(
            "The diff of this change is no longer kept. Its commits are on {branch}: {from}..{head}."
        ))
    })
}

/// `?path=&commit=&start=&count=`: a window of a file's lines at one of a change set's commits.
#[derive(Debug, Deserialize)]
struct LinesQuery {
    path: String,
    commit: String,
    start: Option<u32>,
    count: Option<u32>,
}

/// A change set id that could name another file names none.
fn change_set_id_of(raw: String) -> Option<ChangeSetId> {
    (!raw.contains("..") && !raw.contains(['/', '\\'])).then(|| ChangeSetId::new(raw))
}

/// `POST …/change-sets/{id}/diff/lines`: a window of the lines of `path` at `commit`, which must
/// be where the change set's diff starts or ends (else 409), for a file of that change set (else
/// 404), in its folder while that folder is a Git repository of the session. The lines are read
/// from Git's objects, never the working tree: a path outside the folder is refused before Git is
/// asked, a link is never followed, a binary file is never read as text and a file over the cap is
/// refused, each with one sentence; the lines are masked as a stored diff's are.
async fn post_change_set_lines(
    State(state): State<AppState>,
    AxumPath((id, change_set_id)): AxumPath<(String, String)>,
    query: Result<Query<LinesQuery>, QueryRejection>,
) -> Result<Json<DiffLinesResponse>, Spec002ApiError> {
    let query = read_query(query)?;
    let Some(start) = query.start.filter(|s| *s > 0) else {
        return Err(bad("start", "bad_start", "Lines are counted from 1."));
    };
    let path = safe_path(&query.path)?;
    require_git().await?;
    let sid = SessionId::new(id);
    let missing = || Spec002ApiError::not_found(format!("Change set '{change_set_id}' not found"));
    let csid = change_set_id_of(change_set_id.clone()).ok_or_else(missing)?;
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| {
            let (sid, csid) = (&sid, &csid);
            async move {
                let db = store.db();
                let Some(session) = db.get_session(sid, None).await? else {
                    return Ok(None);
                };
                let record = one_change_set(db, sid, csid).await?;
                let folders = session_folders(&store, &session).await?;
                Ok(Some((store.paths().clone(), record, folders)))
            }
        })
        .await?;
    let (paths, record, folders) = found.into_write_result(format!("Session '{sid}' not found"))?;
    let record = record.ok_or_else(missing)?;
    if query.commit != record.review_base_sha && query.commit != record.head_sha {
        let why = "That commit is not where this change starts or ends; load its diff again.";
        return Err(refused("commit", "diff_changed", why.to_owned()));
    }
    if !change_lists(&paths, &record, path).await {
        return Err(Spec002ApiError::not_found(format!(
            "'{path}' is not a file of this change."
        )));
    }
    let repo = change_folder(folders, &record)?;
    let count = query.count.unwrap_or(MAX_WINDOW_LINES);
    let lines = file_lines(
        &repo.path,
        &query.commit,
        path,
        (start, count),
        &mask_secrets,
    );
    let mut lines = lines.await.map_err(git_err)?;
    mask_lines(&mut lines.lines, &mask_secrets);
    Ok(Json(lines))
}

/// Whether `path` is a file of the change set: listed in its summary, or in its stored diff by
/// its path or the path it had before a rename.
async fn change_lists(paths: &WorkspacePaths, record: &ChangeSetRecord, path: &str) -> bool {
    if record.summary.files.iter().any(|f| f.path == path) {
        return true;
    }
    let file = paths.session_change_file(&record.session_id, &record.id);
    let kept = match (&record.diff, file) {
        (ChangeSetDiffState::Stored | ChangeSetDiffState::Cut, Some(file)) => {
            read_kept(paths, &file).await
        }
        (ChangeSetDiffState::Unavailable, _) | (_, None) => None,
    };
    kept.is_some_and(|diff| {
        (diff.files.iter()).any(|f| f.path == path || f.old_path.as_deref() == Some(path))
    })
}

/// The linked folder the change set was recorded in, while it is a Git repository of the session.
fn change_folder(
    folders: Vec<LinkedFolder>,
    record: &ChangeSetRecord,
) -> Result<LinkedFolder, Spec002ApiError> {
    let Some(folder) = folders.into_iter().find(|f| f.id == record.folder_id) else {
        return Err(Spec002ApiError::not_found(
            "The folder of this change is no longer a folder of this session.",
        ));
    };
    if !detect_git_repo_readonly(&folder.path) {
        let why = format!("The folder '{}' is not a Git repository.", folder.label);
        return Err(refused("folder", "not_a_git_repository", why));
    }
    Ok(folder)
}

/// Whether this workspace holds the session.
async fn session_here(db: &WorkspaceDb, sid: &SessionId) -> Result<bool, DaemonError> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE id = ?1")
        .bind(sid.as_str())
        .fetch_one(db.pool())
        .await?;
    Ok(count > 0)
}

/// One page of the session's change sets, narrowed by `query`, oldest first.
async fn page(
    db: &WorkspaceDb,
    sid: &SessionId,
    query: &ListQuery,
) -> Result<Vec<ChangeSetRecord>, DaemonError> {
    let limit = query.limit.unwrap_or(PAGE_MAX).clamp(1, PAGE_MAX);
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT record_json FROM change_sets WHERE session_id = ?1 \
         AND (?2 IS NULL OR turn_id = ?2) AND (?3 IS NULL OR round = ?3) \
         ORDER BY recorded_at_utc_ms, rowid LIMIT ?4 OFFSET ?5",
    )
    .bind(sid.as_str())
    .bind(query.turn_id.as_deref())
    .bind(query.round.map(i64::from))
    .bind(i64::from(limit))
    .bind(i64::from(query.offset.unwrap_or(0)))
    .fetch_all(db.pool())
    .await?;
    (rows.iter())
        .map(|json| Ok(serde_json::from_str(json)?))
        .collect()
}

/// The session's change set `id`; `None` when the session has none of that id.
async fn one_change_set(
    db: &WorkspaceDb,
    sid: &SessionId,
    id: &ChangeSetId,
) -> Result<Option<ChangeSetRecord>, DaemonError> {
    let json: Option<String> =
        sqlx::query_scalar("SELECT record_json FROM change_sets WHERE session_id = ?1 AND id = ?2")
            .bind(sid.as_str())
            .bind(id.as_str())
            .fetch_optional(db.pool())
            .await?;
    Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
}

/// `rows` with the delivery of their folder that lists each, and whether it was taken back.
fn entries(rows: Vec<ChangeSetRecord>, deliveries: &[DeliveryRecord]) -> Vec<ChangeSetEntry> {
    let mut brought = BTreeMap::new();
    for row in &rows {
        (brought.entry(row.folder_id.clone()))
            .or_insert_with(|| delivered_change_sets(deliveries, &row.folder_id));
    }
    (rows.into_iter())
        .map(|record| {
            let found = (brought.get(&record.folder_id)).and_then(|of| of.get(&record.id));
            ChangeSetEntry {
                delivery_id: found.map(|(delivery, _)| delivery.clone()),
                taken_back: found.and_then(|(_, back)| back.then_some(true)),
                record,
            }
        })
        .collect()
}

/// The diff stored at `file`, read only when it is a plain file of at most
/// [`CHANGE_SET_FILE_MAX_BYTES`] reached through no link from `.prometheon` down, and parses.
async fn read_kept(paths: &WorkspacePaths, file: &Path) -> Option<CardDiffResponse> {
    let bytes = read_kept_bytes(paths, file, CHANGE_SET_FILE_MAX_BYTES).await?;
    let mut diff: CardDiffResponse = serde_json::from_slice(&bytes).ok()?;
    diff.from_saved_artifact = true;
    Some(diff)
}

/// The bytes stored at `file`, read only when it is a plain file of at most `max` bytes reached
/// through no link from `.prometheon` down.
pub(crate) async fn read_kept_bytes(
    paths: &WorkspacePaths,
    file: &Path,
    max: u64,
) -> Option<Vec<u8>> {
    for at in (file.ancestors()).take_while(|at| at.starts_with(&paths.root)) {
        let meta = tokio::fs::symlink_metadata(at).await.ok()?;
        if meta.file_type().is_symlink() || (at == file && (!meta.is_file() || meta.len() > max)) {
            return None;
        }
    }
    let mut bytes = Vec::new();
    let open = tokio::fs::File::open(file).await.ok()?;
    open.take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    (u64::try_from(bytes.len()).ok()? <= max).then_some(bytes)
}

/// Removes the session's stored diffs with their folder, never through a link
/// ([`remove_inside`]). A failure is logged: the session is gone all the same.
pub(crate) async fn remove_session_changes(paths: &WorkspacePaths, sid: &SessionId) {
    let Some(dir) = paths.session_changes_dir(sid) else {
        return;
    };
    let owned = paths.clone();
    let removed = tokio::task::spawn_blocking(move || remove_inside(&owned, &dir)).await;
    let failed = match removed {
        Ok(Ok(())) => return,
        Ok(Err(err)) => err,
        Err(err) => err.to_string(),
    };
    tracing::warn!(session = %sid, error = %failed, "a deleted session's changes were not removed");
}
