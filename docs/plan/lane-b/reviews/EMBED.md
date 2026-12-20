# Feature Review: `FTR-EMBED` (`EPC-010`, `KNOW-05`, `KNOW-06`)

- **Branch:** `feature/EPC-010-EMBED` → merged into `lane-b`
- **Verdict:** `PASS WITH FOLLOW-UPS` (after fix commit `4fbd1f94` and re-review)
- **Gates:**
  - Full gate (`gate.sh --rust` with `FLOW_PLUGINS_DIR`): exit **0** (`vitest` 903/903, `tsc`, `oxlint`, `design token`, `definitions bundle`, `rustfmt`, `specta`, `clippy`, `cargo test` all ok).
  - Post-fix fast gate (`gate.sh --fast --base lane-b` with `FLOW_PLUGINS_DIR`): exit **0** (`vitest` 32/32, `tsc`, `oxlint`, `design token`, `definitions bundle` all ok; no Rust changes).
  - `flow-daemon plugin check plugins/knowledge --smoke`: exit **0** (all 8 tools listed, `reindex` & `build_vector_index` answered, env var names only).

## Initial Review Findings & Resolution
- **Blocking #1 (FIXED in `4fbd1f94`):** `plugins/knowledge/server.mjs:141-146` — `writeChain` previously poisoned permanently if `output.write(frame)` threw once. Wrapped in `try { output.write(frame); } catch { /* ignore closed pipe */ }` and added regression test asserting response `id: 2` succeeds after throwing write on `id: 1`.
- **Blocking #2 (FIXED in `4fbd1f94`):** `plugins/knowledge/vectorSync.mjs` + `graphCore.mjs` — tools-mode calls after an async vector-fused `brain_search` on the same session overwrote vector trace updates and resurrected popped `empty_search` fallbacks. Added `reconcileTraceFromDisk()` on `createKnowledgeSession()` invoked in `.then()` and `.catch()` after async `brain_search`, plus regression test covering `brain_search` → `brain_open` on the same dispatcher.

## Deferred Non-Blocking Follow-Ups
1. `plugins/knowledge/vectorStore.mjs` — when local manifest is absent and a Qdrant collection already exists with mismatched vector dimensions, `ensureCollection` does not inspect `probe.data?.result?.config?.params?.vectors?.size`, so errors report `vector_http_error` instead of `vector_dimension_mismatch`.
2. `plugins/knowledge/vectorSync.mjs:234-239` — `buildVectorIndex` masks missing/unreadable `workspaceRoot` as generic `vector_error` instead of `unavailable`.
3. `plugins/knowledge/embeddingsClient.mjs:18-37` — in-flight HTTP requests do not yet accept `AbortSignal` to abort immediately instead of waiting for `timeoutMs`.
4. Extra optional test coverage: HTTP 500/404 fallback, wire-level `notifications/cancelled`, and Chroma sync path.
5. `plugins/knowledge/vectorStore.mjs:119` — Chroma `ensureCollection` always returns `created: true` even for `get_or_create`.
6. `reconcileTraceFromDisk()` assumes sequential tool calls (unlikely to overlap in normal MCP usage).

## Checked OK
- Hard constraints HC1–HC8: zero Rust modifications, zero new third-party deps, zero credentials (env var **names only** in `env_names`/`reads_env`, read strictly at call time, never logged/written/returned), local vector manifest stores **only metadata** (never vectors or note text).
- `KNOW-05` & `KNOW-06` acceptance criteria verified (pure chunking <= 1500 chars, never crosses headings, Qdrant + Chroma adapters, deterministic workspace+model collection name, RRF fusion, `vector_store: "none"` normal mode, inline limit + `vector_behind_by`, batched cancellable `build_vector_index`, stated fallbacks with zero stack traces, model change isolation).
