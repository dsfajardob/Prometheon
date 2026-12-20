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
- **EPC-007** (epic/EPC-007-specification-and-planning, 6a94831d): CHECKED, PLAN, OWNER and
  ESTIMATE are on the epic. Two features are open, TEAM cut from SIZE (merge SIZE first).
  Tasks in flight, gates and verdicts: `docs/plan/PROGRESS.md` §6.
- **feature/EPC-007-SIZE** (e1d9e659, holds all of ESTIMATE; both estimate reads carry
  `appetite_policy`, the one source of the minutes for the screens): SIZE-01, 02, 02B, 03 merged. Rulings: warn at 1.0 times the appetite;
  Auto with no `Size:` line is Medium; the spec step is looked for before the first Cards
  step. Open: SIZE-03 (UI: its own write path for the policy; parse `appetite` and the session
  fields in TS, `parseFlowConfigFile` drops `appetite`; let `AppetiteExceeded` through the
  attention filter in `sessionStore.ts`), SIZE-04 (cleanup from the reviews) and SIZE-05 (a
  step's value is the first output port in name order, so with a CLI that reports a JSON
  result an "approved" answer and a `Size:` line cannot be read, on `dev` too: choose the
  value by the step's kind).
- **feature/EPC-007-TEAM** (764ca153, holds SIZE up to 127f786a): TEAM-01, 02, 03, 04, 06
  done (`GET /api/definition-updates` lists newer shipped definitions; `.seeded` stays the one
  record, no `seed_templates` switch). TEAM-02B holds the two install routes. TEAM-07 (the flow: version 2, "Standard product
  team") was planned and split: 07A (`approved` in loop and router conditions), 07B (a step
  may protect a file its node captures; the definitions script knows routers). Rulings: one
  node per role per step; no architect route in Implementation; plan in
  `plan-TEAM-07.txt` (scratchpad). TEAM-08 also needs SIZE-03 and SIZE-05.
- **Notes for dispatch** (`task-open.sh <id> --note`): in the session scratchpad only; rewrite
  from the rows and this file if it is gone.
- **Left over (small; one cleanup row before the epic closes):** ranges have no hours; the two
  price lookups (Rust by the reported model id, TS by the profile's model) can disagree once a
  user sets a price; saving a project's agent assignment does not refresh live sessions'
  estimates; a verdict's follow-ups become no cards.
- **EPC-014** is on `dev` (5c1cc801), workspace schema 30. **EPC-007 must renumber its schema
  step to 31** (`epc007_card_run_intervals.sql` also took 30) when it merges `dev` in.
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
333 of 631 plan rows done (53%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002, 003, 004, 005, 009, 023, 024.
In progress: 007 (A), 014 (A; COACH later), 018 (STORE, SECURITY, LOCK, CONSENT done).
Split of the rest: `docs/plan/PARALLEL-PLAN.md` §3.
