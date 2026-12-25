-- Project dashboard (EPC-012 FTR-PROJECTDASH): the tiles a person placed on a project's
-- Dashboard, and one number per finished session and measure, kept even after a pin is removed.
CREATE TABLE IF NOT EXISTS project_tiles (
    id TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    title TEXT NOT NULL,
    source_json TEXT NOT NULL,
    mode TEXT NOT NULL,
    position INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_project_tiles_project ON project_tiles(project_id, position);

CREATE TABLE IF NOT EXISTS session_measures (
    session_id TEXT NOT NULL,
    name TEXT NOT NULL,
    from_pin INTEGER NOT NULL DEFAULT 0,
    value_kind TEXT NOT NULL,
    unit TEXT,
    flow_id TEXT,
    flow_version_id TEXT,
    trigger_id TEXT,
    value REAL NOT NULL,
    ended_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, from_pin, name)
);
CREATE INDEX IF NOT EXISTS idx_session_measures_ended ON session_measures(ended_at_utc_ms);
