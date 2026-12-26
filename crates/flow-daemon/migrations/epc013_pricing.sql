-- EPC-013 FTR-PRICING: each usage record's cost, frozen when its run finishes (the trigger
-- `usage_records_cost_frozen`, installed with this step, refuses to change it once set). A
-- cost without a price or without reported tokens is NULL with its reason in cost_source,
-- never 0. What the user pays for each CLI's plan is app config (AppSettings.plan_prices).
ALTER TABLE usage_records ADD COLUMN cost_usd REAL;
ALTER TABLE usage_records ADD COLUMN cost_source TEXT CHECK (cost_source IN ('cli_reported', 'catalog', 'no_price', 'not_reported', 'local'));
ALTER TABLE usage_records ADD COLUMN price_date TEXT;
ALTER TABLE usage_records ADD COLUMN billing_class TEXT CHECK (billing_class IN ('plan', 'billed', 'local', 'unknown'));
ALTER TABLE usage_records ADD COLUMN used_library_tool INTEGER NOT NULL DEFAULT 0;
-- 1: cost_usd is a floor (an attempt of a run that moved had no figure), summed and counted
-- as not priced.
ALTER TABLE usage_records ADD COLUMN cost_partial INTEGER NOT NULL DEFAULT 0;

-- The billed cost limit a person set for one session, over the app's own (cost_limits).
CREATE TABLE IF NOT EXISTS session_cost_limits (
    session_id TEXT PRIMARY KEY,
    max_billed_usd REAL NOT NULL CHECK (max_billed_usd > 0),
    set_at_utc_ms INTEGER NOT NULL
);
