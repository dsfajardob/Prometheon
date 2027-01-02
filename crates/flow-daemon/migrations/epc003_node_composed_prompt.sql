ALTER TABLE node_runs ADD COLUMN composed_prompt_json TEXT;

CREATE TABLE IF NOT EXISTS session_timeline_spans (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    agent_name TEXT NOT NULL,
    turn_id TEXT,
    card_code TEXT,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    start_utc_ms INTEGER NOT NULL,
    end_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_session_timeline_spans_session
    ON session_timeline_spans(session_id, start_utc_ms);
