-- EPC-015 asset work, in the workspace store only (HC8). A try is open while taken_json is NULL.
-- The unique key numbers the tries of one run, node and asset name and is their lookup index.
CREATE TABLE IF NOT EXISTS asset_tries (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT,
    turn_id TEXT,
    card_id TEXT,
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    invocation_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    name TEXT NOT NULL,
    try_number INTEGER NOT NULL,
    source_json TEXT NOT NULL,
    taken_json TEXT,
    started_at_utc_ms INTEGER NOT NULL,
    UNIQUE (run_id, node_id, name, try_number)
);
CREATE INDEX IF NOT EXISTS idx_asset_tries_session_name ON asset_tries(session_id, name);
-- A picture the person makes. scope_key is the card's id, or the turn's id without a card
-- (a NULL would not be held unique).
CREATE TABLE IF NOT EXISTS picture_requests (
    id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    card_id TEXT,
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    invocation_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    try_id TEXT NOT NULL,
    name TEXT NOT NULL,
    scope_key TEXT NOT NULL,
    request_json TEXT NOT NULL,
    asked_at_utc_ms INTEGER NOT NULL,
    state TEXT NOT NULL,
    fulfilment_json TEXT,
    UNIQUE (session_id, scope_key, node_id, name)
);
CREATE INDEX IF NOT EXISTS idx_picture_requests_session_state
    ON picture_requests(session_id, state);
