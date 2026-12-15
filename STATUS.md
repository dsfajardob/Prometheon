# STATUS

Updated 2026-12-15 18:25. The only live status file (keep under 5 KB). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges).

## Resume here
Checkout: `epic/EPC-001-workers`. Feature WORKER is one step from its merge.
1. WORKER-01, 02, 03, 04 are merged into `feature/EPC-001-WORKER` (checked out in `.worktrees/WORKER-03`, tip `d541dc3`). `gate.sh --rust` exit 0 there (287 UI tests). 7 screenshots in `.worktrees/_orchestration/captures/EPC-001-WORKER/`. **The feature-level Opus pass is running** (with the screenshots and `DESIGN.md`).
2. When it reports: add ONE cleanup row `WORKER-05` (kind daemon, `neon-xhigh`) with the cleanup list below plus the review's items; dispatch; fast gate; look at the diff; merge into the feature; `gate.sh --rust` again; `git merge --no-ff feature/EPC-001-WORKER` into the epic; remove `.worktrees/WORKER-03`; mark the feature done here.
3. Next features by dependency: VERSIONS-01, TRIAL-01, LIBRARY-01 (contracts). Their rows still name data-folder storage: rewrite each row from the §5.1 rulings before its dispatch, with the exact signatures in the brief.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`). It awaits the user's merge to `main`.
- **EPC-001 Workers: in progress** (36 tasks with WORKER-04/05). Re-checked against its sources (`.worktrees/_orchestration/recheck/EPC-001.md`: 17 source items no row covers, to assign or discard as each feature starts). Rulings in its §5.1 row.
- Then (plan §7.2): EPC-002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022.

## Working rules learned today (also in RULES.md)
- Contract first, by me: types and module wiring committed on the epic, exact signatures in the brief. New routes go into a new module with `<name>_router()`; new UI into new small files; targeted edits in files over 800 lines only when the brief names the function.
- UI rows with more than two screens are split into two tasks before dispatch (WORKER-03 came back at 1,120 lines).
- Fix rounds always `dispatch.sh <task> --fresh --note …`; a must-fix under 25 lines I apply myself.
- Flash tier = `gemini-4-neon:low` (the installed `agy` has no `gemini-3-flash`).

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 15:49 | 24-25% / 73% | Session start; today's cap `AGY_MAX_DAILY_WEEKLY_BURN_PCT=4`; reset 12-20 01:32Z; the 15% floor leaves 9 points. |
| 12-15 18:20 | 24% / 98% | After 4 `neon:high` tasks (144 k to 356 k tokens, one round each), 2 fix rounds, 6 `neon:low` runs: at most 1 point in all. |

- **Pilot result:** a task costs at most about 0.2 weekly points (E00 baseline 1.25): more than 80% cheaper. A resumed fix round cost 12 times a fresh one. Carbon is not measured yet (first: LIBRARY-05).
- **Projection:** 527 tasks plus about 60 splits, cleanups and explorations and about 150 fix rounds, at 0.1 to 0.25 points: 60 to 150 points, one to two weekly windows. The Claude side (orchestration, 70 k to 90 k Opus tokens per review) is the tighter limit. **Decision: scale** in the order of plan §7.2, within the caps.

## Overrides used
- `[size-ok]` for WORKER-04: a move-only split of 2,700 lines (written here before the dispatch).
- `[size-ok]` for WORKER-03, allowed after the fact: four screens in one row. The sub-agent had marked its own commit; `gate.sh` now accepts the mark only when the task row carries it.

## Cleanup list for feature WORKER (goes into WORKER-05)
One byte writer instead of `atomic_write_bytes` beside `atomic_write_file` (remove the `.tmp` on failure); a test that pins `settings.rs`'s key list to `AppSettings`; a test for a secret in an existing unknown settings key; `preserve_agent_app_state` takes `brain_write` from the file; deleting an agent does not answer 500 when only its picture could not be removed; the shared parser in `packages/domain/src/spec002ApiClient.ts` drops `fields`, `context_mode`, `env_names`, `sort_index`, `avatar_file` (parse them there, delete `parseAgentProfileWithV2`); `InsideAgentEditor.tsx` forwards the picture callbacks.

## For the user (nothing here blocks the next step)
- My decisions you can overturn: the flash-tier stand-in; the EPC-001 storage rulings (library content per workspace, picture beside the definition, trials in a chosen workspace, definition history as files).
- E00 awaits your merge to `main`. Nothing has been pushed.
