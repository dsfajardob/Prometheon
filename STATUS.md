# STATUS

Updated 2026-12-15 22:10 (clock time; two earlier notes of this evening carried estimated times that ran ahead). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep this file under 5 KB.

## Resume here
**The session ended on `QUOTA_PAUSED` (exit 75) at 21:59:** today's weekly slice (my cap of 3 points; 25% at the start of the evening, 22% now) is used. Nothing was retried. Checkout: `epic/EPC-001-workers`.
0. Next session: read `agy usage` first. Weekly resets 12-20 01:32Z; only what is above 15% is usable (7 points at 22%). Cap per day: usable points divided by the days left, rounded down (2 on 12-16 unless the meter says otherwise). **Carbon is expensive: one 40-minute Carbon run took about 1.5 to 2 points**, against at most 0.2 for a `neon:high` task. Before dispatching another Carbon row, try to split it into `neon:high` tasks.
1. **TRIAL-02** (worktree `.worktrees/TRIAL-02`, branch `task/TRIAL-02`, tip `89e0658`): the Carbon run was ended by its 40-minute limit at 22:02 (1.05 M tokens, 30 M cached) while waiting for its gate. I committed what it left. **The work is complete as far as the gate can tell:** rustfmt, clippy and the tests of the two crates pass (a 690-line integration test file); the only failure is the size cap: 656 formatted non-test lines against 650. Next: one Opus pass over `git diff feature/EPC-001-TRIAL...task/TRIAL-02` (engine and storage; brief `briefs/TRIAL-02.notes.txt`; ask for cuts and for a look at `crates/flow-engine/src/output_checks.rs`), apply must-fixes and cuts (myself under 25 lines, else ONE fresh `neon:medium` round with `--timeout 1500`), merge into `feature/EPC-001-TRIAL`. Then TRIAL-03 (UI). Lesson: this row held five concerns; a row like it is split into `neon:high` tasks instead of going to Carbon.
2. **VERSIONS-06** (trash; worktree `.worktrees/VERSIONS-06`): its first run ended early with an empty reply; I committed its work as `a0758cf` (wip: does NOT compile: duplicate test helpers `TINY_PNG` and `send_bytes`, three type mismatches). Its second and last run was refused by the quota guard and has NOT run: `dispatch.sh VERSIONS-06 --fresh --timeout 1500 --note "$(cat .worktrees/_orchestration/briefs/VERSIONS-06.notes.txt)" --note "$(cat .worktrees/_orchestration/briefs/VERSIONS-06.fix1.txt)"`. Then fast gate, one Opus pass (storage), merge into `feature/EPC-001-VERSIONS` (which holds VERSIONS-02 and 03). Then VERSIONS-04, 05, 07 (UI).
3. Merging a task: `git -C .worktrees/<task> checkout feature/EPC-001-<NAME> && git -C .worktrees/<task> merge --no-ff task/<task>`, then remove the worktree and the task branch. Both features edit `export.rs` and `bindings.ts`: when the second one merges into the epic, regenerate the bindings.
4. After these two features: LIBRARY (rework per §5.1), OVERRIDES, PROGRAM, SCORE; then the epic's Opus audit against `product-decomposition/`.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`). It awaits the user's merge to `main`.
- **EPC-001 Workers: in progress**: feature WORKER done (7 tasks: WORKER-01 to 07); 31 rows left in 6 features. Re-checked against its sources (`.worktrees/_orchestration/recheck/EPC-001.md`: 17 source items no row covers, to assign or discard as each feature starts). Rulings in its §5.1 row.
- Then (plan §7.2): EPC-002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 20:05 | 24% / 96% | After 7 `neon:high` tasks (144 k to 434 k tokens, one round each), 3 fix rounds (2 fresh at 108 k and 144 k, 1 resumed at 1.27 M), 8 `neon:low` runs: at most 1 point in all. |
| 12-15 21:59 | 22% / 89% | Evening session, one hour: 25% at 21:01. Four `neon:high` runs (150 k to 355 k tokens), one fresh fix round (304 k, hit its 900 s limit after committing), and one Carbon run of 37 minutes: 3 points. `QUOTA_PAUSED` on the daily cap of 3. |

- **Measured:** a `neon:high` task costs about 0.1 to 0.3 weekly points (E00 baseline 1.25); a resumed fix round cost 12 times a fresh one; one Carbon run cost about 1.5 to 2 points.
- **Projection:** about 520 tasks left. At 0.2 points each plus fix rounds, roughly 150 weekly points if Carbon rows are split into `neon:high` tasks: two weekly windows of 85 usable points. The Claude side (orchestration and one Opus pass per reviewed task) is the other limit.

## Overrides used
- `[size-ok]` for WORKER-04: a move-only split of 2,700 lines (written here before the dispatch).
- `[size-ok]` for WORKER-03, allowed after the fact: four screens in one row. The sub-agent had marked its own commit; `gate.sh` now accepts the mark only when the task row carries it.

## For the user (nothing here blocks the next step)
- My decisions you can overturn: the flash-tier stand-in; the EPC-001 storage rulings (library content per workspace, picture beside the definition, trials in a chosen workspace, definition history as files).
- E00 awaits your merge to `main`. Nothing has been pushed.
