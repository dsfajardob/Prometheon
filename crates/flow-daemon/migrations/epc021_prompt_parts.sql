-- EPC-021 FTR-SEEN (step 64): the tokens each source put into an invocation's prompts.
-- One row per prompt part in the order of the invocation's prompt part records. The texts
-- stay in the invocation row (prompt_parts_json), so a row holds labels and counts only.
-- source is the part's source category and origin_item the item it came from (the plugin
-- for plugin sources). count_method is counted or estimated.
CREATE TABLE IF NOT EXISTS prompt_parts (
    invocation_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    run_id TEXT NOT NULL,
    node_id TEXT NOT NULL,
    session_id TEXT,
    project_id TEXT,
    agent_id TEXT NOT NULL,
    model TEXT,
    section TEXT NOT NULL,
    source TEXT NOT NULL,
    origin TEXT NOT NULL,
    origin_item TEXT,
    token_count INTEGER NOT NULL,
    count_method TEXT NOT NULL,
    tokenizer_id TEXT,
    char_count INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (invocation_id, ordinal)
);
CREATE INDEX IF NOT EXISTS idx_prompt_parts_run ON prompt_parts (run_id, node_id);
CREATE INDEX IF NOT EXISTS idx_prompt_parts_session ON prompt_parts (session_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_prompt_parts_agent ON prompt_parts (agent_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_prompt_parts_created ON prompt_parts (created_at_ms);
