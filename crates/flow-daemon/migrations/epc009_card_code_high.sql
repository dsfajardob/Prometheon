-- The highest `C-<n>` card code a session ever issued: a deleted card's code is never issued
-- again, so a new card never gets the branch a deleted one left (`card_branch_name`).
ALTER TABLE sessions ADD COLUMN card_code_high INTEGER NOT NULL DEFAULT 0;
UPDATE sessions SET card_code_high = MAX(card_code_high, COALESCE((SELECT MAX(CAST(substr(json_extract(c.value, '$.code'), 3) AS INTEGER)) FROM json_each(sessions.session_json, '$.cards') AS c WHERE json_extract(c.value, '$.code') GLOB 'C-[0-9]*' AND NOT substr(json_extract(c.value, '$.code'), 3) GLOB '*[^0-9]*'), 0)) WHERE json_valid(session_json)
