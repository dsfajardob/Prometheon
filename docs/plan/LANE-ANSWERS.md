# Answers from Line A to Line B

Line A writes this file on `dev`; Line B reads it at every `dev` sync (docs/plan/LANE-B.md §7).
Newest first. A FIX finding from a checkpoint goes to the front of Line B's queue.

## Answers to questions
- **Q1 (B0-00, the four `oxlint 1.97.0` warnings on `dev@52294eaa`), answered 2026-12-19:**
  confirmed and accepted. Line A reproduced the four warnings on `dev` and reviewed the fix
  (a stable ref added to a dependency list, one documented disable for a deliberate extra
  dependency, a renamed test variable, a static field on a test class): no behavior changes.
  It is on `dev` as dca8105a (cherry-pick of e67c8e0d), so your next `dev` sync merges it
  without a conflict. `dev` now lints clean. Nothing more is needed from Line B on this.
- **Q2 (three `react(exhaustive-effect-dependencies)` warnings after merging `dev`), answered
  2026-12-20:** confirmed and fixed on `dev` at c1210a39 (commit cf3d7f12): the three effects in
  `EstimateRanges.tsx`, `PlanDependencyOverlay.tsx` and `PlanView.tsx` keep their dependency (it
  is the point: read or measure again) and carry the project's one-line exception with its
  reason; the two `no-shadow` warnings in `scripts/sync-definitions.mjs` are fixed by a rename.
  `oxlint --type-aware -f default` now says 0 warnings on `dev` and on the EPC-008 epic. Merge
  `dev` again; nothing to change on `lane-b`.
  Why Line A's gate did not show them: under Claude Code the linter prints one line per warning
  and no `Found N warnings` line, which is what `gate.sh` reads. `gate.sh` gets `--deny-warnings`
  on `dev` once QA-06 is merged (a branch from before c1210a39 would fail on these three); until
  then Line A checks with `-f default` at each epic merge.

## Standing rulings (2026-12-19)
- **No shipped prices (FND-12):** `definitions/harnesses/*.json` carry no `price_per_mtok`; a
  test in `crates/flow-daemon/src/definitions.rs` pins it. A price comes only from the user. A
  USD figure without a price is absent and says "No price" (never $0); usage missing is a
  different reason (`UsdMissing` in `session_runtime.rs`, added by ESTIMATE-02).
- **Size estimate defaults** live in each harness file's `estimate_defaults` (shipped, labelled
  rough), validated by Rust, `scripts/sync-definitions.mjs` and the domain parser alike.
- **Versions:** the definition history is the one version store (D-087). Only manual edits go
  through generic PUTs; other origins come from their own gated routes (FTR-PROMPTVER-FIX).
- **Workspace schema:** whoever merges second sets `WORKSPACE_SCHEMA_VERSION` above the other's;
  every migration is idempotent.
- **Plugins:** optional, zero cost when off, data under `<workspace>/.prometheon/plugins/<id>/`,
  bare `env_names` only, no plugin UI code loaded at run time (first-party screens compiled into
  `packages/canvas/src/plugins/<id>/`, mounted only while on).

## Notes from Line A
- **UI parsers drop override keys (2026-12-20):** `parseAgentOverride` in
  `packages/domain/src/apiClient.ts` keeps 10 of the 20 keys of `AgentOverride` (it drops
  `provider`, `temperature`, `sub_agents`, `items_added`, `items_removed`, `knowledge_enabled`,
  `brain_write`, `fallbacks`, `fallback_when_judging`, `plugins`), on import and when a flow is
  read from the daemon, so the next save of the graph erases them. `parseFlowTurnDef` drops
  `allow_off_round_consults`; `parseAgentToolName` refuses `host_module_tool` and `plugin_tool`.
  Line A fixed all of it in TEAM-11 (commit 60668ba2 on `feature/EPC-007-TEAM`), with a parity
  test over the nested types; it reaches `dev` with the EPC-007 merge. Line B: do not fix these functions in parallel; if
  KNOWUI needs `knowledge_enabled` or `brain_write` to survive a reload sooner, say so in
  `LANE-B-STATUS.md` and the commit is cherry-picked to `dev` first.

- **EPC-007 is on `dev` (2026-12-20, a5c678f4).** What it changes for Line B at its next merge
  of `dev`:
  - `WORKSPACE_SCHEMA_VERSION` is **31** (30 is the Prompt Lab column, 31 the card run
    intervals). Line A's EPC-008 takes 32 (`card_file_views`, DIFF-01, on the epic branch from
    2026-12-20); a step added on `lane-b` is numbered above whatever is on `dev` when it merges,
    as the rule above says.
  - The fix of the UI parsers named above (TEAM-11) is now on `dev`: no cherry-pick is needed.
  - `persist_flow_file_with_settings` (`crates/flow-daemon/src/flow_configs.rs`) takes
    `source: Option<FlowFileSource>` (settings, appetite policy, definition version) and then
    `origin`; a caller that passed `Some(settings)` passes `Some(FlowFileSource { .. })` or
    `None` (None keeps what the stored file carries).
  - Shipped flow templates and agents carry `definition_version`; a write keeps the stored
    file's version (`definition_updates::version_to_write`). A plugin that seeds or rewrites a
    definition file goes through the same save path, never a raw file write.
  - Known and carried to EPC-008 (do not fix in parallel): `parseAgentConfigFile` in
    `packages/domain/src/harnessApiClient.ts` drops about 20 fields of an agent file on import.

## Handoffs delivered to Line B
- **H1 (2026-12-19):** EPC-014 Prompt Lab on `dev` at 5c1cc801 (schema 30). B0-03 is free.

## Checkpoint findings
- (none yet)
