CREATE TABLE IF NOT EXISTS conversations (
    id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT NOT NULL,
    session_id TEXT,
    talk_line_id TEXT NOT NULL,
    step_id TEXT,
    from_node TEXT NOT NULL,
    to_node TEXT NOT NULL,
    max_messages INTEGER NOT NULL CHECK (max_messages > 0),
    used INTEGER NOT NULL DEFAULT 0 CHECK (used >= 0 AND used <= max_messages),
    created_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_conversations_run
    ON conversations(run_id, created_at_utc_ms);

CREATE TABLE IF NOT EXISTS agent_messages (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id),
    thread_id TEXT NOT NULL,
    sender TEXT NOT NULL,
    recipient TEXT NOT NULL,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    invocation_id TEXT,
    created_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_agent_messages_conversation
    ON agent_messages(conversation_id, created_at_utc_ms);

CREATE INDEX IF NOT EXISTS idx_agent_messages_thread
    ON agent_messages(thread_id, created_at_utc_ms);
