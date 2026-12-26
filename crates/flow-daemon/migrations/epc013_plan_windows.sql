-- EPC-013 FTR-METER (step 62, provisional): the plan windows the CLIs of this workspace's runs printed.
-- Workspace records (HC8): the Plans page sums them over the known workspaces.
-- Only what a CLI printed is kept, never a probe or a guess.

-- The latest reading of each window of each CLI.
CREATE TABLE IF NOT EXISTS plan_windows (
    harness_id TEXT NOT NULL,
    window_key TEXT NOT NULL,
    label TEXT NOT NULL,
    used_percent REAL CHECK (used_percent IS NULL OR (used_percent >= 0 AND used_percent <= 100)),
    resets_at_utc_ms INTEGER,
    read_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (harness_id, window_key)
);

-- Every reading, kept 60 days (pruned by read time).
CREATE TABLE IF NOT EXISTS plan_readings (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    harness_id TEXT NOT NULL,
    window_key TEXT NOT NULL,
    label TEXT NOT NULL,
    used_percent REAL CHECK (used_percent IS NULL OR (used_percent >= 0 AND used_percent <= 100)),
    resets_at_utc_ms INTEGER,
    read_at_utc_ms INTEGER NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('stream', 'post_run', 'limit_hit')),
    invocation_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_plan_readings_read_at ON plan_readings (read_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_plan_readings_window ON plan_readings (harness_id, window_key, read_at_utc_ms);

-- The limits a CLI reported hitting.
CREATE TABLE IF NOT EXISTS provider_limit_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    harness_id TEXT NOT NULL,
    window_key TEXT,
    message TEXT,
    resets_at_utc_ms INTEGER,
    hit_at_utc_ms INTEGER NOT NULL,
    invocation_id TEXT,
    session_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_provider_limit_events_hit_at ON provider_limit_events (hit_at_utc_ms);
