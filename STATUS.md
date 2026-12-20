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
  feature/EPC-007-ESTIMATE: ESTIMATE-01, 02, 05 merged (`UsdMissing` on `CardEstimate`: no price
  vs usage missing). ESTIMATE-04 must label session totals partial (or hide them) whenever
  `unestimated_card_ids` is not empty: they are then 0 tokens / $0.
- **Rows split (one concern per task; every file they named is over 800 lines):**
  ESTIMATE-03 (new `session_estimates.rs` + driver hooks), 03B (new `estimate_routes.rs`),
  04 (new-session dialog + header), 04B (Plan tab + Summary), 04C (price lookup by harness and
  model). Contract on the feature (8e296556): `card_run_intervals` gains project, flow, agent and
  `card_done` (history is read from that table alone); `HarnessRegistry::estimate_defaults`
  (not on `HarnessDescriptor`: 14 literal sites, the UI never reads it); `CardActual` and
  `SessionEstimateResponse` for `GET /api/sessions/{id}/estimate`;
  `GET /api/flows/{id}/pre-run-estimate?project_id=` answers `PreRunEstimateResponse`.
- **In flight (2026-12-19):** ESTIMATE-03 (implementing), SIZE-01 (in review;
  feature/EPC-007-SIZE is cut from the ESTIMATE feature, which it needs). ESTIMATE-04C and
  ESTIMATE-04 merged (51b92ead, reviews SHIP). Then 03B, 04B, SIZE 2-3, TEAM 1-8; then the epic
  into `dev`. Briefs carry binding notes (`task-open.sh <id> --note`).
- **SIZE rulings:** the overrun warning fires at 1.0 times the appetite ("a session that passes
  its appetite says so once"); `FlowAppetitePolicy` is on `FlowConfigFile.appetite`, and SIZE-02
  must make saving a flow from its graph keep it (merged back like settings, not on the graph).
- **ESTIMATE cleanup notes (one task at the feature review):** a run records no harness id, so
  its price follows the agent's harness as it is now (a deleted agent shows "No price"; needs an
  optional `harness_id` on `TurnAgentExecution`); a run on the harness default model records
  `model_label ""` and stays "No price" (never guess the model); memo the lookup in
  WorkspacePages; thread the estimate client to the Sessions-tab dialog and drop the dialog's
  fallback fetch; reserve the estimate lines' height; show it in "Turns from a template" mode.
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
318 of 622 plan rows done (51%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002, 003, 004, 005, 009, 023, 024.
In progress: 007 (A), 014 (A; COACH later), 018 (STORE, SECURITY, LOCK, CONSENT done).
Split of the rest: `docs/plan/PARALLEL-PLAN.md` §3.
