-- EPC-013 FTR-CONSUMPTION (workspace step 63): what the dashboard needs beside usage_records.
-- Every figure is summed on request from usage_records and usage_kept: no running totals and
-- no cached sums are stored.

-- Which folder a worktree run worked in (NULL: the project folder itself, shown as Shared
-- work, or a record from before this step) and the trigger that started its session.
ALTER TABLE usage_records ADD COLUMN folder_id TEXT;
ALTER TABLE usage_records ADD COLUMN trigger_id TEXT;

-- The dashboard's period scans: by time with its filters read from the index alone.
CREATE INDEX IF NOT EXISTS idx_usage_records_dashboard
    ON usage_records(started_at_utc_ms, harness_id, model, agent_id, flow_id, session_id, folder_id, is_demo);
CREATE INDEX IF NOT EXISTS idx_usage_records_folder ON usage_records(folder_id, started_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_usage_records_trigger ON usage_records(trigger_id, started_at_utc_ms);

-- The day totals of a deleted session, written in the same transaction that removes its
-- records, at day, CLI, model, agent and flow grain. No run rows. The day is the daemon's
-- local calendar day when the runs started. A row is removed again when its session is
-- restored.
CREATE TABLE IF NOT EXISTS usage_kept (
    local_day TEXT NOT NULL,
    entity_kind TEXT NOT NULL CHECK (entity_kind IN ('session')),
    entity_id TEXT NOT NULL,
    entity_label TEXT NOT NULL,
    deleted_at_utc_ms INTEGER NOT NULL,
    folder_id TEXT NOT NULL DEFAULT '',
    trigger_id TEXT NOT NULL DEFAULT '',
    harness_id TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    agent_id TEXT NOT NULL DEFAULT '',
    flow_id TEXT NOT NULL DEFAULT '',
    runs INTEGER NOT NULL CHECK (runs >= 0),
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    cached_tokens INTEGER NOT NULL DEFAULT 0,
    -- Runs that reported no tokens, and the money as on the records (NULL costs left out and
    -- counted in the unpriced counts, never a 0).
    tokens_not_reported_runs INTEGER NOT NULL DEFAULT 0,
    billed_usd REAL NOT NULL DEFAULT 0,
    plan_api_equivalent_usd REAL NOT NULL DEFAULT 0,
    billed_priced_runs INTEGER NOT NULL DEFAULT 0,
    billed_unpriced_runs INTEGER NOT NULL DEFAULT 0,
    plan_priced_runs INTEGER NOT NULL DEFAULT 0,
    plan_unpriced_runs INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (local_day, entity_kind, entity_id, folder_id, trigger_id, harness_id, model, agent_id, flow_id)
);
CREATE INDEX IF NOT EXISTS idx_usage_kept_entity ON usage_kept(entity_kind, entity_id);
