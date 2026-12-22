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
| **Whole plan** | 794 | 544 | 69% | 10 epics on `dev` (+ EPC-008 Line A `ff6bede5`, EPC-012 H3 `45c6b6da`) | — |
| **Line A** | 344 | 193 | 56% | `INSIDE-LIVE` & `COACH-GATE` gating; `CONTEXT-02B`, `CONTEXT-03`, `KEYS-03C`, `MASKING-01`, `ASSET-01` merged; `ASSETPATH-03F` & mid-way tasks next | H4: 011 ORCHESTRATOR, ATTENTION |
| **Line B** (second harness) | 145 | 43 | 30% | B0 to B3 on `dev` (M1 `a1bccaea`); B4 (`RESULTS`, `PREVIEW`) done on `lane-b` (`19a61b69`); **H3 delivered (`45c6b6da`), B5 unblocked** | H5: EXPORT and SUMMARY from 012 |

## 2. Epics

| Epic | Rows | Done | % | State |
|---|---|---|---|---|
| E00, 001, 002, 003, 004, 005, 007, 009, 023, 024 | 333 | 333 | 100% | on dev (007 since 2026-12-20, a5c678f4) |
| 014 Prompt Lab | 19 | 17 | 89% | on dev except COACH (Line A, A7): contract merged, 02 and 03 split into 02, 02B, 03, 03B |
| 018 Local trust | 39 | 24 | 62% | STORE, SECURITY, LOCK, CONSENT, ORPHANS, BACKUP on dev; MASKING-01 merged (`9ee0543b`); ENVIRONMENT-06B finishing |
| 008 Card completion | 75 | 68 | 91% | Line A done on `dev` (`ff6bede5`, schema 35); PREVIEW and RESULTS are Line B's (B4, unblocked) |
| 012 Run visibility | 72 | 35 | 49% | `PINS` (M1), `EVENTS` & `INSPECT` (H3, `45c6b6da`, schema 37) on `dev`; `LIVE` (Line A) & B5 unblocked |
| 011 Human coordination | 44 | 29 | 66% | CHAT: feature review FIX (6 required), fixes merged (CHAT-05), second full gate queued, fix review next; ORCHESTRATOR 01, 02, 05, 05B merged, 03 implementing; QUESTIONS 01, 06, 07B merged, 02 and 02B implementing; ATTENTION contract and pre-flight running |
| 010 Knowledge plugin | 19 | 16 | 84% | B1 on dev (M1); FILES is B7 |
| 013 Consumption | 20 | 0 | 0% | — |
| 006 Custom and composite | 74 | 12 | 16% | KEYS-01/02/02B/03/03C, CUSTOM-01/02/03/03B, CONTEXT-01/02B/03 merged; CONTEXT-02, CUSTOM-02B, KEYS-03B finishing; MIXED pre-build check complete |
| 016 Workspace navigation | 22 | 0 | 0% | — |
| 015 Asset production | 58 | 1 | 2% | ASSET-01 merged (`5ad6f192`); ASSETPATH-03F next |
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
| A3 | 012 | LIVE (01-07, 04B) | 8 | 8 | 100% | browser check of the whole feature: FIX (nothing live through the dev server, the Graph lost its nodes while open, text twice, six look findings); fix round running; then a fast gate, a second look, and the merges into the epic branch, INSIDE and QUESTIONS | `feature/EPC-012-LIVE` | 2026-12-21 |
| A4 | 011 | CHAT (01-05, 04B) | 6 | 6 | 100% | DONE: merged into `epic/EPC-011-human-coordination` (`82511e31`) after three full gates, two feature reviews and three browser checks with their fix rounds | `feature/EPC-011-CHAT` | 2026-12-21 |
| A4 | 011 | ORCHESTRATOR (H4; 01-07, 03B, 03C, 04B, 05B) | 12 | 8 | 67% | 04 and 04C merged (`4cf13998`); next 03C, 04B, 03B, 07; the feature stays on its branch until the decision on chat-made cards | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| A4 | 011 | QUESTIONS (01-08, 02B, 03B, 04B, 06B, 07B) | 13 | 9 | 69% | 01, 02, 02B, 03, 03B, 06, 06B, 07B, 08 merged; 04 needs ORCHESTRATOR-04 and LIVE in the branch | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| A4 | 011 | ATTENTION (H4; 8 rows) | 8 | 6 | 75% | 02 merged (`2485cdb7`; review FIX applied, the orchestrator read the fix); 02B (one attention.changed frame for every tab; a project unreadable for a moment keeps its rows) implementing; then 02C and the feature gate with a browser check | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| A5 | 012 | INSIDE (H6; 25 rows) | 25 | 13 | 52% | 01, 02, 02B, 03, 04, 05, 05B, 05C, 06, 06B, 07, 07B, 07C merged; 03B, 03C, 06C, 06D, 04B wait for LIVE in the branch | `feature/EPC-012-INSIDE` | 2026-12-21 |
| A6 | 018 | ENVIRONMENT (01-07, 03B, 04B, 06B) | 10 | 8 | 80% | 06 built, gate PASS, security review FIX (small): fix round running (the filter is told the CLI that really runs; a CLI with no list is held to every declared key); then the new 06B (the Builder's app-level tick, the limit check gets the ticked key), 07 and the feature gate | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| A6 | 018 | MASKING (new, 7 rows) | 7 | 1 | 14% | 01 merged (`9ee0543b`, gate PASS, review SHIP); 02 to 06 need LIVE in the branch (and `.flow-inputs/` coverage); 07 last | `feature/EPC-018-MASKING` | 2026-12-22 |
| A7 | 014 | COACH (01-07, 02B, 03B) | 9 | 7 | 78% | seven tasks merged (`7bdfb534`); 3-line review fix committed (`0af8f38e`) and fast-gating; browser check and full gate follow | `feature/EPC-014-COACH` | 2026-12-22 |
| A8 | 006 | KEYS, CUSTOM, CONTEXT, CHANGES, MIXED, HANDOVER, NESTED, ROUND (H8), TREE | 74 | 12 | 16% | KEYS-03C (`fd08cb01`), CONTEXT-02B (`d6356021`), CONTEXT-03 (`a71fd5d1`) merged; CONTEXT-02, CUSTOM-02B, KEYS-03B finishing; MIXED pre-build check complete | `epic/EPC-006-custom-and-composite-work` | 2026-12-22 |
| A9 | 015 | ASSET, ASSETPATH, ART, MEDIA, STUDIO | 58 | 1 | 2% | ASSET-01 merged (`5ad6f192`, `AssetFolder` hardened + review SHIP); ASSETPATH-03F next | `feature/EPC-015-ASSET` | 2026-12-22 |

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
| ORCHESTRATOR-03 | A | merged (`7399e478`) | PASS (fast; the known racy test passed on rerun) | FIX, fixed; fix-only review FIX (1 required), applied by the orchestrator | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| ORCHESTRATOR-06 | A | merged (`3f584270`) | PASS (fast, +158 non-test) | SHIP (orchestrator); browser check with the feature | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| QUESTIONS-01 | A | merged (`9615a8e8`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-02 | A | merged (`a4a20de6`) | PASS (fast, +519 non-test) | SHIP (orchestrator read the rules and the quoting of answers); feature review pending | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-06 | A | merged (`779177e0`) | PASS (fast) | SHIP (orchestrator read the client and the store); feature review pending | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-07B | A | merged (`44f070bd`) | PASS (fast) | SHIP (orchestrator read the diff); feature review and visual check pending | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| KEYS-01 | A | merged (`44bce14d`) | PASS (fast, +201 non-test) | SHIP (orchestrator; 8 rulings accepted) | `feature/EPC-006-KEYS` | 2026-12-21 |
| CUSTOM-01 | A | merged (`b39faa8b`) | PASS (fast) on both commits | SHIP (orchestrator; the name rule changed to a warning) | `feature/EPC-006-CUSTOM` | 2026-12-21 |
| COACH-01 | A | merged (`4953ba4f`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-014-COACH` | 2026-12-21 |
| ENVIRONMENT-01 | A | merged (`89c342aa`) | PASS (fast) | SHIP (orchestrator; rulings in the feature notes) | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-02 | A | merged (`9802612e`) | PASS (fast) | SHIP (orchestrator read the filter) | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-03 | A | merged (`a0826eee`) | PASS (fast) | feature review pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-05 | A | merged | PASS (fast) | feature review and visual check pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| COACH-02 | A | merged (`5328d2ad`) | PASS (fast) | feature review pending | `feature/EPC-014-COACH` | 2026-12-21 |
| COACH-02B | A | merged (`850b5304`) | PASS (fast) | feature review pending; joined with 02 by the orchestrator | `feature/EPC-014-COACH` | 2026-12-21 |
| COACH-03 | A | merged (`3966a150`) | PASS (fast, +325 non-test) | FIX (Fable; 1 required), applied | `feature/EPC-014-COACH` | 2026-12-21 |
| ENVIRONMENT-04 | A | merged (`a32defdc`) | PASS (fast) | feature review pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-04B | A | merged (`6d8d8a85`) | PASS (fast) after two fix rounds | FIX twice (Fable), every required fix applied | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-03B | A | merged (`259f2763`) | PASS (fast) | feature review pending | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| QUESTIONS-02B | A | merged (`2f044abb`) | fast: all ok but one lab test file under load; 3 of 3 green on a calm rerun | FIX (Fable; 1 required), applied | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-03 | A | merged (`ede87755`) | fast: every step ok; size +656 against a cap of 650, allowed (the review's fixes) | FIX (Fable; 2 required), both applied | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| QUESTIONS-08 | A | merged (`528a46d6`) | PASS (fast, +25 non-test) | SHIP (orchestrator read the diff and raised the templates' versions) | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| COACH-05 | A | merged (`c9dcd95a`) | PASS (fast, +434 non-test) | SHIP (orchestrator) | `feature/EPC-014-COACH` | 2026-12-21 |
| ATTENTION-01 | A | merged (`de77eda0`) | PASS (fast, first commit; second checked directly) | SHIP (orchestrator; D1 to D10 accepted) | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| INSIDE-01 | A | merged (`05f8497c`) | PASS (fast, +636 non-test) | SHIP (orchestrator; six rulings in the feature note) | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-02 | A | merged (`def28178`) | PASS (fast, +539 non-test); the fix checked by clippy and 13 unit tests | FIX (Fable; 5 required), all applied (+70), the fix read by the orchestrator | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-06 | A | merged (`b57e05e3`; schema 38 on its branch) | fast: every step ok but one flaky test (3 of 3 on rerun) | SHIP (Fable); three polish changes applied | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-07 | A | merged (`39799ba7`) | PASS (fast, +506 non-test) | SHIP (orchestrator) | `feature/EPC-012-INSIDE` | 2026-12-21 |
| ORCHESTRATOR-04 | A | merged (`85d54d9a`) | PASS (fast) on the final commit (+905 non-test, size accepted) | FIX (Fable; 6 required), applied; fix-only reviews: FIX (3 small), applied, then SHIP | `feature/EPC-011-ORCHESTRATOR` | 2026-12-21 |
| ATTENTION-01B | A | merged (`6344bd67`) | PASS (fast); the follow-up by fmt, clippy and its tests | SHIP (Fable); five polish items applied | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| ATTENTION-03 | A | merged (`6b658310`) | PASS (fast, 951 UI tests) | orchestrator look; one fix (overlapping reads) applied | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| INSIDE-02B | A | merged (`3735a15f`) | PASS (fast, +155 non-test) | SHIP (orchestrator) | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-03 | A | merged (`4c01a7bd`) | PASS (fast) on the third run | FIX (Fable; small), applied; a lab run starts no sub-agents (orchestrator) | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-05 | A | merged (`d249e680`) | PASS (fast) twice | FIX (Fable; 3 small), applied | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-06B | A | merged (`bd37a481`) | PASS (fast) | orchestrator look | `feature/EPC-012-INSIDE` | 2026-12-21 |
| ORCHESTRATOR-04C | A | final commit `83fec78f` (the review's one required line applied by the orchestrator) | gate on the final commit queued | FIX (Fable; 3 required), applied; fix-only review FIX (1 line), applied | `task/ORCHESTRATOR-04C` | 2026-12-21 |
| QUESTIONS-03B | A | merged (`f864ac2b`) | PASS (fast) | orchestrator look | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| COACH-03B | A | merged (`a1e4a141`) | PASS (fast) on the fixed commit | FIX (Fable; 3 required), applied | `feature/EPC-014-COACH` | 2026-12-21 |
| ATTENTION-03C | A | merged (`6adade5e`) | PASS (fast, 753 UI tests) | orchestrator look | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| ATTENTION-03B | A | merged (`edbc516d`) | PASS (fast, 199 UI tests) | orchestrator look; browser check with the feature | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| KEYS-02 | A | merged (`5ed6854f`) | PASS (fast) twice | FIX (Fable; 3 small) plus five rulings, applied; fix-only review SHIP | `feature/EPC-006-KEYS` | 2026-12-21 |
| CUSTOM-03 | A | merged (`01751378`) | PASS (fast, 1370 UI tests) | orchestrator look; the name rule ruled | `feature/EPC-006-CUSTOM` | 2026-12-21 |
| ATTENTION-02 | A | merged (`2485cdb7`) | PASS (fast) twice | FIX (Fable; 2 small) plus rulings, applied; the fix read by the orchestrator | `feature/EPC-011-ATTENTION` | 2026-12-21 |
| MASKING-01 | A | merged (`9ee0543b`) | PASS (fast, +557 non-test) | SHIP (independent security & engine review) | `feature/EPC-018-MASKING` | 2026-12-22 |
| CUSTOM-03B | A | merged (`c5f274cd`) | PASS (fast, 541 UI tests) | orchestrator look; browser check with the feature | `feature/EPC-006-CUSTOM` | 2026-12-21 |
| INSIDE-05C | A | merged (`50b83205`) | PASS (fast) three times | FIX twice (Fable security; one leak shown by running each time), applied; the last fix read by the orchestrator | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-05B | A | merged (`a0752856`) | PASS (fast) three times | FIX (Fable; 2 required), applied; fix-only review SHIP | `feature/EPC-012-INSIDE` | 2026-12-21 |
| ENVIRONMENT-06 | A | merged (`f2e850f6`) | PASS (fast) on the fix round | FIX (Fable), applied; fix-only review SHIP | `feature/EPC-018-ENVIRONMENT` | 2026-12-21 |
| ENVIRONMENT-06B | A | new row (the Builder's app-level tick and the limit check, routed to 06 by an earlier ruling and not in its brief) | — | Fable review before its merge | after 06 | 2026-12-21 |
| CUSTOM-02 | A | merged (`87a261b7`) | PASS (fast) three times | FIX (Fable; 2 required), applied; fix-only review FIX (1 required), applied and read by the orchestrator | `feature/EPC-006-CUSTOM` | 2026-12-21 |
| COACH-04 | A | merged (`7bdfb534`) | PASS (fast) twice (+608 non-test) | FIX (Fable; 2 small) plus rulings, applied and read by the orchestrator | `feature/EPC-014-COACH` | 2026-12-21 |
| KEYS-02B | A | merged (`b749da6c`) | PASS (fast) | orchestrator (one correction of its own: the step's name, no false alarm while a code node gives the value) | `feature/EPC-006-KEYS` | 2026-12-21 |
| KEYS-03 | A | merged (`c7248c6f`) | PASS (fast) twice (+273 non-test) | FIX small (Fable), applied by the orchestrator, tests by the implementer | `feature/EPC-006-KEYS` | 2026-12-21 |
| ATTENTION-02B | A | built (`37d6d7be`, +436 non-test) | fast gate running | Fable review running | `task/ATTENTION-02B` | 2026-12-21 |
| INSIDE-04 | A | merged (`67f92436`) | PASS (fast) | orchestrator (two contract rulings); Fable at the feature review | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-07B | A | merged (`dc7f9f36`) | PASS (fast, +254 non-test) | orchestrator look; feature review and browser check | `feature/EPC-012-INSIDE` | 2026-12-21 |
| INSIDE-07C | A | merged (`832a03b3`) | PASS (fast, +391 non-test) | orchestrator look; feature review and browser check | `feature/EPC-012-INSIDE` | 2026-12-21 |
| QUESTIONS-06B | A | merged (`7c12351b`) | PASS (fast, +317 non-test) | orchestrator look; feature review and browser check | `feature/EPC-011-QUESTIONS` | 2026-12-21 |
| CONTEXT-02B | A | merged (`d6356021`) | PASS (fast, +122 non-test) | SHIP (orchestrator; 3 rulings accepted) | `feature/EPC-006-CONTEXT` | 2026-12-22 |
| CONTEXT-03 | A | merged (`a71fd5d1`) | PASS (fast, 1425 UI tests) | SHIP (orchestrator) | `feature/EPC-006-CONTEXT` | 2026-12-22 |
| KEYS-03C | A | merged (`fd08cb01`) | PASS (fast, +175 non-test) | SHIP (independent security & engine review) | `feature/EPC-006-KEYS` | 2026-12-22 |
| ASSET-01 | A | merged (`5ad6f192`) | PASS (fast, +809 non-test, `GATE_ALLOW_LARGE=1`) | FIX (path-safety hardening `1e100c0b`), fix-only review SHIP | `feature/EPC-015-ASSET` | 2026-12-22 |

## 7. Waiting on the user

| # | Decision | Since | Blocks |
|---|---|---|---|
| 1 | Merge `dev` into `main` (nothing pushed; 2,964 commits ahead) | 2026-12-18 | release only |
| 2 | Commit identity fallback when no Git identity is set (IDENTITY-FALLBACK) | 2026-12-18 | nothing now |
| 3 | Close the Emergency Stop window gap (flow and trial runs started in the 5 s before a stop takes hold) | 2026-12-19 | nothing now |
| 4 | The word for a session's size: the dialog, Home and the Turn note say "Appetite"; a reviewer proposed "Size" (the options already read "Small 15 min") | 2026-12-19 | nothing now (TEAM-11 keeps "Appetite") |
| 5 | Estimates from history: the criterion says an owner's past cards "on the same model"; the code prefers the same model and, below 3 such cards, counts any model of the same tier. Keep it as a preference, or make it a rule (then fewer cards get a history-based estimate) | 2026-12-20 | nothing now (the code keeps the preference) |
| 6 | EPC-008 defaults I chose where the product text leaves room (say if you want otherwise): a card whose checks did not pass in a flow with no card gate returns to the Backlog flagged for the next round; a merge conflict goes back to the developer once per approval; a loop ended by time or tokens with the checker still rejecting shows as "QA not passed" with the reason; the shipped team's Review step keeps its adviser node, which then runs once per card; after BOARD-02B the only move by hand is "return to Backlog" (CR-V1-0330); with YOLO on, a card that the checker of its own gate rejected is not approved by YOLO: it is sent back once with the finding, and a second rejection waits for you (REVIEW-02C, not built yet; today YOLO approves it when its earlier checks passed) | 2026-12-20 | nothing |
