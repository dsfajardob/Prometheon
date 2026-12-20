# Feature Review: `FTR-ORPHANS` (`ORPHANS-01..03`, EPC-018)

- **Branch:** `feature/EPC-018-ORPHANS` -> merged into `lane-b` (`759970da`)
- **Tasks:**
  - `ORPHANS-01` (`70f51105`, per-task contract review `PASS WITH FOLLOW-UPS`, gate exit **0**): `processes.rs`, `RunStatus::Interrupted`, `SessionEvent::OrphanProcessTerminated`, Specta bindings, exhaustive Rust/TS switches (`StatusBadge.tsx` warning tokens).
  - `ORPHANS-02` (`60f8ce56`, per-task process review `PASS WITH FOLLOW-UPS`, gate exit **0**): additive `ProcessRegistrySink` trait, pure `classify_tracked_process` & `command_basename`, HC2-clean `inspect_process_identity` & safe `terminate_process_group`, fail-closed `HeadlessHarnessAdapter` `Launching -> Running -> remove` lifecycle.
  - `ORPHANS-03` (`e032f262`, trim `b9809d7d`, per-task migration/reaper review `PASS WITH FOLLOW-UPS`, gate exit **0** with `GATE_ALLOW_LARGE=1`): idempotent `epc018_processes.sql`, `WORKSPACE_SCHEMA_VERSION` `30 -> 31` (workspace store only, HC8), `OrphanReaper` startup + 60s sweeps, `TimelineView.tsx` activity rendering, `apiClient.ts` `isTerminalRunEvent` handling `'Interrupted'`.
- **Polish & Test Stability Commits:**
  - `f736c5bd`: dropped `workspaces.evict()` and redundant `is_writable()` branch in `sweep_all()` (keeps live read-only pools open on 60s tick), logged `record_orphan_terminated_activity` warnings instead of aborting sweep, skipped scratch deletion on `get_run_status` `Err`, reused symlink-safe `session_storage::remove_run_docs`, disarmed `orphan_guard` only on `Ok(_)`.
  - `460e0b30`: waited for child `exec("sleep")` in `platform::tests::process_identity_test` (fixes fork-before-exec race under load), attached `ProcessTreeGuard`, added `// SAFETY:` comment.
- **Feature Review:** `PASS WITH FOLLOW-UPS` (fresh-context `research` sub-agent `5b0e88a9-4fe4-4c0d-83fc-972b63de526e`).
- **Full Gate (`gate.sh --rust` on `460e0b30` with `FLOW_PLUGINS_DIR`):** exit **0** (`tsc ok`, `oxlint ok`, `vitest 996/996`, `design token grep ok`, `definitions bundle ok`, `rustfmt ok`, `specta types ok`, `clippy ok`, `cargo test ok`).

## Ready for Line A Review (Contracts, Schema & Hook Edits)
- **Additive Contracts:** `RunStatus::Interrupted`, `TrackedProcessRecord`, `TrackedProcessState`, `OsProcessIdentity`, `OrphanSweepDecision` (`crates/flow-contracts/src/{processes,lib,export}.rs`, `packages/contracts/src/bindings.ts`), `SessionEvent::OrphanProcessTerminated` (`session_runtime.rs`), `ProcessRegistrySink` trait (`traits.rs`).
- **Workspace Schema:** `WORKSPACE_SCHEMA_VERSION` `30 -> 31` (`epc018_processes.sql`, idempotent, `<workspace>/.prometheon/store.db` only).
- **Hook Edits in Line A-owned Files:** `crates/flow-engine/src/session_engine/recovery.rs`, `crates/flow-daemon/src/{run_manager,db,lib,event_store}.rs`, `crates/flow-harnesses/src/{platform,runner,lib}.rs`, `packages/domain/src/{apiClient,spec002ApiClient}.ts` (`parseAgentOverride`, `parseFlowTurnDef`, `parseAgentToolName` untouched per `TEAM-11` advisory), `packages/ui/src/StatusBadge.tsx`, `packages/canvas/src/session/TimelineView.tsx`.

## M1 FIX-1 Addendum (`1382f1ba`: `f3bff578` + `bf47b2c5`)
- **Scope:** Eliminated live-run sweep races in `crates/flow-daemon/src/orphan_reaper.rs` (`ActiveRunsSource::Live` unioning `workspaces.active_run_ids()` + `run_manager.active_run_ids()` queried per workspace *after* candidate selection; `KeepActive` short-circuit before `inspect_process_identity`; cleanup events/counters gated on `resolve_tracked_process` returning `true`; compare-and-swap `UPDATE runs ... WHERE status IN ('Queued','Running')` *before* `RunStateChanged::Interrupted` + `remove_run_docs`; `failed_terminate_runs` skips `Interrupted` and protects docs/scratch when `terminate_process_group` fails).
- **Single Hook Edit:** `crates/flow-daemon/src/workspace_stores.rs:473` (`fn active_run_ids` -> `pub(crate) fn active_run_ids`, zero other edits).
- **New Tests (`crates/flow-daemon/tests/orphan_cleanup_integration.rs`, RED -> GREEN verified):**
  1. `sweep_all_preserves_run_registered_via_open_for_run_without_run_manager_handle`
  2. `sweep_all_preserves_run_started_mid_flight_after_sweep_began`
  3. `failed_terminate_leaves_run_docs_and_scratch_intact_for_next_sweep`
  4. `mid_sweep_deleted_process_and_terminal_run_emit_no_orphan_or_interrupted_events`
- **Review & Gate:** Fresh-context review (`c62b2e06`) `FIX` -> fix re-review **`PASS`**; `gate.sh --rust` on `lane-b@1382f1ba` exit **0** (`vitest 1125/1125`, `cargo test ok`).

## Post-M1 JOB 2 Module Cleanup (`b8113de9`: `ea0ce490` + `1c117cf4`)
- Extracted all 7 process-registry / crashed-run methods and `tracked_process_state_to_str` out of `crates/flow-daemon/src/db.rs` (`-184` lines) into `crates/flow-daemon/src/processes_db.rs` (`257` lines, `pub mod processes_db;` in `lib.rs`).
- Fixed `upsert_tracked_process` (`session_id = excluded.session_id` instead of `COALESCE`) and cached `(WorkspaceDb, Option<SessionId>)` in `WorkspaceProcessRegistry` across `Launching -> Running` upserts (`upsert_tracked_process_clears_session_id_column_to_null`, `workspace_process_registry_preserves_session_id_across_launching_to_running_upserts`).
- Fresh-context review (`673aaa7f`) `FIX` -> fix re-review **`PASS`**; `gate.sh --fast` exit **0**.

## Non-Blocking Follow-Ups
- `crates/flow-daemon/src/workspace_stores.rs:803-806` (out of scope): outdated v30 workspaces skipped by boot `OrphanReaper` still run `fail_orphaned_runs` (`Failed`) in `open_writable` instead of `interrupt_crashed_runs` (`Interrupted`).
- `packages/canvas/src/plugins/AgentPluginsSection.tsx:94` & `packages/canvas/src/workspace/FlowsTab.tsx:244`: non-exhaustive `===` terminal checks omit `'Interrupted'`.
- `crates/flow-contracts/src/processes.rs:70`: raw `String` `process_id` rather than a branded `ProcessId` newtype.
- `crates/flow-daemon/src/orphan_reaper.rs:282-291`: WAL-safe short-lived sweep writes persist to SQLite without pushing to `ro.event_store()`'s in-memory broadcast channel.
- ~~`crates/flow-daemon/src/orphan_reaper.rs:473-482`: `interrupt_crashed_runs` marks a run `Interrupted` even if `terminate_process_group` returned `Err`.~~ *(Fixed in `M1 FIX-1` `1382f1ba`.)*
- `crates/flow-harnesses/src/platform.rs:590`: Windows `inspect_process_identity` returns `pgid: None`, failing closed to `RetireIdentityMismatch` (Job Objects handle crash teardown on Windows; revisit in EPC-020).
- ~~`crates/flow-daemon/src/db.rs:692-702`: `COALESCE(excluded.session_id, processes.session_id)` can desync column vs `record_json` if a caller ever cleared `session_id`.~~ *(Fixed in JOB 2 `b8113de9`.)*
- `packages/canvas/src/session/TimelineView.tsx:30-38`: exported `formatOrphanProcessTerminatedActivity` unused in production (Rust formats persisted `turn.activity` entries).
- `crates/flow-daemon/tests/daemon_integration.rs:5537`: stale test name `orphaned_run_marked_failed_...` now asserts `RunStatus::Interrupted`.
