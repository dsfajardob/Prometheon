-- One row per attempt at one unit of a turn's work (SessionCheckpoint).
-- card_id is '' when the step runs once over its whole input, so the key stays unique.
CREATE TABLE IF NOT EXISTS session_checkpoints (
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    card_id TEXT NOT NULL DEFAULT '',
    attempt INTEGER NOT NULL CHECK (attempt >= 1),
    state TEXT NOT NULL,
    checkpoint_json TEXT NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, turn_id, card_id, attempt)
);
