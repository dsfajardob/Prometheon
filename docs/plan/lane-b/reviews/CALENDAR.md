# CALENDAR review before the dev merge (Line A, Fable, 2026-12-25) — MERGE WITH FOLLOW-UPS

Reviewed lane-b `a920485c..613405ef` by reading. No hard rule broken: both GETs use `WorkspaceLookup::Open` only (no lock, migration or store created; Outdated/Uninitialized/Unavailable skipped) and are in the GET audit; engine has no unwrap/expect/wildcard/`match Some`; Hinnant date math correct (leap years, month ends, negative days via `div_euclid`); months clamped 1..24, offset ±840; day cells are native buttons with aria-label/aria-pressed and a roving tabindex; tokens only; fake data.

## Follow-ups (Line B), by severity
1. MEDIUM `dashboard_routes.rs:741-772` vs `:850-866` — `delete_session` (`sessions_db.rs:1092-1110`) leaves `invocations` and `deliveries` rows, so a deleted session's tokens and cards stay in the day while the drill-down lists only live sessions ("Nothing happened that day." under a non-zero header, `ActivityCalendarSection.tsx:172-174`). Join to live sessions (or clean those rows on delete — coordinate with EPC-006 CHANGES-04B's delete cleanup).
2. MEDIUM `ActivityCalendarSection.tsx:135` — the metric switch and the selected day (`:159`) have no visible selected state (ghost + `ariaPressed` only; nothing styles `aria-pressed`).
3. MEDIUM `dashboard_routes.rs:791`, `:850-853` — one failing open store makes the whole calendar a 500 (same as `get_home_strip` `:627-633`); skip and note the store instead, fix both together.
4. LOW cost `dashboard_routes.rs:828-834, :850-853` — a day click rebuilds 24 months from every workspace and deserializes every session; levels in `detail.day` are quartiles over 24 months; no usable index on the time filters.
5. LOW `sessions_turns.rs:954-955`, `ActivityCalendarSection.tsx:12, :89` — one offset (captured at mount) covers all months; document that DST shifts near-midnight activity by a day.
6. LOW `activity_calendar.rs:38` — `at_utc_ms + offset * 60_000` unchecked; use `saturating_add`.
7. LOW `activity_calendar.rs:109-124` — ties take the lowest level, so uniform activity shades everything at `/20`.
8. NIT `activity_calendar.rs:87` accepts signs (`2026-+1-+5` → 404 not 422); `ActivityCalendarSection.tsx:108` no guard for out-of-order day answers; `:102` mounts after the fetch (Projects shift down) and never reloads.
- Not verified: contrast of `bg-muted` against `bg-primary/20` in both themes — Line A's epic browser check.
