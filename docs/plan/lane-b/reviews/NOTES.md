# Feature Review: `FTR-NOTES` (`EPC-010`, `KNOW-07`, `KNOW-08`)

- **Branch:** `feature/EPC-010-NOTES` → merged into `lane-b`
- **Verdict:** `PASS WITH FOLLOW-UPS` (after fix commit `6fb6ef99` and re-review)
- **Gates:**
  - Full gate (`gate.sh --rust` with `FLOW_PLUGINS_DIR`): exit **0** (`vitest` 970/970, `tsc`, `oxlint`, `design token`, `definitions bundle`, `rustfmt`, `specta`, `clippy`, `cargo test` all ok).
  - Post-fix fast gate (`gate.sh --fast --base lane-b` with `FLOW_PLUGINS_DIR`): exit **0** (`vitest` 52/52, `tsc`, `oxlint`, `design token`, `definitions bundle` all ok; no Rust changes).
  - `flow-daemon plugin check plugins/knowledge --smoke`: exit **0** (all 14 tools, contributed agent & flow template validated, `brain_notes_dir` safe value `""`).

## Initial Review Findings & Resolutions
- **Blocking #1 (FIXED in `6fb6ef99`):** `plugins/knowledge/ground.mjs:339-340` — preserved `existing.brain_writes` and `existing.brain_note_writes` when writing `paths/<run_id>.json`.
- **Blocking #2 (FIXED in `6fb6ef99`):** `plugins/knowledge/graphCore.mjs:129-135` — added `fs.lstatSync(defaultBrainDir).isSymbolicLink()` check before `realpathSync`, pushing `.prometheon/plugins/knowledge/notes` to `rejectedSymlinks` and skipping traversal when symlinked.
- **Follow-up #1 (FIXED in `6fb6ef99`):** `plugins/knowledge/ground.mjs:294` — passed `pluginDataDir: resolvedDataDir` to `scanWorkspaceFiles()` so `knowledge_ground` finds default Brain notes with external `PROMETHEON_PLUGIN_DATA_DIR`.
- Added regression tests in `plugins/knowledge/brainNotes.test.ts` covering both fixes.

## Deferred Non-Blocking Follow-Ups
1. `plugins/knowledge/vectorSync.mjs:55` — pass `brainNotesDir` and `pluginDataDir` to `scanWorkspaceFiles()` so vector search indexes Brain notes.
2. `plugins/knowledge/brainNotes.mjs:70-85` — reserve root-level `Index.md` / `Log.md` so writes cannot conflict with index/log updates.
3. `plugins/knowledge/brainNotes.mjs:233` — inline `previous_content` in `notes/journal.json` can grow with repeated large overwrites.
4. `plugins/knowledge/brainNotes.mjs:180-198` — update `Index.md`/`Log.md` after recovering a crash between rename and commit.
5. `plugins/knowledge/definitions/flows/tpl_knowledge_notes.json:103-106` — `agent-implementer` uses `output_globs: ["crates/**/*", "packages/**/*"]` rather than generic globs.

## Checked OK
- HC1, HC2, HC7, HC8: zero agent/flow/plugin ids in Rust or TS production source, zero credentials, zero new deps, workspace-only writes under `.prometheon/plugins/knowledge/notes/` or safe relative `brain_notes_dir`.
- `KNOW-07` grant gating, path/symlink/1 MB checks, frontmatter authorship, user-edit sibling protection + `Index.md`/`Log.md`, `brain_undo_note`, and crash-safe 4-step write order verified.
- `KNOW-08` contributed `agt_knowledge_writer.json` (`brain_write: false`, optional notes step) and `tpl_knowledge_notes.json` validated via `plugin check --smoke`.
