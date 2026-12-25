-- EPC-015 art direction, in the workspace store only (HC8). One row per workspace holds the
-- project's ArtDirection JSON, its monotonic revision starting at 1 and its last update time.
CREATE TABLE IF NOT EXISTS art_direction (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    body_json TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 1),
    updated_at_utc_ms INTEGER NOT NULL
);
