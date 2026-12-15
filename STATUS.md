# STATUS

Updated 2026-12-15 20:20. **Session ended here at a feature boundary** (checkpoint rule; Claude-side usage cannot be read from the shell, so the 70% rule could not be measured). The only live status file (keep under 5 KB). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges).

## Resume here
Checkout: `epic/EPC-001-workers` (tip `22955f7`). No task is running and no task worktree is open.
1. **Feature WORKER (agent profiles) is done**: seven tasks, full gate exit 0 (291 UI tests), feature review with screenshots (its three must-fixes applied), merged into the epic.
2. **Next feature: TRIAL** (rows TRIAL-01 to 03, plan line 873). Decide the contract first, by reading `StartRunRequest`, `RunLaunch` and the `OutputCheck` trait in `crates/flow-contracts`: **prefer making a trial a one-agent run through the existing run path** (`RunManager::start_run` in a chosen workspace, working in a fresh scratch Git repository under that workspace's `.prometheon/trials/<run>/`, publishing no result branch) over a second invocation system with its own table, routes and inspector; the rows as planned use `{FLOW_DATA_DIR}/scratch`, `state.db` and a CAS, which the §5.1 ruling forbids. Drop TRIAL-02's dependency on LIBRARY-05 (the core ships first; library items reach trials when LIBRARY-05 wires them for every run). Then: `WorkspacePaths` methods for the trial folder by me, exact wire types in TRIAL-01's brief, Opus review for TRIAL-01; TRIAL-02 is the first Carbon measurement; TRIAL-03 reuses the existing run inspector where it can.
3. Then VERSIONS, LIBRARY, OVERRIDES, PROGRAM, SCORE. Each contract row is rewritten from the rulings first. UI rows with more than two screens are split. At the epic's end: one Opus audit that also checks every EPC-001 feature of `product-decomposition/` is implemented or discarded.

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
