#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The catalog of collected files in the workspace store (`asset_catalog`, HC8). Rows are only
//! added: [`WorkspaceDb::keep_collected_assets`] is the one write, and nothing here changes or
//! removes a row (deleting a session removes its rows, in `sessions_db`). A path's versions form
//! one line per place (the linked folder, else the session, else the run) and per path in lower
//! case.

use std::collections::BTreeSet;

use flow_contracts::{
    ASSET_CATALOG_ID_PREFIX, ASSET_DESCRIPTION_MAX_CHARS, ASSET_VERSIONS_SHOWN_MAX, AgentId,
    AssetCatalogId, AssetCatalogRecord, AssetHandle, AssetKind, AssetMadeBy, AssetMeasures,
    AssetTryId, Blake3Hash, CardId, NodeId, RunId, SESSION_ASSETS_PAGE_MAX, SceneManifest,
    SessionAssetsResponse, SessionEvent, SessionId, TurnId, generate_prefixed_ulid, now_utc_ms,
};
use sqlx::{AssertSqlSafe, Row, SqliteConnection, sqlite::SqliteRow};

use crate::{
    WorkspaceDb,
    error::DaemonError,
    event_store::{WorkspaceEventStore, scoped_ev},
    secret_scan::detect_secret_pattern,
};

const COLS: &str = "id, session_id, turn_id, card_id, run_id, node_id, iteration, invocation_id, \
     agent_id, folder_id, relative_path, blake3_hash, kind, mime, size_bytes, filename, \
     measures_json, scene_json, description, try_id, version, in_lfs, collected_at_utc_ms";

const JOIN_COLS: &str = "a.id, a.session_id, a.turn_id, a.card_id, a.run_id, a.node_id, \
     a.iteration, a.invocation_id, a.agent_id, a.folder_id, a.relative_path, a.blake3_hash, \
     a.kind, a.mime, a.size_bytes, a.filename, a.measures_json, a.scene_json, a.description, \
     a.try_id, a.version, a.in_lfs, a.collected_at_utc_ms, t.taken_json AS try_taken_json";

fn taken_media_fields(raw_taken_json: Option<&str>) -> (Option<String>, Option<AssetHandle>) {
    let Some(taken) =
        raw_taken_json.and_then(|raw| serde_json::from_str::<flow_contracts::AssetTaken>(raw).ok())
    else {
        return (None, None);
    };
    let source_path = taken
        .source_path
        .as_deref()
        .and_then(|s| crate::asset_tools::validate_source_path_syntax(s).ok());
    let preview_file = taken
        .preview_file
        .filter(|h| flow_engine::media_review::is_passive_raster_image_mime(&h.mime));
    (source_path, preview_file)
}

/// The node run whose files are kept by one call of [`WorkspaceDb::keep_collected_assets`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectedNodeRun {
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    pub card_id: Option<CardId>,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub iteration: u32,
    pub invocation_id: Option<String>,
    pub agent_id: Option<AgentId>,
    /// The linked folder the node worked in. None: the workspace folder itself.
    pub folder_id: Option<String>,
}

/// One file to keep, its bytes already in the workspace's store of files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectedFile {
    /// Relative to the folder, `/` between parts. For a scene: its folder.
    pub relative_path: String,
    /// The kept bytes. For a scene: its entry page.
    pub file: AssetHandle,
    pub measures: Option<AssetMeasures>,
    pub scene: Option<SceneManifest>,
    /// The agent's one line. Left out when it holds a key; cut at [`ASSET_DESCRIPTION_MAX_CHARS`].
    pub description: Option<String>,
    pub made_by: AssetMadeBy,
    pub in_lfs: bool,
}

/// The line of versions a path belongs to: the linked folder, else the session, else the run.
#[must_use]
pub fn asset_place_key(
    folder_id: Option<&str>,
    session_id: Option<&SessionId>,
    run_id: &RunId,
) -> String {
    match (folder_id, session_id) {
        (Some(folder), _) => format!("folder:{folder}"),
        (None, Some(session)) => format!("session:{session}"),
        (None, None) => format!("run:{run_id}"),
    }
}

/// The place of a kept record, as [`asset_place_key`] gave it when the row was written.
#[must_use]
pub fn record_place_key(record: &AssetCatalogRecord) -> String {
    asset_place_key(
        record.folder_id.as_deref(),
        record.session_id.as_ref(),
        &record.run_id,
    )
}

/// Two paths that differ only by upper and lower case share one line of versions.
fn path_key(relative_path: &str) -> String {
    relative_path.to_lowercase()
}

/// The description as it is kept: none when it is empty or holds a key-shaped text.
fn kept_description(raw: Option<&str>) -> Option<String> {
    // MASKING: once EPC-018 MASKING's write-side mask is on this branch, mask instead of dropping.
    let text = raw?.trim();
    if text.is_empty() || detect_secret_pattern(text).is_some() {
        return None;
    }
    let max = usize::try_from(ASSET_DESCRIPTION_MAX_CHARS).unwrap_or(usize::MAX);
    Some(text.chars().take(max).collect())
}

fn row_to_record(row: &SqliteRow) -> Result<AssetCatalogRecord, DaemonError> {
    let text = |col: &str| row.try_get::<String, _>(col);
    let opt = |col: &str| row.try_get::<Option<String>, _>(col);
    let int = |col: &str| row.try_get::<i64, _>(col);
    let node_id = NodeId::new(text("node_id")?);
    Ok(AssetCatalogRecord {
        id: AssetCatalogId::new(text("id")?),
        session_id: opt("session_id")?.map(SessionId::new),
        turn_id: opt("turn_id")?.map(TurnId::new),
        card_id: opt("card_id")?.map(CardId::new),
        run_id: RunId::new(text("run_id")?),
        iteration: u32::try_from(int("iteration")?).unwrap_or(0),
        invocation_id: opt("invocation_id")?,
        agent_id: opt("agent_id")?.map(AgentId::new),
        folder_id: opt("folder_id")?,
        relative_path: text("relative_path")?,
        file: AssetHandle {
            hash: Blake3Hash::new(text("blake3_hash")?),
            kind: AssetKind::from_name(&text("kind")?),
            mime: text("mime")?,
            size_bytes: u64::try_from(int("size_bytes")?).unwrap_or(0),
            filename: text("filename")?,
            producer_node: node_id.clone(),
        },
        node_id,
        measures: opt("measures_json")?
            .map(|raw| serde_json::from_str(&raw))
            .transpose()?,
        description: opt("description")?,
        made_by: opt("try_id")?.map_or(AssetMadeBy::NotReported, |id| AssetMadeBy::Try {
            try_id: AssetTryId::new(id),
        }),
        version: u32::try_from(int("version")?).unwrap_or(0),
        in_lfs: (int("in_lfs")? != 0).then_some(true),
        collected_at_utc_ms: int("collected_at_utc_ms")?,
        source_path: taken_media_fields(
            row.try_get::<Option<String>, _>("try_taken_json")
                .ok()
                .flatten()
                .as_deref(),
        )
        .0,
        preview_file: taken_media_fields(
            row.try_get::<Option<String>, _>("try_taken_json")
                .ok()
                .flatten()
                .as_deref(),
        )
        .1,
    })
}

/// Writes `file` as the next version of its place and path, or nothing when the newest row there
/// is the same session's (or, outside a session, also none's) and holds the same bytes (and, for
/// a scene, the same files). Another session that makes the same bytes gets its own row: the
/// store of files keeps the bytes once.
async fn insert_next_version(
    conn: &mut SqliteConnection,
    run: &CollectedNodeRun,
    place: &str,
    file: CollectedFile,
) -> Result<Option<AssetCatalogRecord>, DaemonError> {
    let key = path_key(&file.relative_path);
    let scene_json = file.scene.as_ref().map(serde_json::to_string).transpose()?;
    let newest: Option<(i64, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT version, blake3_hash, scene_json, session_id FROM asset_catalog
         WHERE place_key = ?1 AND path_key = ?2 ORDER BY version DESC LIMIT 1",
    )
    .bind(place)
    .bind(&key)
    .fetch_optional(&mut *conn)
    .await?;
    let session = run.session_id.as_ref().map(SessionId::as_str);
    if let Some((_, hash, scene, made_in)) = &newest
        && hash == file.file.hash.as_str()
        && *scene == scene_json
        && made_in.as_deref() == session
    {
        return Ok(None);
    }
    let version = newest.map_or(1, |(version, ..)| version + 1);
    let try_id = match &file.made_by {
        AssetMadeBy::Try { try_id } => Some(try_id.as_str()),
        AssetMadeBy::NotReported => None,
    };
    let measures_json = file
        .measures
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let row = sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO asset_catalog (id, session_id, turn_id, card_id, run_id, node_id, iteration,
            invocation_id, agent_id, folder_id, place_key, relative_path, path_key, blake3_hash,
            kind, mime, size_bytes, filename, measures_json, scene_json, description, try_id,
            version, in_lfs, collected_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
            ?19, ?20, ?21, ?22, ?23, ?24, ?25)
         RETURNING {COLS}"
    )))
    .bind(generate_prefixed_ulid(ASSET_CATALOG_ID_PREFIX))
    .bind(run.session_id.as_ref().map(SessionId::as_str))
    .bind(run.turn_id.as_ref().map(TurnId::as_str))
    .bind(run.card_id.as_ref().map(CardId::as_str))
    .bind(run.run_id.as_str())
    .bind(run.node_id.as_str())
    .bind(i64::from(run.iteration))
    .bind(run.invocation_id.as_deref())
    .bind(run.agent_id.as_ref().map(AgentId::as_str))
    .bind(run.folder_id.as_deref())
    .bind(place)
    // MASKING: the relative path, the file name and a scene's paths are names an agent chose.
    .bind(&file.relative_path)
    .bind(&key)
    .bind(file.file.hash.as_str())
    .bind(file.file.kind.as_str())
    .bind(&file.file.mime)
    .bind(i64::try_from(file.file.size_bytes).unwrap_or(i64::MAX))
    .bind(&file.file.filename)
    .bind(measures_json)
    .bind(scene_json)
    .bind(kept_description(file.description.as_deref()))
    .bind(try_id)
    .bind(version)
    .bind(i64::from(file.in_lfs))
    .bind(now_utc_ms())
    .fetch_one(&mut *conn)
    .await?;
    let mut record = row_to_record(&row)?;
    if let Some(tid) = try_id {
        let taken_json: Option<String> =
            sqlx::query_scalar("SELECT taken_json FROM asset_tries WHERE id = ?1")
                .bind(tid)
                .fetch_optional(&mut *conn)
                .await?
                .flatten();
        (record.source_path, record.preview_file) = taken_media_fields(taken_json.as_deref());
    }
    Ok(Some(record))
}

impl WorkspaceDb {
    /// Keeps the files of one node run, in one transaction: each file becomes the next version of
    /// its place and path unless the newest row there is this session's with the same bytes;
    /// then, inside a session and when a row was written, one `AssetsCollected` event. The event
    /// is broadcast only after the commit. A failure on the way writes nothing. Answers the rows
    /// written.
    pub async fn keep_collected_assets(
        &self,
        run: &CollectedNodeRun,
        files: Vec<CollectedFile>,
    ) -> Result<Vec<AssetCatalogRecord>, DaemonError> {
        let place = asset_place_key(
            run.folder_id.as_deref(),
            run.session_id.as_ref(),
            &run.run_id,
        );
        let log = self.event_store();
        let _writer = log.lock_writes().await;
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let mut kept = Vec::new();
        for file in files {
            kept.extend(insert_next_version(&mut tx, run, &place, file).await?);
        }
        let mut stored = None;
        if let Some(sid) = run.session_id.as_ref().filter(|_| !kept.is_empty()) {
            let scope = (
                Some(&run.run_id),
                run.turn_id.as_ref(),
                run.card_id.as_ref(),
            );
            let event = SessionEvent::AssetsCollected {
                node_id: run.node_id.clone(),
                kept: u32::try_from(kept.len()).unwrap_or(u32::MAX),
            };
            let mut event = scoped_ev(sid, scope, event).with_node(run.node_id.clone());
            if let Some(invocation) = &run.invocation_id {
                event = event.with_invocation(invocation.clone());
            }
            stored = Some(WorkspaceEventStore::insert(&mut tx, event).await?);
        }
        tx.commit().await?;
        if let Some(event) = &stored {
            log.announce(event);
        }
        Ok(kept)
    }

    /// One page of the session's kept files (or its child-session tree when `include_tree`),
    /// newest first, at most [`SESSION_ASSETS_PAGE_MAX`].
    pub async fn list_session_assets(
        &self,
        session_id: &SessionId,
        before: Option<&AssetCatalogId>,
        limit: u32,
    ) -> Result<SessionAssetsResponse, DaemonError> {
        self.list_session_assets_scoped(session_id, before, limit, false)
            .await
    }

    pub async fn list_session_assets_scoped(
        &self,
        session_id: &SessionId,
        before: Option<&AssetCatalogId>,
        limit: u32,
        include_tree: bool,
    ) -> Result<SessionAssetsResponse, DaemonError> {
        let limit = limit.clamp(1, SESSION_ASSETS_PAGE_MAX);
        let ids = if include_tree {
            self.session_tree_ids(session_id).await?
        } else {
            vec![session_id.clone()]
        };
        let (assets, more) = self.list_assets_for_sessions(&ids, before, limit).await?;
        let next_before = assets.last().filter(|_| more).map(|last| last.id.clone());
        Ok(SessionAssetsResponse {
            assets,
            next_before,
        })
    }

    /// Up to `limit` newest kept files of `session_id` for a shared report, plus `has_more`.
    pub async fn list_session_assets_for_report(
        &self,
        session_id: &SessionId,
        limit: u32,
    ) -> Result<(Vec<AssetCatalogRecord>, bool), DaemonError> {
        self.list_assets_for_sessions(std::slice::from_ref(session_id), None, limit.max(1))
            .await
    }

    async fn list_assets_for_sessions(
        &self,
        session_ids: &[SessionId],
        before: Option<&AssetCatalogId>,
        limit: u32,
    ) -> Result<(Vec<AssetCatalogRecord>, bool), DaemonError> {
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT {JOIN_COLS} FROM asset_catalog a
             LEFT JOIN asset_tries t ON t.id = a.try_id
             WHERE a.session_id IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR (a.collected_at_utc_ms, a.rowid) <
                   (SELECT collected_at_utc_ms, rowid FROM asset_catalog WHERE id = ?2))
             ORDER BY a.collected_at_utc_ms DESC, a.rowid DESC LIMIT ?3"
        )))
        .bind(serde_json::to_string(session_ids)?)
        .bind(before.map(AssetCatalogId::as_str))
        .bind(i64::from(limit) + 1)
        .fetch_all(self.pool())
        .await?;
        let mut assets = rows
            .iter()
            .map(row_to_record)
            .collect::<Result<Vec<_>, _>>()?;
        let page = usize::try_from(limit).unwrap_or(usize::MAX);
        let more = assets.len() > page;
        assets.truncate(page);
        Ok((assets, more))
    }

    /// `root` and every child/descendant session in `events` or `sessions.session_json`.
    pub async fn session_tree_ids(&self, root: &SessionId) -> Result<Vec<SessionId>, DaemonError> {
        let mut seen: BTreeSet<String> = BTreeSet::from([root.as_str().to_owned()]);
        let by_top: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT session_id FROM events WHERE top_session_id = ?1 AND session_id IS NOT NULL",
        )
        .bind(root.as_str())
        .fetch_all(self.pool())
        .await?;
        seen.extend(by_top);
        let paths: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT session_path_json FROM events
             WHERE session_path_json IS NOT NULL
               AND EXISTS (SELECT 1 FROM json_each(session_path_json) WHERE value = ?1)",
        )
        .bind(root.as_str())
        .fetch_all(self.pool())
        .await?;
        for raw in paths {
            if let Ok(chain) = serde_json::from_str::<Vec<String>>(&raw)
                && let Some(pos) = chain.iter().position(|id| id == root.as_str())
            {
                seen.extend(chain.into_iter().skip(pos + 1).filter(|s| !s.is_empty()));
            }
        }
        let links: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, json_extract(session_json, '$.parent_session_id') FROM sessions
             WHERE json_valid(session_json) AND json_extract(session_json, '$.parent_session_id') IS NOT NULL",
        )
        .fetch_all(self.pool())
        .await?;
        while links
            .iter()
            .any(|(child, parent)| seen.contains(parent.as_str()) && seen.insert(child.clone()))
        {
        }
        Ok(seen.into_iter().map(SessionId::new).collect())
    }

    /// Highest version of one path at one place strictly before `before_version`.
    pub async fn previous_asset_version(
        &self,
        place_key: &str,
        relative_path: &str,
        before_version: u32,
    ) -> Result<Option<AssetCatalogRecord>, DaemonError> {
        let row = sqlx::query(AssertSqlSafe(format!(
            "SELECT {JOIN_COLS} FROM asset_catalog a
             LEFT JOIN asset_tries t ON t.id = a.try_id
             WHERE a.place_key = ?1 AND a.path_key = ?2 AND a.version < ?3
             ORDER BY a.version DESC LIMIT 1"
        )))
        .bind(place_key)
        .bind(path_key(relative_path))
        .bind(i64::from(before_version))
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(row_to_record).transpose()
    }

    /// Whether one of `session_ids` kept a later version on the line of `record`: then `record`
    /// is listed with that file as an earlier version, whoever made it.
    pub async fn later_version_kept_by(
        &self,
        record: &AssetCatalogRecord,
        session_ids: &[SessionId],
    ) -> Result<bool, DaemonError> {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM asset_catalog
             WHERE place_key = ?1 AND path_key = ?2 AND version > ?3
               AND session_id IN (SELECT value FROM json_each(?4))
             LIMIT 1",
        )
        .bind(record_place_key(record))
        .bind(path_key(&record.relative_path))
        .bind(i64::from(record.version))
        .bind(serde_json::to_string(session_ids)?)
        .fetch_optional(self.pool())
        .await?;
        Ok(found.is_some())
    }

    /// Distinct cards that hold a review comment pinned to `asset_id` in `session_id`.
    pub async fn comment_card_ids_for_asset(
        &self,
        session_id: &SessionId,
        asset_id: &AssetCatalogId,
    ) -> Result<Vec<CardId>, DaemonError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT card_id FROM review_comments
             WHERE session_id = ?1 AND asset_id = ?2 AND card_id <> '' ORDER BY card_id",
        )
        .bind(session_id.as_str())
        .bind(asset_id.as_str())
        .fetch_all(self.pool())
        .await?;
        Ok(rows.into_iter().map(CardId::new).collect())
    }

    /// The rows one node of a run wrote, in the order they were kept.
    pub async fn list_run_assets(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
    ) -> Result<Vec<AssetCatalogRecord>, DaemonError> {
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT {JOIN_COLS} FROM asset_catalog a
             LEFT JOIN asset_tries t ON t.id = a.try_id
             WHERE a.run_id = ?1 AND a.node_id = ?2 ORDER BY a.rowid"
        )))
        .bind(run_id.as_str())
        .bind(node_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_record).collect()
    }

    /// One kept row with its scene's files; `None` for an unknown id.
    pub async fn get_catalog_asset(
        &self,
        id: &AssetCatalogId,
    ) -> Result<Option<(AssetCatalogRecord, Option<SceneManifest>)>, DaemonError> {
        let row = sqlx::query(AssertSqlSafe(format!(
            "SELECT {JOIN_COLS} FROM asset_catalog a
             LEFT JOIN asset_tries t ON t.id = a.try_id
             WHERE a.id = ?1"
        )))
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;
        let Some(row) = row else { return Ok(None) };
        let scene = row
            .try_get::<Option<String>, _>("scene_json")?
            .map(|raw| serde_json::from_str(&raw))
            .transpose()?;
        Ok(Some((row_to_record(&row)?, scene)))
    }

    /// The versions of one path at one place, newest first, at most [`ASSET_VERSIONS_SHOWN_MAX`].
    pub async fn asset_versions(
        &self,
        place_key: &str,
        relative_path: &str,
    ) -> Result<Vec<AssetCatalogRecord>, DaemonError> {
        self.versions_of(place_key, relative_path, ASSET_VERSIONS_SHOWN_MAX)
            .await
    }

    /// The newest row kept at one path of one place; `None` when nothing was kept there.
    pub async fn latest_kept_at(
        &self,
        place_key: &str,
        relative_path: &str,
    ) -> Result<Option<AssetCatalogRecord>, DaemonError> {
        let mut newest = self.versions_of(place_key, relative_path, 1).await?;
        Ok(newest.pop())
    }

    /// Number of distinct `(place_key, path_key)` entries in `asset_catalog` whose latest version
    /// was collected strictly before `before_utc_ms`. Read-only.
    pub async fn count_assets_made_before(&self, before_utc_ms: i64) -> Result<u32, DaemonError> {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
             FROM asset_catalog AS a
             WHERE a.collected_at_utc_ms < ?1
               AND NOT EXISTS (
                   SELECT 1 FROM asset_catalog AS b
                   WHERE b.place_key = a.place_key
                     AND b.path_key = a.path_key
                     AND b.version > a.version
               )",
        )
        .bind(before_utc_ms)
        .fetch_one(self.pool())
        .await?;
        Ok(u32::try_from(count.max(0)).unwrap_or(u32::MAX))
    }

    async fn versions_of(
        &self,
        place_key: &str,
        relative_path: &str,
        limit: u32,
    ) -> Result<Vec<AssetCatalogRecord>, DaemonError> {
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT {JOIN_COLS} FROM asset_catalog a
             LEFT JOIN asset_tries t ON t.id = a.try_id
             WHERE a.place_key = ?1 AND a.path_key = ?2
             ORDER BY a.version DESC LIMIT ?3"
        )))
        .bind(place_key)
        .bind(path_key(relative_path))
        .bind(i64::from(limit))
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_record).collect()
    }
}
