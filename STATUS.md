# STATUS

Updated 2026-12-15 16:05. The only live status file (keep under 5 KB). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges).

## Resume here
Phase 0 (prepare) is in progress. Next, in order:
1. Read the two flash audits: `.worktrees/EXPLORE/HC8-CODE.md` (what E00 writes outside workspaces) and `.worktrees/EXPLORE/HC8-FEATURES.md` (what the planned features persist). Log violations as fix tasks, append the constraint 8 rulings to the §5.1 per-epic rows, check one brief.
2. Close E00 (it is NOT closed yet). FND-97 needs its one fix round: `dispatch.sh FND-97 --note "$(cat .worktrees/_orchestration/briefs/FND-97.fix1.txt)"`. FND-96 needs an Opus review (it changes wire types and the engine's rules; no verdict exists). Merge both into `feature/E00-FND-CLOSE` and the epic. Then: three `AGENTS.md` sentences (D-059, D-060, one source of detection) plus the gate line in its section 8, `cargo fmt --all` as its own commit, the full gate, a capture, mark E00 done.
3. Phase 1 pilot: four EPC-001 tasks, one per tier, one at a time; record points per task here.

## Tracker
- E00 foundation (`epic/E00-foundation`): 37 of 39 tasks merged. Open: FND-96 (`.worktrees/FND-96`, implemented, full gate passed, not reviewed) and FND-97 (`.worktrees/FND-97`, implemented, reviewed: Ship after must-fixes).
- Then, in this order (plan §7.2): EPC-001 002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022. None started; 527 tasks.

## Phase 0
- [x] 1 Smoke test. `brief.py --field model|files` and `gate.sh --fast` work on a clean worktree; `_quota_state.json` updates. One real bug found and fixed: `agy-run.sh` handed its run function's own arguments to `agy`, so every run died at once with no output (commit `02f9268`).
- [x] 2 `STATUS.md`. [x] 3 `docs/plan/RULES.md`. [x] 4 The plan is a frozen archive.
- [x] 5 Coverage check, done by script at no quota cost (below).
- [ ] 6 Storage audit: two flash runs in flight.

## Coverage check against product-decomposition/ (2026-12-15)
- All 22 epics and all 151 features of the folder are in the plan's inventory (§3). Plan status: 66 partial, 54 missing, 31 discarded, 0 done.
- Each of the 31 discarded features has a reason row in §4. Each of the 120 kept features has task rows under its own prefix (575 task rows in §6).
- The progress files claim 122 features implemented or verified. Their evidence points at another codebase: 362 distinct paths under `apps/server` and `apps/web`, of which 1 exists here. The plan rates those 122 as 64 partial, 46 missing, 12 discarded. Nothing the progress files claim counts as done.
- Folder status SUPERSEDED (FTR-ASSISTANT) and REMOVED (FTR-POPUP): both discarded in the plan.
- Still to do, per epic when it starts: the comparison with `specs/` (RULES.md, architecture rules).

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 15:49 | 24-25% / 73% | Session start. Weekly resets 12-20 01:32Z (about 4.2 days). 24 / 4.2 = 5.7 a day, but only 9 points sit above the 15% floor, so today's cap is `AGY_MAX_DAILY_WEEKLY_BURN_PCT=4`. |

E00 baseline: about 1.25 weekly points per task. Pilot numbers per tier go here.

## Overrides used
None.
