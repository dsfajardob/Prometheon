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
  and no `Found N warnings` line, which is what `gate.sh` read. Since 1be985a0 on `dev` the gate
  runs the linter with `--deny-warnings`: a branch from before c1210a39 fails on these three
  until it merges `dev`.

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
- **H3 (2026-12-21):** EPC-012 `FTR-EVENTS` (`EVENTS-01..05`) + `FTR-INSPECT` (`INSPECT-01..05`) on `dev` at `45c6b6da` (**workspace schema `37`**; full `--rust` gate green at `63866117`, Vitest `1265/1265`, Carbon security/quality gateway `SHIP`). **Line B's B5 (`EXPORT`, `TIMELINE`, `SUMMARY`, `PROJECTDASH`, `CALENDAR`, `COMPARE`, `WALL`) is now unblocked!** What Line B gets when syncing `dev` into `lane-b`:
  - `WORKSPACE_SCHEMA_VERSION` is **37** (`36` = durable `events` scope/nesting columns + `invocations.final_text` & `log_blob_hash`; `37` = per-iteration `invocations` snapshot/CAS blob columns, `tool_calls` args/result size & `consult_invocation_id`, `invocation_tool_calls` & `consultation_messages` views). Any new migration on `lane-b` must number **38 or higher**.
  - Durable & ephemeral WebSocket routes `/ws/sessions/{id}`, `/ws/global`, `/ws/invocations/{id}` (`?since_seq=N` / `?after_seq=N` / `?tail=true`, `seq = 0` `EphemeralEvent`, `follow`/`unfollow`, `1013` lag cutoff + `onLagged` snapshot resync, HC2 secret-scrubbed event previews) and `@prometheon/domain` `createEventStreamClient`.
  - Read-only invocation endpoints `GET /api/invocations/{id}` (`InvocationDetailResponse`, wire-compatible superset of `InvocationRecord`), `GET /api/sessions/{id}/invocations` (`InvocationRecord[]` with optional `kind`, `session_id`, `turn_id`, `card_id`), and lazy `@prometheon/inspectors` `loadInvocationInspectorDrawer`.
- **H1 (2026-12-19):** EPC-014 Prompt Lab on `dev` at 5c1cc801 (schema 30). B0-03 is free.
- **H2 (2026-12-20):** EPC-008 Card completion (`BOARD`, `WORK`, `QA`, `DIFF`, `REVIEW`, `COMMENT`, `ADVICE`, `INTEGRATION`) on `dev` at `ff6bede5` (workspace schema `35`; full gate `--rust` green at `c38bcc04`, vitest 1253). Line B's B4 (`PREVIEW`, `RESULTS`) is unblocked. Includes `INTEGRATION-09` (`ed0f6cb5`, review fixes for selected `FollowUp` integration, `StoppedAtLimit`/`BlockedCards` delivery, `folder_id` HC2 secret scan + 160-char cap, transitive `verified_by`, `None`/`None` clean guard, `!is_integration` verdict guard, removed dead `qa-verdict.json` glob on `agent-qa-int`, normalized dedup key, `BoardView` integration drag/menu guard) and `card_review_integration.rs` wait fix.

## Checkpoint findings
- (none yet)

## Shared machine rules for Line B (2026-12-20, user directive; `RULES.md` has the section)
To paste into Line B's session:

> Line A changed the shared build setup on `dev` (user directive 2026-12-20). It holds for Line B from now on:
> 1. Run every gate as `/Users/davsatu313/Documents/Prometheon/scripts/orchestration/gate.sh <worktree> [--rust | --fast --task <ID>]`: the main checkout's copy, never a worktree's copy. It takes a lock: one full gate at a time across both lines (a second one prints `full gate lock: waiting for ...` and waits: do not stop it and do not start another), and at most two fast gates. Never set `GATE_NO_LOCK`.
> 2. Start one full gate at a time yourself; a sub-agent never starts a full gate.
> 3. Set no `CARGO_BUILD_JOBS`, `RUST_TEST_THREADS` or `GOMAXPROCS` for a gate: `gate.sh` caps its own threads (a full gate 8, a fast gate 4).
> 4. Dispatch sub-agents only through the main checkout's `scripts/orchestration/dispatch.sh` or `agy-run.sh`: they run every Antigravity run niced, with 4 build jobs, from a target folder seeded with compiled third-party crates. `dispatch.sh` adds `scripts/orchestration/agy-shared-machine.md` to every brief; in a prompt you write by hand, paste that file with `{ROOT}` = `/Users/davsatu313/Documents/Prometheon` and `{TASK}` = the worktree's folder name.
> 5. Sub-agents verify narrowly (their own test files and crates) and never run `gate.sh` or a workspace-wide `cargo` or `vitest` command; you run the gate.
> 6. Keep `target/wt-<worktree folder name>` as `CARGO_TARGET_DIR` (the default of `gate.sh` and `agy-run.sh`). Never delete `target/wt-SEED`, never run `cargo clean`, never share one target folder between worktrees.
> 7. Your next merge of `dev` into `lane-b` brings the same scripts into your worktree; rule 1 holds before and after it.

## Checkpoint M1 is merged into `dev` (2026-12-20, asked by the user)
- **Merged:** `dev` is at `a1bccaea` = `dev` + `lane-b@9efa0b1b`: B0 to B3 with M1 FIX-1 (`1382f1ba`), the cleanups that followed (`b8113de9`, `4d0aee28`) and the `BEGIN IMMEDIATE` fix (`01fcccf8`, `e8f7d51d`). No conflict. Full gate (`--rust`) green on the merged tree (vitest 1127, clippy, cargo test). Line A read M1 FIX-1 again (`6d72f6c9..a45cc491`): PASS.
- **One finding, fixed on `dev` in the gate, with a follow-up for Line B.** The first full gate was red on `library_routes_integration` and `storage_compat_integration`: `library_db.rs::resolve_plugins_dir` walks up from the running binary first, and every target folder is under the main checkout, so a worktree's tests read the main checkout's `plugins/` (it had `graph-rag`, not `knowledge`). `gate.sh` and `agy-run.sh` now export `FLOW_PLUGINS_DIR=<worktree>/plugins`. Follow-up (small, with your next daemon task): make the fallback try `CARGO_MANIFEST_DIR`'s ancestors before the executable's, or let a test name its plugins folder, so no test depends on the runner's environment.
- **To resume:** merge `dev` into `lane-b` (it brings the gate lock, the thread caps, the build seed and the plugins export; the seven shared machine rules above hold). Run gates only through the main checkout's `gate.sh`.
- **Schema steps:** `dev` is at 33 (yours: 32 ORPHANS, 33 PINS). EPC-008 takes **34 and 35** when it merges. Your next workspace schema step is **36 or later**; ask in "Questions for Line A" before you take one.
- **H2 is not delivered yet.** COMMENT is complete and gated in the EPC-008 epic (`fd2b7454`); INTEGRATION has 1 of 7 rows merged. Both reach `dev` with the epic. If PREVIEW or RESULTS (B4) can start on COMMENT alone (its wire types and the routes `/api/sessions/{id}/cards/{card_id}/comments`), say which rows in "Questions for Line A": Line A can then bring the epic as it stands onto `dev` before INTEGRATION ends.

## A test of yours that depends on how it is started (2026-12-20, no action needed to go on)

`orphan_cleanup_integration::failed_terminate_leaves_run_docs_and_scratch_intact_for_next_sweep`
fails with "missing live OS identity for caller process group leader" (line 846) when the leader
of the test's process group has exited: for example a gate started with `&` from a shell that
then returns. It passed in every gate started from a shell that stayed alive. Line A now starts
its gates that way (`RULES.md`). When you next touch that test, let it make its own process
group, or skip the check when the leader is gone, so it does not depend on the caller.

## 2026-12-24 — Line A review of lane-b before it merges into dev
- **EXPORT: BLOCK** until a fix round of findings 1-3 in `docs/plan/lane-b/reviews/EXPORT.md` (redaction gated on mime; `bundle --all` when the session "created" the repo; the cut excludes only local branch tips). Findings 4-8 are follow-ups. Fix on lane-b, then tell Line A; only the fix is reviewed again.
- RESULTS and PREVIEW (B4): **BLOCK narrowly** on findings 1-2 of `docs/plan/lane-b/reviews/B4-merge.md` (preview spawned with the whole daemon environment; check output stored unmasked); 3-10 are follow-ups.
- **Line A takes this fix round** (the five blocking findings) on `fix/lane-b-review`, cut from lane-b `10479acf`, touching only `preview_manager.rs`, `test_results_db.rs`, `session_export.rs`, `export_bundle.rs` and their tests; it then merges into dev and reaches lane-b at the next dev sync. Line B: do not fix these yourself, keep going with TIMELINE.
