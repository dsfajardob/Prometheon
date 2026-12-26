-- EPC-013 FTR-USAGE: one row per finished invocation, with what its CLI reported. A count the
-- CLI did not report is NULL ("not reported"), never 0. Demo records are kept but never summed.
CREATE TABLE IF NOT EXISTS usage_records (
    invocation_id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    harness_id TEXT,
    model TEXT,
    effort TEXT,
    flow_id TEXT,
    session_id TEXT,
    turn_id TEXT,
    card_id TEXT,
    round INTEGER,
    iteration INTEGER NOT NULL DEFAULT 1,
    parent_invocation_id TEXT,
    consult_target TEXT,
    input_tokens INTEGER,
    output_tokens INTEGER,
    cached_tokens INTEGER,
    queued_at_utc_ms INTEGER,
    started_at_utc_ms INTEGER NOT NULL,
    first_output_at_utc_ms INTEGER,
    finished_at_utc_ms INTEGER,
    agent_turns INTEGER,
    tool_calls INTEGER,
    -- NULL: no output check ran.
    valid_output INTEGER,
    limit_hit INTEGER NOT NULL DEFAULT 0,
    is_demo INTEGER NOT NULL DEFAULT 0,
    custom_kpis_json TEXT NOT NULL DEFAULT '[]'
);

-- What started it: 'run' (a flow run or a session) or 'trial' (an agent's test run, which
-- spends real tokens and belongs to no session). Its own step, so a table made without it
-- gains it.
ALTER TABLE usage_records ADD COLUMN source TEXT NOT NULL DEFAULT 'run' CHECK (source IN ('run', 'trial'));

CREATE INDEX IF NOT EXISTS idx_usage_records_started ON usage_records(started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_session ON usage_records(session_id, round, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_run ON usage_records(run_id, node_id);
CREATE INDEX IF NOT EXISTS idx_usage_records_agent ON usage_records(agent_id, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_harness ON usage_records(harness_id, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_flow ON usage_records(flow_id, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_turn ON usage_records(turn_id);
CREATE INDEX IF NOT EXISTS idx_usage_records_card ON usage_records(card_id);
CREATE INDEX IF NOT EXISTS idx_usage_records_parent ON usage_records(parent_invocation_id);
