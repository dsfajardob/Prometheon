CREATE TABLE IF NOT EXISTS workspace_project (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    description TEXT NOT NULL,
    asset_output_subdir TEXT NOT NULL,
    core_instruction TEXT NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS project_linked_folders (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL,
    label TEXT NOT NULL,
    is_primary_output INTEGER NOT NULL,
    access TEXT NOT NULL,
    git_branch TEXT,
    description TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS project_specs (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    current_version INTEGER NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS project_spec_versions (
    id TEXT PRIMARY KEY,
    spec_id TEXT NOT NULL REFERENCES project_specs(id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    markdown_body TEXT NOT NULL,
    author_label TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    UNIQUE(spec_id, version)
);

CREATE TABLE IF NOT EXISTS agent_profiles (
    id TEXT PRIMARY KEY,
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

CREATE UNIQUE INDEX IF NOT EXISTS idx_agents_workspace_name
    ON agent_profiles(name_lower);

CREATE TABLE IF NOT EXISTS agent_ui_metadata (
    agent_id TEXT PRIMARY KEY REFERENCES agent_profiles(id) ON DELETE CASCADE,
    ui_meta_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS project_flow_bindings (
    flow_template_id TEXT PRIMARY KEY,
    slot_assignments_json TEXT NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    status TEXT NOT NULL,
    session_json TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_sessions_updated_at
    ON sessions(updated_at_utc_ms DESC);

CREATE TABLE IF NOT EXISTS runs (
    id TEXT PRIMARY KEY,
    flow_id TEXT NOT NULL,
    flow_snapshot_json TEXT NOT NULL,
    status TEXT NOT NULL,
    started_at_ms INTEGER NOT NULL,
    finished_at_ms INTEGER,
    input_tokens INTEGER NOT NULL DEFAULT 0,
    output_tokens INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    result_branches_json TEXT
);

CREATE INDEX IF NOT EXISTS idx_runs_flow_id ON runs (flow_id);

CREATE TABLE IF NOT EXISTS node_runs (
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
    PRIMARY KEY (run_id, node_id, iteration)
);

CREATE TABLE IF NOT EXISTS assets (
    hash TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    mime TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    filename TEXT NOT NULL,
    producer_node TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    ts_utc_ms INTEGER NOT NULL,
    session_id TEXT,
    run_id TEXT,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_run_id
    ON events(run_id, seq);

CREATE INDEX IF NOT EXISTS idx_events_session_id
    ON events(session_id, seq);
