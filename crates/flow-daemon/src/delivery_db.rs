#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Delivery history in the workspace store (`<workspace>/.prometheon/store.db`, migration
//! `epc009_git_delivery.sql`): one [`DeliveryRecord`] per delivery and folder (HC8).

use flow_contracts::{DeliveryRecord, SessionId};

use crate::{WorkspaceDb, error::DaemonError};

impl WorkspaceDb {
    /// Keeps a delivery that reached a target branch. Writing the same delivery again
    /// replaces it (a taken-back mark is added that way).
    pub async fn save_delivery(&self, record: &DeliveryRecord) -> Result<(), DaemonError> {
        let json = serde_json::to_string(record)
            .map_err(|err| DaemonError::Internal(format!("delivery record: {err}")))?;
        sqlx::query(
            "INSERT INTO deliveries (delivery_id, session_id, folder_id, delivered_at_utc_ms, \
             record_json) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(delivery_id) DO UPDATE SET \
             record_json = excluded.record_json",
        )
        .bind(record.delivery_id.as_str())
        .bind(record.session_id.as_ref().map(SessionId::as_str))
        .bind(record.folder_id.as_deref())
        .bind(record.delivered_at_utc_ms)
        .bind(json)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// The session's deliveries, oldest first.
    pub async fn list_session_deliveries(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<DeliveryRecord>, DaemonError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT record_json FROM deliveries WHERE session_id = ?1 \
             ORDER BY delivered_at_utc_ms, delivery_id",
        )
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|json| {
                serde_json::from_str(json)
                    .map_err(|err| DaemonError::Database(format!("bad delivery record: {err}")))
            })
            .collect()
    }
}
