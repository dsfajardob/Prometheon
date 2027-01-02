CREATE TABLE IF NOT EXISTS builder_chats (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    summary TEXT,
    archived INTEGER NOT NULL DEFAULT 0,
    orchestrator_agent_id TEXT,
    cli_conversation_id TEXT,
    target_flow_id TEXT,
    target_agent_id TEXT,
    draft_id TEXT,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_builder_chats_archived_updated
    ON builder_chats(archived, updated_at_utc_ms DESC);

CREATE TABLE IF NOT EXISTS builder_messages (
    id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL REFERENCES builder_chats(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    tool_summaries_json TEXT NOT NULL,
    changed_items_json TEXT NOT NULL,
    step_id_before TEXT,
    token_usage_json TEXT,
    created_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_builder_messages_chat_created
    ON builder_messages(chat_id, created_at_utc_ms);

CREATE TABLE IF NOT EXISTS builder_drafts (
    id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL REFERENCES builder_chats(id) ON DELETE CASCADE,
    current_json TEXT NOT NULL,
    steps_json TEXT NOT NULL,
    edited_by_hand_pending_note INTEGER NOT NULL DEFAULT 0,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_builder_drafts_chat_id
    ON builder_drafts(chat_id);

CREATE INDEX IF NOT EXISTS idx_builder_drafts_updated_at
    ON builder_drafts(updated_at_utc_ms DESC);
