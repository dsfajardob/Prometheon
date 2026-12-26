-- EPC-013 FTR-PRICING: each usage record's cost, frozen when its run finishes (the trigger
-- `usage_records_cost_frozen`, installed with this step, refuses to change it once set), and
-- what the user pays for each CLI's plan. A cost without a price or without reported tokens is
-- NULL with its reason in cost_source, never 0.
ALTER TABLE usage_records ADD COLUMN cost_usd REAL;
ALTER TABLE usage_records ADD COLUMN cost_source TEXT CHECK (cost_source IN ('cli_reported', 'catalog', 'no_price', 'not_reported', 'local'));
ALTER TABLE usage_records ADD COLUMN price_date TEXT;
ALTER TABLE usage_records ADD COLUMN billing_class TEXT CHECK (billing_class IN ('plan', 'billed', 'local', 'unknown'));
ALTER TABLE usage_records ADD COLUMN used_library_tool INTEGER NOT NULL DEFAULT 0;

-- What the user pays for a CLI's plan each month, from a day on (`YYYY-MM-DD`), until the next entry
-- of the same CLI ends it.
CREATE TABLE IF NOT EXISTS plan_prices (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    harness_id TEXT NOT NULL,
    plan_name TEXT NOT NULL,
    monthly_usd REAL NOT NULL CHECK (monthly_usd >= 0),
    effective_from TEXT NOT NULL,
    created_at_utc_ms INTEGER NOT NULL,
    UNIQUE (harness_id, effective_from)
);
