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
- **EPC-007** (epic/EPC-007-specification-and-planning): CHECKED, PLAN, OWNER on the epic.
- **feature/EPC-007-ESTIMATE** (7786853e): 01, 02, 04, 04B, 04C, 05, 06 (UI cleanup) merged.
  ESTIMATE-03 (driver hooks, new `session_estimates.rs`) is in its fix run: rows come from
  `invocations` (a span never holds the wait for a run slot), `card_done` follows the session's
  columns, the refresh is a free function also called by the Board's PATCH. Then 03B (routes,
  new `estimate_routes.rs`; `harness_of` must be read without opening an outdated workspace, and
  actuals need a per-session query), the full gate and the feature review.
  Rows were split because each mixed concerns in files over 800 lines. Contract (8e296556):
  `card_run_intervals` carries project, flow, agent and `card_done`;
  `HarnessRegistry::estimate_defaults`; `CardActual` and `SessionEstimateResponse`.
  Routes: `GET /api/flows/{id}/pre-run-estimate?project_id=`, `GET /api/sessions/{id}/estimate`.
- **feature/EPC-007-SIZE** (cut from the ESTIMATE feature, which it needs): SIZE-01 in its fix
  run (review FIX: flow saves, import, duplicate and restore dropped the appetite policy).
  Rulings: the overrun warning fires at 1.0 times the appetite; the policy is on
  `FlowConfigFile.appetite` and travels with the file like its settings; Auto with no `Size:`
  line falls back to Medium (SIZE-02); SIZE-03 must parse `appetite` and the three session
  fields in TS and let `AppetiteExceeded` through the attention filter in `sessionStore.ts`.
- **Then:** SIZE 2-3, TEAM 1-8, the epic into `dev`. Briefs carry binding notes
  (`task-open.sh <id> --note`); the oxlint 1.97.0 fixes are on `dev` (dca8105a) and on both features.
- **Left over (small):** the selected total calls two history sources with different sample
  counts "mixed sources"; ranges have no hours ("1667 min"); `first_estimate` is still stored
  when no card could be estimated (the UI hides it).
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
322 of 624 plan rows done (52%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002, 003, 004, 005, 009, 023, 024.
In progress: 007 (A), 014 (A; COACH later), 018 (STORE, SECURITY, LOCK, CONSENT done).
Split of the rest: `docs/plan/PARALLEL-PLAN.md` §3.
