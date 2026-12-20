# Progress board

The one page to watch both lines of work. Plan rows come from `IMPLEMENTATION_PLAN.md` §6 (read
through `brief.py`). Who builds what comes from `docs/plan/PARALLEL-PLAN.md` §3. Line A's notes are
in `STATUS.md`; Line B's are in `docs/plan/LANE-B-STATUS.md`.

## How this board is kept

- **Who edits.** Only the orchestrators edit this board. Line A edits this file. Line B fills in
  the same tables in `LANE-B-STATUS.md`, and Line A copies them here whenever it merges `lane-b`.
  Implementation sub-agents and reviewers never edit it: they report, and their orchestrator
  marks the result.
- **When.** Each row is updated in the same commit as the event that changes it:
  - a dispatch;
  - a gate result;
  - a review verdict;
  - a merge into the feature, into the epic or into `dev`.
- **Stages** of a task, in order:
  1. `queued`
  2. `brief`
  3. `implementing`
  4. `gate` (green or red)
  5. `review`, with a verdict of SHIP or FIX
  6. `fix` (back to gate)
  7. `merged` (into its feature)
  8. `on dev`
- **How % is counted.** % = done rows / rows. A row is done when it is merged into its feature
  after a SHIP review. A feature or epic counts as done only once it is `on dev`.
- **Timestamps.** Dates are YYYY-MM-DD.
- **Counts** come from the tracker in `IMPLEMENTATION_PLAN.md` §7 (ticked `[x]` ids), grouped by
  the epic heading of each row in §6; recount there when the numbers drift.

## 1. Dashboard

| | Rows | Done | % | Now | Next handoff |
|---|---|---|---|---|---|
| **Whole plan** | 642 | 351 | **55%** | 10 epics on `dev` | — |
| **Line A** (Claude Code) | 192 | 36 | 19% | A2 EPC-008 Card completion: opened (`epic/EPC-008-card-completion` and `feature/EPC-008-BOARD` from `dev`). Before BOARD-01 is dispatched, one Opus pass reconciles the epic's planned data model (a normalized cards table and six side tables) with the code as it is (cards in the session record, moves as events). EPC-007 is on `dev` (a5c678f4) | H2: COMMENT and INTEGRATION from 008 |
| **Line B** (second harness) | 145 | 0 | 0% | B0 setup not started | H5: EXPORT and SUMMARY from 012 |

## 2. Epics

| Epic | Rows | Done | % | State |
|---|---|---|---|---|
| E00, 001, 002, 003, 004, 005, 007, 009, 023, 024 | 333 | 333 | 100% | on dev (007 since 2026-12-20, a5c678f4) |
| 014 Prompt Lab | 15 | 10 | 67% | on dev except COACH (Line A, A7) |
| 018 Local trust | 27 | 8 | 30% | STORE, SECURITY, LOCK, CONSENT on dev |
| 008 Card completion | 43 | 0 | 0% | Line A, A2: starting with BOARD (PREVIEW and RESULTS are Line B's, B4) |
| 012 Run visibility | 52 | 0 | 0% | PINS can start (B3) |
| 011 Human coordination | 27 | 0 | 0% | — |
| 010 Knowledge plugin | 19 | 0 | 0% | can start (B1) |
| 013 Consumption | 20 | 0 | 0% | — |
| 006 Custom and composite | 40 | 0 | 0% | — |
| 016 Workspace navigation | 22 | 0 | 0% | — |
| 015 Asset production | 25 | 0 | 0% | — |
| 019, 020, 021, 022 | 19 | 0 | 0% | — |

## 3. Line A features

| Order | Epic | Feature | Rows | Done | % | State | Branch | Updated |
|---|---|---|---|---|---|---|---|---|
| A1 | 007 | ESTIMATE (02, 03, 03B, 04, 04B, 04C, 06, 07, 08) | 9 | 9 | 100% | on dev (a5c678f4) | — | 2026-12-20 |
| A1 | 007 | SIZE (01, 02, 02B, 03, 04, 05) | 6 | 6 | 100% | on dev (a5c678f4) | — | 2026-12-20 |
| A1 | 007 | TEAM (01, 02, 02B, 03-06, 07A-07E, 07, 08, cleanup 09-12, 12B) | 21 | 21 | 100% | on dev (a5c678f4) | — | 2026-12-20 |
| A2 | 008 | BOARD | 3 | 0 | 0% | opening: data model check before BOARD-01 | feature/EPC-008-BOARD | 2026-12-20 |
| A2 | 008 | WORK (01-06, 07) | 7 | 0 | 0% | WORK-07 in progress (carried from EPC-007: it needs nothing from BOARD); 01-06 wait for BOARD | feature/EPC-008-WORK | 2026-12-20 |
| A2 | 008 | QA | 4 | 0 | 0% | queued | — | |
| A2 | 008 | DIFF | 5 | 0 | 0% | queued | — | |
| A2 | 008 | REVIEW | 4 | 0 | 0% | queued | — | |
| A2 | 008 | COMMENT (H2) | 3 | 0 | 0% | queued | — | |
| A2 | 008 | ADVICE | 3 | 0 | 0% | queued | — | |
| A2 | 008 | INTEGRATION (H2) | 7 | 0 | 0% | queued | — | |
| A3 | 012 | EVENTS (H3) | 5 | 0 | 0% | queued | — | |
| A3 | 012 | INSPECT (H3) | 5 | 0 | 0% | queued | — | |
| A3 | 012 | LIVE | 5 | 0 | 0% | queued | — | |
| A4 | 011 | CHAT | 4 | 0 | 0% | queued | — | |
| A4 | 011 | ORCHESTRATOR (H4) | 7 | 0 | 0% | queued | — | |
| A4 | 011 | QUESTIONS | 8 | 0 | 0% | queued | — | |
| A4 | 011 | ATTENTION (H4) | 3 | 0 | 0% | queued | — | |
| A5 | 012 | INSIDE (H6) | 8 | 0 | 0% | queued | — | |
| A6 | 018 | ENVIRONMENT | 5 | 0 | 0% | queued | — | |
| A7 | 014 | COACH | 5 | 0 | 0% | queued | — | |
| A8 | 006 | KEYS, CUSTOM, CONTEXT, CHANGES, MIXED, HANDOVER, NESTED, ROUND (H8), TREE | 40 | 0 | 0% | queued | — | |
| A9 | 015 | ASSET, ASSETPATH, ART, MEDIA, STUDIO | 25 | 0 | 0% | queued | — | |

When a feature starts, A8 and A9 get split into one line per feature.

## 4. Line B features (copied from `LANE-B-STATUS.md`)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | ~10 | 0 | 0% | not started | now | |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 0 | 0% | queued | now | |
| B2 | 018 | ORPHANS, BACKUP | 7 | 0 | 0% | queued | now | |
| B3 | 012 | PINS | 4 | 0 | 0% | queued | now | |
| B4 | 008 | PREVIEW, RESULTS | 7 | 0 | 0% | waiting | H2 | |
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

## 5. Handoffs

| Id | From → to | What | State | Date |
|---|---|---|---|---|
| H1 | A → B | EPC-014 on `dev` | delivered | 2026-12-19 |
| H2 | A → B | 008 COMMENT, INTEGRATION | waiting | |
| H3 | A → B | 012 EVENTS, INSPECT (LIVE later) | waiting | |
| H4 | A → B | 011 ORCHESTRATOR, ATTENTION | waiting | |
| H5 | B → A | 012 EXPORT, SUMMARY | waiting | |
| H6 | A → B | 012 INSIDE | waiting | |
| H7 | B → A | 012 PINS, 013 USAGE, PRICING | waiting | |
| H8 | A → B | 006 ROUND | waiting | |
| H9 | A → B | all of 006 | waiting | |

## 6. Tasks in flight (both lines; remove a row once it is `on dev`)

| Task | Line | Stage | Gate | Review | Branch / worktree | Updated |
|---|---|---|---|---|---|---|
| EPC-008 data model | A | design check (Opus, read-only) running | — | the plan's rows predate EPC-004 and EPC-007: which card records get a table, which are events, which are fields of the card; one source of truth for each | dev (read-only) | 2026-12-20 |
| WORK-07 | A | implementing (Opus) | — | — | task/WORK-07 in .worktrees/WORK-07 | 2026-12-20 |

## 7. Waiting on the user

| # | Decision | Since | Blocks |
|---|---|---|---|
| 1 | Merge `dev` into `main` (nothing pushed; about 1900 commits ahead) | 2026-12-18 | release only |
| 2 | Commit identity fallback when no Git identity is set (IDENTITY-FALLBACK) | 2026-12-18 | nothing now |
| 3 | Close the Emergency Stop window gap (flow and trial runs started in the 5 s before a stop takes hold) | 2026-12-19 | nothing now |
| 4 | The word for a session's size: the dialog, Home and the Turn note say "Appetite"; a reviewer proposed "Size" (the options already read "Small 15 min") | 2026-12-19 | nothing now (TEAM-11 keeps "Appetite") |
| 5 | Estimates from history: the criterion says an owner's past cards "on the same model"; the code prefers the same model and, below 3 such cards, counts any model of the same tier. Keep it as a preference, or make it a rule (then fewer cards get a history-based estimate) | 2026-12-20 | nothing now (the code keeps the preference) |
