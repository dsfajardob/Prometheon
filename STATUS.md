# STATUS

Updated 2026-12-22. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History up to 2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

## RESUME HERE (active Line A session, 2026-12-22)
Read `.worktrees/_orchestration/handover/_ORCHESTRATOR.md` and each task's handover note.
- **Merged after gate & review:** `CONTEXT-02B` (`d6356021`), `CONTEXT-03` (`a71fd5d1`), `MASKING-01` (`9ee0543b`), `KEYS-03C` (`fd08cb01`), `ASSET-01` (`5ad6f192`, `AssetFolder` hardened `1e100c0b`).
- **Gating now:** `INSIDE-LIVE` (`8a2a94b6` + load fix) and `COACH-GATE` (`0af8f38e`, 3-line review fix applied; browser check + full gate next).
- **Next:** `ASSETPATH-03F` (symlink/size guard in `runner.rs::collect_output_globs`), mid-way tasks (`CONTEXT-02`, `CUSTOM-02B` + Decision 3, `ENVIRONMENT-06B`, `KEYS-03B`, `ATTENTION-02B`), and pre-build checks (`MIXED` done; `NESTED`, `ART`, `HANDOVER` running; `TREE`, `MEDIA`, `STUDIO` next).

## User directives active
1. **Two lines (2026-12-19):** Line A keeps the core spine and reviews Line B before `dev`; Line B
   (Antigravity) runs `docs/plan/LANE-B.md`. Quality stays with Line A.
2. **Quota (2026-12-16):** no daily slices; pause only at 90% of a 5-hour window or 95% weekly.
3. **Plugins (D-070):** open plugin format, optional, zero cost when off.
4. **Strict GET rule (2026-12-19):** a GET never changes state and never starts a process.
5. **Opus xhigh implements, Fable challenges and reviews (2026-12-21):** Line A is the priority. Fable
   writes contracts and pre-flight notes and reviews. CPU caps it: at most 3 building agents (`RULES.md`).
6. **Shared machine (2026-12-20):** one full gate at a time across both lines, two fast gates, capped
   and niced builds, narrow checks in every brief (`RULES.md`).

## Line A now
- **On `dev`:** EPC-007, EPC-008 (`ff6bede5`; H2, schema 35), EPC-012 `EVENTS` + `INSPECT` (`45c6b6da`; H3;
  **workspace schema 37**). Line B: M1 on `dev` (`a1bccaea`), B4 done on `lane-b` (`19a61b69`), B5 unblocked.
- **In flight since 2026-12-21**, each cut from `dev` (`d05b00bb`): `LIVE` (012; both fix rounds in; full gate and
  fix-only review on `gate/EPC-012-LIVE`), `CHAT` (DONE: on the epic branch, `82511e31`), `ORCHESTRATOR` (04 reviewed FIX, fix round running; 04C built on it), `QUESTIONS` (03 and
  03B merged; 02B fixed, waits for a calm re-run), `ATTENTION` (01, 01B, 03 merged; 03B, 03C in work; 02 next),
  `COACH` (014; 03B at gate and review), `ENVIRONMENT` (018; 04B merged; 06, 07 next), `MASKING` (018; 7 rows,
  01 next), `INSIDE` (012; 25 rows, 5 merged; 03, 05, 06B at gate or review), `KEYS` (006; holds the CUSTOM
  contract; 02 building), `CUSTOM` (006; 03 building). The 011 features are stacked on CHAT-05.
- **Ruling (2026-12-21, reversible per CLI):** a chat reply runs only on a CLI whose class holds it to its tool
  limits (Claude Code, Pi, Codex; OpenCode to confirm). Antigravity and Hermes do not answer in chat yet.
- **Recordings (2026-12-21):** real output of `claude`, `codex`, `opencode`, `agy` and `pi`, made once by the
  orchestrator with the user's permission, is in `tests/fixtures/subagents/` on the INSIDE branch (README inside).
- Per feature: rulings in `.worktrees/_orchestration/recheck/<FEATURE>.md`, reviews in `reviews/`, the agents'
  rulebooks `briefs/_line-a-implementer.md` and `_line-a-contract-agent.md` (none tracked by Git).
- Implementers do not run the fast gate (two slots, long queue): narrow checks, commit, stop; the orchestrator
  gates, with `GATE_NO_LOCK=1` for one extra gate of its own while the 5-minute load is under 12. A task branch that holds a feature merge is gated with `--base <that merge commit>`.
- **Stack:** the driver's deepest call needs 1.44 of a 2 MiB stack in a debug build (a guard test trips at 1.5).
- Tasks in flight, gates and verdicts: `docs/plan/PROGRESS.md` §6.
- Handoffs: H1, H2, H3 delivered. Next: H4 (011 ORCHESTRATOR, ATTENTION), H6 (012 INSIDE).

## Waiting on the user
1. Merge `dev` into `main` (nothing is pushed).

## Decided by the user on 2026-12-21 (each is recorded in its feature note)
- Only the person resumes a session; the chat's `resume_session` stays unserved.
- A project settings file that cannot be read refuses the run.
- Builder and API keys: an app-level tick in Settings that stores the variable's NAME (ENVIRONMENT-06B, a new row).
- Process watch: the program name only; a hover or a click shows the full command, read from the system at
  that moment, only while the process runs, and nothing of it is kept (INSIDE-05C, 06G, 07D).
- Recordings of the five CLIs and one resumed run of `claude` and `codex`: allowed and made.
- A Claude agent may start sub-agents unless its switch turns them off (INSIDE-03).
- Close the Emergency Stop window (a small daemon task, to schedule). "Appetite" becomes "Size" on screen (a UI
  rename after LIVE and ATTENTION merge; new text already says "size").
- Run texts are masked before they are stored: key-shaped values become `[secret removed]`, and old records
  are cleaned at the next upgrade (feature MASKING of EPC-018, 7 rows; `recheck/MASKING.md`).
- One more `claude` run (allowed): a sub-agent keeps its run's tool list and deny rules at 2.1.352, so `Task` is
  listed beside any other tool unless the agent's switch is off.
- Keep the commit identity fallback ("Prometheon <prometheon@local>") and the estimates' same-model preference.
- Five late-evening decisions (23:36): (1) chat-made cards wait for the user's click before an agent takes them, and returning a running card asks first; (2) Codex allowed in chat under its read-only sandbox with a UI note on reachable local Codex MCP/plugins; (3) plain editor Run refuses flows with human review steps ("Start it as a session"); (4) one single `agy` recording run approved for `ASSET-07B`; (5) 200-round compaction approved (`ROUND-03D`), keeping summary, pins, and usage totals.

## Line A backlog (small, not in the plan rows)
- `projects_routes` evict() on workspace removal or relocation can close a pool a request holds.
- Resolve a conflict fix card's owner before `bring_target_in`; a routing test through `compile_turn_slice`;
  PlanView `ownerLabel` step titles in `describe_routes`.
- A route listing a workspace's past invocations (lab recorded-run picker).
- Token counts, both proven by the recordings: Claude repeats a message's usage on every content block (a
  per-message key; INSIDE-03 fixes it if small) and a resumed Codex session states the whole total again (a
  baseline from `last_token_usage`; about 30 lines). Also: `opencode run` 2.6.5 lists no `--tools` flag.
- Each open session holds two sockets since LIVE-06 (the shared stream and `watchSession`'s). Join them.
- A run started from the flow workbench names no session, so its nodes cannot show live activity.
- ENVIRONMENT: the check-command filter is reached only from tests (no caller sets `check_command`).
- LIVE: a custom program's run ticket and `task_progress` helper; a hint on a failed run when a sign-in
  variable was held back; the Codex class still passes `-c` (deprecated in codex 0.179.0).
- QUESTIONS: resuming inside the CLI's own session ("04C") is not planned; the unused `AgentToolCall::AskUser`,
  `GetAnswer` and `AgentToolResult::Pending` are retired or kept at the feature review.
- More per feature in `recheck/`: ATTENTION §6 (a hold's kind as data), INSIDE (Linux and Windows process code is
  compiled by nothing here), ORCHESTRATOR (reply logs kept), MASKING (prose after "Bearer" is masked too).
- FTR-RECOVERY: CLI conversation resume is never planned; TURN later items; QUEUE QueueWait gap (archive).

## Known flaky tests (rerun once; a second failure is real)
`steps_progress_in_order_and_prerequisites_hold` (a race in the session's finish; LIVE's review rules on it),
`turn_transitions_integration::a_stopped_daemons…`, `provider_detect::timeout_guard_aborts_hanging_probe…`,
`cards_board_integration::card_text_routes_refuse_secrets_control_chars_and_oversize_values`,
`card_review_integration::a_verdict_of_the_gated_step_only_advises_and_a_send_back_reaches_the_build` (under load),
`card_progress_integration::the_read_shows_the_cards_at_work…` (under load; 3 of 3 on rerun),
`lab_routes_integration::plugin_off_during_limit_hold_stops_the_lab_cleanly` (under load; passed alone).

## Process lessons
- Never `git stash`; never `while pgrep -f` loops; in zsh quote `"${B}:path"` and split pid lists with `${=pids}`.
- Check worktrees come from `wt-new.sh`; read a gate's result from its own exit line and `== ` lines.
- Run vitest from the worktree root (the root config gives jsdom). Tests detect only fake CLIs (PROBE-01).
- Merge one feature into another on the FEATURE branch (a temporary worktree), never inside a task branch:
  the gate measures a task against its feature.

## Tracker
544 of 794 plan rows done (69%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 023, 024. In progress: 006, 008, 010, 011, 012, 014, 015, 018. Split: `docs/plan/PARALLEL-PLAN.md` §3.
