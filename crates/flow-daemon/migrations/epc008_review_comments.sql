-- Line-anchored inline diff review comments on a card (EPC-008 FTR-COMMENT).
-- Held as Draft until the card is sent back, then promoted to Open, and Resolved once addressed.
-- Lives only in the workspace store (`store.db`), never in the app's `state.db`.
CREATE TABLE IF NOT EXISTS review_comments (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    card_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    commit_sha TEXT NOT NULL,
    path TEXT NOT NULL,
    side TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    line_text TEXT NOT NULL,
    body TEXT NOT NULL,
    state TEXT NOT NULL,
    developer_answer TEXT,
    anchor_status TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_review_comments_session_card_state
    ON review_comments (session_id, card_id, state);
