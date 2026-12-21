# STATUS

Updated 2026-12-21. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History up to 2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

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
- **In flight since 2026-12-21**, each cut from `dev` (`d05b00bb`): `LIVE` (012; all tasks merged, feature
  reviews running), `CHAT` (reviewed twice, third full gate), `ORCHESTRATOR`, `QUESTIONS` (011), `COACH` (014),
  `ENVIRONMENT` (018), `INSIDE` (012; contract merged, split into 22 rows, cut from LIVE); contracts and
  pre-flight notes for `ATTENTION` (011), `KEYS`, `CUSTOM` (006).
  The 011 features are stacked: ORCHESTRATOR and QUESTIONS hold CHAT-05 (merged in by the orchestrator).
- Per feature: rulings in `.worktrees/_orchestration/recheck/<FEATURE>.md`, reviews in `reviews/`, the agents'
  rulebooks `briefs/_line-a-implementer.md` and `_line-a-contract-agent.md` (none tracked by Git).
- Implementers do not run the fast gate (two slots, long queue): narrow checks, commit, stop; the orchestrator
  gates. A task branch that holds a feature merge is gated with `--base <that merge commit>`.
- **Stack:** the driver's deepest call needs 1.44 of a 2 MiB stack in a debug build (a guard test trips at 1.5).
- Tasks in flight, gates and verdicts: `docs/plan/PROGRESS.md` §6.
- Handoffs: H1, H2, H3 delivered. Next: H4 (011 ORCHESTRATOR, ATTENTION), H6 (012 INSIDE).

## Waiting on the user
1. Merge `dev` into `main` (nothing is pushed).
2. The commit identity fallback when no Git identity is set (IDENTITY-FALLBACK).
3. Whether to close the Emergency Stop window gap (runs started in the 5 s before a stop escape it).
4. The word for a session's size: "Appetite" (kept) or "Size".
5. Estimates from history: cards "on the same model" as a preference (kept) or as a rule.
6. One short real run of `claude` and of `codex` (first and resumed) to record each CLI's stream: the
   LIVE-02 review believes two token counts are too high (Claude repeats a message's usage per content
   block; a resumed Codex session states the whole total again). Tests never call a real CLI.
7. `resume_session` by chat: not served, because a reply in flight could lift a quota, limit or user pause.
   Keep it so (recommended), let Resume cancel a pending pause, or let the coordinator answer when paused.
8. A project settings file that cannot be read refuses the run (ruled); or run under the strictest defaults.
9. Builder and API keys (ENVIRONMENT-06): an app-level tick storing the variable's NAME (planned), or a documented limit.
10. INSIDE: recorded sub-agent runs of each CLI (extends 6; blocks INSIDE-03, 03B, 03C, 04), and whether the
   process watch keeps command lines (the spec) or the program name only (ruled, hard constraint 2).

## Line A backlog (small, not in the plan rows)
- `projects_routes` evict() on workspace removal or relocation can close a pool a request holds.
- Resolve a conflict fix card's owner before `bring_target_in`; a routing test through `compile_turn_slice`;
  PlanView `ownerLabel` step titles in `describe_routes`.
- A route listing a workspace's past invocations (lab recorded-run picker).
- Token counts, after the recordings of item 6: a per-message key on `CliHarnessBackend` (Claude) and a
  baseline for a resumed Codex session. About 40 lines each.
- Each open session holds two sockets since LIVE-06 (the shared stream and `watchSession`'s). Join them.
- A run started from the flow workbench names no session, so its nodes cannot show live activity.
- ENVIRONMENT: the check-command filter is reached only from tests (no caller sets `check_command`).
- LIVE: a custom program's run ticket and `task_progress` helper; a hint on a failed run when a sign-in
  variable was held back; the Codex class still passes `-c` (deprecated in codex 0.179.0).
- QUESTIONS: resuming inside the CLI's own session ("04C") is not planned; the unused `AgentToolCall::AskUser`,
  `GetAnswer` and `AgentToolResult::Pending` are retired or kept at the feature review.
- FTR-RECOVERY: CLI conversation resume is never planned; TURN later items; QUEUE QueueWait gap (archive).

## Known flaky tests (rerun once; a second failure is real)
`steps_progress_in_order_and_prerequisites_hold` (a race in the session's finish; LIVE's review rules on it),
`turn_transitions_integration::a_stopped_daemons…`, `provider_detect::timeout_guard_aborts_hanging_probe…`,
`cards_board_integration::card_text_routes_refuse_secrets_control_chars_and_oversize_values`,
`card_review_integration::a_verdict_of_the_gated_step_only_advises_and_a_send_back_reaches_the_build` (under load).

## Process lessons
- Never `git stash`; never `while pgrep -f` loops; in zsh quote `"${B}:path"` and split pid lists with `${=pids}`.
- Check worktrees come from `wt-new.sh`; read a gate's result from its own exit line and `== ` lines.
- Run vitest from the worktree root (the root config gives jsdom). Tests detect only fake CLIs (PROBE-01).
- Merge one feature into another on the FEATURE branch (a temporary worktree), never inside a task branch:
  the gate measures a task against its feature.

## Tracker
497 of 708 plan rows done (70%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 023, 024. In progress: 008, 010, 011, 012, 014, 018. Split: `docs/plan/PARALLEL-PLAN.md` §3.
