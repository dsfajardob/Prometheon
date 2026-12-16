CREATE TABLE IF NOT EXISTS invocations (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    iteration INTEGER NOT NULL DEFAULT 1,
    is_demo INTEGER NOT NULL DEFAULT 0,
    succeeded INTEGER NOT NULL DEFAULT 0,
    started_at_utc_ms INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL DEFAULT 0,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cost_usd REAL,
    incomplete_metrics INTEGER NOT NULL DEFAULT 0,
    reasoning_text TEXT,
    reported_tool_calls_json TEXT NOT NULL DEFAULT '[]',
    custom_kpis_json TEXT NOT NULL DEFAULT '[]'
);

CREATE INDEX IF NOT EXISTS idx_invocations_agent_id
    ON invocations(agent_id);

CREATE INDEX IF NOT EXISTS idx_invocations_run_node
    ON invocations(run_id, node_id);
