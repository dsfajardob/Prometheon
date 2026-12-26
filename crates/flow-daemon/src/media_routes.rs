//! Media review routes (EPC-015 FTR-MEDIA): zero-regeneration candidate swap at an open card
//! gate, read-only asset diff-pair resolution, and bounded `<=200 KiB` session report manifests.

use std::path::{Path, PathBuf};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    routing::{get, post},
};
use flow_contracts::{
    Actor, AssetCatalogRecord, AssetDiffPair, AssetDiffSide, AssetKind, AssetMadeBy, AssetStore,
    Blake3Hash, CandidateSwap, CardId, CardKind, EventStore, GateDecision, GateDecisionRecord,
    MediaCommentAnchor, NewEvent, REPORT_ASSETS_MAX, REPORT_INLINE_ASSET_MAX_BYTES,
    REPORT_INLINE_TOTAL_MAX_BYTES, ReviewComment, ReviewCommentAnchorStatus, ReviewCommentId,
    ReviewCommentSide, ReviewCommentState, SVG_DIFF_TEXT_MAX_BYTES, SelectCandidateRequest,
    SelectCandidateResponse, Session, SessionEvent, SessionId, SessionReportAssetManifest,
    card_branch_name, now_utc_ms, session_branch_name,
};
use flow_engine::{
    asset_measures::read_measures,
    asset_probe::probe_file_type,
    asset_worker::{AssetRefusal, retake_candidate},
    evaluate_gate_decision, mask_secrets,
    media_review::{
        ReportAssetInput, build_report_asset_manifest, is_passive_raster_image_mime,
        validate_media_anchor,
    },
    pick_checkpoint,
    session_engine::lifecycle::is_ended,
};
use flow_git_cas::{file_raw, git_raw_below};
use tokio::io::AsyncReadExt;

use crate::{
    asset_catalog_db::record_place_key,
    asset_catalog_routes::{asset_of, session_store, session_store_and_session},
    card_comments_routes::{MAX_COMMENT_BODY_CHARS, MAX_COMMENTS_PER_CARD},
    definitions::ensure_no_secret,
    delivery_routes::refused,
    diff_routes::{bad, default_comment_folder_id, safe_path},
    error::{DaemonError, Spec002ApiError},
    folder_probe::{branch_head_readonly, detect_git_branch_in_dir, detect_git_repo_readonly},
    routes::AppState,
    sessions_db::gate_closed_by,
    sessions_routes::{find_session_store_for_write, wake_driver},
    workspace_stores::WorkspaceStore,
};

pub fn media_router() -> Router<AppState> {
    Router::new()
        .route(
            "/sessions/{id}/cards/{card_id}/select-candidate",
            post(select_candidate),
        )
        .route(
            "/sessions/{id}/assets/report-manifest",
            get(session_report_manifest),
        )
        .route(
            "/sessions/{id}/assets/{asset_id}/diff-pair",
            get(asset_diff_pair),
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
    retake_candidate(&taken, req.candidate_index).map_err(|err| {
        let code = if matches!(err, AssetRefusal::CandidateOfOtherType { .. }) {
            "candidate_of_other_type"
        } else {
            "no_such_candidate"
        };
        bad("candidate_index", code, &err.to_string())
    })?;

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

    // The pick runs again only the card's unit of the step that made the file, which puts the
    // picked file in place and starts no CLI; the card's other per-card steps keep the attempt
    // that passed (a send back at the card's own gate would run them all again).
    let now = now_utc_ms();
    let unit_card = (card.kind != Some(CardKind::Integration)).then_some(&cid);
    let cps = db.list_checkpoints(&sid).await?;
    let pending = (asset.turn_id.as_ref())
        .and_then(|turn| pick_checkpoint(turn, unit_card, &cps, session.current_round, now))
        .ok_or_else(|| {
            refused(
                "asset_id",
                "step_not_passed",
                "The step that made this file has not passed this round.".into(),
            )
        })?;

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

    let comment_id = ReviewCommentId::generate();
    let comment = ReviewComment {
        id: comment_id.clone(),
        session_id: sid.clone(),
        card_id: Some(cid.clone()),
        turn_id: None,
        round: None,
        folder_id,
        commit_sha,
        path: asset.relative_path,
        side: ReviewCommentSide::New,
        start_line: 0,
        end_line: 0,
        line_text: String::new(),
        body: prose_note.unwrap_or_else(|| format!("Picked candidate {}", req.candidate_index + 1)),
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

    let record = GateDecisionRecord {
        gate_id: gate.gate_id.clone(),
        session_id: sid.clone(),
        version: gate.version,
        decision: decision.clone(),
        by: Actor::User,
        decided_at_utc_ms: now,
    };
    if db.decide_gate(&record, &[pending]).await?.is_some() {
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

fn is_svg_mime(mime: &str) -> bool {
    mime.split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("image/svg+xml")
}

fn is_commit_sha(commit: &str) -> bool {
    matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The SVG's text for a diff, cut at [`SVG_DIFF_TEXT_MAX_BYTES`], with key-shaped values masked
/// as in a card's diff.
fn bounded_svg_text(raw: &[u8]) -> Option<String> {
    let cap = usize::try_from(SVG_DIFF_TEXT_MAX_BYTES).unwrap_or(64 * 1024);
    let slice = &raw[..raw.len().min(cap)];
    let valid = match std::str::from_utf8(slice) {
        Ok(s) => s,
        Err(e) if raw.len() > cap && e.error_len().is_none() => {
            std::str::from_utf8(&slice[..e.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    Some(mask_secrets(valid).into_owned())
}

async fn read_blob_capped(
    store: &WorkspaceStore,
    hash: &Blake3Hash,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let path = store.asset_store().blob_path(hash).ok()?;
    let file = tokio::fs::File::open(&path).await.ok()?;
    let mut buf = Vec::with_capacity(usize::try_from(max_bytes).unwrap_or(0).min(64 * 1024));
    file.take(max_bytes).read_to_end(&mut buf).await.ok()?;
    Some(buf)
}

async fn side_from_record(store: &WorkspaceStore, r: &AssetCatalogRecord) -> AssetDiffSide {
    let svg_text = if is_svg_mime(&r.file.mime) {
        read_blob_capped(
            store,
            &r.file.hash,
            SVG_DIFF_TEXT_MAX_BYTES.saturating_add(4),
        )
        .await
        .as_deref()
        .and_then(bounded_svg_text)
    } else {
        None
    };
    AssetDiffSide {
        asset_id: Some(r.id.clone()),
        commit_sha: None,
        folder_id: r.folder_id.clone(),
        relative_path: r.relative_path.clone(),
        kind: r.file.kind,
        mime: r.file.mime.clone(),
        size_bytes: r.file.size_bytes,
        version: Some(r.version),
        measures: r.measures,
        svg_text,
    }
}

fn side_from_git_bytes(
    commit_sha: String,
    folder_id: Option<String>,
    relative_path: &str,
    bytes: &[u8],
) -> AssetDiffSide {
    let (kind, mime) = probe_file_type(bytes)
        .map_or((AssetKind::Binary, "application/octet-stream"), |p| {
            (p.kind, p.mime)
        });
    let size_bytes = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    AssetDiffSide {
        asset_id: None,
        commit_sha: Some(commit_sha),
        folder_id,
        relative_path: relative_path.to_owned(),
        kind,
        mime: mime.to_owned(),
        size_bytes,
        version: None,
        measures: read_measures(mime, bytes, &[], size_bytes),
        svg_text: is_svg_mime(mime).then(|| bounded_svg_text(bytes)).flatten(),
    }
}

async fn git_ro(repo: &Path, args: &[&str]) -> Option<String> {
    let full = [
        &["-c", "core.fsmonitor=false", "-c", "protocol.allow=never"][..],
        args,
    ]
    .concat();
    let out = git_raw_below(repo, full, None).await.ok()?;
    (out.code == Some(0)).then_some(out.stdout)
}

async fn blob_exists_at_commit(repo: &Path, commit: &str, path: &str) -> bool {
    if safe_path(path).is_err() || !is_commit_sha(commit) {
        return false;
    }
    let Some(out) = git_ro(
        repo,
        &["--literal-pathspecs", "ls-tree", "-z", commit, "--", path],
    )
    .await
    else {
        return false;
    };
    out.split('\0')
        .next()
        .and_then(|rec| rec.split_once('\t'))
        .is_some_and(|(m, p)| p == path && m.split_whitespace().nth(1) == Some("blob"))
}

async fn merge_base_commit(repo: &Path, a: &str, b: &str) -> Option<String> {
    if !is_commit_sha(a) || !is_commit_sha(b) {
        return None;
    }
    let sha = git_ro(repo, &["merge-base", a, b]).await?.trim().to_owned();
    is_commit_sha(&sha).then_some(sha)
}

async fn asset_folder_path(
    store: &WorkspaceStore,
    session: &Session,
    asset: &AssetCatalogRecord,
) -> Result<(Option<String>, PathBuf), Spec002ApiError> {
    let card_folder = asset.card_id.as_ref().and_then(|cid| {
        session
            .cards
            .iter()
            .find(|c| &c.id == cid)
            .and_then(|c| c.folder_id.clone())
    });
    if let Some(fid) = asset.folder_id.clone().or(card_folder) {
        let path = store
            .db()
            .get_linked_folder(&fid)
            .await?
            .map_or_else(|| store.paths().workspace_root.clone(), |f| f.path);
        return Ok((Some(fid), path));
    }
    let folders = store.db().list_linked_folders().await?;
    Ok(folders
        .iter()
        .find(|f| f.is_primary_output)
        .or_else(|| folders.first())
        .map_or_else(
            || (None, store.paths().workspace_root.clone()),
            |f| (Some(f.id.clone()), f.path.clone()),
        ))
}

#[derive(Default)]
struct GitDiffRefs {
    card_head: Option<String>,
    session_head: Option<String>,
    target_head: Option<String>,
    base_sha: Option<(String, bool)>,
}

async fn resolve_git_refs(
    repo: &Path,
    folder_id: Option<&str>,
    session: &Session,
    asset: &AssetCatalogRecord,
) -> GitDiffRefs {
    if !detect_git_repo_readonly(repo) {
        return GitDiffRefs::default();
    }
    let binding = session
        .folder_bindings
        .iter()
        .flatten()
        .find(|b| folder_id.is_none_or(|fid| b.folder_id == fid));
    let session_branch = binding
        .and_then(|b| b.session_branch.clone())
        .unwrap_or_else(|| session_branch_name(&session.id));
    let session_head = branch_head_readonly(repo, &session_branch);
    let target_head = binding
        .and_then(|b| b.target_branch.as_deref())
        .and_then(|b| branch_head_readonly(repo, b));

    if let Some(card) = asset
        .card_id
        .as_ref()
        .and_then(|cid| session.cards.iter().find(|c| &c.id == cid))
    {
        let commits = card
            .folder_commits
            .iter()
            .flatten()
            .find(|c| folder_id.is_none_or(|fid| c.folder_id == fid));
        let card_head = commits.and_then(|c| c.merged_head_sha.clone()).or_else(|| {
            card_branch_name(&session.id, &card.code).and_then(|b| branch_head_readonly(repo, &b))
        });
        let base_sha = if let Some(b) = commits.and_then(|c| c.merged_base_sha.clone()) {
            Some((b, false))
        } else if let (Some(sh), Some(ch)) = (session_head.as_deref(), card_head.as_deref()) {
            merge_base_commit(repo, sh, ch)
                .await
                .or_else(|| session_head.clone())
                .map(|s| (s, false))
        } else {
            session_head
                .clone()
                .or_else(|| target_head.clone())
                .map(|s| (s, false))
        };
        return GitDiffRefs {
            card_head,
            session_head,
            target_head,
            base_sha,
        };
    }

    let base_sha = match target_head.clone().or_else(|| session_head.clone()) {
        Some(s) => Some((s, false)),
        None => detect_git_branch_in_dir(repo)
            .await
            .and_then(|b| branch_head_readonly(repo, &b))
            .map(|s| (s, true)),
    };
    GitDiffRefs {
        card_head: None,
        session_head,
        target_head,
        base_sha,
    }
}

async fn asset_diff_pair(
    State(state): State<AppState>,
    AxumPath((id, asset_id)): AxumPath<(String, String)>,
) -> Result<Json<AssetDiffPair>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let (store, session) = session_store_and_session(&state, &sid).await?;
    let (asset, scene) = asset_of(&store, &sid, &asset_id).await?;
    let (place, db) = (record_place_key(&asset), store.db());
    let (folder_id, repo) = asset_folder_path(&store, &session, &asset).await?;
    let git_ok = scene.is_none() && safe_path(&asset.relative_path).is_ok();
    let refs = if git_ok {
        resolve_git_refs(&repo, folder_id.as_deref(), &session, &asset).await
    } else {
        GitDiffRefs::default()
    };

    if git_ok
        && db
            .latest_kept_at(&place, &asset.relative_path)
            .await?
            .is_some_and(|l| l.id == asset.id)
    {
        let removed_on_card = match refs.card_head.as_deref() {
            Some(h) => !blob_exists_at_commit(&repo, h, &asset.relative_path).await,
            None => false,
        };
        let removed_on_session = match (refs.session_head.as_deref(), refs.target_head.as_deref()) {
            (Some(sh), Some(th)) if asset.card_id.is_none() && sh != th => {
                blob_exists_at_commit(&repo, th, &asset.relative_path).await
                    && !blob_exists_at_commit(&repo, sh, &asset.relative_path).await
            }
            _ => false,
        };
        if removed_on_card || removed_on_session {
            return Ok(Json(AssetDiffPair::Removed {
                before: side_from_record(&store, &asset).await,
            }));
        }
    }

    let after = side_from_record(&store, &asset).await;
    if let Some(prev) = db
        .previous_asset_version(&place, &asset.relative_path, asset.version)
        .await?
    {
        return Ok(Json(AssetDiffPair::Modified {
            before: side_from_record(&store, &prev).await,
            after,
        }));
    }
    if git_ok
        && let Some((base_sha, fallback_head)) = refs.base_sha
        && let Ok(bytes) = file_raw(&repo, &base_sha, &asset.relative_path).await
        && (!fallback_head || blake3::hash(&bytes).to_hex().as_str() != asset.file.hash.as_str())
    {
        return Ok(Json(AssetDiffPair::Modified {
            before: side_from_git_bytes(base_sha, folder_id, &asset.relative_path, &bytes),
            after,
        }));
    }
    Ok(Json(AssetDiffPair::Added { after }))
}

async fn session_report_manifest(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<SessionReportAssetManifest>, Spec002ApiError> {
    let sid = SessionId::new(id);
    let store = session_store(&state, &sid).await?;
    let (records, has_more) = store
        .db()
        .list_session_assets_for_report(&sid, REPORT_ASSETS_MAX)
        .await?;
    let (mut remaining, mut payloads) = (
        REPORT_INLINE_TOTAL_MAX_BYTES,
        Vec::with_capacity(records.len()),
    );
    for record in &records {
        let ok = is_passive_raster_image_mime(&record.file.mime)
            && record.file.size_bytes <= REPORT_INLINE_ASSET_MAX_BYTES
            && record.file.size_bytes <= remaining;
        let raw = if ok {
            read_blob_capped(&store, &record.file.hash, REPORT_INLINE_ASSET_MAX_BYTES + 1)
                .await
                .filter(|b| {
                    u64::try_from(b.len()).unwrap_or(u64::MAX)
                        <= REPORT_INLINE_ASSET_MAX_BYTES.min(remaining)
                })
        } else {
            None
        };
        if let Some(bytes) = &raw {
            remaining = remaining.saturating_sub(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        }
        payloads.push(raw);
    }
    let inputs: Vec<_> = records
        .iter()
        .zip(&payloads)
        .map(|(record, bytes)| ReportAssetInput {
            record,
            bytes: bytes.as_deref(),
        })
        .collect();
    Ok(Json(build_report_asset_manifest(&inputs, has_more)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_svg_text_of_a_diff_masks_a_key() {
        let key = "ghp_123456789012345678901234567890123456";
        let svg = format!("<svg><text>{key}</text></svg>");
        let text = bounded_svg_text(svg.as_bytes()).unwrap_or_default();
        assert!(text.starts_with("<svg><text>"), "{text}");
        assert!(!text.contains(key), "{text}");
    }
}
