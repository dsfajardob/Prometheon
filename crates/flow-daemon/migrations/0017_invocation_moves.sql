ALTER TABLE invocations ADD COLUMN meant_harness_id TEXT;
ALTER TABLE invocations ADD COLUMN meant_model TEXT;
ALTER TABLE invocations ADD COLUMN moved_reason TEXT;
ALTER TABLE invocations ADD COLUMN cut_patch_artifact_id TEXT;
ALTER TABLE invocations ADD COLUMN stuck_json TEXT;
