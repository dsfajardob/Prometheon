# STATUS

Updated 2026-12-15 23:00. Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges). Keep this file under 5 KB.

## Resume here
Checkout: `epic/EPC-001-workers`. Two features are open; two runs are in flight.
1. **TRIAL** (`feature/EPC-001-TRIAL`, tip `f051f45`): TRIAL-01 merged (pure output checks; I added `GitEvidence` to `OutputEvidence`). **TRIAL-02 is running on Carbon** (dispatched 22:20, `--timeout 2400`; notes `briefs/TRIAL-02.notes.txt`): when it returns, fast gate, one Opus pass (engine and storage; ask it to look at TRIAL-01's checks too), one fresh fix round at most, merge, record Carbon's cost here. Then TRIAL-03 (UI: test dialog and result drawer; two screens).
2. **VERSIONS** (`feature/EPC-001-VERSIONS`): VERSIONS-02 merged. VERSIONS-03 was reviewed by Opus: Ship after must-fixes (no lock across check, write and revision; identical saves added versions; 817 formatted lines against 650). **Its one fresh fix round is running** (`briefs/VERSIONS-03.fix1.txt`): when it returns, fast gate (the size line must be at or under 650, else record why), a look at the lock and the cuts, merge. Then VERSIONS-06 (trash; decide there that a deleted definition's history moves into the trash with it), VERSIONS-04, 05, 07 (UI).
3. Merging a task: `git -C .worktrees/<task> checkout feature/EPC-001-<NAME> && git -C .worktrees/<task> merge --no-ff task/<task>`, then remove the worktree and the task branch. Both features edit `export.rs` and `bindings.ts`: when the second one merges into the epic, regenerate the bindings.
4. After these two features: LIBRARY (rework per §5.1: a list of sources only, content per workspace), OVERRIDES, PROGRAM, SCORE; then the epic's Opus audit against `product-decomposition/`.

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

- **Pilot result:** a task costs at most about 0.2 weekly points (E00 baseline 1.25): more than 80% cheaper. A resumed fix round cost 12 times a fresh one. Carbon is not measured yet (first: LIBRARY-05).
- **Projection:** 527 tasks plus about 60 splits, cleanups and explorations and about 150 fix rounds, at 0.1 to 0.25 points: 60 to 150 points, one to two weekly windows. The Claude side (orchestration, 70 k to 90 k Opus tokens per review) is the tighter limit. **Decision: scale** in the order of plan §7.2, within the caps.

## Overrides used
- `[size-ok]` for WORKER-04: a move-only split of 2,700 lines (written here before the dispatch).
- `[size-ok]` for WORKER-03, allowed after the fact: four screens in one row. The sub-agent had marked its own commit; `gate.sh` now accepts the mark only when the task row carries it.

## For the user (nothing here blocks the next step)
- My decisions you can overturn: the flash-tier stand-in; the EPC-001 storage rulings (library content per workspace, picture beside the definition, trials in a chosen workspace, definition history as files).
- E00 awaits your merge to `main`. Nothing has been pushed.
