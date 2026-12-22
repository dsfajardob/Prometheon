# STATUS

Updated 2026-12-22. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History up to 2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

## RESUME HERE (active Line A session, 2026-12-22)
Read `.worktrees/_orchestration/handover/_ORCHESTRATOR.md` and feature notes in `.worktrees/_orchestration/recheck/`.
- **Features Completed & Merged:**
  - **`FTR-ENVIRONMENT` (`10/10`):** Merged onto `dev` (`e7397636`, **workspace schema 38**; whole-feature security & `DESIGN.md` review `SHIP` + full `--rust` gate PASS). `fix/active-nodes-work-only` retired (both commits on `dev`).
  - **`FTR-COACH` (`01..05` + `06`):** `01..05` on `epic/EPC-014-prompt-lab-plugin` (`97e9bc67`, 10-shot browser check + full gate PASS); `COACH-06` merged (`6fb03a2b`). Only `COACH-07` remains (awaits H4 `holds_tool_limits`).
  - **`FTR-ATTENTION` (`8/8`):** Whole-feature reviews `SHIP`, 6-shot browser check (0 console errors), and full `--rust` gate PASSED; merged into `epic/EPC-011-human-coordination`.
  - **`FTR-KEYS` (`6/6`), `FTR-CUSTOM` (`7/7`) & `FTR-CONTEXT` (`8/8`):** All 21 rows across the first 3 `EPC-006` features passed whole-feature reviews `SHIP`, 4-PNG browser checks (0 console errors), and full workspace `--rust` gates, and are merged into `epic/EPC-006-custom-and-composite-work` (`9a4b943b`).
  - **`FTR-ORCHESTRATOR` (`12/12` + User Decisions 1 & 2):** Passed both whole-feature reviews `SHIP`, 4-PNG isolated browser check (0 console errors), and full workspace `--rust` gate (`1316/1316` Vitest + all workspace Rust tests), and is merged into `epic/EPC-011-human-coordination` (`5d63050f`, joining `CHAT` `6/6` + `ATTENTION` `8/8`).
  - **Other merged tasks:** `MASKING-01..06` (`37b5ec08`), `QUESTIONS-01..04, 04B, 06, 06B, 07, 07B, 08` (`12/13` merged at `d3daf752`), `INSIDE-06D` (`1edbbada`, `17/25` `INSIDE` merged — all CLI parsers, live sub-agent fold, token reconciler, and watched-process persistence done!), `ASSET-01` (`5ad6f192`), `ASSETPATH-03F` (`3a5809d3`).
- **Stopped cleanly at 98% Gemini weekly quota (`2%` remaining, 2026-12-22 16:18 -05:00):** `QUESTIONS-05` (`13/13` of `FTR-QUESTIONS`) is **BUILT & FAST-GATED (`exit 0`)** at `1ee275db` in `.worktrees/QUESTIONS-05` (see `.worktrees/_orchestration/handover/QUESTIONS-05.md`). Next on resume: independent review of `1ee275db` -> merge & tick `QUESTIONS-05` (`576/844`) -> `QUESTIONS-GATE` + **Handoff H4** (`EPC-011` onto `dev`, schema 41) -> `COACH-07` (`EPC-014` onto `dev`, schema 42).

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
- **Handoffs:** H1, H2, H3 delivered. Next: **H4** (`011 ORCHESTRATOR`, `ATTENTION`), **H6** (`012 INSIDE`), **H8** (`006 ROUND`).

## Waiting on the user
1. Merge `dev` into `main` when ready (nothing is pushed).

## Small Line A backlog (not in plan rows)
- `projects_routes` `evict()` pool close race on workspace removal; conflict-fix card owner resolution before `bring_target_in`; workspace past-invocations route for lab picker; Claude per-block repeated usage & Codex resumed cumulative token baseline (`INSIDE-03`); join dual open-session WebSockets (`LIVE-06`); live activity on standalone workbench runs; Emergency Stop window race; `delete_session` cleanup of events/checkpoints/runs/logs (pair with `CHANGES-04B`); untaken CAS sweep.

## Known flaky tests (rerun once; second failure is real)
`steps_progress_in_order_and_prerequisites_hold`, `turn_transitions_integration::a_stopped_daemons…`,
`provider_detect::timeout_guard_aborts_hanging_probe…`, `cards_board_integration::card_text_routes_refuse_secrets…`,
`card_review_integration::a_verdict_of_the_gated_step…`, `card_progress_integration::the_read_shows_the_cards_at_work…`,
`lab_routes_integration::plugin_off_during_limit_hold_stops_the_lab_cleanly`, `prompt_lab::store::tests::a_failed_save_keeps…`.

## Tracker
575 of 844 plan rows done (68%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 023, 024. In progress: 006, 008, 010, 011, 012, 014, 015, 018.
