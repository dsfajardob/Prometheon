# STATUS

Updated 2026-12-16 07:28. Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep under 5 KB.

## User directives active (2026-12-16)
1. **Continuous execution quota policy:** No daily slice pauses (`AGY_MAX_DAILY_WEEKLY_BURN_PCT=100`). Pause to wait only if 5-hour session usage reaches **90%** (`<= 10%` remaining) or weekly usage reaches **95%** (`<= 5%` remaining); hard stop only if weekly runs totally dry (`0%` remaining).
2. **Open Plugin Architecture & Optional Graph RAG (`D-061`):** Open `prometheon-plugin.json` v1 capability for user & community plugins (opt-in, zero overhead when disabled, bare `env_names` only per HC2, all runtime data under `<workspace>/.prometheon/plugins/<plugin_id>/` per HC8), shipped with optional `plugins/graph-rag/` MCP stdio + skill reference plugin and `docs/PLUGINS.md` SDK & authoring guide.

## Resume / Active Wave
Checkout: `epic/EPC-005-worker-runtime` (cut from closed `epic/EPC-003-project-context`).
- **`EPC-003` Project context — 100% DONE & VERIFIED (`gate.sh --rust` exit 0: `tsc`, `oxlint`, `430/430` Vitest, design-token & zero-credential greps, definitions bundle, `rustfmt`, Specta parity, workspace `clippy`, and full Rust unit + integration suite passing):**
  - `FTR-PROJECT` (`PROJECT-01`..`05`) — **done**
  - `FTR-FOLDER` (`FOLDER-01`..`07`) — **done**
  - `FTR-INSTRUCTIONS` (`INSTRUCTIONS-01`..`03`) — **done**
  - `FTR-SPEC` (`SPEC-01`..`05`) — **done**
- **Starting `EPC-005` Worker runtime (`epic/EPC-005-worker-runtime`):**
  - Features: `FTR-PROVIDER` (`PROVIDER-01`..`05`), `FTR-CATALOG` (`CATALOG-01`..`03`), `FTR-LOCAL` (`LOCAL-01`..`03`), `FTR-PROMPT` (`PROMPT-01`..`03`), `FTR-OUTPUT` (`OUTPUT-01`..`04`), `FTR-ARTIFACTS` (`ARTIFACTS-01`..`03`), `FTR-TOOLS` (`TOOLS-01`..`04`), `FTR-PI` (`PI-01`..`03`), `FTR-INVOKE` (`INVOKE-01`..`04`), `FTR-TALK` (`TALK-01`..`05`), `FTR-FALLBACK` (`FALLBACK-01`..`05`), `FTR-GUARD` (`GUARD-01`..`04`).
  - Epic rulings enforced: user harness files merge key-by-key over shipped defaults; `write_brief` and `list_agents` omitted from tool service; all invocation records, logs, artifacts, tool calls, consultation transcripts, and fallback/limit/guard records live under `<workspace>/.prometheon/` (`WorkspaceDb`, HC8 — never `state.db`).

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-001 Workers: done** (all 7 catalog features + `FTR-PLUGINS` / `D-061` verified green).
- **EPC-002 Flow authoring: done** (all 7 catalog features / 28 tasks verified green).
- **EPC-003 Project context: done** (all 4 catalog features / 20 tasks verified green).
- **EPC-005 Worker runtime: in progress**.
- Remaining epic stack: `EPC-004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022`.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-16 00:22 | 23% / 99% | Continuous build started under updated 90% 5h / 95% weekly policy. |
| 12-16 01:28 | 16% / 76% | Switched subagents to `flash` tier (~9x cheaper per task). |
| 12-16 03:12 | 13% / 65% | Closed `EPC-001` (`354/354` Vitest + full Rust suite green). |
| 12-16 05:58 | 9% / 96% | Closed `EPC-002` (28 tasks; `407/407` Vitest + full Rust suite green; 5h reset). |
| 12-16 07:28 | 6% / 84% | Closed `EPC-003` (20 tasks; `430/430` Vitest + full Rust suite green). Cutting `epic/EPC-005-worker-runtime`. |
