# STATUS

Updated 2026-12-16 05:59. Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep under 5 KB.

## User directives active (2026-12-16)
1. **Continuous execution quota policy:** No daily slice pauses (`AGY_MAX_DAILY_WEEKLY_BURN_PCT=100`). Pause to wait only if 5-hour session usage reaches **90%** (`<= 10%` remaining) or weekly usage reaches **95%** (`<= 5%` remaining); hard stop only if weekly runs totally dry (`0%` remaining).
2. **Open Plugin Architecture & Optional Graph RAG (`D-061`):** Open `prometheon-plugin.json` v1 capability for user & community plugins (opt-in, zero overhead when disabled, bare `env_names` only per HC2, all runtime data under `<workspace>/.prometheon/plugins/<plugin_id>/` per HC8), shipped with optional `plugins/graph-rag/` MCP stdio + skill reference plugin and `docs/PLUGINS.md` SDK & authoring guide.

## Resume / Active Wave
Checkout: `epic/EPC-003-project-context` (cut from closed `epic/EPC-002-flow-authoring` at `b5e7d17`).
- **`EPC-002` Flow authoring — 100% DONE & VERIFIED (`gate.sh --rust` exit 0: `tsc`, `oxlint`, `407/407` Vitest, design-token & zero-credential greps, definitions bundle, `rustfmt`, Specta parity, workspace `clippy`, and full Rust unit + integration suite passing):**
  - `FTR-GRAPH` (`GRAPH-01`..`04`) — **done**
  - `FTR-CANVAS` (`CANVAS-01`..`04`) — **done**
  - `FTR-VALIDATE` (`VALIDATE-01`..`03`) — **done**
  - `FTR-TEMPLATES` (`TEMPLATES-01`..`03`) — **done**
  - `FTR-YAML` (`YAML-01`..`03`) — **done**
  - `FTR-CODE` (`CODE-01`..`04`) — **done**
  - `FTR-BUILDER` (`BUILDER-01`..`07`) — **done**
- **Starting `EPC-003` Project context (`epic/EPC-003-project-context`):**
  - Features: `FTR-PROJECT` (`PROJECT-01`..`05`), `FTR-FOLDER` (`FOLDER-01`..`07`), `FTR-INSTRUCTIONS` (`INSTRUCTIONS-01`..`03`), `FTR-SPEC` (`SPEC-01`..`05`).
  - Epic rulings enforced: 7 project tabs (`Sessions`, `Flows`, `Agents`, `Specs`, `Instruction`, `Folders`, `Settings`; context files in `Instruction`, no `Knowledge` tab, no retrieval-strategy endpoint); optional steps (`FlowTurnDef.optional`) + gated step send-back (no spec-specific step flag); all linked folders, project specs/versions, and project instructions live in `<workspace>/.prometheon/` (`WorkspaceDb` / `WorkspacePaths`, HC8).

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-001 Workers: done** (all 7 catalog features + `FTR-PLUGINS` / `D-061` verified green).
- **EPC-002 Flow authoring: done** (all 7 catalog features / 28 tasks verified green).
- **EPC-003 Project context: in progress**.
- Remaining epic stack: `EPC-005 004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022`.

## Quota ledger (Antigravity, Gemini models)
| When | Weekly / 5 h left | Note |
|---|---|---|
| 12-16 00:22 | 23% / 99% | Continuous build started under updated 90% 5h / 95% weekly policy. |
| 12-16 01:28 | 16% / 76% | Switched subagents to `flash` tier (~9x cheaper per task). |
| 12-16 03:12 | 13% / 65% | Closed `EPC-001` (`354/354` Vitest + full Rust suite green). Cut `epic/EPC-002-flow-authoring`. |
| 12-16 05:58 | 9% / 96% | Closed `EPC-002` (all 7 features / 28 tasks; `407/407` Vitest + full Rust suite green; 5h window reset to 96%). Cutting `epic/EPC-003-project-context`. |
