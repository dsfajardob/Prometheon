# STATUS

Updated 2026-12-17 05:30. Rules: `docs/plan/RULES.md`. Archive: `IMPLEMENTATION_PLAN.md` (frozen). Keep under 5 KB.

## User directives active (2026-12-16)
1. **Continuous execution quota policy:** No daily slice pauses (`AGY_MAX_DAILY_WEEKLY_BURN_PCT=100`). Pause to wait only if 5-hour session usage reaches **90%** (`<= 10%` remaining) or weekly usage reaches **95%** (`<= 5%` remaining); hard stop only if weekly runs totally dry (`0%` remaining).
2. **Open Plugin Architecture & Optional Graph RAG (`D-061`):** Open `prometheon-plugin.json` v1 capability for user & community plugins (opt-in, zero overhead when disabled, bare `env_names` only per HC2, all runtime data under `<workspace>/.prometheon/plugins/<plugin_id>/` per HC8), shipped with optional `plugins/graph-rag/` MCP stdio + skill reference plugin and `docs/PLUGINS.md` SDK & authoring guide.

3. **No Antigravity from 2026-12-16 08:45 (user):** Fable orchestrates and Opus sub-agents implement and review (`Agent` tool, one task worktree each, brief from `brief.py`, at most 3 in parallel). Do not wait for the Antigravity reset. Spend the Claude quota on as much autonomous work as possible, watching the weekly one; when a session limit stops the work, resume in the next window. Claude usage cannot be read from the shell.

## Resume / Active Wave (2026-12-17 02:30, Opus orchestrates while Fable quota is out)
Checkout: `epic/EPC-005-worker-runtime`. Opus orchestrator + Opus sub-agents (`task-open.sh` / `task-merge.sh`), at most 3 in parallel. Reviews: `.worktrees/_orchestration/reviews/<FTR>.md`; fixes on `task/<FTR>-FIX`. Contract tasks (ARTIFACTS-01, TOOLS-01, INVOKE-01, TALK-01) went to the epic early (contracts first).
- **On the epic (full gate + Opus review + fix round):** `FTR-PROVIDER`, `FTR-PROMPT`, `FTR-OUTPUT`, `FTR-ARTIFACTS`, `FTR-CATALOG`, `FTR-LOCAL`, `FTR-TOOLS`, `FTR-PI`, `FTR-INVOKE`, `FTR-TALK`; plus GUARD-01 contracts and a vitest guard refusing fetches to ports 3000/5173.
- **All 46 tasks implemented.** `FTR-FALLBACK` gated (486 vitest), review SHIP-WITH-FIXES, `FALLBACK-FIX` running (detection cache for fallback choice, dropped-probe mark, reported reset time, held CLI = quota break for flow nodes, typed fallback validation, read-only probe). `FTR-GUARD` complete (schema 18, contains FALLBACK through 03): after FTR-FALLBACK is on the epic, merge the epic in, resolve shared UI files (AgentProfileForm, agentNodePlugin, runTelemetryStore) and fallback.rs, full gate, review. Then epic audit and the five-result gate.
- **Deferred (not wired in production yet):** cut-run waiting/patch/reset/switch-model run only for session work (no caller sets start_ref; flow nodes use the engine's quota rollback); the node fallback badge guesses the model (daemon should return each move's target in /api/limits); GuardWarningEvent has no tool name; LazyInspectorHost passes no invocation, so stuck details need a GET /api/invocations/{id} client.
- **For the user:** FALLBACK-04's held-CLI probe runs one tiny real prompt ('Reply with OK.') per held CLI per try, spending a little quota.
- **Not wired yet (for the user to schedule):** flow nodes run with no agent tools: nothing registers a ConsultScope or grants AskAgent, and InvocationBridge passes no session/turn; talk lines, step overrides, 'Conversations allowed' and 'May change' paths are saved but not read at run time. Smallest wiring: in InvocationBridge::execute grant the node's tools, register a ConsultScope from its talk lines, pass session/turn, and run consults in the peer's worktree (FTR-TALK review findings 4 and 6). No UI claims a talk happened.
- **Epic audit must check:** the runner's exit-0 stream_error rule (PI-FIX) never fails a good claude/codex run on a non-fatal error event; Pi /login Run button message.
- **Workspace schema version:** epic at 15; every new migration raises it above the epic's at merge time.
- **Tests never reach a real server** (happy-dom origin `localhost:3000` is the user's instance): clients injected, null = no fetch.
- **INVOKE-03 brief notes (add with --note):** issue a TOOLS-02 ticket at spawn and revoke it at exit (revoke returns the accepted submit_output payload); feed the live submit_output check real Git evidence through `OutputProbeAdapter` (today Code contracts always fail it with empty `OutputEvidence`); fill `OutputEvidence.owned_paths` from the node's `owned_paths` (TALK-01); apply `effective_tool_permissions`/`effective_tool_grants` before `flow_harnesses::tool_transport::plan_tool_run` (ruling: harnesses do not depend on flow-engine). Unconfirmed: codex `-c mcp_config=<path>` (not in `codex exec --help`).
- **FTR-PI fix round (after PI-02):** runner must fail a run whose stream reported an Error (Pi exit-0 failed stopReason) instead of trusting the exit code; `definitions/harnesses/pi.json`: `/models` command (`--list-models`, parser `models`), `"output_parser": "auth"` on `/login`, `checked_versions` 1.8.0; `pi auth check` needs `--provider`/`--model` and its JSON shape is unconfirmed (reads Unknown on failure).
- **Deferred follow-ups:** typed `UnknownEventsReport` on `HarnessOutcome` (inspector stops parsing the runner log line); `trial_runs.rs` should call the `GitWorktreeDriver` probes; `promptBundle` not yet passed to the inspector; TS flow parsers drop TALK-01's new fields (TALK-04); `opencode models` list command for catalog refresh; FTR-CATALOG polish items 4 and 7.
- Stale `task/BUILDER-01`/`-05` (EPC-002) left untouched.
- **Epic rulings enforced (`EPC-005`):** User harness files merge key-by-key over shipped defaults; `write_brief` and `list_agents` omitted from tool service; all invocation records, logs, artifacts, tool calls, consultation transcripts, and fallback/limit/guard records live under `<workspace>/.prometheon/` (`WorkspaceDb`, HC8 — never `state.db`, extending existing `0007_custom_programs.sql` `invocations` table idempotently in `0012_invocations.sql`); every new `GET` route registered in `get_readonly_integration.rs`.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-001 Workers: done** (all 7 catalog features + `FTR-PLUGINS` / `D-061` verified green).
- **EPC-002 Flow authoring: done** (all 7 catalog features / 28 tasks verified green).
- **EPC-003 Project context: done** (all 4 catalog features / 20 tasks verified green).
- **EPC-005 Worker runtime: in progress** (26/46 tasks done; 3 features merged, 2 in fix rounds; Opus only).
- Remaining epic stack: `EPC-004 009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022`.

## Quota ledger
Antigravity is no longer used (ended 2026-12-16 at 5% weekly). Claude usage cannot be read from the shell: Opus sub-agents run at most 3 in parallel, one task each, short replies.
