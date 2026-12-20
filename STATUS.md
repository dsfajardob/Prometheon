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
- **EPC-007** (epic/EPC-007-specification-and-planning, 8e3459a9): CHECKED, PLAN, OWNER,
  ESTIMATE and SIZE are on the epic. One feature is open: TEAM. Tasks in flight, gates and
  verdicts: `docs/plan/PROGRESS.md` §6.
- **SIZE (done):** both estimate reads carry `appetite_policy`, the one source of the minutes
  for the screens. Rulings: warn at 1.0 times the appetite; Auto with no `Size:` line is
  Medium; a stale `Size:` line never decides on a step's branch. SIZE-05: a step's value
  follows its output kind (it was the first output port in name order; the same fault is on
  `dev` until this epic merges).
- **feature/EPC-007-TEAM**: TEAM-01 to 06, 02B, 07A, 07B done. It holds the whole epic
  (392d67ad). TEAM-07 (the flow: version 2, "Standard product team") is
  merged (2d5c8af8); rulings: one node per role per step, a QA checker node inside Spec, no
  architect route in Implementation, loops end on `approved == true`, Integration is an Any
  step (a Verdict step after the per-card step reviews the whole round). Its review added
  07C (a per-card run keeps the connections' order) and 07D (the prompt follows the node).
  07C is merged. **TEAM-08 (the fake-CLI suite) found the shipped team cannot run a session**:
  a step's run keeps every talk line of the flow and is refused. Row TEAM-07E fixes it, a
  repaired plan on a Git branch, and adds the selection gate to Planning; then TEAM-08's
  implementer goes on (b, c, d). TEAM is merged into the epic (7e52b500; gate green, review SHIP). Now: `dev` into the epic. Then TEAM-10, TEAM-11,
  the full gate, the feature review with screenshots (the fake CLI of TEAM-08 drives them).
- **Notes for dispatch** (`task-open.sh <id> --note`): in the session scratchpad only; rewrite
  from the rows and this file if it is gone.
- **Left over from the reviews:** nothing lives only in the scratchpad now. In the epic:
  rows TEAM-09 (one reading of an answer), TEAM-10 (locked documents, templates), TEAM-11 (UI
  import and size wording), TEAM-12 and 12B (tests that fail under load: the cause of two is a
  daemon race, card routes answering 409 with no version sent). Later: the "Carried over"
  lines of EPC-008 (QA loop, Integration, whole-flow runs), EPC-013 (prices), EPC-016 (Home).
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
351 of 641 plan rows done (55%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002, 003, 004, 005, 009, 023, 024.
In progress: 007 (A), 014 (A; COACH later), 018 (STORE, SECURITY, LOCK, CONSENT done).
Split of the rest: `docs/plan/PARALLEL-PLAN.md` §3.
