# Line B status

Live status of Line B (`docs/plan/LANE-B.md`), kept under 6 KB on `lane-b`.

## Now
- **B4 `FTR-PREVIEW` (`feature/EPC-008-PREVIEW`):** `PREVIEW-01`, `PREVIEW-02`, & `PREVIEW-03` merged (`SHIP`/green fast gates); `PREVIEW-04` in flight (Neon XHigh).
- Sub-agent: 1 active (`PREVIEW-04`, max 2-3 cap).

## Done on lane-b
- `B0` (9/9): `7ecf11c7`, `ffafd716`, `12695bd0`, `90fece8b`, `66221955`, `e5159dd6`, `51ab6a06`, `1dfd4642`, `8828b935`.
- `B1 EPC-010` (16/16): `GRAPHSEARCH` (`83e35047`), `EMBED` (`1593ad48`), `STATE` (`52a5d0cc`), `NOTES` (`ea501b59`), `KNOWUI` (`1beae42a`); `reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI}.md`.
- `ORPHANS` (`759970da` + `M1 FIX-1` `1382f1ba`, schema `32`): process registry, `Interrupted`, `OrphanReaper` (`reviews/ORPHANS.md`).
- `BACKUP` (`b0dfd0d8`): BLAKE3 archive, safe restore, 5 storage routes + scheduler, `DataStorageSection.tsx` (`reviews/BACKUP.md`).
- `PINS` (`78bf065a`, schema `33`): `default_pins`, pure KPI/backfill, `report_kpi`, `RoundDashboardView`, `FlowDefaultPinsDialog` (`reviews/PINS.md`).
- `RESULTS` (`761c32d2`, schema `36`): `junit_report_path`, pure 6-runner parsers & delta engine, `test_results_db` + CAS raw offload + read-only routes, `TestResultsPanel` across Board/Review/Turn/Summary (`reviews/RESULTS.md`).

## Ready for Line A review
- *(Merged on `dev` via M1 `a1bccaea` + `910e0dce`: `B0-01..06`, `B1 EPC-010`, `ORPHANS` schema 32, `BACKUP`, `PINS` schema 33, and `935192cb` cleanup; full notes in `docs/plan/lane-b/reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI,ORPHANS,BACKUP,PINS}.md`.)*
- **`RESULTS` (`761c32d2`, schema `36`):** additive `junit_report_path` & `TestResultsResponse` (`{projects_agents,sessions_turns,lib,export}.rs`, `bindings.ts`), `test_results.rs`, `epc008_test_results.sql`, `test_results_db.rs`, hooks in `{db,lib,output_probe,projects_db,projects_routes,routes,session_driver}.rs`, `{spec002ApiClient,spec003ApiClient}.ts`, `TestResultsPanel.tsx`, `{FoldersTab,shared,BoardView,CardReviewPanel,TurnView,SummaryView}.tsx` (`reviews/RESULTS.md`).

## Questions for Line A
- (none open; Q1 answered `dca8105a`, Q2 answered & fixed `c1210a39`.)

## Follow-ups
- `project_rules.rs:1329`: keeps retrieval-mode id `graph_rag`.
- `workspace_stores.rs:803-806`: runs `fail_orphaned_runs` on v30 stores (`reviews/ORPHANS.md`).
- `CardReviewPanel.tsx:148` live iteration refresh, `TurnView.tsx:233` pending-turn guard, & `test_results_db.rs:235` pre-run JUnit snapshot (`reviews/RESULTS.md`).

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 16 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 7 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B3 | 012 | PINS | 4 | 4 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B4 | 008 | PREVIEW, RESULTS | 7 | 6 | 86% | implementing (`PREVIEW-04`) | H2 | 2026-12-21 |
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 0 | 0% | waiting | H3 | |
| B6 | 011 | SEARCH | 5 | 0 | 0% | waiting | H4 | |
| B7 | 010 | FILES | 3 | 0 | 0% | waiting | H4 | |
| B8 | 013 | USAGE, PRICING, METER, CONSUMPTION | 20 | 0 | 0% | waiting | H6 | |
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
| RESULTS-01 | B | merged (`761c32d2`) | PASS (`--rust`) | SHIP | lane-b | 2026-12-21 |
| RESULTS-02 | B | merged (`761c32d2`) | PASS (`--rust`) | SHIP | lane-b | 2026-12-21 |
| RESULTS-03 | B | merged (`761c32d2`) | PASS (`--rust`) | SHIP | lane-b | 2026-12-21 |
| PREVIEW-01 | B | merged | PASS (`--fast`, vitest 1256, rust) | SHIP | feature/EPC-008-PREVIEW | 2026-12-21 |
| PREVIEW-02 | B | merged | PASS (`--fast`, rust) | PASS | feature/EPC-008-PREVIEW | 2026-12-21 |
| PREVIEW-03 | B | merged (`6ca49b4c`) | PASS (`--fast`, rust) | SHIP | feature/EPC-008-PREVIEW | 2026-12-21 |
| PREVIEW-04 | B | implementing | — | — | task/PREVIEW-04 (`.worktrees/PREVIEW-04`) | 2026-12-21 |

## Ledger
- 2026-12-20 16:34 -05 (`agy usage`): Gemini W 87%, 5h 85%; Claude/GPT W 96%, 5h 100%.
- Runs/task: `KNOW-01..11` 1 ea; `STATE-01..03,05` 1 ea, `STATE-04` 2; `ORPHANS-01..02` 1 ea, `ORPHANS-03` 5; `BACKUP-01..04` 1 ea; `PINS-01..02,04` 1 ea, `PINS-03` 5; `RESULTS-01..03` 1 ea (Neon XHigh + orchestrator <25L trims).
