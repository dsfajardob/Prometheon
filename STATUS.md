# STATUS

Updated 2026-12-15 16:20. The only live status file (keep under 5 KB). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges).

## Resume here
Phase 0 is done. E00 is being closed. Next, in order:
1. FND-97 fix round (dispatched 16:00, `neon:medium`): when it returns, `gate.sh .worktrees/FND-97 --fast --task FND-97` and a look at the diff. It is this task's second and last run.
2. One Opus pass over FND-96 (`git diff c43ee96..0621a69`, wire types and engine rules, never reviewed; brief `briefs/FND-96.notes.txt`) and over FND-97's fix commit. A FND-96 fix round only for must-fixes.
3. Merge both into `feature/E00-FND-CLOSE` and the epic; regenerate the bundle (`node scripts/sync-definitions.mjs`) if they meet.
4. Close E00 by direct edits: `WorkspacePaths` gains the product-spec path used by `folder_probe.rs:314` (hand-built today); three `AGENTS.md` sentences (D-059, D-060, one source of detection) and the gate line in its section 8; `cargo fmt --all` as its own commit; `gate.sh "$PWD" --rust`; a capture; mark E00 done here.
5. EPC-001 re-check against its sources (settle where library content and avatars live before LIBRARY-03 and WORKER-02), then the pilot.

## Tracker
- E00 foundation (`epic/E00-foundation`): 37 of 39 tasks merged. Open: FND-96, FND-97 (worktrees `.worktrees/FND-96`, `.worktrees/FND-97`).
- Then (plan §7.2): EPC-001 002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022. None started; 527 tasks.
- `.worktrees/EXPLORE` is a detached, read-only checkout of the epic for exploration runs.

## Phase 0 results
- Smoke test: `brief.py`, `gate.sh --fast`, `_runs.log` breakdown and `_quota_state.json` work. Two real bugs fixed by small edits: `agy-run.sh` handed its run function's own arguments to `agy` (every run died at once; `02f9268`); the flash tier named `gemini-3-flash`, which the installed `agy` does not offer, so it now runs on `gemini-4-neon:low` (`7434bc3`). **For the user: say so if another model was meant (the CLI also lists a Hydrogen family, not measured).**
- Coverage (by script, no quota): all 22 epics and 151 features of `product-decomposition/` are in the plan's inventory; 120 kept, each with task rows; 31 discarded, each with a reason in §4. The progress files claim 122 features implemented, with evidence in another codebase (`apps/server`, `apps/web`; 1 of 362 paths exists here): none counts as done. The comparison with `specs/` happens per epic when it starts.
- Storage audit of E00's code (flash run, `.worktrees/EXPLORE/HC8-CODE.md`): 21 write locations allowed, 0 violations, 0 work tables in `state.db`. One hand-built path (item 4 above).
- Storage analysis of the 120 kept features (`.worktrees/EXPLORE/HC8-FEATURES.md`): 68 keep workspace records, 22 configuration, 19 nothing, 9 span workspaces, 2 conflicted and are reworked (FTR-TRIAL, FTR-LAB: a run needs a chosen workspace). Each epic's row in plan §5.1 now ends with its **HC8** ruling, and `brief.py` carries it into every brief.

## Pilot notes (Phase 1)
- EPC-001 has 35 tasks: 32 route to `neon:high`, 3 to `carbon:high` (LIBRARY-05, TRIAL-02, PROGRAM-03, all late in their chains). No task routes to flash or `neon:medium`, so "one per tier" is measured as: flash tier on exploration runs, `neon:medium` on fix rounds, `neon:high` on WORKER-01 and two more, Carbon when LIBRARY-05 is reachable.
- Split first: about 30 source files exceed 800 lines (`FlowCanvas.tsx` 6951, `coordinator.rs` 4536, `AgentProfileForm.tsx` 3308, `flowGraphStore.ts` 2370, `project_rules.rs` 1994, `AgentsTab.tsx` 1994, `flow-contracts/src/lib.rs` 1055 ...). WORKER-01 names `lib.rs` and `project_rules.rs`: pre-wire the one-line edits myself and point the task at new modules, or split before dispatch.
- Contract tasks: the orchestrator fixes the exact signatures in the brief first; they get an Opus review per task.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 15:49 | 24-25% / 73% | Session start. Reset 12-20 01:32Z (4.2 days). Only 9 points sit above the 15% floor: today's cap `AGY_MAX_DAILY_WEEKLY_BURN_PCT=4`. |
| 12-15 16:00 | 25% / 74% | Two flash-tier exploration runs (74 k and 354 k tokens, 92 s each): no measurable change. |

E00 baseline: about 1.25 weekly points per task. Pilot numbers per tier go here.

## Overrides used
None.
