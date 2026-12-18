-- The CLI (harness id) that a Builder chat's `cli_conversation_id` belongs to. A turn answered
-- by another CLI starts a new conversation rather than resuming an id of a different CLI.
ALTER TABLE builder_chats ADD COLUMN cli_conversation_harness_id TEXT
