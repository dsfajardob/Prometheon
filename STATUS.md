# STATUS

Updated 2026-12-15 22:00 (clock time; two earlier notes of this evening carried estimated times that ran ahead). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep this file under 5 KB.

## Resume here
**The session ended on `QUOTA_PAUSED` (exit 75) at 21:59:** today's weekly slice (my cap of 3 points; 25% at the start of the evening, 22% now) is used. Nothing was retried. Checkout: `epic/EPC-001-workers`.
0. Next session: read `agy usage` first. Weekly resets 12-20 01:32Z; only what is above 15% is usable (7 points at 22%). Cap per day: usable points divided by the days left, rounded down (2 on 12-16 unless the meter says otherwise). **Carbon is expensive: one 40-minute Carbon run took about 1.5 to 2 points**, against at most 0.2 for a `neon:high` task. Before dispatching another Carbon row, try to split it into `neon:high` tasks.
1. **TRIAL-02** (Carbon, worktree `.worktrees/TRIAL-02`, branch `task/TRIAL-02`): it was STILL RUNNING when the session ended (time limit 40 minutes, started 21:22). It had two commits (`6826948`, `834b512`) and uncommitted edits. First check `git -C .worktrees/TRIAL-02 status --short` and `tail -1` of `_runs.log` for TRIAL-02. If the tree is dirty, `cargo fmt --all`, stage and run `gate.sh .worktrees/TRIAL-02 --fast --task TRIAL-02`; commit what is there as it is. Then one Opus pass (engine and storage; ask it to look at TRIAL-01's `output_checks.rs` too), one fresh fix round at most (`neon:medium`, `--timeout 1500`), merge into `feature/EPC-001-TRIAL`. Then TRIAL-03 (UI).
2. **VERSIONS-06** (trash; worktree `.worktrees/VERSIONS-06`): its first run ended early with an empty reply; I committed its work as `a0758cf` (wip: does NOT compile: duplicate test helpers `TINY_PNG` and `send_bytes`, three type mismatches). Its second and last run was refused by the quota guard and has NOT run: `dispatch.sh VERSIONS-06 --fresh --timeout 1500 --note "$(cat .worktrees/_orchestration/briefs/VERSIONS-06.notes.txt)" --note "$(cat .worktrees/_orchestration/briefs/VERSIONS-06.fix1.txt)"`. Then fast gate, one Opus pass (storage), merge into `feature/EPC-001-VERSIONS` (which holds VERSIONS-02 and 03). Then VERSIONS-04, 05, 07 (UI).
3. Merging a task: `git -C .worktrees/<task> checkout feature/EPC-001-<NAME> && git -C .worktrees/<task> merge --no-ff task/<task>`, then remove the worktree and the task branch. Both features edit `export.rs` and `bindings.ts`: when the second one merges into the epic, regenerate the bindings.
4. After these two features: LIBRARY (rework per §5.1), OVERRIDES, PROGRAM, SCORE; then the epic's Opus audit against `product-decomposition/`.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`). It awaits the user's merge to `main`.
- **EPC-001 Workers: in progress**: feature WORKER done (7 tasks: WORKER-01 to 07); 31 rows left in 6 features. Re-checked against its sources (`.worktrees/_orchestration/recheck/EPC-001.md`: 17 source items no row covers, to assign or discard as each feature starts). Rulings in its §5.1 row.
- Then (plan §7.2): EPC-002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022.

## Working rules learned today (also in RULES.md)
- Contract first, by me: types and module wiring committed on the epic, exact signatures in the brief. New routes go into a new module with `<name>_router()`; new UI into new small files; targeted edits in files over 800 lines only when the brief names the function.
- UI rows with more than two screens are split into two tasks before dispatch (WORKER-03 came back at 1,120 lines).
- Fix rounds always `dispatch.sh <task> --fresh --note …`; a must-fix under 25 lines I apply myself.
- Flash tier = `gemini-4-neon:low` (the installed `agy` has no `gemini-3-flash`).
- Package graph, exactly: `domain` and `ui` depend only on `contracts`; `nodes` and `inspectors` on `contracts` and `ui`; only `canvas` on all. Shared pure rules live in `packages/contracts/src/`. The brief template said otherwise until `2ea479a`.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 15:49 | 24-25% / 73% | Session start; today's cap `AGY_MAX_DAILY_WEEKLY_BURN_PCT=4`; reset 12-20 01:32Z; the 15% floor leaves 9 points. |
| 12-15 20:05 | 24% / 96% | After 7 `neon:high` tasks (144 k to 434 k tokens, one round each), 3 fix rounds (2 fresh at 108 k and 144 k, 1 resumed at 1.27 M), 8 `neon:low` runs: at most 1 point in all. |
| 12-15 21:59 | 22% / 89% | Evening session, one hour: 25% at 21:01. Four `neon:high` runs (150 k to 355 k tokens), one fresh fix round (304 k, hit its 900 s limit after committing), and one Carbon run of 37 minutes: 3 points. `QUOTA_PAUSED` on the daily cap of 3. |

- **Measured:** a `neon:high` task costs about 0.1 to 0.3 weekly points (E00 baseline 1.25); a resumed fix round cost 12 times a fresh one; one Carbon run cost about 1.5 to 2 points.
- **Projection:** 527 tasks plus about 60 splits, cleanups and explorations and about 150 fix rounds, at 0.1 to 0.25 points: 60 to 150 points, one to two weekly windows. The Claude side (orchestration, 70 k to 90 k Opus tokens per review) is the tighter limit. **Decision: scale** in the order of plan §7.2, within the caps.

## Overrides used
- `[size-ok]` for WORKER-04: a move-only split of 2,700 lines (written here before the dispatch).
- `[size-ok]` for WORKER-03, allowed after the fact: four screens in one row. The sub-agent had marked its own commit; `gate.sh` now accepts the mark only when the task row carries it.

## For the user (nothing here blocks the next step)
- My decisions you can overturn: the flash-tier stand-in; the EPC-001 storage rulings (library content per workspace, picture beside the definition, trials in a chosen workspace, definition history as files).
- E00 awaits your merge to `main`. Nothing has been pushed.
