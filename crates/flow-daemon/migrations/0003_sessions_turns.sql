CREATE TABLE IF NOT EXISTS agent_ui_metadata (
    agent_id TEXT PRIMARY KEY REFERENCES agent_profiles(id) ON DELETE CASCADE,
    ui_meta_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
    status TEXT NOT NULL,
    session_json TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sessions_project_id
    ON sessions(project_id);

CREATE INDEX IF NOT EXISTS idx_sessions_updated_at
    ON sessions(updated_at_utc_ms DESC);
