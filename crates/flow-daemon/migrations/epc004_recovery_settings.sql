-- Sessions the app found stopped after a restart (RecoveryBannerSummary), kept until the user
-- continues or dismisses them: the pause reason, when they stopped, and whether their triggers
-- are held back meanwhile. The restart policy itself is an app setting (settings.json).
CREATE TABLE IF NOT EXISTS recovery_notices (
    session_id TEXT PRIMARY KEY,
    pause_reason_json TEXT NOT NULL,
    stopped_at_utc_ms INTEGER NOT NULL,
    triggers_suspended INTEGER NOT NULL DEFAULT 0 CHECK (triggers_suspended IN (0, 1)),
    resolved_at_utc_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_recovery_notices_open ON recovery_notices(resolved_at_utc_ms)
