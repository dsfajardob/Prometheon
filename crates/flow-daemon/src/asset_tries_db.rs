#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Tries at assets in the workspace store (`asset_tries`, HC8). An asset tool opens a try;
//! [`WorkspaceDb::finish_asset_try`] is the one write that ends it: the outcome, the taken file's
//! artifact record and one `AssetSaved` event, together or not at all.

use std::path::Path;

use flow_contracts::{
    ASSET_TRY_ID_PREFIX, AgentId, ArtifactRecord, AssetHandle, AssetSource, AssetTaken, AssetTry,
    AssetTryId, CardId, NodeId, RunId, SessionEvent, SessionId, TurnId, generate_prefixed_ulid,
    now_utc_ms,
};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use crate::{
    WorkspaceDb,
    db::artifact_type_for_asset_kind,
    error::DaemonError,
    event_store::{WorkspaceEventStore, scoped_ev},
};

const SELECT_TRY: &str = "SELECT id, session_id, turn_id, card_id, run_id, node_id, \
     invocation_id, agent_id, name, try_number, source_json, taken_json, started_at_utc_ms \
     FROM asset_tries";

/// A try about to be opened: who asks and for which asset. The store gives it its id, its
/// number and its start time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAssetTry {
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    pub card_id: Option<CardId>,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub invocation_id: String,
    pub agent_id: AgentId,
    pub name: String,
    pub source: AssetSource,
}

fn row_to_try(row: &SqliteRow) -> Result<AssetTry, DaemonError> {
    let text = |col: &str| row.try_get::<String, _>(col);
    let opt = |col: &str| row.try_get::<Option<String>, _>(col);
    let try_number: i64 = row.try_get("try_number")?;
    Ok(AssetTry {
        id: AssetTryId::new(text("id")?),
        session_id: opt("session_id")?.map(SessionId::new),
        turn_id: opt("turn_id")?.map(TurnId::new),
        card_id: opt("card_id")?.map(CardId::new),
        run_id: RunId::new(text("run_id")?),
        node_id: NodeId::new(text("node_id")?),
        invocation_id: text("invocation_id")?,
        agent_id: AgentId::new(text("agent_id")?),
        name: text("name")?,
        try_number: u32::try_from(try_number).unwrap_or(0),
        source: serde_json::from_str(&text("source_json")?)?,
        taken: opt("taken_json")?
            .map(|raw| serde_json::from_str(&raw))
            .transpose()?,
        started_at_utc_ms: row.try_get("started_at_utc_ms")?,
    })
}

/// The candidate that was taken, or `None` when `taken_index` points past the list.
fn taken_file(taken: &AssetTaken) -> Option<&AssetHandle> {
    taken
        .candidates
        .get(usize::try_from(taken.taken_index).ok()?)
}

/// The taken file as the session's Assets view lists it: the same row an artifact has.
async fn insert_taken_artifact(
    conn: &mut SqliteConnection,
    made: &AssetTry,
    (session_id, turn_id): (&SessionId, &TurnId),
    (taken, file): (&AssetTaken, &AssetHandle),
) -> Result<(), DaemonError> {
    let record = ArtifactRecord {
        id: generate_prefixed_ulid("art"),
        session_id: session_id.clone(),
        turn_id: turn_id.clone(),
        card_id: made.card_id.clone(),
        chat_id: None,
        invocation_id: Some(made.invocation_id.clone()),
        producer: made.node_id.as_str().to_owned(),
        iteration: 0,
        name: Path::new(&taken.relative_path)
            .file_name()
            .map_or_else(|| made.name.clone(), |n| n.to_string_lossy().into_owned()),
        relative_path: taken.relative_path.clone(),
        artifact_type: artifact_type_for_asset_kind(file.kind),
        mime: file.mime.clone(),
        blake3_hash: file.hash.clone(),
        size_bytes: file.size_bytes,
        created_at_utc_ms: taken.at_utc_ms,
    };
    let artifact_type = serde_json::to_value(record.artifact_type)?;
    sqlx::query(
        "INSERT INTO artifacts (id, session_id, turn_id, card_id, chat_id, invocation_id,
            producer, iteration, name, relative_path, artifact_type, mime, blake3_hash,
            size_bytes, created_at_utc_ms, content_text, offloaded)
         VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, '', 0)",
    )
    .bind(&record.id)
    .bind(record.session_id.as_str())
    .bind(record.turn_id.as_str())
    .bind(record.card_id.as_ref().map(CardId::as_str))
    .bind(record.invocation_id.as_deref())
    .bind(&record.producer)
    .bind(i64::from(record.iteration))
    .bind(&record.name)
    .bind(&record.relative_path)
    .bind(artifact_type.as_str())
    .bind(&record.mime)
    .bind(record.blake3_hash.as_str())
    .bind(i64::try_from(record.size_bytes).unwrap_or(i64::MAX))
    .bind(record.created_at_utc_ms)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

impl WorkspaceDb {
    /// Opens the next try at `new.name` for its run and node: the first is 1, and another run
    /// starts again at 1. The number is given inside the one insert, so two tries never share it.
    pub async fn open_asset_try(&self, new: NewAssetTry) -> Result<AssetTry, DaemonError> {
        let id = AssetTryId::new(generate_prefixed_ulid(ASSET_TRY_ID_PREFIX));
        let started_at_utc_ms = now_utc_ms();
        let try_number: i64 = sqlx::query_scalar(
            "INSERT INTO asset_tries (id, session_id, turn_id, card_id, run_id, node_id,
                invocation_id, agent_id, name, try_number, source_json, started_at_utc_ms)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, COALESCE(MAX(try_number), 0) + 1, ?10, ?11
             FROM asset_tries WHERE run_id = ?5 AND node_id = ?6 AND name = ?9
             RETURNING try_number",
        )
        .bind(id.as_str())
        .bind(new.session_id.as_ref().map(SessionId::as_str))
        .bind(new.turn_id.as_ref().map(TurnId::as_str))
        .bind(new.card_id.as_ref().map(CardId::as_str))
        .bind(new.run_id.as_str())
        .bind(new.node_id.as_str())
        .bind(&new.invocation_id)
        .bind(new.agent_id.as_str())
        .bind(&new.name)
        .bind(serde_json::to_string(&new.source)?)
        .bind(started_at_utc_ms)
        .fetch_one(self.pool())
        .await?;
        Ok(AssetTry {
            id,
            session_id: new.session_id,
            turn_id: new.turn_id,
            card_id: new.card_id,
            run_id: new.run_id,
            node_id: new.node_id,
            invocation_id: new.invocation_id,
            agent_id: new.agent_id,
            name: new.name,
            try_number: u32::try_from(try_number).unwrap_or(0),
            source: new.source,
            taken: None,
            started_at_utc_ms,
        })
    }

    /// Tries at `name` in this run and node, open and finished.
    pub async fn count_asset_tries(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
        name: &str,
    ) -> Result<u32, DaemonError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM asset_tries WHERE run_id = ?1 AND node_id = ?2 AND name = ?3",
        )
        .bind(run_id.as_str())
        .bind(node_id.as_str())
        .bind(name)
        .fetch_one(self.pool())
        .await?;
        Ok(u32::try_from(count).unwrap_or(u32::MAX))
    }

    /// The type of the file taken by the first finished try at `name` in the session; `None`
    /// before one is finished.
    pub async fn earlier_mime(
        &self,
        session_id: &SessionId,
        name: &str,
    ) -> Result<Option<String>, DaemonError> {
        let first: Option<String> = sqlx::query_scalar(
            "SELECT taken_json FROM asset_tries
             WHERE session_id = ?1 AND name = ?2 AND taken_json IS NOT NULL
             ORDER BY json_extract(taken_json, '$.at_utc_ms') ASC, rowid ASC LIMIT 1",
        )
        .bind(session_id.as_str())
        .bind(name)
        .fetch_optional(self.pool())
        .await?;
        let Some(raw) = first else { return Ok(None) };
        let taken: AssetTaken = serde_json::from_str(&raw)?;
        Ok(taken_file(&taken).map(|file| file.mime.clone()))
    }

    /// Ends the open try `id` with `taken`. In one transaction: the try's outcome, the taken
    /// file's artifact record (inside a turn of a session) and one `AssetSaved` event carrying
    /// the finished try (inside a session); the event is broadcast only after the commit. A
    /// failure on the way leaves the try open and writes nothing.
    pub async fn finish_asset_try(
        &self,
        id: &AssetTryId,
        taken: AssetTaken,
    ) -> Result<AssetTry, DaemonError> {
        let Some(file) = taken_file(&taken).cloned() else {
            return Err(DaemonError::BadRequest(format!(
                "try '{id}' has no candidate {}",
                taken.taken_index
            )));
        };
        let log = self.event_store();
        let _writer = log.lock_writes().await;
        let mut tx = self.pool().begin().await?;
        let ended = sqlx::query(
            "UPDATE asset_tries SET taken_json = ?1 WHERE id = ?2 AND taken_json IS NULL",
        )
        .bind(serde_json::to_string(&taken)?)
        .bind(id.as_str())
        .execute(&mut *tx)
        .await?;
        if ended.rows_affected() == 0 {
            return Err(DaemonError::Unprocessable(format!(
                "try '{id}' is not an open try of this workspace"
            )));
        }
        let row = sqlx::query(sqlx::AssertSqlSafe(format!("{SELECT_TRY} WHERE id = ?1")))
            .bind(id.as_str())
            .fetch_one(&mut *tx)
            .await?;
        let made = row_to_try(&row)?;
        let mut stored = None;
        if let Some(sid) = &made.session_id {
            if let Some(turn) = &made.turn_id {
                insert_taken_artifact(&mut tx, &made, (sid, turn), (&taken, &file)).await?;
            }
            let scope = (
                Some(&made.run_id),
                made.turn_id.as_ref(),
                made.card_id.as_ref(),
            );
            let event = SessionEvent::AssetSaved {
                asset: file,
                made: Some(Box::new(made.clone())),
            };
            let event = scoped_ev(sid, scope, event)
                .with_node(made.node_id.clone())
                .with_invocation(made.invocation_id.clone());
            stored = Some(WorkspaceEventStore::insert(&mut tx, event).await?);
        }
        tx.commit().await?;
        if let Some(event) = &stored {
            log.announce(event);
        }
        Ok(made)
    }

    /// One try with its source and, once finished, every candidate; `None` for an unknown id.
    pub async fn get_asset_try(&self, id: &AssetTryId) -> Result<Option<AssetTry>, DaemonError> {
        sqlx::query(sqlx::AssertSqlSafe(format!("{SELECT_TRY} WHERE id = ?1")))
            .bind(id.as_str())
            .fetch_optional(self.pool())
            .await?
            .as_ref()
            .map(row_to_try)
            .transpose()
    }

    /// Every try of the session, oldest first.
    pub async fn list_session_asset_tries(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<AssetTry>, DaemonError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SELECT_TRY} WHERE session_id = ?1 ORDER BY started_at_utc_ms ASC, rowid ASC"
        )))
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_try).collect()
    }
}
