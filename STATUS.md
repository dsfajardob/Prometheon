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
- **EPC-004 progress (26/47 + follow-ups TURN-04B, TURN-07):** on the epic: contracts START-01, TURN-01, GATE-01, PAUSE-01, RECOVERY-01, STOP-01, AUTO-01, QUEUE-01, BREAKPOINT-01, TRIGGER-01 (schema 24) and FTR-START (eac90a6, two fix rounds). Feature chain still off the epic, merge in this order: TURN (all done incl. 04B, 07; .worktrees/FTR-TURN has the epic merged in, full gate + Opus review running) → GATE (02 done) → PAUSE (02 done) → RECOVERY (02 done); each has the previous merged in. Also off the epic: QUEUE (02 done), AUTO (01-02 done; has GATE merged in). Running: TRIGGER-02. TRIGGER notes: keep_awake_while_running is an AppSettings bool (off when missing); a repeated idempotency key is an insert error = already fired; schedules are interval minutes or daily HH:MM with weekdays. Next after TURN merges: GATE-03 → AUTO-03, PAUSE-03, BREAKPOINT-02, QUEUE-03. Epic gate after the START merge: green (503 vitest).
- **For the TURN review/fix:** max_parallel_cards default 2 everywhere (TURN-01 doc and compile_turn_slice say 1); condition 'iteration' counts every run of a card incl. retries; the driver must take the run set from SessionLaunchSnapshot.disabled_node_ids (snapshot.flow keeps the flow's off flag); MCP server config is not on a flow node's command line (only ticket + PATH); GET turn detail returns SessionTurn; checkpoints are per unit, not per node.
- **For later tasks:** GATE-03 keeps gate kind names (SelectItems = SelectCards, ApproveCard = CardReview, ApproveFix = ApproveFixes); a node waiting at a gate holds its concurrency permit (QUEUE-03); GATE-04 drops Stopped sessions from Home 'Continue'. PAUSE-03 implements CutRunProbe from FALLBACK's cli_session_id / cut_patch_artifact_id. RECOVERY-03 replaces the '_continuation' input port with an optional NodeExecutionRequest field. RECOVERY-04 adds an optional workspace to StoppedSessionNotice. STOP-02 adds a name method (with default) to EmergencyStopHook. AUTO-03 persists the AUTO-01 session/card fields.
- **AUTO notes:** YOLO never resolves ConfirmDelivery or LimitDecision; an empty card review gate is auto-approved; a review gate with any failed-QA card stays open for the user; project scope has only yolo_defaults: bool (AUTO-03 converts it).
- **BREAKPOINT notes:** Session.step_mode is Option<bool> (not the StepMode enum, which means standard/per-card loop); spec003ApiClient does not parse the new breakpoint fields yet (BREAKPOINT-04).
- **Rulings:** named_inputs keyed by Input node id; no new ValidationError variant for bad conditions (invalid_expression already blocks launch); whole-step checkpoints store card_id ''; migrations with triggers via sqlx::raw_sql; restart policy and concurrency live only in settings.json; a session enabled:true re-enables flow/project offs (layers flow < project < session) and is never carried into the next launch's defaults.
- **Pre-existing:** parseAgentOverride drops provider and other override fields; get_asset serves non-passive types as downloads (PDF under CSP sandbox may be blocked in Chromium).
- **Workspace schema version:** 24 on the epic; each new migration raises it above the epic's at merge time.
- **Tests never reach a real server:** clients created only in `main.tsx` and injected; null = no fetch; the vitest setup refuses ports 3000/5173.
- **For the user:** FALLBACK-04's held-CLI probe runs one tiny real prompt ('Reply with OK.') per held CLI per try.
- **Deferred follow-ups:** typed `UnknownEventsReport` on `HarnessOutcome`; `trial_runs.rs` should use the `GitWorktreeDriver` probes; `promptBundle` not passed to the inspector; `opencode models` list command; FTR-CATALOG polish 4 and 7; hermes stdout read fully as text once the daemon tests stop using it as the JSON fake.

## Tracker
- **E00 foundation: done** (39 tasks; `docs/plan/E00-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-001 Workers: done** (all 7 catalog features + `FTR-PLUGINS` / `D-061` verified green).
- **EPC-002 Flow authoring: done** (all 7 catalog features / 28 tasks verified green).
- **EPC-003 Project context: done** (all 4 catalog features / 20 tasks verified green).
- **EPC-005 Worker runtime: done** (46 tasks; `docs/plan/EPC-005-VERIFICATION.md`, awaits user merge to `main`).
- **EPC-004 Session control: in progress** (21/47).
- Remaining epic stack after EPC-004: `009 007 008 012 011 013 006 018 016 015 010 014 017 019 020 021 022`.

## Quota ledger
Antigravity is no longer used (ended 2026-12-16 at 5% weekly). Claude usage cannot be read from the shell: Opus sub-agents run at most 3 in parallel, one task each, short replies.
