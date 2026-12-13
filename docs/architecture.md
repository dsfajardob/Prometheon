# Prometheon System Architecture

> **Scope & Status:** This document describes the real, implemented architecture of Prometheon delivered in the **SPEC-001 vertical slice** on `feat/001-vertical-slice`. Features planned for later milestones (**SPEC-002** / **SPEC-003** — such as interactive PTY/`vt100`, ACP adapters, Bun/`uv` Coded Agent workers, and CodeMirror/3D/Video inspectors) are explicitly separated in [Scope Boundaries](#7-scope-boundaries-spec-001-vs-deferred-milestones) and detailed in [SPEC-001 Implementation Traceability](./spec-001-implementation.md).

---

## 1. High-Level System Architecture

Prometheon is a host-native, strictly typed flow orchestrator for CLI-based LLM harnesses. Everything is modeled as a **Flow**—a statically validated directed graph that supports bounded cycles via explicit `LoopController` nodes and `LoopBack` edges.

Both the **Tauri v2 Desktop Shell** (`crates/flow-tauri`) and standard **Desktop Web Browsers** render the exact same React 19 + Vite 7 workbench (`packages/canvas`) and communicate exclusively over local HTTP and WebSockets with `flow-daemon` (`crates/flow-daemon`).

```mermaid
flowchart TD
    subgraph UI["Frontend Workbench (React 19 + Vite 7 + React Flow v12)"]
        TauriWebView["Tauri v2 WebView Shell (crates/flow-tauri)"]
        Browser["Desktop Web Browser"]
        Canvas["@prometheon/canvas (FlowWorkbench, FlowCanvas, LazyInspectorHost)"]
        Domain["@prometheon/domain (useFlowGraphStore, useRunTelemetryStore, FlowApiClient)"]
        Plugins["Compile-Time Plugins (@prometheon/nodes, @prometheon/ui, lazy @prometheon/inspectors)"]

        TauriWebView -->|"injects __PROMETHEON_DAEMON_ORIGIN__"| Canvas
        Browser --> Canvas
        Canvas --> Domain
        Canvas --> Plugins
    end

    subgraph Daemon["Orchestration Daemon (crates/flow-daemon)"]
        Axum["Axum HTTP + WS Router (/api/flows, /api/runs, /api/runs/{id}/ws, /api/assets/{hash})"]
        RunMgr["RunManager + DaemonEventSink (33 ms LogCoalesceBuffer + Replay History)"]
        PersistCAS["PersistingAssetStore"]
        DaemonDb["DaemonDb (sqlx SQLite Pool)"]

        Axum --> RunMgr
        Axum --> DaemonDb
        Axum --> PersistCAS
        RunMgr --> DaemonDb
    end

    subgraph Engine["Execution Engine (crates/flow-engine)"]
        Validator["validate_flow (Port Compatibility + Tarjan SCC)"]
        LoopEval["evaluate_loop_break (6-Level Priority Evaluator)"]
        Coordinator["FlowCoordinator (Async Actor Scheduler + Semaphore Concurrency)"]

        Coordinator --> Validator
        Coordinator --> LoopEval
    end

    subgraph Adapters["Host-Native Isolation & Execution Adapters"]
        GitDriver["GitWorktreeDriver (crates/flow-git-cas)"]
        FsCas["FsAssetStore (crates/flow-git-cas)"]
        HarnessAdapter["HeadlessHarnessAdapter + ProcessTreeGuard (crates/flow-harnesses)"]
    end

    subgraph HostOS["Local Host OS Resources (Zero Docker / Zero Credentials)"]
        SQLite["SQLite WAL ({data_dir}/state.db)"]
        CasDisk["Immutable BLAKE3 CAS ({data_dir}/cas/blobs/{h0..2}/{h2..4}/{hash})"]
        GitRepo["Host Git Repos + Detached Worktrees ({data_dir}/worktrees/{run_id}/{node_id})"]
        CliProcs["Local OS User CLI Harnesses (claude, codex, agy, pi, hermes, fake-harness)"]
    end

    Domain -->|"HTTP JSON + WebSocket RunEvent Stream"| Axum
    TauriWebView -.->|"boots in-process on 127.0.0.1:0"| Axum
    RunMgr -->|"validates & executes"| Coordinator
    Coordinator -->|"RunEventSink::emit"| RunMgr
    Coordinator -->|"WorktreeDriver"| GitDriver
    Coordinator -->|"AssetStore"| PersistCAS
    Coordinator -->|"HarnessAdapter"| HarnessAdapter
    PersistCAS --> FsCas
    PersistCAS --> DaemonDb
    DaemonDb --> SQLite
    GitDriver -->|"worktree_leases"| SQLite
    GitDriver -->|"git worktree / hidden refs"| GitRepo
    GitDriver -->|"diff.patch"| PersistCAS
    FsCas -->|"0o444 blobs + reflink_or_copy"| CasDisk
    HarnessAdapter -->|"process_group(0) / Job Object"| CliProcs
    CliProcs -->|"reads .flow-inputs & edits checkout"| GitRepo
```

### Workspace Crate & Package Dependency Topology

| Layer | Rust Crates (`crates/`) | TypeScript Packages (`packages/`) |
| :--- | :--- | :--- |
| **Contracts** | `flow-contracts` (branded IDs, wire DTOs, traits, `specta` export) | `@prometheon/contracts` (`bindings.ts` + UI plugin contracts) |
| **Pure Core / Engine** | `flow-engine` (`validator`, `loop_eval`, `FlowCoordinator`) | `@prometheon/domain` (graph validator, Zustand stores, typed `FlowApiClient`, templates) |
| **Host Adapters / UI Modules** | `flow-git-cas` (CAS + Git worktrees + SQLite leases)<br>`flow-harnesses` (headless runner, parser, coalescer, OS process guard) | `@prometheon/ui` (stateless primitives)<br>`@prometheon/nodes` (Input, Harness, LoopController plugins)<br>`@prometheon/inspectors` (lazy DOM `@xterm/xterm` + diff/asset panel) |
| **Runtime Shells** | `flow-daemon` (Axum HTTP/WS + SQLite WAL + CLI)<br>`flow-tauri` (thin Tauri v2 desktop wrapper) | `@prometheon/canvas` (React Flow v12 workbench + Vite 7 shell) |

---

## 2. End-to-End Type Safety Pipeline

Prometheon maintains a **single source of truth** for wire types in Rust (`crates/flow-contracts`). Duplicate hand-written TypeScript wire definitions are banned across the entire workspace; even UI primitive packages (`@prometheon/ui`) alias `RunStatus`, `NodeRunStatus`, and `PortDataType` directly from `@prometheon/contracts`.

```mermaid
flowchart LR
    Rust["crates/flow-contracts/src/lib.rs (Branded Newtypes, NonZeroU32, Tagged Enums)"]
    Export["crates/flow-contracts/src/export.rs (specta v2 + specta-serde + Remapper)"]
    Bin["export-types CLI (--check mode)"]
    Bindings["packages/contracts/src/bindings.ts (Auto-Generated Contracts)"]
    Verify["pnpm run types:verify (scripts/verify-types.mjs)"]
    TS7["TypeScript 7 Native Build (tsc --build --checkers 4)"]
    Oxlint["Type-Aware Linter (oxlint --type-aware + oxlint-tsgolint@7)"]

    Rust --> Export
    Export --> Bin
    Bin -->|"types:export"| Bindings
    Bindings --> Verify
    Bin -.->|"byte-for-byte diff check"| Verify
    Verify --> TS7
    TS7 --> Oxlint
```

### Stage-by-Stage Guarantees

1. **Rust Compile-Time Safety (`crates/flow-contracts` & Workspace Crates):**
   - Branded `#[serde(transparent)]` Newtype wrappers (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`) and `std::num::NonZeroU32` (for `LoopPolicy::max_iterations`) prevent raw string/integer confusion and make zero-iteration loops unrepresentable.
   - `flow-contracts`, `flow-engine`, `flow-git-cas`, `flow-daemon`, `flow-tauri`, and all non-FFI modules of `flow-harnesses` enforce `#![forbid(unsafe_code)]` and `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]`.
   - Every core boundary is expressed as a trait in `crates/flow-contracts/src/traits.rs`: `WorktreeDriver`, `AssetStore`, `HarnessAdapter`, `NodeExecutor`, and `RunEventSink`.

2. **Deterministic `specta` v2 Export (`crates/flow-contracts/src/export.rs`):**
   - Pinned `specta = "=2.0.0-rc.29"`, `specta-serde = "=0.0.16"`, `specta-typescript = "=0.0.16"`, and `specta-util = "=0.0.16"` export all 36 registered contract types via `collect_types()` using `specta_serde::Format` so serde's externally tagged enum representation matches runtime JSON verbatim.
   - `specta_util::Remapper` remaps `serde_json::Number` to `specta_typescript::Number`, and explicit `#[specta(type = specta_typescript::Number)]` annotations on `u64`/`usize`/`f64` fields ensure clean JavaScript `number` types instead of `bigint` mismatches.
   - `crates/flow-contracts/src/bin/export_types.rs` supports both generation (`pnpm run types:export`) and CI drift checks (`--check`), invoked via `pnpm run types:verify` (`scripts/verify-types.mjs`).

3. **TypeScript 7 Native Compilation & Type-Aware Linting:**
   - `tsconfig.base.json` configures **TypeScript 7 (`typescript@7.1.1-rc`)** with `strict: true`, `noUncheckedIndexedAccess: true`, `exactOptionalPropertyTypes: true`, `isolatedDeclarations: true`, `verbatimModuleSyntax: true`, `noImplicitOverride: true`, `noFallthroughCasesInSwitch: true`, and `composite: true`.
   - Root `tsconfig.json` wires all 6 workspace packages via project references and compiles them in parallel with `pnpm exec tsc --build --checkers 4`.
   - `.oxlintrc.json` runs `oxlint --type-aware` backed by `oxlint-tsgolint@7`, enforcing `typescript/no-explicit-any`, `typescript/no-unsafe-type-assertion`, `typescript/no-floating-promises`, `typescript/no-misused-promises`, and `typescript/switch-exhaustiveness-check`.
   - At the HTTP/WebSocket boundary, `packages/domain/src/apiClient.ts` validates every incoming JSON payload with dedicated runtime parsers (`parseFlowGraph`, `parseRunDetailsResponse`, `parseRunEvent`, etc.) using zero `as` casts.

---

## 3. Functional Core / Imperative Shell Architecture

Prometheon isolates deterministic graph validation, loop termination logic, stream telemetry parsing, and state transitions in pure functions over immutable data, while confining all side effects (Git CLI, filesystem CAS, SQLite WAL, child process trees, HTTP/WS sockets, WebView lifecycles) to thin imperative adapters.

| Layer | Pure Functional Core | Imperative I/O Shell |
| :--- | :--- | :--- |
| **Graph & Scheduling** | `flow_engine::validate_flow`, `flow_engine::evaluate_loop_break`, `GraphTopology`, `SchedulerState` readiness/delivery transitions, `packages/domain/src/validation.ts` | `FlowCoordinator::execute_flow` (`tokio::task::JoinSet`, `Semaphore`, `CancellationToken`, event emission) |
| **Git & CAS** | `validate_blake3_hash`, `sharded_blob_path`, `sanitize_path_segment`, `validate_hidden_ref`, `parse_producer_node_from_ref`, `combine_diff_output`, `lease_id_for` | `FsAssetStore` (`tokio::fs`, `reflink_copy`), `GitWorktreeDriver` (`git -C` subprocesses + `repo_locks`), SQLite `worktree_leases` |
| **Harnesses & Streams** | `parse_telemetry_line`, `merge_quota_status`, `render_template`, `expand_request_templates`, `LogCoalesceBuffer` | `HeadlessHarnessAdapter` (`tokio::process::Command`), `platform::ProcessTreeGuard` (Unix `kill(-pgid)` / Win32 Job Objects), `spawn_log_coalescer` |
| **Daemon & Shell** | `error_to_http_parts`, `is_terminal_run_status`, `synthesize_replay_events`, `build_origin_init_script`, `resolve_data_dir`, `resolve_static_dir`, `resolve_initial_webview_url` | `DaemonDb` (`sqlx::SqlitePool`), Axum router + WebSocket handlers, `RunManager` task lifecycle, Tauri `WebviewWindowBuilder` |

### 3.1 Static Graph Validation (Rust & TypeScript Parity)

Both `crates/flow-engine/src/validator.rs::validate_flow` and `packages/domain/src/validation.ts::validateFlowGraph` implement identical pure graph validation rules and collect **all** detected `ValidationError` variants deterministically (rather than stopping on the first error):

1. **Structural Integrity:** Detects `DuplicateNodeId`, `DuplicateEdgeId`, `MissingNode`, and `MissingPort` (verifying `source_port` exists on `source_node.outputs` and `target_port` exists on `target_node.inputs`).
2. **Strict Port Type Compatibility:** Uses `PortDataType::is_compatible_with` (Rust) and `isPortCompatible` (TypeScript):
   - A connection is valid **if and only if** `source == target` or `target == PortDataType::Any`.
   - Concrete-to-concrete mismatches (e.g., `Text -> Workspace`) and widening violations (`Any -> Workspace`) produce `ValidationError::IncompatiblePortTypes`.
3. **`LoopBack` Target Invariant:** Every edge with `EdgeKind::LoopBack` MUST target a node whose `kind` is `NodeKind::LoopController` **and** whose target port declares `is_loop_feedback: true` (canonically port `feedback`). Violations emit `ValidationError::InvalidLoopBackTarget`.
4. **Tarjan SCC Unguarded Cycle Detection:**
   - Constructs a directed graph containing **only** `EdgeKind::Forward` edges (`LoopBack` edges are masked out).
   - Runs Tarjan's Strongly Connected Components algorithm (`petgraph::algo::tarjan_scc` in Rust; `findForwardCycles` in TypeScript).
   - Any SCC with `len > 1`, or any single-node SCC with a `Forward` self-loop, produces a deterministically sorted `ValidationError::UnguardedCycle { nodes }`.

Validation is enforced at **three** layers:
- **Interactive Canvas (`packages/domain/src/flowGraphStore.ts`):** `connectEdge()` runs `validateProposedEdge()` before mutating store edges, surfacing errors in `lastConnectionError` without adding invalid edges.
- **Daemon API (`crates/flow-daemon/src/routes.rs`):** `PUT /api/flows/{id}` rejects invalid graphs with `HTTP 422 Unprocessable Entity` and typed `ApiErrorResponse { code: "VALIDATION_FAILED", validation_errors }`.
- **Execution Engine (`crates/flow-engine/src/coordinator.rs`):** `FlowCoordinator::execute_flow()` re-validates every `FlowGraph` before emitting a single `RunEvent`.

### 3.2 Bounded Cycle Execution & 6-Level `evaluate_loop_break` Priority

After each loop body iteration completes and delivers feedback to `LoopController.feedback`, `FlowCoordinator` constructs an `ExecutionContext` (`iteration`, wall-clock `elapsed_ms`, accumulated `loop_tokens`, run-wide `run_tokens`, and worst-severity `QuotaStatus` across the iteration's body nodes) and calls the pure function `crates/flow-engine/src/loop_eval.rs::evaluate_loop_break`.

Conditions are evaluated in exact, deterministic priority order:

| Priority | Condition Checked | `BreakReason` Returned | Rollback on Break? |
| :---: | :--- | :--- | :---: |
| **1** | `policy.until_data` predicates in index order (`Equals`, `JsonPointerTruthy`, `NumberAtLeast`) | `DataConditionMet { predicate_index }` | No |
| **2** | `ctx.quota`: `QuotaStatus::Exhausted` **always** breaks; `QuotaStatus::Warning` breaks **iff** `policy.break_on_quota_warning == true` | `QuotaTriggered { status }` | **Yes** (if `Exhausted`) |
| **3** | `ctx.iteration >= policy.max_iterations.get()` (`NonZeroU32`) | `MaxIterationsReached` | No |
| **4** | `policy.max_duration_ms.is_some_and(\|max\| ctx.elapsed_ms >= max)` | `TimeoutReached` | **Yes** |
| **5** | `policy.max_loop_tokens.is_some_and(\|max\| ctx.loop_tokens.total() >= max)` | `LoopTokenBudgetReached` | No |
| **6** | `policy.max_run_tokens.is_some_and(\|max\| ctx.run_tokens.total() >= max)` | `RunTokenBudgetReached` | No |
| **—** | None of the above met | `None` (continue to `iteration + 1`) | No |

#### Iteration Checkpointing, Quota Rollback, and `FlowValue::Skip` Propagation

The sequence diagram below traces a bounded loop where iterations 1 and 2 succeed and checkpoint cleanly, iteration 3 hits `QuotaStatus::Exhausted` (e.g., HTTP 429), and `FlowCoordinator` atomically rolls back to `iter_2` before releasing the clean snapshot to downstream nodes:

```mermaid
sequenceDiagram
    participant LC as LoopController
    participant Coord as FlowCoordinator
    participant Harness as HeadlessHarnessAdapter
    participant Git as GitWorktreeDriver
    participant Post as Post-Loop Node

    LC->>Coord: Enter loop (iteration 0 -> 1)
    Note over LC,Post: exit & break_reason marked LoopDormantSkip (emit FlowValue::Skip) so Post stays idle
    Coord->>Git: acquire(run_id, body, base_snap, exclusive_handoff=false)
    Git-->>Coord: {data_dir}/worktrees/{run_id}/body
    Coord->>Harness: execute(iteration=1)
    Harness-->>Coord: exit_code=0, QuotaStatus::Healthy
    Coord->>Git: checkpoint(wt, "refs/flows/{run_id}/body/iter_1")
    Git-->>Coord: GitSnapshot(iter_1)
    Coord->>LC: LoopBack feedback (iter_1)
    LC->>LC: evaluate_loop_break() -> None (continue)
    Note over Coord: reset_loop_body_for_next_iteration() preserves static external inputs

    Coord->>Git: acquire(run_id, body, iter_1, exclusive_handoff=true)
    Git-->>Coord: reuses existing worktree + refreshes SQLite lease
    Coord->>Harness: execute(iteration=2)
    Harness-->>Coord: exit_code=0, QuotaStatus::Healthy
    Coord->>Git: checkpoint(wt, "refs/flows/{run_id}/body/iter_2")
    Git-->>Coord: GitSnapshot(iter_2)
    Coord->>LC: LoopBack feedback (iter_2)
    LC->>LC: evaluate_loop_break() -> None (continue)

    Coord->>Git: acquire(run_id, body, iter_2, exclusive_handoff=true)
    Coord->>Harness: execute(iteration=3)
    Harness-->>Coord: QuotaStatus::Exhausted (HTTP 429 / JSON quota envelope)
    Coord->>Git: rollback(wt, "refs/flows/{run_id}/body/iter_2")
    Note over Git: git reset --hard iter_2 && git clean -fd (no dirty iter_3 ref created)
    Coord-->>Coord: Mark body NodeRunStatus::RolledBack, emit iter_2 snapshot
    Coord->>LC: LoopBack feedback (iter_2) + QuotaStatus::Exhausted
    LC->>LC: evaluate_loop_break() -> QuotaTriggered(Exhausted)
    LC->>Coord: Emit LoopBreakTriggered(iter=3, rolled_back_to_ref=".../iter_2")
    Note over LC,Post: continue marked LoopDormantSkip (FlowValue::Skip); exit emits clean iter_2 GitSnapshot
    LC->>Post: Forward exit(GitSnapshot iter_2) + break_reason(JSON)
    Coord->>Git: release(run_id, body) on run completion
```

**`FlowValue::Skip` Propagation Semantics:**
- While a `LoopController` is running its loop body, its `exit` and `break_reason` outputs are held in `EdgeDelivery::LoopDormantSkip` (and emitted as `FlowValue::Skip`), preventing post-loop nodes from firing prematurely. Once the loop breaks, `continue` switches to `LoopDormantSkip` (`FlowValue::Skip`) so loop-body nodes do not re-trigger, while `exit` and `break_reason` publish fresh generations.
- For any non-loop `Harness` or `LoopController` node whose incoming `Forward` edges all resolve to `FlowValue::Skip`, `FlowCoordinator` marks the node `NodeRunStatus::Skipped` and propagates `FlowValue::Skip` on all output ports without acquiring worktrees or spawning subprocesses.

---

## 4. Host-Native Isolation & Zero-Credential Execution

### 4.1 Zero-Credential & Zero-Docker Design

Prometheon strictly forbids API key fields, secret vaults, OAuth token stores, `.env` credential loaders, and Docker containers:
- `HeadlessHarnessAdapter` (`crates/flow-harnesses/src/runner.rs`) executes local CLI binaries directly as the host OS user via `tokio::process::Command`, inheriting `PATH`, `HOME`/`USERPROFILE`, `SSH_AUTH_SOCK`, OS keychains, and active CLI subscriptions.
- Only scratch directories and run metadata are overridden per invocation: `TMPDIR`, `TEMP`, and `TMP` are pointed to `{data_dir}/runs/{run_id}/scratch/{node_id}`, and `FLOW_RUN_ID`, `FLOW_NODE_ID`, and `FLOW_ITERATION` are injected.
- Template arguments and prompts are expanded in a single non-recursive pass by `render_template()` (`crates/flow-harnesses/src/parser.rs`) so user inputs containing `{{...}}` are never re-evaluated.

### 4.2 Native Git Worktree Isolation & Crash-Safe Leases (`crates/flow-git-cas`)

Parallel flow branches execute concurrently against the same Git repository without colliding on files, indexes, or local branches:

- **Detached Worktree Creation:** `GitWorktreeDriver::acquire()` executes `git -C <repo_root> worktree add --detach <worktree_path> <base_ref>`, placing checkouts under `{data_dir}/worktrees/{safe_run}/{safe_node}` (where `sanitize_path_segment()` prevents path traversal and uses a 12-hex BLAKE3 suffix for unsafe identifiers).
- **Parent Environment Isolation:** Every `git` invocation clears `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, and `GIT_COMMON_DIR`, and sets `GIT_TERMINAL_PROMPT=0` so enclosing Git hooks or developer worktrees cannot hijack flow checkouts.
- **Per-Repository Metadata Mutex:** `GitWorktreeDriver` holds `repo_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>` keyed by canonical `repo_root`. Metadata-mutating operations (`worktree add`, `worktree remove --force`, `worktree prune`, `update-ref`) acquire the repository's async mutex, while concurrent harness file reads/writes run fully in parallel inside their own worktrees.
- **Hidden Ref Checkpointing:** `checkpoint()` validates the target ref with `validate_hidden_ref()` (explicitly forbidding `refs/heads/*`), stages all changes (`git add -A`), captures `git diff --cached --stat` + `git diff --cached` into CAS as `diff.patch` (`text/x-diff`), creates a detached commit (`-c user.name=Prometheon -c user.email=prometheon@local -c commit.gpgsign=false commit --no-verify --allow-empty`), and updates `refs/flows/{run_id}/{node_id}/iter_{n}` under the repo lock. Source repository local branches and working trees remain completely untouched.
- **Exclusive Handoff Reuse:** Within a single loop's sequential iterations (`iteration > 1`), `FlowCoordinator` passes `exclusive_handoff = true`, allowing `GitWorktreeDriver` to verify and reuse the existing worktree in-place while refreshing its SQLite lease TTL.
- **Crash-Safe SQLite `worktree_leases` & Boot Pruning:**
  - Schema (`crates/flow-git-cas/src/leases.rs`): `worktree_leases (id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms)` with indexes on `(run_id, node_id)` and `(expires_at_ms)` and default TTL `DEFAULT_LEASE_TTL_MS = 3_600_000` (1 hour).
  - Lease rows are persisted **before** `git worktree add --detach` is invoked (and cleaned up if `git worktree add` fails), guaranteeing that even an abrupt `SIGKILL` leaves a recoverable record.
  - On every run completion or cancellation, `FlowCoordinator::release_all_worktrees()` and `RunManager::sweep_leases_for_run()` invoke `worktree_driver.release()`, removing the checkout directory, running `git worktree prune`, and deleting the SQLite lease row.
  - On daemon startup (`start_daemon()`), `worktree_driver.prune_expired_leases()` automatically removes any expired leases or leases whose checkout directories no longer exist on disk.

### 4.3 Immutable BLAKE3 CAS & CoW Input Materialization

- **Sharded Storage Layout (`crates/flow-git-cas/src/cas.rs`):** `FsAssetStore` roots all blobs at `{data_dir}/cas/blobs/{h[0..2]}/{h[2..4]}/{hash}` and stages writes in `{data_dir}/cas/tmp/stage-{pid}-{nanos}-{seq}.tmp`.
- **Atomic Immutable Ingestion:** `put_file()` streams in 64 KiB chunks through `blake3::Hasher`, calls `sync_all()`, marks the staging file read-only (`0o444` on Unix; `readonly(true)` on Windows), and atomically renames it into the sharded path (deduplicating concurrent identical puts with zero staging leaks). `validate_blake3_hash()` strictly requires 64 lowercase ASCII hex digits on all read/materialize/HTTP paths to block path traversal.
- **CoW Input Materialization:** `AssetStore::materialize()` runs `reflink_copy::reflink_or_copy` inside `tokio::task::spawn_blocking` (zero-copy copy-on-write on APFS/Btrfs/XFS/ReFS with automatic copy fallback) and sets the destination writable (`0o644`) while keeping the CAS blob immutable (`0o444`). Before executing a harness node, `FlowCoordinator` materializes every `FlowValue::Asset` input into `{workdir}/.flow-inputs/{port_id}/{safe_filename}`.
- **Metadata & HTTP Range Streaming:** `PersistingAssetStore` (`crates/flow-daemon/src/db.rs`) wraps `FsAssetStore` and persists every `AssetHandle` into SQLite's `assets` table. `GET /api/assets/{hash}` serves blobs via `tower_http::services::ServeFile` with full HTTP `Range` (`206 Partial Content`) support, stored `Content-Type`, and `Cache-Control: public, max-age=31536000, immutable`.

### 4.4 Zero-Orphan Process-Tree Termination & 33 ms (~30 Hz) Log Coalescing

- **OS Process-Tree Guard (`crates/flow-harnesses/src/platform.rs`):**
  - This module is the **only** location in the entire Rust workspace that uses scoped `unsafe` OS FFI calls (`libc::kill` on Unix; `windows_sys` Job Object APIs on Windows).
  - **Unix (macOS / Linux):** `configure_process_group()` calls `Command::process_group(0)` so the harness child becomes leader of a new process group (`PGID == PID`). On cancellation, `terminate_process_tree()` sends `SIGTERM` to `-pgid`, waits up to `DEFAULT_GRACE_PERIOD_MS` (`1,500 ms`) polling both the child and `kill(-pgid, 0)` every 10 ms, and escalates to `SIGKILL` against `-pgid` (plus a 250 ms settle check) if any child or grandchild remains alive. `ProcessTreeGuard::drop` provides a final `SIGKILL` failsafe if dropped unexpectedly.
  - **Windows:** `ProcessTreeGuard::attach()` creates an anonymous Win32 Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` via `SetInformationJobObject` and assigns the spawned child via `AssignProcessToJobObject`. On cancellation, `terminate_process_tree()` requests shutdown, waits up to `grace_ms`, and calls `TerminateJobObject` + `CloseHandle`. Even if the daemon crashes, closing the OS handle terminates the entire descendant process tree automatically.
- **Streaming Telemetry Parser (`crates/flow-harnesses/src/parser.rs`):**
  - `parse_telemetry_line()` parses stdout and stderr line-by-line, recognizing token envelopes (`{"type":"usage", ...}`, `{"usage":{"input_tokens":..., "output_tokens":...}}`, OpenAI `prompt_tokens`/`completion_tokens`, and flat usage objects), structured quota envelopes (`{"type":"quota","status":"warning"|"exhausted", ...}`), and plain-text / error-envelope signals (`429` with digit-boundary detection, `rate_limit_exceeded`, `quota exhausted`, `subscription limit`, `quota warning`, `approaching limit`, `80% of quota`).
  - `merge_quota_status()` merges severity deterministically (`Exhausted > Warning > Healthy`) while preserving richer provider/reset metadata regardless of stdout/stderr arrival order.
- **33 ms (~30 Hz) Log Coalescing:**
  - `LOG_COALESCE_INTERVAL_MS = 33` caps WebSocket log frame emission at ~30 Hz without losing a single byte.
  - Available both as a standalone stream task (`flow_harnesses::spawn_log_coalescer`) and embedded inside `flow_daemon::run_manager::DaemonEventSink` via `LogCoalesceBuffer`. Buffered chunks are coalesced per `(NodeId, LogStream)` and flushed every 33 ms **and** synchronously before any non-log `RunEvent` (state transitions, telemetry, outputs, log seal, loop break) so causal ordering is always preserved.
- **Instance Isolation (`crates/flow-daemon/src/main.rs` & `lib.rs`):**
  - `flow-daemon` honors `--data-dir <PATH>` (`FLOW_DATA_DIR`), `--host`, `--port` (including `0` for OS-assigned ephemeral ports), `--max-concurrency`, and `--static-dir`. All state (`state.db`, `cas/`, `worktrees/`, `runs/`) resides exclusively under `{data_dir}`.

---

## 5. Frontend Micro-Module Architecture

Prometheon isolates frontend features as **compile-time `pnpm` workspace micro-modules** wired with TypeScript 7 project references (`composite: true`). **Module Federation and iframes are intentionally prohibited**—avoiding duplicate React/Zustand runtimes and preventing WebView WebGL context exhaustion.

### 5.1 Workspace Package Layout & `PluginRegistry`

| Package | Responsibility | Key Exports |
| :--- | :--- | :--- |
| `@prometheon/contracts` | Generated `specta` wire types + UI plugin interfaces | `bindings.ts`, `NodePlugin`, `InspectorPlugin`, `PluginRegistry`, `createPluginRegistry`, `CANONICAL_PORTS`, `isPortCompatible` |
| `@prometheon/domain` | Pure TS validation, decoupled stores, typed HTTP/WS client, starter flows | `validateFlowGraph`, `validateProposedEdge`, `useFlowGraphStore`, `useRunTelemetryStore`, `createFlowApiClient`, `createParallelFanOutFlow`, `createBoundedLoopFlow` |
| `@prometheon/ui` | Stateless design primitives using contract types directly | `Badge`, `Button`, `DrawerShell`, `ErrorBanner`, `Panel`, `PortPill`, `NodeStatusBadge`, `RunStatusBadge`, `QuotaStatusBadge`, `TokenChip` |
| `@prometheon/nodes` | Isolated starter `NodePlugin` cards & config editors | `inputNodePlugin`, `harnessNodePlugin` (`claude`/`codex`/`agy`/`pi`/`hermes`/`fake-harness` presets; zero credential fields), `loopControllerNodePlugin`, `STARTER_NODE_PLUGINS` |
| `@prometheon/inspectors` | Lazy-loaded inspector plugin + DOM `@xterm/xterm` & diff/asset panel | `.` entry (`nodeInspectorPlugin`, `STARTER_INSPECTOR_PLUGINS`, `AssetAndDiffPanel`), `./drawer` entry (`NodeInspectorDrawer`, `XtermLogViewer`) |
| `@prometheon/canvas` | React Flow v12 workbench shell, toolbar, origin resolver, Vite 7 build | `FlowWorkbench`, `FlowCanvas`, `LazyInspectorHost`, `WorkbenchToolbar`, `resolveApiBaseUrl`, `createDefaultPluginRegistry` |

`packages/canvas/src/registry.ts` assembles the typed `PluginRegistry` at compile time via `createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS)`, validating exhaustively that `Input`, `Harness`, and `LoopController` plugins are registered.

### 5.2 Decoupled Zustand Stores (`useFlowGraphStore` vs `useRunTelemetryStore`)

To keep React Flow canvas interactions smooth at 60 FPS even while multiple harnesses stream logs and token telemetry at 30 Hz, frontend state is split into two completely decoupled stores:

- **`useFlowGraphStore` (`packages/domain/src/flowGraphStore.ts`):**
  - Owns `flowId`, `name`, `description`, `nodes`, `edges`, `selectedNodeId`, `validationErrors`, `lastConnectionError`, and `isDirty`.
  - `FlowCanvas` subscribes **strictly** to `useFlowGraphStore` and **never** subscribes to `useRunTelemetryStore`.
  - Renders `Forward` edges as solid cyan lines (`#38bdf8`) and `LoopBack` edges as animated dashed amber lines (`#f59e0b`, `strokeDasharray: "6 4"`), auto-promoting connections targeted at `is_loop_feedback` ports to `LoopBack`.
- **`useRunTelemetryStore` (`packages/domain/src/runTelemetryStore.ts`):**
  - Owns `activeRunId`, `runStatus`, `runError`, `totalTokens`, `wsState`, and per-node maps `nodesById`, `logsByNodeId`, and `rolledBackRefByNodeId` indexed by `NodeId`.
  - Handles all 7 `RunEvent` variants exhaustively (`event satisfies never`), accumulates per-node `tokenUsage` across loop iterations while syncing run-wide `totalTokens`, and caps `logsByNodeId[nodeId]` to `MAX_LOG_LINES_PER_NODE = 2000` entries to bound memory.
  - Each memoized `PrometheonCanvasNode` card subscribes only to its own slice via `selectNodeRuntime(data.flowNode.id)`, and `LazyInspectorHost` subscribes only to `selectNodeRuntime(node.id)` and `selectNodeLogs(node.id)`.

### 5.3 Truly Lazy-Loaded Zero-WebGL `@xterm/xterm` Inspector

- **Split Package Exports (`packages/inspectors/package.json`):** Marked `"sideEffects": false` with two entry points:
  - `@prometheon/inspectors` (`src/index.ts`): exports `nodeInspectorPlugin` with `loadComponent: () => import('./NodeInspectorDrawer')` and pure diff/asset utilities—**never** statically importing `@xterm/xterm` or `@xterm/addon-fit`.
  - `@prometheon/inspectors/drawer` (`src/drawer.ts`): exposes `NodeInspectorDrawer` and `XtermLogViewer` directly for tests or explicit imports.
- **Lazy Mounting & Chunk Splitting:**
  - `FlowWorkbench` only renders `LazyInspectorHost` when `selectedNode !== null`.
  - `LazyInspectorHost` (`packages/canvas/src/LazyInspectorHost.tsx`) caches `React.lazy(() => plugin.loadComponent())` in a module-level `lazyInspectorCache` keyed by plugin ID and wraps it in `<Suspense>`.
  - `packages/canvas/vite.config.ts` isolates `@xterm/` into a dedicated async `xterm` bundle chunk (separate from `xyflow` and `react-vendor`), so `@xterm/xterm` is never downloaded or parsed until a user opens the inspector.
- **Zero-WebGL DOM Terminal (`packages/inspectors/src/XtermLogViewer.tsx`):**
  - Instantiates `@xterm/xterm`'s default DOM renderer with `@xterm/addon-fit` (zero WebGL addons), writes incremental chunks via `writtenCountRef` with ANSI color coding (`Stdout` default, `Stderr` red `\x1b[31m`, `System` cyan `\x1b[36m`), disposes `Terminal` and `ResizeObserver` on unmount/node switch, and falls back to an accessible `<pre role="log">` plain-text viewer in headless/restricted DOM environments.

---

## 6. Tauri v2 / Browser 100% Parity

`crates/flow-tauri` is intentionally a thin native WebView wrapper containing **zero** `#[tauri::command]` handlers and **zero** orchestration logic:

1. **In-Process Ephemeral Daemon Boot (`crates/flow-tauri/src/lib.rs`):**
   - Resolves an isolated `data_dir` using `resolve_data_dir()`: `FLOW_DATA_DIR` env override → OS `app.path().app_data_dir()` → `{temp_dir}/prometheon-data`.
   - Discovers built SPA assets via `static_dir_candidates()` + `resolve_static_dir()` (checking bundled resource `dist`/`canvas-dist`/root and ancestor `packages/canvas/dist` directories containing `index.html`).
   - Boots `flow_daemon::start_daemon()` in-process bound strictly to `127.0.0.1:0` (`DEFAULT_MAX_CONCURRENCY = 4`).
2. **Pre-Script Origin Injection:**
   - Generates `window.__PROMETHEON_DAEMON_ORIGIN__ = "<escaped-origin>";` via `build_origin_init_script()` (escaping `"`, `\`, `<`, `>`, `&`, control chars, U+2028, and U+2029) and attaches it to `WebviewWindowBuilder::initialization_script()` before any page script executes.
   - When built static UI exists (`has_static_dir == true`), opens `WebviewUrl::External(daemon_origin)` directly at `1440x900` (`DEFAULT_WINDOW_WIDTH` × `DEFAULT_WINDOW_HEIGHT`). Otherwise opens `WebviewUrl::App("index.html")` (Vite `devUrl` `http://127.0.0.1:5173` in dev mode, or bundled `crates/flow-tauri/web-shell/index.html` diagnostic shell).
   - `crates/flow-tauri/capabilities/default.json` grants only minimal `"core:default"` window permissions for `"main"`.
3. **Graceful Exit Cleanup:**
   - Stores `RunningDaemon` in `ManagedDaemon`; on `tauri::RunEvent::Exit`, `shutdown_managed_daemon()` calls `running.shutdown()`, cancelling active runs, killing child process trees, releasing Git worktree leases, stopping Axum, and closing the SQLite WAL pool.
4. **Unified Frontend Origin Resolution (`packages/canvas/src/origin.ts`):**
   - `resolveApiBaseUrl()` resolves the daemon origin in deterministic priority order:
     1. `globalThis.__PROMETHEON_DAEMON_ORIGIN__` (Tauri WebView injected ephemeral loopback origin)
     2. `import.meta.env.VITE_API_BASE_URL` (explicit build/environment override)
     3. `window.location.origin` (Browser mode over `http:`/`https:`, ignoring `file:`, `tauri:`, `about:`, `tauri.localhost`, and `null`)
     4. `http://127.0.0.1:3000` default fallback (with Vite dev server proxying `/api` with `ws: true` to `FLOW_DAEMON_ORIGIN ?? http://127.0.0.1:3000`).

---

## 7. Scope Boundaries (SPEC-001 vs Deferred Milestones)

| Capability Area | Implemented in SPEC-001 (`feat/001-vertical-slice`) | Deferred to SPEC-002 / SPEC-003 |
| :--- | :--- | :--- |
| **Node Kinds** | `Input`, `Harness`, `LoopController` | Coded Agent (Bun TS / `uv` Python JSON-RPC workers), pure Code transforms, Router nodes (SPEC-002) |
| **Harness Transports** | `HeadlessHarnessAdapter` (piped stdout/stderr, JSON/text telemetry parser, process-tree cleanup) | Interactive `portable-pty` / ConPTY + `vt100` emulation, `agent-client-protocol` (ACP) adapter (SPEC-002) |
| **Asset Viewers (Inspector)** | Lazy DOM `@xterm/xterm` live log viewer, unified Git diff stat/patch preview, inline text asset preview & CAS download links | CodeMirror 6 editor/diff viewer, React Three Fiber `.glb`/`.gltf` 3D viewer, HTML5 Range `<video>` / image media viewers (SPEC-003) |
| **Packaging & Ops** | Embedded `flow-daemon` in `flow-tauri` + standalone `flow-daemon` CLI + Vite 7 SPA bundle | Signed installers (`.dmg`, `.msi`, `.AppImage`), CAS garbage collection / hidden ref pruning policies (SPEC-003) |

For file-level traceability and test verification of every SPEC-001 requirement, see [`docs/spec-001-implementation.md`](./spec-001-implementation.md).
