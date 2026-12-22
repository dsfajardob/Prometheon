# STATUS

Updated 2026-12-22. Live status of **Line A** (Line B: `docs/plan/LANE-B-STATUS.md` on `lane-b`). Read
`docs/plan/RULES.md` and `docs/plan/PARALLEL-PLAN.md` first. Board of both lines: `docs/plan/PROGRESS.md`.
History up to 2026-12-19: `docs/plan/STATUS-ARCHIVE-2026-12-19.md`. Keep this file under 6 KB.

## RESUME HERE (active Line A session, 2026-12-22)
Read `.worktrees/_orchestration/handover/_ORCHESTRATOR.md` and feature notes in `.worktrees/_orchestration/recheck/`.
- **First Steps 1–7 COMPLETE:**
  - Merged & ticked (gate PASS + review SHIP): `CONTEXT-02B` (`d6356021`), `CONTEXT-03` (`a71fd5d1`), `MASKING-01` (`9ee0543b`), `KEYS-03C` (`fd08cb01`), `ASSET-01` (`5ad6f192`), `CONTEXT-02` (`825e6d1d`), `ENVIRONMENT-06B` (`decb2312`), `ASSETPATH-03F` (`3a5809d3`), `ATTENTION-02B` (`fffa0223`), `KEYS-03B` (`0425128f`, `FTR-KEYS` 6/6 done), `CUSTOM-02B` (`1d980847`, includes Decision 3 `HumanReview` plain-run refusal).
  - Feature merges completed: `LIVE` into `feature/EPC-012-INSIDE` (`0e11c826`), `QUESTIONS` into `feature/EPC-011-ATTENTION` (`a5b31dcd`), `LIVE` into `feature/EPC-018-MASKING` (`e5d8e881`).
  - `COACH` (`COACH-01..05`): review fix (`0af8f38e`), 10-shot browser check (both themes, 0 console errors), and full `--rust` gate PASSED; merged into `epic/EPC-014-prompt-lab-plugin` (`97e9bc67`). `COACH-06`, `COACH-07` remain.
  - All 7 pre-build checks (`MIXED`, `NESTED`, `HANDOVER`, `TREE`, `ART`, `MEDIA`, `STUDIO`) finished and synced into `IMPLEMENTATION_PLAN.md` (+50 split rows -> 844 total plan rows).
- **Building now (Step 8):** `ENVIRONMENT-07` (finishes `FTR-ENVIRONMENT`), `ATTENTION-02C` (finishes `FTR-ATTENTION` for H4), and `ORCHESTRATOR-03C` (`FTR-ORCHESTRATOR` for H4).

## User directives active
1. **Two lines (2026-12-19):** Line A owns the core spine and reviews Line B before `dev`; Line B runs `docs/plan/LANE-B.md`.
2. **Quota (2026-12-16):** pause only at 90% of a 5-hour window or 95% weekly.
3. **Plugins (D-070):** open plugin format, optional, zero cost when off.
4. **Strict GET rule (2026-12-19):** a GET never changes state and never starts a process.
5. **Routing & CPU caps (`RULES.md`):** 16 shared cores; start nothing while 5-min load > 12; at most 3 building agents, 2 fast gates, 1 full gate; independent review on contracts, engine, storage, or security.
6. **Load-fix branch:** merge `fix/active-nodes-work-only` (`ba59cdfd`, `a4916dd4`) into every task worktree at open and every in-flight branch before its gate until both commits reach `dev`.

## Line A state & active user decisions
- **On `dev`:** EPC-007 (`a5c678f4`), EPC-008 (`ff6bede5`; H2, schema 35), EPC-012 `EVENTS` + `INSPECT` (`45c6b6da`; H3, **workspace schema 37**). Line B: M1 on `dev` (`a1bccaea`), B4 done on `lane-b` (`19a61b69`), B5 unblocked.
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
550 of 844 plan rows done (65%); per epic and feature in `docs/plan/PROGRESS.md`. Done epics: E00, 001, 002,
003, 004, 005, 007, 009, 023, 024. In progress: 006, 008, 010, 011, 012, 014, 015, 018.
