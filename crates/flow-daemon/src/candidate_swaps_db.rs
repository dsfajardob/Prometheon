//! Candidate swaps (`pending_candidate_swaps`, HC8) and branch/worktree swap (MEDIA-03B).

use std::collections::BTreeMap;

use flow_contracts::{
    ASSET_FILE_MAX_BYTES, AssetCatalogId, AssetHandle, AssetMadeBy, AssetStore, AssetTaken,
    AssetTryId, CandidateSwap, CardId, FolderAccessMode, NodeId, ReviewComment, ReviewCommentId,
    Session, SessionCard, SessionId, TurnId, now_utc_ms,
};
use flow_engine::{
    asset_measures::read_measures,
    asset_paths::{FoundAtTarget, WritePlace, decide_asset_write},
    asset_worker::{AssetRefusal, retake_candidate},
};
use sqlx::Row;
use tokio::io::AsyncReadExt as _;

use crate::{
    WorkspaceDb, WorkspaceStore,
    asset_catalog_db::{CollectedFile, CollectedNodeRun, record_place_key},
    definitions::atomic_write_bytes,
    error::DaemonError,
    run_manager::RunManager,
    session_driver::session_folders,
    session_storage::checked,
};

pub(crate) enum CandidateSwapOutcome {
    None,
    CompleteWithoutCli(Option<(NodeId, AssetHandle)>),
    MaterializedForCli,
}

impl WorkspaceDb {
    pub async fn list_pending_candidate_swaps(
        &self,
        sid: &SessionId,
        cid: &CardId,
    ) -> Result<Vec<CandidateSwap>, DaemonError> {
        let sql = "SELECT comment_id, session_id, card_id, asset_id, try_id, candidate_index,
                          created_at_ms, applied_at_ms FROM pending_candidate_swaps
                   WHERE session_id = ?1 AND card_id = ?2 AND applied_at_ms IS NULL
                   ORDER BY created_at_ms ASC, rowid ASC";
        let rows = sqlx::query(sql)
            .bind(sid.as_str())
            .bind(cid.as_str())
            .fetch_all(self.pool())
            .await?;
        rows.iter()
            .map(|r| {
                Ok(CandidateSwap {
                    comment_id: ReviewCommentId::new(r.try_get::<String, _>("comment_id")?),
                    session_id: SessionId::new(r.try_get::<String, _>("session_id")?),
                    card_id: CardId::new(r.try_get::<String, _>("card_id")?),
                    asset_id: AssetCatalogId::new(r.try_get::<String, _>("asset_id")?),
                    try_id: AssetTryId::new(r.try_get::<String, _>("try_id")?),
                    candidate_index: u32::try_from(r.try_get::<i64, _>("candidate_index")?)
                        .unwrap_or(0),
                    created_at_ms: r.try_get("created_at_ms")?,
                    applied_at_ms: r.try_get("applied_at_ms")?,
                })
            })
            .collect()
    }

    pub async fn insert_candidate_swap_capped(
        &self,
        comment: &ReviewComment,
        s: &CandidateSwap,
        max: u64,
    ) -> Result<bool, DaemonError> {
        if !self.insert_review_comment_capped(comment, max).await? {
            return Ok(false);
        }
        let sql = "INSERT INTO pending_candidate_swaps (comment_id, session_id, card_id, asset_id,
                       try_id, candidate_index, created_at_ms, applied_at_ms)
                   VALUES (?1,?2,?3,?4,?5,?6,?7,?8)";
        let q = sqlx::query(sql)
            .bind(s.comment_id.as_str())
            .bind(s.session_id.as_str())
            .bind(s.card_id.as_str())
            .bind(s.asset_id.as_str())
            .bind(s.try_id.as_str())
            .bind(i64::from(s.candidate_index))
            .bind(s.created_at_ms)
            .bind(s.applied_at_ms);
        if let Err(err) = q.execute(self.pool()).await {
            let _ = self
                .delete_review_comment(&s.session_id, &s.card_id, &s.comment_id)
                .await;
            return Err(err.into());
        }
        Ok(true)
    }

    pub async fn mark_candidate_swap_applied(
        &self,
        s: &CandidateSwap,
        retaken: &AssetTaken,
        at_ms: i64,
    ) -> Result<(), DaemonError> {
        let taken_json = serde_json::to_string(retaken)?;
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("UPDATE asset_tries SET taken_json = ?1 WHERE id = ?2")
            .bind(&taken_json)
            .bind(s.try_id.as_str())
            .execute(&mut *tx)
            .await?;
        for sql in [
            "UPDATE pending_candidate_swaps SET applied_at_ms = ?1 WHERE comment_id = ?2 AND session_id = ?3 AND card_id = ?4",
            "UPDATE review_comments SET state = 'Resolved', updated_at_ms = ?1 WHERE id = ?2 AND session_id = ?3 AND card_id = ?4",
        ] {
            sqlx::query(sql)
                .bind(at_ms)
                .bind(s.comment_id.as_str())
                .bind(s.session_id.as_str())
                .bind(s.card_id.as_str())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// Applies the card's pending swaps: each picked candidate is written where the asset was kept
/// (committed on the card's branch in a Git folder), kept as the asset's next version, and its
/// comment resolved. A swap starts no CLI: the unit completes with the picked file even while
/// other comments stay open (they wait for the person's next send back). A pick takes no note;
/// only a unit sent back in words while a swap waits (`prose_note`) runs the CLI, with the
/// picked file in place.
pub(crate) async fn run_pending_candidate_swaps(
    (store, runs): (&WorkspaceStore, &RunManager),
    (sess, turn_id, card): (&Session, &TurnId, &SessionCard),
    swaps: &[CandidateSwap],
    prose_note: bool,
) -> Result<CandidateSwapOutcome, DaemonError> {
    if swaps.is_empty() {
        return Ok(CandidateSwapOutcome::None);
    }
    let (bad, db) = (DaemonError::BadRequest, store.db());
    let session = db
        .get_session(&sess.id, None)
        .await?
        .unwrap_or_else(|| sess.clone());
    let folders = session_folders(store, &session).await?;
    let root = &store.paths().workspace_root;
    let hook = crate::env_policy::workspace_hook_env(runs.data_dir(), root)
        .await
        .map_err(bad)?;
    let delivery = runs.delivery_driver().with_hook_env(hook);
    let mut last_file = None;

    for swap in swaps {
        let (asset, scene) = db
            .get_catalog_asset(&swap.asset_id)
            .await?
            .ok_or_else(|| bad(format!("Asset '{}' not found", swap.asset_id)))?;
        if scene.is_some() {
            return Err(bad("Scene assets do not support swaps.".into()));
        }
        let taken = db
            .get_asset_try(&swap.try_id)
            .await?
            .and_then(|t| t.taken)
            .ok_or_else(|| bad(format!("Asset try '{}' has no taken file", swap.try_id)))?;
        let retaken =
            retake_candidate(&taken, swap.candidate_index).map_err(|e| bad(e.to_string()))?;
        let mut cand = usize::try_from(swap.candidate_index)
            .ok()
            .and_then(|i| retaken.candidates.get(i).cloned())
            .ok_or_else(|| bad("Candidate missing".into()))?;
        cand.producer_node = asset.node_id.clone();

        let mut reader = store.asset_store().open_read(&cand.hash).await?;
        let mut bytes = Vec::new();
        (&mut reader)
            .take(ASSET_FILE_MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .await?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > ASSET_FILE_MAX_BYTES {
            return Err(bad(AssetRefusal::TooLarge.to_string()));
        }

        let folder = match asset.folder_id.as_deref() {
            Some(fid) => folders.iter().find(|f| f.id == fid),
            None => folders
                .iter()
                .find(|f| &f.path == root)
                .or_else(|| folders.first()),
        }
        .ok_or_else(|| bad("Target folder missing.".into()))?;
        if folder.access != FolderAccessMode::ReadWrite {
            return Err(bad(format!("Folder '{}' is read-only.", folder.label)));
        }
        let (write_dir, place, git_repo) = if folder.is_git_repo == Some(true) {
            let wt = store
                .paths()
                .card_worktree(&session.id, &folder.id, &card.id)
                .ok_or_else(|| bad("Card worktree missing".into()))?;
            (wt, WritePlace::AppCheckout, Some(folder.path.as_path()))
        } else {
            (folder.path.clone(), WritePlace::PersonsFolder, None)
        };
        let target = checked(&write_dir, &asset.relative_path)
            .await
            .map_err(bad)?;
        let found = match tokio::fs::symlink_metadata(&target).await {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => FoundAtTarget::Nothing,
            Ok(m) if m.is_file() => {
                let kept_here = if place == WritePlace::AppCheckout {
                    true
                } else if m.len() <= ASSET_FILE_MAX_BYTES
                    && let Ok(cur) = tokio::fs::read(&target).await
                {
                    let h = blake3::hash(&cur).to_hex().to_string();
                    h == asset.file.hash.as_str()
                        || db
                            .latest_kept_at(&record_place_key(&asset), &asset.relative_path)
                            .await?
                            .is_some_and(|k| k.file.hash.as_str() == h)
                        || db
                            .list_session_asset_tries(&session.id)
                            .await?
                            .iter()
                            .any(|t| {
                                t.taken.as_ref().is_some_and(|tk| {
                                    tk.relative_path == asset.relative_path
                                        && tk.candidates.iter().any(|c| c.hash.as_str() == h)
                                })
                            })
                } else {
                    false
                };
                FoundAtTarget::PlainFile { kept_here }
            }
            Ok(_) | Err(_) => FoundAtTarget::SomethingElse,
        };
        decide_asset_write(place, found, &asset.relative_path).map_err(|e| bad(e.to_string()))?;

        match git_repo {
            Some(repo) => {
                let files = BTreeMap::from([(asset.relative_path.clone(), bytes.clone())]);
                let msg = format!(
                    "{}: select candidate #{} for {}",
                    card.code,
                    swap.candidate_index + 1,
                    asset.relative_path
                );
                delivery
                    .commit_files_in_worktree(repo, &write_dir, &files, &msg)
                    .await?;
            }
            None => atomic_write_bytes(&target, &bytes).await?,
        }

        let head = &bytes[..bytes.len().min(256 * 1024)];
        let tail = if bytes.len() > 256 * 1024 {
            &bytes[bytes.len() - 64 * 1024..]
        } else {
            &[]
        };
        let run = CollectedNodeRun {
            session_id: Some(session.id.clone()),
            turn_id: Some(turn_id.clone()),
            card_id: Some(card.id.clone()),
            run_id: asset.run_id.clone(),
            node_id: asset.node_id.clone(),
            iteration: asset.iteration,
            invocation_id: asset.invocation_id.clone(),
            agent_id: asset.agent_id.clone(),
            folder_id: asset.folder_id.clone(),
        };
        let file = CollectedFile {
            relative_path: asset.relative_path,
            measures: read_measures(&cand.mime, head, tail, cand.size_bytes),
            file: cand.clone(),
            scene: None,
            description: asset.description.or_else(|| retaken.description.clone()),
            made_by: AssetMadeBy::Try {
                try_id: swap.try_id.clone(),
            },
            in_lfs: asset.in_lfs == Some(true),
        };
        db.keep_collected_assets(&run, vec![file]).await?;
        db.mark_candidate_swap_applied(swap, &retaken, now_utc_ms())
            .await?;
        last_file = Some((asset.node_id, cand));
    }
    Ok(if prose_note {
        CandidateSwapOutcome::MaterializedForCli
    } else {
        CandidateSwapOutcome::CompleteWithoutCli(last_file)
    })
}
