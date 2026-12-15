# STATUS

Updated 2026-12-15 16:30. The only live status file (keep under 5 KB). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges).

## Resume here
Phase 0 is done and **E00 is closed**. The checkout is on `epic/EPC-001-workers`, cut from the tip of E00. Nothing is running; no task worktree exists. Next session, in order:
1. Quota first: weekly remaining ÷ days to the reset (12-20 01:32Z); export that as `AGY_MAX_DAILY_WEEKLY_BURN_PCT` if it is under 14 (2 or 3 while the 15% floor is close), and `AGY_REFUSE_MICRO_FIX=1`.
2. Re-check EPC-001 against its sources (plan lines 840-929; `product-decomposition/epics/EPC-001 Workers`, its 7 feature files, the related specs). Settle before any dispatch, and write into its §5.1 row: where fetched library content lives (LIBRARY-03), where an agent's avatar lives (WORKER-02), how a trial run gets its workspace (TRIAL-02). No code and no asset store in the data folder.
3. Split first what the first tasks touch: `crates/flow-engine/src/project_rules.rs` (1994 lines), `crates/flow-contracts/src/lib.rs` (1055), `packages/nodes/src/AgentProfileForm.tsx` (3308), `packages/canvas/src/workspace/AgentsTab.tsx` (1994). Or pre-wire one-line edits myself and point tasks at new modules.
4. Pilot, one task at a time, recording weekly points per task below: WORKER-01 (contract: I fix the exact signatures in the brief; Opus review per task), then WORKER-02 and one UI task on `neon:high`; fix rounds on `neon:medium`; Carbon only when LIBRARY-05 is reachable. Stop and write why if the pilot is not at least 60% cheaper than 1.25 points per task.

## Tracker
- **E00 foundation: done.** 39 tasks merged on `epic/E00-foundation`; full gate exit 0 at `2ea89d6` (271 UI tests); results for the human who merges to `main` in `docs/plan/E00-VERIFICATION.md`; 14 screenshots in `.worktrees/_orchestration/captures/E00/` (Agents screen checked by eye). No new Opus epic audit: the closing audit (D-056) produced the feature FND-CLOSE, whose last two tasks got one Opus pass.
- Next (plan §7.2): EPC-001 002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022. None started; 527 tasks. EPC-001: 35 tasks, 32 on `neon:high`, 3 on `carbon:high`.

## Phase 0 results (2026-12-15)
- Tooling works after two one-line fixes of mine: `agy-run.sh` passed its run function's own arguments to `agy` (`02f9268`); the flash tier named `gemini-3-flash`, which the installed `agy` does not offer, so it runs on `gemini-4-neon:low` (`7434bc3`). `capture.sh` now accepts relative paths.
- Coverage (by script): all 22 epics and 151 features of `product-decomposition/` are in the plan; 120 kept, each with task rows; 31 discarded, each with a reason in §4. The progress files' 122 "implemented" claims point at another codebase (1 of 362 evidence paths exists here): none counts.
- Storage: E00's code writes no agent work outside a workspace (findings in `.worktrees/_orchestration/phase0/HC8-CODE.md`); the one hand-built path now comes from `WorkspacePaths` (`e948a4c`). Of the 120 kept features, 68 keep workspace records, 9 span workspaces, 2 were reworked (FTR-TRIAL, FTR-LAB need a chosen workspace); see `phase0/HC8-FEATURES.md`. Every epic's §5.1 row ends with its **HC8** ruling and briefs carry it.
- About 30 source files exceed 800 lines (largest: `FlowCanvas.tsx` 6951, `coordinator.rs` 4536).

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 15:49 | 24-25% / 73% | Session start; cap for the day set to 4. Only 9 points sit above the 15% floor until the reset. |
| 12-15 16:14 | 24% / 72% | After 2 exploration runs (`neon:low`, 74 k and 354 k tokens), 2 fix rounds (`neon:medium`) and a probe: about 1 point in all. |

- Fix rounds: a FRESH round cost 108 k tokens and 0.8 M cached (FND-97); a RESUMED round cost 1.27 M tokens and 29 M cached (FND-96). **Use `dispatch.sh <task> --fresh --note …` for every fix round.**
- E00 baseline: about 1.25 weekly points per task. Pilot numbers per tier go here.

## For the user (nothing here blocks the next step)
- The flash-tier stand-in (`gemini-4-neon:low`) is my choice; name another model if one was meant (the CLI also lists a Hydrogen family, not measured).
- E00 is ready for your merge to `main`; agents never do it. Nothing has been pushed.
- `AGENTS.md` section 2 still lists Bun workers, CodeMirror and React Three Fiber as not built; no task builds them.

## Overrides used
None.
