CREATE TABLE IF NOT EXISTS limit_events (
    id TEXT PRIMARY KEY NOT NULL,
    harness_id TEXT NOT NULL,
    why TEXT NOT NULL,
    reset_at_utc_ms INTEGER,
    next_try_at_utc_ms INTEGER NOT NULL,
    tries INTEGER NOT NULL DEFAULT 0 CHECK (tries >= 0),
    active INTEGER NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_limit_events_active
    ON limit_events(active, next_try_at_utc_ms);

CREATE INDEX IF NOT EXISTS idx_limit_events_harness
    ON limit_events(harness_id, active)
