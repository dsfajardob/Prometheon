-- Where the cleaning of the texts a workspace stored before masking stands (EPC-018 FTR-MASKING,
-- MASKING-07), in one row. `state` goes files, rows, finish, done. In `rows` the table being
-- masked and the last rowid done are kept, so a daemon stopped in the middle goes on where it
-- stopped. The counts add up across resumes and are what the one event gives.
CREATE TABLE IF NOT EXISTS old_text_scrub (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    state TEXT NOT NULL,
    cursor_table TEXT,
    cursor_rowid INTEGER NOT NULL DEFAULT 0,
    records_changed INTEGER NOT NULL DEFAULT 0,
    logs_changed INTEGER NOT NULL DEFAULT 0,
    logs_removed INTEGER NOT NULL DEFAULT 0,
    blobs_removed INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO old_text_scrub (id, state) VALUES (1, 'files')
