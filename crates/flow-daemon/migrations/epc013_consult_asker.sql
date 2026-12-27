-- EPC-013 FTR-USAGE (step 66): the agent that asked, on a consult's own usage record. "Who
-- asked whom" read it from the asker's record, which exists only once the asker has finished,
-- so the consults of a running or killed asker were missing. NULL on a record from before this
-- step (read through the asker's record, as before) and on every record that is no consult.
ALTER TABLE usage_records ADD COLUMN asker_agent_id TEXT
