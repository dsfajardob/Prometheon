# Line B status

Live status of Line B (`docs/plan/LANE-B.md`), kept under 6 KB on `lane-b`.

## Now
- **2026-12-24 (single Opus agent, no sub-agents, user directive):** `dev` synced into `lane-b` (`666266de`; RESULTS/PREVIEW migrations renumbered to workspace steps **47, 48** above dev's 46; test-results check command now inherits only the check-scope env via `workspace_hook_env`).
- **B5: `FTR-EXPORT` done** (4/4), merged into `lane-b` (`ad7071ad`); per RULES.md review levels (2026-12-24) the full gate and review run once at the H5 epic gate (EXPORT + SUMMARY), not per feature.
- **B5: `FTR-TIMELINE` done** (5/5), merged into `lane-b` (`485da40b`): read-only `turn-line`/`timeline`/`replay`/card `timeline` GETs (in the GET audit), turn line, card detail drawer, timeline arrows/markers, stored-event replay. `spec003ApiClient.ts` took the new reads (outside 03-05 briefs).
- **Next: `FTR-SUMMARY`** (SUMMARY-01..04), then the H5 epic gate (EXPORT + TIMELINE + SUMMARY).
- **Line A takes the B4 + EXPORT fix round** on `fix/lane-b-review` (preview_manager, test_results_db, session_export, export_bundle): Line B does not edit those four files until the next dev sync; `find_session_ro` keeps its signature (used by `timeline_routes.rs`).
- **Rulings taken (for Line A review):** export is `POST /api/sessions/{id}/export` (writing the bundle runs `git`; a GET never starts a process); no new crate: a stored-zip writer with CRC32 in `session_export.rs`; env values redacted = the daemon's own environment values (>= 6 chars), held in memory per request.
- **Resumed 2026-12-24 21:05:** no 5-hour Claude limit applies (user, 2026-12-24); pace on CPU load only. One agent, no sub-agents.

## Done on lane-b
- `B0` (9/9) + `B1 EPC-010` (16/16) + `B2 EPC-018` (`ORPHANS`, `BACKUP`, 7/7) + `B3 EPC-012` (`PINS`, 4/4): merged on `dev` (`M1` `a1bccaea` + `910e0dce`); reviews in `docs/plan/lane-b/reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI,ORPHANS,BACKUP,PINS}.md`.
- `RESULTS` (`761c32d2`, schema `36`): `junit_report_path`, pure 6-runner parsers & delta engine, `test_results_db` + CAS raw offload + read-only routes, `TestResultsPanel` across Board/Review/Turn/Summary (`reviews/RESULTS.md`).
- `PREVIEW` (`79e0a8c7`, schema `37`): `preview_*` folder settings & approval timestamps, pure `preview_policy`, `PreviewManager` (ephemeral `$PORT`, process-group/Job teardown, 30-min idle reaper, direct `open_path` static mode, E00 Origin 403 isolation) + `preview_routes`, `previewApiClient`, `FoldersTab` proposal acceptance, zero-iframe `PreviewControlsPanel` + first-start `AlertDialog` (`reviews/PREVIEW.md`).

## Ready for Line A review
- *(M1 merged on `dev` at `a1bccaea` + `910e0dce`.)*
- **B4 (`EPC-008` closure on `lane-b`, workspace schema `35 -> 37`):**
  - **`RESULTS`** (`761c32d2`, now step 47): contracts, `test_results{,_db}.rs`, hooks in `session_driver.rs`/`output_probe.rs`, `TestResultsPanel` (`reviews/RESULTS.md`).
  - **`PREVIEW`** (`79e0a8c7`, now step 48): contracts, `preview_{policy,manager,routes}.rs`, `PreviewControlsPanel` (`reviews/PREVIEW.md`).

## Questions for Line A
- (none open; Q1 answered `dca8105a`, Q2 answered & fixed `c1210a39`.)

## Follow-ups
- `coordinator_chat_integration`: 4-7 of 27 fail on `lane-b` right after the dev sync (`666266de`), same in EXPORT-03's gate; check on `dev`.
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
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 9 | 36% | EXPORT, TIMELINE on `lane-b`; SUMMARY next | H3 | 2026-12-24 |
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
| EXPORT-01..04 | B | feature on `lane-b` (`ad7071ad`) | PASS (`--fast`; 03 only pre-existing coordinator failures) | Line A: 3 blocking, fixed by Line A | feature/EPC-012-EXPORT | 2026-12-24 |
| TIMELINE-01..05 | B | feature on `lane-b` (`485da40b`) | PASS (`--fast` each; 01 split in two for the size cap) | epic gate | feature/EPC-012-TIMELINE | 2026-12-24 |

## Ledger
- Quota 2026-12-24 15:00: Claude 5h 17% left, weekly 55% left (one Opus agent, ~80 points of 5h for dev sync + EXPORT-01..04).
- Runs/task (B4): `RESULTS-01..03` 1 ea (Neon XHigh + <25L review fixes); `PREVIEW-01..04` 1 ea (Neon XHigh + <25L review fix on `PREVIEW-03`).
