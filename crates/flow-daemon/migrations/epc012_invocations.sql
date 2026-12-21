ALTER TABLE invocations ADD COLUMN agent_definition_snapshot_json TEXT;
ALTER TABLE invocations ADD COLUMN prompt_records_json TEXT;
ALTER TABLE invocations ADD COLUMN prompt_blob_hash TEXT;
ALTER TABLE invocations ADD COLUMN prompt_size_bytes INTEGER;
ALTER TABLE invocations ADD COLUMN reasoning_blob_hash TEXT;
ALTER TABLE invocations ADD COLUMN reasoning_size_bytes INTEGER;
ALTER TABLE invocations ADD COLUMN output_blob_hash TEXT;
ALTER TABLE invocations ADD COLUMN output_size_bytes INTEGER;
ALTER TABLE invocations ADD COLUMN log_size_bytes INTEGER;

ALTER TABLE tool_calls ADD COLUMN args_blob_hash TEXT;
ALTER TABLE tool_calls ADD COLUMN args_size_bytes INTEGER;
ALTER TABLE tool_calls ADD COLUMN result_size_bytes INTEGER;
ALTER TABLE tool_calls ADD COLUMN consult_invocation_id TEXT;

CREATE INDEX IF NOT EXISTS idx_tool_calls_consult_invocation
    ON tool_calls(consult_invocation_id);

CREATE VIEW IF NOT EXISTS invocation_tool_calls AS SELECT * FROM tool_calls;
CREATE VIEW IF NOT EXISTS consultation_messages AS SELECT * FROM agent_messages;
