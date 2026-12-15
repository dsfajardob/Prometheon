# STATUS

Updated 2026-12-15 17:30. The only live status file (keep under 5 KB). Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen; reach it through `brief.py`, grep or line ranges).

## Resume here
Checkout: `epic/EPC-001-workers`. E00 is closed. The pilot (Phase 1) has started.
1. WORKER-01 and WORKER-02 are merged into `feature/EPC-001-WORKER` (each: one round, Opus review; WORKER-02's one must-fix was a 10-line direct edit). No worktree is open.
2. **WORKER-04** (new row): split `packages/nodes/src/AgentProfileForm.tsx` (3308 lines) into `agentForm/` sections, no behavior change. Dispatch: `dispatch.sh WORKER-04`. Review by the full UI test run staying green with no test edited, plus a look at the diff stat.
3. **WORKER-03** (UI) after it: new files for what it adds (`packages/domain/src/settingsApiClient.ts`, section components, `RuntimeSettingsDrawer.tsx`); only targeted edits in `AgentsTab.tsx` (2005 lines) and `spec002ApiClient.ts` (969). Then the feature closes: one cleanup task (list below), full gate, one Opus pass with screenshots, merge into the epic.
4. After three `neon:high` tasks and their fix rounds: write the projection (points per task by tier against points available per week) and decide whether to scale. Stop and write why if a task costs more than 0.5 weekly points.

## Tracker
- **E00 foundation: done** (39 tasks; full gate exit 0 at `2ea89d6`; `docs/plan/E00-VERIFICATION.md`). Ready for the user's merge to `main`.
- **EPC-001 Workers: started.** 35 tasks (32 `neon:high`, 3 `carbon:high`). Re-checked against its sources on 12-15: findings in `.worktrees/_orchestration/recheck/EPC-001.md` (17 source items no row covers, 6 contradictions, 5 extras). Its §5.1 row holds the rulings: library content per workspace and only a source list in the data folder; avatar as one file beside the definition; trials in a chosen workspace; overrides in the workspace store; definition history as at most 20 files beside the definition; no schema bump or migration for agent files; an unsupported effort maps to no effort. Still to assign or discard when each feature starts: session layer of overrides, per-turn node settings, prompt variables, plan-limit banner, version pinning by sessions, legacy skill migration, `code` output and tool access for custom programs.
- Done in EPC-001 by the orchestrator: `AppSettings` (`crates/flow-contracts/src/settings.rs`), empty `agent_profile_rules.rs` wired into `flow-engine` (`de1b991`).
- Then (plan §7.2): EPC-002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022.

## Phase 0 results (2026-12-15)
- Tooling works after small fixes of mine: `agy-run.sh` argument bug (`02f9268`); the flash tier named a model the installed `agy` lacks and now runs on `gemini-4-neon:low` (`7434bc3`); `capture.sh` accepts relative paths.
- Coverage (by script): all 22 epics and 151 features of `product-decomposition/` are in the plan; 120 kept with task rows, 31 discarded with reasons (§4). The progress files' 122 "implemented" claims point at another codebase and count for nothing.
- Storage: E00's code keeps all agent work in the workspace (`.worktrees/_orchestration/phase0/HC8-CODE.md`). Every epic's §5.1 row ends with its HC8 ruling; FTR-TRIAL and FTR-LAB are reworked (`phase0/HC8-FEATURES.md`).
- About 30 source files exceed 800 lines (largest: `FlowCanvas.tsx` 6951, `coordinator.rs` 4536).

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-15 15:49 | 24-25% / 73% | Session start; today's cap 4 (only 9 points above the 15% floor until the reset 12-20 01:32Z). |
| 12-15 16:14 | 24% / 72% | 3 exploration runs (`neon:low`, 74 k to 354 k tokens each), 2 fix rounds (`neon:medium`), a probe: about 1 point in all. |

- Fix rounds: fresh = 108 k tokens (FND-97); resumed = 1.27 M tokens and 29 M cached (FND-96). **Always `dispatch.sh <task> --fresh --note …`.**
- E00 baseline: about 1.25 weekly points per task. **Pilot so far:** WORKER-01 (`neon:high`, contract): 144 k tokens plus 1.65 M cached, 462 s, one round, weekly meter unchanged at 24% (below its 1-point resolution); its Opus review took 70 k tokens. WORKER-02 (`neon:high`, daemon): 236 k tokens plus 3.8 M cached, 651 s, one round, meter at 24-25%; Opus review 87 k. Two tasks, two fix rounds and three explorations together: at most 1 weekly point, so a task costs at most about 0.25 points (baseline 1.25).

## For the user (nothing here blocks the next step)
- The flash-tier stand-in (`gemini-4-neon:low`) and the EPC-001 storage rulings above are my decisions; overturn any of them and I rework the rows.
- E00 awaits your merge to `main`. Nothing has been pushed.

## Overrides used
- `[size-ok]` for WORKER-04 only: the split moves about 2,700 lines verbatim, which the fast gate's 650-line cap would refuse. Written here before the dispatch, as the rules require.

## Cleanup list for feature WORKER (one task at its end)
One byte writer instead of `atomic_write_bytes` beside `atomic_write_file` (and remove the `.tmp` on failure); `settings.rs` builds `AppSettings` from the struct instead of `KNOWN_KEYS` and `parse_opt`; a test for a secret in an existing unknown settings key; `preserve_agent_app_state` lets `brain_write` come from the file; deleting an agent does not answer 500 when only its picture could not be removed.
