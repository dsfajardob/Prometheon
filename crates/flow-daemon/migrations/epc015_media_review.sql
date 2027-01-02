-- EPC-015 media review comments and pending candidate swaps, in the workspace store only (HC8)
ALTER TABLE review_comments ADD COLUMN asset_id TEXT;
ALTER TABLE review_comments ADD COLUMN media_anchor_json TEXT;
CREATE INDEX IF NOT EXISTS idx_review_comments_asset_id
    ON review_comments (session_id, asset_id)
    WHERE asset_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS pending_candidate_swaps (
    comment_id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    card_id TEXT NOT NULL,
    asset_id TEXT NOT NULL,
    try_id TEXT NOT NULL,
    candidate_index INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    applied_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_pending_candidate_swaps_card
    ON pending_candidate_swaps (session_id, card_id, applied_at_ms);
