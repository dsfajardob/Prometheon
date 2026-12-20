# Feature Review: `FTR-KNOWUI` (`KNOW-09..11`, EPC-010 Knowledge Plugin)

- **Branch:** `feature/EPC-010-KNOWUI` -> merged into `lane-b` (`1beae42a`)
- **Tasks:** `KNOW-09`, `KNOW-10`, `KNOW-11`, plus additive `PluginSurfaceScope.runId` prep (`387e6704`)
- **Initial Review:** `FIX` (fresh-context `research` sub-agent `99c1efd8-5b5e-484a-829a-2629147191dd`)
- **Fix Commits:** `08626efb`, `81e14180`, `611b9f19`
- **Final Re-Review:** `PASS` (`9befbb8d-da85-47ac-a9b3-fedc0388b952`, plus `oxlint` `{ cause: err }` fix verified by `gate.sh --fast` exit 0)
- **Verification:**
  - `gate.sh --rust` on `81e14180` (`FLOW_PLUGINS_DIR` set): `tsc ok`, `vitest ok (994/994)`, `design token grep ok`, `definitions bundle ok`, `rustfmt ok`, `specta types ok`, `clippy ok`, `cargo test ok` (only 1 `oxlint` `preserve-caught-error` warning in `checks.mjs:22`).
  - `gate.sh --fast` on `611b9f19`: exit **0** (`tsc ok`, `oxlint ok`, `vitest --changed ok 52/52`, `design token grep ok`, `definitions bundle ok`).
  - `flow-daemon plugin check plugins/knowledge --smoke`: exit **0** (16 tools listed; `reindex`, `build_vector_index`, and `run_checks` answered; env var names only).

## Blocking Findings Resolved
1. **Stale cross-run trace & Undo race (`KnowledgePathPanel.tsx`, `TurnKnowledgeLine.tsx`):** keyed loaded state by `tracePath`, guarded post-await Undo state updates via `useEffect`-updated `tracePathRef`, cleared `busyKey` only for matching `token`, and scoped `WriteRow` `busy` state to `${tracePath}:` (`08626efb`, `81e14180`).
2. **`traceFileForScope` runId sanitization (`KnowledgePathPanel.tsx`):** added `sanitizeRunId` matching all Node writers (`08626efb`).
3. **`status.json` clobber race & Brain-note chunk mismatch (`vectorSync.mjs`, `graphCore.mjs`, `KnowledgeSection.tsx`):** wrote runtime vector status to `vectors/status.json` (single writer per file), passed `brainNotesDir` + `pluginDataDir` in `loadNotesAndChunks`, consulted `vectors/status.json` in `computeVectorStatus`, and merged newer `vectors/status.json` (requiring `updated_at_utc_ms`) in `KnowledgeSection.tsx` (`08626efb`, `81e14180`).
4. **Corrupt JSON silently wiping checks/history (`checks.mjs`):** replaced silent `readJson` with `readJsonOrUndefined` returning `undefined` only on `ENOENT`, validating array shapes so literal `null` or corrupt files fail explicitly without overwriting (`08626efb`, `81e14180`, `611b9f19`).
5. **`buildVectorIndex` resolving `workspaceRoot` outside `try` (`vectorSync.mjs`):** guarded empty `workspaceRoot` and moved `realRoot`/`dataDir` resolution inside `try` (`08626efb`).

## Non-Blocking Follow-Ups (Tracked for Line A / Later Tasks)
- `SessionWorkspace.tsx:310-318` does not yet populate `runId` on `session` `PluginSurfaceScope`, and `AgentPluginsSection.tsx:108` passes a no-op `openSurface`.
- `brainTools.mjs` / `brainNotes.mjs` do not persist `undone: true` into `paths/<runId>.json` (masked within a mounted inspector session by local `undoneKeys`).
- `checks.mjs` lacks `lstat` symlink checks on `checks/` and `checks/*.json` and duplicates `deriveNotes` without `stale` metadata; `budget_tokens` has no upper clamp.
- `KnowledgeSection.tsx` does not verify `model`/`collection` match when merging `vectors/status.json`, and doesn't reset state if `loadJson` identity changes without unmount.
- `vectorSync.mjs:writeVectorStatus` does not set `behind_by` on `ok: false` errors other than `index_behind`.
- `KnowledgeGraphView.tsx` uses fixed Left/Right handles on a circular layout (visual polish only).
- `keep_as_check` has no button in `KnowledgePathPanel` yet (callable via MCP/action API).

## Contract & Hook Edits Listed for Line A Review
- Additive optional field `runId?: string | undefined` on `inspector` and `session` variants of `PluginSurfaceScope` (`packages/contracts/src/pluginSurfaces.ts`, `packages/canvas/src/LazyInspectorHost.tsx`, commit `387e6704`).

## Checks Summary
- `PLUGUI-04`: zero `@prometheon/domain` or `../` imports in production files under `packages/canvas/src/plugins/knowledge/`.
- `DESIGN.md`: zero hardcoded hex colors, raw neutral utilities, `dark:*`, `transition-all`, `any`, or unsafe `as` casts.
- `HC1–HC8`: zero credentials, bare env var names only, data under `.prometheon/plugins/knowledge/`, deterministic model-free `checks.mjs` emitting `PluginViewData::Table` with no compiled UI component.
- Trace field preservation: `pinned_context`, `pinned_contexts`, `brain_writes`, `brain_note_writes`, `empty_search` preserved.
