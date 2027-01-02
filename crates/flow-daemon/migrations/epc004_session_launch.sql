ALTER TABLE sessions ADD COLUMN project_id TEXT;
ALTER TABLE sessions ADD COLUMN flow_id TEXT;
ALTER TABLE sessions ADD COLUMN launch_snapshot_json TEXT;
UPDATE sessions SET project_id = json_extract(session_json, '$.project_id') WHERE project_id IS NULL AND json_valid(session_json);
UPDATE sessions SET flow_id = json_extract(session_json, '$.flow_id') WHERE flow_id IS NULL AND json_valid(session_json);
CREATE INDEX IF NOT EXISTS idx_sessions_project_flow_created ON sessions(project_id, flow_id, created_at_utc_ms DESC);
