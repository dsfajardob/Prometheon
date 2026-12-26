-- EPC-015 asset collection, in the workspace store only (HC8). A linked folder's own asset rules
-- as FolderAssetRules JSON, NULL for the defaults.
ALTER TABLE project_linked_folders ADD COLUMN asset_rules_json TEXT;
-- One row per kept content of one path. Rows are added, never changed. place_key is the linked
-- folder, else the session, else the run. path_key is relative_path in lower case, so two paths
-- that differ only by case share one line of versions. scene_json is the SceneManifest of a
-- scene, try_id the try of a file a tool made.
CREATE TABLE IF NOT EXISTS asset_catalog (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT,
    turn_id TEXT,
    card_id TEXT,
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    iteration INTEGER NOT NULL,
    invocation_id TEXT,
    agent_id TEXT,
    folder_id TEXT,
    place_key TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    path_key TEXT NOT NULL,
    blake3_hash TEXT NOT NULL,
    kind TEXT NOT NULL,
    mime TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    filename TEXT NOT NULL,
    measures_json TEXT,
    scene_json TEXT,
    description TEXT,
    try_id TEXT,
    version INTEGER NOT NULL,
    in_lfs INTEGER NOT NULL DEFAULT 0,
    collected_at_utc_ms INTEGER NOT NULL,
    UNIQUE (place_key, path_key, version)
);
CREATE INDEX IF NOT EXISTS idx_asset_catalog_session
    ON asset_catalog(session_id, collected_at_utc_ms);
CREATE INDEX IF NOT EXISTS idx_asset_catalog_run ON asset_catalog(run_id, node_id);
