-- Indexes for Needs you and What happened reads (EPC-011 FTR-ATTENTION, step 41).
CREATE INDEX IF NOT EXISTS idx_events_kind_seq ON events(kind, seq);
CREATE INDEX IF NOT EXISTS idx_sessions_waiting_updated
    ON sessions(updated_at_utc_ms DESC, id)
    WHERE status NOT IN ('Completed', 'Stopped', 'StoppedAtLimit', 'Cancelled');
CREATE INDEX IF NOT EXISTS idx_session_gates_open ON session_gates(is_open) WHERE is_open = 1;
CREATE INDEX IF NOT EXISTS idx_trigger_runs_outcome_fired
    ON trigger_runs(trigger_id, outcome, fired_at_utc_ms);
