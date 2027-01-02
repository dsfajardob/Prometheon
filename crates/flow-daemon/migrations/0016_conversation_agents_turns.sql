ALTER TABLE conversations ADD COLUMN from_agent_id TEXT;
ALTER TABLE conversations ADD COLUMN to_agent_id TEXT;
ALTER TABLE agent_messages ADD COLUMN turn_id TEXT;
ALTER TABLE agent_messages ADD COLUMN card_id TEXT;
