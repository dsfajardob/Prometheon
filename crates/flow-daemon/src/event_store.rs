//! Durable per-workspace event log implementing [`flow_contracts::EventStore`].
//!
//! Because log output is coalesced in 33 ms windows per `(node_id, stream)` before appending
//! (`LOG_COALESCE_INTERVAL_MS`), a long run writes at most ~30 log-chunk rows per second per
//! active node stream (at most ~90 rows per second across stdout, stderr, and system for one
//! active node, scaled by the nodes running at once).
//!
//! The text of coalesced log chunks is stored in the `events` table as well as in the run's
//! log files under `<workspace>/.prometheon/runs/<run>/logs`, so the table grows by about the
//! size of the logs (decision D-053 keeps it that way until the Replay view is built).

use async_trait::async_trait;
use flow_contracts::{
    ContractError, ContractResult, EventFilter, EventPayload, EventStore, FlowSettings, NewEvent,
    RunEvent, RunId, SessionEvent, SessionId, StoredEvent, now_utc_ms,
};
use sqlx::{Row, SqliteConnection, SqlitePool, sqlite::SqliteRow};
use tokio::sync::{Mutex, MutexGuard, broadcast};

const EVENT_BROADCAST_CAPACITY: usize = 4096;

/// Pure classification of an [`EventPayload`] into its stored `events.kind` tag.
#[must_use]
pub const fn event_kind_label(payload: &EventPayload) -> &'static str {
    match payload {
        EventPayload::Run(event) => match event {
            RunEvent::RunStateChanged { .. } => "run.state_changed",
            RunEvent::NodeStateChanged { .. } => "run.node_state_changed",
            RunEvent::NodeTelemetry { .. } => "run.node_telemetry",
            RunEvent::NodeLogChunk { .. } => "run.node_log_chunk",
            RunEvent::NodeOutputProduced { .. } => "run.node_output_produced",
            RunEvent::LoopBreakTriggered { .. } => "run.loop_break_triggered",
            RunEvent::NodeLogSealed { .. } => "run.node_log_sealed",
            RunEvent::GuardWarning(_) => "run.guard_warning",
        },
        EventPayload::Session(event) => match event {
            SessionEvent::SessionStarted { .. } => "session.session_started",
            SessionEvent::SettingsChanged { .. } => "session.settings_changed",
            SessionEvent::SessionPausing { .. } => "session.session_pausing",
            SessionEvent::SessionPaused { .. } => "session.session_paused",
            SessionEvent::SessionResumed { .. } => "session.session_resumed",
            SessionEvent::SessionFinished { .. } => "session.session_finished",
            SessionEvent::SessionReopened { .. } => "session.session_reopened",
            SessionEvent::RoundStarted { .. } => "session.round_started",
            SessionEvent::TurnStarted { .. } => "session.turn_started",
            SessionEvent::TurnFinished { .. } => "session.turn_finished",
            SessionEvent::TurnHeld { .. } => "session.turn_held",
            SessionEvent::StepRunStarted { .. } => "session.step_run_started",
            SessionEvent::StepRunFinished { .. } => "session.step_run_finished",
            SessionEvent::RunCut { .. } => "session.run_cut",
            SessionEvent::OutputSubmitted { .. } => "session.output_submitted",
            SessionEvent::OutputChecked { .. } => "session.output_checked",
            SessionEvent::SpecChecked { .. } => "session.spec_checked",
            SessionEvent::GateOpened { .. } => "session.gate_opened",
            SessionEvent::GateResolved { .. } => "session.gate_resolved",
            SessionEvent::CardCreated { .. } => "session.card_created",
            SessionEvent::CardMoved { .. } => "session.card_moved",
            SessionEvent::CardRunStarted { .. } => "session.card_run_started",
            SessionEvent::CardRunFinished { .. } => "session.card_run_finished",
            SessionEvent::CardMerged { .. } => "session.card_merged",
            SessionEvent::QuestionAsked { .. } => "session.question_asked",
            SessionEvent::QuestionRouted { .. } => "session.question_routed",
            SessionEvent::QuestionAnswered { .. } => "session.question_answered",
            SessionEvent::DeliveryStarted { .. } => "session.delivery_started",
            SessionEvent::DeliveryFinished { .. } => "session.delivery_finished",
            SessionEvent::DeliveryTakeBackStarted { .. } => "session.delivery_take_back_started",
            SessionEvent::DeliveryTakenBack { .. } => "session.delivery_taken_back",
            SessionEvent::TargetBroughtIn { .. } => "session.target_brought_in",
            SessionEvent::ConflictFixCardAdded { .. } => "session.conflict_fix_card_added",
            SessionEvent::IntegrationCardAdded { .. } => "session.integration_card_added",
            SessionEvent::FollowUpCardAdded { .. } => "session.follow_up_card_added",
            SessionEvent::CardBecameRegression { .. } => "session.card_became_regression",
            SessionEvent::BranchesTidied { .. } => "session.branches_tidied",
            SessionEvent::CardGitUpdated { .. } => "session.card_git_updated",
            SessionEvent::FirstVersionDelivered { .. } => "session.first_version_delivered",
            SessionEvent::PlanEstimated { .. } => "session.plan_estimated",
            SessionEvent::AppetiteExceeded { .. } => "session.appetite_exceeded",
            SessionEvent::GitIdentityChanged { .. } => "session.git_identity_changed",
            SessionEvent::DocumentsSynced { .. } => "session.documents_synced",
            SessionEvent::LimitReached { .. } => "session.limit_reached",
            SessionEvent::UsageRecorded { .. } => "session.usage_recorded",
            SessionEvent::ConversationRecorded { .. } => "session.conversation_recorded",
            SessionEvent::AgentOverrideChanged { .. } => "session.agent_override_changed",
            SessionEvent::NodeQueueUpdated { .. } => "session.node_queue_updated",
            SessionEvent::NodeQueueAdmitted { .. } => "session.node_queue_admitted",
            SessionEvent::BreakpointReached { .. } => "session.breakpoint_reached",
            SessionEvent::BreakpointResolved { .. } => "session.breakpoint_resolved",
            SessionEvent::OrphanProcessTerminated { .. } => "session.orphan_process_terminated",
            SessionEvent::TurnSkipped { .. } => "session.turn_skipped",
            SessionEvent::TurnProgress { .. } => "session.turn_progress",
            SessionEvent::CardUpdated { .. } => "session.card_updated",
            SessionEvent::CardDeleted { .. } => "session.card_deleted",
            SessionEvent::LoopIteration { .. } => "session.loop_iteration",
            SessionEvent::InvocationStarted { .. } => "session.invocation_started",
            SessionEvent::InvocationFinished { .. } => "session.invocation_finished",
            SessionEvent::ToolCalled { .. } => "session.tool_called",
            SessionEvent::ToolReturned { .. } => "session.tool_returned",
            SessionEvent::ConsultAsked { .. } => "session.consult_asked",
            SessionEvent::ConsultAnswered { .. } => "session.consult_answered",
            SessionEvent::HandoffSent { .. } => "session.handoff_sent",
            SessionEvent::IntegrationResult { .. } => "session.integration_result",
            SessionEvent::ArtifactCreated { .. } => "session.artifact_created",
            SessionEvent::AssetSaved { .. } => "session.asset_saved",
            SessionEvent::LimitHit { .. } => "session.limit_hit",
            SessionEvent::LimitCleared { .. } => "session.limit_cleared",
            SessionEvent::SubagentStarted { .. } => "session.subagent_started",
            SessionEvent::SubagentEnded { .. } => "session.subagent_ended",
            SessionEvent::ErrorOccurred { .. } => "session.error_occurred",
        },
    }
}

/// Pure predicate returning `true` when `event` satisfies all scope constraints in `filter`.
#[must_use]
pub fn event_matches_filter(event: &StoredEvent, filter: &EventFilter) -> bool {
    let session_ok = filter
        .session_id
        .as_ref()
        .is_none_or(|expected| event.session_id.as_ref() == Some(expected));
    let run_ok = filter
        .run_id
        .as_ref()
        .is_none_or(|expected| event.run_id.as_ref() == Some(expected));
    session_ok && run_ok
}

/// SQLite-backed [`EventStore`] over a single workspace's `store.db` pool.
///
/// Serializes appends under one writer lock so every [`StoredEvent`] is committed to SQLite
/// before any subscriber receives it, and live subscribers always observe strictly monotonic
/// `seq` numbers.
#[derive(Debug)]
pub struct WorkspaceEventStore {
    pool: SqlitePool,
    write_lock: Mutex<()>,
    broadcast_tx: broadcast::Sender<StoredEvent>,
}

impl WorkspaceEventStore {
    /// Wraps an already-migrated workspace [`SqlitePool`] with a durable event log and broadcast channel.
    #[must_use]
    pub fn new(pool: SqlitePool) -> Self {
        let (broadcast_tx, _) = broadcast::channel(EVENT_BROADCAST_CAPACITY);
        Self {
            pool,
            write_lock: Mutex::new(()),
            broadcast_tx,
        }
    }

    /// The settings the session's log last recorded: at its start or at a later change.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn latest_settings(&self, sid: &SessionId) -> ContractResult<Option<FlowSettings>> {
        let row: Option<String> = sqlx::query_scalar(
            "SELECT payload_json FROM events WHERE session_id = ?1
             AND kind IN ('session.session_started', 'session.settings_changed')
             ORDER BY seq DESC LIMIT 1",
        )
        .bind(sid.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        let Some(json) = row else {
            return Ok(None);
        };
        let payload: EventPayload = serde_json::from_str(&json)
            .map_err(|err| ContractError::Database(format!("invalid event payload JSON: {err}")))?;
        Ok(
            if let EventPayload::Session(
                SessionEvent::SessionStarted { settings, .. }
                | SessionEvent::SettingsChanged { settings, .. },
            ) = payload
            {
                Some(settings)
            } else {
                None
            },
        )
    }
}

impl WorkspaceEventStore {
    /// The session's breakpoint holds and decisions, oldest first.
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn breakpoint_events(&self, sid: &SessionId) -> ContractResult<Vec<StoredEvent>> {
        let rows = sqlx::query(
            "SELECT seq, ts_utc_ms, session_id, run_id, payload_json FROM events
             WHERE session_id = ?1
             AND kind IN ('session.breakpoint_reached', 'session.breakpoint_resolved')
             ORDER BY seq ASC",
        )
        .bind(sid.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        rows.iter().map(row_to_stored_event).collect()
    }

    /// What a round's card selection is read from: the session's rounds, card moves, gates
    /// and conflict-fix cards, oldest first (never its run events).
    ///
    /// # Errors
    /// A database error or a stored payload that does not parse.
    pub async fn selection_events(&self, sid: &SessionId) -> ContractResult<Vec<SessionEvent>> {
        let rows = sqlx::query(
            "SELECT seq, ts_utc_ms, session_id, run_id, payload_json FROM events
             WHERE session_id = ?1
             AND kind IN ('session.round_started', 'session.card_moved', 'session.gate_opened',
                          'session.gate_resolved', 'session.conflict_fix_card_added')
             ORDER BY seq ASC",
        )
        .bind(sid.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        let events = rows.iter().map(row_to_stored_event);
        let session = events.filter_map(|stored| match stored {
            Ok(StoredEvent {
                payload: EventPayload::Session(event),
                ..
            }) => Some(Ok(event)),
            Ok(_) => None,
            Err(err) => Some(Err(err)),
        });
        session.collect()
    }
}

impl WorkspaceEventStore {
    /// Takes the writer lock. Whoever appends inside a transaction of their own holds it from
    /// before that transaction to after [`Self::announce`], so subscribers see `seq` in order.
    pub(crate) async fn lock_writes(&self) -> MutexGuard<'_, ()> {
        self.write_lock.lock().await
    }

    /// Inserts `event` on `conn` (inside the caller's transaction) and answers it as stored,
    /// with its sequence number and time; nothing is broadcast.
    pub(crate) async fn insert(
        conn: &mut SqliteConnection,
        event: NewEvent,
    ) -> ContractResult<StoredEvent> {
        let session_id = event.session_id().cloned();
        let run_id = event.run_id().cloned();
        let turn_id = event.turn_id().cloned();
        let card_id = event.card_id().cloned();
        let node_id = event.node_id().cloned();
        let invocation_id = event.invocation_id().map(str::to_owned);
        let top_session_id = event.top_session_id().cloned();
        let session_path = event.session_path().map(<[SessionId]>::to_vec);
        let payload = event.into_payload();
        let kind = event_kind_label(&payload);
        let payload_json = serde_json::to_string(&payload)
            .map_err(|err| ContractError::Database(format!("serialize event payload: {err}")))?;
        let ts_utc_ms = now_utc_ms();
        let insert_res = sqlx::query(
            "INSERT INTO events (ts_utc_ms, session_id, run_id, kind, payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(ts_utc_ms)
        .bind(session_id.as_ref().map(SessionId::as_str))
        .bind(run_id.as_ref().map(RunId::as_str))
        .bind(kind)
        .bind(&payload_json)
        .execute(&mut *conn)
        .await
        .map_err(|err| ContractError::Database(err.to_string()))?;
        let row_id = insert_res.last_insert_rowid();
        let seq = u64::try_from(row_id).map_err(|err| {
            ContractError::Database(format!("invalid event seq '{row_id}': {err}"))
        })?;
        Ok(StoredEvent {
            seq,
            ts_utc_ms,
            session_id,
            run_id,
            turn_id,
            card_id,
            node_id,
            invocation_id,
            top_session_id,
            session_path,
            payload,
        })
    }

    /// Broadcasts an event once its transaction committed.
    pub(crate) fn announce(&self, stored: &StoredEvent) {
        let _ = self.broadcast_tx.send(stored.clone());
    }
}

#[async_trait]
impl EventStore for WorkspaceEventStore {
    async fn append(&self, event: NewEvent) -> ContractResult<StoredEvent> {
        let _guard = self.write_lock.lock().await;
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        let stored = Self::insert(&mut tx, event).await?;
        tx.commit()
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        self.announce(&stored);
        Ok(stored)
    }

    fn subscribe(&self) -> broadcast::Receiver<StoredEvent> {
        self.broadcast_tx.subscribe()
    }

    async fn replay(
        &self,
        filter: &EventFilter,
        since_seq: u64,
        limit: u32,
    ) -> ContractResult<Vec<StoredEvent>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let Ok(since_i64) = i64::try_from(since_seq) else {
            return Ok(Vec::new());
        };

        let limit_i64 = i64::from(limit);
        let query = match (filter.run_id.as_ref(), filter.session_id.as_ref()) {
            (Some(run_id), Some(session_id)) => sqlx::query(
                "SELECT seq, ts_utc_ms, session_id, run_id, payload_json FROM events \
                 WHERE run_id = ?1 AND session_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4",
            )
            .bind(run_id.as_str())
            .bind(session_id.as_str())
            .bind(since_i64)
            .bind(limit_i64),
            (Some(run_id), None) => sqlx::query(
                "SELECT seq, ts_utc_ms, session_id, run_id, payload_json FROM events \
                 WHERE run_id = ?1 AND seq > ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .bind(run_id.as_str())
            .bind(since_i64)
            .bind(limit_i64),
            (None, Some(session_id)) => sqlx::query(
                "SELECT seq, ts_utc_ms, session_id, run_id, payload_json FROM events \
                 WHERE session_id = ?1 AND seq > ?2 ORDER BY seq ASC LIMIT ?3",
            )
            .bind(session_id.as_str())
            .bind(since_i64)
            .bind(limit_i64),
            (None, None) => sqlx::query(
                "SELECT seq, ts_utc_ms, session_id, run_id, payload_json FROM events \
                 WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2",
            )
            .bind(since_i64)
            .bind(limit_i64),
        };
        let rows = query
            .fetch_all(&self.pool)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;

        rows.iter().map(row_to_stored_event).collect()
    }

    async fn last_seq(&self) -> ContractResult<u64> {
        let max_seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM events")
            .fetch_one(&self.pool)
            .await
            .map_err(|err| ContractError::Database(err.to_string()))?;
        Ok(u64::try_from(max_seq).unwrap_or(0))
    }
}

fn row_to_stored_event(row: &SqliteRow) -> ContractResult<StoredEvent> {
    let seq_raw: i64 = row
        .try_get("seq")
        .map_err(|err| ContractError::Database(err.to_string()))?;
    let seq = u64::try_from(seq_raw)
        .map_err(|err| ContractError::Database(format!("negative event seq '{seq_raw}': {err}")))?;
    let ts_utc_ms: i64 = row
        .try_get("ts_utc_ms")
        .map_err(|err| ContractError::Database(err.to_string()))?;
    let session_id: Option<String> = row
        .try_get("session_id")
        .map_err(|err| ContractError::Database(err.to_string()))?;
    let run_id: Option<String> = row
        .try_get("run_id")
        .map_err(|err| ContractError::Database(err.to_string()))?;
    let payload_json: String = row
        .try_get("payload_json")
        .map_err(|err| ContractError::Database(err.to_string()))?;
    let payload: EventPayload = serde_json::from_str(&payload_json)
        .map_err(|err| ContractError::Database(format!("invalid event payload JSON: {err}")))?;

    Ok(StoredEvent {
        seq,
        ts_utc_ms,
        session_id: session_id.map(SessionId::new),
        run_id: run_id.map(RunId::new),
        turn_id: None,
        card_id: None,
        node_id: None,
        invocation_id: None,
        top_session_id: None,
        session_path: None,
        payload,
    })
}

#[cfg(test)]
mod tests {
    use flow_contracts::{RunStatus, WorkspacePaths};
    use sqlx::sqlite::SqliteConnectOptions;
    use tempfile::TempDir;

    use super::*;
    use crate::db::WorkspaceDb;

    #[tokio::test]
    async fn append_commits_before_broadcast_and_replays_run_and_session_events()
    -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let store_path = WorkspacePaths::of(tmp.path()).store_db;
        let ws_db = WorkspaceDb::connect(&store_path).await?;
        let store = ws_db.event_store().clone();
        assert_eq!(store.last_seq().await?, 0);

        let reader_pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(&store_path)
                .read_only(true),
        )
        .await?;

        let mut rx = store.subscribe();
        let observer = tokio::spawn(async move {
            let received = rx.recv().await?;
            let committed_count: i64 =
                sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE seq = ?1")
                    .bind(i64::try_from(received.seq).unwrap_or(0))
                    .fetch_one(&reader_pool)
                    .await
                    .unwrap_or(0);
            Ok::<(StoredEvent, i64), broadcast::error::RecvError>((received, committed_count))
        });

        let run_id = RunId::from("run-ev-1");
        let session_id = SessionId::from("ses-ev-1");
        let first = store
            .append(NewEvent::run(
                run_id.clone(),
                None,
                RunEvent::RunStateChanged {
                    run_id: run_id.clone(),
                    status: RunStatus::Running,
                    timestamp_unix_ms: 1_700_000_000_000,
                    error: None,
                },
            ))
            .await?;
        assert_eq!(first.seq, 1);

        let (observed, committed_on_wake) = observer.await??;
        assert_eq!(observed, first);
        assert_eq!(
            committed_on_wake, 1,
            "event row must already be committed on a separate SQLite reader when subscriber wakes"
        );

        let second = store
            .append(NewEvent::session(
                session_id.clone(),
                Some(run_id.clone()),
                SessionEvent::RoundStarted { round: 1 },
            ))
            .await?;
        assert_eq!(second.seq, 2);
        assert_eq!(store.last_seq().await?, 2);

        let all = store.replay(&EventFilter::default(), 0, 10).await?;
        assert_eq!(all, vec![first.clone(), second.clone()]);

        let session_only = store
            .replay(
                &EventFilter {
                    session_id: Some(session_id.clone()),
                    run_id: None,
                },
                0,
                10,
            )
            .await?;
        assert_eq!(session_only, vec![second.clone()]);

        let both = store
            .replay(
                &EventFilter {
                    session_id: Some(session_id),
                    run_id: Some(run_id.clone()),
                },
                0,
                10,
            )
            .await?;
        assert_eq!(both, vec![second.clone()]);

        let since_first_limited = store
            .replay(
                &EventFilter {
                    session_id: None,
                    run_id: Some(run_id),
                },
                1,
                1,
            )
            .await?;
        assert_eq!(since_first_limited, vec![second]);

        // Verify SQLite chooses the run_id and session_id indexes rather than scanning the table.
        let run_plan_rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(
            "EXPLAIN QUERY PLAN SELECT seq, ts_utc_ms, session_id, run_id, payload_json \
             FROM events WHERE run_id = 'run-ev-1' AND seq > 0 ORDER BY seq ASC LIMIT 10",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert!(
            run_plan_rows
                .iter()
                .any(|(_, _, _, detail)| detail.contains("idx_events_run_id")),
            "expected idx_events_run_id in query plan, got: {run_plan_rows:?}"
        );

        let session_plan_rows: Vec<(i64, i64, i64, String)> = sqlx::query_as(
            "EXPLAIN QUERY PLAN SELECT seq, ts_utc_ms, session_id, run_id, payload_json \
             FROM events WHERE session_id = 'ses-ev-1' AND seq > 0 ORDER BY seq ASC LIMIT 10",
        )
        .fetch_all(ws_db.pool())
        .await?;
        assert!(
            session_plan_rows
                .iter()
                .any(|(_, _, _, detail)| detail.contains("idx_events_session_id")),
            "expected idx_events_session_id in query plan, got: {session_plan_rows:?}"
        );

        Ok(())
    }

    #[test]
    fn integration_card_event_kinds_have_stable_labels() {
        use flow_contracts::CardId;

        let cases = [
            (
                SessionEvent::IntegrationCardAdded {
                    card_id: CardId::new("crd_int"),
                    round: 1,
                    related_card_ids: vec![CardId::new("crd_1")],
                },
                "session.integration_card_added",
            ),
            (
                SessionEvent::FollowUpCardAdded {
                    card_id: CardId::new("crd_fu"),
                    from_card_id: CardId::new("crd_1"),
                },
                "session.follow_up_card_added",
            ),
            (
                SessionEvent::CardBecameRegression {
                    card_id: CardId::new("crd_int"),
                    round: 1,
                    finding: "failed".to_owned(),
                },
                "session.card_became_regression",
            ),
        ];
        for (event, want) in cases {
            assert_eq!(event_kind_label(&EventPayload::Session(event)), want);
        }
    }
}
