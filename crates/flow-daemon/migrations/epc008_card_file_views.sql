-- The files of a card's diff that the user marked viewed (EPC-008 FTR-DIFF), one row per card,
-- linked folder and path (the same path can exist in two folders). `patch_hash` is the BLAKE3 of the patch the user saw: a mark holds only while the
-- file's patch still has that hash. A card's current state stays in its session record: this
-- table only remembers marks, and nothing decides a card's next step from it.
CREATE TABLE IF NOT EXISTS card_file_views (
    session_id TEXT NOT NULL,
    card_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    path TEXT NOT NULL,
    patch_hash TEXT NOT NULL,
    viewed_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (card_id, folder_id, path)
);
-- Deleting a session deletes its marks: `DELETE FROM card_file_views WHERE session_id = ?1`.
CREATE INDEX IF NOT EXISTS idx_card_file_views_session ON card_file_views (session_id);
