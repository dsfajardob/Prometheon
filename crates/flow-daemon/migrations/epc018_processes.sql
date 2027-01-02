-- EPC-018 / FTR-ORPHANS: Workspace-scoped process registry for spawned work processes.
-- Stores OS process identity and ownership metadata only (never CLI args or env values, HC2).

CREATE TABLE IF NOT EXISTS processes (
    id TEXT PRIMARY KEY,
    daemon_pid INTEGER NOT NULL,
    executable TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('launching', 'running', 'exited', 'terminated_orphan', 'retired')),
    pid INTEGER,
    pgid INTEGER,
    run_id TEXT,
    session_id TEXT,
    registered_at_utc_ms INTEGER NOT NULL,
    finished_at_utc_ms INTEGER,
    resolution_note TEXT,
    record_json TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_processes_open_state ON processes(state, registered_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_processes_run_id ON processes(run_id) WHERE run_id IS NOT NULL;
