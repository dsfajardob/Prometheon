#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Inline diff review comments under a session's card (COMMENT-02): list (re-anchored read-only),
//! create draft, edit body or toggle Open/Resolved, and delete.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::StatusCode,
    routing::{get, patch},
};
use flow_contracts::{
    AssetCatalogId, CardId, MediaCommentAnchor, NewReviewComment, ReviewComment,
    ReviewCommentAnchorStatus, ReviewCommentId, ReviewCommentPatch, ReviewCommentState, Session,
    SessionCard, SessionId, now_utc_ms,
};
use flow_engine::{media_review::validate_media_anchor, session_engine::lifecycle::is_ended};

use crate::{
    definitions::ensure_no_secret,
    delivery_routes::refused,
    diff_routes::{bad, default_comment_folder_id, reanchor_card_comments, safe_path},
    error::Spec002ApiError,
    routes::AppState,
    session_driver::session_folders,
    sessions_routes::find_session_store_for_write,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

/// Maximum length of a review comment body in Unicode scalar values (characters).
pub(crate) const MAX_COMMENT_BODY_CHARS: usize = 4_000;
/// Maximum length of a review comment file path in Unicode scalar values (characters).
pub(crate) const MAX_COMMENT_PATH_CHARS: usize = 1_024;
/// Maximum inclusive number of lines one review comment may span.
pub(crate) const MAX_COMMENT_RANGE_LINES: u32 = 200;
/// Maximum number of review comments held on a single card.
pub(crate) const MAX_COMMENTS_PER_CARD: u64 = 200;

pub fn card_comments_router() -> Router<AppState> {
    Router::new()
        .route(
            "/sessions/{id}/cards/{card_id}/comments",
            get(list_comments).post(create_comment),
        )
        .route(
            "/sessions/{id}/cards/{card_id}/comments/{comment_id}",
            patch(patch_comment).delete(delete_comment),
        )
}

async fn find_card_readonly(
    state: &AppState,
    session_id: &SessionId,
    card_id: &CardId,
) -> ApiResult<(Arc<WorkspaceStore>, Session, SessionCard)> {
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let sid = session_id.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                Ok(store
                    .db()
                    .get_session(&sid, project)
                    .await?
                    .map(|s| (store, s)))
            }
        })
        .await?;
    let (store, session) = found.into_write_result(format!("Session '{session_id}' not found"))?;
    let Some(card) = session.cards.iter().find(|c| &c.id == card_id).cloned() else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };
    Ok((store, session, card))
}

async fn find_card_for_write(
    state: &AppState,
    session_id: &SessionId,
    card_id: &CardId,
) -> ApiResult<(Arc<WorkspaceStore>, Session, SessionCard)> {
    let (store, session) = find_session_store_for_write(state, session_id).await?;
    let Some(card) = session.cards.iter().find(|c| &c.id == card_id).cloned() else {
        return Err(Spec002ApiError::not_found(format!(
            "Card '{card_id}' not found in session '{session_id}'"
        )));
    };
    if is_ended(session.status) {
        return Err(refused(
            "session",
            "session_ended",
            "The session has ended.".to_owned(),
        ));
    }
    Ok((store, session, card))
}

fn validate_body(body: &str) -> ApiResult<()> {
    if body.trim().is_empty() {
        return Err(bad("body", "empty_body", "Comment body must not be empty."));
    }
    if body.chars().count() > MAX_COMMENT_BODY_CHARS {
        return Err(bad(
            "body",
            "body_too_long",
            "Comment body must be at most 4,000 characters.",
        ));
    }
    if let Err(mut err) = ensure_no_secret(&body) {
        err.field = "body".to_owned();
        return Err(Spec002ApiError::from(err));
    }
    Ok(())
}

fn validate_path(path: &str) -> ApiResult<()> {
    if path.chars().count() > MAX_COMMENT_PATH_CHARS {
        return Err(bad(
            "path",
            "path_too_long",
            "File path must be at most 1,024 characters.",
        ));
    }
    if path.chars().any(char::is_control) {
        return Err(bad(
            "path",
            "path_control_char",
            "File path must not contain control characters.",
        ));
    }
    safe_path(path)?;
    if let Err(mut err) = ensure_no_secret(&path) {
        err.field = "path".to_owned();
        return Err(Spec002ApiError::from(err));
    }
    Ok(())
}

fn validate_asset_id(asset_id: &AssetCatalogId) -> ApiResult<()> {
    let raw = asset_id.as_str();
    if raw.trim().is_empty() {
        return Err(bad(
            "asset_id",
            "empty_asset_id",
            "Asset ID must not be empty.",
        ));
    }
    if raw.chars().any(char::is_control) {
        return Err(bad(
            "asset_id",
            "asset_id_control_char",
            "Asset ID must not contain control characters.",
        ));
    }
    if let Err(mut err) = ensure_no_secret(&raw) {
        err.field = "asset_id".to_owned();
        return Err(Spec002ApiError::from(err));
    }
    Ok(())
}

fn validate_media_comment_anchor(anchor: &MediaCommentAnchor) -> ApiResult<()> {
    if let Err(field_err) = validate_media_anchor(anchor) {
        return Err(Spec002ApiError::unprocessable(
            field_err.message.clone(),
            vec![field_err],
        ));
    }
    if let Err(mut err) = ensure_no_secret(anchor) {
        if err.field.is_empty() {
            err.field = "media_anchor".to_owned();
        } else if !err.field.starts_with("media_anchor") {
            err.field = format!("media_anchor.{}", err.field);
        }
        return Err(Spec002ApiError::from(err));
    }
    Ok(())
}

/// `GET /api/sessions/{id}/cards/{card_id}/comments`: lists the card's comments re-anchored
/// against the head of the card's branch. Read-only: writes nothing.
async fn list_comments(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
) -> ApiResult<Json<Vec<ReviewComment>>> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id));
    let (store, session, card) = find_card_readonly(&state, &session_id, &card_id).await?;
    let comments = store
        .db()
        .list_review_comments(&session_id, &card_id)
        .await?;
    let reanchored = reanchor_card_comments(&store, &session, &card, &comments).await?;
    Ok(Json(reanchored))
}

/// `POST /api/sessions/{id}/cards/{card_id}/comments`: stores a new Draft inline review comment.
async fn create_comment(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
    Json(req): Json<NewReviewComment>,
) -> ApiResult<(StatusCode, Json<ReviewComment>)> {
    let (session_id, card_id) = (SessionId::new(id), CardId::new(card_id));
    let (store, session, card) = find_card_for_write(&state, &session_id, &card_id).await?;
    validate_body(&req.body)?;
    validate_path(&req.path)?;
    if req.commit_sha.trim().is_empty() {
        return Err(bad(
            "commit_sha",
            "empty_commit_sha",
            "Commit SHA must not be empty.",
        ));
    }
    if let Err(mut err) = ensure_no_secret(&req.commit_sha) {
        err.field = "commit_sha".to_owned();
        return Err(Spec002ApiError::from(err));
    }
    if let Some(ref asset_id) = req.asset_id {
        validate_asset_id(asset_id)?;
    }
    let (start_line, end_line, line_text) = match req.media_anchor.as_ref() {
        Some(anchor) => {
            validate_media_comment_anchor(anchor)?;
            (0, 0, String::new())
        }
        None => {
            if req.start_line == 0 {
                return Err(bad(
                    "start_line",
                    "invalid_line",
                    "Lines are counted from 1.",
                ));
            }
            if req.end_line < req.start_line {
                return Err(bad(
                    "end_line",
                    "invalid_line_range",
                    "End line must be at least start line.",
                ));
            }
            let expected_lines = u64::from(req.end_line) - u64::from(req.start_line) + 1;
            if expected_lines > u64::from(MAX_COMMENT_RANGE_LINES) {
                return Err(bad(
                    "end_line",
                    "line_range_too_large",
                    "A comment can cover at most 200 lines.",
                ));
            }
            if req.line_text.trim().is_empty() {
                return Err(bad(
                    "line_text",
                    "empty_line_text",
                    "Quoted lines must not be empty.",
                ));
            }
            let quoted_lines = u64::try_from(req.line_text.split('\n').count()).unwrap_or(u64::MAX);
            if quoted_lines != expected_lines {
                return Err(bad(
                    "line_text",
                    "line_text_count_mismatch",
                    "Quoted lines must match the selected line range.",
                ));
            }
            (req.start_line, req.end_line, req.line_text)
        }
    };
    let folder_id = match req.folder_id {
        Some(fid) => {
            let folders = session_folders(&store, &session).await?;
            if !folders.iter().any(|f| f.id == fid) {
                return Err(Spec002ApiError::not_found(
                    "That folder is not a folder of this session.",
                ));
            }
            fid
        }
        None => default_comment_folder_id(&store, &session, &card).await?,
    };
    let now = now_utc_ms();
    let comment = ReviewComment {
        id: ReviewCommentId::generate(),
        session_id,
        card_id,
        folder_id,
        commit_sha: req.commit_sha,
        path: req.path,
        side: req.side,
        start_line,
        end_line,
        line_text,
        body: req.body,
        state: ReviewCommentState::Draft,
        developer_answer: None,
        anchor_status: ReviewCommentAnchorStatus::Anchored,
        created_at_ms: now,
        updated_at_ms: now,
        asset_id: req.asset_id,
        media_anchor: req.media_anchor,
    };
    if !store
        .db()
        .insert_review_comment_capped(&comment, MAX_COMMENTS_PER_CARD)
        .await?
    {
        return Err(refused(
            "comments",
            "too_many_comments",
            format!(
                "This card already has {MAX_COMMENTS_PER_CARD} comments; delete one before adding another."
            ),
        ));
    }
    Ok((StatusCode::CREATED, Json(comment)))
}

/// `PATCH /api/sessions/{id}/cards/{card_id}/comments/{comment_id}`: edits body and/or toggles
/// state between Open and Resolved (Drafts become Open only by a send back).
async fn patch_comment(
    State(state): State<AppState>,
    AxumPath((id, card_id, comment_id)): AxumPath<(String, String, String)>,
    Json(patch): Json<ReviewCommentPatch>,
) -> ApiResult<Json<ReviewComment>> {
    let (session_id, card_id, comment_id) = (
        SessionId::new(id),
        CardId::new(card_id),
        ReviewCommentId::new(comment_id),
    );
    let (store, _, _) = find_card_for_write(&state, &session_id, &card_id).await?;
    let existing = store
        .db()
        .list_review_comments(&session_id, &card_id)
        .await?
        .into_iter()
        .find(|c| c.id == comment_id);
    let Some(existing) = existing else {
        return Err(Spec002ApiError::not_found(format!(
            "Comment '{comment_id}' not found"
        )));
    };
    if let Some(ref body) = patch.body {
        validate_body(body)?;
    }
    if let Some(next_state) = patch.state {
        let allowed = matches!(
            (existing.state, next_state),
            (
                ReviewCommentState::Open | ReviewCommentState::Resolved,
                ReviewCommentState::Open | ReviewCommentState::Resolved,
            )
        );
        if !allowed {
            return Err(bad(
                "state",
                "invalid_state_transition",
                "Comment state can only change between Open and Resolved; drafts become Open when the card is sent back.",
            ));
        }
    }
    let updated = store
        .db()
        .update_review_comment(
            &session_id,
            &card_id,
            &comment_id,
            patch.body.as_deref(),
            patch.state,
            now_utc_ms(),
        )
        .await?;
    let Some(updated) = updated else {
        return Err(Spec002ApiError::not_found(format!(
            "Comment '{comment_id}' not found"
        )));
    };
    Ok(Json(updated))
}

/// `DELETE /api/sessions/{id}/cards/{card_id}/comments/{comment_id}`: deletes one comment.
async fn delete_comment(
    State(state): State<AppState>,
    AxumPath((id, card_id, comment_id)): AxumPath<(String, String, String)>,
) -> ApiResult<StatusCode> {
    let (session_id, card_id, comment_id) = (
        SessionId::new(id),
        CardId::new(card_id),
        ReviewCommentId::new(comment_id),
    );
    let (store, _, _) = find_card_for_write(&state, &session_id, &card_id).await?;
    let deleted = store
        .db()
        .delete_review_comment(&session_id, &card_id, &comment_id)
        .await?;
    if !deleted {
        return Err(Spec002ApiError::not_found(format!(
            "Comment '{comment_id}' not found"
        )));
    }
    Ok(StatusCode::NO_CONTENT)
}
