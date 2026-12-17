#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Talk-line conversations in the workspace store (HC8): the message budget of each
//! conversation, reserved and refunded atomically, its messages, and the output an invocation
//! handed in.

use flow_contracts::{
    AgentMessageKind, AgentMessageRecord, ConversationRecord, ConversationsResponse, NodeId, RunId,
    SessionId, StepId, projects_agents::SubmitOutputPayload,
};
use sqlx::{Row, sqlite::SqliteRow};

use crate::{WorkspaceDb, error::DaemonError};

fn count(value: i64) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

fn conversation(row: &SqliteRow) -> Result<ConversationRecord, sqlx::Error> {
    Ok(ConversationRecord {
        id: row.try_get("id")?,
        run_id: RunId::new(row.try_get::<String, _>("run_id")?),
        session_id: row
            .try_get::<Option<String>, _>("session_id")?
            .map(SessionId),
        talk_line_id: row.try_get("talk_line_id")?,
        step_id: row
            .try_get::<Option<String>, _>("step_id")?
            .map(StepId::from),
        from_node: NodeId::new(row.try_get::<String, _>("from_node")?),
        to_node: NodeId::new(row.try_get::<String, _>("to_node")?),
        max_messages: count(row.try_get("max_messages")?),
        used: count(row.try_get("used")?),
        created_at_utc_ms: row.try_get("created_at_utc_ms")?,
    })
}

fn message(row: &SqliteRow) -> Result<AgentMessageRecord, sqlx::Error> {
    let kind: String = row.try_get("kind")?;
    Ok(AgentMessageRecord {
        id: row.try_get("id")?,
        conversation_id: row.try_get("conversation_id")?,
        thread_id: row.try_get("thread_id")?,
        sender: NodeId::new(row.try_get::<String, _>("sender")?),
        recipient: NodeId::new(row.try_get::<String, _>("recipient")?),
        kind: if kind == "answer" {
            AgentMessageKind::Answer
        } else {
            AgentMessageKind::Question
        },
        content: row.try_get("content")?,
        invocation_id: row.try_get("invocation_id")?,
        created_at_utc_ms: row.try_get("created_at_utc_ms")?,
    })
}

impl WorkspaceDb {
    /// Messages the conversation `id` already holds (0 before its first message).
    pub async fn conversation_used(&self, id: &str) -> Result<u32, DaemonError> {
        let used: Option<i64> = sqlx::query_scalar("SELECT used FROM conversations WHERE id = ?1")
            .bind(id)
            .fetch_optional(self.pool())
            .await?;
        Ok(used.map_or(0, count))
    }

    /// Creates the conversation on its first message and takes one message of its budget in a
    /// single statement, so two askers never both get the last one. Returns how many messages
    /// it holds now, or `None` when none was left.
    pub async fn reserve_message(
        &self,
        record: &ConversationRecord,
    ) -> Result<Option<u32>, DaemonError> {
        sqlx::query(
            "INSERT OR IGNORE INTO conversations (id, run_id, session_id, talk_line_id, step_id,
                from_node, to_node, max_messages, used, created_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
        )
        .bind(&record.id)
        .bind(record.run_id.as_str())
        .bind(record.session_id.as_ref().map(|s| s.0.as_str()))
        .bind(&record.talk_line_id)
        .bind(record.step_id.as_ref().map(StepId::as_str))
        .bind(record.from_node.as_str())
        .bind(record.to_node.as_str())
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
        Ok(used.map(count))
    }

    /// Gives back a message reserved for a question that got no answer.
    pub async fn refund_message(&self, id: &str) -> Result<(), DaemonError> {
        sqlx::query("UPDATE conversations SET used = used - 1 WHERE id = ?1 AND used > 0")
            .bind(id)
            .execute(self.pool())
            .await?;
        Ok(())
    }

    pub async fn insert_agent_message(&self, m: &AgentMessageRecord) -> Result<(), DaemonError> {
        let kind = match m.kind {
            AgentMessageKind::Question => "question",
            AgentMessageKind::Answer => "answer",
        };
        sqlx::query(
            "INSERT INTO agent_messages (id, conversation_id, thread_id, sender, recipient, kind,
                content, invocation_id, created_at_utc_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(&m.id)
        .bind(&m.conversation_id)
        .bind(&m.thread_id)
        .bind(m.sender.as_str())
        .bind(m.recipient.as_str())
        .bind(kind)
        .bind(&m.content)
        .bind(m.invocation_id.as_deref())
        .bind(m.created_at_utc_ms)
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
        let row = sqlx::query(
            "SELECT (SELECT i.cli_session_id FROM agent_messages a
                     JOIN invocations i ON i.id = a.invocation_id
                     WHERE a.thread_id = m.thread_id AND a.kind = 'answer'
                     ORDER BY a.created_at_utc_ms DESC LIMIT 1) AS cli_session_id
             FROM agent_messages m WHERE m.conversation_id = ?1 AND m.thread_id = ?2 LIMIT 1",
        )
        .bind(conversation_id)
        .bind(thread_id)
        .fetch_optional(self.pool())
        .await?;
        Ok(row.map(|r| r.try_get("cli_session_id")).transpose()?)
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

    /// The session's conversations and their messages; with a turn or card, only those that
    /// an invocation of that turn or card took part in. Adds to `out`.
    pub async fn list_conversations(
        &self,
        session_id: &str,
        turn_id: Option<&str>,
        card_id: Option<&str>,
        out: &mut ConversationsResponse,
    ) -> Result<(), DaemonError> {
        let rows = sqlx::query(
            "SELECT * FROM conversations c WHERE c.session_id = ?1
               AND (?2 IS NULL AND ?3 IS NULL OR EXISTS (
                   SELECT 1 FROM agent_messages m JOIN invocations i ON i.id = m.invocation_id
                   WHERE m.conversation_id = c.id
                     AND (?2 IS NULL OR i.turn_id = ?2) AND (?3 IS NULL OR i.card_id = ?3)))
             ORDER BY c.created_at_utc_ms, c.id",
        )
        .bind(session_id)
        .bind(turn_id)
        .bind(card_id)
        .fetch_all(self.pool())
        .await?;
        for row in &rows {
            let conversation = conversation(row)?;
            let messages = sqlx::query(
                "SELECT * FROM agent_messages WHERE conversation_id = ?1
                 ORDER BY created_at_utc_ms, rowid",
            )
            .bind(&conversation.id)
            .fetch_all(self.pool())
            .await?;
            for m in &messages {
                out.messages.push(message(m)?);
            }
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
}
