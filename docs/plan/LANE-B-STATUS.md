# Line B status

Live status of Line B (`docs/plan/LANE-B.md`). Line B keeps this file on branch `lane-b`; the copy
on `dev` is what Line A last merged. Under 6 KB.

## Now
- B0 done (9/9), B1 done (16/16), B2 `ORPHANS` done (3/7). Next: sync `dev`, then start `FTR-BACKUP` (`BACKUP-01..04`).
- Sub-agent: none.

## Done on lane-b
- `B0` (9/9) — `oxlint` warnings (`7ecf11c7`), `AntigravityHarness` flags (`ffafd716`), corrupt `settings.json` (`12695bd0`), 3 flaky tests (`90fece8b`), Tauri download (`66221955`), trigger guards (`e5159dd6`), Prompt Lab follow-ups (`51ab6a06`, `1dfd4642`, `8828b935`).
- `GRAPHSEARCH` (`KNOW-01..04`) — `knowledge` v2 plugin, hash index, IDF ranking, `knowledge_ground` (`docs/plan/lane-b/reviews/GRAPHSEARCH.md`, `PASS WITH FOLLOW-UPS`).
- `EMBED` (`KNOW-05..06`) — chunking, OpenAI embeddings client, Qdrant/Chroma adapters, RRF fusion, `build_vector_index` (`docs/plan/lane-b/reviews/EMBED.md`, `PASS WITH FOLLOW-UPS`).
- `STATE` (`STATE-01..05`) — locked `brain-state.v1` store, grant-gated tools/actions, host grants + `SKILL.md` filtering, `BrainPanel`/`TurnBrainWrites`, grant-gated toggles (`docs/plan/lane-b/reviews/STATE.md`, `PASS WITH FOLLOW-UPS`).
- `NOTES` (`KNOW-07..08`) — grant-gated `brain_write`/`brain_undo_note`, frontmatter, user-edit sibling protection, crash-safe journal, contributed `agt_knowledge_writer` & optional `tpl_knowledge_notes` (`docs/plan/lane-b/reviews/NOTES.md`, `PASS WITH FOLLOW-UPS`).
- `KNOWUI` (`KNOW-09..11`) — `KnowledgeSection`, lazy 2-hop `KnowledgeGraphView`, `KnowledgePathPanel`, `TurnKnowledgeLine`, `vectors/status.json` isolation, model-free `checks.mjs` & declared table surfaces (`1beae42a`, `docs/plan/lane-b/reviews/KNOWUI.md`, `PASS`).
- `ORPHANS` (`ORPHANS-01..03`) — process registry (schema `31`, HC8), `RunStatus::Interrupted`, `OrphanReaper`, HC2-clean OS inspection, `TimelineView` activity (`759970da`, `docs/plan/lane-b/reviews/ORPHANS.md`, `PASS WITH FOLLOW-UPS`).

## Ready for Line A review
- `B0-01` (hook edit in Line A harness class): `crates/flow-harnesses/src/classes/antigravity.rs`, `definitions/harnesses/Antigravity.json` (`checked_versions: "1.6.1"`).
- `B0-04` (`flow-tauri` `on_download` + `DataStorageSection.tsx` deferred blob revoke).
- `B0-03A` (additive contract + Line A file hooks): `PluginRefusal::PluginUninstalling` (`crates/flow-contracts/src/plugins.rs`, `bindings.ts`), `crates/flow-daemon/src/{agent_configs.rs,projects_routes.rs,flow_configs.rs,plugin_host_routes.rs}`.
- `STATE-03` (additive contracts + plugin host hooks, `PASS WITH FOLLOW-UPS`): `FlowGraphUiMeta.requested_brain_write_node_ids` (`crates/flow-contracts/src/lib.rs`, `bindings.ts`), `PluginHostApi` / `PluginSurfaceScope` (`packages/contracts/src/{pluginSurfaces,plugins}.ts`), `plugin_enablement.rs`, `library_inject.rs`, `flow_portability.rs`, `flow_configs.rs`, `run_manager.rs`, `plugin_context.rs`, `agent_executor.rs`, `session_driver.rs`.
- `KNOWUI` (`387e6704`, additive contract): optional `runId?: string | undefined` on `inspector`/`session` `PluginSurfaceScope` (`packages/contracts/src/pluginSurfaces.ts`, `packages/canvas/src/LazyInspectorHost.tsx`).
- `ORPHANS` (`759970da`, schema `31` + contracts + hooks): `RunStatus::Interrupted`, `TrackedProcessRecord`, `OsProcessIdentity`, `OrphanSweepDecision`, `SessionEvent::OrphanProcessTerminated`, `ProcessRegistrySink`, `epc018_processes.sql`, hooks in `recovery.rs`, `run_manager.rs`, `db.rs`, `lib.rs`, `event_store.rs`, `platform.rs`, `runner.rs`, `apiClient.ts` (`TEAM-11` untouched), `spec002ApiClient.ts`, `StatusBadge.tsx`, `TimelineView.tsx`.
- Next checkpoint: M1, after B0-B3.

## Questions for Line A
- (none open; Q1 answered 2026-12-19 and cherry-picked to `dev` as `dca8105a`.)

## Follow-ups
- `library_db.rs::resolve_plugins_dir` prefers `exe.ancestors()` over `CARGO_MANIFEST_DIR`; worktree tests need `FLOW_PLUGINS_DIR="$WT/plugins"`.
- `project_rules.rs:1329` keeps retrieval-mode id `graph_rag` (not a plugin id).
- `workspace_stores.rs:803-806` still runs `fail_orphaned_runs` on outdated v30 workspaces skipped by boot `OrphanReaper` (see `reviews/ORPHANS.md`).

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | done on lane-b | now | 2026-12-19 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 16 | 100% | done on lane-b | now | 2026-12-20 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 3 | 43% | in progress | now | 2026-12-20 |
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
- 2026-12-19 20:33 -05 (`agy usage`): Gemini Weekly 99% rem (reset), 5h 95% rem; Claude/GPT Weekly 96% rem, 5h 93% rem.
- 2026-12-20 00:16 -05 (`agy usage`): Gemini Weekly 95% rem, 5h 96% rem; Claude/GPT Weekly 96% rem, 5h 93% rem.
- 2026-12-20 01:51 -05 (`agy usage`): Gemini Weekly 95% rem, 5h 93% rem; Claude/GPT Weekly 96% rem, 5h 100% rem.
- Runs per task: `KNOW-01..11` 1 ea; `STATE-01..03,05` 1 ea, `STATE-04` 2 runs; `ORPHANS-01..03` 1 ea (gate 0, PASS w/ f/u).
