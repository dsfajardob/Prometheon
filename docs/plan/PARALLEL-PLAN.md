# Parallel plan: two lines of work to finish Prometheon

Written 2026-12-19 by the Line A orchestrator, on the user's directive of that day. It supersedes
the lane strategy of `docs/plan/ROADMAP.md` and the "Who implements" section of `RULES.md`.

**The directive:**
- Two lines of work run at the same time, each by a different coding harness.
- **Line A** is Claude Code. Fable orchestrates and validates; Opus sub-agents implement and review. Line A takes the heaviest and most coupled work, and owns final quality.
- **Line B** is a second harness, intended to be Antigravity. Its strongest model orchestrates and validates; Neon-class models (and Opus where the harness offers it) implement.
- Line A reviews Line B's work before it reaches `dev`.
- Quality is not traded for speed. A second agent working alongside Line A is non-negotiable.

Line B's operating manual is [`LANE-B.md`](LANE-B.md), its live status [`LANE-B-STATUS.md`](LANE-B-STATUS.md). Line A's live status stays in `STATUS.md`.

---

> **Live progress of both lines: [`PROGRESS.md`](PROGRESS.md).**

## 1. Where the product stands (2026-12-19)

- **Done, 315 of 619 task rows (51%).**
  - Epics done and on `dev`: E00, EPC-001, 002, 003, 004, 005, 009, 023 and 024.
  - EPC-007 Specification and planning: CHECKED, PLAN, OWNER done; ESTIMATE in progress (01, 05 merged; 02 in review).
  - EPC-014 Prompt Lab: LAB, LABSCORE and PROMPTVER built. LABSCORE and PROMPTVER are closing their review fixes, and then the epic merges into `dev`.
  - EPC-018 Local trust: STORE, SECURITY, LOCK and CONSENT are on `dev`.
- **Open, about 300 task rows** in 15 epics: 006, 007 (rest), 008, 010, 011, 012, 013, 014 (COACH), 015, 016, 018 (rest), 019, 020, 021 and 022.

The plan's task rows (`IMPLEMENTATION_PLAN.md` §6, read through `scripts/orchestration/brief.py`) stay the unit of work. This plan only says who builds which feature, in which order, and how the two lines meet.

## 2. Why the split is by feature, not by epic

The open-work dependency graph (computed from the plan rows on 2026-12-19) runs through one spine:

```
007 TEAM ─▶ 008 Card completion ─▶ 012 EVENTS ─▶ 011 ─▶ 006 ─▶ 015
                                          └──────▶ 012 read side, 013, 014 COACH, 016, 019, 020, 021, 022
```

- Almost every open epic waits on 008 and then on 012's event pipeline.
- Two lines that each took whole epics would leave the second one idle for most of the time.
- So the split is by **feature**. Line A keeps every feature whose substance lives in the engine, the session driver, Git, the run manager or the CLI layer. Line B takes the features whose substance lives in modules of their own, reaching shared core files only through small additive hooks.
- Handoffs go both ways and are planned (§5).

## 3. The two lines

### Line A: Claude Code (Fable orchestrates and validates; Opus implements and reviews). The core spine, about 170 rows.

| Order | Epic | Features | Rows | Notes |
|---|---|---|---|---|
| A1 | EPC-007 | ESTIMATE (02-04), SIZE, TEAM | 13 | ESTIMATE-02 in review |
| A2 | EPC-008 | BOARD, WORK, QA, DIFF, REVIEW, COMMENT, ADVICE, INTEGRATION | 35 | INTEGRATION after TEAM. Hands COMMENT and INTEGRATION to B (H2) |
| A3 | EPC-012 | EVENTS, INSPECT, LIVE | 15 | The event pipeline, invocation inspection, live activity (run manager, CLI parsers). Hands to B (H3) |
| A4 | EPC-011 | CHAT, ORCHESTRATOR, QUESTIONS, ATTENTION | 22 | Hands ORCHESTRATOR to B (H4) |
| A5 | EPC-012 | INSIDE (sub-agent tracing) | 8 | After B's EXPORT and SUMMARY (H5). Hands to B (H6) |
| A6 | EPC-018 | ENVIRONMENT | 5 | Run environment in the harness classes, beside INSIDE |
| A7 | EPC-014 | COACH | 5 | Improvement agents; Line A built the lab |
| A8 | EPC-006 | KEYS, CUSTOM, CONTEXT, CHANGES, MIXED, HANDOVER, NESTED, ROUND, TREE | 40 | NESTED after B's USAGE; ROUND after B's PINS and PRICING (H7) |
| A9 | EPC-015 | ASSET, ASSETPATH, ART, MEDIA, STUDIO | 25 | Uses B's EXPORT, SUMMARY and COMPARE |

Line A also does what only it can do:
- reviews and merges every Line B delivery (§6);
- closes every epic with an audit when both lines' features are on `dev`;
- owns `AGENTS.md`, `DESIGN.md`, `RULES.md`, `STATUS.md` and the shared contracts' conventions;
- answers Line B's questions;
- keeps its own backlog: the Emergency Stop window gap and the commit-identity fallback (both waiting on the user), `projects_routes` evict closing an in-use pool, the fix card's owner before `bring_target_in`, and the routing and ownership follow-ups in `STATUS.md`.

### Line B: second harness (strongest model orchestrates and validates; Neon or Opus implements). Own-module features, about 145 rows.

| Order | Epic | Features | Rows | Starts when |
|---|---|---|---|---|
| B0 | — | Lane setup, stabilization and backlog (`LANE-B.md` §6) | ~10 | Now |
| B1 | EPC-010 | Knowledge plugin: GRAPHSEARCH, EMBED, STATE, NOTES, KNOWUI | 16 | Now (plugin folders, all its own) |
| B2 | EPC-018 | ORPHANS, BACKUP | 7 | Now |
| B3 | EPC-012 | PINS | 4 | Now |
| B4 | EPC-008 | PREVIEW, RESULTS | 7 | A's COMMENT and INTEGRATION are on `dev` (H2) |
| B5 | EPC-012 | EXPORT → TIMELINE → SUMMARY, then PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | A's EVENTS and INSPECT are on `dev` (H3); WALL after LIVE. EXPORT and SUMMARY first: Line A waits for them (H5) |
| B6 | EPC-011 | SEARCH | 5 | A's ORCHESTRATOR and ATTENTION are on `dev` (H4) |
| B7 | EPC-010 | FILES | 3 | A's ORCHESTRATOR is on `dev` (H4) |
| B8 | EPC-013 | USAGE → PRICING → METER → CONSUMPTION | 20 | A's INSIDE is on `dev` (H6). USAGE and PRICING first: Line A waits for them (H7) |
| B9 | EPC-016 | SHELL, HOME, ACCESS, HELP | 14 | A4 done; B8's METER and B2's BACKUP in |
| B10 | EPC-018 | RETENTION | 7 | A's ROUND (006) is on `dev` (H8) |
| B11 | EPC-021 | SEEN | 3 | B7, B8 done |
| B12 | EPC-016 | LANGUAGE | 8 | All of A8 (006) is on `dev`: it touches every string, so it comes after the screens exist (H9) |
| B13 | EPC-019 | INSTALL, QUALITY | 8 | B12 done |
| B14 | EPC-020 | PLATFORM | 5 | B13's INSTALL done |
| B15 | EPC-022 | BREAKER | 3 | B13's QUALITY done |

**Why this split:**
- Line A is heavier in rows (about 170 against 145) and much heavier in risk: the card lifecycle, the event pipeline, the session engine, nested sessions, Git and the CLI layer.
- Line B gets independent verification work too: e2e acceptance (019 QUALITY) is written by a different harness than the code it checks.

## 4. Who may edit what

Every feature still edits only the files its plan row names, plus their tests.

| Area | Owner | The other line may |
|---|---|---|
| `crates/flow-engine/src/session_engine/**`, `crates/flow-daemon/src/session_driver.rs`, `run_manager.rs`, `card_worker.rs`, `integration_worker.rs`, card, board, diff and review modules, `workspace_stores.rs`, `definition_history.rs`, `crates/flow-git-cas/**`, `crates/flow-harnesses/src/{classes/,runner.rs,parser.rs,codex_session.rs,platform.rs}` | Line A | Make only the **additive hook edits** its row names: a call, an optional field or a new arm. Each one is listed in the delivery note, for Line A's review |
| New modules a Line B feature creates (`backup*.rs`, `orphan_reaper.rs`, `dashboard_*`, `timeline*.rs`, `session_summary*`, `session_compare*`, `session_export*`, `usage_*`, `pricing*`, `plan_meter*`, `retention*`, `preview_*`, `test_results*`, `context_files*`, `prompt_parts*`, `diagnostics*`, `plugins/knowledge/**`, `packages/canvas/src/{dashboard,plans,plugins/knowledge}/**`, the pages those rows create) | Line B | Read; Line A reviews them at delivery |
| Shared lists: `crates/flow-contracts/src/lib.rs`, `export.rs`, `crates/flow-engine/src/lib.rs`, `crates/flow-daemon/src/lib.rs`, `routes.rs` (`build_router` merges), `db.rs` (the migration list and `WORKSPACE_SCHEMA_VERSION`), `packages/domain/src/index.ts`, `navigationStore.ts`, `AppSidebar.tsx`, `pluginUiRegistry.ts` | Both, **append only** | Add lines; never reorder or reformat others' lines. A conflict keeps both sides |
| Generated files: `packages/contracts/src/bindings.ts`, `packages/domain/src/generatedDefinitions.ts`, `tests/fixtures/compiled-flows/` | Nobody by hand | After any merge, regenerate (`export-types`, `node scripts/sync-definitions.mjs`, `node scripts/export-compiled-flows.mjs`) and commit the result |
| Shared contract files (`sessions_turns.rs`, `session_runtime.rs`, `projects_agents.rs`, `usage.rs`, `storage.rs`, `catalog.rs`, `traits.rs`) | Both | Only additive changes: new types, `Option` fields with `#[serde(default, skip_serializing_if = …)]`, and trait methods with a default. Changing an existing field or method is a Line A decision |
| Files over about 800 lines | Line A decides the split | Line B asks (§7) and never splits a shared file itself |
| `AGENTS.md`, `DESIGN.md`, `docs/plan/RULES.md`, `docs/plan/PARALLEL-PLAN.md`, `STATUS.md` | Line A | Never edits them; asks |
| `docs/plan/LANE-B-STATUS.md`, `docs/plan/lane-b/**` | Line B | Line A only reads them |

**Workspace schema version.**
- Every migration is idempotent, as the existing ones are (`CREATE … IF NOT EXISTS`, `ADD COLUMN` guarded by `pragma_table_info`), named `epcNNN_<what>.sql`.
- Whichever line merges second sets `WORKSPACE_SCHEMA_VERSION` above the other's and keeps both migrations.

## 5. Handoffs (H1-H9)

A handoff is a feature that one line must merge into `dev` before the other line can start the features that depend on it. These are the first things each line finishes in its phase.

| Id | From → to | What | Unblocks |
|---|---|---|---|
| H1 | A → B | `dev` with the EPC-014 epic (LAB, LABSCORE, PROMPTVER) | B's lane starts from it; B0 backlog items on the lab |
| H2 | A → B | 008 COMMENT and INTEGRATION on `dev` | B4 PREVIEW, RESULTS |
| H3 | A → B | 012 EVENTS and INSPECT on `dev`; LIVE later | B5 (WALL after LIVE) |
| H4 | A → B | 011 ORCHESTRATOR and ATTENTION on `dev` | B6 SEARCH, B7 FILES, B9 |
| H5 | B → A | 012 EXPORT and SUMMARY on `dev` | A5 INSIDE, A8 HANDOVER and TREE, A9 |
| H6 | A → B | 012 INSIDE on `dev` | B8 (USAGE) |
| H7 | B → A | 012 PINS, 013 USAGE and PRICING on `dev` | A8 NESTED, ROUND |
| H8 | A → B | 006 ROUND on `dev` (and 011 SEARCH from B6) | B10 RETENTION |
| H9 | A → B | all of 006 on `dev` | B12 LANGUAGE |

**How a handoff happens:**
- **A → B.** Line A merges the feature into its epic (full gate, Opus feature review), then merges the epic into `dev` (full gate on `dev`), and records the handoff in `STATUS.md` under "Handoffs to Line B". Line B merges `dev` into `lane-b` at the start of its next feature.
- **B → A.** Line B finishes the feature on `lane-b` (§6) and lists it under "Ready for Line A review" in `LANE-B-STATUS.md`. Line A reviews it at its next checkpoint, with priority over its own next task, and merges it into `dev`.

## 6. Quality: how each line works and how they meet

**Both lines use the same rules:**
- `RULES.md`'s hard constraints, `AGENTS.md`, `DESIGN.md`;
- the brief from `brief.py`;
- the size budget and file list checked by `gate.sh --fast --task`;
- at most 2 runs per task (the first and one fix), after which the orchestrator does it;
- contracts first;
- per-task review for engine, storage, security, contracts and plugin tasks;
- a full gate (`gate.sh <wt> --rust`) and a feature review per feature;
- fake CLIs only.

**Line B's branches:**
- `lane-b` is Line B's trunk, cut from `dev`. It merges `dev` in at the start of every Line B feature, and whenever a handoff it needs lands.
- Features: `feature/EPC-0xx-<FEATURE>`, cut from `lane-b`. Tasks: `task/<id>`, cut from the feature, each in `.worktrees/<id>`.
- A feature merges into `lane-b` after:
  - its tasks pass the fast gate;
  - its full gate exits 0;
  - Line B's orchestrator model reviews it in a fresh context, with its findings and their fixes written to `docs/plan/lane-b/reviews/<FEATURE>.md`.
- Line B never merges into `dev` or `main` and never pushes.

**Line A's review of Line B.** The user asked for Line A to review Line B "at the end of that implementation, in another session". Line B's features are needed by Line A at H5 and H7, so that review happens at **six checkpoints**. Each one is a Line A session that:
1. reads `LANE-B-STATUS.md` and the review notes;
2. reviews `git diff dev...lane-b@<commit>`: the eight hard constraints, the storage boundary, the hook edits in Line A's files, DESIGN.md, the tests, and that every acceptance item of every row holds;
3. sends findings back to Line B in `docs/plan/LANE-ANSWERS.md` on `dev`, or fixes them itself when each is under 25 lines;
4. runs the full gate on the merged result, and merges `lane-b@<commit>` into `dev`.

| Checkpoint | After Line B finished | Why then |
|---|---|---|
| M1 | B0-B3 | First look at Line B's quality before it grows |
| M2 | B4, B5's EXPORT and SUMMARY | H5: Line A needs them |
| M3 | The rest of B5, B6, B7 | Closes 012's read side and 011 SEARCH |
| M4 | B8's USAGE and PRICING, then the rest of B8 | H7: Line A needs them |
| M5 | B9-B11 | Closes 016 (except LANGUAGE), 018, 021 |
| M6 (final) | B12-B15 | The end of Line B: final review of the whole line |

At a checkpoint Line B keeps working on its next feature. Only a FIX finding pauses it, on the feature concerned.

## 7. How the lines talk

- **Line B → Line A:** `LANE-B-STATUS.md`, sections "Ready for Line A review" and "Questions for Line A", committed on `lane-b`. Line A reads it with `git show lane-b:docs/plan/LANE-B-STATUS.md`. A question names the task, the file and the decision needed, and the work that waits on it. Line B moves to another task meanwhile, and never guesses on a Line A decision.
- **Line A → Line B:** `docs/plan/LANE-ANSWERS.md` on `dev` (answers, rulings, review findings), and "Handoffs to Line B" in `STATUS.md`. Line B reads both at every `dev` sync.
- **The user** starts each line's sessions, and starts a Line A checkpoint session when Line B reports one ready.

## 8. Sharing one machine

- Each line runs **at most 3 sub-agents at once**, reviewers included, and **at most one full gate at a time**. Line B runs its gates under `nice -n 10`, so Line A's gates (the critical path) keep their speed.
- Never `git stash` (shared across all worktrees). Never `git checkout` in the main checkout `/Users/davsatu313/Documents/Prometheon`: that is Line A's `dev`. Line B works in `.worktrees/LANE-B` (on `lane-b`) and in its task worktrees.
- Build output goes to `target/wt-<worktree>`. Each line deletes the build folder of a worktree it removes.
- Screenshots: Line A uses `scripts/orchestration/capture.sh` on its default ports 3917 / 5917 / 9317. Line B sets `CAPTURE_PORTS="3927 5927 9327"`. Nobody uses the user's instance (ports 3000 and 5173, `/tmp/prometheon-data`).
- Known flaky tests, rerun once and named in the report:
  - `triggers_integration::queued_launches_survive_a_restart…` (root cause fixed on `dev` by POOL-01; branches cut before it still show it);
  - `steps_progress_in_order_and_prerequisites_hold`;
  - `turn_transitions_integration::a_stopped_daemons_running_checkpoint…`;
  - `provider_detect::timeout_guard_aborts_hanging_probe…`.

  A second failure is a real failure.

## 9. Schedule

The phases overlap; each line moves on as soon as its next feature's handoffs are in.

| Phase | Line A | Line B | Meet at |
|---|---|---|---|
| P1 | A1 (007), A2 (008) up to REVIEW | B0, B1 (010), B2, B3 | M1 |
| P2 | A2 (COMMENT, ADVICE, INTEGRATION), A3 (EVENTS, INSPECT, LIVE) | B4, then B5 from EXPORT | H2, H3, M2 (H5) |
| P3 | A4 (011), A5 (INSIDE), A6, A7 | B5's rest, B6, B7, B8 | H4, H6, M3, M4 (H7) |
| P4 | A8 (006) | B9, B10, B11 | H8, M5 |
| P5 | A9 (015) | B12, B13, B14, B15 | H9, M6 |
| End | Epic audits for 006, 008, 010-016, 018-022; full gate on `dev`; the verification gate of AGENTS.md §8 | — | `dev` → `main` when the user asks |

## 10. Risks and their answers

| Risk | Answer |
|---|---|
| Line B's quality drifts | Same gates and briefs; its own feature reviews written down; Line A checkpoints M1-M6; Line A's final audit of each epic |
| Merge conflicts in shared files | Append-only lists, regenerated bindings, a named owner for every core file, additive hooks only, frequent `dev` syncs into `lane-b` |
| One line waits on the other | Handoff features come first in their phase; while it waits, Line B takes the next feature that is free, or its B0 backlog |
| Both lines' gates load the machine, so tests flake | At most one full gate per line; `nice` for Line B; the flaky list with one rerun |
| A Line B question blocks it | Questions name the work waiting; Line B moves to free work; Line A answers at its next step |
| A row's acceptance contradicts a ruling (seen with prices in ESTIMATE-05) | The brief's binding notes win; Line B records the ruling it applied, and Line A confirms it at the checkpoint |
