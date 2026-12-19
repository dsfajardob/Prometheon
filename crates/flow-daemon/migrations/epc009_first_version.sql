-- When the first Done card of a top-level session reached a target branch: written once, only
-- while still NULL, and never changed after (`WorkspaceDb::set_first_version`).
ALTER TABLE sessions ADD COLUMN first_version_at_utc_ms INTEGER
