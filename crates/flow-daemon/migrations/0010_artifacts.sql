CREATE TABLE IF NOT EXISTS artifacts (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    card_id TEXT,
    chat_id TEXT,
    invocation_id TEXT,
    producer TEXT NOT NULL,
    iteration INTEGER NOT NULL,
    name TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    artifact_type TEXT NOT NULL,
    mime TEXT NOT NULL,
    blake3_hash TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    content_text TEXT NOT NULL,
    offloaded INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_artifacts_session_id ON artifacts(session_id);
CREATE INDEX IF NOT EXISTS idx_artifacts_turn_id ON artifacts(turn_id);
CREATE INDEX IF NOT EXISTS idx_artifacts_card_id ON artifacts(card_id);
CREATE INDEX IF NOT EXISTS idx_artifacts_chat_id ON artifacts(chat_id);
CREATE INDEX IF NOT EXISTS idx_artifacts_invocation_id ON artifacts(invocation_id);
