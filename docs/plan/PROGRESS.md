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
| **Whole plan** | 660 | 383 | **58%** | 10 epics on `dev` | — |
| **Line A** (Claude Code) | 210 | 68 | 32% | A2 EPC-008 Card completion. The data model is ruled (plan §5.1, EPC-008): a card's state stays in the session record, one path in the driver moves a card and writes the card and its event together, the event log is the move history; of the nine tables the rows named only `card_file_views` and `review_comments` are built. BOARD rows rewritten (01, 02, 02B, 03); BOARD-01, DIFF-01 and WORK-07 merged into their features; DIFF-02 (the Git side of the diff) merged too; BOARD-02 (the one move path) implementing; the WORK, QA and REVIEW rows are being rewritten | H2: COMMENT and INTEGRATION from 008 |
| **Line B** (second harness) | 145 | 0 | 0% | B0 setup not started | H5: EXPORT and SUMMARY from 012 |

## 2. Epics

| Epic | Rows | Done | % | State |
|---|---|---|---|---|
| E00, 001, 002, 003, 004, 005, 007, 009, 023, 024 | 333 | 333 | 100% | on dev (007 since 2026-12-20, a5c678f4) |
| 014 Prompt Lab | 15 | 10 | 67% | on dev except COACH (Line A, A7) |
| 018 Local trust | 27 | 8 | 30% | STORE, SECURITY, LOCK, CONSENT on dev |
| 008 Card completion | 61 | 32 | 52% | Line A, A2: starting with BOARD (PREVIEW and RESULTS are Line B's, B4) |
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
| A2 | 008 | BOARD (01, 02, 02B, 02C, 02D, 03, 04) | 7 | 6 | 86% | 01, 02, 02B, 02C, 03 and 04 are in the epic (ab303b63): the Board's UI went in behind a UI gate and screens in both themes (six columns fit at 1440, the facts line fits, Home's card rows only open the board). BOARD-02D follows the driver tasks | feature/EPC-008-BOARD | 2026-12-20 |
| A2 | 008 | WORK (01-10) | 10 | 9 | 90% | WORK-01, 02, 03, 04, 07, 08, 09 and 10 are in the epic (5bf46f27; WORK-04 behind a UI gate). WORK-06 (a Blocked card leaves its step; a card whose prerequisite can no longer finish is Blocked; with only Blocked cards left the session waits naming them and never finishes over them) is merged on the branch (50d98899) and goes into the epic with the next full gate. Left: WORK-05 (needs REVIEW-02 in its base) | feature/EPC-008-WORK | 2026-12-20 |
| A2 | 008 | QA (01-08) | 8 | 7 | 88% | QA-01 to 05 are in the epic. QA-06 and QA-07 are merged on the branch (69ff87ea) and go into the epic with the next full gate: every shipped loop now ends in the round its checker approves and hands the checker's words back, with no engine change. Left: QA-08 (small: the flow editor counts and offers that end condition) | feature/EPC-008-QA | 2026-12-20 |
| A2 | 008 | DIFF (01-06, 05B) | 7 | 5 | 71% | DIFF-01 to 04 (the daemon part and the viewer, schema 32) are in the epic. DIFF-05 (a card's changes open from the Board in a drawer with a remembered width, and as a page inside the session) is merged on the branch (b1db06c2). Next: DIFF-05B (the diff of one large or generated file: no route serves it yet) and DIFF-06 (the merged and reviewed commits, after REVIEW-02 is in the epic) | feature/EPC-008-DIFF | 2026-12-20 |
| A2 | 008 | REVIEW (01, 01B, 01C, 02, 02B, 02C, 03-05) | 9 | 5 | 56% | REVIEW-01, 01B, 01C and 03 are in the epic. REVIEW-02 (a card's review in the driver: the gate with the card in Human Review in one write, the merge at approval logged with its commit, the send back's note to every unit) is merged on the branch (f26d737f). Next: the conflict retry (02B), the send back that reaches no builder with YOLO's rule for a rejected card (02C), the team's Review step (04), the review page (05) | feature/EPC-008-REVIEW | 2026-12-20 |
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
| WORK-07 | A | merged (153615e1): the UI keeps every key of an agent file on import (it kept 21 of 41); parity tests for the agent file, both documents, the session template and three bindings | green (fast: tsc, lint, vitest 766) | SHIP, no required finding; what is left is a carried row (the parser of a bound harness node) | feature/EPC-008-WORK | 2026-12-20 |
| BOARD-01 | A | merged (5a4844f1): a move's reason (`finished`, `requeued`, `sent_back_to_fix`, `merge_blocked`, `returned`) and comment, `column_entered_at_utc_ms`, `ReturnCard` refused until BOARD-02B; no migration | green (fast with Rust, twice) | FIX, one finding (`merged` was logged where nothing was merged), fixed by the orchestrator, gated again | feature/EPC-008-BOARD | 2026-12-20 |
| BOARD-02 | A | merged (26405961): a pure rule per move reason; `move_card` takes the stored column as the move's start and writes the card and its event in one transaction; `sync` carries stored columns | green (fast with Rust, on both commits: clippy and every test of flow-daemon and flow-engine; +383 non-test lines) | FIX (1 required: a test held its card with a sleep), fixed in one run and checked; the write, the version check, the locks and the event order were checked and stand | feature/EPC-008-BOARD | 2026-12-20 |
| BOARD-02B | A | merged (03d8f4e9): the return route and `ReturnCard`, the engine's `CardReturned`, PATCH 409 and create 422 for a column, seven tests set their column in the store, a blocked merge is tried again when the session goes on | green (fast with Rust, on both commits; +261 non-test lines) | FIX (1 required: a card depending on a returned card stalled the round), fixed in one run and checked | feature/EPC-008-BOARD | 2026-12-20 |
| BOARD, daemon part (01, 02, 02B) | A | merged into the epic (938a2074) before the feature's UI task, so that the rows that need the move path can start | green (full, `--rust`, at 03d8f4e9: tsc, oxlint, vitest 989, definitions, rustfmt, Specta, clippy, cargo test of the workspace) | MERGE: no required finding. One way changes a column; one event per move in the card's transaction; a restart mid-round rebuilds the same state; every wire addition is optional; the schema did not change. Until BOARD-03 the board's old move buttons show the daemon's refusal in a banner (degraded, not broken); the remarks are in the rows of BOARD-02C and BOARD-03 | epic/EPC-008-card-completion | 2026-12-20 |
| DIFF-01 | A | merged (5e98314f): the card diff wire types and `card_file_views` (workspace schema 32) | green (fast with Rust) | SHIP, no required finding; its remarks are in the rows of DIFF-02 and DIFF-03 | feature/EPC-008-DIFF | 2026-12-20 |
| DIFF-02 | A | merged: `card_diff`, `file_lines`, `file_raw` read Git objects only; nothing from the request or the repository's config becomes an option or starts a program; output capped while read; a stable patch hash | green (fast with Rust, both commits) | FIX, three required findings (a program `check-attr` could start, an unbounded read, an unstable hash), fixed in one run with a test for each, checked by the orchestrator | feature/EPC-008-DIFF | 2026-12-20 |
| DIFF-04 | A | merged (33f24ad6): `CardDiffViewer` takes everything as props; what was loaded for a file is keyed by the two commits, the patch hash and the path | green (fast, on the first commit and on the fix: tsc, oxlint, vitest 388; +505 non-test lines, over the ~400 target) | FIX (4 required: an older diff's loaded lines on a newer one, a sticky error, split-view overlap, missing tests), fixed in one run and checked | feature/EPC-008-DIFF | 2026-12-20 |
| QA-03 | A | merged (9b910133): a value beats a Skip on one port; the team's developers hand their report to the checker and its prompt names it (flow version 3); one reader of a verdict in conditions, an approval pair with no readable answer takes its false branch | green (fast with Rust, on both commits; the daemon's whole suite on the first, its four team suites on the fix) | FIX (2 required: the report reached the port but not the command line; the pair fired on an empty port), fixed in one run and checked | feature/EPC-008-QA | 2026-12-20 |
| QA-04 | A | merged (f9f3e04f): a text handed on a connected port reaches a prompt that names only the brief; the rule reads the port's last forward connection, as a run does; a prompt loses only the line breaks an empty value leaves | green (fast with Rust, on the last commit; the daemon's whole suite on the first). Two runs of the fix failed in `git_isolation_integration` while a full gate ran beside them; alone six of six | FIX (1 required: any connection instead of the last), fixed in one run and checked | feature/EPC-008-QA | 2026-12-20 |
| WORK-01 | A | merged (ea8e062e): nine move reasons with their pure rule, `conflict_retry_used` and the per-folder `folder_commits` on the card, three read-only types; one boxed call in the driver, because a daemon test overflowed its stack with the larger card type | green (fast with Rust: tsc, oxlint, vitest 995, Specta, clippy and every test of contracts, engine and daemon; +158 non-test lines) | SHIP: no required finding. The rule matches the row, every wire addition is optional, no struct literal site rebuilds a stored card. The cause named in the stack fix's commit and comment is wrong (one `exec`, not two); WORK-10 corrects the comment | feature/EPC-008-WORK | 2026-12-20 |
| WORK-10 | A | merged (ce2f4bbd): all 37 futures over 16 KiB in the daemon are boxed where they are awaited; `clippy::large_futures` with a 16 KiB limit; a guard test runs the deepest known scenario on a 1.5 MiB thread. The scenario went from over 1.75 MiB to about 1.44 MiB of stack in a debug build; 1 MiB was the aim and was not reached (the stack goes to the functions' own frames). Measured beside it: built at optimisation level 1 the same scenario passes with 384 KiB | green (fast with Rust: rustfmt, clippy with all targets, every test of the daemon; +80 non-test lines) | SHIP: every changed line is a boxed call, the lint or the corrected comment; nothing changes behaviour | feature/EPC-008-WORK | 2026-12-20 |
| DIFF-03 | A | merged (61060c8b): four routes under the session's card (diff, lines, raw, viewed marks); the diff resolved three ways (merged pair, since the last review, live); marks keyed by card, folder and path | green (fast with Rust, three runs: the first failed in the read-only audit test that lists every GET, fixed; +533 non-test lines, over the 400 target) | FIX (1 required: no session branch answered 404, not 409), fixed in one run and checked; every access check passed. With the fix: a bad query is 422 in one error shape, a reftable repository gets a plain refusal, a test finds `.git` and `.prometheon` unchanged by the GETs | feature/EPC-008-DIFF | 2026-12-20 |
| REVIEW-01 | A | merged (f2daf6b1): one gate per card where the flow declares a card gate; a card stays out of Done while its gate is open, sent back or held; a send back reruns every unit of that card and no other; YOLO decides per card. One correction also where no card gate is declared: a card an earlier per-card step did not pass no longer starts the later one | green (fast with Rust, both commits: clippy and every test of the engine and the daemon; +200 non-test lines) | FIX (3 required, each proved with probes), fixed in one run and proved closed by the same probes. The review of the fix found one more defect, left to REVIEW-01B by the rule of one fix run: a rework that fails for good after a send back leaves the session with no command | feature/EPC-008-REVIEW | 2026-12-20 |
| REVIEW-01B | A | merged (74e54a2b): only a unit in flight counts as activity; a failed rework is shown as the Failed hold of its step beside the card gates that wait; a turn gets one hold per pass and the failure wins. The older silence of flows with no card gate ends with it | green (fast with Rust, both commits: clippy and every test of the engine and the daemon; +41 non-test lines) | FIX (1 required, small), fixed in one run and checked. A second, independent reviewer found no state where the empty answer was meant | feature/EPC-008-REVIEW | 2026-12-20 |
| REVIEW-01C | A | merged (e1347f07): a unit that waits to run again no longer reopens its turn when its card will not run this round (not open, or sent back by an earlier step); a send back gives no new attempt to a unit of a card that is not open; completing a turn already completed is no progress and logs a warning. The shipped team reached the defect through a card that depends on another | green (fast with Rust, all three commits: clippy and every test of the engine and the daemon; +29 non-test lines) | PASS on the three changes, proved in four variants; one silent stop of the same family found by a probe, fixed in one run with an engine test and a daemon test that fail without it, and checked | feature/EPC-008-REVIEW | 2026-12-20 |
| REVIEW-03 | A | merged (996a67fc): `GET /api/sessions/{id}/cards/{card_id}/reviews` answers the card's decisions oldest first (a send back's note, who decided, the round, and after an approval the commit of the merge logged for it), from three reads of the store and no Git | green (fast with Rust: clippy and every test of the daemon; +171 non-test lines) | PASS, no required finding: read-only to the bottom, the queries use the schema's indexes, the route is in the audit of GET routes. Two rare wrong pairings are a carried row | feature/EPC-008-REVIEW | 2026-12-20 |
| QA-02 | A | merged (f131befe): a per-card run whose loop did not pass folds a false verdict before its checkpoint, so the card is not merged, also after a restart; the leaving move records the rounds, the check's result, the flag and first try in one write, with the break named in plain words; YOLO flags only what the check did not pass; a card whose checker is off runs once; a new card's limit comes from the flow's loop; a leaving move missed by a stop is made when the driver starts | green (fast with Rust, both commits: clippy and every test of the daemon; +156 non-test lines) | FIX (1 required, in the tests), fixed in one run and checked: a test on the shipped team fails without the fold and without the rebuild of the verdict. The move made at the driver's start has no test of its own | feature/EPC-008-QA | 2026-12-20 |
| QA-05 | A | merged (3983ad99): the binder gives the prompt a slot for every port, other than a Text port, that a loop's continue output feeds; it is empty in round 1 (round 1 is byte for byte as before) and from round 2 shows the value under the heading 'What the check of the last round found'; a Text port is exactly as before | green (fast with Rust, both commits: clippy and every test of the engine and the daemon; +83 non-test lines) | FIX (1 required, proved by running), fixed in one run and checked. Passed: a single-pass renderer, the value as prompt text only, the session path proved by the daemon test, nothing written back into a definition | feature/EPC-008-QA | 2026-12-20 |
| QA-06 | A | merged (c7a0c215): the team's two loop-back connections start at the checker's text port and the flow is version 4; round 2 of the developer's prompt holds the checker's words under one heading and nothing of the CLI's event; the loops end as before. A checker on a CLI with no JSON result used to hand back the loop's entry value as the finding: fixed by the same change | green (fast with Rust: tsc, oxlint, vitest 1006, definitions, rustfmt, clippy and every test of the daemon; +0 non-test lines, +105 test lines); both test files that read the team pass with QA-02 merged in | PASS (the readers of the handed-back value checked one by one; a probe with the connections put back fails the round-2 test) | feature/EPC-008-QA | 2026-12-20 |
| QA (02, 05) and REVIEW (01C, 03) into the epic | A | merged into the epic (eb227868, 3ac08c6c); the epic's tree equals the gated tree (44b27b80); every feature branch but BOARD was brought to the epic's tip | green (full with Rust: tsc, oxlint, vitest 1006, design tokens, definitions, rustfmt, Specta, clippy, cargo test of the workspace) | each task's own review | epic/EPC-008-card-completion | 2026-12-20 |
| REVIEW-02 | A | merged (f26d737f): a card's gate opens with the card in Human Review, the gate's row, the turn's waiting status and the events in one store transaction; an approval merges the card, moves it to Done and logs the merge with its commit in that write; a send back's note reaches every unit of the card that runs again and its count grows with the move; the verdict of a step with the card gate only advises | green on the second run (fast with Rust: rustfmt, clippy and every test of the daemon; +304 non-test lines, +482 test lines); the first run failed on the YOLO test whose weakness is older (cause now in its carried row) | PASS, no required finding (two probes, the stack guard untouched). Remarks went to rows: REVIEW-02B, 02C, 04, 05 and DIFF-06 | feature/EPC-008-REVIEW | 2026-12-20 |
| QA-07 | A | merged (69ff87ea): the four other loop templates ran to their cap however early the checker approved (the shipped code-and-QA loop ran 5 of 5 rounds with QA approving in round 1) and handed the writer the CLI's event; they now end on `approved == true` read from the checker's own answer and hand its text back; the four checkers answer with the bare word approved or rejected; each file is version 2; no engine change | green (fast with Rust, both commits: tsc, oxlint, vitest 1021, definitions, rustfmt, clippy and every test of the daemon; +0 non-test lines, +205 test lines); the new test fails on the old files (5 rounds against 1) | FIX (1 required: `tpl_small_fix` still asked for JSON), fixed in one run with a case that runs that template, and checked | feature/EPC-008-QA | 2026-12-20 |
| WORK-06 | A | merged (50d98899): a Blocked card leaves its step and a whole review covers the other cards; a card whose prerequisite can no longer finish this round is Blocked with the prerequisite named; a card a person returned is taken up by the next round (or the session stops at its round limit); with only Blocked cards left the session waits on the last per-card step naming them, never Completed; one plain sentence for how a failed card's run ended | green (fast with Rust on the fix: rustfmt, cargo check, clippy and every test of flow-daemon and flow-engine; +226 non-test lines, +608 test lines); the fix run's first gate failed on one older test whose expectation the rule changes | FIX (1 required), fixed in one run and checked. Left in rows: a whole review over no card; retry and finish at the wait have no test; a folder's write probe was once seen by a checkout check | feature/EPC-008-WORK | 2026-12-20 |
| WORK-04 | A | merged (02384a30): on the graph a working node shows its light, its count and one chip per card; a per-card turn says 'N of M cards have moved on'; the Board's light pulses exactly for the cards worked on now, and a card's last move shows in plain words only where it adds something; the store keeps the derived values across partial answers, takes a read whole (no working nodes means none) and reads once per burst; the header's 'Needs you' equals Home's rows | green (fast, both commits: tsc, oxlint, vitest of the changed packages 695, design tokens; +245 non-test lines, +193 test lines); UI gate of the branch green (vitest 1027) and merged into the epic (5bf46f27, tree equal to the gated one) | FIX (3 required: one reproduced, one proven by a mutation), fixed in one run and checked | feature/EPC-008-WORK | 2026-12-20 |
| DIFF-05 | A | merged (b1db06c2): 'View changes' in a card's menu opens a drawer with the card's diff (width remembered, never wider than the window); Expand shows it as a page inside the session and Collapse or Escape returns; a changed diff loads again once per read; viewed marks are sent and put back when refused; a folder switch with more than one linked folder; the card's QA verdict. 'Load diff' for a large or generated file shows only when the page can serve it (DIFF-05B) | green (fast, both commits: tsc, oxlint, vitest of the changed packages 945, design tokens; +472 non-test lines, above the 400 target, +216 test lines) | FIX (1 required), fixed in one run with seven small items and checked. `DESIGN.md` §4 now says a keyed drawer may be wider | feature/EPC-008-DIFF | 2026-12-20 |
| DIFF-05B | A | dispatched (Opus): the diff route answers one named file with its changed lines (`path` and `commit`, a cap of its own, refusals with a sentence), and the page's 'Load diff' uses it; no new route and no new wire type | - | - | task/DIFF-05B | 2026-12-20 |
| QA-08 | A | dispatched (Antigravity, Neon high; the first Line A task under the 2026-12-20 split): the flow editor says a loop's end in plain words, counts `exit_when` as an end condition, offers 'Ends when the checker approves' and gives a new loop that default | - | - | task/QA-08 | 2026-12-20 |
| BOARD (03, 04) into the epic | A | merged into the epic (ab303b63); the epic's tree equals the gated tree (a4510208) | green (full without Rust, the diff against the epic was UI only: tsc, oxlint, vitest 1021, design tokens, definitions) | each task's own review; screens of the Board, Home, the Summary and the dialogs in both themes looked at: right. Two small things seen went to rows (the header's count against Home's; an output listed twice on the Summary) | epic/EPC-008-card-completion | 2026-12-20 |
| LINT-01 (Line B's Q2) | A | merged into `dev` (c1210a39) and into the epic (ce38a1c1): five lint warnings (three intended effect dependencies get the one-line exception with its reason, a shadowed name in the definitions script is renamed). The gate did not show them: the linter prints no count line in this environment; `gate.sh` now runs it with `--deny-warnings` (1be985a0) | green (fast: tsc, oxlint with 0 warnings in the default format, vitest 989, design tokens, definitions) | the orchestrator's look (comments and a rename, no behaviour) | dev | 2026-12-20 |
| BOARD-04 | A | merged (b62c136f): Home's rows for a Blocked card, a card with no gate and a turn at a card's gate only open the board, and Approve decides an open gate; the sidebar's count equals 'Needs you'; the Summary offers Keep and Delete only where the daemon allows them; the shared dialog keeps the focus and gives it back, also to a menu's trigger; on the Board the facts line fits, six columns fit at 1440, text fields are three rows high | green (fast, both commits: tsc, oxlint, vitest of the changed packages 850, design tokens; +147 non-test lines) | FIX (4 required, small), fixed in one run and checked. Passed: the Summary, tokens and wording, no caller's test needed a change | feature/EPC-008-BOARD | 2026-12-20 |
| The Board's screens (BOARD-03 on the epic's daemon) | A | captured by the orchestrator in the isolated copy of the app (scratch ports, fake CLIs; 18 PNGs, light and dark, kept in the scratchpad, never committed); the scratch ports are free again | - | seen: calm, one quiet menu per card, both themes right; three small defects went to BOARD-04 (the facts line overflows the card, the last column is cut at 1440, text fields one row high); known and in their rows: the light pulses for cards in To Test while the session waits (WORK-04), the failure text is the engine's (WORK-06) | feature/EPC-008-BOARD | 2026-12-20 |
| WORK (10) and QA (01, 03, 04) into the epic | A | merged (49726c02), behind one full gate of the tree the two merges give (the epic's tree id equals the gated one, 0b559bd5) | green (full, `--rust`: tsc, oxlint, vitest 995, definitions, rustfmt, Specta, clippy, cargo test of the workspace) | each task's own review; the features get theirs as a whole when their last rows are in | epic/EPC-008-card-completion | 2026-12-20 |
| WORK, first part (01, 07, 08, 09) | A | merged into the epic (15fe8bd4), contracts first; the QA and DIFF branches have the epic merged in and compile with their tests | green (full, `--rust`, at ea8e062e: tsc, oxlint, vitest 995, definitions, rustfmt, Specta, clippy, cargo test of the workspace) | each task's own review (SHIP, or FIX fixed and checked); the feature gets its review as a whole when its last row is in | epic/EPC-008-card-completion | 2026-12-20 |
| QA-01 | A | merged (ed113e9f): six pure rules of a card's loop in the engine, found by the graph's shape; a rejecting verdict on a per-card unit is no approval (takes effect when QA-02 folds it); a loop that ended on its data condition is approved | green (fast, engine, on both commits; the daemon's whole suite on the first) | FIX (1 required: the outcome could disagree with the loop's own exit), fixed in one run and checked | feature/EPC-008-QA | 2026-12-20 |
| BOARD-02C | A | merged (2784397d): one pure rule says when the run holds a card; edits and deletes are decided and written in one step in the driver; a dependency edit carries the change, so two close together both hold; a blocked merge can be tried again (`retry-merge`) | green (fast with Rust, both commits: vitest 989, Specta, clippy, every test of contracts, engine and daemon; the first run failed once in a load-sensitive test) | FIX (1 required: two dependency edits on one card could lose one), fixed in one run and checked. Not done, to get a row: a card that arrives after a per-card step of the round completed skips that step | feature/EPC-008-BOARD | 2026-12-20 |
| WORK-03 | A | merged (16405422): active nodes and the progress count (`moved_on` of `selected`) derived at read and never stored; the round's selection read from the round's own decision in the log; the selection gate refuses a choice that leaves out a direct prerequisite | green (fast with Rust, both commits: vitest 995, Specta, clippy, every test of contracts, engine and daemon; +289 non-test lines) | FIX (1 required, proved with a probe: cards nobody chose were counted while the selection gate waited), fixed in one run and checked | feature/EPC-008-WORK | 2026-12-20 |
| BOARD (02C) and DIFF (01-04) into the epic | A | merged (364cdbeb, 7d3464cb), behind one full gate of the tree the two merges give (the epic's tree id equals the gated one, ada3cc10) | green (full, `--rust`: tsc, oxlint, vitest 1006, definitions, rustfmt, Specta, clippy, cargo test of the workspace) | each task's own review; the features get theirs as a whole when their last rows are in | epic/EPC-008-card-completion | 2026-12-20 |
| WORK-02 | A | merged (3e11dc71): the stored column follows the work (started, checking, findings returned with the round number, failed), every move through the driver's one path; a pure table says which move a starting unit asks for; a watched run's events are read from one subscription and a replay by run id | green (fast with Rust, both commits: clippy and every test of the engine and the daemon, the stack guard included; +310 non-test lines) | FIX (1 required: a card removed from the store stopped the whole driver), fixed in one run and checked. Passed: one path, no move lost or doubled, no test weakened | feature/EPC-008-WORK | 2026-12-20 |
| WORK (02, 03) and REVIEW (01, 01B) into the epic | A | merged (82f5cc28, 7f778487), behind one full gate of the tree the two merges give (the epic's tree id equals the gated one, 67bf0fed) | green (full, `--rust`: tsc, oxlint, vitest 1006, definitions, rustfmt, Specta, clippy, cargo test of the workspace) | each task's own review; the features get theirs as a whole when their last rows are in | epic/EPC-008-card-completion | 2026-12-20 |
| BOARD-03 | A | merged (a3f366a9): the Board offers only what the daemon does (a return to the Backlog by drag or menu, create and edit of Backlog cards, Delete where allowed, a blocked merge tried again) and shows what the run does (a status light that pulses only while the session runs, loop, tokens, time in the column from one clock, a slide for a fresh move) | green (fast, all three commits: tsc, oxlint, vitest of the changed packages 683, design tokens; +627 non-test lines, net about +230) | FIX (3 required, small), fixed in one run and checked. Passed: every control matches the daemon; clearly calmer; no token rule broken; no test weakened | feature/EPC-008-BOARD | 2026-12-20 |
| WORK-08 | A | merged (3a526c02): the tick reads outside the store cache, opens for writing only when something is due and lets go after; a workspace with no enabled trigger is skipped for a minute or until a trigger changes; the start-up card pass lets its writer go | green (fast with Rust, on both commits; +205 non-test lines; one failure of the first run in a test the task does not reach, recorded as load-sensitive) | SHIP: no required finding; one short run for two remarks, checked against the tick loop | feature/EPC-008-WORK | 2026-12-20 |
| WORK-09 | A | merged (3ca69b50): `parseNodeKind` keeps four keys of a bound node and drops `env`; the profile carries four more keys of an agent file and the export writes them back; a file with no `brain_write` reads false as in the daemon; one `parsePluginOverrides` | green (fast, on both commits: tsc, oxlint, vitest 769; +51 non-test lines) | FIX (1 required: the export lost the four keys), fixed in one run and checked against the daemon's code | feature/EPC-008-WORK | 2026-12-20 |

## 7. Waiting on the user

| # | Decision | Since | Blocks |
|---|---|---|---|
| 1 | Merge `dev` into `main` (nothing pushed; about 1900 commits ahead) | 2026-12-18 | release only |
| 2 | Commit identity fallback when no Git identity is set (IDENTITY-FALLBACK) | 2026-12-18 | nothing now |
| 3 | Close the Emergency Stop window gap (flow and trial runs started in the 5 s before a stop takes hold) | 2026-12-19 | nothing now |
| 4 | The word for a session's size: the dialog, Home and the Turn note say "Appetite"; a reviewer proposed "Size" (the options already read "Small 15 min") | 2026-12-19 | nothing now (TEAM-11 keeps "Appetite") |
| 5 | Estimates from history: the criterion says an owner's past cards "on the same model"; the code prefers the same model and, below 3 such cards, counts any model of the same tier. Keep it as a preference, or make it a rule (then fewer cards get a history-based estimate) | 2026-12-20 | nothing now (the code keeps the preference) |
| 6 | EPC-008 defaults I chose where the product text leaves room (say if you want otherwise): a card whose checks did not pass in a flow with no card gate returns to the Backlog flagged for the next round; a merge conflict goes back to the developer once per approval; a loop ended by time or tokens with the checker still rejecting shows as "QA not passed" with the reason; the shipped team's Review step keeps its adviser node, which then runs once per card; after BOARD-02B the only move by hand is "return to Backlog" (CR-V1-0330); with YOLO on, a card that the checker of its own gate rejected is not approved by YOLO: it is sent back once with the finding, and a second rejection waits for you (REVIEW-02C, not built yet; today YOLO approves it when its earlier checks passed) | 2026-12-20 | nothing |
