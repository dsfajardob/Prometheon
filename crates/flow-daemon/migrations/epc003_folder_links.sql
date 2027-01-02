ALTER TABLE project_linked_folders ADD COLUMN default_target_branch TEXT;
ALTER TABLE project_linked_folders ADD COLUMN check_command TEXT;
ALTER TABLE project_linked_folders ADD COLUMN hooks_enabled INTEGER;
ALTER TABLE project_linked_folders ADD COLUMN allow_submodule_commits INTEGER;
ALTER TABLE project_linked_folders ADD COLUMN ignored_files_to_copy_json TEXT;

CREATE TABLE IF NOT EXISTS session_folders (
    session_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    target_branch TEXT,
    session_branch TEXT,
    PRIMARY KEY (session_id, folder_id)
);
