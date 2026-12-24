#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The record of each round of a session (`session_rounds`, ROUND-03), in the workspace store
//! (HC8): a row is opened when the round starts and closed once when it ends, with how it ended
//! and the tokens its runs used. Every driven session writes them, also one that runs once. The
//! driver writes; `GET /api/sessions/{id}/rounds` only reads. The reason and the summary are
//! stored with key-shaped values masked (MASKING).

use std::num::NonZeroU32;

use flow_contracts::{RoundEnding, RoundSummary, RunId, SessionId, SessionRoundRecord, TokenUsage};
use flow_engine::{mask_json_text, mask_secrets};
use sqlx::Row;

use crate::{dashboard_recorder::list_round_run_ids, db::WorkspaceDb, error::DaemonError};

impl WorkspaceDb {
    /// Opens round `number` of `sid` at `at`; a round opened before keeps its start.
    pub async fn open_session_round(
        &self,
        sid: &SessionId,
        number: NonZeroU32,
        at: i64,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            "INSERT INTO session_rounds (session_id, number, started_at_utc_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(session_id, number) DO NOTHING",
        )
        .bind(sid.as_str())
        .bind(i64::from(number.get()))
        .bind(at)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Closes round `number` of `sid` at `at`, once: a round already closed keeps its row.
    pub async fn close_session_round(
        &self,
        sid: &SessionId,
        number: NonZeroU32,
        at: i64,
        (ending, reason): (RoundEnding, Option<&str>),
        tokens: TokenUsage,
    ) -> Result<(), DaemonError> {
        let ending = serde_json::to_value(ending)?;
        sqlx::query(
            "UPDATE session_rounds SET ended_at_utc_ms = ?3, ending = ?4, reason = ?5,
                 input_tokens = ?6, output_tokens = ?7
             WHERE session_id = ?1 AND number = ?2 AND ended_at_utc_ms IS NULL",
        )
        .bind(sid.as_str())
        .bind(i64::from(number.get()))
        .bind(at)
        .bind(ending.as_str())
        .bind(reason.map(mask_secrets).as_deref())
        .bind(i64::try_from(tokens.input_tokens).unwrap_or(i64::MAX))
        .bind(i64::try_from(tokens.output_tokens).unwrap_or(i64::MAX))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Leaves round `number` of `sid` its one line (ROUND-03D), in one transaction: its
    /// checkpoints and the events of its `runs` go, except the usage and the starts and ends of
    /// rounds, and `summary` is written. A round that has its line already keeps it.
    pub async fn compact_session_round(
        &self,
        sid: &SessionId,
        number: NonZeroU32,
        runs: &[RunId],
        summary: RoundSummary,
    ) -> Result<(), DaemonError> {
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "DELETE FROM session_checkpoints
             WHERE session_id = ?1 AND json_extract(checkpoint_json, '$.round') = ?2",
        )
        .bind(sid.as_str())
        .bind(i64::from(number.get()))
        .execute(&mut *tx)
        .await?;
        for run in runs {
            sqlx::query(
                "DELETE FROM events WHERE run_id = ?1 AND kind NOT IN
                     ('session.usage_recorded', 'session.round_started', 'session.round_ended')",
            )
            .bind(run.as_str())
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "UPDATE session_rounds SET summary_json = ?3
             WHERE session_id = ?1 AND number = ?2 AND summary_json IS NULL",
        )
        .bind(sid.as_str())
        .bind(i64::from(number.get()))
        .bind(mask_json_text(&serde_json::to_string(&summary)?).as_ref())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The rounds of `sid`, first to last.
    pub async fn list_session_rounds(
        &self,
        sid: &SessionId,
    ) -> Result<Vec<SessionRoundRecord>, DaemonError> {
        let rows = sqlx::query(
            "SELECT number, started_at_utc_ms, ended_at_utc_ms, ending, reason, input_tokens,
                 output_tokens, summary_json
             FROM session_rounds WHERE session_id = ?1 ORDER BY number",
        )
        .bind(sid.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(round_record).collect()
    }
}

/// The tokens the runs started in round `round` of `sid` used, read from their records.
pub(crate) async fn round_tokens(
    db: &WorkspaceDb,
    sid: &SessionId,
    round: u32,
) -> Result<TokenUsage, DaemonError> {
    let mut total = TokenUsage::default();
    for run_id in list_round_run_ids(db, sid, round).await? {
        if let Some(details) = db.get_run_details(&run_id).await? {
            total = total.saturating_add(&details.summary.total_tokens);
        }
    }
    Ok(total)
}

fn round_record(row: &sqlx::sqlite::SqliteRow) -> Result<SessionRoundRecord, DaemonError> {
    let number: i64 = row.try_get("number")?;
    let number = (u32::try_from(number).ok())
        .and_then(NonZeroU32::new)
        .ok_or_else(|| DaemonError::Database(format!("a round numbered {number}")))?;
    let ending: Option<String> = row.try_get("ending")?;
    let ending: Option<RoundEnding> = ending
        .map(|e| serde_json::from_value(serde_json::Value::String(e)))
        .transpose()?;
    let summary: Option<String> = row.try_get("summary_json")?;
    let summary: Option<RoundSummary> = summary.map(|s| serde_json::from_str(&s)).transpose()?;
    let count = |name: &str| -> Result<u64, DaemonError> {
        Ok(u64::try_from(row.try_get::<i64, _>(name)?).unwrap_or(0))
    };
    Ok(SessionRoundRecord {
        number,
        started_at_utc_ms: row.try_get("started_at_utc_ms")?,
        ended_at_utc_ms: row.try_get("ended_at_utc_ms")?,
        ending,
        reason: row.try_get("reason")?,
        tokens: TokenUsage {
            input_tokens: count("input_tokens")?,
            output_tokens: count("output_tokens")?,
        },
        summary,
    })
}
