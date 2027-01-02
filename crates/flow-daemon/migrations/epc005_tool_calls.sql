CREATE TABLE IF NOT EXISTS tool_calls (
    id TEXT PRIMARY KEY NOT NULL,
    invocation_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    tool TEXT NOT NULL,
    args_json TEXT NOT NULL,
    result_preview TEXT NOT NULL,
    result_blob_hash TEXT,
    is_error INTEGER NOT NULL DEFAULT 0,
    started_at_utc_ms INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    UNIQUE (invocation_id, seq)
);
