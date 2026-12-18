# Roadmap — progress, what is missing, what can run in parallel

Updated 2026-12-18. High level only: epics, not tasks. Task rows live in `IMPLEMENTATION_PLAN.md` §6
(read through `scripts/orchestration/brief.py`); the live state is `STATUS.md`. Branches: all work is on
`dev`; `main` mirrors origin/main until a PR from `dev`.

Progress counts the plan's task rows merged on `dev`. "Missing" names the features still to build
(from the reconciled inventory, plan §3; *partial* means some of it already exists in the code).
"Needs" lists the epics whose features it depends on (`product-decomposition/dependencies.jsonl`).

## Progress and what is missing

| Epic | Tier | Progress | What is missing (high level) | Needs |
|---|---|---|---|---|
| E00 Foundation | — | **Done** (48/48) | — | — |
| EPC-001 Workers | T0 | **Done** (41/41) | — | — |
| EPC-002 Flow authoring | T0 | **Done** (28/28) | — | — |
| EPC-003 Project context | T0 | **Done** (20/20) | — | — |
| EPC-005 Worker runtime | T0 | **Done** (46/46) | — | — |
| EPC-004 Session control | T0 | **In progress** (38/47; 5 of 10 features complete) | Emergency stop on screen; concurrency limits on screen; last auto-decision task; starts from files and schedules (triggers); breakpoints wired into session runs. Follow-ups: resume a CLI's own conversation after a restart (today the step restarts with its saved work); emergency stop for Builder chat and limit-probe CLIs | 002, 003, 005, 008, 012, 018 (light) |
| EPC-007 Specification and planning | T1 | Not started (0/28) | Owner routing, checked specification, estimates; plans and waves, standard product team, appetite and size are partial | 002, 004, 005, 013 |
| EPC-008 Card completion | T1 | Not started (0/42) | Card work, integration checks, inline comments, isolated preview, test results, review advisers; board, diff review, QA loop and review decisions are partial | 003, 004, 005, 007, 009 |
| EPC-009 Git delivery | T0 | Not started (0/26) | Target delivery, first usable version, commit identity, take back a delivery; workspace isolation and documents of record are partial | 003, 008 |
| EPC-012 Run visibility | T1 | Not started (0/52) | Sub-agent tracing, round and project dashboards, activity calendar, session comparison; events, inspector, live activity, export, summary, timeline/replay and watch wall are partial | 003, 004, 005, 006 |
| EPC-011 Human coordination | T1 | Not started (0/27) | Orchestrator, worker questions, global search; session conversation and Needs you are partial | 003, 004, 005 |
| EPC-013 Consumption | T2 | Not started (0/20) | Cost accounting; drill-down, plan windows and run usage are partial | 005 |
| EPC-006 Custom and composite work | T1 | Not started (0/40) | Replay safety, change sets, team handovers, mixed flows, child sessions, expanded pipelines; data exchange, custom turns and repeating rounds are partial | 001–005, 008, 010 |
| EPC-018 Local trust and durability | T0 | Not started (0/27) | Run environment, single writer, backup and restore; disclaimer, process cleanup, request boundary, storage compatibility and retention are partial | 004 |
| EPC-016 Workspace navigation | T2 | Not started (0/22) | Language selection, contextual help; keyboard access, home/navigation and adaptive layout are partial | 003 |
| EPC-015 Asset production | T1 | Not started (0/25) | Art direction, studio examples; asset collection, asset workers and media review are partial | 001, 003, 006, 008, 009 |
| EPC-010 Retrieval and project memory | T1 | Not started (0/8) | Context files, brain state | 003, 004 (light), 005 |
| EPC-014 Team improvement | T3 | Not started (0/10) | Prompt lab, improvement review of past runs | 001, 012 |
| EPC-017 Learning | T3 | Not started (0/5) | Scripted demo: a disposable demo project that replays a config-defined story through real worktrees, cards, reviews and delivery with no CLI or model (zero quota) | 002; its story also needs features from 004, 006, 007, 008, 009, 011, 012, 013 |
| EPC-019 Distribution and assurance | T2 | Not started (0/8) | Local installation and model-free verification (both partial) | 018 |
| EPC-020 Runtime portability | T2 | Not started (0/5), proposed | Platform services (partial) | 005, 009, 019 |
| EPC-021 Connected knowledge | T2 | Not started (0/3), proposed | Context inspection | 001, 003, 008, 010, 015 |
| EPC-022 Assisted oversight | T2 | Not started (0/3), proposed | Breaker (monitored automation) | 004, 005, 008, 011, 020, 021 |

Totals: 5 of 23 epics done (E00, 001, 002, 003, 005); 221 of 581 planned task rows merged (38%), counting EPC-004's 38 of 47.

## What can run in parallel

Waves follow the dependencies above; epics in the same wave do not depend on each other. Start a wave
when the epics it needs are merged on `dev`.

| Wave | Epics, in parallel | Can start | Why this grouping |
|---|---|---|---|
| A — now | Finish **EPC-004**; **013** Consumption; **016** Workspace navigation; **010** Retrieval and memory | Now | Each needs only finished epics (010 has one light link to 004). |
| B | **018** Local trust; **011** Human coordination; **007** Spec and planning | After EPC-004 (007 also after 013) | All three lean on session control. |
| C | **009** Git delivery + **008** Card completion | After 007 | They depend on each other: one team builds them together, delivery first. |
| D | **006** Custom and composite work; **019** Distribution | After 008 and 010 (019 after 018) | 006 needs cards and memory; 019 needs local trust. |
| E | **012** Run visibility; **015** Asset production; **020** Runtime portability | After 006 (020 after 019) | 012 and 015 build on composite work. |
| F | **014** Team improvement; **021** Connected knowledge; **017** Learning (scripted demo) | After 012 (021 after 015) | Both read the records the earlier waves produce; the demo's story exercises cards, questions, QA, delivery and usage, so it lands once those exist (its contract and scripted harness, DEMO-01/02, can start any time). |
| G | **022** Assisted oversight | After 011, 020 and 021 | Last, since it depends on the most. |

Limits on running in parallel:
- **Quota:** each parallel epic spends sub-agent quota at the same time. Two or three epics at once is the practical ceiling.
- **Shared files:** epics that edit the same files merge with conflicts, and a merge then needs care. The hot spots are the session driver and run coordinator (004, 006, 011, 012) and the canvas pages (UI epics). Pair one daemon-heavy epic with one UI-heavy epic where possible.
- **Before each epic starts:** check it against its sources (RULES.md). Some features the inventory lists as *partial* may already be close to done.
