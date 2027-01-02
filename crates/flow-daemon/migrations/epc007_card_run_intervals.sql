-- The spans of active work of each card run, for estimates (EPC-007 FTR-ESTIMATE). A card run
-- may pause and resume, so one run can have several spans. An estimate reads only this
-- workspace's history. `usage_missing` is 1 when the CLI reported no token usage for the span.
-- A row carries what the history tiers need (project, flow, agent) and `card_done`, 1 while its
-- card is in Done, so history is read from this table alone, also after its session is deleted.
CREATE TABLE IF NOT EXISTS card_run_intervals (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    card_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    card_size TEXT NOT NULL,
    harness_id TEXT,
    model TEXT,
    started_at_utc_ms INTEGER NOT NULL,
    ended_at_utc_ms INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens INTEGER NOT NULL DEFAULT 0,
    usage_missing INTEGER NOT NULL DEFAULT 0,
    project_id TEXT,
    flow_id TEXT,
    agent_id TEXT,
    card_done INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_card_run_intervals_card ON card_run_intervals (card_id);
CREATE INDEX IF NOT EXISTS idx_card_run_intervals_session ON card_run_intervals (session_id);
CREATE INDEX IF NOT EXISTS idx_card_run_intervals_run ON card_run_intervals (run_id);
-- The history load reads the rows of Done cards only. An earlier draft had an index on size,
-- model and end time that nothing queried: a store made with it loses it here.
DROP INDEX IF EXISTS idx_card_run_intervals_size_model_ended;
CREATE INDEX IF NOT EXISTS idx_card_run_intervals_done
    ON card_run_intervals (card_done) WHERE card_done = 1;
