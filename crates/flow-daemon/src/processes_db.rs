#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Workspace-scoped SQLite persistence for tracked work processes and crashed-run interruption
//! (`<workspace>/.prometheon/store.db`, EPC-018, HC8).

use std::collections::HashSet;

use flow_contracts::{
    EventStore, NewEvent, RunEvent, RunId, RunStatus, SessionId, TrackedProcessRecord,
    TrackedProcessState,
};

use crate::{
    db::{WorkspaceDb, now_unix_ms, run_status_from_str, run_status_to_str},
    error::DaemonError,
};

/// Pure serialization of [`TrackedProcessState`] to its SQLite text value.
#[must_use]
pub const fn tracked_process_state_to_str(state: TrackedProcessState) -> &'static str {
    match state {
        TrackedProcessState::Launching => "launching",
        TrackedProcessState::Running => "running",
        TrackedProcessState::Exited => "exited",
        TrackedProcessState::TerminatedOrphan => "terminated_orphan",
        TrackedProcessState::Retired => "retired",
    }
}

impl WorkspaceDb {
    /// Atomically marks a single open (`Queued`/`Running`) run `Interrupted`, preserving partial
    /// tokens and appending its terminal event only when the `runs` update succeeds (rolling back
    /// the status to `prev_status` if event append fails).
    pub(crate) async fn interrupt_run_if_open(
        &self,
        run_id: &RunId,
        prev_status: RunStatus,
        sid: Option<SessionId>,
        min_in: i64,
        min_out: i64,
        reason: &str,
    ) -> Result<bool, DaemonError> {
        let finished_at_ms = now_unix_ms();
        let res = sqlx::query(
            "UPDATE runs
             SET status = ?1,
                 finished_at_ms = ?2,
                 input_tokens = MAX(input_tokens, ?3),
                 output_tokens = MAX(output_tokens, ?4),
                 error = ?5
             WHERE id = ?6 AND status IN ('Queued', 'Running')",
        )
        .bind(run_status_to_str(RunStatus::Interrupted))
        .bind(i64::try_from(finished_at_ms).unwrap_or(i64::MAX))
        .bind(min_in.max(0))
        .bind(min_out.max(0))
        .bind(reason)
        .bind(run_id.as_str())
        .execute(self.pool())
        .await?;
        if res.rows_affected() == 0 {
            return Ok(false);
        }

        let event = RunEvent::RunStateChanged {
            run_id: run_id.clone(),
            status: RunStatus::Interrupted,
            timestamp_unix_ms: finished_at_ms,
            error: Some(reason.to_owned()),
        };
        if let Err(err) = self
            .event_store()
            .append(NewEvent::run(run_id.clone(), sid, event))
            .await
        {
            let _ = sqlx::query(
                "UPDATE runs SET status = ?1, finished_at_ms = NULL, error = NULL
                 WHERE id = ?2 AND status = ?3",
            )
            .bind(run_status_to_str(prev_status))
            .bind(run_id.as_str())
            .bind(run_status_to_str(RunStatus::Interrupted))
            .execute(self.pool())
            .await;
            return Err(DaemonError::Contract(err));
        }

        Ok(true)
    }

    /// Marks every non-active `Queued`/`Running` run `Interrupted`, preserving partial tokens
    /// and appending its terminal event only after the atomic `runs` update succeeds.
    pub async fn interrupt_crashed_runs(
        &self,
        active_run_ids: &HashSet<RunId>,
        reason: &str,
    ) -> Result<Vec<RunId>, DaemonError> {
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT id, input_tokens, output_tokens FROM runs
             WHERE status IN ('Queued', 'Running') ORDER BY started_at_ms ASC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;
        let mut interrupted = Vec::new();
        for (raw_id, run_in, run_out) in rows {
            let run_id = RunId::new(raw_id);
            if active_run_ids.contains(&run_id) {
                continue;
            }
            let (node_in, node_out): (i64, i64) = sqlx::query_as(
                "SELECT COALESCE(SUM(input_tokens), 0), COALESCE(SUM(output_tokens), 0)
                 FROM node_runs WHERE run_id = ?1",
            )
            .bind(run_id.as_str())
            .fetch_one(self.pool())
            .await?;
            let sid = self.find_session_for_run(&run_id).await?;
            let Some(prev_status @ (RunStatus::Queued | RunStatus::Running)) =
                self.get_run_status(&run_id).await?
            else {
                continue;
            };
            if self
                .interrupt_run_if_open(
                    &run_id,
                    prev_status,
                    sid,
                    run_in.max(node_in),
                    run_out.max(node_out),
                    reason,
                )
                .await?
            {
                interrupted.push(run_id);
            }
        }
        Ok(interrupted)
    }

    /// Returns the persisted [`RunStatus`] for `run_id`, or `None` if absent.
    pub async fn get_run_status(&self, run_id: &RunId) -> Result<Option<RunStatus>, DaemonError> {
        let raw: Option<String> = sqlx::query_scalar("SELECT status FROM runs WHERE id = ?1")
            .bind(run_id.as_str())
            .fetch_optional(self.pool())
            .await?;
        raw.as_deref().map(run_status_from_str).transpose()
    }

    /// Resolves the owning [`SessionId`] for `run_id` from invocations, events, or sessions.
    pub async fn find_session_for_run(
        &self,
        run_id: &RunId,
    ) -> Result<Option<SessionId>, DaemonError> {
        let sid: Option<String> = sqlx::query_scalar(
            "SELECT COALESCE(
                (SELECT session_id FROM invocations WHERE run_id = ?1 AND session_id IS NOT NULL LIMIT 1),
                (SELECT session_id FROM events WHERE run_id = ?1 AND session_id IS NOT NULL LIMIT 1),
                (SELECT id FROM sessions WHERE json_extract(session_json, '$.linked_run_id') = ?1 LIMIT 1)
             )",
        )
        .bind(run_id.as_str())
        .fetch_one(self.pool())
        .await?;
        Ok(sid.map(SessionId::new))
    }

    /// Inserts or updates a [`TrackedProcessRecord`] in this workspace's `processes` table.
    pub async fn upsert_tracked_process(
        &self,
        record: &TrackedProcessRecord,
    ) -> Result<(), DaemonError> {
        let record_json = serde_json::to_string(record)?;
        sqlx::query(
            "INSERT INTO processes (
                id, daemon_pid, executable, state, pid, pgid, run_id, session_id,
                registered_at_utc_ms, finished_at_utc_ms, resolution_note, record_json
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
                daemon_pid = excluded.daemon_pid, executable = excluded.executable,
                state = excluded.state, pid = excluded.pid, pgid = excluded.pgid,
                run_id = excluded.run_id, session_id = excluded.session_id,
                finished_at_utc_ms = excluded.finished_at_utc_ms,
                resolution_note = excluded.resolution_note, record_json = excluded.record_json",
        )
        .bind(&record.id)
        .bind(i64::from(record.daemon_pid))
        .bind(&record.executable)
        .bind(tracked_process_state_to_str(record.state))
        .bind(record.pid.map(i64::from))
        .bind(record.pgid.map(i64::from))
        .bind(record.run_id.as_ref().map(RunId::as_str))
        .bind(record.session_id.as_ref().map(SessionId::as_str))
        .bind(record.registered_at_utc_ms)
        .bind(record.finished_at_utc_ms)
        .bind(record.resolution_note.as_deref())
        .bind(&record_json)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Deletes a tracked process row on normal exit or launch failure.
    pub async fn delete_tracked_process(&self, process_id: &str) -> Result<bool, DaemonError> {
        let res = sqlx::query("DELETE FROM processes WHERE id = ?1")
            .bind(process_id)
            .execute(self.pool())
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Lists all open (`launching` / `running`) tracked process rows in registration order.
    pub async fn list_open_tracked_processes(
        &self,
    ) -> Result<Vec<TrackedProcessRecord>, DaemonError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT record_json FROM processes
             WHERE state IN ('launching', 'running') ORDER BY registered_at_utc_ms ASC, id ASC",
        )
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|raw| serde_json::from_str(raw).map_err(DaemonError::from))
            .collect()
    }

    /// Marks an open tracked process row resolved (`TerminatedOrphan` or `Retired`).
    pub async fn resolve_tracked_process(
        &self,
        record: &TrackedProcessRecord,
        state: TrackedProcessState,
        finished_at_utc_ms: i64,
        resolution_note: Option<&str>,
    ) -> Result<bool, DaemonError> {
        let mut updated = record.clone();
        updated.state = state;
        updated.finished_at_utc_ms = Some(finished_at_utc_ms);
        updated.resolution_note = resolution_note.map(str::to_owned);
        let record_json = serde_json::to_string(&updated)?;
        let res = sqlx::query(
            "UPDATE processes SET state = ?1, finished_at_utc_ms = ?2, resolution_note = ?3, record_json = ?4
             WHERE id = ?5 AND state IN ('launching', 'running')",
        )
        .bind(tracked_process_state_to_str(state))
        .bind(finished_at_utc_ms)
        .bind(resolution_note)
        .bind(&record_json)
        .bind(&record.id)
        .execute(self.pool())
        .await?;
        Ok(res.rows_affected() > 0)
    }
}
