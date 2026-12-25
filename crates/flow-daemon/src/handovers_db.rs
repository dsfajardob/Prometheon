#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! What each child session handed the flow step that started it (`handovers`, HANDOVER-03), in
//! the workspace store (HC8). One row per child session, written once with the parent's
//! `session.handover_made` event in one transaction and announced after the commit; only the
//! note an agent writes as prose changes later. The app's note, the reason, the values and the
//! open items are stored with key-shaped values masked (HC2). A list holds at most
//! [`HANDOVERS_PAGE_MAX`] rows; a read works on a store opened read-only.

use std::{
    collections::BTreeSet,
    io,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

use flow_contracts::{
    AgentAttribution, BreakReason, FlowId, HANDOVER_NOTE_MAX_CHARS, HANDOVER_NOTE_TEXT_MAX_CHARS,
    HANDOVERS_PAGE_MAX, HandoverRecord, NewEvent, NodeId, RunId, SessionEvent, SessionId,
};
use flow_engine::{mask_json_text, mask_secrets};
use sqlx::{AssertSqlSafe, Row, sqlite::SqliteRow};

use crate::{db::WorkspaceDb, error::DaemonError, event_store::WorkspaceEventStore};

const SELECT: &str = "SELECT child_session_id, parent_session_id, top_session_id,
    parent_node_id, parent_round, parent_iteration, attempt, flow_id, status, reason,
    values_json, deliveries_json, assets_json, deterministic_note, open_items_json, note_text,
    note_attribution_json, created_at_utc_ms FROM handovers";

impl WorkspaceDb {
    /// The loop nodes that ended at their most passes (`MaxIterationsReached`) in the runs of
    /// the session `id`'s steps: the loops its handover says ended undecided.
    pub async fn loops_at_their_limit(
        &self,
        id: &SessionId,
    ) -> Result<BTreeSet<NodeId>, DaemonError> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT nr.node_id, nr.break_reason_json FROM node_runs nr
             JOIN session_checkpoints c
               ON c.session_id = ?1 AND json_valid(c.checkpoint_json)
              AND json_extract(c.checkpoint_json, '$.run_id') = nr.run_id
             WHERE nr.break_reason_json IS NOT NULL",
        )
        .bind(id.as_str())
        .fetch_all(self.pool())
        .await?;
        let at_limit = |raw: &str| {
            serde_json::from_str::<BreakReason>(raw).ok() == Some(BreakReason::MaxIterationsReached)
        };
        Ok((rows.into_iter())
            .filter(|(_, raw)| at_limit(raw))
            .map(|(node, _)| NodeId::new(node))
            .collect())
    }

    /// Stores `record` and the parent session's `session.handover_made` event (about `run_id`)
    /// in one transaction, and announces the event once it is committed. A child hands over
    /// once: `Ok(false)` when its handover is stored already, and then nothing is written.
    pub async fn insert_handover_with_event(
        &self,
        record: &HandoverRecord,
        run_id: Option<&RunId>,
    ) -> Result<bool, DaemonError> {
        let json = |value: String| mask_json_text(&value).into_owned();
        let status = serde_json::to_value(record.status)?;
        let attribution = (record.note_attribution.as_ref())
            .map(serde_json::to_string)
            .transpose()?;
        let made = SessionEvent::HandoverMade {
            node_id: record.parent_node_id.clone(),
            child_session_id: record.child_session_id.clone(),
            status: record.status,
        };
        let event = NewEvent::session(record.parent_session_id.clone(), run_id.cloned(), made)
            .with_node(record.parent_node_id.clone());
        let log = self.event_store();
        let _writer = log.lock_writes().await;
        // The store's write lock from the start, as every write of the session tree takes it.
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let inserted = sqlx::query(
            "INSERT INTO handovers (child_session_id, parent_session_id, top_session_id,
                 parent_node_id, parent_round, parent_iteration, attempt, flow_id, status, reason,
                 values_json, deliveries_json, assets_json, deterministic_note, open_items_json,
                 note_text, note_attribution_json, created_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                 ?18)
             ON CONFLICT(child_session_id) DO NOTHING",
        )
        .bind(record.child_session_id.as_str())
        .bind(record.parent_session_id.as_str())
        .bind(record.top_session_id.as_str())
        .bind(record.parent_node_id.as_str())
        .bind(i64::from(record.parent_round))
        .bind(i64::from(record.parent_iteration))
        .bind(i64::from(record.attempt.get()))
        .bind(record.flow_id.as_str())
        .bind(status.as_str())
        .bind(
            record
                .reason
                .as_deref()
                .map(|r| mask_secrets(r).into_owned()),
        )
        .bind(json(serde_json::to_string(&record.values)?))
        .bind(serde_json::to_string(&record.deliveries)?)
        .bind(serde_json::to_string(&record.assets)?)
        .bind(masked(&record.deterministic_note, HANDOVER_NOTE_MAX_CHARS))
        .bind(json(serde_json::to_string(&record.open_items)?))
        .bind((record.note_text.as_deref()).map(|t| masked(t, HANDOVER_NOTE_TEXT_MAX_CHARS)))
        .bind(attribution)
        .bind(record.created_at_utc_ms)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            return Ok(false);
        }
        let stored = WorkspaceEventStore::insert(&mut tx, event).await?;
        tx.commit().await?;
        log.announce(&stored);
        Ok(true)
    }

    /// Saves the note an agent wrote as prose for `child`'s handover, masked, and who wrote it;
    /// the app's note and the rest of the handover stay as they were. `Ok(false)` when `child`
    /// handed nothing over.
    pub async fn update_handover_prose(
        &self,
        child: &SessionId,
        note_text: &str,
        attribution: &AgentAttribution,
    ) -> Result<bool, DaemonError> {
        let updated = sqlx::query(
            "UPDATE handovers SET note_text = ?2, note_attribution_json = ?3
             WHERE child_session_id = ?1",
        )
        .bind(child.as_str())
        .bind(masked(note_text, HANDOVER_NOTE_TEXT_MAX_CHARS))
        .bind(serde_json::to_string(attribution)?)
        .execute(self.pool())
        .await?;
        Ok(updated.rows_affected() > 0)
    }

    /// What `child` handed over, if it did.
    pub async fn get_handover(
        &self,
        child: &SessionId,
    ) -> Result<Option<HandoverRecord>, DaemonError> {
        let row = sqlx::query(AssertSqlSafe(format!(
            "{SELECT} WHERE child_session_id = ?1"
        )))
        .bind(child.as_str())
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(handover_record).transpose()
    }

    /// The handovers of `parent`'s children by round, step and loop pass, at most
    /// [`HANDOVERS_PAGE_MAX`] (as many as a session starts children).
    pub async fn list_handovers(
        &self,
        parent: &SessionId,
    ) -> Result<Vec<HandoverRecord>, DaemonError> {
        let rows = sqlx::query(AssertSqlSafe(format!(
            "{SELECT} WHERE parent_session_id = ?1
             ORDER BY parent_round, parent_node_id, parent_iteration, created_at_utc_ms,
                 child_session_id
             LIMIT ?2"
        )))
        .bind(parent.as_str())
        .bind(i64::try_from(HANDOVERS_PAGE_MAX).unwrap_or(i64::MAX))
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(handover_record).collect()
    }

    /// Removes the handover folders of the deleted handovers `removed` (top, child), never
    /// through a link: the whole `handover` folder of `session` when it is their top session.
    /// A folder that cannot go is left and logged; the rows are gone already.
    pub(crate) async fn remove_handover_folders(
        &self,
        session: &SessionId,
        removed: &[(String, String)],
    ) {
        let Some(paths) = self.workspace_paths() else {
            return;
        };
        let dirs: BTreeSet<PathBuf> = (removed.iter())
            .filter_map(|(top, child)| {
                let top = SessionId::new(top.as_str());
                let dir =
                    paths.session_handover_assets_dir(&top, &SessionId::new(child.as_str()))?;
                if &top == session {
                    dir.parent().map(Path::to_path_buf)
                } else {
                    Some(dir)
                }
            })
            .collect();
        for dir in dirs {
            if let Err(err) = remove_below(&paths.root, &dir).await {
                tracing::warn!(dir = %dir.display(), "handover folder left: {err}");
            }
        }
    }
}

/// `text` with key-shaped values masked, cut at `max` characters.
fn masked(text: &str, max: usize) -> String {
    mask_secrets(text).chars().take(max).collect()
}

/// Removes the folder `dir` below `root` unless a part of its path below `root` is a link; a
/// folder that is not there is no error.
async fn remove_below(root: &Path, dir: &Path) -> io::Result<()> {
    if no_link_below(root, dir).await? {
        tokio::fs::remove_dir_all(dir).await?;
    }
    Ok(())
}

/// Refuses `dir` below `root` when a part of its path below `root` is a link; `Ok(false)` when
/// a part is not there (yet).
pub(crate) async fn no_link_below(root: &Path, dir: &Path) -> io::Result<bool> {
    let rest = (dir.strip_prefix(root)).map_err(|_| io::Error::other("outside the workspace"))?;
    let mut at = root.to_path_buf();
    for part in rest.components() {
        at.push(part);
        match tokio::fs::symlink_metadata(&at).await {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(io::Error::other(format!("{} is a link", at.display())));
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        }
    }
    Ok(true)
}

fn handover_record(row: &SqliteRow) -> Result<HandoverRecord, DaemonError> {
    let text = |name: &str| row.try_get::<String, _>(name);
    let number = |name: &str| -> Result<u32, DaemonError> {
        let n: i64 = row.try_get(name)?;
        u32::try_from(n).map_err(|_| DaemonError::Database(format!("a handover {name} of {n}")))
    };
    let attempt = NonZeroU32::new(number("attempt")?)
        .ok_or_else(|| DaemonError::Database("a handover attempt of 0".to_owned()))?;
    let attribution: Option<String> = row.try_get("note_attribution_json")?;
    Ok(HandoverRecord {
        child_session_id: SessionId::new(text("child_session_id")?),
        parent_session_id: SessionId::new(text("parent_session_id")?),
        top_session_id: SessionId::new(text("top_session_id")?),
        parent_node_id: NodeId::new(text("parent_node_id")?),
        parent_round: number("parent_round")?,
        parent_iteration: number("parent_iteration")?,
        attempt,
        flow_id: FlowId::new(text("flow_id")?),
        status: serde_json::from_value(serde_json::Value::String(text("status")?))?,
        reason: row.try_get("reason")?,
        values: serde_json::from_str(&text("values_json")?)?,
        deliveries: serde_json::from_str(&text("deliveries_json")?)?,
        assets: serde_json::from_str(&text("assets_json")?)?,
        deterministic_note: text("deterministic_note")?,
        open_items: serde_json::from_str(&text("open_items_json")?)?,
        note_text: row.try_get("note_text")?,
        note_attribution: attribution.map(|a| serde_json::from_str(&a)).transpose()?,
        created_at_utc_ms: row.try_get("created_at_utc_ms")?,
    })
}
