# STATUS

Updated 2026-12-17. Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep under 5 KB.

## User directives active (2026-12-16)
1. **Continuous execution quota policy:** No daily slice pauses (`AGY_MAX_DAILY_WEEKLY_BURN_PCT=100`). Pause to wait only if 5-hour session usage reaches **90%** (`<= 10%` remaining) or weekly usage reaches **95%** (`<= 5%` remaining); hard stop only if weekly runs totally dry (`0%` remaining).
2. **Open Plugin Architecture & Optional Graph RAG (`D-061`):** Open `prometheon-plugin.json` v1 capability for user & community plugins (opt-in, zero overhead when disabled, bare `env_names` only per HC2, all runtime data under `<workspace>/.prometheon/plugins/<plugin_id>/` per HC8), shipped with optional `plugins/graph-rag/` MCP stdio + skill reference plugin and `docs/PLUGINS.md` SDK & authoring guide.

3. **No Antigravity from 2026-12-16 08:45 (user):** Fable orchestrates and Opus sub-agents implement and review (`Agent` tool, one task worktree each, brief from `brief.py`, at most 3 in parallel). Do not wait for the Antigravity reset. Spend the Claude quota on as much autonomous work as possible, watching the weekly one; when a session limit stops the work, resume in the next window. Claude usage cannot be read from the shell.

## Resume / Active Wave (2026-12-17, Opus orchestrates; Fable quota out)
Checkout: `epic/EPC-004-session-control` (from the verified EPC-005 tip `a6736f0`). Opus orchestrator + Opus sub-agents (`task-open.sh` / `task-merge.sh`), at most 3 in parallel, contracts first. Per feature: tasks pass the fast gate, then full gate (`gate.sh <wt> --rust`), Opus review → `.worktrees/_orchestration/reviews/<FTR>.md`, fix round on `task/<FTR>-FIX`, re-gate, merge into the epic. After merging the epic into a feature, regenerate bindings and compile all targets (new required fields break hand-built test structs).
- **EPC-004 plan:** 10 features, 47 tasks (START, TURN, GATE, PAUSE, RECOVERY, STOP, QUEUE, AUTO, TRIGGER, BREAKPOINT); plus carried-over rows from EPC-001/002/003/005 in the plan (session runtime wiring of overrides, versions, instructions, spec, output gating, artifacts, local-server preflight).
- **EPC-005 leftovers likely closed by EPC-004 TURN-04 (SessionDriver):** flow nodes get no agent tools (no ConsultScope registered, no AskAgent grant, no session/turn passed); cut-run wait/patch/switch only for session work; node fallback badge infers the model; GuardWarningEvent has no tool name; harness descriptors list no polling tools yet.
- **EPC-004 progress:** contracts START-01, TURN-01, GATE-01, PAUSE-01, RECOVERY-01 on the epic (schema 23); START-02 merged into its feature. TURN-02 merged into its feature. TURN-03 merged into its feature. START-03 merged into its feature; feature/EPC-004-START merged into feature/EPC-004-TURN (TURN-04 needs it). TURN-06 merged. Running: STOP-01, TURN-04, START-04. TURN fix round also: packages/domain apiClient parseFlowTurnDef drops skippable_when/step_mode/prerequisite_outputs/max_parallel_cards (UI save would strip them); a prerequisite on a skippable step's output must not block later steps (TURN-04 skip handling). START fix round: START-03 is +676 non-test lines (limit 650) and puts attachment bytes as base64 in SessionAttachment.path (consider an optional content field); no SessionCreated event (emits SessionStarted). Restart policy lives only in settings.json (AppSettings.after_restart; no app_settings table). RECOVERY-04: add an optional workspace to StoppedSessionNotice for cross-workspace resume. TURN fix round: align max_parallel_cards default to 2 (TURN-01 doc and TURN-02 compile_turn_slice say 1); condition 'iteration' counts every run of a card (retries too). TURN-04 translates engine EngineEvent/EngineCommand (carry card+attempt) to wire SessionEvent/SessionCommand. PAUSE-01 types: flow_contracts::session_runtime::{SessionGuardLimits, CutRunRecord} (not re-exported); finishing_runs_count is computed on read. Ruling: no new ValidationError variant for bad conditions (diagnostics already report invalid_expression); launch (START-03/TURN-04) must run validate_conditions and refuse. Notes: TURN-04 stores a whole-step checkpoint's card_id as '' (not NULL); gate kinds keep the existing names (SelectItems = SelectCards, ApproveCard = CardReview, ApproveFix = ApproveFixes); migrations with triggers go through sqlx::raw_sql; GATE-04 must drop Stopped sessions from Home 'Continue' (computeContinueSessions).
- **Workspace schema version:** 23 on the epic; each new migration raises it above the epic's at merge time.
- **Tests never reach a real server:** clients created only in `main.tsx` and injected; null = no fetch; the vitest setup refuses ports 3000/5173.
- **For the user:** FALLBACK-04's held-CLI probe runs one tiny real prompt ('Reply with OK.') per held CLI per try.
- **Deferred follow-ups:** typed `UnknownEventsReport` on `HarnessOutcome`; `trial_runs.rs` should use the `GitWorktreeDriver` probes; `promptBundle` not passed to the inspector; `opencode models` list command; FTR-CATALOG polish 4 and 7; hermes stdout read fully as text once the daemon tests stop using it as the JSON fake.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-001 Workers: done** (all 7 catalog features + `FTR-PLUGINS` / `D-061` verified green).
- **EPC-002 Flow authoring: done** (all 7 catalog features / 28 tasks verified green).
- **EPC-003 Project context: done** (all 4 catalog features / 20 tasks verified green).
- **EPC-005 Worker runtime: done** (46 tasks; `docs/plan/EPC-005-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-004 Session control: in progress** (10/47).
- Remaining epic stack after EPC-004: `009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022`.

## Quota ledger
Antigravity is no longer used (ended 2026-12-16 at 5% weekly). Claude usage cannot be read from the shell: Opus sub-agents run at most 3 in parallel, one task each, short replies.
