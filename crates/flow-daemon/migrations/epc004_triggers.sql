-- Triggers of the projects in this workspace (TriggerConfig) and every firing of them
-- (TriggerRunRecord). A firing is kept once per trigger and idempotency key, so the same
-- schedule slot, file or call never starts two sessions, also across restarts. No credential is
-- ever stored here: there are local triggers only.
CREATE TABLE IF NOT EXISTS triggers (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    name TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
    kind TEXT NOT NULL CHECK (kind IN ('schedule', 'file_watch', 'local_call')),
    daily_ceiling INTEGER NOT NULL CHECK (daily_ceiling >= 1),
    config_json TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_triggers_project ON triggers(project_id);
CREATE TABLE IF NOT EXISTS trigger_runs (
    trigger_id TEXT NOT NULL REFERENCES triggers(id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('started', 'queued', 'skipped_overlap',
        'blocked_ceiling', 'blocked_preflight', 'failed')),
    session_id TEXT,
    detail TEXT,
    fired_at_utc_ms INTEGER NOT NULL,
    UNIQUE (trigger_id, idempotency_key)
);
CREATE INDEX IF NOT EXISTS idx_trigger_runs_fired ON trigger_runs(trigger_id, fired_at_utc_ms DESC);
