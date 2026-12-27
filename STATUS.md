# STATUS

Updated 2026-12-26. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History up to 2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

## RESUME HERE (active Line A session, 2026-12-26, Opus builds, Fable reviews)
- **On dev:** epics 006 (H9 delivered), 015, PRICING (step 57), METER (`ec116921`, step 62). Closing audit of 006, 008,
  010, 011, 012, 015: `docs/plan/EPIC-AUDITS-006-015.md`; decisions: `docs/plan/AUDIT-DECISIONS.md`.
- **Epic 016 (SHELL, HOME, ACCESS, HELP):** all 14 rows merged; Fable review BLOCK (3), ruling in `docs/plan/EPC-016-REVIEW.md`;
  fix round merged on `fix/016-review` (`3690b391`), full gate running in `.worktrees/FIX-016`; then browser check and a
  Fable fix check. It carries RETENTION-01..03, so **018 reaches dev before 016**.
- **Epic 018 RETENTION:** 01-03 on feature/EPC-018-RETENTION; 04-07 start when CONSUMPTION is on dev.
- **Line B:** CONSUMPTION fix round done (`b4ea7227..2d12bab9`), Fable fix check running; SEEN 01-03 + 02B on
  feature/EPC-021-SEEN (re-merges fixed CONSUMPTION before its review); LANGUAGE starts from `fix/016-review` after its gate.
- **fix/audit-risky** (`.worktrees/AUDIT-RISKY`): the audit's 8 risky follow-ups, building.
- **Schema steps in landing order:** 63 CONSUMPTION, 64 SEEN, 65 RETENTION-04, 66 USAGE follow-up 14 (Line B); step N
  merges to dev only after N-1. **Shared CPU cap:** load > 12 starts nothing; Line B 3 builders, Line A 2; CARGO_BUILD_JOBS=4;
  one full gate on the machine at a time; LANGUAGE phase 1 from `fix/016-review`, phase 2 after RETENTION-06/07.
- **Priority (user, 2026-12-26): finish Line A and Line B first.** The audit's build tasks and ~25 small gaps are
  **Line C**, started only after A and B are done.

## User directives active
1. **Two lines (2026-12-19):** Line A owns the core spine and reviews Line B before `dev`; Line B runs `docs/plan/LANE-B.md`.
2. **Quota (2026-12-22):** check `agy usage`; wait at **95% of 5-hour window** (`<= 5%` remaining) and **stop all work at 97% weekly** (`<= 3%` remaining). Deliver high-level summary table at 1:00 PM.
3. **Plugins (D-070):** open plugin format, optional, zero cost when off.
4. **Strict GET rule (2026-12-19):** a GET never changes state and never starts a process.
5. **Routing & CPU caps (`RULES.md`):** 16 shared cores; start nothing while 5-min load > 12; at most 3 building agents, 2 fast gates, 1 full gate; independent review on contracts, engine, storage, or security.

## Line A state & active user decisions
- **On `dev`:** EPC-007 (`a5c678f4`), EPC-008 (`ff6bede5`; H2, schema 35), EPC-012 `EVENTS` + `INSPECT` (`45c6b6da`; H3, schema 37), EPC-018 `ENVIRONMENT` (`e7397636`, **workspace schema 38**). Line B: M1 on `dev` (`a1bccaea`), B4 done on `lane-b` (`19a61b69`), B5 unblocked.
- **All 5 product decisions settled (2026-12-21 23:36):**
  1. Chat-made cards wait as drafts until user click before any agent takes them; returning a running card to Backlog asks for confirmation first (`ORCHESTRATOR`).
  2. Codex allowed in chat under its read-only sandbox (`holds_tool_limits = true`) with UI note that local Codex MCP/plugins remain reachable (`ORCHESTRATOR`).
  3. Plain editor Run refuses flows containing `HumanReview` steps with `"Start it as a session"` (shipped in `CUSTOM-02B`).
  4. Single `agy` recording run approved for `ASSET-07B` only.
  5. Compact rounds > 200 (configurable in Settings), keeping one-line summary, pinned KPIs, and usage totals (`ROUND-03D`).
- **Earlier 2026-12-21 rulings still binding:** only the user resumes a session (`resume_session` unserved); unreadable project `settings.json` refuses the run; Settings app-level env-name tick for Builder (`ENVIRONMENT-06B`, merged); process watch shows program name only (`INSIDE`); run texts masked before storage with `[secret removed]` (`MASKING`); "Size" replaces "Appetite" on screen.
- **Handoffs:** H1-H4 and H6 delivered (H6 2026-12-24). H8 delivered 2026-12-24. H9 delivered 2026-12-26.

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
824 of 844 plan rows done (98%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 014, 023, 024. In progress: 006, 008, 010, 011, 012 (Line B part), 015, 018.
