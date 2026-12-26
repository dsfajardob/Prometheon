# COMPARE review before the dev merge (Line A, Fable, 2026-12-25) — BLOCK: the settings snapshot records settings the session did not run with

Reviewed lane-b `613405ef..1bdca6f2` by reading. `SC` = `crates/flow-engine/src/session_compare.rs`.

## Ruling (Line A)
The snapshot's single truth is **what the session's turns actually ran with**. `settings_snapshot` must be computed by the same resolution the run path uses (the slice compiler / run manager command build), called, not copied — never by the coordinator's fold. Line B takes the fix round.
Separately, Line A checks in the epic 006 close whether the run path ignoring project-all / project overrides (while the coordinator applies them) is itself a bug (EPC-006 CUSTOM); if the run path changes, COMPARE follows it automatically because it calls the same function.

## Blocking
1. `SC:308-331` copies the coordinator fold (`coordinator_runner.rs:456-484`), but a step run builds its command from the agent, the flow node's `overrides`, then the session's changes only (`slice_compiler.rs:170-180`, `run_manager.rs:1756-1770, 3490-3499, 3865, 4019-4023`): the snapshot can record a model, effort or prompt from a project-all/project override or a node `override_patch` that no turn ran with.
2. `SC:380-391`: `delivery` and `commit_author` come from the flow file, but a session runs with the launch request's values (`sessions_routes.rs:1878-1879`) — two sessions with different delivery show as the same.
3. `SC:359-366`: `repeat` ignores the flow's own `repeat` and `max_rounds` ignores the repeat plan, unlike `session_driver.rs:1945-1952`.

## Follow-ups (Line B; 4 belongs with the fix round if cheap — same principle)
4. `SC:287-290` ignores project slot assignments that swap a node's agent at run start (`run_manager.rs:1887-1889`); `:284` drops a node the flow turns off but the session turned back on (`run_graph.rs:26-30`).
5. `SC:262-264` + `SessionComparePage.tsx:108-109`: YOLO, repeat, cards-by, delivery, commit author print as raw JSON; CLI and agent show ids (`SC:341`, `:84`); turn status shows `WaitingForYou` — plain words (DESIGN).
6. `SessionComparePage.tsx:108-109`: a differing prompt renders both full texts with no clamp, expander or marked change.
7. `:63`, `:122-123`: labels are `title · project` only — two launches of one flow with the same brief look alike (add the start time); `onOpenSession` (`:13`) is unused.
8. `:36-37`: rows keyed by text → duplicate React keys for equal verdicts.
9. `:54`, `:69-77`: clearing "With" leaves the old comparison; a failed compare's error stays.
10. `sessions_db.rs:463-472, 485-490`: `settings_snapshot` lives only in `session_json`, so "written once" holds by convention; every agent's prompts now ride in each session update and in `GET /api/sessions` (`sessions_routes.rs:1523-1536`) — consider its own column and leaving it out of the list.
11. `sessions_routes.rs:2025-2027`: a missing session answers 409, not 404, when another known workspace is unavailable or outdated.

Passed: the GET is read-only (`for_write=false`; sessions from two workspaces compare; an Outdated store answers 409 and is not upgraded); the snapshot holds no secret, env value or path (prompts cloned from the agent and override layers only, masked on store); one write site, never rewritten on resume/retry, nothing assumes no parent; a missing snapshot gives `settings_unknown`; no unwrap/expect/wildcard/`match Some`; the field is optional with serde default/skip; boundaries and tokens clean, `ariaLabel` used; fake harness only; no re-fetch per update; self-compare prevented in the page.

## Fix round (Line B, fix/lane-b-compare 557e4706) — Fable check: MERGE
Blockers 1-3 and follow-up 4 fixed: the snapshot calls `session_run_graph`, the extracted `slice_compiler::apply_session_overrides` (verbatim, same call point), `apply_slot_assignments` (same function, order and table as run_manager) and `resolve_agent` with one FlowNode layer; delivery/commit_author use the same `unwrap_or_default()` as the persisted fields; max_rounds/repeat call `resolved_repeat` + `round_plan`. New follow-ups (Line B):
- `SC:312-321` retypes the fallback order around `resolved_repeat`/`round_plan` from `session_driver.rs:1946-1952` — move it into one shared helper; bind the delivery/commit expression once (`sessions_routes.rs:1823-1824` vs `:1882-1883`).
- `SC:284`, `SC:290` swallow errors: a session change on a non-agent node passes launch and leaves a snapshot with no agents while `settings_unknown` is false — set `settings_unknown` (or record the error) instead.
- `SC:363` takes the first agent with an id (global) where the run's map takes the last (project, `run_manager.rs:1746`) — use the same map.
- Tests not yet pinned: a per-agent project override, `override_patch`, the `repeat` value, commit author, and the default when delivery is omitted; a node turned back on and a slot swap.
