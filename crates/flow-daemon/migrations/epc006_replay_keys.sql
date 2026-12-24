-- EPC-006 / FTR-KEYS (step 44, written as 38 on the epic branch): replay safety (KEYS-01).
-- The recorded output of a node stays where it is, in
-- node_runs.outputs_json. These two columns say which work the row did and what it was handed,
-- so a later run that asks for the same work with the same handoff takes the output again:
--   run_key       the text of the node's RunKey, NULL for a node outside a session's unit
--   handoff_hash  BLAKE3 of what the node was handed, NULL when run_key is
ALTER TABLE node_runs ADD COLUMN run_key TEXT;
ALTER TABLE node_runs ADD COLUMN handoff_hash TEXT;

CREATE INDEX IF NOT EXISTS idx_node_runs_run_key
    ON node_runs(run_key, handoff_hash) WHERE run_key IS NOT NULL;
