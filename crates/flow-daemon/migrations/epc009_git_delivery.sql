-- Deliveries of a session's work into the user's target branches (DeliveryRecord): one row per
-- delivery and folder, with what is needed to take it back. Kept in the workspace store only, and
-- the commits themselves stay in the workspace's own Git repository.
CREATE TABLE IF NOT EXISTS deliveries (
    delivery_id TEXT PRIMARY KEY,
    session_id TEXT,
    folder_id TEXT,
    delivered_at_utc_ms INTEGER NOT NULL,
    record_json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_deliveries_session ON deliveries(session_id, delivered_at_utc_ms)
