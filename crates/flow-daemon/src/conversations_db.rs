#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Talk-line conversations in the workspace store (HC8): the message budget of each
//! conversation, reserved and refunded atomically, its messages, and the output an invocation
//! handed in with the decisions read back from it.

use flow_contracts::{
    AgentDecisionRecord, AgentMessageRecord, CardId, ConversationRecord, ConversationsResponse,
    NodeId, RunId, SessionId, StepId, TurnId, projects_agents::SubmitOutputPayload,
};
use futures_util::TryStreamExt;
use sqlx::Row;

use crate::{WorkspaceDb, error::DaemonError};

/// The most invocations of one session whose output [`WorkspaceDb::session_decisions`] reads:
/// the newest ones that hold an output.
pub const DECISION_OUTPUTS_READ_MAX: u32 = 1_000;
/// The most decisions [`WorkspaceDb::session_decisions`] answers (the question store's pending
/// feed is bounded at 200 too).
pub const DECISIONS_LIST_MAX: usize = 200;

/// Reads rows that SQLite already shaped as the wire type's JSON.
fn rows<T: serde::de::DeserializeOwned>(json: Vec<String>) -> Result<Vec<T>, DaemonError> {
    let parsed = json.iter().map(|j| serde_json::from_str(j));
    Ok(parsed.collect::<Result<_, _>>()?)
}

impl WorkspaceDb {
    /// Creates the conversation on its first message and takes one message of its budget in a
    /// single statement, so two askers never both get the last one. Returns how many messages
    /// it holds now, or `None` when none was left.
    pub async fn reserve_message(
        &self,
        record: &ConversationRecord,
    ) -> Result<Option<u32>, DaemonError> {
        sqlx::query(
            "INSERT OR IGNORE INTO conversations (id, run_id, session_id, talk_line_id, step_id,
                from_node, to_node, from_agent_id, to_agent_id, max_messages, used,
                created_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11)",
        )
        .bind(&record.id)
        .bind(record.run_id.as_str())
        .bind(record.session_id.as_ref().map(|s| s.0.as_str()))
        .bind(&record.talk_line_id)
        .bind(record.step_id.as_ref().map(StepId::as_str))
        .bind(record.from_node.as_str())
        .bind(record.to_node.as_str())
        .bind(record.from_agent_id.as_ref().map(|a| a.0.as_str()))
        .bind(record.to_agent_id.as_ref().map(|a| a.0.as_str()))
        .bind(i64::from(record.max_messages))
        .bind(record.created_at_utc_ms)
        .execute(self.pool())
        .await?;
        let used: Option<i64> = sqlx::query_scalar(
            "UPDATE conversations SET used = used + 1 WHERE id = ?1 AND used < max_messages
             RETURNING used",
        )
        .bind(&record.id)
        .fetch_optional(self.pool())
        .await?;
        Ok(used.map(|n| u32::try_from(n).unwrap_or(0)))
    }

    /// Gives back a message reserved for a question that got no answer.
    pub async fn refund_message(&self, id: &str) -> Result<(), DaemonError> {
        sqlx::query("UPDATE conversations SET used = used - 1 WHERE id = ?1 AND used > 0")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// Records one message with the turn and card of the asking invocation, so a turn lists its
    /// conversations while they run.
    pub async fn insert_agent_message(
        &self,
        m: &AgentMessageRecord,
        turn_id: Option<&TurnId>,
        card_id: Option<&CardId>,
    ) -> Result<(), DaemonError> {
        let kind = serde_json::to_value(m.kind)?;
        sqlx::query(
            "INSERT INTO agent_messages (id, conversation_id, thread_id, sender, recipient, kind,
                content, invocation_id, created_at_utc_ms, turn_id, card_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )
        .bind(&m.id)
        .bind(&m.conversation_id)
        .bind(&m.thread_id)
        .bind(m.sender.as_str())
        .bind(m.recipient.as_str())
        .bind(kind.as_str())
        .bind(&m.content)
        .bind(m.invocation_id.as_deref())
        .bind(m.created_at_utc_ms)
        .bind(turn_id.map(|t| t.0.as_str()))
        .bind(card_id.map(|c| c.0.as_str()))
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Whether `thread_id` is a thread of `conversation_id`, and the CLI session of its latest
    /// answer, to resume on a follow-up.
    pub async fn thread_session(
        &self,
        conversation_id: &str,
        thread_id: &str,
    ) -> Result<Option<Option<String>>, DaemonError> {
        let session = sqlx::query_scalar(
            "SELECT i.cli_session_id FROM agent_messages m
             LEFT JOIN invocations i ON i.id = m.invocation_id AND m.kind = 'answer'
             WHERE m.conversation_id = ?1 AND m.thread_id = ?2
             ORDER BY i.cli_session_id IS NULL, m.created_at_utc_ms DESC LIMIT 1",
        )
        .bind(conversation_id)
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(session)
    }

    /// The CLI session of the node's latest work invocation in the run, to fork a consult from.
    pub async fn latest_work_session(
        &self,
        run_id: &RunId,
        node_id: &NodeId,
    ) -> Result<Option<String>, DaemonError> {
        let id = sqlx::query_scalar(
            "SELECT cli_session_id FROM invocations WHERE run_id = ?1 AND node_id = ?2
                AND kind = 'work' AND cli_session_id IS NOT NULL
             ORDER BY started_at_utc_ms DESC LIMIT 1",
        )
        .bind(run_id.as_str())
        .bind(node_id.as_str())
        .fetch_optional(self.pool())
        .await?;
        Ok(id)
    }

    /// The session's conversations and their messages; with a turn or card, only those with a
    /// message written in that turn or card. Adds to `out`.
    pub async fn list_conversations(
        &self,
        session_id: &str,
        turn_id: Option<&str>,
        card_id: Option<&str>,
        out: &mut ConversationsResponse,
    ) -> Result<(), DaemonError> {
        let found: Vec<String> = sqlx::query_scalar(
            "SELECT json_object('id', id, 'run_id', run_id, 'session_id', session_id,
                'talk_line_id', talk_line_id, 'step_id', step_id, 'from_node', from_node,
                'to_node', to_node, 'from_agent_id', from_agent_id, 'to_agent_id', to_agent_id,
                'max_messages', max_messages, 'used', used,
                'created_at_utc_ms', created_at_utc_ms)
             FROM conversations c WHERE c.session_id = ?1
               AND (?2 IS NULL AND ?3 IS NULL OR EXISTS (
                   SELECT 1 FROM agent_messages m WHERE m.conversation_id = c.id
                     AND (?2 IS NULL OR m.turn_id = ?2) AND (?3 IS NULL OR m.card_id = ?3)))
             ORDER BY c.created_at_utc_ms, c.id",
        )
        .bind(session_id)
        .bind(turn_id)
        .bind(card_id)
        .fetch_all(self.pool())
        .await?;
        for conversation in rows::<ConversationRecord>(found)? {
            let messages: Vec<String> = sqlx::query_scalar(
                "SELECT json_object('id', id, 'conversation_id', conversation_id,
                    'thread_id', thread_id, 'sender', sender, 'recipient', recipient, 'kind', kind,
                    'content', content, 'invocation_id', invocation_id,
                    'created_at_utc_ms', created_at_utc_ms)
                 FROM agent_messages WHERE conversation_id = ?1 ORDER BY created_at_utc_ms, rowid",
            )
            .bind(&conversation.id)
            .fetch_all(self.pool())
            .await?;
            out.messages.extend(rows::<AgentMessageRecord>(messages)?);
            out.conversations.push(conversation);
        }
        Ok(())
    }

    /// Keeps what the invocation handed in through `submit_output` in `invocations.output_json`,
    /// without an empty `decisions` list.
    pub async fn record_invocation_output(
        &self,
        invocation_id: &str,
        payload: &SubmitOutputPayload,
    ) -> Result<(), DaemonError> {
        let mut payload = payload.clone();
        payload.decisions = payload.decisions.filter(|d| !d.is_empty());
        let json = serde_json::to_string(&payload)?;
        sqlx::query("UPDATE invocations SET output_json = ?2 WHERE id = ?1")
            .bind(invocation_id)
            .bind(json)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    /// What the agents of `session_id` decided themselves and handed in with their output: one
    /// record per decision of each stored `submit_output` payload, oldest first by the end of
    /// the deciding run. Reads the outputs of the newest [`DECISION_OUTPUTS_READ_MAX`]
    /// invocations of the session (by start) that hold one, one output at a time, and keeps the
    /// newest [`DECISIONS_LIST_MAX`] records of them: in a very long session the oldest
    /// decisions are left out (the answer does not say so). An output that does not read as the
    /// payload gives none, with a warning naming only its invocation.
    pub async fn session_decisions(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<AgentDecisionRecord>, DaemonError> {
        let mut rows = sqlx::query(
            "SELECT id, turn_id, card_id, node_id, started_at_utc_ms + duration_ms AS ended_at,
                output_json FROM invocations
             WHERE session_id = ?1 AND turn_id IS NOT NULL AND output_json IS NOT NULL
             ORDER BY started_at_utc_ms DESC, rowid DESC LIMIT ?2",
        )
        .bind(session_id.as_str())
        .bind(i64::from(DECISION_OUTPUTS_READ_MAX))
        .fetch(self.pool());
        let mut found = Vec::new();
        while found.len() < DECISIONS_LIST_MAX
            && let Some(row) = rows.try_next().await?
        {
            let invocation_id: String = row.try_get("id")?;
            let output: String = row.try_get("output_json")?;
            let Ok(payload) = serde_json::from_str::<SubmitOutputPayload>(&output) else {
                tracing::warn!(invocation_id = %invocation_id, "unreadable output left out");
                continue;
            };
            let (turn_id, node_id) = (
                TurnId(row.try_get("turn_id")?),
                NodeId(row.try_get("node_id")?),
            );
            let card_id = row.try_get::<Option<String>, _>("card_id")?.map(CardId);
            let decided_at_utc_ms: i64 = row.try_get("ended_at")?;
            // Newest first while reading: a run's last decision first.
            let newest_first = payload.decisions.into_iter().flatten().rev();
            found.extend(newest_first.map(|decision| AgentDecisionRecord {
                session_id: session_id.clone(),
                turn_id: turn_id.clone(),
                card_id: card_id.clone(),
                node_id: node_id.clone(),
                invocation_id: invocation_id.clone(),
                summary: decision.summary,
                rationale: decision.rationale,
                decided_at_utc_ms,
            }));
        }
        found.truncate(DECISIONS_LIST_MAX);
        found.reverse();
        found.sort_by_key(|decision| decision.decided_at_utc_ms);
        Ok(found)
    }
}
