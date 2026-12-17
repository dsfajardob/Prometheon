-- The authoritative state of each gate (OpenGate). version starts at 1 and grows by one on
-- every change; a decision sent against an older version is refused.
CREATE TABLE IF NOT EXISTS session_gates (
    gate_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    is_open INTEGER NOT NULL DEFAULT 1 CHECK (is_open IN (0, 1)),
    turn_id TEXT,
    card_id TEXT,
    node_id TEXT,
    gate_json TEXT NOT NULL,
    updated_at_utc_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_session_gates_session ON session_gates(session_id, is_open);

-- Every decision on a gate (GateDecisionRecord). Rows are never changed or deleted.
CREATE TABLE IF NOT EXISTS session_gate_decisions (
    gate_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    decision_json TEXT NOT NULL,
    decided_at_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (gate_id, version)
);
CREATE TRIGGER IF NOT EXISTS session_gate_decisions_no_update
BEFORE UPDATE ON session_gate_decisions
BEGIN
    SELECT RAISE(ABORT, 'session_gate_decisions is append-only');
END;
CREATE TRIGGER IF NOT EXISTS session_gate_decisions_no_delete
BEFORE DELETE ON session_gate_decisions
BEGIN
    SELECT RAISE(ABORT, 'session_gate_decisions is append-only');
END;
