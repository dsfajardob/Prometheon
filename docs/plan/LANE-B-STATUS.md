# Line B status

Live status of Line B (`docs/plan/LANE-B.md`), kept under 6 KB on `lane-b`.

## Now
- **2026-12-25 (single Opus agent, no sub-agents, user directive; pace on CPU load only):** B5 `EXPORT`, `TIMELINE`, `SUMMARY`, `PROJECTDASH` (+ review fix `a920485c`), `CALENDAR` done on `lane-b`; next: `COMPARE`.
- **`FTR-PROJECTDASH` done** (4/4, `de3e34d5`, workspace step **49**): `project_tiles` + `session_measures` (kept on every `SessionFinished` in `commit_session_event`; a removed pin still counts); tile CRUD, `GET /projects/{id}/dashboard{,/csv}`, `GET /dashboard/home-strip` (GET audit); Dashboard tab + Home strip. Lines changed not kept until EPC-006 CHANGES (code_diff is not the session's work).
- **`FTR-CALENDAR` done** (3/3): pure `activity_calendar` (local days, Monday weeks, quartile levels); `GET /api/activity/calendar{,/{day_iso}}` over readable stores (GET audit); Home heatmap, keyboard days, drill-down, table. Plan share stays empty (no stored CLI reading yet).
- **`FTR-SUMMARY` done** (4/4, `1f4aed38`): pure summary + Markdown, `GET /summary`, offline `shareable-report`, Summary sections, gallery, auto-switch, report modal.
- **Rulings (for review):** summary/report redaction is local to `session_summary_routes.rs`; code_diff "What changed" dropped (Line A ruling), rebuilt from EPC-006 CHANGES later.
- **Line A holds** `session_summary_routes.rs`, `SummaryView.tsx`, `ShareableReportModal.tsx` (SUMMARY fix `fix/lane-b-summary`); TIMELINE is on dev (`0ab9abdc`), its files return at the next dev sync.

## Done on lane-b
- `B0` (9/9) + `B1 EPC-010` (16/16) + `B2 EPC-018` (`ORPHANS`, `BACKUP`, 7/7) + `B3 EPC-012` (`PINS`, 4/4): merged on `dev` (`M1` `a1bccaea` + `910e0dce`); reviews in `docs/plan/lane-b/reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI,ORPHANS,BACKUP,PINS}.md`.
- `RESULTS` (`761c32d2`, schema `36`): `junit_report_path`, pure 6-runner parsers & delta engine, `test_results_db` + CAS raw offload + read-only routes, `TestResultsPanel` across Board/Review/Turn/Summary (`reviews/RESULTS.md`).
- `PREVIEW` (`79e0a8c7`, schema `37`): `preview_*` folder settings & approval timestamps, pure `preview_policy`, `PreviewManager` (ephemeral `$PORT`, process-group/Job teardown, 30-min idle reaper, direct `open_path` static mode, E00 Origin 403 isolation) + `preview_routes`, `previewApiClient`, `FoldersTab` proposal acceptance, zero-iframe `PreviewControlsPanel` + first-start `AlertDialog` (`reviews/PREVIEW.md`).

## Ready for Line A review
- `PROJECTDASH` fix `a920485c` (round 2 running on Line A); `CALENDAR` on `lane-b` (`613405ef`).

## Questions for Line A
- (none open; Q1 answered `dca8105a`, Q2 answered & fixed `c1210a39`.)

## Follow-ups
- `coordinator_chat_integration`: 4-7 of 27 fail on `lane-b` after `666266de`; check on `dev`.
- `SummaryView.tsx:239`: `aria-label` on `Button` is dropped; use `ariaLabel` (Line A grep).
- `reviews/PROJECTDASH.md` 5-10 (measures before runs end, re-finish pins, backfill, UTC buckets, tile actions, strip load).
- After the dev sync: `reviews/{B4-merge,EXPORT,TIMELINE}.md` follow-ups (UTF-16 attachments unredacted, also in the summary report; uncapped event reads; ...).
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
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 20 | 80% | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR on `lane-b`; COMPARE next | H3 | 2026-12-26 |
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
| TIMELINE-01..05 | B | feature on `lane-b` (`485da40b`) | PASS (`--fast` each) | Line A: 1 blocking, fixed by Line A | feature/EPC-012-TIMELINE | 2026-12-24 |
| SUMMARY-01..04 | B | feature on `lane-b` (`1f4aed38`) | PASS (`--fast` each) | Line A: 2 blocking, fix by Line A | feature/EPC-012-SUMMARY | 2026-12-25 |
| PROJECTDASH-01..04 | B | feature on `lane-b` (`de3e34d5`), fix `a920485c` | PASS (`--fast` each) | Line A: round 1 fixed, round 2 running | feature/EPC-012-PROJECTDASH | 2026-12-25 |
| CALENDAR-01..03 | B | feature on `lane-b` | PASS (`--fast` each) | epic gate | feature/EPC-012-CALENDAR | 2026-12-25 |

## Ledger
- Runs/task (B4): `RESULTS-01..03` 1 ea (Neon XHigh + <25L review fixes); `PREVIEW-01..04` 1 ea (Neon XHigh + <25L review fix on `PREVIEW-03`).
