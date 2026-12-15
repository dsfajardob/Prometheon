CREATE TABLE IF NOT EXISTS workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    root_path TEXT NOT NULL UNIQUE,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_profiles (
    id TEXT PRIMARY KEY,
    project_id TEXT,
    name TEXT NOT NULL,
    name_lower TEXT GENERATED ALWAYS AS (LOWER(name)) STORED,
    role TEXT NOT NULL,
    avatar_cas_hash TEXT,
    runtime_json TEXT NOT NULL,
    output_contract_json TEXT NOT NULL,
    budgets_json TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_agents_global_name
    ON agent_profiles(name_lower)
    WHERE project_id IS NULL;
