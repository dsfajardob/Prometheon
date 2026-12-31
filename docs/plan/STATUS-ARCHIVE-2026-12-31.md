# STATUS archive (2026-12-31)

Text moved verbatim out of `STATUS.md` on 2026-12-31, after the overnight UIFIX run; all of it was done by then.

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
- **Then:** Line B's feature reviews (LANGUAGE, INSTALL 04-05, QUALITY) and dev merges; close-out audits 013, 016, 018-022;
  full gate on dev + the AGENTS.md section 8 five-part check for the user; **Line C** (`docs/plan/AUDIT-DECISIONS.md`).

## Line A state & active user decisions (history lines)
- **On `dev`:** EPC-007 (`a5c678f4`), EPC-008 (`ff6bede5`; H2, schema 35), EPC-012 `EVENTS` + `INSPECT` (`45c6b6da`; H3, schema 37), EPC-018 `ENVIRONMENT` (`e7397636`, **workspace schema 38**). Line B: M1 on `dev` (`a1bccaea`), B4 done on `lane-b` (`19a61b69`), B5 unblocked.
- **Handoffs:** H1-H4 and H6 delivered (H6 2026-12-24). H8 delivered 2026-12-24. H9 delivered 2026-12-26.
