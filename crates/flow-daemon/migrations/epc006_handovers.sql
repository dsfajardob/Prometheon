-- EPC-006 / FTR-HANDOVER (step 48, the number is settled at the merge): team handovers
-- (HANDOVER-03). What one child session handed the flow step of its parent that started it,
-- written once when the child ends (HandoverRecord). One row per child session: a restart is a
-- new child and each loop pass of the step starts its own, so the step's work has many rows.
--   parent_round, parent_iteration  the round and loop pass of the step, as its run key counts
--   values_json        the values the child's flow returned, by name
--   deliveries_json    the branches that hold its commits, one per Git folder
--   assets_json        its assets, put in sessions/<top>/handover/<child>/
--   deterministic_note the note the app writes, secrets masked, never changed later
--   note_text          the note an agent wrote as prose, and note_attribution_json who wrote it
-- No foreign key: the daemon deletes a tree together.
CREATE TABLE IF NOT EXISTS handovers (
    child_session_id TEXT PRIMARY KEY NOT NULL,
    parent_session_id TEXT NOT NULL,
    top_session_id TEXT NOT NULL,
    parent_node_id TEXT NOT NULL,
    parent_round INTEGER NOT NULL,
    parent_iteration INTEGER NOT NULL,
    attempt INTEGER NOT NULL,
    flow_id TEXT NOT NULL,
    status TEXT NOT NULL,
    reason TEXT,
    values_json TEXT NOT NULL,
    deliveries_json TEXT NOT NULL,
    assets_json TEXT NOT NULL,
    deterministic_note TEXT NOT NULL,
    open_items_json TEXT NOT NULL,
    note_text TEXT,
    note_attribution_json TEXT,
    created_at_utc_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_handovers_parent_step
    ON handovers(parent_session_id, parent_round, parent_node_id, parent_iteration);
