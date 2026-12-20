# Line B status

Live status of Line B (`docs/plan/LANE-B.md`). Line B keeps this file on branch `lane-b`; the copy
on `dev` is what Line A last merged. Under 6 KB.

## Now
- B0 (9/9), B1 (16/16), B2 (7/7) done! Next: sync `dev`, then start B3 `FTR-PINS` (`PINS-01..04`).
- Sub-agent: none.

## Done on lane-b
- `B0` (9/9): `7ecf11c7`, `ffafd716`, `12695bd0`, `90fece8b`, `66221955`, `e5159dd6`, `51ab6a06`, `1dfd4642`, `8828b935`.
- `B1 EPC-010` (16/16): `GRAPHSEARCH` (`83e35047`), `EMBED` (`1593ad48`), `STATE` (`52a5d0cc`), `NOTES` (`ea501b59`), `KNOWUI` (`1beae42a`). Reviews in `docs/plan/lane-b/reviews/{GRAPHSEARCH,EMBED,STATE,NOTES,KNOWUI}.md` (`PASS` / `PASS WITH FOLLOW-UPS`).
- `ORPHANS` (`ORPHANS-01..03`, `759970da`, schema `32` post-`EPC-007`): process registry (HC8), `Interrupted`, `OrphanReaper`, HC2-clean OS inspection, `TimelineView` (`reviews/ORPHANS.md`, `PASS WITH FOLLOW-UPS`).
- `BACKUP` (`BACKUP-01..04`, `b0dfd0d8`): zero-dep BLAKE3 single-file archive, safe restore/fallback, 5 storage routes + 409 guard + default-off daily scheduler, `DataStorageSection.tsx` UI (`reviews/BACKUP.md`, `PASS`).

## Ready for Line A review
- `B0-01`: `antigravity.rs`, `Antigravity.json` (`checked_versions: "1.6.1"`). `B0-04`: `flow-tauri`, `DataStorageSection.tsx`.
- `B0-03A`: `PluginRefusal::PluginUninstalling` (`plugins.rs`, `bindings.ts`), `{agent_configs,projects_routes,flow_configs,plugin_host_routes}.rs`.
- `STATE-03`: `FlowGraphUiMeta.requested_brain_write_node_ids`, `PluginHostApi`/`PluginSurfaceScope`, `{plugin_enablement,library_inject,flow_portability,flow_configs,run_manager,plugin_context,agent_executor,session_driver}.rs`.
- `KNOWUI` (`387e6704`): optional `runId` on `PluginSurfaceScope` (`pluginSurfaces.ts`, `LazyInspectorHost.tsx`).
- `ORPHANS` (`759970da`, schema `32`): `RunStatus::Interrupted`, `processes.rs`, `SessionEvent::OrphanProcessTerminated`, `ProcessRegistrySink`, `epc018_processes.sql`, hooks in `{recovery,run_manager,db,lib,event_store,platform,runner}.rs`, `{apiClient,spec002ApiClient}.ts`, `StatusBadge.tsx`, `TimelineView.tsx`.
- `BACKUP` (`b0dfd0d8`, zero new deps): `storage.rs` (`daily_backup`, 16 types), `backup_rules.rs`, `{backup,backup_routes,db,error,lib,routes,settings,storage_compat}.rs`, `storageApiClient.ts`, `DataStorageSection.tsx` + `SettingsClientsContext` wiring.
- Next checkpoint: M1, after B0-B3.

## Questions for Line A
- **Q2 (pre-existing `oxlint` warnings from `dev` `EPC-007` merge):** `EstimateRanges.tsx:86`, `PlanDependencyOverlay.tsx:84`, and `PlanView.tsx:91` report `react(exhaustive-effect-dependencies)` (extra deps). Left untouched on `lane-b`; please confirm/fix on `dev` so `gate.sh` returns 0.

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
| B3 | 012 | PINS | 4 | 0 | 0% | queued | now | 2026-12-19 |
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
| (none) | — | — | — | — | — | 2026-12-20 |

## Ledger
- 2026-12-20 01:51 -05 (`agy usage`): Gemini W 95%, 5h 93%; Claude/GPT W 96%, 5h 100%.
- 2026-12-20 10:25 -05 (`agy usage`): Gemini W 93%, 5h 93%; Claude/GPT W 96%, 5h 100%.
- Runs/task: `KNOW-01..11` 1 ea; `STATE-01..03,05` 1 ea, `STATE-04` 2; `ORPHANS-01..03`, `BACKUP-01..04` 1 ea.
