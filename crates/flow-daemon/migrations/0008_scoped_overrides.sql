CREATE TABLE IF NOT EXISTS project_agent_overrides (
    scope_key TEXT PRIMARY KEY,
    agent_id TEXT,
    override_json TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_agent_overrides_agent_id
    ON project_agent_overrides(agent_id);
