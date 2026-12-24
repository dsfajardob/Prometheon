-- EPC-012 / FTR-INSIDE (step 43): the sub-agents a CLI started inside one invocation and the
-- processes kept below a run, in the workspace store only (HC8). Additive: two new tables and
-- four nullable invocations columns, no backfill. invocation_id has no foreign key because a
-- running invocation has no invocations row until it ends.

CREATE TABLE IF NOT EXISTS sub_runs (
    id TEXT PRIMARY KEY,
    invocation_id TEXT NOT NULL,
    parent_sub_run_id TEXT,
    depth INTEGER NOT NULL,
    cli_ref TEXT,
    kind TEXT,
    name TEXT,
    library_item_id TEXT,
    task TEXT,
    prompt TEXT,
    prompt_blob_hash TEXT,
    prompt_size_bytes INTEGER,
    result TEXT,
    result_blob_hash TEXT,
    result_size_bytes INTEGER,
    state TEXT NOT NULL,
    mode TEXT NOT NULL,
    started_at_utc_ms INTEGER NOT NULL,
    ended_at_utc_ms INTEGER,
    tokens_reported INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER,
    output_tokens INTEGER,
    cached_input_tokens INTEGER,
    cache_write_tokens INTEGER,
    reasoning_tokens INTEGER,
    total_tokens INTEGER,
    cost_usd REAL,
    tokens_incomplete INTEGER NOT NULL DEFAULT 0,
    model TEXT,
    tool_calls INTEGER,
    tool_calls_json TEXT NOT NULL DEFAULT '[]',
    transcript TEXT,
    transcript_blob_hash TEXT,
    transcript_size_bytes INTEGER
);

CREATE INDEX IF NOT EXISTS idx_sub_runs_invocation
    ON sub_runs(invocation_id, depth, started_at_utc_ms);

-- One row is one process: its invocation, pid and first sighting. command is the program name.
CREATE TABLE IF NOT EXISTS run_processes (
    invocation_id TEXT NOT NULL,
    pid INTEGER NOT NULL,
    first_seen_utc_ms INTEGER NOT NULL,
    parent_pid INTEGER,
    start_token TEXT,
    kind TEXT NOT NULL,
    command TEXT NOT NULL,
    last_seen_utc_ms INTEGER NOT NULL,
    left_running INTEGER NOT NULL DEFAULT 0,
    ended_by TEXT,
    PRIMARY KEY (invocation_id, pid, first_seen_utc_ms)
);

CREATE INDEX IF NOT EXISTS idx_run_processes_left_running
    ON run_processes(invocation_id) WHERE left_running = 1 AND ended_by IS NULL;

-- NULL sub_agent_count: not recorded (a run from before this step), never zero.
-- NULL sub_agents_setting: no layer set the agent's sub-agents switch.
ALTER TABLE invocations ADD COLUMN sub_agent_count INTEGER;
ALTER TABLE invocations ADD COLUMN sub_agent_accounting TEXT;
ALTER TABLE invocations ADD COLUMN sub_agents_setting INTEGER;
ALTER TABLE invocations ADD COLUMN processes_more INTEGER;
