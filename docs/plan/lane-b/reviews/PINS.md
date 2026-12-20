# Feature Review: `FTR-PINS` (`PINS-01..04`, EPC-012)

- **Branch:** `feature/EPC-012-PINS` -> merged into `lane-b` (`78bf065a`)
- **Tasks:**
  - `PINS-01` (`b053b396`, `5286aca2`, gate exit **0**, per-task contract review `PASS WITH FOLLOW-UPS`): additive `FlowConfigFile.default_pins` & `FlowGraphUiMeta.default_pins` (validated in Rust `flow_configs.rs` preserving `Option<FlowFileSource>`/`definition_version`, and TS `definitionRegistry.ts`), `DashboardPointRecord` + 7 supporting Specta types, `AgentToolName::ReportKpi` / `AgentToolCall::ReportKpi` / `ReportKpiToolArgs`.
  - `PINS-02` (`782d3818`, gate exit **0**): pure `crates/flow-engine/src/dashboard_pins.rs` (`OutputContract::Data` extraction, agent KPIs, `round.tokens`/`round.seconds`, 20-round unpinned KPI pruning, pin backfill with consistent trimming).
  - `PINS-03` (`519cd187`, fix `6bcd05e5`, per-task migration/daemon review `FIX` -> re-review **`PASS`**): idempotent `epc012_dashboard_points.sql` in `<workspace>/.prometheon/store.db` only (HC8), `WORKSPACE_SCHEMA_VERSION` `32 -> 33`, `round == 0` guard, HC2 `ensure_no_secret` + byte caps (`128`/`64`/`16 KiB`) on `report_kpi` and `PUT /api/sessions/{id}/pins`, `Session not found.` guard, 16 KiB filter in `session_driver.rs`, strict read-only `GET /api/sessions/{id}/dashboard` (`get_readonly_integration.rs`).
  - `PINS-04` (`32354969`, `c5b6adf2`, gate exit **0**, `oxlint` 0 warnings): strictly 9 fixed session views (`sessionViews.ts` untouched); `RoundDashboardView.tsx` embedded in `SummaryView.tsx` with `tabular-nums`, CSS-variable SVG lines (zero hex), non-numeric lists, and in-session pin/unpin; `FlowDefaultPinsDialog.tsx` opened from `DedicatedFlowGraphView.tsx` via `WorkbenchToolbar.tsx` `ActionMenu`; `DESIGN.md` clean.
- **Feature Review:** **`PASS WITH FOLLOW-UPS`** (fresh-context `research` sub-agent `91172707-22af-4441-ab27-c26996e1caa6`, zero blocking findings).
- **Full Gate (`gate.sh --rust` on `MERGE-PINS` with `FLOW_PLUGINS_DIR`):**
  - First run (`task-2034`) passed all checks except a CPU-load flake in `round_dashboard_integration` (passed standalone 3/3 in 0.87s, `task-2041`).
  - Re-run (`task-2047`): **strict exit 0** (`tsc ok`, `oxlint ok` with `--deny-warnings`, `vitest 1125/1125`, `design token grep ok`, `definitions bundle ok`, `rustfmt ok`, `specta types ok`, `clippy ok`, `cargo test ok`).

## Ready for Line A Review (Contracts, Schema & Hooks)
- **Additive Contracts & Specta:** `crates/flow-contracts/src/{lib,sessions_turns,tools,export}.rs`, `packages/contracts/src/bindings.ts`.
- **Workspace Schema:** `WORKSPACE_SCHEMA_VERSION` `32 -> 33` (`epc012_dashboard_points.sql`, idempotent, `<workspace>/.prometheon/store.db` only).
- **Engine Hooks:** `crates/flow-engine/src/{lib,flow_engine_class,invocation_rules,builder_draft,flow_portability,template_instantiate}.rs`.
- **Daemon Hooks:** `crates/flow-daemon/src/{db,lib,routes,flow_configs,mcp_routes,tool_service,sessions_db,sessions_routes,session_driver}.rs`, `crates/flow-daemon/tests/get_readonly_integration.rs`.
- **Domain & Canvas Hooks:** `packages/domain/src/{apiClient,definitionRegistry,flowConfigHelpers,flowGraphStore,harnessApiClient,invocationsApiClient,spec003ApiClient}.ts`, `packages/canvas/src/{WorkbenchToolbar.tsx,flows/DedicatedFlowGraphView.tsx,session/SummaryView.tsx}`.

## Non-Blocking Follow-Ups
- ~~`packages/canvas/src/session/RoundDashboardView.tsx:150-177`: add `reqSeqRef` / `activeSessionRef` guard in `mutatePins` against cross-session or out-of-order `GET`/`PUT` responses.~~ *(Fixed in JOB 2 `4d0aee28`.)*
- ~~`packages/canvas/src/flows/FlowDefaultPinsDialog.tsx:55-91`: add inline client-side `findSecretPatternMatches` and `128`/`128`/`64` byte-cap feedback (daemon already enforces HC2).~~ *(Fixed in JOB 2 `4d0aee28`.)*
- `crates/flow-daemon/src/flow_configs.rs:178-262` & `packages/domain/src/definitionRegistry.ts:600-662`: align `default_pins` byte-cap validation (`128`/`128`/`64`) with `dashboard_routes.rs` and `tool_service.rs` *(Line A files, left untouched per JOB 2 scope)*.
- ~~`crates/flow-daemon/src/dashboard_db.rs:302-329` & `session_driver.rs:1940-1953`: `list_round_reported_kpis` returns all round rows rather than only `report_kpi`-origin rows.~~ *(Fixed in JOB 2 `4d0aee28`.)*
- ~~`crates/flow-daemon/src/session_driver.rs:1933`: forward declared `DataFieldDef`s if available instead of `fields: None` so `extract_round_dashboard_points` uses declared types directly.~~ *(Fixed in JOB 2 `4d0aee28` via `dashboard_recorder.rs`.)*
- `packages/domain/src/invocationsApiClient.ts:17-20`: convert `AGENT_TOOL_NAMES` to an exhaustive mapped record *(Line A file, left untouched per JOB 2 scope)*.
- ~~`crates/flow-daemon/src/dashboard_routes.rs:37-52`: reject mixed replace/delta body fields and blank `label`/`unit` with 422 instead of silently normalizing.~~ *(Fixed in JOB 2 `4d0aee28`.)*

## Post-M1 JOB 2 Module Cleanup (`4d0aee28` + `e8f7d51d`)
- Extracted `try_record_round_dashboard` body out of `crates/flow-daemon/src/session_driver.rs` (`-105/+6` lines) into `crates/flow-daemon/src/dashboard_recorder.rs` (`276` lines, `pub mod dashboard_recorder;` in `lib.rs`).
- Replaced full session event replay (`replay(&filter, 0, u32::MAX)`) with direct SQL queries reading only `session.round_started` (`ORDER BY seq ASC`) and the finished round's `session.step_run_started` rows (zero `run.node_log_chunk` rows), and composed `AgentSnapshot` `OutputContract::Data { fields }` via `node_output_contract`.
- Scoped `list_round_reported_kpis` to `(sid, round)`'s `invocations` + `tool_calls` (`tool = 'report_kpi' AND is_error = 0`) after round synthesis, switched all 4 `dashboard_db.rs` write transactions to `begin_with("BEGIN IMMEDIATE")` (eliminating WAL `SQLITE_BUSY_SNAPSHOT` 517), hardened `dashboard_routes.rs` 422 checks, added `activeSessionRef`/`reqSeqRef`/`busyState.reqSeq` guards in `RoundDashboardView.tsx`, and added `findSecretPatternMatches` + UTF-8 byte caps in `FlowDefaultPinsDialog.tsx`.
- Fresh-context review (`dece5a24`) `FIX` -> re-review **`PASS`** (`b979e0c3` & `01fcccf8`); `gate.sh --rust` on `lane-b@e8f7d51d` exit **0** (`vitest 1127/1127`, `cargo test ok`).
