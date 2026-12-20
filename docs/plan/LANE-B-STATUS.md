# Line B status

Live status of Line B (`docs/plan/LANE-B.md`). Line B keeps this file on branch `lane-b`; the copy
on `dev` is what Line A last merged. Under 6 KB.

## Now
- B0 complete (9/9). B1 EPC-010: `GRAPHSEARCH`, `EMBED`, `STATE` (`11/16`) merged on `lane-b`; syncing `dev` then starting `NOTES`.
- No sub-agents running.

## Done on lane-b
- `B0-00` — Fixed 4 pre-existing `oxlint` warnings on `dev` (`7ecf11c7`).
- `B0-01` — Dropped unconfirmed `--allowed-tools` from `AntigravityHarness`, `checked_versions: "1.6.1"` (`ffafd716`).
- `B0-06` — Clear error naming corrupt `settings.json` on resume (`12695bd0`).
- `B0-02` — Fixed races in 3 flaky tests; 15/15 stress runs passed (`90fece8b`).
- `B0-04` — Tauri `on_download` guards + deferred blob revoke (`66221955`).
- `B0-05` — Trigger DST/offset/ctime guards + dropped-attachment toast (`e5159dd6`).
- `B0-03A/B/C` — Prompt Lab backend, integration tests, and UI follow-ups (`51ab6a06`, `1dfd4642`, `8828b935`).
- `GRAPHSEARCH` (`KNOW-01..04`) — `knowledge` v2 plugin, incremental hash index & staleness, pure IDF ranking & section/budget reads, `knowledge_ground` context provider; full gate + smoke exit 0, review `PASS WITH FOLLOW-UPS` (`docs/plan/lane-b/reviews/GRAPHSEARCH.md`; merged above).
- `EMBED` (`KNOW-05..06`) — pure chunking, OpenAI-compatible embeddings client (env names only), Qdrant/Chroma adapters, metadata-only manifest, RRF fusion, inline sync bound & `build_vector_index`; full gate + smoke exit 0, review `PASS WITH FOLLOW-UPS` (`docs/plan/lane-b/reviews/EMBED.md`; merged above).
- `STATE` (`STATE-01..05`) — locked `brain-state.v1` store, grant-gated Brain tools/actions, host `PROMETHEON_PLUGIN_GRANTS_JSON` + `SKILL.md` filtering, `BrainPanel`/`TurnBrainWrites`, grant-gated UI toggles; full gate `--rust` + smoke exit 0, review `PASS WITH FOLLOW-UPS` (`docs/plan/lane-b/reviews/STATE.md`; merged above).

## Ready for Line A review
- `B0-01` (hook edit in Line A harness class): `crates/flow-harnesses/src/classes/antigravity.rs`, `definitions/harnesses/Antigravity.json` (`checked_versions: "1.6.1"`).
- `B0-04` (`flow-tauri` `on_download` + `DataStorageSection.tsx` deferred blob revoke).
- `B0-03A` (additive contract + Line A file hooks): `PluginRefusal::PluginUninstalling` (`crates/flow-contracts/src/plugins.rs`, `bindings.ts`), `crates/flow-daemon/src/{agent_configs.rs,projects_routes.rs,flow_configs.rs,plugin_host_routes.rs}`.
- `STATE-03` (additive contracts + plugin host hooks, `PASS WITH FOLLOW-UPS`): `FlowGraphUiMeta.requested_brain_write_node_ids` (`crates/flow-contracts/src/lib.rs`, `bindings.ts`), `PluginHostApi` / `PluginSurfaceScope` (`packages/contracts/src/{pluginSurfaces,plugins}.ts`), `plugin_enablement.rs`, `library_inject.rs`, `flow_portability.rs`, `flow_configs.rs`, `run_manager.rs`, `plugin_context.rs`, `agent_executor.rs`, `session_driver.rs`.
- Next checkpoint: M1, after B0-B3.

## Questions for Line A
- (none open; Q1 answered 2026-12-19 and cherry-picked to `dev` as `dca8105a`.)

## Follow-ups
- `library_db.rs::resolve_plugins_dir` prefers `exe.ancestors()` over `CARGO_MANIFEST_DIR`, so worktree tests using `target/wt-*` under the main checkout need `FLOW_PLUGINS_DIR="$WT/plugins"`.
- `crates/flow-engine/src/project_rules.rs:1329` keeps retrieval-mode id `graph_rag` (not a plugin id; noted for Line A review).

## Line B features (`PROGRESS.md` §4)

| Order | Epic | Feature | Rows | Done | % | State | Starts when | Updated |
|---|---|---|---|---|---|---|---|---|
| B0 | — | Setup, flaky tests, backlog | 9 | 9 | 100% | done on lane-b | now | 2026-12-19 |
| B1 | 010 | Knowledge plugin (5 features) | 16 | 11 | 69% | in progress | now | 2026-12-20 |
| B2 | 018 | ORPHANS, BACKUP | 7 | 0 | 0% | queued | now | 2026-12-19 |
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
| (none) | — | — | — | — | — | — |

## Ledger
- 2026-12-19 18:34 -05 (`agy usage`): Gemini Weekly 6% rem (resets 20:32 -05), 5h 99% rem; Claude/GPT Weekly 100% rem, 5h 100% rem.
- 2026-12-19 19:50 -05 (`agy usage`): Gemini Weekly 3% rem (resets 20:32 -05), 5h 97% rem; Claude/GPT Weekly 100% rem, 5h 100% rem.
- 2026-12-19 20:01 -05 (`agy usage`): Gemini Weekly 3% rem (resets 20:32 -05), 5h 96% rem; Claude/GPT Weekly 100% rem, 5h 100% rem.
- 2026-12-19 20:33 -05 (`agy usage`): Gemini Weekly 99% rem (reset), 5h 95% rem; Claude/GPT Weekly 96% rem, 5h 93% rem.
- 2026-12-19 21:38 -05 (`agy usage`): Gemini Weekly 98% rem, 5h 94% rem; Claude/GPT Weekly 96% rem, 5h 93% rem.
- 2026-12-19 22:15 -05 (`agy usage`): Gemini Weekly 97% rem, 5h 93% rem; Claude/GPT Weekly 96% rem, 5h 93% rem.
- Runs per task: `KNOW-01..04` 1 ea; `KNOW-05..06` 1 ea; `STATE-01..03,05` 1 ea, `STATE-04` 2 runs (all gate/smoke 0).
