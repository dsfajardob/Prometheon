#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A project's optional art direction in the workspace store (`art_direction`, HC8).
//!
//! One singleton row per workspace holds the [`ArtDirection`] JSON, its monotonic `revision`
//! (starting at `1` on the first save), and `updated_at_utc_ms`.
//! [`WorkspaceDb::save_art_direction`] is the sole writer.

use flow_contracts::{ArtDirection, now_utc_ms};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use crate::{WorkspaceDb, error::DaemonError};

/// Conflict message returned when [`WorkspaceDb::save_art_direction`] receives a stale
/// `base_revision`.
pub const ART_DIRECTION_CONFLICT_MESSAGE: &str =
    "The art direction was changed in the meantime. Read it again.";

fn row_to_art_direction(row: &SqliteRow) -> Result<(ArtDirection, u32, i64), DaemonError> {
    let body_json: String = row.try_get("body_json")?;
    let raw_revision: i64 = row.try_get("revision")?;
    let updated_at_utc_ms: i64 = row.try_get("updated_at_utc_ms")?;

    let revision = u32::try_from(raw_revision).map_err(|_| {
        DaemonError::Database(format!(
            "invalid art_direction revision in database: {raw_revision}"
        ))
    })?;
    if revision == 0 {
        return Err(DaemonError::Database(
            "invalid art_direction revision in database: 0".to_owned(),
        ));
    }

    let art_direction: ArtDirection = serde_json::from_str(&body_json)?;
    Ok((art_direction, revision, updated_at_utc_ms))
}

async fn load_in_tx(
    conn: &mut SqliteConnection,
) -> Result<Option<(ArtDirection, u32, i64)>, DaemonError> {
    let row = sqlx::query(
        "SELECT body_json, revision, updated_at_utc_ms FROM art_direction WHERE singleton = 1",
    )
    .fetch_optional(&mut *conn)
    .await?;
    row.as_ref().map(row_to_art_direction).transpose()
}

impl WorkspaceDb {
    /// Reads the project's stored art direction: `(art_direction, revision, updated_at_utc_ms)`,
    /// or `None` before the first save. Read-only.
    pub async fn get_art_direction(&self) -> Result<Option<(ArtDirection, u32, i64)>, DaemonError> {
        let row = sqlx::query(
            "SELECT body_json, revision, updated_at_utc_ms FROM art_direction WHERE singleton = 1",
        )
        .fetch_optional(self.pool())
        .await?;
        row.as_ref().map(row_to_art_direction).transpose()
    }

    /// Saves the project's art direction in one `BEGIN IMMEDIATE` transaction and returns the
    /// revision in force.
    ///
    /// - Starts `revision` at `1` on the first save and raises it by `1` on each changed save.
    /// - Refuses with [`DaemonError::Conflict`] (carrying `current_version = current_revision`)
    ///   when `base_revision` is `Some(expected)` and `expected != current_revision` (`0` before
    ///   the first save).
    /// - When a row already exists and equals `body`, writes nothing (keeping both `revision` and
    ///   `updated_at_utc_ms`) and returns the current revision.
    pub async fn save_art_direction(
        &self,
        body: &ArtDirection,
        base_revision: Option<u32>,
    ) -> Result<u32, DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let existing = load_in_tx(&mut tx).await?;
        let current_revision = existing.as_ref().map_or(0, |(_, rev, _)| *rev);

        if let Some(expected) = base_revision
            && expected != current_revision
        {
            tx.rollback().await?;
            return Err(DaemonError::Conflict {
                message: ART_DIRECTION_CONFLICT_MESSAGE.to_owned(),
                current_version: i64::from(current_revision),
            });
        }

        if let Some((stored, rev, _)) = &existing
            && stored == body
        {
            tx.rollback().await?;
            return Ok(*rev);
        }

        let next_revision = current_revision
            .checked_add(1)
            .ok_or_else(|| DaemonError::Internal("art direction revision overflow".to_owned()))?;
        let body_json = serde_json::to_string(body)?;
        let updated_at_utc_ms = now_utc_ms();

        if existing.is_none() {
            sqlx::query(
                "INSERT INTO art_direction (singleton, body_json, revision, updated_at_utc_ms)
                 VALUES (1, ?1, ?2, ?3)",
            )
            .bind(&body_json)
            .bind(i64::from(next_revision))
            .bind(updated_at_utc_ms)
            .execute(&mut *tx)
            .await?;
        } else {
            sqlx::query(
                "UPDATE art_direction
                 SET body_json = ?1, revision = ?2, updated_at_utc_ms = ?3
                 WHERE singleton = 1",
            )
            .bind(&body_json)
            .bind(i64::from(next_revision))
            .bind(updated_at_utc_ms)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(next_revision)
    }
}
