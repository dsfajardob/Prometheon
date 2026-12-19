# Roadmap — progress, what is missing, what can run in parallel

> **Superseded on 2026-12-19 for strategy and progress:** the work is split in two lines run by two
> harnesses, by feature, in [`PARALLEL-PLAN.md`](PARALLEL-PLAN.md). Progress on that day: 315 of
> 619 rows (51%); done epics E00, 001, 002, 003, 004, 005, 009, 023, 024. The dependency analysis
> below is kept for reference.

Updated 2026-12-18 (settings and plugins replan). High level only: epics, not tasks. Task rows live in `IMPLEMENTATION_PLAN.md` §6
(read through `scripts/orchestration/brief.py`); the live state is `STATUS.md`. Branches: all work is on
`dev`; `main` mirrors origin/main until a PR from `dev`.

Progress counts the plan's task rows merged on `dev`. "Missing" names the features still to build
(from the reconciled inventory, plan §3; *partial* means some of it already exists in the code).
"Needs" lists the unfinished epics its task rows depend on (plan §6 "Depends on", finished work left out; "light" or "1 task" means only one or two of its tasks wait).

## Progress and what is missing

| Epic | Tier | Progress | What is missing (high level) | Needs |
|---|---|---|---|---|
| E00 Foundation | — | **Done** (48/48) | — | — |
| EPC-001 Workers | T0 | **Done** (41/41) | — | — |
| EPC-002 Flow authoring | T0 | **Done** (28/28) | — | — |
| EPC-003 Project context | T0 | **Done** (20/20) | — | — |
| EPC-005 Worker runtime | T0 | **Done** (46/46) | — | — |
| EPC-004 Session control | T0 | **In progress** (38/47; 5 of 10 features complete) | Emergency stop on screen; concurrency limits on screen; last auto-decision task; starts from files and schedules (triggers); breakpoints wired into session runs. Follow-ups: resume a CLI's own conversation after a restart (today the step restarts with its saved work); emergency stop for Builder chat and limit-probe CLIs | — |
| EPC-007 Specification and planning | T1 | Not started (0/28) | Owner routing, checked specification, estimates; plans and waves, standard product team, appetite and size are partial | 009; 004 (triggers, 1 task) |
| EPC-008 Card completion | T1 | Not started (0/42) | Card work, integration checks, inline comments, isolated preview, test results, review advisers; board, diff review, QA loop and review decisions are partial | 007, 009; 004 (auto, limits) |
| EPC-009 Git delivery | T0 | Not started (0/26) | Target delivery, first usable version, commit identity, take back a delivery; workspace isolation and documents of record are partial | — |
| EPC-012 Run visibility | T1 | Not started (0/52) | Sub-agent tracing, round and project dashboards, activity calendar, session comparison; events, inspector, live activity, export, summary, timeline/replay and watch wall are partial | 008, 009; 004 (triggers, 1 task) |
| EPC-011 Human coordination | T1 | Not started (0/27) | Orchestrator, worker questions, global search; session conversation and Needs you are partial | 004, 008, 009, 012; 023 (1 task) |
| EPC-013 Consumption | T2 | Not started (0/20) | Cost accounting; drill-down, plan windows and run usage are partial | 012; 008, 004 (1 task each) |
| EPC-006 Custom and composite work | T1 | Not started (0/40) | Replay safety, change sets, team handovers, mixed flows, child sessions, expanded pipelines; data exchange, custom turns and repeating rounds are partial | 004, 007, 008, 009, 011, 012, 013 |
| EPC-018 Local trust and durability | T0 | Not started (0/27) | Run environment, single writer, backup and restore; disclaimer, process cleanup, request boundary, storage compatibility and retention are partial | 006, 009, 011, 012, 013 (1–2 tasks each) |
| EPC-016 Workspace navigation | T2 | Not started (0/22) | Language selection, contextual help; keyboard access, home/navigation and adaptive layout are partial | 011 (5 tasks), 018; 004, 006, 008, 012, 013, 023 (light) |
| EPC-015 Asset production | T1 | Not started (0/25) | Art direction, studio examples; asset collection, asset workers and media review are partial | 006, 008, 012; 004, 007, 009, 011 (light) |
| EPC-010 Knowledge plugin: Graph RAG and Brain | T1 | Not started (0/19) | Optional `knowledge` plugin: graph retrieval first, vector retrieval only with the user's own embedding model and vector DB (nothing hosted by Prometheon), the Brain (shared project memory with history and undo), what was retrieved and why; context files stay core | 024; 011 (1 task) |
| EPC-014 Prompt Lab plugin | T2 | Not started (0/15) | Optional `prompt-lab` plugin: versioned prompts, experiments of prompt variants (only on a click, bounded, cost shown first), side-by-side scoring, improvement agents that propose reviewable diffs, rollback; the run retrospective moves here | 024; 012 (1 task) |
| EPC-019 Distribution and assurance | T2 | Not started (0/8) | Local installation and model-free verification (both partial) | 018, 016, 013; 004, 007, 009, 012 (1 task each) |
| EPC-020 Runtime portability | T2 | Not started (0/5), proposed | Platform services (partial) | 018, 019; 011, 012 (1 task each) |
| EPC-021 Connected knowledge | T2 | Not started (0/3), proposed | Context inspection | 013, 012; 010 (context files only) |
| EPC-022 Assisted oversight | T2 | Not started (0/3), proposed | Breaker (monitored automation) | 007, 008, 019 (1 task each) |
| EPC-023 Settings and preferences | T1 | Not started (0/16) | One Settings screen: personal, the default CLI (Builder chat, new agents and sessions), appearance and notifications, confirmations, project overrides, export/import/reset; today's runtime settings move in | 004 |\n| EPC-024 Plugin platform | T1 | Not started (0/19) | Install from a folder or Git URL with a trust review, update, remove; on/off per app, project and agent with zero cost when off; plugin surfaces in the product drawn by the host; contributed agents, flows and templates; a check command and guide | — |
Totals: 5 of 23 epics done (E00, 001, 002, 003, 005); 221 of 627 planned tasks merged (35%), counting EPC-004's 38 of 47. EPC-017 Learning (the scripted demo) was dropped on 2026-12-18 (D-061).

## Dependency levels

Computed from the plan's task rows, counting only work not yet merged. An epic can start when every epic on an earlier level that it needs is merged; a "light" link holds back only one or two of its tasks, which can be scheduled last.

| Level | Epics | Hard needs | Light needs (1–2 tasks wait) |
|---|---|---|---|
| 0 — now | Finish **004**; **009** Git delivery; **023** Settings | — | — |
| 0 — now | **018** Local trust | — | 006, 009, 011, 012, 013 (1–2 tasks each, scheduled last) |
| 1 | **007** Spec and planning | 009 | 004 (triggers) |
| 1 | **024** Plugin platform | 023 (Settings shell) | — |
| 2 | **008** Card completion | 007, 009 | 004 (auto, limits) |
| 2 | **014** Prompt Lab plugin | 024 | 012 (events) |
| 3 | **012** Run visibility | 008, 009 | 004 (triggers) |
| 3 | **010** Knowledge plugin | 024 | 011 (orchestrator) |
| 4 | **011** Human coordination | 004, 008, 009, 012 | 023 |
| 4 | **013** Consumption | 012 | 004, 008 |
| 5 | **006** Custom and composite work | 008, 011, 012 | 004, 007, 009, 013 |
| 6 | **015** Asset production | 006, 008, 012 | 004, 007, 009, 011 |
| 6 | **021** Connected knowledge | 012, 013 | 010 (context files) |
| 5 | **016** Workspace navigation | 011, 018 | 004, 006, 008, 012, 013, 023 |
| 7 | **019** Distribution | 016, 018, 013 | 004, 007, 009, 012 |
| 8 | **020** Runtime portability; **022** Assisted oversight | 019 (+ 018 for 020) | 011, 012 / 007, 008 |

The critical path is the core spine: 009 → 007 → 008 → 012 → 011 → 016 → 019 → 020/022, with 006 and 015 beside 016. Settings and the plugins (023 → 024 → 014/010, 69 tasks) are off it.

## Suggested strategy: two lanes, a third while quota allows

- **Lane 1, core spine** (daemon-heavy, one epic at a time, never skipped): 009 → 007 → 008 → 012 → 011 → 006 → 015, then 019, and 020 with 022.
- **Lane 2, settings and plugins** (own folders: `plugins/`, the Library code, Settings): 023 → 024 → 014 → 010. A light link is scheduled as that epic's last task, so the lane never waits on lane 1. By the time 010 reaches its one orchestrator task, lane 1 has usually merged 011.
- **Lane 3, fill-in** (only while quota allows): finish EPC-004's 9 tasks now (007 needs its triggers and 008 its auto and limit tasks, so it must be done before lane 1 reaches 008); then 018 Local trust, keeping its few linked tasks for the end; later 013 as soon as 012 is merged, 021 after 013, and 016 once 011 and 018 are in.

| Phase | Lane 1 (spine) | Lane 2 (settings, plugins) | Lane 3 (fill-in) | Tasks |
|---|---|---|---|---|
| 1 | 009 Git delivery (26) | 023 Settings (16) | Finish 004 (9) | 51 |
| 2 | 007 Spec and planning (28) | 024 Plugin platform (19) | 018 Local trust (27, linked tasks later) | 74 |
| 3 | 008 Card completion (42) | 014 Prompt Lab (15) | — | 57 |
| 4 | 012 Run visibility (52) | 010 Knowledge (19) | — | 71 |
| 5 | 011 Human coordination (27) | — | 013 Consumption (20) | 47 |
| 6 | 006 Custom and composite (40) | 016 Workspace navigation (22) | 021 (3); 018's linked tasks | 65 |
| 7 | 015 Asset production (25) | — | — | 25 |
| 8 | 019 Distribution (8) | 020 (5), 022 (3) | — | 16 |

Why this order:
- **Two daemon-heavy epics never run at once.** The spine owns the session driver and run coordinator, so the lanes rarely conflict at merge.
- **Quota stays near two lanes.** Three run in phases 1, 2, 5 and 6; lane 3 is the first to pause when quota runs low, then lane 2.
- **Settings ships first,** so the default CLI and today's scattered settings are fixed early and every later screen adds its section to one place.
- **Plugins stay optional.** They finish by phase 4 without delaying the core product; if quota is short, lane 2 is the one to pause.

Limits:
- **Quota:** two or three epics at once is the practical ceiling.
- **Before each epic starts:** check it against its sources (RULES.md). Some features the inventory lists as *partial* may already be close to done.
