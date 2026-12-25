#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Inline review comments on a step's change in one round (CHANGES-04D), beside a card's
//! (`card_comments_routes`, whose checks, bounds and bodies they share): list, create a Draft on
//! a commit one of that step's change sets of that round ends at, edit its body or move it
//! between Open and Resolved, delete it. The list reads the store opened read-only and answers
//! the stored positions: no process, no lock, no write (a step's comments are re-anchored when
//! its next change set is recorded, never in a GET).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, Query, State, rejection::QueryRejection},
    http::StatusCode,
    routing::{get, patch},
};
use flow_contracts::{
    NewReviewComment, ReviewComment, ReviewCommentId, ReviewCommentPatch, SessionId, TurnId,
};
use serde::Deserialize;

use crate::{
    WorkspaceDb,
    card_comments_routes::{
        check_new_comment, delete_subject_comment, draft_comment, insert_capped,
        patch_subject_comment, refuse_ended,
    },
    diff_routes::bad,
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    sessions_db::CommentSubject,
    sessions_routes::find_session_store_for_write,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn step_comments_router() -> Router<AppState> {
    Router::new()
        .route(
            "/sessions/{id}/turns/{turn_id}/comments",
            get(list_comments).post(create_comment),
        )
        .route(
            "/sessions/{id}/turns/{turn_id}/comments/{comment_id}",
            patch(patch_comment).delete(delete_comment),
        )
}

/// `?round=`: the round of the step the comments are on.
#[derive(Debug, Deserialize)]
struct RoundQuery {
    round: u32,
}

/// The round asked; a missing or unreadable one answers 422 naming `round`.
fn round_of(query: Result<Query<RoundQuery>, QueryRejection>) -> ApiResult<u32> {
    (query.map(|Query(q)| q.round)).map_err(|r| bad("round", "bad_round", &r.body_text()))
}

/// The session's store for a write; refused once the session ended, as a card's comments are.
async fn store_for_write(state: &AppState, sid: &SessionId) -> ApiResult<Arc<WorkspaceStore>> {
    let (store, session) = find_session_store_for_write(state, sid).await?;
    refuse_ended(&session)?;
    Ok(store)
}

/// The folder and the commit of each change set the step left in `round`.
async fn change_heads(
    db: &WorkspaceDb,
    sid: &SessionId,
    turn_id: &TurnId,
    round: u32,
) -> Result<Vec<(String, String)>, DaemonError> {
    let heads = sqlx::query_as(
        "SELECT folder_id, head_sha FROM change_sets
         WHERE session_id = ?1 AND turn_id = ?2 AND round = ?3",
    )
    .bind(sid.as_str())
    .bind(turn_id.as_str())
    .bind(i64::from(round))
    .fetch_all(db.pool())
    .await?;
    Ok(heads)
}

/// `GET /api/sessions/{id}/turns/{turn_id}/comments?round=`: the step's comments of that round,
/// as stored. Read-only: writes nothing and starts nothing.
async fn list_comments(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
    query: Result<Query<RoundQuery>, QueryRejection>,
) -> ApiResult<Json<Vec<ReviewComment>>> {
    let (sid, turn_id, round) = (SessionId::new(id), TurnId::new(turn_id), round_of(query)?);
    let found = (state.workspaces)
        .search(&state.db, false, |_, store| {
            let (sid, turn_id) = (&sid, &turn_id);
            async move {
                let db = store.db();
                if db.get_session(sid, None).await?.is_none() {
                    return Ok(None);
                }
                let subject = CommentSubject::Step { turn_id, round };
                Ok(Some(db.list_review_comments(sid, subject).await?))
            }
        })
        .await?;
    let comments = found.into_write_result(format!("Session '{sid}' not found"))?;
    Ok(Json(comments))
}

/// `POST /api/sessions/{id}/turns/{turn_id}/comments?round=`: stores a new Draft on a commit the
/// step put on the session branch in that round (the head of one of its change sets).
async fn create_comment(
    State(state): State<AppState>,
    AxumPath((id, turn_id)): AxumPath<(String, String)>,
    query: Result<Query<RoundQuery>, QueryRejection>,
    Json(req): Json<NewReviewComment>,
) -> ApiResult<(StatusCode, Json<ReviewComment>)> {
    let (sid, turn_id, round) = (SessionId::new(id), TurnId::new(turn_id), round_of(query)?);
    let store = store_for_write(&state, &sid).await?;
    check_new_comment(&req)?;
    let heads = change_heads(store.db(), &sid, &turn_id, round).await?;
    if heads.is_empty() {
        return Err(Spec002ApiError::not_found(format!(
            "Step '{turn_id}' has no change in round {round} to comment on."
        )));
    }
    let ours = |(folder, head): &(String, String)| {
        *head == req.commit_sha && (req.folder_id.as_ref()).is_none_or(|asked| asked == folder)
    };
    let Some((folder_id, _)) = heads.into_iter().find(ours) else {
        return Err(bad(
            "commit_sha",
            "commit_not_of_step",
            "The comment names a commit this step did not make in this round.",
        ));
    };
    let comment = ReviewComment {
        turn_id: Some(turn_id),
        round: Some(round),
        ..draft_comment(sid, req, folder_id)
    };
    insert_capped(&store, &comment, "step").await?;
    Ok((StatusCode::CREATED, Json(comment)))
}

/// `PATCH /api/sessions/{id}/turns/{turn_id}/comments/{comment_id}?round=`: edits the body
/// and/or moves the state between Open and Resolved, as a card's comment.
async fn patch_comment(
    State(state): State<AppState>,
    AxumPath((id, turn_id, comment_id)): AxumPath<(String, String, String)>,
    query: Result<Query<RoundQuery>, QueryRejection>,
    Json(patch): Json<ReviewCommentPatch>,
) -> ApiResult<Json<ReviewComment>> {
    let (sid, turn_id, round) = (SessionId::new(id), TurnId::new(turn_id), round_of(query)?);
    let store = store_for_write(&state, &sid).await?;
    let subject = CommentSubject::Step {
        turn_id: &turn_id,
        round,
    };
    let comment_id = ReviewCommentId::new(comment_id);
    let updated = patch_subject_comment(&store, &sid, subject, &comment_id, patch).await?;
    Ok(Json(updated))
}

/// `DELETE /api/sessions/{id}/turns/{turn_id}/comments/{comment_id}?round=`: deletes one comment.
async fn delete_comment(
    State(state): State<AppState>,
    AxumPath((id, turn_id, comment_id)): AxumPath<(String, String, String)>,
    query: Result<Query<RoundQuery>, QueryRejection>,
) -> ApiResult<StatusCode> {
    let (sid, turn_id, round) = (SessionId::new(id), TurnId::new(turn_id), round_of(query)?);
    let store = store_for_write(&state, &sid).await?;
    let subject = CommentSubject::Step {
        turn_id: &turn_id,
        round,
    };
    let comment_id = ReviewCommentId::new(comment_id);
    delete_subject_comment(&store, &sid, subject, &comment_id).await?;
    Ok(StatusCode::NO_CONTENT)
}
