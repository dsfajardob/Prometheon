ALTER TABLE project_spec_versions ADD COLUMN documents_json TEXT;
ALTER TABLE sessions ADD COLUMN spec_id TEXT;
ALTER TABLE sessions ADD COLUMN spec_version INTEGER;
CREATE INDEX IF NOT EXISTS idx_sessions_spec_id ON sessions(spec_id);
