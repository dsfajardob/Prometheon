# STATUS

Updated 2026-12-15 18:20. The only live status file (keep under 5 KB). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges).

## Resume here
Checkout: `epic/EPC-001-workers`. E00 is closed. The pilot (Phase 1) has started.
1. Feature WORKER: WORKER-01, 02, 03 and 04 are merged into `feature/EPC-001-WORKER` (checked out in `.worktrees/WORKER-03`, tip `d541dc3`); `gate.sh --rust` exit 0 there (287 UI tests); 7 screenshots in `.worktrees/_orchestration/captures/EPC-001-WORKER/` (driver `capture-worker.mjs`). **The feature-level Opus pass is running.**
2. When it reports: add ONE cleanup row `WORKER-05` (kind daemon, `neon-xhigh`) with the list below plus the review's items, dispatch it, fast gate, look at the diff, merge it into the feature, `gate.sh --rust` once more, then `git merge --no-ff feature/EPC-001-WORKER` into the epic, remove `.worktrees/WORKER-03`, mark the feature done here.
3. UI rows with more than two screens are split into two tasks before dispatch (WORKER-03 was 1,120 lines).
4. Next feature by dependency: VERSIONS-01, TRIAL-01, LIBRARY-01 (contracts; rows still name data-folder storage: rewrite each row from the §5.1 rulings before its dispatch).

## Tracker
- **E00 foundation: done** (39 tasks; full gate exit 0 at `2ea89d6`; `docs/plan/E00-VERIFICATION.md`). Ready for the user's merge to `main`.
- **EPC-001 Workers: started.** 35 tasks (32 `neon:high`, 3 `carbon:high`). Re-checked against its sources on 12-15: findings in `.worktrees/_orchestration/recheck/EPC-001.md` (17 source items no row covers, 6 contradictions, 5 extras). Its §5.1 row holds the rulings: library content per workspace and only a source list in the data folder; avatar as one file beside the definition; trials in a chosen workspace; overrides in the workspace store; definition history as at most 20 files beside the definition; no schema bump or migration for agent files; an unsupported effort maps to no effort. Source items no row covers yet are listed in section A of the findings: assign or discard each when its feature starts.
- Then (plan §7.2): EPC-002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022.

## Phase 0 (done 12-15; details in this file's Git history)
Flash tier = `gemini-4-neon:low` (no `gemini-3-flash` in the installed `agy`). All 22 epics and 151 features are in the plan (120 kept, 31 discarded). Every epic's §5.1 row ends with its HC8 ruling. About 30 source files exceed 800 lines.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 15:49 | 24-25% / 73% | Session start; today's cap 4 (only 9 points above the 15% floor until the reset 12-20 01:32Z). |
| 12-15 17:20 | 24-25% / 72% | Whole session so far (3 explorations, 2 fix rounds, 2 `neon:high` tasks): at most 1 point. |

- Fix rounds: fresh = 108 k tokens (FND-97); resumed = 1.27 M tokens and 29 M cached (FND-96). **Always `dispatch.sh <task> --fresh --note …`.**
- E00 baseline: about 1.25 weekly points per task. **Pilot (12-15):** three `neon:high` tasks in one round each (144 k, 236 k and 292 k tokens; 1.6 M to 3.8 M cached; 8 to 11 minutes), one fresh `neon:medium` fix round (108 k), four `neon:low` explorations (74 k to 354 k): the weekly meter moved by at most 1 point in all, so a task costs at most about 0.2 points: more than 80% cheaper. Carbon is not measured yet (first Carbon task: LIBRARY-05).
- **Projection:** 527 tasks plus about 60 splits, cleanups and explorations and about 150 fix rounds, at 0.1 to 0.25 points each: 60 to 150 weekly points, that is 1 to 2 weekly windows (85 usable points each above the 15% floor), 5 to 11 dispatch days at the 14-point daily cap. The Claude side (orchestration and Opus reviews, 70 k to 90 k Opus tokens per reviewed task) is now the tighter limit. **Decision: scale**, in the dependency and tier order of plan §7.2, within the caps.

## For the user (nothing here blocks the next step)
- The flash-tier stand-in (`gemini-4-neon:low`) and the EPC-001 storage rulings above are my decisions; overturn any of them and I rework the rows.
- E00 awaits your merge to `main`. Nothing has been pushed.

## Overrides used
- `[size-ok]` for WORKER-03, allowed after the fact (four screens in one row; the sub-agent had marked its own commit, which the gate no longer accepts: `gate.sh` now needs the mark in the task row too).
- `[size-ok]` for WORKER-04 only: the split moves about 2,700 lines verbatim, which the fast gate's 650-line cap would refuse. Written here before the dispatch, as the rules require.

## Cleanup list for feature WORKER (one task at its end)
One byte writer instead of `atomic_write_bytes` beside `atomic_write_file` (and remove the `.tmp` on failure); `settings.rs` builds `AppSettings` from the struct instead of `KNOWN_KEYS` and `parse_opt`; a test for a secret in an existing unknown settings key; `preserve_agent_app_state` lets `brain_write` come from the file; deleting an agent does not answer 500 when only its picture could not be removed; the shared parser in `packages/domain/src/spec002ApiClient.ts` drops `fields`, `context_mode`, `env_names`, `sort_index`, `avatar_file` (move the parsing there, delete `parseAgentProfileWithV2`); `InsideAgentEditor.tsx` forwards the picture callbacks.
