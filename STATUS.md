# STATUS

Updated 2026-12-19. Live status of **Line A** (Claude Code). Line B's is `docs/plan/LANE-B-STATUS.md`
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

## Line A now
- **EPC-007** (epic/EPC-007-specification-and-planning): CHECKED, PLAN, OWNER on the epic. Three
  features are open, each cut from the one before (merge them into the epic in this order).
- **feature/EPC-007-ESTIMATE** (569b112a): all merged but ESTIMATE-03B (implementing: the two
  read-only routes in a new `estimate_routes.rs`, per-card actuals, five small store fixes).
  Then the full gate (`--rust`), the feature review, the merge into the epic.
  ESTIMATE-03 as merged: one `card_run_intervals` row per agent invocation (never the wait for
  a run slot; a cut run is taken along by the card's next finished run), `card_done` follows
  the session's columns, `refresh_session_estimate` is a free function also called by the
  Board's PATCH; a GET must never call it, `sync_card_done` or `insert_run_intervals`.
- **feature/EPC-007-SIZE** (20d93c09, holds the ESTIMATE feature up to 569b112a): SIZE-01
  merged. SIZE-02 was split: SIZE-02 (implementing: appetite in the prompts, Auto from the
  spec's `Size:` line, plan fit refused once, follow-up cards name a size) and SIZE-02B (queued,
  runs beside it: default at launch, one overrun warning, attention item). Contract 2ebda713:
  `CreateSessionRequest.appetite`, `StructuredCardDraft.later` and an optional `size`,
  `Session.appetite_warned_at_utc_ms`; three empty modules are registered for the two tasks.
  Rulings: warn at 1.0 times the appetite; Auto with no `Size:` line is Medium; the policy
  travels with the flow file like its settings. SIZE-03 (UI) needs its own write path for the
  policy (a graph save cannot set or clear it), must parse `appetite` and the session fields in
  TS and let `AppetiteExceeded` through the attention filter in `sessionStore.ts`.
- **feature/EPC-007-TEAM** (cut from SIZE at 2ebda713): TEAM-01 implementing
  (`definition_version` in the files, carried on every write; `update_available_version` only
  on the documents, never stored). Then TEAM-02..08.
- **Notes for dispatch** (`task-open.sh <id> --note`): ready ones are in the session scratchpad
  only; rewrite from the rows and this file if it is gone. The oxlint 1.97.0 fixes are on `dev`
  (dca8105a) and on all three features.
- **Left over (small):** the selected total calls two history sources with different sample
  counts "mixed sources"; ranges have no hours ("1667 min"); a PATCH that moves a card answers
  with the estimate from before its refresh (`PlanEstimated` follows).
- **EPC-014** merged into `dev` (5c1cc801): LAB, LABSCORE, PROMPTVER; workspace schema 30. COACH
  stays Line A (A7, after INSIDE). **EPC-007 must renumber its schema step to 31** (ESTIMATE-01's
  `epc007_card_run_intervals.sql` also took 30) when it merges `dev` in.
- **Next after EPC-007:** EPC-008 (A2).

## Handoffs to Line B
- **H1 delivered 2026-12-19:** EPC-014 Prompt Lab on `dev` (5c1cc801). Line B's B0-03 follow-ups can start.

## Waiting on the user
1. Merge `dev` into `main` (nothing is pushed; `dev` is about 1900 commits ahead).
2. The commit identity fallback when no Git identity is set (IDENTITY-FALLBACK).
3. Whether to close the Emergency Stop window gap (flow and trial runs started in the 5 s before a
   stop takes hold escape it).

## Line A backlog (small, not in the plan rows)
- `projects_routes` evict() on workspace removal or relocation can close a pool a request holds.
- Resolve a conflict fix card's owner before `bring_target_in`; a routing test through
  `compile_turn_slice`; PlanView `ownerLabel` step titles in `describe_routes`.
- A route listing a workspace's past invocations (lab recorded-run picker).
- FTR-RECOVERY: CLI conversation resume is never planned; TURN later items; QUEUE QueueWait gap
  (see the archive for details).

## Known flaky tests (rerun once; a second failure is real)
`queued_launches_survive_a_restart…` (fixed on `dev` by POOL-01; older branches still show it),
`steps_progress_in_order_and_prerequisites_hold`, `turn_transitions_integration::a_stopped_daemons…`,
`provider_detect::timeout_guard_aborts_hanging_probe…` (Line B's B0-02 takes them).

## Process lessons
- Never `git stash` (shared by every worktree); never `while pgrep -f` loops (they match
  themselves); in zsh quote `"${B}:path"` and split pid lists with `${=pids}`.
- Make check worktrees with `wt-new.sh`; read gate results from its own exit line and `== ` lines.
- Run vitest from the worktree root (the root `vitest.config.ts` gives jsdom).
- Tests start daemons that detect only fakes (PROBE-01); never a real CLI.

## Tracker
324 of 627 plan rows done (52%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002, 003, 004, 005, 009, 023, 024.
In progress: 007 (A), 014 (A; COACH later), 018 (STORE, SECURITY, LOCK, CONSENT done).
Split of the rest: `docs/plan/PARALLEL-PLAN.md` §3.
