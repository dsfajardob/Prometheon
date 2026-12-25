-- EPC-011 FTR-SEARCH (workspace step 50 on lane-b, renumbered at the first dev sync after
-- epic 006): the search index of this workspace. Rebuilt from the store's own rows alone
-- (HC8). Its triggers are installed by search_db.rs: a trigger body holds semicolons, which
-- this file's statement split cannot carry.

-- One row per thing a search finds: a session, a turn, a card, a session's summary, a chat
-- message, a specification. `target_json` holds the ids that open it.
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

-- The words of search_docs, kept in step by its triggers.
CREATE VIRTUAL TABLE IF NOT EXISTS search_index USING fts5(
    title, body,
    content = 'search_docs', content_rowid = 'rowid',
    tokenize = 'unicode61 remove_diacritics 2'
);

-- The last stored event the index has taken in, and the last whole rebuild.
CREATE TABLE IF NOT EXISTS search_index_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    indexed_seq INTEGER NOT NULL DEFAULT 0,
    last_rebuilt_utc_ms INTEGER
);
