# Feature Review: `FTR-GRAPHSEARCH` (`EPC-010`, `KNOW-01`..`KNOW-04`)

- **Branch:** `feature/EPC-010-GRAPHSEARCH` → merged into `lane-b`
- **Verdict:** `PASS WITH FOLLOW-UPS` (after fix commit `4ac5c278` and re-review)
- **Gates:**
  - Full gate (`gate.sh --rust` with `FLOW_PLUGINS_DIR`): exit **0** (`vitest` 891/891, `tsc`, `oxlint`, `design token`, `definitions bundle`, `rustfmt`, `specta`, `clippy`, `cargo test` all ok).
  - Post-fix fast gate (`gate.sh --fast --base lane-b` with `FLOW_PLUGINS_DIR`): exit **0** (`vitest` 892/892, `tsc`, `oxlint`, `rustfmt`, `specta`, `cargo check`, `clippy`, `cargo test` all ok).
  - `flow-daemon plugin check plugins/knowledge --smoke`: exit **0** (all 7 tools listed, action `reindex` answered, context provider `pinned_knowledge->knowledge_ground` wired).

## Initial Review Findings & Resolution
- **Blocking #1 (FIXED in `4ac5c278`):** `plugins/knowledge/graphCore.mjs:360-386` — tools-mode `saveTrace()` previously overwrote `paths/<run_id>.json` without preserving `pinned_context`, `pinned_contexts`, or disk-only `fallbacks` written by `knowledge_ground`. Fixed by re-reading `pathFile`, preserving pinned-context fields, and merging disk-only fallbacks deduped by `kind|reason|at_utc_ms`. Added regression test covering `brain_search` → `knowledge_ground` → `brain_open` → fresh-dispatcher `brain_search` on the same `run_id`.
- **Follow-up #2 (FIXED in `4ac5c278`):** `plugins/knowledge/ground.mjs:137-138` — multi-line empty queries now collapse whitespace into a single plain line (tested).
- **Follow-up #3 (FIXED in `4ac5c278`):** `plugins/knowledge/ground.mjs:315-321` — `index_limit` fallbacks are now deduplicated by `detail.limit`.

## Deferred Non-Blocking Follow-Ups
1. `plugins/knowledge/ground.mjs` duplicates `statPointers`, `deriveNotes`, and index sync helpers from `graphCore.mjs` (diverges slightly on `documents` pointer links); unify into a shared helper module if touched again.
2. `limits_hit` is omitted on `brain_open`, `brain_neighbors`, and `brain_trace`.
3. Opening a cheap section (`Guide#Overview`) and then the full note (`Guide`) bypasses `token_budget` because `openedSet` tracks `note_id` only.
4. `stale_files` is not deduplicated when the same file is referenced via two path spellings (e.g. `src/app.ts` and `./src/app.ts`).
5. Minor `ranking.mjs` / `ground.mjs` nits: closing `#` strip regex on headings like `## C#`, fence toggle matching `~~~` vs ```` ``` ````, `readNoteSection(content, '   ')` guard, `localeCompare` vs locale-independent `cmpStr`, `cleanLines` stripping body lines verbatim-equal to heading, direct JS `groundKnowledge` throwing `unavailable` instead of returning `{ status: 'unavailable' }`.
6. Housekeeping (outside diff): `docs/PLUGINS.md` still mentions `plugins/graph-rag/` and `graphRagCore.mjs`; `crates/flow-engine/src/project_rules.rs:1329` keeps pre-existing retrieval-mode id `graph_rag`.

## Checked OK
- Hard constraints HC1–HC8: zero plugin id in Rust production source, zero credentials (`env_names: []`, `reads_env: []`, `network_hosts: []`), zero new third-party deps, strict TS, workspace-only writes under `.prometheon/plugins/knowledge/`.
- EPC-010 ruling: plain Node stdio MCP server, no `host_module`, no watchers or background processes.
- `KNOW-01`..`04` acceptance criteria and path/symlink safety (`validateNotesSubdir`, `scanWorkspaceFiles`, `statPointers`, `sanitizeRunId`) all verified.
