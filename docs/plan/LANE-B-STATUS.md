# Line B status

Live status of Line B (`docs/plan/LANE-B.md`), kept under 6 KB on `lane-b`.

## Now
- **2026-12-25 (single Opus agent, no sub-agents, user directive; pace on CPU load only):** B5 all on `dev` (WALL `74ea0678`); B6 `SEARCH` (5/5) merged on `lane-b`, ready for Line A review; next: B7 `FILES`.
- **`FTR-SEARCH` done** (5/5): FTS5 `search_index` from store triggers, rebuildable (HC8), `GET /api/search` + `POST /api/search/rebuild`; 50-row pages on `/api/sessions` (opt-in: no cursor/limit keeps the array), `/api/runs`, `/api/events`, trigger runs capped at 50; 5,000-session benchmark (1.65 s); Cmd-K palette, `?` shortcuts, Search page, `VirtualList`, Home "All sessions".
- **Rulings (Line A):** no `months` on `SearchResponse` (ranked hits are not in date order); search migration is provisional step 50, becomes **54** at the first sync after epic 006; `sessions_db` writes use `BEGIN IMMEDIATE`; COMPARE snapshot moves to `node_agent_layers` in Line A's epic 006 merge.
- Earlier B5 notes: PROJECTDASH lines changed and SUMMARY "What changed" wait for EPC-006 CHANGES; summary/report redaction local to `session_summary_routes.rs`.

## Done on lane-b
- `B0` (9/9) + `B1 EPC-010` (16/16) + `B2 EPC-018` (`ORPHANS`, `BACKUP`, 7/7) + `B3 EPC-012` (`PINS`, 4/4): merged on `dev` (`M1` `a1bccaea` + `910e0dce`); reviews in `docs/plan/lane-b/reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI,ORPHANS,BACKUP,PINS}.md`.
- `RESULTS` (`761c32d2`, schema `36`): JUnit path, pure runner parsers + deltas, `test_results_db`, `TestResultsPanel` (`reviews/RESULTS.md`).
- `PREVIEW` (`79e0a8c7`, schema `37`): folder preview settings, pure `preview_policy`, `PreviewManager` (ephemeral port, teardown, idle reaper) + routes, `PreviewControlsPanel` (`reviews/PREVIEW.md`).

## Ready for Line A review
- `SEARCH` (feature `feature/EPC-011-SEARCH`) on `lane-b`.

## Questions for Line A
- (none open; Q1 answered `dca8105a`, Q2 answered & fixed `c1210a39`.)

## Follow-ups
- `ws_routes.rs:208-209` comment says ids only; `output_summary` is allowed. Other WALL follow-ups in `reviews/WALL.md`. INSIDE (incl. 08C) is on `dev`: WatchWallPage is no longer frozen; at the next dev sync, pick up 08C's tile changes (sub-agent count, three-line slot, tail at the bottom, "in the 12 shown"); USAGE reads the masked `inside_changed` frames.
- SEARCH: `sessionStore` reads sessions whole (paging later); search page hits are not grouped by month (ranked).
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
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 25 | 100% | on `dev` (`74ea0678`) | H3 | 2026-12-25 |
| B6 | 011 | SEARCH | 5 | 5 | 100% | on `lane-b`, Line A review | H4 | 2026-12-25 |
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
| B5 (25 tasks) | B | on `dev` | PASS (full, Line A) | MERGE (follow-ups in `reviews/`) | — | 2026-12-25 |
| SEARCH-01..05 | B | feature on `lane-b` | PASS (`--fast` each + feature) | Line A | feature/EPC-011-SEARCH | 2026-12-25 |

## Ledger
- Runs/task (B4): `RESULTS-01..03` 1 ea (Neon XHigh + <25L review fixes); `PREVIEW-01..04` 1 ea (Neon XHigh + <25L review fix on `PREVIEW-03`).
