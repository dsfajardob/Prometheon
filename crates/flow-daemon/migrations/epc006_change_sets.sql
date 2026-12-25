-- EPC-006 / FTR-CHANGES (step 47, written as 40 on the feature branch): change sets (CHANGES-01).
-- One row per move of a session branch by a step without a card,
-- never updated. The record itself (ChangeSetRecord) is record_json, its masked diff a file
-- at WorkspacePaths::session_change_file. A head commit is recorded once per folder.
CREATE TABLE IF NOT EXISTS change_sets (
    id                 TEXT    PRIMARY KEY,
    session_id         TEXT    NOT NULL,
    turn_id            TEXT    NOT NULL,
    round              INTEGER NOT NULL,
    attempt            INTEGER NOT NULL,
    folder_id          TEXT    NOT NULL,
    head_sha           TEXT    NOT NULL,
    recorded_at_utc_ms INTEGER NOT NULL,
    record_json        TEXT    NOT NULL,
    UNIQUE (session_id, folder_id, head_sha)
);
CREATE INDEX IF NOT EXISTS idx_change_sets_turn
    ON change_sets (session_id, turn_id, round, recorded_at_utc_ms);
-- A review comment may belong to a step in a round instead of a card (its card_id is then '').
ALTER TABLE review_comments ADD COLUMN turn_id TEXT;
ALTER TABLE review_comments ADD COLUMN round INTEGER;
CREATE INDEX IF NOT EXISTS idx_review_comments_step
    ON review_comments (session_id, turn_id, round, state) WHERE turn_id IS NOT NULL;
