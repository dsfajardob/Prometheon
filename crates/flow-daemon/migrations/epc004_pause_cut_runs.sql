-- CLI runs ended before they finished (CutRunRecord), kept so the work can resume: the CLI
-- conversation to continue and the patch of the run's uncommitted changes.
CREATE TABLE IF NOT EXISTS cut_runs (
    session_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    attempt INTEGER NOT NULL CHECK (attempt >= 1),
    cli_session_id TEXT,
    patch_asset_hash TEXT,
    cut_reason TEXT NOT NULL,
    cut_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, node_id, attempt)
);
CREATE INDEX IF NOT EXISTS idx_cut_runs_session ON cut_runs(session_id)
