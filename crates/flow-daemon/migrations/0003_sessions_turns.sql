CREATE TABLE IF NOT EXISTS agent_ui_metadata (
    agent_id TEXT PRIMARY KEY REFERENCES agent_profiles(id) ON DELETE CASCADE,
    ui_meta_json TEXT NOT NULL
);
