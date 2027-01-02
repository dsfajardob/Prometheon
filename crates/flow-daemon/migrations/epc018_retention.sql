-- EPC-018 FTR-RETENTION (workspace step 65): archive and soft-delete marks. An archived
-- session or project leaves the everyday lists, a deleted session waits 7 days in Recently
-- Deleted before it is purged. The marks are the record: the session JSON does not hold them.
ALTER TABLE sessions ADD COLUMN archived_at_utc_ms INTEGER;
ALTER TABLE sessions ADD COLUMN deleted_at_utc_ms INTEGER;
ALTER TABLE workspace_project ADD COLUMN archived_at_utc_ms INTEGER
