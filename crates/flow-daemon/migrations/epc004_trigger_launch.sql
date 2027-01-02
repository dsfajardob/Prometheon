-- Rebuilds trigger_runs (SQLite cannot change a CHECK in place): a run keeps the rendered launch
-- of the session it will start (`launch_json`), so a firing waiting for an earlier session
-- survives a restart, and an outcome may be 'missed' (schedule starts a sleep or a stopped app
-- passed by). Applied once, when the column is absent.
CREATE TABLE trigger_runs_v2 (
    trigger_id TEXT NOT NULL REFERENCES triggers(id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('started', 'queued', 'skipped_overlap',
        'blocked_ceiling', 'blocked_preflight', 'failed', 'missed')),
    session_id TEXT,
    detail TEXT,
    fired_at_utc_ms INTEGER NOT NULL,
    launch_json TEXT,
    UNIQUE (trigger_id, idempotency_key)
);
INSERT INTO trigger_runs_v2 (trigger_id, idempotency_key, outcome, session_id, detail,
    fired_at_utc_ms)
    SELECT trigger_id, idempotency_key, outcome, session_id, detail, fired_at_utc_ms
    FROM trigger_runs;
DROP TABLE trigger_runs;
ALTER TABLE trigger_runs_v2 RENAME TO trigger_runs;
CREATE INDEX IF NOT EXISTS idx_trigger_runs_fired ON trigger_runs(trigger_id, fired_at_utc_ms DESC);
