-- EPC-018 / FTR-ENVIRONMENT: which of the user's environment variables an invocation's CLI was
-- given and which were held back, by name only (JSON of EnvAuditSummary, never a value). NULL
-- for an invocation recorded before the column existed.
ALTER TABLE invocations ADD COLUMN env_audit_json TEXT
