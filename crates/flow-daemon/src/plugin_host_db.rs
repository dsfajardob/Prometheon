#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The host's own rows for the plugin host API (D-093, ruling 7 of Line C): run batches, their
//! runs and proposals, in the project's store and in tables that are the same for every plugin.
//! No table carries a plugin's name: the plugin is a column. They are the project's record of
//! what ran and what was changed, so uninstalling a plugin, with its data or without, leaves
//! them.
//!
//! Workspace schema step 67 adds them, and the plugin a trial run was started for
//! (`trial_runs.plugin_json`, read back as `TrialRunSummary::plugin`).

use flow_contracts::{
    PluginId, PluginProposal, PluginProposalId, PluginProposalStatus, PluginRunBatchId,
    PluginRunBatchStatus, PluginRunBatchView, PluginRunRef, PluginRunSpec, PluginRunView,
    ProjectId, RunId, now_utc_ms,
};
use flow_engine::mask_json_text;
use sqlx::Row;

use crate::{db::WorkspaceDb, error::DaemonError};

/// Workspace schema step 67 (Line C, C4): the host's tables of run batches, their runs and
/// proposals, and the plugin of a trial run. Statements are split on semicolons, so no comment
/// holds one.
pub(crate) const MIGRATION_C4_PLUGIN_HOST: &str = "
CREATE TABLE IF NOT EXISTS plugin_run_batches (
    batch_id TEXT PRIMARY KEY,
    plugin_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    group_key TEXT,
    state TEXT NOT NULL,
    is_open INTEGER NOT NULL,
    view_json TEXT NOT NULL,
    requested_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_plugin_run_batches_plugin
    ON plugin_run_batches(plugin_id, is_open, requested_at_utc_ms DESC);
CREATE TABLE IF NOT EXISTS plugin_batch_runs (
    batch_id TEXT NOT NULL,
    run_key TEXT NOT NULL,
    position INTEGER NOT NULL,
    spec_json TEXT NOT NULL,
    view_json TEXT NOT NULL,
    run_id TEXT,
    PRIMARY KEY (batch_id, run_key)
);
CREATE TABLE IF NOT EXISTS plugin_proposals (
    proposal_id TEXT PRIMARY KEY,
    plugin_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    group_key TEXT,
    status TEXT NOT NULL,
    proposal_json TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_plugin_proposals_plugin
    ON plugin_proposals(plugin_id, status, created_at_utc_ms DESC);
ALTER TABLE trial_runs ADD COLUMN plugin_json TEXT
";

/// The state word a batch is stored under (its status's tag).
fn state_word(status: &PluginRunBatchStatus) -> &'static str {
    match status {
        PluginRunBatchStatus::AwaitingConfirmation => "awaiting_confirmation",
        PluginRunBatchStatus::Running => "running",
        PluginRunBatchStatus::Paused { .. } => "paused",
        PluginRunBatchStatus::Finished => "finished",
        PluginRunBatchStatus::Stopped { .. } => "stopped",
        PluginRunBatchStatus::Declined => "declined",
    }
}

/// Whether a batch waits for the user or runs.
#[must_use]
pub(crate) const fn is_open(status: &PluginRunBatchStatus) -> bool {
    match status {
        PluginRunBatchStatus::AwaitingConfirmation
        | PluginRunBatchStatus::Running
        | PluginRunBatchStatus::Paused { .. } => true,
        PluginRunBatchStatus::Finished
        | PluginRunBatchStatus::Stopped { .. }
        | PluginRunBatchStatus::Declined => false,
    }
}

fn status_word(status: PluginProposalStatus) -> &'static str {
    match status {
        PluginProposalStatus::Pending => "pending",
        PluginProposalStatus::Accepted => "accepted",
        PluginProposalStatus::AcceptedAfterEdit => "accepted_after_edit",
        PluginProposalStatus::Refused => "refused",
        PluginProposalStatus::Undone => "undone",
    }
}

/// A batch as stored: its view with its runs, and the spec of each run in the same order.
#[derive(Clone, Debug)]
pub(crate) struct StoredBatch {
    pub project_id: ProjectId,
    pub view: PluginRunBatchView,
    pub specs: Vec<PluginRunSpec>,
}

impl WorkspaceDb {
    /// Writes `view` (its row and every run's row) in one transaction. A run whose key is in
    /// `new_specs` is written with that spec; every other run of `view` must be stored already.
    pub(crate) async fn save_plugin_batch(
        &self,
        project_id: &ProjectId,
        view: &PluginRunBatchView,
        new_specs: &[PluginRunSpec],
    ) -> Result<(), DaemonError> {
        let head = PluginRunBatchView {
            runs: Vec::new(),
            ..view.clone()
        };
        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "INSERT INTO plugin_run_batches (batch_id, plugin_id, project_id, group_key, state,
                 is_open, view_json, requested_at_utc_ms, updated_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(batch_id) DO UPDATE SET state = excluded.state,
                 is_open = excluded.is_open, view_json = excluded.view_json,
                 updated_at_utc_ms = excluded.updated_at_utc_ms",
        )
        .bind(view.batch_id.as_str())
        .bind(view.plugin_id.as_str())
        .bind(project_id.as_str())
        .bind(view.group.as_deref())
        .bind(state_word(&view.status))
        .bind(i64::from(is_open(&view.status)))
        .bind(serde_json::to_string(&head)?)
        .bind(view.requested_at_utc_ms)
        .bind(now_utc_ms())
        .execute(&mut *tx)
        .await?;
        for (position, run) in view.runs.iter().enumerate() {
            let position = i64::try_from(position).unwrap_or(i64::MAX);
            let run_json = serde_json::to_string(run)?;
            let run_id = run.run_id.as_ref().map(RunId::as_str);
            if let Some(spec) = new_specs.iter().find(|s| s.key == run.key) {
                sqlx::query(
                    "INSERT INTO plugin_batch_runs (batch_id, run_key, position, spec_json,
                         view_json, run_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(batch_id, run_key) DO UPDATE SET position = excluded.position,
                         spec_json = excluded.spec_json, view_json = excluded.view_json,
                         run_id = excluded.run_id",
                )
                .bind(view.batch_id.as_str())
                .bind(&run.key)
                .bind(position)
                .bind(serde_json::to_string(spec)?)
                .bind(&run_json)
                .bind(run_id)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "UPDATE plugin_batch_runs SET position = ?3, view_json = ?4, run_id = ?5
                     WHERE batch_id = ?1 AND run_key = ?2",
                )
                .bind(view.batch_id.as_str())
                .bind(&run.key)
                .bind(position)
                .bind(&run_json)
                .bind(run_id)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// One batch of `plugin` with its runs and their specs; `None` when it has none by that id.
    pub(crate) async fn plugin_batch(
        &self,
        plugin: &PluginId,
        batch_id: &PluginRunBatchId,
    ) -> Result<Option<StoredBatch>, DaemonError> {
        let row: Option<(String, String)> = sqlx::query_as(
            "SELECT project_id, view_json FROM plugin_run_batches
             WHERE batch_id = ?1 AND plugin_id = ?2",
        )
        .bind(batch_id.as_str())
        .bind(plugin.as_str())
        .fetch_optional(self.pool())
        .await?;
        let Some((project_id, head)) = row else {
            return Ok(None);
        };
        let mut view: PluginRunBatchView = serde_json::from_str(&head)?;
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT spec_json, view_json FROM plugin_batch_runs WHERE batch_id = ?1
             ORDER BY position",
        )
        .bind(batch_id.as_str())
        .fetch_all(self.pool())
        .await?;
        let mut specs = Vec::with_capacity(rows.len());
        for (spec, run) in rows {
            specs.push(serde_json::from_str::<PluginRunSpec>(&spec)?);
            view.runs.push(serde_json::from_str::<PluginRunView>(&run)?);
        }
        Ok(Some(StoredBatch {
            project_id: ProjectId::new(project_id),
            view,
            specs,
        }))
    }

    /// The batches of `plugin` (every plugin's with `None`), newest first, optionally of one
    /// group and only the open ones.
    pub(crate) async fn plugin_batches(
        &self,
        plugin: Option<&PluginId>,
        group: Option<&str>,
        open_only: bool,
    ) -> Result<Vec<PluginRunBatchView>, DaemonError> {
        let rows = sqlx::query(
            "SELECT batch_id, plugin_id FROM plugin_run_batches
             WHERE (?1 IS NULL OR plugin_id = ?1) AND (?2 IS NULL OR group_key = ?2)
               AND (?3 = 0 OR is_open = 1)
             ORDER BY requested_at_utc_ms DESC, rowid DESC",
        )
        .bind(plugin.map(PluginId::as_str))
        .bind(group)
        .bind(i64::from(open_only))
        .fetch_all(self.pool())
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let (batch, plugin): (String, String) = (row.try_get(0)?, row.try_get(1)?);
            let found = self
                .plugin_batch(&PluginId::new(plugin), &PluginRunBatchId::new(batch))
                .await?;
            out.extend(found.map(|b| b.view));
        }
        Ok(out)
    }

    /// Every open batch of this store, by plugin: what a stopped daemon left open.
    pub(crate) async fn open_plugin_batches(
        &self,
    ) -> Result<Vec<(PluginId, PluginRunBatchId)>, DaemonError> {
        let rows: Vec<(String, String)> =
            sqlx::query_as("SELECT plugin_id, batch_id FROM plugin_run_batches WHERE is_open = 1")
                .fetch_all(self.pool())
                .await?;
        Ok(rows
            .into_iter()
            .map(|(p, b)| (PluginId::new(p), PluginRunBatchId::new(b)))
            .collect())
    }

    /// Marks a trial run as started by a plugin, for its batch and key.
    pub(crate) async fn set_trial_plugin(
        &self,
        run_id: &RunId,
        plugin: &PluginRunRef,
    ) -> Result<(), DaemonError> {
        let raw = serde_json::to_string(plugin)?;
        let masked = mask_json_text(&raw);
        sqlx::query("UPDATE trial_runs SET plugin_json = ?1 WHERE run_id = ?2")
            .bind(masked.as_ref())
            .bind(run_id.as_str())
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Writes `proposal` (inserted the first time).
    pub(crate) async fn save_plugin_proposal(
        &self,
        project_id: &ProjectId,
        proposal: &PluginProposal,
    ) -> Result<(), DaemonError> {
        sqlx::query(
            "INSERT INTO plugin_proposals (proposal_id, plugin_id, project_id, group_key, status,
                 proposal_json, created_at_utc_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(proposal_id) DO UPDATE SET status = excluded.status,
                 proposal_json = excluded.proposal_json",
        )
        .bind(proposal.proposal_id.as_str())
        .bind(proposal.plugin_id.as_str())
        .bind(project_id.as_str())
        .bind(proposal.group.as_deref())
        .bind(status_word(proposal.status))
        .bind(serde_json::to_string(proposal)?)
        .bind(proposal.created_at_utc_ms)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// One proposal of `plugin`; `None` when it has none by that id.
    pub(crate) async fn plugin_proposal(
        &self,
        plugin: &PluginId,
        id: &PluginProposalId,
    ) -> Result<Option<PluginProposal>, DaemonError> {
        let row: Option<(String,)> = sqlx::query_as(
            "SELECT proposal_json FROM plugin_proposals WHERE proposal_id = ?1 AND plugin_id = ?2",
        )
        .bind(id.as_str())
        .bind(plugin.as_str())
        .fetch_optional(self.pool())
        .await?;
        row.map(|(raw,)| serde_json::from_str(&raw))
            .transpose()
            .map_err(DaemonError::from)
    }

    /// The proposals of `plugin` (every plugin's with `None`), newest first, optionally of one
    /// group and one status.
    pub(crate) async fn plugin_proposals(
        &self,
        plugin: Option<&PluginId>,
        group: Option<&str>,
        status: Option<PluginProposalStatus>,
    ) -> Result<Vec<PluginProposal>, DaemonError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT proposal_json FROM plugin_proposals
             WHERE (?1 IS NULL OR plugin_id = ?1) AND (?2 IS NULL OR group_key = ?2)
               AND (?3 IS NULL OR status = ?3)
             ORDER BY created_at_utc_ms DESC, rowid DESC",
        )
        .bind(plugin.map(PluginId::as_str))
        .bind(group)
        .bind(status.map(status_word))
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(|(raw,)| serde_json::from_str(&raw).map_err(DaemonError::from))
            .collect()
    }

    /// How many proposals of `plugin` wait for the user.
    pub(crate) async fn pending_plugin_proposals(
        &self,
        plugin: &PluginId,
    ) -> Result<u32, DaemonError> {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM plugin_proposals WHERE plugin_id = ?1 AND status = 'pending'",
        )
        .bind(plugin.as_str())
        .fetch_one(self.pool())
        .await?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }
}
