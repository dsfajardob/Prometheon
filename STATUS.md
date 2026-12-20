# STATUS

Updated 2026-12-20. Live status of **Line A** (Claude Code). Line B's is `docs/plan/LANE-B-STATUS.md`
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
- **EPC-007 is on `dev`** (a5c678f4, 2026-12-20): CHECKED, PLAN, OWNER, ESTIMATE, SIZE, TEAM.
  Full gate green with `dev` merged in (aa69522a); epic audit: one finding, caused by that
  merge, fixed with a test (3ce969c0). **Workspace schema 31.** Its branches are removed.
- **Rulings later work relies on:** warn at 1.0 times the appetite; Auto with no `Size:` line is
  Medium; a step's value follows its output kind. The team: one node per role per step, a QA
  checker node inside Spec, loops end on `approved == true`, Integration is an Any step (a
  Verdict step again is carried to EPC-008). A locked document is put back on every finding,
  and a check that cannot be made fails the unit.
- **Now: A2, EPC-008 Card completion** (`epic/EPC-008-card-completion`, from `dev`; nothing is
  merged into it yet). **Its data model is ruled** (plan §5.1 row EPC-008, inlined in every
  brief): a card's state stays in the session record; one driver method moves a card and writes
  the card and `CardMoved` in one transaction; the event log is the move history; only
  `card_file_views` and `review_comments` become tables. The rows of BOARD, WORK, QA, REVIEW and
  DIFF are rewritten to it (the order is in FTR-WORK's paragraph); COMMENT, ADVICE and
  INTEGRATION still name old ids and files: rewrite them when they open.
- **Feature branches** (each from the epic branch): BOARD's daemon part (01, 02, 02B) is in
  the epic (938a2074: full gate `--rust` green, review MERGE); 02C, then 03, follow on the branch.
  WORK has 01, 07, 08, 09 on the epic; after its full gate this part goes into the epic and
  opens DIFF-03 and QA-01. WORK-10 (box the driver's large futures: a test overflowed its
  stack) goes before WORK-02. DIFF has 01, 02, 04 (schema 32). QA has 03, 04. No full
  gate while a task's fast gate tests the daemon (two Git isolation tests fail under that load).
- **Found on the way, each with its row:** a card gate does not hold a card out of Done with
  YOLO off, and a loop that ends at its limit while the checker rejects is merged as approved
  (QA-01, QA-02, REVIEW-01); a text handed over on a connection is dropped when the prompt
  names the brief (QA-04); the trigger tick holds a folder's lock for the daemon's life
  (WORK-08).
- Tasks in flight, gates and verdicts: `docs/plan/PROGRESS.md` §6. Notes for dispatch
  (`task-open.sh <id> --note`) are in the session scratchpad only.
- **Screenshots for a feature review:** `capture.sh` with a CDP driver; the team's fake CLI
  (`tests/fixtures/fake-standard-team.mjs`) plays every role once the driver points the
  `claude` and `codex` shims at it. The scratch workspace keeps its sessions between runs.
- **A feature's full gate reads files no fast gate reads** (the TypeScript lint of
  `tests/fixtures/*.mjs` when a task changes no UI package): expect a line or two there.

## Handoffs to Line B
- **H1 delivered 2026-12-19:** EPC-014 Prompt Lab on `dev` (5c1cc801). Line B's B0-03 follow-ups can start.

## Waiting on the user
1. Merge `dev` into `main` (nothing is pushed; `dev` is about 1900 commits ahead).
2. The commit identity fallback when no Git identity is set (IDENTITY-FALLBACK).
3. Whether to close the Emergency Stop window gap (flow and trial runs started in the 5 s before a
   stop takes hold escape it).
4. The word for a session's size: "Appetite" (kept) or "Size".
5. Estimates from history: cards "on the same model" as a preference (kept) or as a rule.

## Line A backlog (small, not in the plan rows)
- `projects_routes` evict() on workspace removal or relocation can close a pool a request holds.
- Resolve a conflict fix card's owner before `bring_target_in`; a routing test through
  `compile_turn_slice`; PlanView `ownerLabel` step titles in `describe_routes`.
- A route listing a workspace's past invocations (lab recorded-run picker).
- FTR-RECOVERY: CLI conversation resume is never planned; TURN later items; QUEUE QueueWait gap
  (see the archive for details).

## Known flaky tests (rerun once; a second failure is real)
`steps_progress_in_order_and_prerequisites_hold`, `turn_transitions_integration::a_stopped_daemons…`,
`provider_detect::timeout_guard_aborts_hanging_probe…` (Line B's B0-02 takes them).

## Process lessons
- Never `git stash` (shared by every worktree); never `while pgrep -f` loops (they match
  themselves); in zsh quote `"${B}:path"` and split pid lists with `${=pids}`.
- Make check worktrees with `wt-new.sh`; read gate results from its own exit line and `== ` lines.
- Run vitest from the worktree root (the root `vitest.config.ts` gives jsdom).
- Tests start daemons that detect only fakes (PROBE-01); never a real CLI.

## Tracker
363 of 649 plan rows done (56%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002, 003, 004, 005, 007, 009, 023, 024.
In progress: 008 (A, starting), 014 (A; COACH later), 018 (STORE, SECURITY, LOCK, CONSENT done).
Split of the rest: `docs/plan/PARALLEL-PLAN.md` §3.
