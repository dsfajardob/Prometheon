-- EPC-006 / FTR-ROUND (step 45, written as 39 on the epic branch): repeating rounds (ROUND-01).
-- One row per round of a session, kept after the round's events,
-- logs and output files are removed. The row is the round's own record:
--   ending        how the round ended (RoundEnding, snake case), NULL while it runs
--   reason        the sentence of the rule or the stop that ended it
--   summary_json  the one line kept for a round whose details were removed (RoundSummary),
--                 NULL while the round keeps its details
CREATE TABLE IF NOT EXISTS session_rounds (
    session_id        TEXT    NOT NULL,
    number            INTEGER NOT NULL,
    started_at_utc_ms INTEGER NOT NULL,
    ended_at_utc_ms   INTEGER,
    ending            TEXT,
    reason            TEXT,
    input_tokens      INTEGER NOT NULL DEFAULT 0,
    output_tokens     INTEGER NOT NULL DEFAULT 0,
    summary_json      TEXT,
    PRIMARY KEY (session_id, number)
);
