# PROJECTDASH review before the dev merge (Line A, Fable, 2026-12-25) — BLOCK on a small fix round

Reviewed lane-b `31179387..de3e34d5` by reading. Line B takes this fix round (Line A's builder slots are full).

## Blocking
1. `crates/flow-engine/src/project_dashboard.rs:311` — `csv_field` quotes only commas, quotes and line breaks; a tile title, pin name or agent-reported `unit` (free text, `tool_service.rs:1769`) starting with `=`, `+`, `-` or `@` (also tab / carriage return) reaches the CSV as a live formula. Prefix such cells with `'` (and quote them).
2. `migrations/epc012_project_dashboard.sql:23` + `dashboard_db.rs:649` — key `(session_id, name)` shared by pins and built-in measures: a pinned KPI named `tokens`, `commits` or `duration_ms` fails the insert and rolls back every number of that session (only a warning). Separate the namespaces (a `kind` column in the key, or refuse reserved pin names) before step 49 reaches dev.
3. `dashboard_routes.rs:526` — no cap on tiles per project while every dashboard GET computes each tile over the window. Add a cap (422 beyond it) and a test.
4. Confirm or fix: `ProjectDashboardTab.tsx:343` the CSV is a plain link, and `routes.rs:375-380` refuses a GET with no Origin whose `Sec-Fetch-Site` is not same-origin, so from the desktop shell it likely answers 403; fetch a blob through the client as the other exports do.

## Follow-ups (Line B)
5. `sessions_routes.rs:3209`, `session_driver.rs:2945` — measures are taken at the finish event, before runs still going are cut or end; a session ended by Finish/Stop/Cancel under-counts tokens, time and cost.
6. `dashboard_db.rs:645,716` — a re-finish reloads only currently pinned points, so finish → unpin → reopen → finish loses a kept pin value (PROJECTDASH-03 item 1).
7. `HomeOverviewPage.tsx:970-980` — no backfill: after the upgrade the daemon strip counts only sessions finished since step 49 while "Daily activity" still uses client data.
8. `project_dashboard.rs:176-181`, `dashboard_routes.rs:609`, `ProjectDashboardTab.tsx:67` — UTC-day buckets and labels; an evening session west of UTC lands on the next day.
9. `ProjectDashboardTab.tsx:241-246` — five actions per tile, Remove on every card with no confirmation or undo (DESIGN.md:171).
10. `dashboard_routes.rs:611-619` — the home strip loads every measure row of 30 days from every workspace to sum five names; one failing store errors the whole strip.

Passed: all four GETs read an `Open` store only (no write open, no upgrade, no store created, no process) and are in the GET audit; tiles and measures live in the workspace store, nothing in FLOW_DATA_DIR; the secret scan runs on tile create and patch, title and pin name capped at 128 bytes; the finish hook replaces per session (no double count), a failure only logs, nothing assumes a session has no parent; no unwrap/expect/wildcard/`match Some` dodge; no domain import in nodes/ui/inspectors; tokens clean; fake clients only. Step 49 is free on dev.

## Fix round (Line B, 802cb38b + 882a94dd) — Fable check: findings 1, 2, 4 fixed; 3 partly. Line A ruling: MERGE, 3 becomes a follow-up
- 1 fixed (`project_dashboard.rs:321`, all four text columns; numbers stay numbers). 2 fixed (key `(session_id, from_pin, name)`; delete by session removes both kinds; defaults right). 4 fixed (CSV fetched as a Blob through the client). 882a94dd fixed (Button `ariaPressed`/`ariaLabel`).
- 3 partly: the cap and 422 exist and are tested, but count (`dashboard_routes.rs:538`) and insert (`:560`) are separate statements on the shared store, so concurrent POSTs can pass 24. Ruling: not blocking for a local single-user app (a burst adds a few tiles at most). **Follow-up (Line B):** one `BEGIN IMMEDIATE` transaction or `INSERT … SELECT … WHERE (SELECT COUNT(*) …) < 24` with 422 on zero rows; make the PATCH upsert (`:585`) an `UPDATE` so it cannot re-insert a deleted tile; show the cap's own sentence instead of "The tile could not be saved."
- Note: a local store already at `user_version` 49 from a pre-fix lane-b build lacks `from_pin` (`CREATE TABLE IF NOT EXISTS` skips it) — recreate such dev stores.
