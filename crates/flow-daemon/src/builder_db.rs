#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! Workspace-scoped SQLite persistence (`<workspace>/.prometheon/store.db`) for Builder chats,
//! messages, and draft snapshots (HC8: zero chat/runtime tables in `state.db`).
//!
//! Deleting a chat permanently deletes only the chat, its messages, and its draft, leaving saved
//! `flows` and `agent_profiles` untouched.

use flow_contracts::{
    AgentId, BuilderChat, BuilderChatId, BuilderDraft, BuilderDraftId, BuilderDraftSnapshot,
    BuilderDraftStep, BuilderMessage, BuilderMessageId, BuilderMessageRole, BuilderStepId,
    BuilderToolCallSummary, FlowId, HarnessId, TokenUsage, now_utc_ms,
};
use flow_engine::{mask_json_text, mask_secrets};
use sqlx::{Executor, Row, Sqlite, sqlite::SqliteRow};

use crate::{WorkspaceDb, error::DaemonError};

/// Parameters for creating a new [`BuilderChat`] and its companion empty [`BuilderDraft`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateBuilderChatParams {
    pub title: String,
    pub summary: Option<String>,
    pub orchestrator_agent_id: Option<AgentId>,
    pub target_flow_id: Option<FlowId>,
    pub target_agent_id: Option<AgentId>,
}

/// Parameters for appending a [`BuilderMessage`] to an existing [`BuilderChat`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppendBuilderMessageParams {
    pub chat_id: BuilderChatId,
    pub role: BuilderMessageRole,
    pub content: String,
    pub tool_summaries: Vec<BuilderToolCallSummary>,
    pub changed_items: Vec<String>,
    pub step_id_before: Option<BuilderStepId>,
    pub token_usage: Option<TokenUsage>,
}

/// Pure serialization of [`BuilderMessageRole`] to its canonical SQLite text representation.
#[must_use]
pub const fn builder_message_role_to_str(role: BuilderMessageRole) -> &'static str {
    match role {
        BuilderMessageRole::User => "user",
        BuilderMessageRole::Assistant => "assistant",
        BuilderMessageRole::System => "system",
    }
}

/// Pure parser from SQLite text representation to [`BuilderMessageRole`].
pub fn builder_message_role_from_str(raw: &str) -> Result<BuilderMessageRole, DaemonError> {
    match raw {
        "user" => Ok(BuilderMessageRole::User),
        "assistant" => Ok(BuilderMessageRole::Assistant),
        "system" => Ok(BuilderMessageRole::System),
        other => Err(DaemonError::Database(format!(
            "unrecognized BuilderMessageRole in database: '{other}'"
        ))),
    }
}

fn row_to_chat(row: &SqliteRow) -> Result<BuilderChat, DaemonError> {
    let archived_raw: i64 = row.try_get("archived")?;
    let orchestrator_raw: Option<String> = row.try_get("orchestrator_agent_id")?;
    let target_flow_raw: Option<String> = row.try_get("target_flow_id")?;
    let target_agent_raw: Option<String> = row.try_get("target_agent_id")?;
    let draft_raw: Option<String> = row.try_get("draft_id")?;

    Ok(BuilderChat {
        id: BuilderChatId::new(row.try_get::<String, _>("id")?),
        title: row.try_get("title")?,
        summary: row.try_get("summary")?,
        archived: archived_raw != 0,
        orchestrator_agent_id: orchestrator_raw.map(AgentId::new),
        cli_conversation_id: row.try_get("cli_conversation_id")?,
        cli_conversation_harness_id: row
            .try_get::<Option<String>, _>("cli_conversation_harness_id")?
            .map(HarnessId::new),
        target_flow_id: target_flow_raw.map(FlowId::new),
        target_agent_id: target_agent_raw.map(AgentId::new),
        draft_id: draft_raw.map(BuilderDraftId::new),
        created_at_utc_ms: row.try_get("created_at_utc_ms")?,
        updated_at_utc_ms: row.try_get("updated_at_utc_ms")?,
    })
}

fn row_to_message(row: &SqliteRow) -> Result<BuilderMessage, DaemonError> {
    let role_raw: String = row.try_get("role")?;
    let tool_summaries_json: String = row.try_get("tool_summaries_json")?;
    let changed_items_json: String = row.try_get("changed_items_json")?;
    let step_before_raw: Option<String> = row.try_get("step_id_before")?;
    let token_usage_json: Option<String> = row.try_get("token_usage_json")?;

    let token_usage = match token_usage_json {
        Some(raw) => Some(serde_json::from_str(&raw)?),
        None => None,
    };

    Ok(BuilderMessage {
        id: BuilderMessageId::new(row.try_get::<String, _>("id")?),
        chat_id: BuilderChatId::new(row.try_get::<String, _>("chat_id")?),
        role: builder_message_role_from_str(&role_raw)?,
        content: row.try_get("content")?,
        tool_summaries: serde_json::from_str(&tool_summaries_json)?,
        changed_items: serde_json::from_str(&changed_items_json)?,
        step_id_before: step_before_raw.map(BuilderStepId::new),
        token_usage,
        created_at_utc_ms: row.try_get("created_at_utc_ms")?,
    })
}

fn row_to_draft(row: &SqliteRow) -> Result<BuilderDraft, DaemonError> {
    let current_json: String = row.try_get("current_json")?;
    let steps_json: String = row.try_get("steps_json")?;
    let pending_raw: i64 = row.try_get("edited_by_hand_pending_note")?;

    Ok(BuilderDraft {
        id: BuilderDraftId::new(row.try_get::<String, _>("id")?),
        chat_id: BuilderChatId::new(row.try_get::<String, _>("chat_id")?),
        current: serde_json::from_str(&current_json)?,
        steps: serde_json::from_str(&steps_json)?,
        edited_by_hand_pending_note: pending_raw != 0,
        updated_at_utc_ms: row.try_get("updated_at_utc_ms")?,
    })
}

async fn fetch_chat<'e, E>(
    executor: E,
    chat_id: &BuilderChatId,
) -> Result<Option<BuilderChat>, DaemonError>
where
    E: Executor<'e, Database = Sqlite>,
{
    let row = sqlx::query(
        "SELECT id, title, summary, archived, orchestrator_agent_id, cli_conversation_id,
                cli_conversation_harness_id, target_flow_id, target_agent_id, draft_id,
                created_at_utc_ms, updated_at_utc_ms
         FROM builder_chats
         WHERE id = ?1",
    )
    .bind(chat_id.as_str())
    .fetch_optional(executor)
    .await?;

    row.as_ref().map(row_to_chat).transpose()
}

async fn fetch_draft<'e, E>(
    executor: E,
    draft_id: &BuilderDraftId,
) -> Result<Option<BuilderDraft>, DaemonError>
where
    E: Executor<'e, Database = Sqlite>,
{
    let row = sqlx::query(
        "SELECT id, chat_id, current_json, steps_json, edited_by_hand_pending_note, updated_at_utc_ms
         FROM builder_drafts
         WHERE id = ?1",
    )
    .bind(draft_id.as_str())
    .fetch_optional(executor)
    .await?;

    row.as_ref().map(row_to_draft).transpose()
}

async fn persist_draft<'e, E>(executor: E, draft: &BuilderDraft) -> Result<(), DaemonError>
where
    E: Executor<'e, Database = Sqlite>,
{
    let current_json = mask_json_text(&serde_json::to_string(&draft.current)?).into_owned();
    let steps_json = mask_json_text(&serde_json::to_string(&draft.steps)?).into_owned();
    let pending_int = i64::from(draft.edited_by_hand_pending_note);

    sqlx::query(
        "UPDATE builder_drafts
         SET current_json = ?1,
             steps_json = ?2,
             edited_by_hand_pending_note = ?3,
             updated_at_utc_ms = ?4
         WHERE id = ?5",
    )
    .bind(&current_json)
    .bind(&steps_json)
    .bind(pending_int)
    .bind(draft.updated_at_utc_ms)
    .bind(draft.id.as_str())
    .execute(executor)
    .await?;

    Ok(())
}

impl WorkspaceDb {
    /// Creates a new [`BuilderChat`] and automatically creates its companion empty [`BuilderDraft`].
    pub async fn create_chat(
        &self,
        params: CreateBuilderChatParams,
    ) -> Result<(BuilderChat, BuilderDraft), DaemonError> {
        let now = now_utc_ms();
        let chat_id = BuilderChatId::generate();
        let draft_id = BuilderDraftId::generate();

        let chat = BuilderChat {
            id: chat_id.clone(),
            title: mask_secrets(&params.title).into_owned(),
            summary: params.summary.map(|s| mask_secrets(&s).into_owned()),
            archived: false,
            orchestrator_agent_id: params.orchestrator_agent_id,
            cli_conversation_id: None,
            cli_conversation_harness_id: None,
            target_flow_id: params.target_flow_id,
            target_agent_id: params.target_agent_id,
            draft_id: Some(draft_id.clone()),
            created_at_utc_ms: now,
            updated_at_utc_ms: now,
        };
        let draft = BuilderDraft {
            id: draft_id,
            chat_id,
            current: BuilderDraftSnapshot::default(),
            steps: Vec::new(),
            edited_by_hand_pending_note: false,
            updated_at_utc_ms: now,
        };

        let current_json = serde_json::to_string(&draft.current)?;
        let steps_json = serde_json::to_string(&draft.steps)?;

        let mut tx = self.pool().begin().await?;
        sqlx::query(
            "INSERT INTO builder_chats (
                id, title, summary, archived, orchestrator_agent_id, cli_conversation_id,
                target_flow_id, target_agent_id, draft_id, created_at_utc_ms, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, 0, ?4, NULL, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(chat.id.as_str())
        .bind(&chat.title)
        .bind(&chat.summary)
        .bind(chat.orchestrator_agent_id.as_ref().map(AgentId::as_str))
        .bind(chat.target_flow_id.as_ref().map(FlowId::as_str))
        .bind(chat.target_agent_id.as_ref().map(AgentId::as_str))
        .bind(draft.id.as_str())
        .bind(chat.created_at_utc_ms)
        .bind(chat.updated_at_utc_ms)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "INSERT INTO builder_drafts (
                id, chat_id, current_json, steps_json, edited_by_hand_pending_note, updated_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, 0, ?5)",
        )
        .bind(draft.id.as_str())
        .bind(draft.chat_id.as_str())
        .bind(&current_json)
        .bind(&steps_json)
        .bind(draft.updated_at_utc_ms)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok((chat, draft))
    }

    /// Lists builder chats ordered by most recently updated first.
    pub async fn list_chats(
        &self,
        include_archived: bool,
    ) -> Result<Vec<BuilderChat>, DaemonError> {
        let query = if include_archived {
            "SELECT id, title, summary, archived, orchestrator_agent_id, cli_conversation_id,
                    cli_conversation_harness_id, target_flow_id, target_agent_id, draft_id,
                    created_at_utc_ms, updated_at_utc_ms
             FROM builder_chats
             ORDER BY updated_at_utc_ms DESC, id ASC"
        } else {
            "SELECT id, title, summary, archived, orchestrator_agent_id, cli_conversation_id,
                    cli_conversation_harness_id, target_flow_id, target_agent_id, draft_id,
                    created_at_utc_ms, updated_at_utc_ms
             FROM builder_chats
             WHERE archived = 0
             ORDER BY updated_at_utc_ms DESC, id ASC"
        };

        let rows = sqlx::query(query).fetch_all(self.pool()).await?;
        rows.iter().map(row_to_chat).collect()
    }

    /// Loads a [`BuilderChat`] by ID, or `None` if absent.
    pub async fn get_chat(
        &self,
        chat_id: &BuilderChatId,
    ) -> Result<Option<BuilderChat>, DaemonError> {
        fetch_chat(self.pool(), chat_id).await
    }

    /// Renames an existing [`BuilderChat`], returning the updated record or `None` if absent.
    pub async fn rename_chat(
        &self,
        chat_id: &BuilderChatId,
        title: &str,
    ) -> Result<Option<BuilderChat>, DaemonError> {
        let now = now_utc_ms();
        let masked_title = mask_secrets(title);
        let mut tx = self.pool().begin().await?;
        let res = sqlx::query(
            "UPDATE builder_chats SET title = ?1, updated_at_utc_ms = ?2 WHERE id = ?3",
        )
        .bind(masked_title.as_ref())
        .bind(now)
        .bind(chat_id.as_str())
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(None);
        }
        let updated = fetch_chat(&mut *tx, chat_id).await?;
        tx.commit().await?;
        Ok(updated)
    }

    /// Updates the archived flag on a [`BuilderChat`], returning the updated record or `None`.
    pub async fn set_chat_archived(
        &self,
        chat_id: &BuilderChatId,
        archived: bool,
    ) -> Result<Option<BuilderChat>, DaemonError> {
        let now = now_utc_ms();
        let mut tx = self.pool().begin().await?;
        let res = sqlx::query(
            "UPDATE builder_chats SET archived = ?1, updated_at_utc_ms = ?2 WHERE id = ?3",
        )
        .bind(i64::from(archived))
        .bind(now)
        .bind(chat_id.as_str())
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(None);
        }
        let updated = fetch_chat(&mut *tx, chat_id).await?;
        tx.commit().await?;
        Ok(updated)
    }

    pub async fn update_chat(
        &self,
        chat_id: &BuilderChatId,
        title: Option<&str>,
        archived: Option<bool>,
        orchestrator_agent_id: Option<Option<&AgentId>>,
    ) -> Result<Option<BuilderChat>, DaemonError> {
        let now = now_utc_ms();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let Some(mut chat) = fetch_chat(&mut *tx, chat_id).await? else {
            return Ok(None);
        };
        if let Some(t) = title {
            chat.title = mask_secrets(t).into_owned();
        }
        if let Some(a) = archived {
            chat.archived = a;
        }
        if let Some(o) = orchestrator_agent_id {
            chat.orchestrator_agent_id = o.cloned();
        }
        chat.updated_at_utc_ms = now;
        sqlx::query("UPDATE builder_chats SET title=?1, archived=?2, orchestrator_agent_id=?3, updated_at_utc_ms=?4 WHERE id=?5")
            .bind(&chat.title).bind(i64::from(chat.archived)).bind(chat.orchestrator_agent_id.as_ref().map(AgentId::as_str)).bind(now).bind(chat_id.as_str())
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(Some(chat))
    }

    /// Records the CLI conversation of a [`BuilderChat`] and the harness it belongs to,
    /// returning the updated record or `None`.
    pub async fn set_chat_conversation_id(
        &self,
        chat_id: &BuilderChatId,
        cli_conversation_id: Option<&str>,
        harness_id: Option<&HarnessId>,
    ) -> Result<Option<BuilderChat>, DaemonError> {
        let now = now_utc_ms();
        let masked_conv = cli_conversation_id.map(mask_secrets);
        let mut tx = self.pool().begin().await?;
        let res = sqlx::query(
            "UPDATE builder_chats
             SET cli_conversation_id = ?1, cli_conversation_harness_id = ?2,
                 updated_at_utc_ms = ?3
             WHERE id = ?4",
        )
        .bind(masked_conv.as_deref())
        .bind(harness_id.map(HarnessId::as_str))
        .bind(now)
        .bind(chat_id.as_str())
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(None);
        }
        let updated = fetch_chat(&mut *tx, chat_id).await?;
        tx.commit().await?;
        Ok(updated)
    }

    /// Permanently deletes a [`BuilderChat`] along with its messages and draft (via `ON DELETE
    /// CASCADE`), leaving all saved `flows` and `agent_profiles` completely untouched.
    pub async fn delete_chat(&self, chat_id: &BuilderChatId) -> Result<bool, DaemonError> {
        let res = sqlx::query("DELETE FROM builder_chats WHERE id = ?1")
            .bind(chat_id.as_str())
            .execute(self.pool())
            .await?;
        Ok(res.rows_affected() > 0)
    }

    /// Appends a [`BuilderMessage`] to a chat and bumps `builder_chats.updated_at_utc_ms`.
    pub async fn append_message(
        &self,
        params: AppendBuilderMessageParams,
    ) -> Result<BuilderMessage, DaemonError> {
        let now = now_utc_ms();
        let tool_summaries: Vec<BuilderToolCallSummary> = params
            .tool_summaries
            .into_iter()
            .map(|t| BuilderToolCallSummary {
                tool_name: mask_secrets(&t.tool_name).into_owned(),
                summary: mask_secrets(&t.summary).into_owned(),
                succeeded: t.succeeded,
            })
            .collect();
        let changed_items: Vec<String> = params
            .changed_items
            .into_iter()
            .map(|s| mask_secrets(&s).into_owned())
            .collect();
        let message = BuilderMessage {
            id: BuilderMessageId::generate(),
            chat_id: params.chat_id,
            role: params.role,
            content: mask_secrets(&params.content).into_owned(),
            tool_summaries,
            changed_items,
            step_id_before: params.step_id_before,
            token_usage: params.token_usage,
            created_at_utc_ms: now,
        };

        let tool_summaries_json = serde_json::to_string(&message.tool_summaries)?;
        let changed_items_json = serde_json::to_string(&message.changed_items)?;
        let token_usage_json = message
            .token_usage
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        let mut tx = self.pool().begin().await?;
        let chat_res = sqlx::query("UPDATE builder_chats SET updated_at_utc_ms = ?1 WHERE id = ?2")
            .bind(now)
            .bind(message.chat_id.as_str())
            .execute(&mut *tx)
            .await?;
        if chat_res.rows_affected() == 0 {
            return Err(DaemonError::NotFound(format!(
                "builder chat '{}' not found",
                message.chat_id
            )));
        }

        sqlx::query(
            "INSERT INTO builder_messages (
                id, chat_id, role, content, tool_summaries_json, changed_items_json,
                step_id_before, token_usage_json, created_at_utc_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )
        .bind(message.id.as_str())
        .bind(message.chat_id.as_str())
        .bind(builder_message_role_to_str(message.role))
        .bind(&message.content)
        .bind(&tool_summaries_json)
        .bind(&changed_items_json)
        .bind(message.step_id_before.as_ref().map(BuilderStepId::as_str))
        .bind(token_usage_json)
        .bind(message.created_at_utc_ms)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(message)
    }

    /// Lists all [`BuilderMessage`]s for `chat_id` in chronological order.
    pub async fn list_messages(
        &self,
        chat_id: &BuilderChatId,
    ) -> Result<Vec<BuilderMessage>, DaemonError> {
        let rows = sqlx::query(
            "SELECT id, chat_id, role, content, tool_summaries_json, changed_items_json,
                    step_id_before, token_usage_json, created_at_utc_ms
             FROM builder_messages
             WHERE chat_id = ?1
             ORDER BY created_at_utc_ms ASC, rowid ASC",
        )
        .bind(chat_id.as_str())
        .fetch_all(self.pool())
        .await?;

        rows.iter().map(row_to_message).collect()
    }

    /// Loads a [`BuilderDraft`] by ID, or `None` if absent.
    pub async fn get_draft(
        &self,
        draft_id: &BuilderDraftId,
    ) -> Result<Option<BuilderDraft>, DaemonError> {
        fetch_draft(self.pool(), draft_id).await
    }

    /// Loads the [`BuilderDraft`] associated with `chat_id`, or `None` if absent.
    pub async fn get_draft_by_chat(
        &self,
        chat_id: &BuilderChatId,
    ) -> Result<Option<BuilderDraft>, DaemonError> {
        let row = sqlx::query(
            "SELECT id, chat_id, current_json, steps_json, edited_by_hand_pending_note, updated_at_utc_ms
             FROM builder_drafts
             WHERE chat_id = ?1",
        )
        .bind(chat_id.as_str())
        .fetch_optional(self.pool())
        .await?;

        row.as_ref().map(row_to_draft).transpose()
    }

    /// Saves a new [`BuilderDraftSnapshot`] and appends a corresponding [`BuilderDraftStep`].
    pub async fn save_draft_snapshot(
        &self,
        draft_id: &BuilderDraftId,
        snapshot: BuilderDraftSnapshot,
        label: impl Into<String>,
        message_id: Option<BuilderMessageId>,
    ) -> Result<(BuilderDraft, BuilderDraftStep), DaemonError> {
        let now = now_utc_ms();
        let label = mask_secrets(&label.into()).into_owned();
        let step = BuilderDraftStep {
            step_id: BuilderStepId::generate(),
            message_id,
            label,
            snapshot: snapshot.clone(),
            created_at_utc_ms: now,
        };

        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let mut draft = fetch_draft(&mut *tx, draft_id).await?.ok_or_else(|| {
            DaemonError::NotFound(format!("builder draft '{draft_id}' not found"))
        })?;

        draft.current = snapshot;
        draft.steps.push(step.clone());
        draft.updated_at_utc_ms = now;

        persist_draft(&mut *tx, &draft).await?;
        sqlx::query("UPDATE builder_chats SET updated_at_utc_ms = ?1 WHERE id = ?2")
            .bind(now)
            .bind(draft.chat_id.as_str())
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok((draft, step))
    }

    /// Updates `current` on a draft from manual user edits and flags `edited_by_hand_pending_note`.
    pub async fn update_draft_by_hand(
        &self,
        draft_id: &BuilderDraftId,
        snapshot: BuilderDraftSnapshot,
    ) -> Result<BuilderDraft, DaemonError> {
        let now = now_utc_ms();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let mut draft = fetch_draft(&mut *tx, draft_id).await?.ok_or_else(|| {
            DaemonError::NotFound(format!("builder draft '{draft_id}' not found"))
        })?;

        draft.current = snapshot;
        draft.edited_by_hand_pending_note = true;
        draft.updated_at_utc_ms = now;

        persist_draft(&mut *tx, &draft).await?;
        sqlx::query("UPDATE builder_chats SET updated_at_utc_ms = ?1 WHERE id = ?2")
            .bind(now)
            .bind(draft.chat_id.as_str())
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(draft)
    }

    /// Atomically clears `edited_by_hand_pending_note` and returns whether it was previously `true`.
    pub async fn consume_edited_by_hand_note(
        &self,
        draft_id: &BuilderDraftId,
    ) -> Result<bool, DaemonError> {
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let mut draft = fetch_draft(&mut *tx, draft_id).await?.ok_or_else(|| {
            DaemonError::NotFound(format!("builder draft '{draft_id}' not found"))
        })?;

        let was_pending = draft.edited_by_hand_pending_note;
        if was_pending {
            draft.edited_by_hand_pending_note = false;
            persist_draft(&mut *tx, &draft).await?;
        }
        tx.commit().await?;
        Ok(was_pending)
    }

    /// Reverts a draft's `current` snapshot back to a recorded [`BuilderDraftStep`].
    pub async fn revert_draft_to_step(
        &self,
        draft_id: &BuilderDraftId,
        step_id: &BuilderStepId,
    ) -> Result<BuilderDraft, DaemonError> {
        let now = now_utc_ms();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let mut draft = fetch_draft(&mut *tx, draft_id).await?.ok_or_else(|| {
            DaemonError::NotFound(format!("builder draft '{draft_id}' not found"))
        })?;

        let target_snapshot = draft
            .steps
            .iter()
            .find(|step| &step.step_id == step_id)
            .map(|step| step.snapshot.clone())
            .ok_or_else(|| {
                DaemonError::NotFound(format!(
                    "builder draft step '{step_id}' not found in draft '{draft_id}'"
                ))
            })?;

        draft.current = target_snapshot;
        draft.edited_by_hand_pending_note = false;
        draft.updated_at_utc_ms = now;

        persist_draft(&mut *tx, &draft).await?;
        sqlx::query("UPDATE builder_chats SET updated_at_utc_ms = ?1 WHERE id = ?2")
            .bind(now)
            .bind(draft.chat_id.as_str())
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(draft)
    }

    /// Drops a [`BuilderDraft`] and clears `draft_id` on its owning [`BuilderChat`].
    pub async fn drop_draft(&self, draft_id: &BuilderDraftId) -> Result<bool, DaemonError> {
        let now = now_utc_ms();
        let mut tx = self.pool().begin().await?;
        let res = sqlx::query("DELETE FROM builder_drafts WHERE id = ?1")
            .bind(draft_id.as_str())
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE builder_chats
             SET draft_id = NULL, updated_at_utc_ms = ?1
             WHERE draft_id = ?2",
        )
        .bind(now)
        .bind(draft_id.as_str())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn ensure_draft_for_chat(
        &self,
        chat_id: &BuilderChatId,
    ) -> Result<Option<BuilderDraft>, DaemonError> {
        let now = now_utc_ms();
        let mut tx = self.pool().begin_with("BEGIN IMMEDIATE").await?;
        let Some(chat) = fetch_chat(&mut *tx, chat_id).await? else {
            return Ok(None);
        };
        if let Some(ref did) = chat.draft_id
            && let Some(d) = fetch_draft(&mut *tx, did).await?
        {
            return Ok(Some(d));
        }
        let draft = BuilderDraft {
            id: BuilderDraftId::generate(),
            chat_id: chat.id.clone(),
            current: BuilderDraftSnapshot::default(),
            steps: Vec::new(),
            edited_by_hand_pending_note: false,
            updated_at_utc_ms: now,
        };
        sqlx::query("INSERT INTO builder_drafts (id, chat_id, current_json, steps_json, edited_by_hand_pending_note, updated_at_utc_ms) VALUES (?1, ?2, ?3, ?4, 0, ?5)")
            .bind(draft.id.as_str()).bind(draft.chat_id.as_str()).bind(serde_json::to_string(&draft.current)?).bind(serde_json::to_string(&draft.steps)?).bind(now)
            .execute(&mut *tx).await?;
        sqlx::query("UPDATE builder_chats SET draft_id = ?1, updated_at_utc_ms = ?2 WHERE id = ?3")
            .bind(draft.id.as_str())
            .bind(now)
            .bind(chat.id.as_str())
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Some(draft))
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use flow_contracts::{
        AgentCategory, AgentConfigFile, BuilderDraftAgent, BuilderElementRationale, FlowGraph,
        FlowNode, HarnessId, InvocationBudgets, NodeId, NodeKind, NodePosition, OutputContract,
        ToolPermissions, default_ports_for_kind,
    };
    use tempfile::TempDir;

    use super::*;

    fn sample_agent_config(id: &str, name: &str) -> AgentConfigFile {
        AgentConfigFile {
            knowledge_enabled: None,
            definition_version: None,
            extra: Default::default(),
            plugins: None,
            coordinator_commands: None,
            schema_version: 1,
            agent_id: AgentId::new(id),
            name: name.to_owned(),
            role: "Planner".to_owned(),
            category: AgentCategory::Dev,
            backing_kind: None,
            harness_class: "ClaudeCodeHarness".to_owned(),
            provider: HarnessId::new("claude"),
            model: "sonnet".to_owned(),
            effort: None,
            system_prompt: "Plan carefully.".to_owned(),
            main_prompt: "Draft the plan.".to_owned(),
            output_contract: OutputContract::Any,
            tools: ToolPermissions {
                read: true,
                edit: false,
                shell: false,
                web: false,
                library_item_ids: Vec::new(),
            },
            fallback_models: Vec::new(),
            fallback_when_judging: false,
            fallbacks: None,
            capabilities: Vec::new(),
            budgets: InvocationBudgets {
                timeout_secs: NonZeroU32::MIN.saturating_add(299),
                max_turns: None,
                max_consults: None,
            },
            icon_glyph: None,
            icon_color: None,
            context_mode: None,
            env_names: None,
            sort_index: None,
            brain_write: None,
            runtime_kind: None,
            source_path: None,
            approved_hash: None,
            recognized_framework: None,
            custom_program_enabled: None,
            library_item_id: None,
            entry_rel_path: None,
            declared_env_names: None,
            declared_timeout_secs: None,
            model_hint: None,
            declaration_hash: None,
            declared_inputs: None,
            declared_outputs: None,
            loop_guard: None,
            asset_worker: None,
        }
    }

    use crate::DaemonDb;

    #[tokio::test]
    async fn builder_migration_is_idempotent_and_creates_tables()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let store = dir.path().join("store.db");
        let db = WorkspaceDb::connect(&store).await?;
        let db_again = WorkspaceDb::connect(&store).await?;

        let table_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'table'
               AND name IN ('builder_chats', 'builder_messages', 'builder_drafts')",
        )
        .fetch_one(db_again.pool())
        .await?;
        assert_eq!(table_count, 3);
        drop(db);
        Ok(())
    }

    #[tokio::test]
    async fn chat_lifecycle_create_rename_archive_and_list()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = WorkspaceDb::connect(&dir.path().join("store.db")).await?;

        let (chat1, draft1) = db
            .create_chat(CreateBuilderChatParams {
                title: "First flow".to_owned(),
                summary: Some("Initial summary".to_owned()),
                orchestrator_agent_id: Some(AgentId::new("agent_orch")),
                target_flow_id: Some(FlowId::new("flow_1")),
                target_agent_id: None,
            })
            .await?;
        assert_eq!(chat1.draft_id.as_ref(), Some(&draft1.id));
        assert!(!chat1.archived);
        assert!(draft1.steps.is_empty());

        let (chat2, _draft2) = db
            .create_chat(CreateBuilderChatParams {
                title: "Second flow".to_owned(),
                ..Default::default()
            })
            .await?;

        let fetched = db.get_chat(&chat1.id).await?.ok_or("chat1 should exist")?;
        assert_eq!(fetched.title, "First flow");
        assert_eq!(fetched.summary.as_deref(), Some("Initial summary"));

        let renamed = db
            .rename_chat(&chat1.id, "Renamed flow")
            .await?
            .ok_or("rename should return chat")?;
        assert_eq!(renamed.title, "Renamed flow");

        let with_conv = db
            .set_chat_conversation_id(
                &chat1.id,
                Some("conv-xyz-123"),
                Some(&HarnessId::new("ClaudeCode")),
            )
            .await?
            .ok_or("conversation id update should succeed")?;
        assert_eq!(
            with_conv.cli_conversation_id.as_deref(),
            Some("conv-xyz-123")
        );
        assert_eq!(
            with_conv.cli_conversation_harness_id,
            Some(HarnessId::new("ClaudeCode"))
        );

        let archived = db
            .set_chat_archived(&chat1.id, true)
            .await?
            .ok_or("archive should succeed")?;
        assert!(archived.archived);

        let active_chats = db.list_chats(false).await?;
        assert_eq!(active_chats.len(), 1);
        assert_eq!(active_chats[0].id, chat2.id);

        let all_chats = db.list_chats(true).await?;
        assert_eq!(all_chats.len(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn message_append_and_chronological_ordering() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let db = WorkspaceDb::connect(&dir.path().join("store.db")).await?;

        let (chat, draft) = db
            .create_chat(CreateBuilderChatParams {
                title: "Message order test".to_owned(),
                ..Default::default()
            })
            .await?;

        let (_updated_draft, step) = db
            .save_draft_snapshot(
                &draft.id,
                BuilderDraftSnapshot::default(),
                "Empty baseline",
                None,
            )
            .await?;

        let m1 = db
            .append_message(AppendBuilderMessageParams {
                chat_id: chat.id.clone(),
                role: BuilderMessageRole::User,
                content: "Build a reviewer agent".to_owned(),
                tool_summaries: Vec::new(),
                changed_items: Vec::new(),
                step_id_before: None,
                token_usage: None,
            })
            .await?;
        let m2 = db
            .append_message(AppendBuilderMessageParams {
                chat_id: chat.id.clone(),
                role: BuilderMessageRole::Assistant,
                content: "Drafted the reviewer agent.".to_owned(),
                tool_summaries: vec![BuilderToolCallSummary {
                    tool_name: "upsert_draft_agent".to_owned(),
                    summary: "Added reviewer agent".to_owned(),
                    succeeded: true,
                }],
                changed_items: vec!["agent:reviewer".to_owned()],
                step_id_before: Some(step.step_id.clone()),
                token_usage: Some(TokenUsage {
                    input_tokens: 120,
                    output_tokens: 45,
                }),
            })
            .await?;
        let m3 = db
            .append_message(AppendBuilderMessageParams {
                chat_id: chat.id.clone(),
                role: BuilderMessageRole::System,
                content: "Draft edited by hand.".to_owned(),
                tool_summaries: Vec::new(),
                changed_items: Vec::new(),
                step_id_before: None,
                token_usage: None,
            })
            .await?;

        let messages = db.list_messages(&chat.id).await?;
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].id, m1.id);
        assert_eq!(messages[0].role, BuilderMessageRole::User);
        assert_eq!(messages[1].id, m2.id);
        assert_eq!(messages[1].role, BuilderMessageRole::Assistant);
        assert_eq!(messages[1].step_id_before, Some(step.step_id));
        assert_eq!(
            messages[1].token_usage,
            Some(TokenUsage {
                input_tokens: 120,
                output_tokens: 45
            })
        );
        assert_eq!(messages[2].id, m3.id);
        assert_eq!(messages[2].role, BuilderMessageRole::System);
        Ok(())
    }

    #[tokio::test]
    async fn draft_steps_hand_edit_note_revert_and_drop() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = TempDir::new()?;
        let db = WorkspaceDb::connect(&dir.path().join("store.db")).await?;

        let (chat, draft) = db
            .create_chat(CreateBuilderChatParams {
                title: "Draft steps".to_owned(),
                ..Default::default()
            })
            .await?;

        let snap1 = BuilderDraftSnapshot {
            agents: vec![BuilderDraftAgent {
                agent_id: AgentId::new("a1"),
                config: sample_agent_config("a1", "Alpha"),
                base_revision: None,
                is_new: true,
            }],
            flows: Vec::new(),
            rationales: vec![BuilderElementRationale {
                target_kind: "agent".to_owned(),
                target_id: "a1".to_owned(),
                rationale: "Initial planner".to_owned(),
            }],
        };
        let (_, step1) = db
            .save_draft_snapshot(&draft.id, snap1.clone(), "Add Alpha", None)
            .await?;

        let snap2 = BuilderDraftSnapshot {
            agents: vec![BuilderDraftAgent {
                agent_id: AgentId::new("a1"),
                config: sample_agent_config("a1", "Alpha v2"),
                base_revision: Some(1),
                is_new: false,
            }],
            flows: Vec::new(),
            rationales: Vec::new(),
        };
        let (after_step2, _step2) = db
            .save_draft_snapshot(&draft.id, snap2.clone(), "Update Alpha", None)
            .await?;
        assert_eq!(after_step2.steps.len(), 2);
        assert_eq!(after_step2.current, snap2);

        let by_chat = db
            .get_draft_by_chat(&chat.id)
            .await?
            .ok_or("draft should exist for chat")?;
        assert_eq!(by_chat.id, draft.id);

        let snap_hand = BuilderDraftSnapshot {
            agents: vec![BuilderDraftAgent {
                agent_id: AgentId::new("a1"),
                config: sample_agent_config("a1", "Alpha Hand"),
                base_revision: Some(1),
                is_new: false,
            }],
            flows: Vec::new(),
            rationales: Vec::new(),
        };
        let hand_draft = db.update_draft_by_hand(&draft.id, snap_hand).await?;
        assert!(hand_draft.edited_by_hand_pending_note);

        assert!(db.consume_edited_by_hand_note(&draft.id).await?);
        assert!(!db.consume_edited_by_hand_note(&draft.id).await?);

        let reverted = db.revert_draft_to_step(&draft.id, &step1.step_id).await?;
        assert_eq!(reverted.current, snap1);
        assert!(!reverted.edited_by_hand_pending_note);

        assert!(db.drop_draft(&draft.id).await?);
        assert!(db.get_draft(&draft.id).await?.is_none());
        let chat_after_drop = db.get_chat(&chat.id).await?.ok_or("chat still exists")?;
        assert!(chat_after_drop.draft_id.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn deleting_chat_leaves_saved_flows_and_agents_untouched()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let daemon_db = DaemonDb::connect(dir.path()).await?;
        let db = WorkspaceDb::connect(&dir.path().join("ws_store.db")).await?;

        let (inputs, outputs) = default_ports_for_kind(&NodeKind::Start {});
        let saved_flow = FlowGraph {
            id: FlowId::new("saved_flow_1"),
            name: "Saved Flow".to_owned(),
            description: "Should remain untouched".to_owned(),
            nodes: vec![FlowNode {
                id: NodeId::new("start_1"),
                label: "Start".to_owned(),
                position: NodePosition::default(),
                kind: NodeKind::Start {},
                inputs,
                outputs,
                ui_meta: None,
            }],
            edges: Vec::new(),
            ui_meta: None,
        };
        daemon_db
            .upsert_flow_with_hash(&saved_flow, "hash_flow_1")
            .await?;

        sqlx::query(
            "INSERT INTO agent_profiles (
                id, project_id, name, role, avatar_cas_hash, runtime_json,
                output_contract_json, budgets_json, created_at_utc_ms, updated_at_utc_ms
             ) VALUES ('saved_agent_1', NULL, 'Saved Agent', 'Reviewer', NULL, '{}', '{}', '{}', 1, 1)",
        )
        .execute(daemon_db.pool())
        .await?;

        let (chat, draft) = db
            .create_chat(CreateBuilderChatParams {
                title: "Ephemeral builder chat".to_owned(),
                target_flow_id: Some(saved_flow.id.clone()),
                target_agent_id: Some(AgentId::new("saved_agent_1")),
                ..Default::default()
            })
            .await?;

        db.append_message(AppendBuilderMessageParams {
            chat_id: chat.id.clone(),
            role: BuilderMessageRole::User,
            content: "Tweak saved flow".to_owned(),
            tool_summaries: Vec::new(),
            changed_items: Vec::new(),
            step_id_before: None,
            token_usage: None,
        })
        .await?;

        db.save_draft_snapshot(
            &draft.id,
            BuilderDraftSnapshot {
                agents: vec![BuilderDraftAgent {
                    agent_id: AgentId::new("saved_agent_1"),
                    config: sample_agent_config("saved_agent_1", "Modified In Draft"),
                    base_revision: Some(1),
                    is_new: false,
                }],
                flows: Vec::new(),
                rationales: Vec::new(),
            },
            "Draft tweak",
            None,
        )
        .await?;

        assert!(db.delete_chat(&chat.id).await?);
        assert!(!db.delete_chat(&chat.id).await?);

        assert!(db.get_chat(&chat.id).await?.is_none());
        assert!(db.list_messages(&chat.id).await?.is_empty());
        assert!(db.get_draft(&draft.id).await?.is_none());
        assert!(db.get_draft_by_chat(&chat.id).await?.is_none());

        let flow_still_there = daemon_db.get_flow(&saved_flow.id).await?;
        assert!(flow_still_there.is_some());
        let agent_name: Option<String> =
            sqlx::query_scalar("SELECT name FROM agent_profiles WHERE id = 'saved_agent_1'")
                .fetch_optional(daemon_db.pool())
                .await?;
        assert_eq!(agent_name.as_deref(), Some("Saved Agent"));

        Ok(())
    }

    /// A rename while another writer holds the store waits for it, instead of failing at once
    /// after its first read ("database is locked").
    #[tokio::test]
    async fn a_chat_update_waits_for_another_writer() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let store = dir.path().join("store.db");
        let db = WorkspaceDb::connect(&store).await?;
        let (chat, _) = db.create_chat(CreateBuilderChatParams::default()).await?;
        let mut other = crate::db::hold_store_write_lock(&store).await?;
        let renamed = tokio::spawn(async move {
            let named = db.update_chat(&chat.id, Some("Later"), None, None).await;
            named.map(|chat| chat.map(|c| c.title))
        });
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        sqlx::query("COMMIT").execute(&mut other).await?;
        let renamed = renamed.await?;
        assert!(
            matches!(renamed.as_ref().map(Option::as_deref), Ok(Some("Later"))),
            "{renamed:?}"
        );
        Ok(())
    }
}
