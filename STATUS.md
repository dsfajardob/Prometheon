# STATUS

Updated 2026-12-27. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History up to 2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

## RESUME HERE (active Line A session, 2026-12-27, Opus builds, Fable reviews)
- **All 844 plan rows are done** (Lines A and B on dev).
- **On dev:** epics 006, 015, PRICING, METER, CONSUMPTION, SEEN, the audit's risky follow-ups, and **018 + 016** (`6b8f408d`;
  reviews `docs/plan/EPC-016-REVIEW.md`, `docs/plan/EPC-018-REVIEW.md`).
- **Epic 022 BREAKER:** on dev (see the merge after `6b8f408d`); reviews `docs/plan/EPC-022-REVIEW.md`.
- **Epic 020 PLATFORM:** on dev (`f4fc802b`) with INSTALL-01..04 and its fix round; reviews `docs/plan/EPC-020-REVIEW.md`, `docs/plan/lane-b/reviews/INSTALL-*.md`.
- **Explicit delete of a project's records** (user decision B3): on dev (`9762e22a`), `docs/plan/FIX-018-RECORDS-REVIEW.md`.
- **Epic 019 INSTALL + QUALITY:** on dev (`a8603ee4`, Line B's full gate on the dev merge green at `4c16f4c0`).
- **LANGUAGE-01..08:** on dev (`5ab09905`; review PASS + delta check PASS, `docs/plan/lane-b/reviews/LANGUAGE.md`).
- **Workspace moved (2026-12-27):** the core is now `Documents/Prometheon/prometheon/`; siblings `../plugins/{knowledge,prompt-lab}`, `../languages/es`, `../themes/` (own repos, initial import from `09f7d58d`), `../theme-proposals/` (the user's 6 designs). Git cleanup done (only dev, main, task/LINEC-CONTRACTS).
- **TOP PRIORITY (user, 2026-12-27): build ALL themes ASAP, UI perfect**, then finish Line C. Seven themes: bored (today's look, an ordinary pack), ink, ink_2, faceplate, bitfire, galley, kiln (tentative default). Spec `docs/plan/LINE-C-THEMES.md`; build plan from the theme-proposals gap analysis → `docs/plan/LINE-C-THEMES-BUILD.md`. Many agents allowed (watch CPU), Antigravity allowed.
- **EPC-025 themes build (started 2026-12-27 17:35):** plan `docs/plan/LINE-C-THEMES-BUILD.md`; rules `docs/plan/themes/TASK-RULES.md`; rulings and gaps `docs/plan/themes/GAPS.md`; reviews `docs/plan/themes/reviews/`. Tasks branch from `epic/EPC-025-themes` (features kept only as merge staging); merge task→epic after a Fable review. **On the epic:** NAV-01, ENGINE-01, TOKENS-01, PARTS-08, ALTS-01, CONTRACT-01 (+ dev with the Line C split contracts). **In flight:** GRAPH-01 (passed, hardening), KIT-01 (fix round), ENGINE-04, CONTRACT-02, CONTRACT-03 (contract v1.1), PARTS-01, BASE-01, KIT-05.
- **Split contracts:** `task/LINEC-CONTRACTS` 1f18318a (full gate green), independent review running → `docs/plan/LINEC-CONTRACTS-REVIEW.md`; then land. Six user questions in its report wait for the user (defaults chosen meanwhile).
- **Line C step 1 started (user, 2026-12-27):** split core / plugins / languages, community-first: `docs/plan/LINE-C-SPLIT.md` (D-091..D-094). Contracts in `.worktrees/LINEC-CONTRACTS`. Other Line C items wait for the user.
- **Schema on dev:** workspace step 66 (Line B follow-up batch, `415471aa`), app step 3 (DAEMON_SCHEMA_VERSION 3). Next free: workspace 67, app 4.
- **Gate (2026-12-27):** quick gates test only what the diff touches, retry a failed target once, clear the vitest cache in
  worktrees; the whole suite runs in the full gate (`docs/plan/RULES.md`, testing strategy). Make every worktree with
  `wt-new.sh` (for a plain `git worktree add`, run `wt-new.sh <slug> x x` after).
- **Then:** Line B's feature reviews (LANGUAGE, INSTALL 04-05, QUALITY) and dev merges; close-out audits 013, 016, 018-022;
  full gate on dev + the AGENTS.md section 8 five-part check for the user; **Line C** (`docs/plan/AUDIT-DECISIONS.md`).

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
844 of 844 plan rows done (100%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 014, 023, 024. In progress: 006, 008, 010, 011, 012 (Line B part), 015, 018.
