# STATUS

Updated 2026-12-21. Live status of **Line A**. Line B's is `docs/plan/LANE-B-STATUS.md`
on branch `lane-b`. Read `docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. **Progress board for both
lines: `docs/plan/PROGRESS.md`** (kept by the orchestrators at every dispatch, gate, verdict and merge). History up to
2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

## User directives active
1. **Two lines of work (2026-12-19):** Line A (Fable orchestrates and validates, Opus implements
   and reviews) keeps the core spine and reviews Line B before `dev`; Line B (Antigravity: strongest
   model orchestrates, Neon/Opus implement) runs `docs/plan/LANE-B.md`. Quality stays with Line A.
2. **Quota (2026-12-16):** no daily slices; pause only at 90% of a 5-hour window or 95% weekly.
3. **Plugins (D-070):** open plugin format, optional, zero cost when off.
4. **Strict GET rule (2026-12-19):** a GET never changes state and never starts a process.
5. **Opus xhigh implements, Fable challenges and reviews (2026-12-21):** Line A is the priority.
   Opus sub-agents at xhigh effort implement; Fable writes contracts and pre-flight notes, reviews,
   and takes what needs the stronger model. CPU caps it: at most 3 building agents (`RULES.md`,
   the 2026-12-21 section). This ends the 2026-12-20 directive that sent Line A to Antigravity.
6. **Shared machine (2026-12-20):** one full gate at a time across both lines (lock in
   `gate.sh`), capped and niced builds, narrow verification in every agy brief (`RULES.md`).
   **Line B's M1 is on `dev`** (a1bccaea, 2026-12-20; reviewed in tab 3). B4 waits for H2.

## Line A now
- **EPC-007 is on `dev`** (a5c678f4, 2026-12-20): CHECKED, PLAN, OWNER, ESTIMATE, SIZE, TEAM (schema 31).
- **EPC-008 Card completion is on `dev`** (`ff6bede5`, 2026-12-20; post-merge fixes through `ee115059`): BOARD, WORK, QA, DIFF, REVIEW, COMMENT, ADVICE, INTEGRATION — **H2 delivered**, schema 35. Line B completed B4 (`RESULTS`, `PREVIEW`) on `lane-b` (`19a61b69`).
- **EPC-012 `EVENTS` + `INSPECT` are on `dev`** (`45c6b6da`, 2026-12-21; full `--rust` gate green, Vitest 1265/1265, Carbon gateway `SHIP`) — **H3 delivered to Line B**, **workspace schema 37** (36 = event scope/stream columns, 37 = per-iteration invocation snapshots & `>64 KB` CAS blob refs). Next on Line A: `EPC-012 LIVE` (`LIVE-01..05`).
- **In flight since 2026-12-21:** `LIVE` (012), `CHAT`, `ORCHESTRATOR`, `QUESTIONS` (011), `COACH` (014) and
  `ENVIRONMENT` (018), each on its epic branch cut from `dev` (`d05b00bb`); contracts and pre-flight notes
  running for `ATTENTION` (011), `INSIDE` (012), `KEYS` and `CUSTOM` (006).
- **Restart 2026-12-21 17:22:** the session's sub-agents were cut off; committed work was re-gated, the two
  half-done tasks (CHAT-05, QUESTIONS-02) were resumed from their worktrees. The agents' rulebooks
  `_line-a-implementer.md` and `_line-a-contract-agent.md` were missing and are rewritten.
  Each feature's rulings are in `.worktrees/_orchestration/recheck/<FEATURE>.md` (not tracked by Git).
- **Stack:** the driver's deepest call needs 1.44 of a 2 MiB stack in a debug build (a guard test trips at 1.5; then split `exec`'s arms).
- Tasks in flight, gates and verdicts: `docs/plan/PROGRESS.md` §6.

## Handoffs to Line B
- **H1 delivered 2026-12-19:** EPC-014 Prompt Lab on `dev` (5c1cc801). Line B's B0-03 follow-ups can start.
- **H2 delivered 2026-12-20:** EPC-008 Card completion on `dev` (ff6bede5; schema 35: `COMMENT`, `INTEGRATION`, `BOARD`, `WORK`, `QA`, `DIFF`, `REVIEW`, `ADVICE`). Line B's B4 (`PREVIEW`, `RESULTS`) is unblocked.
- **H3 delivered 2026-12-21:** EPC-012 `FTR-EVENTS` + `FTR-INSPECT` on `dev` (`45c6b6da`; schema 37; full `--rust` gate green, Vitest 1265). Line B's B5 (`EXPORT`, `TIMELINE`, `SUMMARY`, `PROJECTDASH`, `CALENDAR`, `COMPARE`, `WALL`) is unblocked.

## Waiting on the user
1. Merge `dev` into `main` (nothing is pushed; `dev` is 2,964 commits ahead).
2. The commit identity fallback when no Git identity is set (IDENTITY-FALLBACK).
3. Whether to close the Emergency Stop window gap (flow and trial runs started in the 5 s before a
   stop takes hold escape it).
4. The word for a session's size: "Appetite" (kept) or "Size".
5. Estimates from history: cards "on the same model" as a preference (kept) or as a rule.
6. One short real run of `claude` and of `codex` (a first run and a resumed one), started by hand
   by the user or with the user's leave, to record each CLI's stream once. The LIVE-02 review
   (2026-12-21) believes two token counts are too high on `dev` today and nobody can prove it
   without a real stream: Claude repeats a message's usage on each content-block line (input side
   about 2 to 3 times too high on a run that is cut), and a resumed Codex session states the whole
   session's total again. Tests never call a real CLI, so this is the user's call.

## Line A backlog (small, not in the plan rows)
- `projects_routes` evict() on workspace removal or relocation can close a pool a request holds.
- Resolve a conflict fix card's owner before `bring_target_in`; a routing test through
  `compile_turn_slice`; PlanView `ownerLabel` step titles in `describe_routes`.
- A route listing a workspace's past invocations (lab recorded-run picker).
- Token counts, after the recordings of "Waiting on the user" 6: a per-message key on
  `CliHarnessBackend` (default method) so a fold keeps the latest usage per message instead of
  adding repeats (Claude), and a baseline for a resumed Codex session. About 40 lines each.
- Each open session holds two sockets since the event stream is wired in the app (LIVE-06): the
  shared stream and the one `watchSession` opens through `connectSessionEvents`. Join them.
- A run started from the flow workbench names no session, so its nodes cannot show live activity
  (the run start answer and `NodeStateChanged` carry only a run id).
- LIVE: a custom program's run ticket and its `task_progress` helper; a hint on a failed run when a
  sign-in variable was held back (ENVIRONMENT); the Codex class still passes `-c` (marked
  deprecated in codex 0.179.0), re-read against that version's help.
- QUESTIONS: after an answer the node always runs again from the start with the answers in its
  prompt; resuming inside the CLI's own session ("04C") is not in the plan. The unused
  `AgentToolCall::AskUser`, `GetAnswer` and `AgentToolResult::Pending` (a call that waits) are
  retired or kept at the feature review.
- FTR-RECOVERY: CLI conversation resume is never planned; TURN later items; QUEUE QueueWait gap
  (see the archive for details).

## Known flaky tests (rerun once; a second failure is real)
`steps_progress_in_order_and_prerequisites_hold`, `turn_transitions_integration::a_stopped_daemons…`,
`provider_detect::timeout_guard_aborts_hanging_probe…` (Line B's B0-02 takes them),
`cards_board_integration::card_text_routes_refuse_secrets_control_chars_and_oversize_values` (seen 2026-12-21 under load).

## Process lessons
- Never `git stash` (shared by every worktree); never `while pgrep -f` loops (they match
  themselves); in zsh quote `"${B}:path"` and split pid lists with `${=pids}`.
- Make check worktrees with `wt-new.sh`; read gate results from its own exit line and `== ` lines.
- Run vitest from the worktree root (the root `vitest.config.ts` gives jsdom).
- Tests start daemons that detect only fakes (PROBE-01); never a real CLI.

## Tracker
492 of 692 plan rows done (71%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002, 003, 004, 005, 007, 009, 023, 024.
In progress: 008 (Line A done on `dev` ff6bede5; B4 PREVIEW/RESULTS on `lane-b` 19a61b69), 010, 012 (`EVENTS`, `INSPECT`, `PINS` on `dev` 45c6b6da; `LIVE` + B5 next), 018 (B: M1 on dev), 014 (COACH later).
Split of the rest: `docs/plan/PARALLEL-PLAN.md` §3.
