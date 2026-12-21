ALTER TABLE project_linked_folders ADD COLUMN junit_report_path TEXT;

CREATE TABLE IF NOT EXISTS test_runs (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    card_id TEXT,
    turn_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    iteration INTEGER NOT NULL,
    command TEXT NOT NULL,
    runner_format TEXT,
    exit_code INTEGER,
    passed INTEGER NOT NULL,
    parsed INTEGER NOT NULL,
    total_count INTEGER NOT NULL,
    passed_count INTEGER NOT NULL,
    failed_count INTEGER NOT NULL,
    skipped_count INTEGER NOT NULL,
    fixed_count INTEGER,
    broken_count INTEGER,
    raw_output_hash TEXT,
    raw_output_preview TEXT NOT NULL,
    recorded_at_utc_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_test_runs_session_card_iter
    ON test_runs (session_id, card_id, folder_id, recorded_at_utc_ms DESC);
CREATE INDEX IF NOT EXISTS idx_test_runs_session_recorded
    ON test_runs (session_id, recorded_at_utc_ms DESC);

CREATE TABLE IF NOT EXISTS test_results (
    test_run_id TEXT NOT NULL,
    ord INTEGER NOT NULL,
    test_name TEXT NOT NULL,
    state TEXT NOT NULL,
    duration_ms INTEGER,
    message TEXT,
    PRIMARY KEY (test_run_id, ord)
);
CREATE INDEX IF NOT EXISTS idx_test_results_run
    ON test_results (test_run_id, ord ASC);
