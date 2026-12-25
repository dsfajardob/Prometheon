-- EPC-011 FTR-SEARCH (step 50 on lane-b): the search index, its triggers live in search_db.rs.
-- One row per thing a search finds, `target_json` holds the ids that open it.
CREATE TABLE IF NOT EXISTS search_docs (
    rowid INTEGER PRIMARY KEY,
    kind TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    session_id TEXT,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    location TEXT NOT NULL,
    target_json TEXT NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_search_docs_session ON search_docs(session_id);
CREATE INDEX IF NOT EXISTS idx_search_docs_entity ON search_docs(kind, entity_id);

CREATE VIRTUAL TABLE IF NOT EXISTS search_index USING fts5(
    title, body,
    content = 'search_docs', content_rowid = 'rowid',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS search_index_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    indexed_seq INTEGER NOT NULL DEFAULT 0,
    last_rebuilt_utc_ms INTEGER
);
INSERT OR IGNORE INTO search_index_meta (singleton, indexed_seq) VALUES (1, 0);
