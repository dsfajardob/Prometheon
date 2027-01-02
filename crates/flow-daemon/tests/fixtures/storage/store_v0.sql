-- A workspace store.db written before its schema was versioned (user_version 0): the first
-- runs and node_runs tables, keyed by (run_id, node_id), and no events table.
CREATE TABLE runs (
    id TEXT PRIMARY KEY,
    flow_id TEXT NOT NULL,
    flow_snapshot_json TEXT NOT NULL,
    status TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL,
    finished_at_ms INTEGER,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    error TEXT
);
CREATE TABLE node_runs (
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    status TEXT NOT NULL,
    iteration INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    quota_json TEXT NOT NULL,
    break_reason_json TEXT,
    outputs_json TEXT NOT NULL,
    log_asset_json TEXT,
    error TEXT,
    PRIMARY KEY (run_id, node_id)
);
INSERT INTO runs VALUES ('run_old', 'flow_old', '{}', 'Succeeded', 100, 200, 50, 25, NULL);
INSERT INTO node_runs VALUES ('run_old', 'worker', 'Succeeded', 1, 50, 25, '"Healthy"', NULL,
    '{"out":{"Text":"kept"}}', NULL, NULL);
