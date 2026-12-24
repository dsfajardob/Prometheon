# STATUS

Updated 2026-12-24. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History up to 2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

## RESUME HERE (active Line A session, 2026-12-24, Opus only)
Quality gate is now once per epic (`RULES.md`, Review levels, 2026-12-24). Opus does all Line A work.
- **H4 DELIVERED:** EPC-011 on `dev` (`51a698eb`, **workspace schema 41**). Epic gate: full gate green, Opus review
  FIX (R1, R2 fixed), browser check 16 PNGs / 0 console errors (`_orchestration/captures/QUESTIONS/REPORT.md`).
- **EPC-014 DONE:** on `dev` (`4e3b4228`, **schema 42**). Epic gate: full gate green x2, review R1-R2 and browser
  check R1-R2 fixed (`_orchestration/captures/EPC-014/REPORT.md`). QUESTIONS-09 reviewed there: sound.
- **H6 DELIVERED:** EPC-012 INSIDE on `dev` (`e95da540`, **schema 43**). Epic gate: full gate green, review R1-R3
  and browser check R1 fixed (`_orchestration/captures/EPC-012/REPORT.md`).
- **H8 in progress:** gate/EPC-006-dev (`.worktrees/EPIC-006-DEV`, schema 45: 44 replay_keys, 45 session_rounds).
  Review R1 fixed + coverage rulings recorded; full gate green but one test, fixed (attention lock wait); browser
  check FIX R1-R7 (`_orchestration/captures/EPC-006/REPORT.md`): fix round on `fix/EPC-006-epic`. Then full gate,
  merge onto dev, then merge dev into epic/EPC-006 and into feature/EPC-015-* (renumber epc015 migration).
- **Building:** `MASKING-07` (feature/EPC-018-MASKING now has dev synced in, a985f062).
- **Waiting:** CHANGES-04 (needs MASKING-01 in its base); ASSET-04C/04D (need EPC-011 in the EPC-015 base: after H8).
- **Next after H8:** MIXED-01 and NESTED-01 (contracts, from the refreshed epic/EPC-006); ASSETPATH-02 (FTR-OVERRIDES, FTR-FOLDER).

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
- **Earlier 2026-12-21 rulings still binding:** only the user resumes a session (`resume_session` unserved); unreadable project `settings.json` refuses the run; Settings app-level env-name tick for Builder (`ENVIRONMENT-06B`, merged); process watch shows program name only with live on-demand command inspection (`INSIDE`); run texts masked before storage with `[secret removed]` (`MASKING`, covering `.flow-inputs/<name>/<name>.md` from `KEYS-03C`); "Size" replaces "Appetite" on screen.
- **Handoffs:** H1-H4 and H6 delivered (H6 2026-12-24). Next: **H8** (`006` KEYS, CUSTOM, CONTEXT, ROUND).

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
617 of 844 plan rows done (68%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 014, 023, 024. In progress: 006, 008, 010, 011, 012 (Line B part), 015, 018.
