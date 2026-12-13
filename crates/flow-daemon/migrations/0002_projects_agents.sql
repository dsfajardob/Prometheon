CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    root_path TEXT NOT NULL UNIQUE,
    asset_output_subdir TEXT NOT NULL,
    core_instruction TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS project_linked_folders (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path TEXT NOT NULL,
    label TEXT NOT NULL,
    is_primary_output INTEGER NOT NULL,
    access TEXT NOT NULL,
    git_branch TEXT,
    description TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_linked_folders_project_id
    ON project_linked_folders(project_id);

CREATE TABLE IF NOT EXISTS project_specs (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    status TEXT NOT NULL,
    current_version INTEGER NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_project_specs_project_id
    ON project_specs(project_id);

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
    project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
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

CREATE UNIQUE INDEX IF NOT EXISTS idx_agents_project_name
    ON agent_profiles(project_id, name_lower)
    WHERE project_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS project_flow_bindings (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    flow_template_id TEXT NOT NULL,
    slot_assignments_json TEXT NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (project_id, flow_template_id)
);
