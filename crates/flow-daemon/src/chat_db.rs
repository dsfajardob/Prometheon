#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! A session's chat threads and messages (FTR-CHAT): the `chats` and `chat_messages` tables of
//! the workspace store (`<workspace>/.prometheon/store.db`, HC8). A message's files are
//! `attachment` artifacts of its thread whose bytes are in the workspace's content-addressed
//! store. [`post_chat_message`] is the only place a chat message is stored; its text and its
//! files' names are stored with every key-shaped value replaced by `[secret removed]`.

use flow_contracts::{
    AgentAttribution, AssetHandle, AssetKind, AssetStore, ChatId, ChatMessage, ChatMessageId,
    ChatRole, ChatThread, NewEvent, NodeId, Session, SessionEvent, SessionId,
    generate_prefixed_ulid, now_utc_ms,
};
use flow_engine::{default_chat_id, default_chat_thread, mask_secrets, session_of_default_chat};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use crate::{
    WorkspaceDb, error::DaemonError, event_store::WorkspaceEventStore,
    workspace_stores::WorkspaceStore,
};

const THREAD_COLUMNS: &str =
    "SELECT id, session_id, title, is_default, created_at_utc_ms FROM chats";
const MESSAGE_COLUMNS: &str = "SELECT seq, id, chat_id, role, agent_node_id, content, \
     attachment_ids, in_reply_to, invocation_id, attribution_json, created_at_utc_ms \
     FROM chat_messages";
const ROLES: [ChatRole; 4] = [
    ChatRole::User,
    ChatRole::Orchestrator,
    ChatRole::Agent,
    ChatRole::System,
];

/// A role as the `role` column holds it: its wire name.
const fn role_str(role: ChatRole) -> &'static str {
    match role {
        ChatRole::User => "user",
        ChatRole::Orchestrator => "orchestrator",
        ChatRole::Agent => "agent",
        ChatRole::System => "system",
    }
}

fn row_to_thread(row: &SqliteRow) -> Result<ChatThread, DaemonError> {
    Ok(ChatThread {
        id: ChatId(row.try_get("id")?),
        session_id: SessionId(row.try_get("session_id")?),
        title: row.try_get("title")?,
        is_default: row.try_get::<i64, _>("is_default")? != 0,
        created_at_utc_ms: row.try_get("created_at_utc_ms")?,
    })
}

fn row_to_message(row: &SqliteRow) -> Result<ChatMessage, DaemonError> {
    let role: String = row.try_get("role")?;
    let role = (ROLES.into_iter())
        .find(|known| role_str(*known) == role)
        .ok_or_else(|| DaemonError::Database(format!("unknown chat role '{role}'")))?;
    let attachment_ids: String = row.try_get("attachment_ids")?;
    Ok(ChatMessage {
        id: ChatMessageId(row.try_get("id")?),
        chat_id: ChatId(row.try_get("chat_id")?),
        role,
        agent_node_id: row
            .try_get::<Option<String>, _>("agent_node_id")?
            .map(NodeId),
        content: row.try_get("content")?,
        attachment_ids: serde_json::from_str(&attachment_ids)?,
        in_reply_to: row
            .try_get::<Option<String>, _>("in_reply_to")?
            .map(ChatMessageId),
        invocation_id: row.try_get("invocation_id")?,
        // A stored attribution that no longer parses names nobody.
        attribution: row
            .try_get::<Option<String>, _>("attribution_json")?
            .and_then(|raw| serde_json::from_str(&raw).ok()),
        created_at_utc_ms: row.try_get("created_at_utc_ms")?,
        seq: Some(row.try_get("seq")?),
    })
}

/// Stores `thread` unless a thread with its id is stored already.
async fn insert_thread(
    conn: &mut SqliteConnection,
    thread: &ChatThread,
) -> Result<(), DaemonError> {
    sqlx::query(
        "INSERT OR IGNORE INTO chats (id, session_id, title, is_default, created_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(thread.id.as_str())
    .bind(thread.session_id.as_str())
    .bind(&thread.title)
    .bind(i64::from(thread.is_default))
    .bind(thread.created_at_utc_ms)
    .execute(conn)
    .await?;
    Ok(())
}

impl WorkspaceDb {
    /// The stored threads of `session_id`: the default one first, then the others, oldest first.
    /// A default thread with no message yet is not stored, so it is not among them.
    pub async fn list_session_chats(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<ChatThread>, DaemonError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{THREAD_COLUMNS} WHERE session_id = ?1
             ORDER BY is_default DESC, created_at_utc_ms ASC, rowid ASC"
        )))
        .bind(session_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_thread).collect()
    }

    /// The session of the stored thread `chat_id`, or `None` when this workspace has no such
    /// thread.
    pub async fn chat_session_id(
        &self,
        chat_id: &ChatId,
    ) -> Result<Option<SessionId>, DaemonError> {
        let id: Option<String> = sqlx::query_scalar("SELECT session_id FROM chats WHERE id = ?1")
            .bind(chat_id.as_str())
            .fetch_optional(self.pool())
            .await?;
        Ok(id.map(SessionId))
    }

    /// Stores one more thread of `session_id`, named by `title` trimmed or, when that is blank,
    /// `Chat <n>`: the default thread is "Chat", the next ones "Chat 2", "Chat 3" and so on.
    pub async fn create_session_chat(
        &self,
        session_id: &SessionId,
        title: Option<&str>,
    ) -> Result<ChatThread, DaemonError> {
        let title = match title.map(str::trim).filter(|title| !title.is_empty()) {
            Some(title) => title.to_owned(),
            None => {
                let others: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM chats WHERE session_id = ?1 AND is_default = 0",
                )
                .bind(session_id.as_str())
                .fetch_one(self.pool())
                .await?;
                format!("Chat {}", others.saturating_add(2))
            }
        };
        let thread = ChatThread {
            id: ChatId::generate(),
            session_id: session_id.clone(),
            title,
            is_default: false,
            created_at_utc_ms: now_utc_ms(),
        };
        insert_thread(&mut *self.pool().acquire().await?, &thread).await?;
        Ok(thread)
    }

    /// The messages of thread `chat_id` in the order they were stored; none for a thread that
    /// is not stored.
    pub async fn list_chat_messages(
        &self,
        chat_id: &ChatId,
    ) -> Result<Vec<ChatMessage>, DaemonError> {
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{MESSAGE_COLUMNS} WHERE chat_id = ?1 ORDER BY seq ASC"
        )))
        .bind(chat_id.as_str())
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_message).collect()
    }

    /// The newest `limit` messages of thread `chat_id` up to message `up_to` (included) and
    /// what the app and the agents wrote after it (a reply that ended while `up_to` waited),
    /// in the order they were stored; the person's later messages are left out. `up_to` is
    /// kept whatever the limit.
    pub async fn list_chat_messages_up_to(
        &self,
        chat_id: &ChatId,
        up_to: &ChatMessageId,
        limit: u32,
    ) -> Result<Vec<ChatMessage>, DaemonError> {
        let user = role_str(ChatRole::User);
        let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT * FROM ({MESSAGE_COLUMNS} WHERE chat_id = ?1
               AND (seq <= (SELECT seq FROM chat_messages WHERE id = ?2) OR role <> '{user}')
             ORDER BY (id = ?2) DESC, seq DESC LIMIT ?3) ORDER BY seq ASC"
        )))
        .bind(chat_id.as_str())
        .bind(up_to.as_str())
        .bind(limit)
        .fetch_all(self.pool())
        .await?;
        rows.iter().map(row_to_message).collect()
    }
}

/// A message for [`post_chat_message`] to store: who wrote it and what it says.
pub struct NewChatMessage {
    pub role: ChatRole,
    /// The node whose agent wrote it: set exactly when `role` is [`ChatRole::Agent`].
    pub agent_node_id: Option<NodeId>,
    /// The text as written: stored with every key-shaped value masked (`mask_secrets`).
    pub content: String,
    /// The user's message this one answers or closes.
    pub in_reply_to: Option<ChatMessageId>,
    /// The CLI run that wrote it.
    pub invocation_id: Option<String>,
    /// The agent, CLI and model that wrote a coordinator's reply.
    pub attribution: Option<AgentAttribution>,
    /// Its files, decoded and checked, in the order they were attached.
    pub files: Vec<ChatFile>,
}

impl NewChatMessage {
    /// A message of `role` without files that answers nothing and names no node or run.
    #[must_use]
    pub const fn new(role: ChatRole, content: String) -> Self {
        Self {
            role,
            agent_node_id: None,
            content,
            in_reply_to: None,
            invocation_id: None,
            attribution: None,
            files: Vec::new(),
        }
    }
}

/// One file of a [`NewChatMessage`]: a plain file name and its bytes, within the limits.
pub struct ChatFile {
    pub name: String,
    pub kind: AssetKind,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Records the file `blob` (already in the content-addressed store) as attachment `id` of the
/// thread `chat_id`: an artifact of no turn whose bytes are not in the row.
async fn insert_attachment(
    conn: &mut SqliteConnection,
    id: &str,
    session_id: &SessionId,
    chat_id: &ChatId,
    blob: &AssetHandle,
    created_at_utc_ms: i64,
) -> Result<(), DaemonError> {
    sqlx::query(
        "INSERT INTO artifacts (id, session_id, turn_id, card_id, chat_id, invocation_id,
            producer, iteration, name, relative_path, artifact_type, mime, blake3_hash,
            size_bytes, created_at_utc_ms, content_text, offloaded)
         VALUES (?1, ?2, '', NULL, ?3, NULL, ?4, 0, ?5, ?5, 'attachment', ?6, ?7, ?8, ?9, '', 1)",
    )
    .bind(id)
    .bind(session_id.as_str())
    .bind(chat_id.as_str())
    .bind(blob.producer_node.as_str())
    .bind(mask_secrets(&blob.filename).as_ref())
    .bind(&blob.mime)
    .bind(blob.hash.as_str())
    .bind(i64::try_from(blob.size_bytes).unwrap_or(i64::MAX))
    .bind(created_at_utc_ms)
    .execute(conn)
    .await?;
    Ok(())
}

/// Stores `new` in the thread `chat_id` of `session` and announces it: the one place a chat
/// message is written, whoever wrote it (the user, the coordinator, an agent, the app).
///
/// In this order: puts the files' bytes in the workspace's content-addressed store, takes the
/// store's event write lock, begins a transaction, stores the session's default thread when
/// `chat_id` is its id and it is not stored yet, the files' `attachment` artifacts (made by the
/// message's author), the message and its `session.chat_message` event, commits, and only then
/// broadcasts the event (scoped to the session, and to the agent's node and run when they are
/// set). A message is never stored without its event or its files' records, and the event is
/// never broadcast before it is committed. The message and its event carry its `seq`.
///
/// The thread's session is read from the thread itself (its id for a default thread, its row
/// for any other), so a message never lands in another session's thread or stream.
///
/// # Errors
/// [`DaemonError::NotFound`] when `chat_id` is no thread of `session` (another session's, or
/// none at all); an agent's message without its node or another message with one; a store
/// failure. Then no row is stored (bytes already in the content-addressed store stay,
/// unreferenced).
pub async fn post_chat_message(
    store: &WorkspaceStore,
    session: &Session,
    chat_id: &ChatId,
    new: NewChatMessage,
) -> Result<ChatMessage, DaemonError> {
    if (new.role == ChatRole::Agent) != new.agent_node_id.is_some() {
        return Err(DaemonError::Internal(
            "a chat message names a node exactly when an agent wrote it".to_owned(),
        ));
    }
    let owner = match session_of_default_chat(chat_id) {
        Some(session_id) => Some(session_id),
        None => store.db().chat_session_id(chat_id).await?,
    };
    if owner.as_ref() != Some(&session.id) {
        return Err(DaemonError::NotFound(format!("Chat '{chat_id}' not found")));
    }
    let author = (new.agent_node_id.clone()).unwrap_or_else(|| NodeId::from(role_str(new.role)));
    let mut blobs = Vec::with_capacity(new.files.len());
    for file in &new.files {
        let blob = (store.asset_store().inner())
            .put_bytes(&file.bytes, &file.name, file.kind, &file.mime, &author)
            .await?;
        blobs.push((generate_prefixed_ulid("art"), blob));
    }
    let mut message = ChatMessage {
        id: ChatMessageId::generate(),
        chat_id: chat_id.clone(),
        role: new.role,
        agent_node_id: new.agent_node_id,
        // A person's text with a key is refused before it gets here; an agent's reply, a
        // coordinator's note and a system line are masked.
        content: mask_secrets(&new.content).into_owned(),
        attachment_ids: blobs.iter().map(|(id, _)| id.clone()).collect(),
        in_reply_to: new.in_reply_to,
        invocation_id: new.invocation_id,
        attribution: new.attribution,
        created_at_utc_ms: now_utc_ms(),
        seq: None,
    };
    let attachment_ids = serde_json::to_string(&message.attachment_ids)?;
    let attribution = message.attribution.as_ref().map(serde_json::to_string);
    let attribution = attribution.transpose()?;

    let log = store.db().event_store();
    let _writer = log.lock_writes().await;
    let mut tx = store.db().pool().begin().await?;
    if *chat_id == default_chat_id(&session.id) {
        let thread = default_chat_thread(&session.id, session.created_at_utc_ms);
        insert_thread(&mut tx, &thread).await?;
    }
    for (id, blob) in &blobs {
        let at = message.created_at_utc_ms;
        insert_attachment(&mut tx, id, &session.id, chat_id, blob, at).await?;
    }
    let inserted = sqlx::query(
        "INSERT INTO chat_messages (id, chat_id, role, agent_node_id, content, attachment_ids,
            in_reply_to, invocation_id, attribution_json, created_at_utc_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(message.id.as_str())
    .bind(message.chat_id.as_str())
    .bind(role_str(message.role))
    .bind(message.agent_node_id.as_ref().map(NodeId::as_str))
    .bind(&message.content)
    .bind(&attachment_ids)
    .bind(message.in_reply_to.as_ref().map(ChatMessageId::as_str))
    .bind(message.invocation_id.as_deref())
    .bind(attribution.as_deref())
    .bind(message.created_at_utc_ms)
    .execute(&mut *tx)
    .await?;
    // `seq` is the row's id (`INTEGER PRIMARY KEY`): the order the thread is listed in.
    message.seq = Some(inserted.last_insert_rowid());
    let mut event = NewEvent::session(
        session.id.clone(),
        None,
        SessionEvent::ChatMessage {
            message: message.clone(),
        },
    );
    // The store fills an event's scope from its top-level keys only, not the nested message.
    if let Some(node_id) = &message.agent_node_id {
        event = event.with_node(node_id.clone());
    }
    if let Some(invocation_id) = &message.invocation_id {
        event = event.with_invocation(invocation_id.clone());
    }
    let stored = WorkspaceEventStore::insert(&mut tx, event).await?;
    tx.commit().await?;
    log.announce(&stored);
    Ok(message)
}
