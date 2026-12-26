# Line B status

Live status of Line B (`docs/plan/LANE-B.md`), kept under 6 KB on `lane-b`.

## Now
- **2026-12-26 (one Opus agent, no sub-agents; pace on CPU):** B5, B6 on `dev`; B7, `USAGE`, `PRICING`, `METER` on `lane-b`. `CONSUMPTION-01..06` + `06B` on `feature/EPC-013-CONSUMPTION` (`e0b6729d`, dev merged in; step 63, state.db step 2), Fable review BLOCK (4): fix round on `task/CONSUMPTION-FIX` (`.worktrees/CONSUMPTION-FIX`, one sub-agent at the user's request). `SEEN-01..03` + `02B` on `feature/EPC-021-SEEN` (step 64), waiting for the fixed CONSUMPTION to re-merge before its feature gate and review. LANGUAGE waits for H9.
- **Split (Line A, 2026-12-26):** Line A takes B9 (016 SHELL, HOME, ACCESS, HELP) and B10 (RETENTION); RETENTION-04+ after CONSUMPTION is on `dev`, keeping `keep_tree_usage` in the purge transaction. Line B: CONSUMPTION, SEEN, LANGUAGE, B13-B15.
- **Rulings:** CONSUMPTION-03 size cap 1100 (+1065, one query path; user approved). CONSUMPTION-04 drops `remove_kept_usage_for_entity` + acceptance 3 (no restore path); a project delete marks `removed_at_utc_ms` (forget for good: `POST /projects/{id}/forget`); `StoreUnavailable` added. 06: the new Dashboard takes the sidebar page (ruling (a), `WorkspacePages.tsx`). 06B sums by `invocations.session_id` (the runner writes no `usage_records`).

## Done on lane-b
- B0-B3 on `dev` (M1 `a1bccaea`); `RESULTS` `761c32d2`, `PREVIEW` `79e0a8c7`; reviews in `docs/plan/lane-b/reviews/`.

## Ready for Line A review
- `lane-b` with `METER` (`077af20e`); `feature/EPC-013-CONSUMPTION` (01-06, 06B). Merging it into `lane-b` keeps `lane-b`'s copy of this file.

## Questions for Line A
- (none open.)

## Follow-ups
- PRICING: long-prompt price tier once a CLI reports prompt sizes. `reviews/PRICING.md`: 11 plan class needs plan windows (METER-03); 12 rank Claude's billing word below a ticked variable; 13 a parent's limit misses its children; 15 lock + `spawn_blocking` in `write_model_price`, one lock with `set_model_price`, reload the price list after a save; 17 artifact over the limit after the CLI was paid; 18 cache writes at input rate; 19 the client's own API-equivalent; 20 stale comments; 7 a `cost_limits` that does not parse is no limit; `not_priced` also for a month with no runs; one record per attempt (with METER).
- METER: Claude `utilization` as a share of 1 UNCONFIRMED (pin with a recorded run, never a real one). `reviews/METER.md` 9 (no-caller code: `read_post_run_plan_windows`, `StreamSummary.plan_windows`, `ring_severity`, `PlanReadingSource::LimitHit`, `FAKE_CLI_PLAN_WINDOWS`), 11 (parser gaps: Claude without `unifiedWindows`, Codex `resets_in_seconds`, two slots one key, "43200 minutes", "rejected" window), 13 (Codex live readings stored as `post_run`; hit `message` is a debug word). Fix check N1 (`windowShare` checks `reset_since` before exhausted) and N3 (`claude.rs:572-576` hit reset by the old rule) with the first CONSUMPTION task touching them; N2 (a windowed hit without a reading marks nothing) with 11; N4 (window-less hold ignores a newer reading), N5 (`plans_changed` frame hand-written, not Specta; no daemon test), N6 (two reads at start; "Limits reached" counts at most 20).
- USAGE: `reviews/USAGE.md` N4, 6, 9-14, 16.
- CONSUMPTION review follow-ups: 16 `session_sub_agents` makes 2 queries per invocation (one grouped read); partly-reported runs missing from `not_reported_runs`. 17 the day offset is taken once and kept days freeze the offset at deletion (localtime per row). 19 no address opens the Dashboard; Back never steps a level; crumbs from an address; a removed entry blocks PATCH on its path without a word.
- CONSUMPTION: folder totals are card work only (flow-run folders need the folder id from run_manager's `<node>@<slug>` worktree); 05 says so on Shared work.
- FILES: `reviews/FILES.md` (first: bound the argv prompt on Linux/Windows).
- `ws_routes.rs:208-209` comment; `reviews/WALL.md`; 08C tiles in WatchWallPage.
- SEARCH: `sessionStore` reads sessions whole (paging later); hits not grouped by month.
- `coordinator_chat_integration`: 4-7 of 27 fail on `lane-b` (`666266de`); check on `dev`.
- `SummaryView.tsx:239`: `aria-label` on `Button` is dropped; use `ariaLabel` (Line A grep).
- `reviews/PROJECTDASH.md` 5-10.
- `reviews/{B4-merge,EXPORT,TIMELINE,ORPHANS,RESULTS,PREVIEW}.md`; `project_rules.rs:1329` `graph_rag`.

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 16 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 7 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B3 | 012 | PINS | 4 | 4 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B4 | 008 | PREVIEW, RESULTS | 7 | 7 | 100% | done (`lane-b`) | H2 | 2026-12-21 |
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 25 | 100% | on `dev` (`74ea0678`) | H3 | 2026-12-25 |
| B6 | 011 | SEARCH | 5 | 5 | 100% | on `dev` | H4 | 2026-12-25 |
| B7 | 010 | FILES | 3 | 3 | 100% | on `lane-b`, reviewed | H4 | 2026-12-25 |
| B8 | 013 | USAGE, PRICING, METER, CONSUMPTION | 20 | 20 | 100% | CONSUMPTION 6/6 + 06B, in review | H6 | 2026-12-26 |
| B9 | 016 | SHELL, HOME, ACCESS, HELP | 14 | — | — | Line A | — | 2026-12-26 |
| B10 | 018 | RETENTION | 7 | — | — | Line A | — | 2026-12-26 |
| B11 | 021 | SEEN | 3 | 3 | 100% | 01-03 + 02B on feature (`--fast` each); re-merge CONSUMPTION, then feature gate + review | B7, B8 | 2026-12-26 |
| B12 | 016 | LANGUAGE | 8 | 0 | 0% | waiting | H9 | |
| B13 | 019 | INSTALL, QUALITY | 8 | 0 | 0% | waiting | B12 | |
| B14 | 020 | PLATFORM | 5 | 0 | 0% | waiting | B13 | |
| B15 | 022 | BREAKER | 3 | 0 | 0% | waiting | B13 | |

## Tasks in flight (`PROGRESS.md` §6)

| Task | Line | Stage | Gate | Review | Branch / worktree | Updated |
|---|---|---|---|---|---|---|
| FILES-01..03 | B | on `lane-b` | PASS (`--fast` each + feature) | MERGE WITH FOLLOW-UPS | — | 2026-12-25 |
| USAGE-01..04 | B | on `lane-b` | PASS (full + fast) | MERGE WITH FOLLOW-UPS | — | 2026-12-25 |
| PRICING-01..05 + fixes | B | on `lane-b` | PASS (full) | MERGE (fix checks 1-2) | — | 2026-12-26 |
| METER-01..05 + fixes | B | on `lane-b` | PASS (full + fast) | MERGE (fix check) | — | 2026-12-26 |
| CONSUMPTION-01..06, 06B | B | fix round | PASS (`--fast` each; full) | BLOCK (4) | task/CONSUMPTION-FIX | 2026-12-26 |
| SEEN-01..03, 02B | B | on feature | PASS (`--fast` each) | (feature review) | feature/EPC-021-SEEN | 2026-12-26 |

## Ledger
- Runs/task (B4): `RESULTS`, `PREVIEW` 1 each.
