-- A session's chat threads and their messages (EPC-011 FTR-CHAT), in the workspace store only.
-- A session's default thread is stored with its first message. Messages are read in `seq`
-- order, never by time. Deleting a session deletes its threads and their messages.
CREATE TABLE IF NOT EXISTS chats (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    is_default INTEGER NOT NULL,
    created_at_utc_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_chats_session_id ON chats(session_id);
CREATE TABLE IF NOT EXISTS chat_messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    agent_node_id TEXT,
    content TEXT NOT NULL,
    attachment_ids TEXT NOT NULL,
    in_reply_to TEXT,
    invocation_id TEXT,
    created_at_utc_ms INTEGER NOT NULL,
    -- Who answered (agent, CLI, model): left NULL by chat storage, filled and read by ORCHESTRATOR-04
    attribution_json TEXT
);
CREATE INDEX IF NOT EXISTS idx_chat_messages_chat_seq ON chat_messages(chat_id, seq);
