# Feature Review: `FTR-STATE` (`EPC-010`, `STATE-01`..`STATE-05`)

- **Branch:** `feature/EPC-010-STATE` → merged into `lane-b`
- **Verdict:** `PASS WITH FOLLOW-UPS` (after `STATE-03` fix `e5051739` and feature fix `134a6488` re-reviews)
- **Gates:**
  - Full gate (`gate.sh --rust` with `FLOW_PLUGINS_DIR`): exit **0** (`vitest` 957/957, `tsc`, `oxlint`, `design token`, `definitions bundle`, `rustfmt`, `specta`, `clippy`, `cargo test` all ok).
  - `flow-daemon plugin check plugins/knowledge --smoke`: exit **0** (all 13 tools listed, `reindex` & `build_vector_index` answered, `brain_undo` & `brain_clear` skipped for required args, env var names only).

## Review Findings & Resolutions
- **`STATE-03` Blocking #1 (FIXED in `e5051739`):** Removed dead trial heuristic in `run_manager.rs::apply_workspace_library_injection`; kept `TRIAL-02` plugin-free trial behavior; verified `Trial` and Prompt Lab force `brain_write: false` via pure resolver + env builder tests.
- **`STATE-03` Blocking #2 (FIXED in `e5051739`):** Added additive `FlowGraphUiMeta.requested_brain_write_node_ids` (+ `bindings.ts`), populated by `flow_portability.rs` & `flow_configs.rs`, so non-imported `FlowNode(brain_write: false)` respects `OverrideLayer` precedence (`Project` wins).
- **`STATE-03` Follow-up (FIXED in `e5051739`):** `plugin_context.rs::server_env` now fails closed (`knowledge_enabled: false, brain_write: false`) on lookup miss.
- **Feature Blocking #1 (FIXED in `134a6488`):** `AgentProfileForm.tsx:944` now gates `showKnowledge` on `showKnowledgeGrant && onKnowledgeEnabledChange !== undefined` so `AgentsTab` / `InsideAgentEditor` never show an unsaved `Project knowledge` toggle.
- **Feature Blocking #2 (FIXED in `134a6488`):** Added `SessionRunContext.node_overrides` (`agent_executor.rs`, `session_driver.rs`) and `PluginRunScope.session_node_overrides` (`run_manager.rs`), pushing `OverrideLayer::Session` after `OverrideLayer::Project`; covered by `plugin_grants_integration.rs` section `4c`.
- **Feature Blocking #3 (FIXED in `134a6488`):** Added pure fail-closed `filter_skill_grant_sections(text, grants)` in `crates/flow-engine/src/library_inject.rs` to strip `<!-- prometheon:grant:<k> -->` blocks when ungranted and unwrap markers when granted (+ unit test).

## Deferred Non-Blocking Follow-Ups
1. `plugins/knowledge/brainTools.mjs:170` — `requireActionOrWrite` allows agents with `brain_write: true` to invoke `brain_undo`/`brain_clear` directly by name (omitted from `tools/list`). Tighten to `userAction`-only if needed.
2. `PROMETHEON_ATTEMPT` is not yet emitted by Rust daemon, so retry replacement in `brainState.mjs` stays dormant in real runs until wired.
3. `packages/canvas/src/plugins/knowledge/BrainPanel.tsx` — render `brain_clear` action errors inside the open `AlertDialog` as well.
4. `packages/canvas/src/workspace/ProjectAgentsOverridesView.tsx` — gate `deriveActivePluginGrants` on project-effective enablement / `trust_review.uses_grants`.
5. `packages/canvas/src/session/NewSessionModal.tsx` — include `project` / `project_all_agents` layers in the provenance badge.
6. Clear `FlowGraphUiMeta.requested_brain_write_node_ids` on future flow-approval endpoints; `SAVED_NODE_GRANTS` global static vs storing inside `PluginOffers`.

## Checked OK
- Hard constraints HC1–HC8 (`definitionRegistry.ts` defaults `brain_write: false`, zero plugin id in Rust prod code, zero credentials, strict HC6 & `PLUGUI-04` import boundaries, zero `unwrap`/`expect`/`unsafe` in prod Rust, workspace-only storage under `.prometheon/plugins/knowledge/brain/`).
- `DESIGN.md` compliance across `STATE-04` and `STATE-05` UI files (zero hex/neutral/dark:*/transition-all, `@prometheon/ui` primitives, `tabular-nums`, `AlertDialog` scoped Clear).
