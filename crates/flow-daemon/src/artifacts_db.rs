#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Artifact provenance rows in the workspace store (`<workspace>/.prometheon/store.db`). Text
//! above 64 KB keeps a prefix in the row and its full bytes in the workspace BLAKE3 CAS (HC8).

use std::{borrow::Cow, path::Path};

use flow_contracts::{
    ArtifactFilter, ArtifactRecord, ArtifactType, AssetKind, AssetStore, Blake3Hash, CardId,
    NodeId, SessionId, TurnId,
};
use flow_engine::{
    artifact_rules::{ARTIFACT_DB_MAX_BYTES, truncate_for_db_utf8},
    mask_secrets,
};
use flow_git_cas::FsAssetStore;
use sqlx::{Row, sqlite::SqliteRow};

use crate::{WorkspaceDb, error::DaemonError};

const SELECT_COLUMNS: &str = "SELECT id, session_id, turn_id, card_id, chat_id, invocation_id, \
     producer, iteration, name, relative_path, artifact_type, mime, blake3_hash, size_bytes, \
     created_at_utc_ms, content_text, offloaded FROM artifacts";

/// One stored artifact: its provenance and the text kept in the row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredArtifact {
    pub record: ArtifactRecord,
    /// Full text, or its first 64 KB when `offloaded`.
    pub content_text: String,
    /// True when the full bytes live in the CAS under `record.blake3_hash`.
    pub offloaded: bool,
}

fn type_to_str(artifact_type: ArtifactType) -> Result<String, DaemonError> {
    match serde_json::to_value(artifact_type) {
        Ok(serde_json::Value::String(s)) => Ok(s),
        Ok(other) => Err(DaemonError::Internal(format!(
            "artifact type serialized as {other}"
        ))),
        Err(err) => Err(DaemonError::Internal(err.to_string())),
    }
}

fn row_to_artifact(row: &SqliteRow) -> Result<StoredArtifact, DaemonError> {
    let type_str: String = row.try_get("artifact_type")?;
    let artifact_type: ArtifactType =
        serde_json::from_value(serde_json::Value::String(type_str))
            .map_err(|err| DaemonError::Database(format!("bad artifact type: {err}")))?;
    let iteration: i64 = row.try_get("iteration")?;
    let size_bytes: i64 = row.try_get("size_bytes")?;
    let offloaded: i64 = row.try_get("offloaded")?;
    Ok(StoredArtifact {
        record: ArtifactRecord {
            id: row.try_get("id")?,
            session_id: SessionId(row.try_get("session_id")?),
            turn_id: TurnId(row.try_get("turn_id")?),
            card_id: row.try_get::<Option<String>, _>("card_id")?.map(CardId),
            chat_id: row.try_get("chat_id")?,
            invocation_id: row.try_get("invocation_id")?,
            producer: row.try_get("producer")?,
            iteration: u32::try_from(iteration).unwrap_or(0),
            name: row.try_get("name")?,
            relative_path: row.try_get("relative_path")?,
            artifact_type,
            mime: row.try_get("mime")?,
            blake3_hash: Blake3Hash::new(row.try_get::<String, _>("blake3_hash")?),
            size_bytes: u64::try_from(size_bytes).unwrap_or(0),
            created_at_utc_ms: row.try_get("created_at_utc_ms")?,
        },
        content_text: row.try_get("content_text")?,
        offloaded: offloaded != 0,
    })
}

impl WorkspaceDb {
    /// Stores `text` for `record`, recomputing its BLAKE3 hash and size from `text`. Text above
    /// 64 KB keeps a UTF-8-safe prefix in the row and its full bytes in the CAS at `assets_dir`
    /// (`WorkspacePaths::assets`).
    pub async fn store_text_with_64k_offload(
        &self,
        assets_dir: &Path,
        mut record: ArtifactRecord,
        text: &str,
    ) -> Result<StoredArtifact, DaemonError> {
        let masked_body: Cow<'_, str> = if record.artifact_type == ArtifactType::CodeDiff {
            Cow::Borrowed(text)
        } else {
            record.name = mask_secrets(&record.name).into_owned();
            record.relative_path = mask_secrets(&record.relative_path).into_owned();
            record.producer = mask_secrets(&record.producer).into_owned();
            record.mime = mask_secrets(&record.mime).into_owned();
            mask_secrets(text)
        };
        let text = masked_body.as_ref();
        let offloaded = text.len() > ARTIFACT_DB_MAX_BYTES;
        record.size_bytes = u64::try_from(text.len()).unwrap_or(u64::MAX);
        record.blake3_hash = if offloaded {
            FsAssetStore::new(assets_dir)
                .put_bytes(
                    text.as_bytes(),
                    &record.name,
                    AssetKind::Text,
                    &record.mime,
                    &NodeId::new(record.producer.as_str()),
                )
                .await
                .map_err(DaemonError::Contract)?
                .hash
        } else {
            Blake3Hash::new(blake3::hash(text.as_bytes()).to_hex().to_string())
        };
        let content_text = truncate_for_db_utf8(text).to_owned();
        sqlx::query(
            "INSERT INTO artifacts (id, session_id, turn_id, card_id, chat_id, invocation_id,
                producer, iteration, name, relative_path, artifact_type, mime, blake3_hash,
                size_bytes, created_at_utc_ms, content_text, offloaded)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        )
        .bind(&record.id)
        .bind(record.session_id.0.as_str())
        .bind(record.turn_id.0.as_str())
        .bind(record.card_id.as_ref().map(|c| c.0.as_str()))
        .bind(record.chat_id.as_deref())
        .bind(record.invocation_id.as_deref())
        .bind(&record.producer)
        .bind(i64::from(record.iteration))
        .bind(&record.name)
        .bind(&record.relative_path)
        .bind(type_to_str(record.artifact_type)?)
        .bind(&record.mime)
        .bind(record.blake3_hash.as_str())
        .bind(i64::try_from(record.size_bytes).unwrap_or(i64::MAX))
        .bind(record.created_at_utc_ms)
        .bind(&content_text)
        .bind(i64::from(offloaded))
        .execute(self.pool())
        .await?;
        Ok(StoredArtifact {
            record,
            content_text,
            offloaded,
        })
    }

    /// Artifacts matching every set field of `filter`, oldest first.
    pub async fn list_artifacts(
        &self,
        filter: &ArtifactFilter,
    ) -> Result<Vec<ArtifactRecord>, DaemonError> {
        let type_str = filter.artifact_type.map(type_to_str).transpose()?;
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SELECT_COLUMNS} WHERE (?1 IS NULL OR session_id = ?1) AND (?2 IS NULL OR turn_id = ?2)
               AND (?3 IS NULL OR card_id = ?3) AND (?4 IS NULL OR chat_id = ?4)
               AND (?5 IS NULL OR invocation_id = ?5) AND (?6 IS NULL OR artifact_type = ?6)
             ORDER BY created_at_utc_ms ASC, id ASC"
        )))
        .bind(filter.session_id.as_ref().map(|v| v.0.as_str()))
        .bind(filter.turn_id.as_ref().map(|v| v.0.as_str()))
        .bind(filter.card_id.as_ref().map(|v| v.0.as_str()))
        .bind(filter.chat_id.as_deref())
        .bind(filter.invocation_id.as_deref())
        .bind(type_str)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|row| row_to_artifact(row).map(|a| a.record))
            .collect()
    }

    /// One artifact with its stored text, or `None` when this workspace has no such id.
    pub async fn get_artifact(&self, id: &str) -> Result<Option<StoredArtifact>, DaemonError> {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "{SELECT_COLUMNS} WHERE id = ?1"
        )))
        .bind(id)
        .fetch_optional(self.pool())
        .await?
        .as_ref()
        .map(row_to_artifact)
        .transpose()
    }
}
