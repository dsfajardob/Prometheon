ALTER TABLE invocations ADD COLUMN kind TEXT NOT NULL DEFAULT 'work';
ALTER TABLE invocations ADD COLUMN session_id TEXT;
ALTER TABLE invocations ADD COLUMN turn_id TEXT;
ALTER TABLE invocations ADD COLUMN card_id TEXT;
ALTER TABLE invocations ADD COLUMN parent_invocation_id TEXT;
ALTER TABLE invocations ADD COLUMN conversation_id TEXT;
ALTER TABLE invocations ADD COLUMN agent_snapshot_json TEXT;
ALTER TABLE invocations ADD COLUMN prompt_parts_json TEXT;
ALTER TABLE invocations ADD COLUMN first_output_at_utc_ms INTEGER;
ALTER TABLE invocations ADD COLUMN cli_session_id TEXT;
ALTER TABLE invocations ADD COLUMN start_ref TEXT;
ALTER TABLE invocations ADD COLUMN output_validation_json TEXT NOT NULL DEFAULT '[]';
ALTER TABLE invocations ADD COLUMN error_class TEXT;
ALTER TABLE invocations ADD COLUMN error_message TEXT;

CREATE INDEX IF NOT EXISTS idx_invocations_session
    ON invocations(session_id, started_at_utc_ms);

CREATE INDEX IF NOT EXISTS idx_invocations_parent
    ON invocations(parent_invocation_id);

CREATE TABLE IF NOT EXISTS invocation_usage (
    invocation_id TEXT NOT NULL,
    model TEXT NOT NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cached_input_tokens INTEGER NOT NULL DEFAULT 0,
    cache_write_tokens INTEGER NOT NULL DEFAULT 0,
    reasoning_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL,
    PRIMARY KEY (invocation_id, model)
);
