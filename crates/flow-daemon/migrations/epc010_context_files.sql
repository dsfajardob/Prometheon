-- A project's context files (EPC-010 FTR-FILES). The store is one project's, so a file names
-- no project and stays with the folder when the project leaves the list (HC8). The bytes are
-- in .prometheon/documents/context/, the text read from them is kept here.
CREATE TABLE IF NOT EXISTS context_files (
    id TEXT PRIMARY KEY,
    -- One name per project in any case: the project folder may be on a case-insensitive disk.
    filename TEXT NOT NULL UNIQUE COLLATE NOCASE,
    file_type TEXT NOT NULL,
    source_json TEXT NOT NULL,
    blake3 TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    text_size INTEGER NOT NULL,
    extraction_error TEXT,
    pinned INTEGER NOT NULL DEFAULT 0,
    indexed_at_utc_ms INTEGER,
    created_at_utc_ms INTEGER NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL,
    -- Last, and read only by open_context and the prompt: list reads never load it.
    text_body TEXT NOT NULL
)
