-- An app state.db written before the app index was versioned (user_version 0): no content_hash,
-- library_item_id or loop_guard_json columns and no app_holds table.
CREATE TABLE flows (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    graph_json TEXT NOT NULL,
    node_count INTEGER NOT NULL,
    edge_count INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE TABLE workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    root_path TEXT NOT NULL UNIQUE,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);
CREATE TABLE agent_profiles (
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
INSERT INTO flows VALUES ('flow_old', 'Old flow', 'kept', '{}', 0, 0, 100);
INSERT INTO workspaces VALUES ('ws_old', 'Old', '/tmp/old-workspace', 100, 100);
