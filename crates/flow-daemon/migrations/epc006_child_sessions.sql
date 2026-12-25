-- EPC-006 / FTR-NESTED (step 47, the number is settled at the merge): child sessions (NESTED-01B).
-- A session started by a flow step of another session keeps its link in session_json
-- (Session.child_of). These columns repeat the link, so the store finds a tree, and the one
-- child of a flow step's work, without reading JSON. All NULL on a top session:
--   parent_session_id  the session whose flow step started this one
--   top_session_id     the session at the top of the tree
--   parent_run_key     the text of the flow step's RunKey
--   parent_attempt     1 at first, one more each time the step starts it again
--   depth              1 below the top session, at most 3
--   session_path_json  the sessions above this one as a JSON array, the top first
-- No foreign key: the daemon deletes a tree together. Which flow runs which is read from the
-- definition files, never stored here.
ALTER TABLE sessions ADD COLUMN parent_session_id TEXT;
ALTER TABLE sessions ADD COLUMN top_session_id TEXT;
ALTER TABLE sessions ADD COLUMN parent_run_key TEXT;
ALTER TABLE sessions ADD COLUMN parent_attempt INTEGER;
ALTER TABLE sessions ADD COLUMN depth INTEGER;
ALTER TABLE sessions ADD COLUMN session_path_json TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS idx_sessions_parent_run_key
    ON sessions(parent_session_id, parent_run_key, parent_attempt)
    WHERE parent_session_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_sessions_top_session ON sessions(top_session_id);
