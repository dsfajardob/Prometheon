# Line B status

Live status of Line B (`docs/plan/LANE-B.md`), kept under 6 KB on `lane-b`.

## Now
- **B4 (`EPC-008` `RESULTS` + `PREVIEW`) complete (`7/7` rows, `100%`):** both features passed full `--rust` workspace gates (`1261/1261` Vitest, Specta parity, workspace `clippy` & `cargo test`), fresh-context feature reviews (**`SHIP`**), and `1440x900` Light/Dark UI captures (`0` console errors), and are merged on `lane-b`.
- **Blocked on Line A handoff `H3`:** `dev` is at `ee115059` (`git log lane-b..dev` empty); `B5` (`EPC-012` `EXPORT -> TIMELINE -> SUMMARY`, handoff `H5` / checkpoint `M2`) and `B6..B15` await Line A's `H3` (`EPC-012 EVENTS, INSPECT`) on `dev`. Sub-agents active: `0`.

## Done on lane-b
- `B0` (9/9) + `B1 EPC-010` (16/16) + `B2 EPC-018` (`ORPHANS`, `BACKUP`, 7/7) + `B3 EPC-012` (`PINS`, 4/4): merged on `dev` (`M1` `a1bccaea` + `910e0dce`); reviews in `docs/plan/lane-b/reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI,ORPHANS,BACKUP,PINS}.md`.
- `RESULTS` (`761c32d2`, schema `36`): `junit_report_path`, pure 6-runner parsers & delta engine, `test_results_db` + CAS raw offload + read-only routes, `TestResultsPanel` across Board/Review/Turn/Summary (`reviews/RESULTS.md`).
- `PREVIEW` (`79e0a8c7`, schema `37`): `preview_*` folder settings & approval timestamps, pure `preview_policy`, `PreviewManager` (ephemeral `$PORT`, process-group/Job teardown, 30-min idle reaper, direct `open_path` static mode, E00 Origin 403 isolation) + `preview_routes`, `previewApiClient`, `FoldersTab` proposal acceptance, zero-iframe `PreviewControlsPanel` + first-start `AlertDialog` (`reviews/PREVIEW.md`).

## Ready for Line A review
- *(M1 merged on `dev` at `a1bccaea` + `910e0dce`.)*
- **B4 (`EPC-008` closure on `lane-b`, workspace schema `35 -> 37`):**
  - **`RESULTS` (`761c32d2`, schema `36`):** additive `junit_report_path` & `TestResultsResponse` (`{projects_agents,sessions_turns,lib,export}.rs`, `bindings.ts`), `epc008_test_results.sql`, `test_results.rs`, `test_results_db.rs`, hooks in `{db,lib,output_probe,projects_db,projects_routes,routes,session_driver}.rs`, `get_readonly_integration.rs`, `{spec002ApiClient,spec003ApiClient}.ts`, `TestResultsPanel.tsx`, `{FoldersTab,shared,BoardView,CardReviewPanel,TurnView,SummaryView}.tsx` (`reviews/RESULTS.md`).
  - **`PREVIEW` (`79e0a8c7`, schema `37`):** additive `preview_*` & `PreviewInstance`/`StartPreviewRequest`/`PreviewLogResponse` (`{projects_agents,session_runtime,lib,export}.rs`, `bindings.ts`), `epc008_folder_preview.sql`, `preview_policy.rs`, `{preview_manager,preview_routes}.rs`, hooks in `{db,lib,projects_db,projects_routes,routes}.rs`, `get_readonly_integration.rs`, `{previewApiClient,index,spec002ApiClient,spec003ApiClient}.ts`, `PreviewControlsPanel.tsx`, `{FoldersTab,shared,CardReviewPanel,TurnView}.tsx` (`reviews/PREVIEW.md`).

## Questions for Line A
- (none open; Q1 answered `dca8105a`, Q2 answered & fixed `c1210a39`.)

## Follow-ups
- `project_rules.rs:1329`: keeps retrieval-mode id `graph_rag`.
- `workspace_stores.rs:803-806`: runs `fail_orphaned_runs` on v30 stores (`reviews/ORPHANS.md`).
- `{CardReviewPanel,TurnView}.tsx` & `test_results_db.rs`: live iteration dep, pending-turn skip, pre-run JUnit mtime snapshot (`reviews/RESULTS.md`).
- `{CardReviewPanel,TurnView}.tsx` & `preview_manager.rs`: wire `uploadAttachment` on `FTR-MEDIA`, conditional `embedded` top border, cap retained terminal preview entries (`reviews/PREVIEW.md`).

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 16 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 7 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B3 | 012 | PINS | 4 | 4 | 100% | on `dev` (M1 `a1bccaea`) | now | 2026-12-20 |
| B4 | 008 | PREVIEW, RESULTS | 7 | 7 | 100% | done (`lane-b`) | H2 | 2026-12-21 |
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
| RESULTS-01..03 | B | merged (`761c32d2`) | PASS (`--rust`, vitest 1256) | SHIP | lane-b | 2026-12-21 |
| PREVIEW-01 | B | merged (`79e0a8c7`) | PASS (`--rust`, vitest 1261) | SHIP | lane-b | 2026-12-21 |
| PREVIEW-02 | B | merged (`79e0a8c7`) | PASS (`--rust`, vitest 1261) | SHIP | lane-b | 2026-12-21 |
| PREVIEW-03 | B | merged (`79e0a8c7`) | PASS (`--rust`, vitest 1261) | SHIP | lane-b | 2026-12-21 |
| PREVIEW-04 | B | merged (`79e0a8c7`) | PASS (`--rust`, vitest 1261) | SHIP | lane-b | 2026-12-21 |

## Ledger
- Quota (`.worktrees/_orchestration/logs/_quota_state.json`): Gemini 5h & W >= 78% remaining; max 1-2 sub-agents concurrent, zero overlapping Cargo builds.
- Runs/task (B4): `RESULTS-01..03` 1 ea (Neon XHigh + <25L review fixes); `PREVIEW-01..04` 1 ea (Neon XHigh + <25L review fix on `PREVIEW-03`).
