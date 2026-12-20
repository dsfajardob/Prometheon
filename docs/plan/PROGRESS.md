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
| **Whole plan** | 641 | 351 | **55%** | 9 epics on `dev` | — |
| **Line A** (Claude Code) | 191 | 36 | 19% | A1 EPC-007: the three features are in the epic branch and `dev` is merged into it (aa69522a: 13 conflicts in 8 files resolved by keeping both sides, the workspace schema version is 31, wire types regenerated; check, clippy, rustfmt, tsc and the bundle check pass). The full gate with Rust is running; then the epic audit (Opus) and the merge into `dev` | H2: COMMENT and INTEGRATION from 008 |
| **Line B** (second harness) | 145 | 0 | 0% | B0 setup not started | H5: EXPORT and SUMMARY from 012 |

## 2. Epics

| Epic | Rows | Done | % | State |
|---|---|---|---|---|
| E00, 001, 002, 003, 004, 005, 009, 023, 024 | 283 | 283 | 100% | on dev |
| 007 Spec and planning | 50 | 50 | 100% | Line A, in progress (ESTIMATE-03 and 04 split into five rows plus a cleanup row and two rows from the feature review; SIZE-02 and TEAM-02 split in two; SIZE-05 for a driver bug a review confirmed; TEAM-07 split in three, plus two engine rows its review asked for; four cleanup rows from the reviews, TEAM-09 to 12) |
| 014 Prompt Lab | 15 | 10 | 67% | on dev except COACH (Line A, A7) |
| 018 Local trust | 27 | 8 | 30% | STORE, SECURITY, LOCK, CONSENT on dev |
| 008 Card completion | 42 | 0 | 0% | waits for 007 TEAM |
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
| A1 | 007 | ESTIMATE (02, 03, 03B, 04, 04B, 04C, 06, 07, 08) | 9 | 9 | 100% | done, on the epic (6a94831d) | epic/EPC-007-specification-and-planning | 2026-12-19 |
| A1 | 007 | SIZE (01, 02, 02B, 03, 04, 05) | 6 | 6 | 100% | done, on the epic | epic/EPC-007-specification-and-planning (8e3459a9) | 2026-12-19 |
| A1 | 007 | TEAM (01, 02, 02B, 03-06, 07A-07E, 07, 08, cleanup 09-12, 12B) | 21 | 21 | 100% | merged into the epic (7e52b500) | feature/EPC-007-TEAM (8201845f, holds the whole epic) | 2026-12-20 |
| A2 | 008 | BOARD | 3 | 0 | 0% | queued | — | |
| A2 | 008 | WORK | 6 | 0 | 0% | queued | — | |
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
| ESTIMATE-03 | A | merged | green (fast; +502 non-test lines) | FIX, one fix run; re-review FIX, fixed by the orchestrator | feature/EPC-007-ESTIMATE (569b112a) | 2026-12-19 |
| TEAM-01 | A | merged | green (fast) | SHIP | feature/EPC-007-TEAM | 2026-12-19 |
| SIZE-02 | A | merged | green (fast) | FIX, one fix run, re-review SHIP | feature/EPC-007-SIZE (127f786a) | 2026-12-19 |
| SIZE-02B | A | merged | green (fast) | SHIP | feature/EPC-007-SIZE | 2026-12-19 |
| TEAM-02 | A | merged | green (fast, second run; the first was red only on the load-sensitive trigger test) | FIX (a copy with no version took today's shipped version on its next save), one fix run, checked by the orchestrator | feature/EPC-007-TEAM (764ca153) | 2026-12-19 |
| SIZE-SYNC (ESTIMATE into SIZE) | A | merged (54cb82a4: two conflicts resolved by the orchestrator), plus one contract commit (f90dc25f: both estimate reads carry the minutes each appetite allows) | green (fmt, clippy, 6 daemon test files, daemon lib, flow-engine, tsc, vitest session, specta) | orchestrator | feature/EPC-007-SIZE | 2026-12-19 |
| SIZE-05 | A | merged | green (fast, run by the orchestrator: +36 non-test lines, +398 test lines) | SHIP | feature/EPC-007-SIZE | 2026-12-19 |
| SIZE-04 | A | merged | green (fast, third run by the orchestrator: +183 non-test lines, +332 test lines; two runs before it failed only on the load-sensitive trigger test that `dev` already fixed) | FIX, then the fix checked by the orchestrator against each finding | feature/EPC-007-SIZE (b0e19756) | 2026-12-19 |
| SIZE (feature) | A | merged into the epic | green (full, with Rust, on b0e19756; after the review's TypeScript fix green again without the Rust part: 945 UI tests) | FIX: a flow imported through the UI lost its own minutes per size (the UI's parser dropped the field); fixed by the orchestrator (01d06757, 3 files, one test). Hard constraints held; screenshots of the new-session dialog in both themes | epic/EPC-007-specification-and-planning (8e3459a9) | 2026-12-19 |
| TEAM-SYNC | A | merged: the TEAM feature now holds the whole epic (ESTIMATE and SIZE complete); one conflict resolved by the orchestrator (both fields kept in the flow-file parser) | green: format, clippy (workspace), Specta, definitions, tsc, oxlint, 953 UI tests, engine, Git, contracts, the daemon's library and 11 daemon test files | — | feature/EPC-007-TEAM (392d67ad) | 2026-12-19 |
| SIZE-03 | A | merged | green (fast, both runs; +222 non-test lines) | FIX (amber on the upper end, the warning tone on other notes, two times at the gate), one fix run, checked by the orchestrator | feature/EPC-007-SIZE (e1d9e659) | 2026-12-19 |
| TEAM-02B | A | merged | green (fast, second run; the first was red on one owner-routing test that passes alone; +449 non-test lines) | FIX, then the fix checked by the orchestrator against each finding | feature/EPC-007-TEAM (96bb71b5) | 2026-12-19 |
| TEAM-05 | A | merged | green (fast; +312 non-test lines, +216 test lines) | FIX, then the fix checked by the orchestrator against each finding | feature/EPC-007-TEAM | 2026-12-19 |
| TEAM-07 | A | merged (2d5c8af8): the shipped team flow is the Standard product team, version 2 | green (fast; +0 non-test lines, +504 test lines) | FIX, three findings fixed in one run and checked by the orchestrator: Integration is an Any step, three nodes are told what to write, the developers capture no folders of this repository | feature/EPC-007-TEAM | 2026-12-19 |
| TEAM-08 | A | merged (f870b340): the suite that runs the shipped team through real sessions with one fake CLI (four tests) | green (fast: +0 non-test lines, +1147 test lines; 10 of 10 loaded runs; run again after the tip was merged in) | FIX, two findings in the test files fixed in one run and checked; every acceptance item held | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-07E | A | merged (1a14045e): the shipped team runs a session (usable talk lines only; a repair starts from the unit's branch; the selection gate after Planning) | green (fast: +40 non-test lines, +399 test lines; vitest 953; a first run was red only on one UI test timing out under load) | FIX, one finding in a test only, fixed by the orchestrator (three assertions); the code passed | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-09 | A | merged (31a46bdf): one reading of a verdict; Codex and OpenCode protocol objects off the result port | green (fast: +75 non-test lines, +269 test lines, on the branch with the feature tip) | FIX, one finding fixed in one run and checked: a run that recovers from an error still succeeds | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-11 | A | merged (d0762d32): the UI keeps a flow file whole (nested keys too), one import per flow, the agent page offers its update, the size said one way | green (fast, run by the orchestrator on the branch with the feature tip: +252 non-test lines, +239 test lines; vitest on the changed files 746) | FIX, three findings fixed in one run and checked; DESIGN.md: no finding | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-07C | A | merged (de1e70f1): a per-card run keeps the order of the connections, so the checker's rejection reaches the developer | green (fast, the orchestrator's run; after the feature tip was merged in: engine, loop_feedback, owner_routing, spec002, spec005, golden files unchanged) | SHIP | feature/EPC-007-TEAM | 2026-12-19 |
| TEAM-12 | A | merged (5801e63a): the take-back test waits for a signal instead of a fixed sleep; the routes test's own store write reads again; two estimate tests | green (fast: +0 non-test lines, +181 test lines; checked again with the feature tip) | SHIP; it confirmed the daemon race in eleven handlers (row TEAM-12B) | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-12B | A | merged (f2750662): a session route does not answer 409 to a caller that sent no version; two transactions open write-first | green (fast, run by the orchestrator on the branch with the feature tip: +460 non-test lines, most of them moved, +249 test lines) | FIX, two findings fixed in one run and checked | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-10 | A | merged (bc34daf4): a locked document holds in every later step (put back on every finding); a template is judged by its content | green (fast, run by the orchestrator: +411 non-test lines, +280 test lines; checks run again after the last two merges came in) | FIX (the lock did not hold), fixed in one run and checked; the orchestrator made the check fail closed | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-12C | A | merged (cd4643c6): three load-sensitive tests, each with its cause named and nothing weakened | green (fast: +0 non-test lines, +39 test lines; each changed file 15 of 15 under load; run again after the tip was merged in) | FIX, one finding fixed in one run and checked (the asset test proves the lazy path on stores with no background tasks) | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-12D | A | merged (ac5893a9): the coordinator's clock is tokio's, so the loop-timeout tests run on a paused clock | green (fast: +24 non-test lines, +4 test lines; 30 of 30 under load; engine 326 passed after the tip was merged in) | SHIP, no finding | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM feature | A | merged into the epic (7e52b500); two UI defects from the screenshots fixed by the orchestrator first (b3d413c7) | green: full with Rust at a65f5479 (run 2; run 1 red on one lint line of TEAM-08's fake CLI, fixed, and on the trigger test that fails under load); fast on the fix (tsc, lint, vitest --changed 381 passed) | SHIP, no required finding: the eight hard constraints hold, the storage boundary named (definition files and their history in the app's data folder, everything else in the workspace), one reading of an answer, version offers judged one way. Six later items carried to EPC-008 and EPC-016 (first: the UI drops about 20 fields of an agent file on import). Screenshots (light and dark, with the team's fake CLI): Home offered Approve on a select-cards gate after a cold start, and the Plan said 'because you chose to' of a card the size limit put off; both fixed, the first with a test that fails on the old code | epic/EPC-007-specification-and-planning | 2026-12-20 |
| EPC-007 close | A | `dev` merged into the epic (aa69522a); full gate green; epic audit FIX, fix run (Opus) running | green (full, with Rust, at aa69522a: tsc, type-aware lint, vitest 989 passed, design tokens, definitions bundle, rustfmt, wire types, clippy, cargo test of the workspace) | audit (Opus): FIX, one required finding that only the merge causes: the Undo of the first edit of a shipped agent writes a file with no definition version, which is then offered an update to the version it already is (the original version recorded by `dev`'s history carries none; the epic's restore writes what the revision carries). Fix run 1 of 1 dispatched with a test. The rest holds: the eight resolutions, no stale card Git state, one history per agent, schema 31 upgrades a store at 30 from either branch, no price shipped, nothing of a run under the app's data folder. Features against the decomposition: 17 criteria implemented, 1 deferred (EPC-011), 1 without its own test (TEAM-03, carried to the E2E row), 1 doubtful (§7 item 5) | epic/EPC-007-specification-and-planning, .worktrees/TEAM-GATE | 2026-12-20 |
| TEAM-07D | A | merged (f43de595): the prompt names the output the node asks for; one Spec writer is asked for the Size line | green (fast, the orchestrator's run on the branch with the feature tip: +160 non-test lines, +392 test lines) | FIX, both findings fixed in one run and checked | feature/EPC-007-TEAM | 2026-12-20 |
| TEAM-07A | A | merged | green (fast; +60 non-test lines; engine tests green; no golden file changed) | SHIP | feature/EPC-007-TEAM (03094065) | 2026-12-19 |
| TEAM-07B | A | merged | green (fast; +193 non-test lines, +267 test lines), and verified by the orchestrator together with the feature tip | FIX, then the fix checked by the orchestrator against each finding | feature/EPC-007-TEAM (e6a0b189) | 2026-12-19 |
| TEAM-03 | A | merged (orchestrator edit: the components were already declarative; only test names were left) | green (fast; +7 test lines) | quick look | feature/EPC-007-TEAM | 2026-12-19 |
| TEAM-04 | A | done already (no legacy base flow left in any crate, in the bindings or in the definitions; checked by grep on the feature) | covered by the feature gate | — | feature/EPC-007-TEAM | 2026-12-19 |
| TEAM-06 | A | merged | green (fast, both runs; definitions only) | FIX (five prompt sentences against the parsers), one fix run, checked by the orchestrator | feature/EPC-007-TEAM (5240d19f) | 2026-12-19 |
| ESTIMATE-04C | A | merged | green (fast) | SHIP | feature/EPC-007-ESTIMATE (efd7ca5c) | 2026-12-19 |
| SIZE-01 | A | merged | green (fast, after the fix) | FIX, one fix run, re-review SHIP | feature/EPC-007-SIZE (a7381382) | 2026-12-19 |
| ESTIMATE-03B | A | merged | green (fast) | SHIP | feature/EPC-007-ESTIMATE (d8ba8a03) | 2026-12-19 |
| FTR-ESTIMATE (feature) | A | merged into the epic (6a94831d; same tree as the gated tip) | green (full --rust on 49a59071: tsc, oxlint, vitest 932, tokens, bundle, rustfmt, specta, clippy, cargo test) | FIX, fixed by ESTIMATE-07 and 08 (each reviewed) | epic/EPC-007-specification-and-planning | 2026-12-19 |
| ESTIMATE-07 | A | merged | green (fast, second run; the first was red on one trigger test that passes alone) | FIX (one gap), fixed by the orchestrator with a test | feature/EPC-007-ESTIMATE (49a59071) | 2026-12-19 |
| ESTIMATE-08 | A | merged | green (fast) | FIX, then SHIP (the fix matches the two findings) | feature/EPC-007-ESTIMATE | 2026-12-19 |
| ESTIMATE-04 | A | merged | green (fast) | SHIP | feature/EPC-007-ESTIMATE (51b92ead) | 2026-12-19 |
| ESTIMATE-04B | A | merged | green (fast) | FIX, fixed by the orchestrator (6 lines) | feature/EPC-007-ESTIMATE (c906dee3) | 2026-12-19 |
| ESTIMATE-06 | A | merged | green (fast) | SHIP | feature/EPC-007-ESTIMATE (7786853e) | 2026-12-19 |

## 7. Waiting on the user

| # | Decision | Since | Blocks |
|---|---|---|---|
| 1 | Merge `dev` into `main` (nothing pushed; about 1900 commits ahead) | 2026-12-18 | release only |
| 2 | Commit identity fallback when no Git identity is set (IDENTITY-FALLBACK) | 2026-12-18 | nothing now |
| 3 | Close the Emergency Stop window gap (flow and trial runs started in the 5 s before a stop takes hold) | 2026-12-19 | nothing now |
| 4 | The word for a session's size: the dialog, Home and the Turn note say "Appetite"; a reviewer proposed "Size" (the options already read "Small 15 min") | 2026-12-19 | nothing now (TEAM-11 keeps "Appetite") |
| 5 | Estimates from history: the criterion says an owner's past cards "on the same model"; the code prefers the same model and, below 3 such cards, counts any model of the same tier. Keep it as a preference, or make it a rule (then fewer cards get a history-based estimate) | 2026-12-20 | nothing now (the code keeps the preference) |
