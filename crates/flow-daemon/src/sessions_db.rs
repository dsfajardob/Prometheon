#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

use std::collections::{HashMap, HashSet};

use flow_contracts::{
    AgentProfile, AgentRuntimeConfig, AttentionItem, AttentionKind, BoardColumn,
    CreateSessionTurnInput, ProjectId, Session, SessionCard, SessionId, SessionStatus, SessionTurn,
    TokenUsage, TurnActivityItem, TurnAgentExecution, TurnId, TurnStatus, generate_prefixed_ulid,
};
use sqlx::{Row, sqlite::SqliteRow};

use crate::{db::DaemonDb, error::DaemonError};

/// Pure serialization of [`SessionStatus`] to its canonical SQLite text representation.
#[must_use]
pub const fn session_status_to_str(status: SessionStatus) -> &'static str {
    match status {
        SessionStatus::Running => "Running",
        SessionStatus::NeedsYou => "NeedsYou",
        SessionStatus::Paused => "Paused",
        SessionStatus::Completed => "Completed",
        SessionStatus::Failed => "Failed",
    }
}

/// Pure parser from SQLite text representation to [`SessionStatus`].
pub fn session_status_from_str(raw: &str) -> Result<SessionStatus, DaemonError> {
    match raw {
        "Running" => Ok(SessionStatus::Running),
        "NeedsYou" => Ok(SessionStatus::NeedsYou),
        "Paused" => Ok(SessionStatus::Paused),
        "Completed" => Ok(SessionStatus::Completed),
        "Failed" => Ok(SessionStatus::Failed),
        other => Err(DaemonError::Database(format!(
            "unrecognized SessionStatus in database: '{other}'"
        ))),
    }
}

/// Deterministically derives [`SessionStatus`] from turn and board-card states:
/// - Any turn in `WaitingForYou` or any card in `HumanReview` / `Blocked` -> `NeedsYou`
/// - Else any turn in `Failed` -> `Failed`
/// - Else any turn in `Running` -> `Running`
/// - Else if `!turns.is_empty()` and all turns are `Done` or `Skipped` -> `Completed`
/// - Else `Paused`
#[must_use]
pub fn compute_session_status(turns: &[SessionTurn], cards: &[SessionCard]) -> SessionStatus {
    let needs_you = turns
        .iter()
        .any(|turn| turn.status == TurnStatus::WaitingForYou)
        || cards
            .iter()
            .any(|card| matches!(card.column, BoardColumn::HumanReview | BoardColumn::Blocked));
    if needs_you {
        return SessionStatus::NeedsYou;
    }

    if turns.iter().any(|turn| turn.status == TurnStatus::Failed) {
        return SessionStatus::Failed;
    }

    if turns.iter().any(|turn| turn.status == TurnStatus::Running) {
        return SessionStatus::Running;
    }

    if !turns.is_empty()
        && turns
            .iter()
            .all(|turn| matches!(turn.status, TurnStatus::Done | TurnStatus::Skipped))
    {
        return SessionStatus::Completed;
    }

    SessionStatus::Paused
}

/// Builds a new [`SessionTurn`] from a [`CreateSessionTurnInput`], optionally enriching agent
/// roles and model labels from known [`AgentProfile`]s.
#[must_use]
pub fn build_session_turn(
    session_id: &SessionId,
    order_index: u32,
    input: CreateSessionTurnInput,
    agents_by_name_lower: &HashMap<String, AgentProfile>,
) -> SessionTurn {
    let agents = input
        .agent_names
        .into_iter()
        .map(|raw_name| {
            let trimmed_name = raw_name.trim().to_owned();
            let matched = agents_by_name_lower.get(&trimmed_name.to_lowercase());
            let (agent_id, agent_role, model_label) = match matched {
                Some(profile) => {
                    let model = match &profile.runtime {
                        AgentRuntimeConfig::CliHarness { model, .. } => model.clone(),
                        AgentRuntimeConfig::CustomProgram { .. } => "CustomProgram".to_owned(),
                    };
                    (Some(profile.id.clone()), profile.role.clone(), model)
                }
                None => (None, "Agent".to_owned(), "Default".to_owned()),
            };

            TurnAgentExecution {
                agent_id,
                agent_name: trimmed_name,
                agent_role,
                model_label,
                status: TurnStatus::Pending,
                duration_ms: 0,
                tokens: TokenUsage {
                    input_tokens: 0,
                    output_tokens: 0,
                },
                cached_tokens: 0,
                note: None,
                consult_targets: Vec::new(),
                incomplete_metrics: false,
            }
        })
        .collect();

    SessionTurn {
        id: TurnId::generate(),
        session_id: session_id.clone(),
        order_index,
        round: input.round,
        title: input.title.trim().to_owned(),
        requires: input.requires,
        output_spec: input.output_spec,
        human_gate: input.human_gate,
        loop_label: input
            .loop_label
            .map(|label| label.trim().to_owned())
            .filter(|label| !label.is_empty()),
        status: TurnStatus::Pending,
        started_at_utc_ms: None,
        ended_at_utc_ms: None,
        duration_ms: 0,
        tokens: TokenUsage {
            input_tokens: 0,
            output_tokens: 0,
        },
        agents,
        outputs: Vec::new(),
        conversation: Vec::new(),
        activity: Vec::new(),
    }
}

/// Applies a [`TurnStatus`] transition to a [`SessionTurn`], updating timestamps, elapsed
/// duration, and per-agent statuses consistently.
pub fn apply_turn_status_transition(turn: &mut SessionTurn, new_status: TurnStatus, now_ms: i64) {
    turn.status = new_status;

    match new_status {
        TurnStatus::Pending => {
            for agent in &mut turn.agents {
                agent.status = TurnStatus::Pending;
            }
        }
        TurnStatus::Running => {
            if turn.started_at_utc_ms.is_none() {
                turn.started_at_utc_ms = Some(now_ms);
            }
            for agent in &mut turn.agents {
                if matches!(
                    agent.status,
                    TurnStatus::Pending | TurnStatus::WaitingForYou
                ) {
                    agent.status = TurnStatus::Running;
                }
            }
        }
        TurnStatus::WaitingForYou => {
            if turn.started_at_utc_ms.is_none() {
                turn.started_at_utc_ms = Some(now_ms);
            }
            for agent in &mut turn.agents {
                if matches!(agent.status, TurnStatus::Pending | TurnStatus::Running) {
                    agent.status = TurnStatus::WaitingForYou;
                }
            }
        }
        TurnStatus::Done | TurnStatus::Skipped | TurnStatus::Failed => {
            turn.ended_at_utc_ms = Some(now_ms);
            if let Some(started_ms) = turn.started_at_utc_ms {
                let elapsed = now_ms.saturating_sub(started_ms);
                turn.duration_ms = u64::try_from(elapsed).unwrap_or(0);
            }
            for agent in &mut turn.agents {
                agent.status = new_status;
                if agent.duration_ms == 0 {
                    agent.duration_ms = turn.duration_ms;
                }
            }
        }
    }
}

/// Finds the next actionable (`Pending`, `WaitingForYou`, or `Running`) [`TurnId`] after
/// `after_idx`, wrapping around to earlier turns if needed.
#[must_use]
pub fn find_next_active_turn_id(turns: &[SessionTurn], after_idx: usize) -> Option<TurnId> {
    let tail = turns.get(after_idx.saturating_add(1)..).unwrap_or(&[]);
    let head = turns.get(..after_idx).unwrap_or(&[]);

    tail.iter()
        .chain(head.iter())
        .find(|turn| {
            matches!(
                turn.status,
                TurnStatus::Pending | TurnStatus::WaitingForYou | TurnStatus::Running
            )
        })
        .map(|turn| turn.id.clone())
}

/// Creates a new [`TurnActivityItem`] stamped with `timestamp_utc_ms`.
#[must_use]
pub fn make_turn_activity_item(text: String, timestamp_utc_ms: i64) -> TurnActivityItem {
    TurnActivityItem {
        id: generate_prefixed_ulid("act"),
        text,
        timestamp_utc_ms,
    }
}

/// Generates the next sequential board card code (`C-1`, `C-2`, ...) avoiding collisions with
/// existing card codes in the session.
#[must_use]
pub fn next_card_code(cards: &[SessionCard]) -> String {
    let existing_codes: HashSet<&str> = cards.iter().map(|card| card.code.as_str()).collect();
    let max_suffix = cards
        .iter()
        .filter_map(|card| card.code.strip_prefix("C-")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0);

    let mut candidate_num = max_suffix.saturating_add(1).max(1);
    loop {
        let candidate = format!("C-{candidate_num}");
        if !existing_codes.contains(candidate.as_str()) {
            return candidate;
        }
        candidate_num = candidate_num.saturating_add(1);
    }
}

/// Pure derivation of Home "Needs You" [`AttentionItem`]s across all persisted [`Session`]s,
/// sorted newest-first (`waiting_since_utc_ms DESC`).
#[must_use]
pub fn derive_attention_items(sessions: &[Session]) -> Vec<AttentionItem> {
    let mut items = Vec::new();

    for session in sessions {
        for turn in &session.turns {
            match turn.status {
                TurnStatus::WaitingForYou => {
                    let (kind, action_label, sentence) = if turn.human_gate {
                        (
                            AttentionKind::HumanReviewGate,
                            "Review".to_owned(),
                            format!("Turn '{}' requires human review", turn.title),
                        )
                    } else {
                        (
                            AttentionKind::TurnWaitingForYou,
                            "Continue".to_owned(),
                            format!("Turn '{}' is waiting for your input", turn.title),
                        )
                    };
                    items.push(AttentionItem {
                        id: format!("att_turn_{}", turn.id),
                        kind,
                        session_id: session.id.clone(),
                        session_title: session.title.clone(),
                        project_id: session.project_id.clone(),
                        project_name: session.project_name.clone(),
                        turn_id: Some(turn.id.clone()),
                        card_code: None,
                        sentence,
                        action_label,
                        waiting_since_utc_ms: turn
                            .started_at_utc_ms
                            .unwrap_or(session.updated_at_utc_ms),
                    });
                }
                TurnStatus::Failed => {
                    items.push(AttentionItem {
                        id: format!("att_turn_failed_{}", turn.id),
                        kind: AttentionKind::FailedTurn,
                        session_id: session.id.clone(),
                        session_title: session.title.clone(),
                        project_id: session.project_id.clone(),
                        project_name: session.project_name.clone(),
                        turn_id: Some(turn.id.clone()),
                        card_code: None,
                        sentence: format!("Turn '{}' failed", turn.title),
                        action_label: "Retry".to_owned(),
                        waiting_since_utc_ms: turn
                            .ended_at_utc_ms
                            .unwrap_or(session.updated_at_utc_ms),
                    });
                }
                TurnStatus::Pending
                | TurnStatus::Running
                | TurnStatus::Done
                | TurnStatus::Skipped => {}
            }
        }

        for card in &session.cards {
            match card.column {
                BoardColumn::HumanReview => {
                    items.push(AttentionItem {
                        id: format!("att_card_review_{}", card.id),
                        kind: AttentionKind::HumanReviewGate,
                        session_id: session.id.clone(),
                        session_title: session.title.clone(),
                        project_id: session.project_id.clone(),
                        project_name: session.project_name.clone(),
                        turn_id: None,
                        card_code: Some(card.code.clone()),
                        sentence: format!(
                            "Card {} '{}' is ready for human review",
                            card.code, card.title
                        ),
                        action_label: "Review".to_owned(),
                        waiting_since_utc_ms: card.updated_at_utc_ms,
                    });
                }
                BoardColumn::Blocked => {
                    items.push(AttentionItem {
                        id: format!("att_card_blocked_{}", card.id),
                        kind: AttentionKind::BlockedCard,
                        session_id: session.id.clone(),
                        session_title: session.title.clone(),
                        project_id: session.project_id.clone(),
                        project_name: session.project_name.clone(),
                        turn_id: None,
                        card_code: Some(card.code.clone()),
                        sentence: format!("Card {} '{}' is blocked", card.code, card.title),
                        action_label: "Inspect".to_owned(),
                        waiting_since_utc_ms: card.updated_at_utc_ms,
                    });
                }
                BoardColumn::Backlog
                | BoardColumn::InProgress
                | BoardColumn::ToTest
                | BoardColumn::Done => {}
            }
        }
    }

    items.sort_by(|a, b| {
        b.waiting_since_utc_ms
            .cmp(&a.waiting_since_utc_ms)
            .then_with(|| a.id.cmp(&b.id))
    });

    items
}

fn row_to_session(row: &SqliteRow) -> Result<Session, DaemonError> {
    let db_project_id: Option<String> = row.try_get("project_id")?;
    let session_json: String = row.try_get("session_json")?;
    let mut session: Session = serde_json::from_str(&session_json)?;
    session.project_id = db_project_id.map(ProjectId::new);
    Ok(session)
}

impl DaemonDb {
    /// Lists all persisted sessions ordered by `updated_at_utc_ms DESC`, optionally filtered by
    /// `project_id`.
    pub async fn list_sessions(
        &self,
        project_id: Option<&ProjectId>,
    ) -> Result<Vec<Session>, DaemonError> {
        let rows = match project_id {
            None => {
                sqlx::query(
                    "SELECT project_id, session_json
                     FROM sessions
                     ORDER BY updated_at_utc_ms DESC, id ASC",
                )
                .fetch_all(self.pool())
                .await?
            }
            Some(pid) => {
                sqlx::query(
                    "SELECT project_id, session_json
                     FROM sessions
                     WHERE project_id = ?1
                     ORDER BY updated_at_utc_ms DESC, id ASC",
                )
                .bind(pid.as_str())
                .fetch_all(self.pool())
                .await?
            }
        };

        rows.iter().map(row_to_session).collect()
    }

    /// Loads a [`Session`] by [`SessionId`], or `None` if absent.
    pub async fn get_session(&self, id: &SessionId) -> Result<Option<Session>, DaemonError> {
        let row = sqlx::query(
            "SELECT project_id, session_json
             FROM sessions
             WHERE id = ?1",
        )
        .bind(id.as_str())
        .fetch_optional(self.pool())
        .await?;

        match row {
            Some(ref r) => Ok(Some(row_to_session(r)?)),
            None => Ok(None),
        }
    }

    /// Inserts a new [`Session`] row into SQLite.
    pub async fn create_session(&self, session: &Session) -> Result<Session, DaemonError> {
        let session_json = serde_json::to_string(session)?;

        sqlx::query(
            "INSERT INTO sessions (
                id, project_id, status, session_json, created_at_utc_ms, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(session.id.as_str())
        .bind(session.project_id.as_ref().map(ProjectId::as_str))
        .bind(session_status_to_str(session.status))
        .bind(&session_json)
        .bind(session.created_at_utc_ms)
        .bind(session.updated_at_utc_ms)
        .execute(self.pool())
        .await?;

        Ok(session.clone())
    }

    /// Updates an existing [`Session`] row in SQLite, preserving `created_at_utc_ms`.
    /// Returns `Ok(None)` if no session exists with `session.id`.
    pub async fn update_session(&self, session: &Session) -> Result<Option<Session>, DaemonError> {
        let session_json = serde_json::to_string(session)?;

        let result = sqlx::query(
            "UPDATE sessions
             SET project_id = ?1,
                 status = ?2,
                 session_json = ?3,
                 updated_at_utc_ms = ?4
             WHERE id = ?5",
        )
        .bind(session.project_id.as_ref().map(ProjectId::as_str))
        .bind(session_status_to_str(session.status))
        .bind(&session_json)
        .bind(session.updated_at_utc_ms)
        .bind(session.id.as_str())
        .execute(self.pool())
        .await?;

        if result.rows_affected() == 0 {
            return Ok(None);
        }

        Ok(Some(session.clone()))
    }

    /// Deletes a [`Session`] by [`SessionId`]. Returns `true` if a row was removed.
    pub async fn delete_session(&self, id: &SessionId) -> Result<bool, DaemonError> {
        let result = sqlx::query("DELETE FROM sessions WHERE id = ?1")
            .bind(id.as_str())
            .execute(self.pool())
            .await?;
        Ok(result.rows_affected() > 0)
    }
}

#[cfg(test)]
mod tests {
    use flow_contracts::{
        CardId, CardSize, CommitAuthorMode, DeliveryPolicy, OutputKind, TurnOutputRequirement,
        TurnOutputSpec,
    };
    use tempfile::TempDir;

    use super::*;

    fn sample_turn(session_id: &SessionId, title: &str, status: TurnStatus) -> SessionTurn {
        SessionTurn {
            id: TurnId::generate(),
            session_id: session_id.clone(),
            order_index: 0,
            round: 1,
            title: title.to_owned(),
            requires: String::new(),
            output_spec: TurnOutputSpec {
                requirement: TurnOutputRequirement::Optional,
                expected_kind: Some(OutputKind::Text),
                description: String::new(),
            },
            human_gate: false,
            loop_label: None,
            status,
            started_at_utc_ms: None,
            ended_at_utc_ms: None,
            duration_ms: 0,
            tokens: TokenUsage {
                input_tokens: 0,
                output_tokens: 0,
            },
            agents: Vec::new(),
            outputs: Vec::new(),
            conversation: Vec::new(),
            activity: Vec::new(),
        }
    }

    fn sample_card(session_id: &SessionId, code: &str, column: BoardColumn) -> SessionCard {
        SessionCard {
            id: CardId::generate(),
            session_id: session_id.clone(),
            code: code.to_owned(),
            title: format!("Task {code}"),
            brief: String::new(),
            acceptance_criteria: None,
            column,
            group_name: None,
            tags: Vec::new(),
            depends_on_codes: Vec::new(),
            assigned_agent_name: None,
            author_name: "User".to_owned(),
            round: 1,
            iteration: 1,
            max_iterations: 3,
            size: CardSize::M,
            branch_name: None,
            commits_count: 0,
            passed_qa_first_try: false,
            sent_back_count: 0,
            total_tokens: 0,
            updated_at_utc_ms: 2_000,
        }
    }

    #[test]
    fn session_status_precedence_is_deterministic() {
        let sid = SessionId::generate();
        let t_done = sample_turn(&sid, "Done", TurnStatus::Done);
        let t_skip = sample_turn(&sid, "Skip", TurnStatus::Skipped);
        let t_run = sample_turn(&sid, "Run", TurnStatus::Running);
        let t_wait = sample_turn(&sid, "Wait", TurnStatus::WaitingForYou);
        let t_fail = sample_turn(&sid, "Fail", TurnStatus::Failed);
        let t_pend = sample_turn(&sid, "Pend", TurnStatus::Pending);

        assert_eq!(compute_session_status(&[], &[]), SessionStatus::Paused);
        assert_eq!(
            compute_session_status(std::slice::from_ref(&t_pend), &[]),
            SessionStatus::Paused
        );
        assert_eq!(
            compute_session_status(&[t_done.clone(), t_skip.clone()], &[]),
            SessionStatus::Completed
        );
        assert_eq!(
            compute_session_status(&[t_done.clone(), t_run.clone()], &[]),
            SessionStatus::Running
        );
        assert_eq!(
            compute_session_status(&[t_run.clone(), t_fail.clone()], &[]),
            SessionStatus::Failed
        );
        assert_eq!(
            compute_session_status(&[t_fail, t_wait], &[]),
            SessionStatus::NeedsYou
        );

        let review_card = sample_card(&sid, "C-1", BoardColumn::HumanReview);
        assert_eq!(
            compute_session_status(&[t_done], &[review_card]),
            SessionStatus::NeedsYou
        );
    }

    #[tokio::test]
    async fn sessions_sqlite_crud_round_trips() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = TempDir::new()?;
        let db = DaemonDb::connect(tmp.path()).await?;

        let sid = SessionId::generate();
        let mut turn = sample_turn(&sid, "Plan work", TurnStatus::WaitingForYou);
        turn.started_at_utc_ms = Some(3_000);
        let mut card = sample_card(&sid, "C-1", BoardColumn::Blocked);
        card.acceptance_criteria = Some("Passes clippy and all unit tests".to_owned());

        let session = Session {
            id: sid.clone(),
            project_id: None,
            flow_id: Some(flow_contracts::FlowId::from("tpl_software_factory")),
            project_name: "Workspace".to_owned(),
            title: "Build Neon Backend".to_owned(),
            brief: "Implement sessions and fs browser".to_owned(),
            status: SessionStatus::NeedsYou,
            yolo_enabled: false,
            delivered_round: 0,
            current_round: 1,
            delivery_policy: DeliveryPolicy::AfterEachRoundIntegration,
            commit_author_mode: CommitAuthorMode::KeepAgentName,
            active_turn_id: Some(turn.id.clone()),
            linked_run_id: None,
            turns: vec![turn],
            cards: vec![card],
            timeline: Vec::new(),
            assets: Vec::new(),
            created_at_utc_ms: 1_000,
            updated_at_utc_ms: 2_000,
        };

        db.create_session(&session).await?;
        assert_eq!(db.get_session(&sid).await?, Some(session.clone()));
        assert_eq!(db.list_sessions(None).await?, vec![session.clone()]);

        let attention = derive_attention_items(std::slice::from_ref(&session));
        assert_eq!(attention.len(), 2);
        assert_eq!(attention[0].kind, AttentionKind::TurnWaitingForYou);
        assert_eq!(attention[1].kind, AttentionKind::BlockedCard);

        assert!(db.delete_session(&sid).await?);
        assert_eq!(db.get_session(&sid).await?, None);

        Ok(())
    }
}
