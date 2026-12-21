-- EPC-012 / FTR-PINS: Workspace-scoped Round Dashboard persistence (HC8).
-- Stores pinned round points permanently, active session pins, and a 20-round rolling
-- window of unpinned KPIs strictly inside <workspace>/.prometheon/store.db.

CREATE TABLE IF NOT EXISTS dashboard_points (
    session_id TEXT NOT NULL,
    round INTEGER NOT NULL CHECK (round >= 1),
    pin_name TEXT NOT NULL,
    value_json TEXT NOT NULL,
    value_kind TEXT NOT NULL CHECK (value_kind IN ('number', 'list', 'text', 'boolean', 'json')),
    unit TEXT,
    flow_version_id TEXT,
    recorded_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, round, pin_name)
);

CREATE INDEX IF NOT EXISTS idx_dashboard_points_session_round
    ON dashboard_points(session_id, round, pin_name);

CREATE TABLE IF NOT EXISTS session_pins (
    session_id TEXT NOT NULL,
    pin_name TEXT NOT NULL,
    label TEXT,
    unit TEXT,
    is_default INTEGER NOT NULL DEFAULT 0,
    pinned_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, pin_name)
);

CREATE INDEX IF NOT EXISTS idx_session_pins_session
    ON session_pins(session_id, pinned_at_utc_ms, pin_name);

CREATE TABLE IF NOT EXISTS unpinned_kpis (
    session_id TEXT NOT NULL,
    round INTEGER NOT NULL CHECK (round >= 1),
    kpi_name TEXT NOT NULL,
    value_json TEXT NOT NULL,
    value_kind TEXT NOT NULL CHECK (value_kind IN ('number', 'list', 'text', 'boolean', 'json')),
    unit TEXT,
    flow_version_id TEXT,
    recorded_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (session_id, round, kpi_name)
);

CREATE INDEX IF NOT EXISTS idx_unpinned_kpis_session_round
    ON unpinned_kpis(session_id, round, kpi_name);
