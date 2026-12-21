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
| **Whole plan** | 708 | 497 | 70% | 10 epics on `dev` (+ EPC-008 Line A `ff6bede5`, EPC-012 H3 `45c6b6da`) | — |
| **Line A** | 258 | 146 | 57% | `LIVE` (012), `CHAT`, `ORCHESTRATOR`, `QUESTIONS` (011), `ENVIRONMENT` (018) and `COACH` (014) side by side; contracts for `ATTENTION`, `INSIDE`, `KEYS`, `CUSTOM` running | H4: 011 ORCHESTRATOR, ATTENTION |
| **Line B** (second harness) | 145 | 43 | 30% | B0 to B3 on `dev` (M1 `a1bccaea`); B4 (`RESULTS`, `PREVIEW`) done on `lane-b` (`19a61b69`); **H3 delivered (`45c6b6da`), B5 unblocked** | H5: EXPORT and SUMMARY from 012 |

## 2. Epics

| Epic | Rows | Done | % | State |
|---|---|---|---|---|
| E00, 001, 002, 003, 004, 005, 007, 009, 023, 024 | 333 | 333 | 100% | on dev (007 since 2026-12-20, a5c678f4) |
| 014 Prompt Lab | 17 | 13 | 76% | on dev except COACH (Line A, A7): contract merged, 02 and 03 split into 02, 02B, 03, 03B |
| 018 Local trust | 31 | 21 | 68% | STORE, SECURITY, LOCK, CONSENT, ORPHANS, BACKUP on dev; ENVIRONMENT in progress (04B in its fix round after gate and review; then 06 and the new 07) |
| 008 Card completion | 75 | 68 | 91% | Line A done on `dev` (`ff6bede5`, schema 35); PREVIEW and RESULTS are Line B's (B4, unblocked) |
| 012 Run visibility | 69 | 23 | 33% | `PINS` (M1), `EVENTS` & `INSPECT` (H3, `45c6b6da`, schema 37) on `dev`; `LIVE` (Line A) & B5 unblocked |
| 011 Human coordination | 38 | 14 | 37% | CHAT: feature review FIX (6 required), fixes merged (CHAT-05), second full gate queued, fix review next; ORCHESTRATOR 01, 02, 05, 05B merged, 03 implementing; QUESTIONS 01, 06, 07B merged, 02 and 02B implementing; ATTENTION contract and pre-flight running |
| 010 Knowledge plugin | 19 | 16 | 84% | B1 on dev (M1); FILES is B7 |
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
| A2 | 008 | BOARD (01-06, 02B, 02C, 02D) | 9 | 9 | 100% | on `dev` (`ff6bede5`, schema 35) | — | 2026-12-20 |
| A2 | 008 | WORK (01-12) | 12 | 12 | 100% | on `dev` (`ff6bede5`, schema 35; WORK-11 tightened + merged `ed373500`) | — | 2026-12-20 |
| A2 | 008 | QA (01-11) | 11 | 11 | 100% | on `dev` (`ff6bede5`, schema 35) | — | 2026-12-20 |
| A2 | 008 | DIFF (01-06, 05B) | 8 | 8 | 100% | on `dev` (`ff6bede5`, schema 35) | — | 2026-12-20 |
| A2 | 008 | REVIEW (01, 01B, 01C, 02, 02B, 02C, 03-05) | 10 | 10 | 100% | on `dev` (`ff6bede5`, schema 35) | — | 2026-12-20 |
| A2 | 008 | COMMENT (H2) | 5 | 5 | 100% | on `dev` (`ff6bede5`, schema 35) | — | 2026-12-20 |
| A2 | 008 | ADVICE | 5 | 5 | 100% | on `dev` (`ff6bede5`, schema 35; ADVICE-04 merged `c68e526f`) | — | 2026-12-20 |
| A2 | 008 | INTEGRATION (H2) | 8 | 8 | 100% | on `dev` (`ff6bede5`, schema 35; INTEGRATION-09 critical review fixes `ed0f6cb5`) | — | 2026-12-20 |
| A3 | 012 | EVENTS (H3) | 5 | 5 | 100% | on `dev` (`45c6b6da`, schema 36) | — | 2026-12-21 |
| A3 | 012 | INSPECT (H3) | 5 | 5 | 100% | on `dev` (`45c6b6da`, schema 37) | — | 2026-12-21 |
| A3 | 012 | LIVE (01-07, 04B) | 8 | 8 | 100% | all eight tasks merged (07 at `aa72f7bf`); two Fable feature reviews running (daemon half, UI half); then the fixes, the full gate and the run against an isolated daemon | `feature/EPC-012-LIVE` | 2026-12-21 |
| A4 | 011 | CHAT (01-05, 04B) | 6 | 5 | 83% | CHAT-05 merged (`f1e3168b`); its fix review found two new small defects, fixed by the orchestrator (`78d78850`); the second full gate failed on one card-review test that passed 3 of 3 runs alone (load); third full gate PASS on `78d78850` (1288 UI tests); the browser check is running (Fable), then the merge into the epic | `feature/EPC-011-CHAT` | 2026-12-21 |
| A4 | 011 | ORCHESTRATOR (H4; 01-07, 03B, 03C, 04B, 05B) | 11 | 4 | 36% | in progress (01, 02, 05, 05B merged; 03 built, Fable review FIX (4 required), fix round running on a branch that now holds CHAT-05; then 04, 04B, 03B and a new small task for tool-call records; 07; 06 implementing on the reviewed chat drawer, the branch holds CHAT-05 since `357206c3`; 03C, new, records each coordinator command as a tool call) | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| A4 | 011 | QUESTIONS (01-08, 02B, 03B, 04B, 06B, 07B) | 13 | 5 | 38% | in progress (01, 02, 06, 07B merged; the branch holds CHAT-05 and ORCHESTRATOR-02 since `335c2a81`; 08 merged; 03 implementing; 02B at its gate; then 04 → 04B → 05 after ORCHESTRATOR-03 and LIVE are in the branch) | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| A4 | 011 | ATTENTION (H4) | 3 | 0 | 0% | contract and pre-flight (Fable) running; branch cut from the QUESTIONS feature | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| A5 | 012 | INSIDE (H6; 01-08 split into 22 rows) | 22 | 1 | 5% | contract merged (`05f8497c`), rulings in the feature note; 02, 06 and 07 implementing; 03, 03B, 03C and 04 wait for a recorded stream of each CLI (asked of the user); 06C, 06D and 04B wait for LIVE in the branch | `feature/EPC-012-INSIDE` | 2026-12-21 |
| A6 | 018 | ENVIRONMENT (01-07, 03B, 04B) | 9 | 6 | 67% | in progress (01, 02, 03, 03B, 04, 05 merged; 04B: fast gate red (2 tests) and Fable review FIX (5 required), one fix round running; 07 added: commits that run hooks get the filtered environment; 06 after 04B: a key that bills is held from the CLI that reads it) | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| A7 | 014 | COACH (01-05, 02B, 03B) | 7 | 3 | 43% | in progress (01, 02, 02B merged; 03 at its fast gate, then a storage review; 05 implementing beside it; then 03B, 04) | `feature/EPC-014-COACH` | 2026-12-21 |
| A8 | 006 | KEYS, CUSTOM, CONTEXT, CHANGES, MIXED, HANDOVER, NESTED, ROUND (H8), TREE | 40 | 0 | 0% | started 2026-12-21: epic branch cut from `dev`; KEYS-01 and CUSTOM-01 contract and pre-flight (Fable) running | `epic/EPC-006-custom-and-composite-work` | 2026-12-21 |
| A9 | 015 | ASSET, ASSETPATH, ART, MEDIA, STUDIO | 25 | 0 | 0% | queued | — | |

When a feature starts, A8 and A9 get split into one line per feature.

## 4. Line B features (copied from `LANE-B-STATUS.md`)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | on `dev` with checkpoint M1 (a1bccaea) | now | 2026-12-20 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 16 | 100% | on `dev` with checkpoint M1 (a1bccaea) | now | 2026-12-20 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 7 | 100% | on `dev` with checkpoint M1 (a1bccaea) | now | 2026-12-20 |
| B3 | 012 | PINS | 4 | 4 | 100% | on `dev` with checkpoint M1 (a1bccaea) | now | 2026-12-20 |
| B4 | 008 | PREVIEW, RESULTS | 7 | 7 | 100% | done on `lane-b` (`19a61b69`, ready for M2) | H2 | 2026-12-21 |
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
| H2 | A → B | 008 COMMENT, INTEGRATION | delivered (`ff6bede5`) | 2026-12-20 |
| H3 | A → B | 012 EVENTS, INSPECT (LIVE later) | delivered (`45c6b6da`) | 2026-12-21 |
| H4 | A → B | 011 ORCHESTRATOR, ATTENTION | waiting | |
| H5 | B → A | 012 EXPORT, SUMMARY | waiting | |
| H6 | A → B | 012 INSIDE | waiting | |
| H7 | B → A | 012 PINS, 013 USAGE, PRICING | waiting | |
| H8 | A → B | 006 ROUND | waiting | |
| H9 | A → B | all of 006 | waiting | |

## 6. Tasks in flight (both lines; remove a row once it is `on dev`)

| Task | Line | Stage | Gate | Review | Branch / worktree | Updated |
|---|---|---|---|---|---|---|
| LIVE-01 | A | merged (`c4d637e7`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-012-LIVE` | 2026-12-21 |
| LIVE-02 | A | merged (`ab6476b7`) | PASS (fast) | SHIP (Fable; 0 required, 8 of 10 polish applied) | `feature/EPC-012-LIVE` | 2026-12-21 |
| LIVE-03 | A | merged (`86297c29`) | PASS (fast, on the fix) | FIX (Fable; 5 required, 10 polish), then SHIP on the fix (Fable; no new finding) | `feature/EPC-012-LIVE` | 2026-12-21 |
| LIVE-04 | A | merged (`4cc961dc`) | PASS (fast) | feature review running | `feature/EPC-012-LIVE` | 2026-12-21 |
| LIVE-04B | A | merged (`9f59b383`) | PASS (fast) | feature review running | `feature/EPC-012-LIVE` | 2026-12-21 |
| LIVE-06 | A | merged (`b053a243`) | PASS (fast) | feature review running | `feature/EPC-012-LIVE` | 2026-12-21 |
| LIVE-07 | A | merged (`aa72f7bf`) | fast: every step passed but one racy test of the session finish (not in the diff), which passed when run again | feature review running | `feature/EPC-012-LIVE` | 2026-12-21 |
| LIVE-05 | A | merged (`2f81f4ac`) | PASS (fast) | feature review running | `feature/EPC-012-LIVE` | 2026-12-21 |
| CHAT-01 | A | merged (`eea1717a`; also on the epic branch) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-011-CHAT` | 2026-12-21 |
| CHAT-02 | A | merged (`c2e78a01`) | PASS (fast) | SHIP (orchestrator read the routing; one fix added) | `feature/EPC-011-CHAT` | 2026-12-21 |
| CHAT-03 | A | merged (`c3a76c9a`) | PASS (fast) | feature review running | `feature/EPC-011-CHAT` | 2026-12-21 |
| CHAT-04 | A | merged (`2311f0bc`) | PASS (fast) | feature review pending | `feature/EPC-011-CHAT` | 2026-12-21 |
| CHAT-04B | A | merged (`a2e10791`) | PASS (fast) | feature review and visual check pending | `feature/EPC-011-CHAT` | 2026-12-21 |
| ORCHESTRATOR-01 | A | merged (`df3bab8e`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| ORCHESTRATOR-05 | A | merged (`9aa4d5f4`) | PASS (fast) | feature review pending | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| ORCHESTRATOR-05B | A | merged (`ee4af624`) | PASS (fast) | feature review pending | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| CHAT-05 | A | merged (`f1e3168b`) plus the fix of its fix review (`78d78850`, by the orchestrator) | PASS (fast, by the implementer); the feature's third full gate PASS | FIX on the fix review (Fable: all 6 applied; 2 new small defects), both fixed with tests | `feature/EPC-011-CHAT` | 2026-12-21 |
| ORCHESTRATOR-02 | A | merged (`b1b5b53f`) | PASS (fast) | feature review pending | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| ORCHESTRATOR-03 | A | fix round done (`6e395437`; all 11 items; +651 non-test in all) | PASS (fast, `8128cdd0`); fast gate on the fix running | FIX (Fable; 4 required, 8 polish), fix-only re-review running | `task/ORCHESTRATOR-03` | 2026-12-21 |
| ORCHESTRATOR-06 | A | built (`a75b6076`, +158 non-test) | fast gate running | orchestrator read the usage folding; browser check with the feature | `task/ORCHESTRATOR-06` | 2026-12-21 |
| QUESTIONS-01 | A | merged (`9615a8e8`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-02 | A | merged (`a4a20de6`) | PASS (fast, +519 non-test) | SHIP (orchestrator read the rules and the quoting of answers); feature review pending | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-06 | A | merged (`779177e0`) | PASS (fast) | SHIP (orchestrator read the client and the store); feature review pending | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-07B | A | merged (`44f070bd`) | PASS (fast) | SHIP (orchestrator read the diff); feature review and visual check pending | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| KEYS-01 | A | contract and pre-flight (Fable) | — | — | `task/KEYS-01` | 2026-12-21 |
| CUSTOM-01 | A | contract and pre-flight (Fable) | — | — | `task/CUSTOM-01` | 2026-12-21 |
| COACH-01 | A | merged (`4953ba4f`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-014-COACH` | 2026-12-21 |
| ENVIRONMENT-01 | A | merged (`89c342aa`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-02 | A | merged (`9802612e`) | PASS (fast) | SHIP (orchestrator read the filter) | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-03 | A | merged (`a0826eee`) | PASS (fast) | feature review pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-05 | A | merged | PASS (fast) | feature review and visual check pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| COACH-02 | A | merged (`5328d2ad`) | PASS (fast) | feature review pending | `feature/EPC-014-COACH` | 2026-12-21 |
| COACH-02B | A | merged (`850b5304`) | PASS (fast) | feature review pending; joined with 02 by the orchestrator | `feature/EPC-014-COACH` | 2026-12-21 |
| COACH-03 | A | fix (`c729438d`, by the orchestrator) at its fast gate | PASS (fast, before the fix) | FIX (Fable; 1 required, 6 polish): a live review could be marked as left by a stopped daemon and lose its result | `task/COACH-03` | 2026-12-21 |
| ENVIRONMENT-04 | A | merged (`a32defdc`) | PASS (fast) | feature review pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-04B | A | fix round (Opus xhigh) | FAIL (fast: a stale Codex argument test; a broken settings file now refuses the run) | FIX (Fable; 5 required, 3 of them ruled by the orchestrator, 8 polish) | `task/ENVIRONMENT-04B` | 2026-12-21 |
| ENVIRONMENT-03B | A | merged (`259f2763`) | PASS (fast) | feature review pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| QUESTIONS-02B | A | implementing (Opus xhigh) | — | — | `task/QUESTIONS-02B` | 2026-12-21 |
| QUESTIONS-03 | A | implementing (Opus xhigh): the store and the routes of questions | — | — | `task/QUESTIONS-03` | 2026-12-21 |
| QUESTIONS-08 | A | merged (`528a46d6`) | PASS (fast, +25 non-test) | SHIP (orchestrator read the diff and raised the templates' versions) | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| COACH-05 | A | implementing (Opus xhigh; against the contract with a fake client) | — | — | `task/COACH-05` | 2026-12-21 |
| ATTENTION-01 | A | contract and pre-flight (Fable) | — | — | `task/ATTENTION-01` | 2026-12-21 |
| INSIDE-01 | A | merged (`05f8497c`) | PASS (fast, +636 non-test) | SHIP (orchestrator; six rulings in the feature note) | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-02 | A | implementing (Opus xhigh): the pure sub-agent tree and the token reconciler | — | — | `task/INSIDE-02` | 2026-12-21 |
| INSIDE-06 | A | implementing (Opus xhigh): the store of sub-agents and watched processes | — | — | `task/INSIDE-06` | 2026-12-21 |
| INSIDE-07 | A | implementing (Opus xhigh): the domain client and store of a run's inside | — | — | `task/INSIDE-07` | 2026-12-21 |

## 7. Waiting on the user

| # | Decision | Since | Blocks |
|---|---|---|---|
| 1 | Merge `dev` into `main` (nothing pushed; 2,964 commits ahead) | 2026-12-18 | release only |
| 2 | Commit identity fallback when no Git identity is set (IDENTITY-FALLBACK) | 2026-12-18 | nothing now |
| 3 | Close the Emergency Stop window gap (flow and trial runs started in the 5 s before a stop takes hold) | 2026-12-19 | nothing now |
| 4 | The word for a session's size: the dialog, Home and the Turn note say "Appetite"; a reviewer proposed "Size" (the options already read "Small 15 min") | 2026-12-19 | nothing now (TEAM-11 keeps "Appetite") |
| 5 | Estimates from history: the criterion says an owner's past cards "on the same model"; the code prefers the same model and, below 3 such cards, counts any model of the same tier. Keep it as a preference, or make it a rule (then fewer cards get a history-based estimate) | 2026-12-20 | nothing now (the code keeps the preference) |
| 6 | EPC-008 defaults I chose where the product text leaves room (say if you want otherwise): a card whose checks did not pass in a flow with no card gate returns to the Backlog flagged for the next round; a merge conflict goes back to the developer once per approval; a loop ended by time or tokens with the checker still rejecting shows as "QA not passed" with the reason; the shipped team's Review step keeps its adviser node, which then runs once per card; after BOARD-02B the only move by hand is "return to Backlog" (CR-V1-0330); with YOLO on, a card that the checker of its own gate rejected is not approved by YOLO: it is sent back once with the finding, and a second rejection waits for you (REVIEW-02C, not built yet; today YOLO approves it when its earlier checks passed) | 2026-12-20 | nothing |
