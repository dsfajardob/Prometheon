# STATUS

Updated 2026-12-16 23:50. Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep under 5 KB.

## User directives active (2026-12-16)
1. **Continuous execution quota policy:** No daily slice pauses (`AGY_MAX_DAILY_WEEKLY_BURN_PCT=100`). Pause to wait only if 5-hour session usage reaches **90%** (`<= 10%` remaining) or weekly usage reaches **95%** (`<= 5%` remaining); hard stop only if weekly runs totally dry (`0%` remaining).
2. **Open Plugin Architecture & Optional Graph RAG (`D-061`):** Open `prometheon-plugin.json` v1 capability for user & community plugins (opt-in, zero overhead when disabled, bare `env_names` only per HC2, all runtime data under `<workspace>/.prometheon/plugins/<plugin_id>/` per HC8), shipped with optional `plugins/graph-rag/` MCP stdio + skill reference plugin and `docs/PLUGINS.md` SDK & authoring guide.

3. **No Antigravity from 2026-12-16 08:45 (user):** Fable orchestrates and Opus sub-agents implement and review (`Agent` tool, one task worktree each, brief from `brief.py`, at most 3 in parallel). Do not wait for the Antigravity reset. Spend the Claude quota on as much autonomous work as possible, watching the weekly one; when a session limit stops the work, resume in the next window. Claude usage cannot be read from the shell.

## Resume / Active Wave (2026-12-16 23:50, Opus orchestrates while Fable quota is out)
Checkout: `epic/EPC-005-worker-runtime`. Opus orchestrator + Opus sub-agents (`task-open.sh` / `task-merge.sh`), at most 3 in parallel. Feature reviews live in `.worktrees/_orchestration/reviews/<FTR>.md`; fix rounds run as `task/<FTR>-FIX` branches.
- **Merged into the epic (full gate + Opus review + fix round):** `FTR-PROVIDER` (`933ba46`), `FTR-PROMPT` (`d3f5514`).
- **`feature/EPC-005-OUTPUT`:** all 4 tasks done, full gate green, review SHIP-WITH-FIXES; `OUTPUT-FIX` running, then re-gate and merge.
- **Running:** `CATALOG-02`, `LOCAL-02`. Done on features: `CATALOG-01`, `LOCAL-01`, `PI-03`.
- **Next:** `CATALOG-03`, `LOCAL-03`, `PI-01` (after CATALOG-02), `ARTIFACTS-01` (after FTR-OUTPUT on epic), then TOOLS, INVOKE, TALK, FALLBACK, GUARD.
- **Deferred follow-ups:** typed `UnknownEventsReport` on `HarnessOutcome` so the inspector panel stops parsing the runner log line (FTR-PROVIDER review); `trial_runs.rs` should call the new `GitWorktreeDriver` probes (FTR-OUTPUT review); no node-settings field for `owned_paths` yet; `promptBundle` not yet passed to the inspector (needs a run snapshot carrying `ComposedPromptBundle`).
- Stale branches `task/BUILDER-01`, `task/BUILDER-05` (EPC-002, closed) are left untouched.
- **Epic rulings enforced (`EPC-005`):** User harness files merge key-by-key over shipped defaults; `write_brief` and `list_agents` omitted from tool service; all invocation records, logs, artifacts, tool calls, consultation transcripts, and fallback/limit/guard records live under `<workspace>/.prometheon/` (`WorkspaceDb`, HC8 — never `state.db`, extending existing `0007_custom_programs.sql` `invocations` table idempotently in `0012_invocations.sql`); every new `GET` route registered in `get_readonly_integration.rs`.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-001 Workers: done** (all 7 catalog features + `FTR-PLUGINS` / `D-061` verified green).
- **EPC-002 Flow authoring: done** (all 7 catalog features / 28 tasks verified green).
- **EPC-003 Project context: done** (all 4 catalog features / 20 tasks verified green).
- **EPC-005 Worker runtime: in progress** (13/46 tasks done; FTR-PROVIDER and FTR-PROMPT merged; Opus only).
- Remaining epic stack: `EPC-004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022`.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-16 00:22 | 23% / 99% | Continuous build started under updated 90% 5h / 95% weekly policy. |
| 12-16 01:28 | 16% / 76% | Switched subagents to `flash` tier (~9x cheaper per task). |
| 12-16 03:12 | 13% / 65% | Closed `EPC-001` (`354/354` Vitest + full Rust suite green). |
| 12-16 05:58 | 9% / 96% | Closed `EPC-002` (28 tasks; `407/407` Vitest + full Rust suite green; 5h reset). |
| 12-16 07:28 | 6% / 84% | Closed `EPC-003` (20 tasks; `430/430` Vitest + full Rust suite green). |
| 12-16 07:55 | 5% / 80% | Landed `PROVIDER-01/02/04`, `CATALOG-01`, `OUTPUT-04`, `PI-03`. Hit 95% weekly cap (`5%` left); waiting for reset (`2026-12-19 20:32 -05`). |
