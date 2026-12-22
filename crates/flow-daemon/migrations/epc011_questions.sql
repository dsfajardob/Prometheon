-- The questions agents ask the person and their answers (EPC-011 FTR-QUESTIONS), read in seq
-- order. Pending while answered_by is NULL, every answer column is written at once. dedup_key is
-- unique in a session. Decisions agents make themselves stay in invocations.output_json.
CREATE TABLE IF NOT EXISTS user_questions (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    turn_id TEXT NOT NULL,
    card_id TEXT,
    node_id TEXT NOT NULL,
    invocation_id TEXT NOT NULL,
    round_number INTEGER NOT NULL,
    dedup_key TEXT NOT NULL,
    prompt_text TEXT NOT NULL,
    rationale TEXT NOT NULL,
    choices_json TEXT NOT NULL,
    default_answer TEXT NOT NULL,
    asked_at_utc_ms INTEGER NOT NULL,
    answer TEXT,
    answer_mode TEXT,
    answered_by TEXT,
    answer_reason TEXT,
    attribution_json TEXT,
    answered_at_utc_ms INTEGER,
    ask_more INTEGER,
    UNIQUE (session_id, dedup_key)
);
CREATE INDEX IF NOT EXISTS idx_user_questions_session_answered
    ON user_questions(session_id, answered_by);
CREATE INDEX IF NOT EXISTS idx_user_questions_session_card ON user_questions(session_id, card_id);
