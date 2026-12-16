# STATUS

Updated 2026-12-16 01:02. Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep under 5 KB.

## User directives active (2026-12-16)
1. **Continuous execution quota policy:** No daily slice pauses (`AGY_MAX_DAILY_WEEKLY_BURN_PCT=100`). Pause to wait only if 5-hour session usage reaches **90%** (`<= 10%` remaining) or weekly usage reaches **95%** (`<= 5%` remaining); hard stop only if weekly runs totally dry (`0%` remaining).
2. **Open Plugin Architecture & Optional Graph RAG (`D-061`):** Open `prometheon-plugin.json` v1 capability for user & community plugins (opt-in, zero overhead when disabled, bare `env_names` only per HC2, all runtime data under `<workspace>/.prometheon/plugins/<plugin_id>/` per HC8), shipped with optional `plugins/graph-rag/` MCP stdio + skill reference plugin and `docs/PLUGINS.md` SDK & authoring guide.

## Resume / Active Wave
Checkout: `epic/EPC-001-workers`.
- **Merged onto `epic/EPC-001-workers`:**
  - `FTR-WORKER` (7 tasks: `WORKER-01`..`07`) — **done**
  - `FTR-TRIAL` (3 tasks: `TRIAL-01`..`03`) — **done**
  - `FTR-PLUGINS` (`PLUGIN-01`: `plugins/graph-rag/` MCP stdio server, core wiki link/backlink indexer, `SKILL.md`, 4 Vitest/stdio E2E tests, and `docs/PLUGINS.md`) — **done**
- **In flight (3 parallel disjoint worktrees):**
  1. `VERSIONS-04` (`flash`, `.worktrees/VERSIONS-04` on `feature/EPC-001-VERSIONS`, which already holds `VERSIONS-01, 02, 03, 06`): `versionsApiClient.ts` + `VersionHistoryDrawer.tsx`. Next on `VERSIONS`: `VERSIONS-05` + `VERSIONS-07`, then merge `FTR-VERSIONS`.
  2. `LIBRARY-01` (`.worktrees/LIBRARY-01` on `feature/EPC-001-LIBRARY`): `crates/flow-contracts/src/library.rs` (`PrometheonPluginManifest`, `WorkspacePaths::plugin_data_dir` & `library_source_dir`) + `crates/flow-engine/src/library_scan.rs`. Next on `LIBRARY`: `LIBRARY-03..08` (workspace-scoped fetcher, routes, MCP/plugin scratch staging & UI).
  3. `PROGRAM-03` (`.worktrees/PROGRAM-03` on `feature/EPC-001-PROGRAM`): `CustomProgramRunner`, `prepare_custom_program`, `factory_agent.py`, `fake-uv.mjs` in `crates/flow-harnesses`. Next on `PROGRAM`: `PROGRAM-01, 02, 04, 05, 06`.
- **Queued next in `EPC-001`:** `FTR-OVERRIDES` (`OVERRIDES-01..06`), `FTR-SCORE` (`SCORE-01..04`), then `EPC-001` audit & cut `epic/EPC-002-flow-authoring`.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-001 Workers: in progress** (`WORKER` done, `TRIAL` done, `PLUGINS` done; `VERSIONS`, `LIBRARY`, `PROGRAM` active; `OVERRIDES`, `SCORE` queued).
- Remaining epic stack: `EPC-002 003 005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022`.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-16 00:22 | 23% / 99% | Continuous build started under updated 90% 5h / 95% weekly policy. |
| 12-16 00:58 | 19% / 86% | After `TRIAL-02` merge, `VERSIONS-06`, `PLUGIN-01`, `TRIAL-03` (4 `inherit` Carbon subagents = 4 pts). Switched subagents to `flash` (UI/config/tests) and `pro` (Rust engine/daemon) to preserve ~5-8x weekly runway. |
