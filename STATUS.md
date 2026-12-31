# STATUS

Updated 2026-12-31. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`, `docs/plan/STATUS-ARCHIVE-2026-12-31.md`. Keep this file under 6 KB.

## RESUME HERE (2026-12-31, after the overnight UIFIX run)
- **UIFIX landed on `dev`:** c7ef0599 (54 merges) + UIFIX-LAST (merging) + the docs commit (`task/UIFIX-DOCS`);
  `main` untouched (5078c724), nothing pushed. All of it: `docs/plan/UIFIX-OVERNIGHT.md`.
- **Restart `make dev`** to see it (it rebuilds the daemon). Behavior tests (real CLIs): `~/Documents/behavior_tests`,
  never run by a gate. Schema on dev: workspace 67, app 3; next free 68 / 4.
- **Gate (2026-12-27):** quick gates test only what the diff touches, retry a failed target once, clear the vitest cache in
  worktrees; the whole suite runs in the full gate (`docs/plan/RULES.md`, testing strategy). Make every worktree with
  `wt-new.sh` (for a plain `git worktree add`, run `wt-new.sh <slug> x x` after).
- **Open decisions (tonight's default in brackets):**
  1. Antigravity `/swarm`: one paid recorded run? [not run; wording only]
  2. Editor nodes and Library cards turn over like step cards? [later]
  3. Multi-agent for workers only (no checker, no gate)? [yes]
  4. A declared file not written: a warning, not a failure? [yes]
  5. Antigravity's answer = its progress messages joined; final message only is a contract change. [as is]
  6. "Checkpoint" commits reach `main` on delivery, as you. [as is]
  7. A failed agent's files are lost on Try again. [as is]
  8. `/nano-banana` as a picture line, not a command? [yes, next Rust package]
  9. "Conversation · N turns" badge: build or remove? [remove; still drawn]
  10. A locked spec QA wants changed: ask after two identical rejections? [later]
  11. Main checkout's uncommitted RTK edits (AGENTS.md, CLAUDE.md, RTK.md): commit or restore.
  Kept unless you say: Talk closing words, Run/Round, state words, Sessions-tab chips, the strip under the Graph.
- The 2026-12-27 resume notes (all done): `docs/plan/STATUS-ARCHIVE-2026-12-31.md`.

## User directives active
1. **Two lines (2026-12-19):** Line A owns the core spine and reviews Line B before `dev`; Line B runs `docs/plan/LANE-B.md`.
2. **Quota (2026-12-22):** check `agy usage`; wait at **95% of 5-hour window** (`<= 5%` remaining) and **stop all work at 97% weekly** (`<= 3%` remaining). Deliver high-level summary table at 1:00 PM.
3. **Plugins (D-070):** open plugin format, optional, zero cost when off.
4. **Strict GET rule (2026-12-19):** a GET never changes state and never starts a process.
5. **Routing & CPU caps (`RULES.md`):** 16 shared cores; start nothing while 5-min load > 12; at most 3 building agents, 2 fast gates, 1 full gate; independent review on contracts, engine, storage, or security.
6. **Dev, never main (2026-12-31):** all finished work lands on `dev`; `main` is never touched.

## Line A state & active user decisions
- **All 5 product decisions settled (2026-12-21 23:36):**
  1. Chat-made cards wait as drafts until user click before any agent takes them; returning a running card to Backlog asks for confirmation first (`ORCHESTRATOR`).
  2. Codex allowed in chat under its read-only sandbox (`holds_tool_limits = true`) with UI note that local Codex MCP/plugins remain reachable (`ORCHESTRATOR`).
  3. Plain editor Run refuses flows containing `HumanReview` steps with `"Start it as a session"` (shipped in `CUSTOM-02B`).
  4. Single `agy` recording run approved for `ASSET-07B` only.
  5. Compact rounds > 200 (configurable in Settings), keeping one-line summary, pinned KPIs, and usage totals (`ROUND-03D`).
- **Earlier 2026-12-21 rulings still binding:** only the user resumes a session (`resume_session` unserved); unreadable project `settings.json` refuses the run; Settings app-level env-name tick for Builder (`ENVIRONMENT-06B`, merged); process watch shows program name only (`INSIDE`); run texts masked before storage with `[secret removed]` (`MASKING`); "Size" replaces "Appetite" on screen.

## Waiting on the user
1. Merge `dev` into `main` when ready (nothing is pushed).

## Small Line A backlog (not in plan rows)
- EPC-011 polish (browser check): questions of one asking sorted by ULID not server seq; Turn view says "No question ... exchanged" while questions wait; too many actions on a waiting Turn; native radios white in dark.
- `projects_routes` `evict()` pool close race on workspace removal; conflict-fix card owner resolution before `bring_target_in`; workspace past-invocations route for lab picker; Claude per-block repeated usage & Codex resumed cumulative token baseline (`INSIDE-03`); join dual open-session WebSockets (`LIVE-06`); live activity on standalone workbench runs; Emergency Stop window race; `delete_session` cleanup of events/checkpoints/runs/logs (pair with `CHANGES-04B`); untaken CAS sweep.

## Known flaky tests (rerun once; second failure is real)
`steps_progress_in_order_and_prerequisites_hold`, `turn_transitions_integration::a_stopped_daemons…`,
`provider_detect::timeout_guard_aborts_hanging_probe…`, `coordinator_chat_integration::a_plain_message_is_answered…`, `ws_routes::tests::global_stream_replays_discovers…` (hangs: evict race), `cards_board_integration::card_text_routes_refuse_secrets…`,
`card_review_integration::a_verdict_of_the_gated_step…`, `card_progress_integration::the_read_shows_the_cards_at_work…`,
`lab_routes_integration::plugin_off_during_limit_hold_stops_the_lab_cleanly`, `attention_integration::a_cli_limit_hold_lists…` (lock files caught mid-release), `prompt_lab::store::tests::a_failed_save_keeps…`.

## Tracker
844 of 844 plan rows done (100%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 014, 023, 024. In progress: 006, 008, 010, 011, 012 (Line B part), 015, 018.
