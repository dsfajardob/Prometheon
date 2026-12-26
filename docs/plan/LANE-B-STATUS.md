# Line B status

Live status of Line B (`docs/plan/LANE-B.md`), kept under 6 KB on `lane-b`.

## Now
- **2026-12-26 (single Opus agent, no sub-agents; pace on CPU load):** B5, B6 on `dev`; B7 `FILES`, B8 `USAGE` on `lane-b`; `PRICING` 5/5 + review fix round (`task/PRICING-FIX` `f13f7961`, full gate PASS) waiting for the Fable fix check; METER-01 on `feature/EPC-013-METER`, METER-02 next.
- **`FTR-USAGE`** (4/4): `usage_records` step 56 (NULL = not reported, demos never summed, `source` run/trial; old invocations filled once, scrubbed), written in the invocation's transaction; `GET /api/usage` (window, group limit + `rest`) and `GET /api/sessions/{id}/usage` (read-only); Usage view, turn KPIs, inspector facts. Agent test runs count (Line A ruling).

## Done on lane-b
- `B0` (9/9) + `B1 EPC-010` (16/16) + `B2 EPC-018` (`ORPHANS`, `BACKUP`, 7/7) + `B3 EPC-012` (`PINS`, 4/4): merged on `dev` (`M1` `a1bccaea` + `910e0dce`); reviews in `docs/plan/lane-b/reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI,ORPHANS,BACKUP,PINS}.md`.
- `RESULTS` (`761c32d2`, schema `36`): JUnit path, pure runner parsers + deltas, `test_results_db`, `TestResultsPanel` (`reviews/RESULTS.md`).
- `PREVIEW` (`79e0a8c7`, schema `37`): folder preview settings, pure `preview_policy`, `PreviewManager` (ephemeral port, teardown, idle reaper) + routes, `PreviewControlsPanel` (`reviews/PREVIEW.md`).

## Ready for Line A review
- `PRICING` fix round `d2c24926..f13f7961` (findings 1-10, 14, 16; step 57). METER-01 uses step 62, provisional.

## Questions for Line A
- (none open; Q1 answered `dca8105a`, Q2 answered & fixed `c1210a39`.)

## Follow-ups
- PRICING: a long-prompt price tier (haiku-5-5, gpt-5.4, gpt-6.2-sol unpriced) once a CLI reports prompt sizes. `reviews/PRICING.md`: 11 plan class needs plan windows (METER-03); 12 rank Claude's billing word below a ticked variable until confirmed; 13 a parent's limit misses its children; 15 lock + `spawn_blocking` in `write_model_price`; 17 an artifact over the limit fails after the CLI was paid; 18 cache writes at the input rate; 19 the client's own API-equivalent; 20 stale comments, trigger text.
- METER-04: move Settings › Plans and prices (`PlansPricesSection.tsx`) into the Plans page.
- USAGE: `reviews/USAGE.md` N4, 6 (agy), 9-14, 16 (step-56 fill by name, `is_demo`/`queued_at` never written, fallback counts, ended-session times, skipped stores).
- FILES: `reviews/FILES.md` (first: bound the argv prompt for codex, agy, opencode on Linux/Windows; then the 1 MB cap allocation, temp files, NOCASE, PDF, UI edges).
- `ws_routes.rs:208-209` comment says ids only; `output_summary` is allowed. Other WALL follow-ups in `reviews/WALL.md`. INSIDE (incl. 08C) is on `dev`: WatchWallPage is no longer frozen; at the next dev sync, pick up 08C's tile changes (sub-agent count, three-line slot, tail at the bottom, "in the 12 shown"); USAGE reads the masked `inside_changed` frames.
- SEARCH: `sessionStore` reads sessions whole (paging later); search page hits are not grouped by month (ranked).
- `coordinator_chat_integration`: 4-7 of 27 fail on `lane-b` after `666266de`; check on `dev`.
- `SummaryView.tsx:239`: `aria-label` on `Button` is dropped; use `ariaLabel` (Line A grep).
- `reviews/PROJECTDASH.md` 5-10 (measures before runs end, re-finish pins, backfill, UTC buckets, tile actions, strip load).
- After the dev sync: `reviews/{B4-merge,EXPORT,TIMELINE}.md` follow-ups (UTF-16 attachments unredacted, also in the summary report; uncapped event reads; ...).
- `project_rules.rs:1329`: keeps retrieval-mode id `graph_rag`.
- `workspace_stores.rs:803-806`: runs `fail_orphaned_runs` on v30 stores (`reviews/ORPHANS.md`).
- RESULTS/PREVIEW follow-ups in `reviews/{RESULTS,PREVIEW}.md`.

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
| B8 | 013 | USAGE, PRICING, METER, CONSUMPTION | 20 | 10 | 50% | USAGE on `lane-b`; PRICING fix check; METER 1/5 | H6 | 2026-12-26 |
| B9 | 016 | SHELL, HOME, ACCESS, HELP | 14 | 0 | 0% | waiting | A4, B8, B2 | |
| B10 | 018 | RETENTION | 7 | 0 | 0% | waiting | H8 | |
| B11 | 021 | SEEN | 3 | 0 | 0% | waiting | B7, B8 | |
| B12 | 016 | LANGUAGE | 8 | 0 | 0% | waiting | H9 | |
| B13 | 019 | INSTALL, QUALITY | 8 | 0 | 0% | waiting | B12 | |
| B14 | 020 | PLATFORM | 5 | 0 | 0% | waiting | B13 | |
| B15 | 022 | BREAKER | 3 | 0 | 0% | waiting | B13 | |

## Tasks in flight (`PROGRESS.md` §6)

| Task | Line | Stage | Gate | Review | Branch / worktree | Updated |
|---|---|---|---|---|---|---|
| FILES-01..03 | B | on `lane-b` | PASS (`--fast` each + feature) | MERGE WITH FOLLOW-UPS | — | 2026-12-25 |
| USAGE-01..04 | B | on `lane-b` | PASS (full + fast) | MERGE WITH FOLLOW-UPS | — | 2026-12-25 |
| PRICING-01..05 | B | feature | PASS (full each; 04 size allowed) | Fable BLOCK, fixed | feature/EPC-013-PRICING | 2026-12-26 |
| PRICING-FIX | B | fix round | PASS (full) | Fable fix check | task/PRICING-FIX | 2026-12-26 |
| METER-01 | B | on feature | PASS (`--fast`) | (feature review) | feature/EPC-013-METER | 2026-12-26 |

## Ledger
- Runs/task (B4): `RESULTS-01..03`, `PREVIEW-01..04` 1 ea (Neon XHigh + small review fixes).
