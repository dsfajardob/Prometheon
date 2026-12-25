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
    custom_kpis_json TEXT NOT NULL DEFAULT '[]',
    -- What started it: 'run' (a flow run or a session) or 'trial' (an agent's test run, which
    -- spends real tokens and belongs to no session).
    source TEXT NOT NULL DEFAULT 'run' CHECK (source IN ('run', 'trial'))
);

CREATE INDEX IF NOT EXISTS idx_usage_records_session ON usage_records(session_id, round, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_run ON usage_records(run_id, node_id);
CREATE INDEX IF NOT EXISTS idx_usage_records_agent ON usage_records(agent_id, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_harness ON usage_records(harness_id, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_flow ON usage_records(flow_id, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_turn ON usage_records(turn_id);
CREATE INDEX IF NOT EXISTS idx_usage_records_card ON usage_records(card_id);
CREATE INDEX IF NOT EXISTS idx_usage_records_parent ON usage_records(parent_invocation_id);

-- The totals of each group, one view per group (UsageGroupBy::view). SUM over no reported value
-- is NULL: "not reported", with the count of records that left it out beside it.
CREATE VIEW IF NOT EXISTS usage_by_agent AS
SELECT agent_id AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY agent_id;

CREATE VIEW IF NOT EXISTS usage_by_harness AS
SELECT harness_id AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY harness_id;

CREATE VIEW IF NOT EXISTS usage_by_card AS
SELECT card_id AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY card_id;

CREATE VIEW IF NOT EXISTS usage_by_turn AS
SELECT turn_id AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY turn_id;

CREATE VIEW IF NOT EXISTS usage_by_round AS
SELECT session_id || ':' || round AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY session_id, round;

CREATE VIEW IF NOT EXISTS usage_by_session AS
SELECT session_id AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY session_id;

CREATE VIEW IF NOT EXISTS usage_by_flow AS
SELECT flow_id AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY flow_id;

CREATE VIEW IF NOT EXISTS usage_by_source AS
SELECT source AS key, COUNT(*) AS invocations,
    SUM(input_tokens) AS input_tokens, SUM(output_tokens) AS output_tokens,
    SUM(cached_tokens) AS cached_tokens,
    SUM(input_tokens IS NULL) AS input_not_reported, SUM(output_tokens IS NULL) AS output_not_reported,
    SUM(cached_tokens IS NULL) AS cached_not_reported,
    COALESCE(SUM(finished_at_utc_ms - started_at_utc_ms), 0) AS duration_ms,
    SUM(tool_calls) AS tool_calls, SUM(valid_output IS NOT NULL) AS checked_outputs,
    COALESCE(SUM(valid_output = 1), 0) AS valid_outputs, SUM(limit_hit) AS limit_hits
FROM usage_records WHERE is_demo = 0 GROUP BY source;
