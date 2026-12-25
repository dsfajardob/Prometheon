//! Media review routes (EPC-015 FTR-MEDIA): zero-regeneration candidate swap at an open card gate.

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::post,
};
use flow_contracts::{
    Actor, AssetMadeBy, CandidateSwap, CardId, CardKind, EventStore, GateDecision,
    GateDecisionRecord, MediaCommentAnchor, NewEvent, OpenGate, ReviewComment,
    ReviewCommentAnchorStatus, ReviewCommentId, ReviewCommentSide, ReviewCommentState,
    SelectCandidateRequest, SelectCandidateResponse, SessionEvent, SessionId, now_utc_ms,
};
use flow_engine::{
    asset_worker::retake_candidate, evaluate_gate_decision, media_review::validate_media_anchor,
    send_back_checkpoints, session_engine::lifecycle::is_ended,
};

use crate::{
    card_comments_routes::{MAX_COMMENT_BODY_CHARS, MAX_COMMENTS_PER_CARD},
    definitions::ensure_no_secret,
    delivery_routes::refused,
    diff_routes::{bad, default_comment_folder_id, safe_path},
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    sessions_db::gate_closed_by,
    sessions_routes::{find_session_store_for_write, wake_driver},
};

pub fn media_router() -> Router<AppState> {
    Router::new().route(
        "/sessions/{id}/cards/{card_id}/select-candidate",
        post(select_candidate),
    )
}

fn check_no_secret(field: &str, text: &str) -> Result<(), Spec002ApiError> {
    ensure_no_secret(&text).map_err(|mut err| {
        err.field = field.to_owned();
        Spec002ApiError::from(err)
    })
}

async fn select_candidate(
    State(state): State<AppState>,
    AxumPath((id, card_id)): AxumPath<(String, String)>,
    Json(req): Json<SelectCandidateRequest>,
) -> Result<Json<SelectCandidateResponse>, Spec002ApiError> {
    let (sid, cid) = (SessionId::new(id), CardId::new(card_id));
    let (store, session) = find_session_store_for_write(&state, &sid).await?;
    let db = store.db();
    let card = session
        .cards
        .iter()
        .find(|c| c.id == cid)
        .cloned()
        .ok_or_else(|| Spec002ApiError::not_found(format!("Card '{cid}' not found")))?;
    if is_ended(session.status) {
        return Err(refused("session", "session_ended", "Session ended.".into()));
    }
    let raw_aid = req.asset_id.as_str();
    if raw_aid.trim().is_empty() || raw_aid.chars().any(char::is_control) {
        return Err(bad("asset_id", "invalid_asset_id", "Invalid asset ID."));
    }
    check_no_secret("asset_id", raw_aid)?;
    let prose_note = match req.note.as_deref() {
        Some(raw) if raw.chars().count() > MAX_COMMENT_BODY_CHARS => {
            return Err(bad("note", "body_too_long", "Note too long."));
        }
        Some(raw) => {
            check_no_secret("note", raw)?;
            (!raw.trim().is_empty()).then(|| raw.trim().to_owned())
        }
        None => None,
    };

    let (asset, scene) = db
        .get_catalog_asset(&req.asset_id)
        .await?
        .filter(|(a, _)| {
            a.session_id.as_ref() == Some(&sid) && a.card_id.as_ref().is_none_or(|c| c == &cid)
        })
        .ok_or_else(|| Spec002ApiError::not_found(format!("Asset '{}' not found", req.asset_id)))?;
    if scene.is_some() {
        return Err(bad("asset_id", "scene_not_supported", "No candidates."));
    }
    safe_path(&asset.relative_path)?;

    let AssetMadeBy::Try { try_id } = &asset.made_by else {
        return Err(bad("asset_id", "no_asset_try", "No asset try."));
    };
    let taken = db
        .get_asset_try(try_id)
        .await?
        .and_then(|t| t.taken)
        .ok_or_else(|| bad("asset_id", "no_asset_try", "No taken file."))?;
    retake_candidate(&taken, req.candidate_index)
        .map_err(|err| bad("candidate_index", "no_such_candidate", &err.to_string()))?;

    let anchor = MediaCommentAnchor::CandidateChoice {
        try_id: try_id.clone(),
        candidate_index: req.candidate_index,
    };
    validate_media_anchor(&anchor)
        .map_err(|fe| Spec002ApiError::unprocessable(fe.message.clone(), vec![fe]))?;

    let decision = GateDecision::SendBack {
        note: prose_note.clone().unwrap_or_default(),
    };
    let (gate, _) = db
        .list_gates(Some(&sid))
        .await?
        .into_iter()
        .rev()
        .find(|(g, open)| {
            *open && gate_closed_by(&session, g).is_none() && g.card_id.as_ref() == Some(&cid)
        })
        .ok_or_else(|| refused("gate", "no_open_card_gate", "No open card gate.".into()))?;
    if evaluate_gate_decision(&gate, true, gate.version, &decision).is_err() {
        return Err(refused(
            "gate",
            "wrong_gate_kind",
            "Wrong gate kind.".into(),
        ));
    }

    let folder_id = match asset.folder_id.clone() {
        Some(fid) => fid,
        None => default_comment_folder_id(&store, &session, &card).await?,
    };
    let commit_sha = card
        .folder_commits
        .iter()
        .flatten()
        .find(|c| c.folder_id == folder_id)
        .and_then(|c| c.merged_head_sha.clone())
        .unwrap_or_else(|| asset.run_id.as_str().to_owned());

    let (now, comment_id) = (now_utc_ms(), ReviewCommentId::generate());
    let comment = ReviewComment {
        id: comment_id.clone(),
        session_id: sid.clone(),
        card_id: cid.clone(),
        folder_id,
        commit_sha,
        path: asset.relative_path,
        side: ReviewCommentSide::New,
        start_line: 0,
        end_line: 0,
        line_text: String::new(),
        body: prose_note
            .unwrap_or_else(|| format!("Select candidate #{}", req.candidate_index + 1)),
        state: ReviewCommentState::Open,
        developer_answer: None,
        anchor_status: ReviewCommentAnchorStatus::Anchored,
        created_at_ms: now,
        updated_at_ms: now,
        asset_id: Some(asset.id.clone()),
        media_anchor: Some(anchor),
    };
    let swap = CandidateSwap {
        comment_id: comment_id.clone(),
        session_id: sid.clone(),
        card_id: cid.clone(),
        asset_id: asset.id,
        try_id: try_id.clone(),
        candidate_index: req.candidate_index,
        created_at_ms: now,
        applied_at_ms: None,
    };
    if !db
        .insert_candidate_swap_capped(&comment, &swap, MAX_COMMENTS_PER_CARD)
        .await?
    {
        return Err(refused(
            "comments",
            "too_many_comments",
            "Cap reached.".into(),
        ));
    }

    let cps = db.list_checkpoints(&sid).await?;
    let eff_card = (card.kind != Some(CardKind::Integration)).then_some(cid.clone());
    let eff_gate = OpenGate {
        card_id: eff_card,
        ..gate.clone()
    };
    let pending = send_back_checkpoints(&eff_gate, &cps, session.current_round, now);
    let record = GateDecisionRecord {
        gate_id: gate.gate_id.clone(),
        session_id: sid.clone(),
        version: gate.version,
        decision: decision.clone(),
        by: Actor::User,
        decided_at_utc_ms: now,
    };
    if db.decide_gate(&record, &pending).await?.is_some() {
        let _ = db.delete_review_comment(&sid, &cid, &comment_id).await;
        return Err(refused("gate", "gate_changed", "Gate changed.".into()));
    }
    let ev = SessionEvent::GateResolved {
        gate_id: gate.gate_id,
        decision,
        by: Actor::User,
        turn_id: gate.turn_id,
        version: Some(gate.version),
    };
    db.event_store()
        .append(NewEvent::session(sid.clone(), None, ev))
        .await
        .map_err(DaemonError::from)?;
    wake_driver(&state, &store, &sid).await;
    Ok(Json(SelectCandidateResponse { comment, swap }))
}
