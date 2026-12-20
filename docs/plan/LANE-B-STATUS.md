# Line B status

Live status of Line B (`docs/plan/LANE-B.md`). Line B keeps this file on branch `lane-b`; the copy
on `dev` is what Line A last merged. Under 6 KB.

## Now
- **JOB 1 (`M1 FIX-1`) DONE & READY FOR LINE A REVIEW** (code merge `1382f1ba`, M1 checkpoint commit `a45cc491`, `gate.sh --rust` exit 0).
- **JOB 2 (post-M1 module cleanups):** running Task 1 (`ORPHANS-03` cleanup: extract `processes_db.rs` from `db.rs` + fix `upsert_tracked_process` `session_id`), then Task 2 (`PINS-03` cleanup).

## Done on lane-b
- `B0` (9/9): `7ecf11c7`, `ffafd716`, `12695bd0`, `90fece8b`, `66221955`, `e5159dd6`, `51ab6a06`, `1dfd4642`, `8828b935`.
- `B1 EPC-010` (16/16): `GRAPHSEARCH` (`83e35047`), `EMBED` (`1593ad48`), `STATE` (`52a5d0cc`), `NOTES` (`ea501b59`), `KNOWUI` (`1beae42a`); `reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI}.md`.
- `ORPHANS` (`759970da` + `M1 FIX-1` `1382f1ba`, schema `32`): process registry, `Interrupted`, `OrphanReaper` (`reviews/ORPHANS.md`).
- `BACKUP` (`b0dfd0d8`): BLAKE3 archive, safe restore, 5 storage routes + scheduler, `DataStorageSection.tsx` (`reviews/BACKUP.md`).
- `PINS` (`78bf065a`, schema `33`): `default_pins`, pure KPI/backfill, `report_kpi`, `RoundDashboardView`, `FlowDefaultPinsDialog` (`reviews/PINS.md`).

## Ready for Line A review
- `B0-01`: `antigravity.rs`, `Antigravity.json` (`checked_versions: "1.6.1"`). `B0-04`: `flow-tauri`, `DataStorageSection.tsx`.
- `B0-03A`: `PluginRefusal::PluginUninstalling` (`plugins.rs`, `bindings.ts`), `{agent_configs,projects_routes,flow_configs,plugin_host_routes}.rs`.
- `STATE-03`: `FlowGraphUiMeta.requested_brain_write_node_ids`, `PluginHostApi`/`PluginSurfaceScope`, `{plugin_enablement,library_inject,flow_portability,flow_configs,run_manager,plugin_context,agent_executor,session_driver}.rs`.
- `KNOWUI` (`387e6704`): optional `runId` on `PluginSurfaceScope` (`pluginSurfaces.ts`, `LazyInspectorHost.tsx`).
- `ORPHANS` (`759970da`, schema `32`): `RunStatus::Interrupted`, `processes.rs`, `SessionEvent::OrphanProcessTerminated`, `ProcessRegistrySink`, `epc018_processes.sql`, hooks in `{recovery,run_manager,db,lib,event_store,platform,runner}.rs`, `{apiClient,spec002ApiClient}.ts`, `StatusBadge.tsx`, `TimelineView.tsx`.
- `BACKUP` (`b0dfd0d8`, zero new deps): `storage.rs` (`daily_backup`, 16 types), `backup_rules.rs`, `{backup,backup_routes,db,error,lib,routes,settings,storage_compat}.rs`, `storageApiClient.ts`, `DataStorageSection.tsx` + `SettingsClientsContext` wiring.
- `PINS` (`78bf065a`, schema `33`): `default_pins` / `DashboardPointRecord` / `ReportKpi` (`{lib,sessions_turns,tools,export}.rs`, `bindings.ts`), `dashboard_pins.rs`, `epc012_dashboard_points.sql`, `{dashboard_db,dashboard_routes,db,flow_configs,mcp_routes,routes,sessions_db,sessions_routes,session_driver,tool_service}.rs`, `spec003ApiClient.ts`, `flowGraphStore.ts`, `RoundDashboardView.tsx` (in `SummaryView`), `FlowDefaultPinsDialog.tsx`.
- **M1 FIX-1 (`FTR-ORPHANS`, code merge `1382f1ba`, tasks `f3bff578`+`bf47b2c5`):** live-run sweep race & failed-terminate guard in `orphan_reaper.rs` (`gate.sh --rust` exit 0, review `PASS`). Hook edit: `crates/flow-daemon/src/workspace_stores.rs:473` (`pub(crate) fn active_run_ids`, 1 line only). New tests (`orphan_cleanup_integration.rs`): `sweep_all_preserves_run_registered_via_open_for_run_without_run_manager_handle`, `sweep_all_preserves_run_started_mid_flight_after_sweep_began`, `failed_terminate_leaves_run_docs_and_scratch_intact_for_next_sweep`, `mid_sweep_deleted_process_and_terminal_run_emit_no_orphan_or_interrupted_events`.
- **Checkpoint M1:** READY at `a45cc491` (code merge `1382f1ba`; Line A re-reviews `6d72f6c9..a45cc491` and merges M1 at `a45cc491`; commits after `a45cc491` are JOB 2 post-M1 cleanups).

## Questions for Line A
- (none open; Q1 answered `dca8105a`, Q2 answered & fixed `c1210a39`.)

## Follow-ups
- `library_db.rs::resolve_plugins_dir` prefers `exe.ancestors()` over `CARGO_MANIFEST_DIR`; worktree tests need `FLOW_PLUGINS_DIR="$WT/plugins"`.
- `project_rules.rs:1329` keeps retrieval-mode id `graph_rag` (not a plugin id).
- `workspace_stores.rs:803-806` still runs `fail_orphaned_runs` on outdated v30 workspaces skipped by boot `OrphanReaper` (see `reviews/ORPHANS.md`).

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | done on lane-b | now | 2026-12-19 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 16 | 100% | done on lane-b | now | 2026-12-20 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 7 | 100% | done on lane-b | now | 2026-12-20 |
| B3 | 012 | PINS | 4 | 4 | 100% | done on lane-b | now | 2026-12-20 |
| B4 | 008 | PREVIEW, RESULTS | 7 | 0 | 0% | waiting | H2 | |
| B5 | 012 | EXPORT, TIMELINE, SUMMARY, PROJECTDASH, CALENDAR, COMPARE, WALL | 25 | 0 | 0% | waiting | H3 | |
| B6 | 011 | SEARCH | 5 | 0 | 0% | waiting | H4 | |
| B7 | 010 | FILES | 3 | 0 | 0% | waiting | H4 | |
| B8 | 013 | USAGE, PRICING, METER, CONSUMPTION | 20 | 0 | 0% | waiting | H6 | |
| B9 | 016 | SHELL, HOME, ACCESS, HELP | 14 | 0 | 0% | waiting | A4, B8, B2 | |
| B10 | 018 | RETENTION | 7 | 0 | 0% | waiting | H8 | |
| B11 | 021 | SEEN | 3 | 0 | 0% | waiting | B7, B8 | |
| B12 | 016 | LANGUAGE | 8 | 0 | 0% | waiting | H9 | |
| B13 | 019 | INSTALL, QUALITY | 8 | 0 | 0% | waiting | B12 | |
| B14 | 020 | PLATFORM | 5 | 0 | 0% | waiting | B13 | |
| B15 | 022 | BREAKER | 3 | 0 | 0% | waiting | B13 | |

## Tasks in flight (`PROGRESS.md` §6)

| Task | Line | Stage | Gate | Review | Branch / worktree | Updated |
|---|---|---|---|---|---|---|
| M1-FIX-1 (ORPHANS-03) | B | merged (`1382f1ba` / `a45cc491`) | PASS (`--rust`) | PASS | lane-b | 2026-12-20 |
| JOB2-ORPHANS (ORPHANS-03) | B | fixing | PASS (`--fast`) | FIX | task/ORPHANS-03 | 2026-12-20 |

## Ledger
- 2026-12-20 15:37 -05 (`agy usage`): Gemini W 89%, 5h 91%; Claude/GPT W 96%, 5h 100%.
- Runs/task: `KNOW-01..11` 1 ea; `STATE-01..03,05` 1 ea, `STATE-04` 2; `ORPHANS-01..02` 1 ea, `ORPHANS-03` 3 (incl. M1 FIX-1); `BACKUP-01..04`, `PINS-01..04` 1 ea.
