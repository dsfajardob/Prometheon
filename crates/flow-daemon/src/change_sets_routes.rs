#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Reading a session's change sets (CHANGES-04B): the rows a session's steps left, a page at a
//! time, oldest first, each with the delivery that brought it; and one change set's stored diff,
//! the masked `CardDiffResponse` its recorder wrote. Both GETs read the workspace store opened
//! read-only and that one file: no process, no lock, no write. A diff file that is gone, too large,
//! reached through a link or not valid JSON is never served: the answer names where the commits
//! are. Deleting a session removes its stored diffs with [`remove_session_changes`].

use std::{collections::BTreeMap, path::Path};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State},
    routing::get,
};
use flow_contracts::{
    CHANGE_SET_FILE_MAX_BYTES, CardDiffResponse, ChangeSetDiffState, ChangeSetEntry, ChangeSetId,
    ChangeSetRecord, ChangeSetsResponse, DeliveryRecord, SessionId, WorkspacePaths,
};
use flow_engine::session_engine::change_sets::delivered_change_sets;
use serde::Deserialize;
use tokio::io::AsyncReadExt as _;

use crate::{
    WorkspaceDb,
    error::{DaemonError, Spec002ApiError},
    round_compaction::remove_inside,
    routes::AppState,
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
    // An id that could name another file opens none.
    if change_set_id.contains("..") || change_set_id.contains(['/', '\\']) {
        return Err(missing());
    }
    let csid = ChangeSetId::new(change_set_id.clone());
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
