#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Change sets in the workspace store (`<workspace>/.prometheon/store.db`, migration
//! `epc006_change_sets.sql`): one append-only row per move of a session branch by a step without
//! a card, its [`ChangeSetRecord`] kept masked as JSON (HC2, HC8). A row and its
//! `ChangeSetRecorded` event are written in one transaction; the event is broadcast once it
//! committed.

use flow_contracts::{ChangeSetRecord, SessionEvent, SessionId};
use flow_engine::mask_json_text;
use sqlx::Row;

use crate::{
    WorkspaceDb,
    error::DaemonError,
    event_store::{WorkspaceEventStore, scoped_ev},
};

impl WorkspaceDb {
    /// Stores `record` with its `ChangeSetRecorded` event, scoped to its run and turn. `false`,
    /// and nothing stored, when the session already has a change set ending at this commit in
    /// this folder.
    pub async fn insert_change_set(&self, record: &ChangeSetRecord) -> Result<bool, DaemonError> {
        let json = serde_json::to_string(record)?;
        let masked = mask_json_text(&json);
        let log = self.event_store();
        let _writer = log.lock_writes().await;
        let mut tx = self.pool().begin().await?;
        let added = sqlx::query(
            "INSERT OR IGNORE INTO change_sets (id, session_id, turn_id, round, attempt, \
             folder_id, head_sha, recorded_at_utc_ms, record_json) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(record.id.as_str())
        .bind(record.session_id.as_str())
        .bind(record.turn_id.as_str())
        .bind(i64::from(record.round))
        .bind(i64::from(record.attempt))
        .bind(&record.folder_id)
        .bind(&record.head_sha)
        .bind(record.recorded_at_utc_ms)
        .bind(masked.as_ref())
        .execute(&mut *tx)
        .await?;
        if added.rows_affected() == 0 {
            return Ok(false);
        }
        let summary = &record.summary;
        let listed = u32::try_from(summary.files.len()).unwrap_or(u32::MAX);
        let event = SessionEvent::ChangeSetRecorded {
            change_set_id: record.id.clone(),
            turn_id: record.turn_id.clone(),
            folder_id: record.folder_id.clone(),
            files: listed.saturating_add(record.files_left_out.unwrap_or(0)),
            insertions: summary.insertions,
            deletions: summary.deletions,
        };
        let scope = (Some(&record.run_id), Some(&record.turn_id), None);
        let event = scoped_ev(&record.session_id, scope, event);
        let stored = WorkspaceEventStore::insert(&mut tx, event).await?;
        tx.commit().await?;
        log.announce(&stored);
        Ok(true)
    }

    /// The session's change sets, oldest first.
    pub async fn list_change_sets(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<ChangeSetRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT record_json FROM change_sets WHERE session_id = ?1 \
             ORDER BY recorded_at_utc_ms, rowid",
        )
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        (rows.iter())
            .map(|row| Ok(serde_json::from_str(&row.try_get::<String, _>(0)?)?))
            .collect()
    }
}
