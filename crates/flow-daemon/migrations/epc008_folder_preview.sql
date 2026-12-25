ALTER TABLE project_linked_folders ADD COLUMN preview_command TEXT;
ALTER TABLE project_linked_folders ADD COLUMN preview_path TEXT;
ALTER TABLE project_linked_folders ADD COLUMN proposed_preview_command TEXT;
ALTER TABLE project_linked_folders ADD COLUMN preview_command_read_at_utc_ms INTEGER;
ALTER TABLE project_linked_folders ADD COLUMN preview_first_start_warned_at_utc_ms INTEGER;
