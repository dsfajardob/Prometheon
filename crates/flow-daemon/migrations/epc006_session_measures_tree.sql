-- EPC-006 epic close (step 53): the top session of the tree a session ran inside, kept with
-- each number of it (NULL for a top session). A dashboard counts top sessions only and adds the
-- tokens, time and cost of the sessions inside into the totals. Written when the session
-- finishes, so it holds after its tree is deleted.
ALTER TABLE session_measures ADD COLUMN top_session_id TEXT
