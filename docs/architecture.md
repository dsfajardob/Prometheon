# Prometheon System Architecture

> **Scope & Status:** This document describes the real, implemented architecture of Prometheon delivered across **SPEC-001** (bounded-cycle DAG/loop orchestration engine, Git worktrees, BLAKE3 CAS, headless CLI runner, 30 Hz WebSocket telemetry, and Tauri v2/Browser parity) and **SPEC-002** (`feat/002-projects-flows-agents`: folder-backed Project workspaces, Clean Repo Guarantee, versioned Project Specifications, 3-layer deterministic system prompt composition, host CLI provider discovery across 6 CLIs, Global + Project Agent Profiles, and two seeded Base Flows with runnable `Single Agent Flow`). Deferred **SPEC-003+** capabilities—such as multi-turn `Software Team Flow` execution, `CustomProgram` (`uv run` Python / Bun TS) coded-agent workers, interactive PTY/`vt100` and ACP adapters, and CodeMirror/3D/Video inspectors—are explicitly separated in [Scope Boundaries](#7-scope-boundaries-spec-001-and-spec-002-vs-deferred-spec-003). For HTTP/WS contracts and SQLite DDL, see [`docs/api-reference.md`](./api-reference.md); for SPEC-001 traceability, see [`docs/spec-001-implementation.md`](./spec-001-implementation.md).

---

## 1. High-Level System Architecture

Prometheon is a host-native, strictly typed flow orchestrator for CLI-based LLM harnesses (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`). Low-level graphs are modeled as **Flows**—statically validated directed graphs supporting bounded cycles via explicit `LoopController` nodes and `LoopBack` edges. Layered on top of this engine in SPEC-002 are **folder-backed Project Workspaces**, **Agent Profiles**, and **Base Flows** (`Single Agent Flow` and `Software Team Flow`) that compile down into validated `FlowGraph` executions while keeping user folders strictly clean.

Both the **Tauri v2 Desktop Shell** (`crates/flow-tauri`) and standard **Desktop Web Browsers** render the exact same React 19 + Vite 7 workbench (`packages/canvas`) and communicate exclusively over local HTTP and WebSockets with `flow-daemon` (`crates/flow-daemon`).

```mermaid
flowchart TD
    subgraph UI["Frontend Workbench (React 19 + Vite 7 + React Flow v12)"]
        TauriWebView["Tauri v2 WebView Shell (crates/flow-tauri)"]
        Browser["Desktop Web Browser"]
        Canvas["@prometheon/canvas (FlowWorkbench, AppSidebar, ProjectHomePage, ProjectWorkspaceView, BaseFlowCanvas, FlowCanvas)"]
        Domain["@prometheon/domain (useProjectStore, useAgentRosterStore, useFlowGraphStore, useRunTelemetryStore, FlowApiClient, Spec002ApiClient)"]
        Plugins["Compile-Time Plugins (@prometheon/nodes, @prometheon/ui, lazy @prometheon/inspectors)"]

        TauriWebView -->|"injects __PROMETHEON_DAEMON_ORIGIN__"| Canvas
        Browser --> Canvas
        Canvas --> Domain
        Canvas --> Plugins
    end

    subgraph Daemon["Orchestration Daemon (crates/flow-daemon)"]
        Axum["Axum HTTP + WS Router (SPEC-001 /flows, /runs, /assets + SPEC-002 /providers, /projects, /specs, /agents)"]
        RunMgr["RunManager + ProjectWorkdirHarnessAdapter + DaemonEventSink (33 ms Coalescer)"]
        FolderProbe["folder_probe (Canonicalize, Ephemeral Write Probe, Git Branch, Atomic Spec Copy)"]
        PersistCAS["PersistingAssetStore"]
        DaemonDb["DaemonDb + projects_db (sqlx SQLite Pool, 11 WAL Tables)"]

        Axum --> RunMgr
        Axum --> DaemonDb
        Axum --> FolderProbe
        Axum --> PersistCAS
        RunMgr --> DaemonDb
    end

    subgraph Engine["Execution Engine (crates/flow-engine)"]
        Validator["validate_flow (Port Compatibility + Tarjan SCC)"]
        LoopEval["evaluate_loop_break (6-Level Priority Evaluator)"]
        ProjectRules["project_rules (3-Layer Prompt Composer, Binding & Agent Validators, Single Agent Graph Builder)"]
        Coordinator["FlowCoordinator (Async Actor Scheduler + Semaphore Concurrency)"]

        Coordinator --> Validator
        Coordinator --> LoopEval
        Axum --> ProjectRules
    end

    subgraph Adapters["Host-Native Isolation & Execution Adapters"]
        GitDriver["GitWorktreeDriver (crates/flow-git-cas)"]
        FsCas["FsAssetStore (crates/flow-git-cas)"]
        HarnessAdapter["HeadlessHarnessAdapter + ProcessTreeGuard (crates/flow-harnesses)"]
        CliDetect["HostCliProviderDetector (PATH + 1500 ms --version Probe + 30 s Cache)"]
    end

    subgraph HostOS["Local Host OS Resources (Zero Docker / Zero Credentials)"]
        SQLite["SQLite WAL ({FLOW_DATA_DIR}/state.db)"]
        CasDisk["Immutable BLAKE3 CAS ({FLOW_DATA_DIR}/cas/blobs/...)"]
        GitRepo["Detached Git Worktrees ({FLOW_DATA_DIR}/worktrees/...) & Project root_path Deliverable Sink"]
        CliProcs["Local OS User CLI Harnesses (claude, codex, agy, pi, hermes, opencode, fake fixtures)"]
    end

    Domain -->|"HTTP JSON + WebSocket RunEvent Stream"| Axum
    TauriWebView -.->|"boots in-process on 127.0.0.1:0"| Axum
    Axum -->|"CliProviderDetector"| CliDetect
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
    CliDetect -->|"--version probes"| CliProcs
    HarnessAdapter -->|"process_group(0) / Job Object"| CliProcs
    CliProcs -->|"writes deliverables into worktree or project root_path"| GitRepo
    FolderProbe -->|"probes folder & atomic Copy to project"| GitRepo
```

### Workspace Crate & Package Dependency Topology

| Layer | Rust Crates (`crates/`) | TypeScript Packages (`packages/`) |
| :--- | :--- | :--- |
| **Contracts** | `flow-contracts`: `lib.rs` (SPEC-001 branded IDs, `FlowValue`, `LoopPolicy`, `RunEvent`), `projects_agents.rs` (SPEC-002 prefixed ULIDs, `Project`, `LinkedFolder`, `ProjectSpec*`, `FlowTemplate`, `ProjectFlowBinding`, `CliProviderId`, `DetectedProvider`, `OutputContract`, `AgentRuntimeConfig`, `AgentProfile`, `ApiErrorEnvelope`, `ComposedSystemPrompt`), `traits.rs` (`WorktreeDriver`, `AssetStore`, `HarnessAdapter`, `NodeExecutor`, `RunEventSink`, `CliProviderDetector`), `export.rs` (`specta` v2 export) | `@prometheon/contracts`: `bindings.ts` (81 auto-generated TS types), `plugins.ts` (`NodePlugin`, `InspectorPlugin`, `PluginRegistry`), `projectsAgents.ts` (`FLOW_TEMPLATE_SINGLE_AGENT`, `FLOW_TEMPLATE_SOFTWARE_TEAM`, `DEFAULT_CORE_INSTRUCTION`, `ALL_CLI_PROVIDER_IDS`, `ALL_EFFORT_LEVELS`, `ALL_OUTPUT_KINDS`, `getOutputContractKind`) |
| **Pure Core / Engine** | `flow-engine`: `validator.rs`, `loop_eval.rs`, `coordinator.rs` (`FlowCoordinator`), `project_rules.rs` (`is_effectively_empty_instruction`, `estimate_token_count`, `compose_system_prompt`, `render_agent_main_prompt`, `is_safe_relative_path`, `validate_asset_output_subdir`, `validate_agent_profile_fields`, `evaluate_flow_binding`, `build_single_agent_flow_graph`) | `@prometheon/domain`: `validation.ts`, `loopGroups.ts`, `templates.ts`, `agentFormRules.ts`, `apiClient.ts` (`FlowApiClient`), `spec002ApiClient.ts` (`Spec002ApiClient`, `Spec002ApiError`), `navigationStore.ts`, `flowGraphStore.ts`, `runTelemetryStore.ts`, `projectStore.ts` (`useProjectStore`), `agentRosterStore.ts` (`useAgentRosterStore`) |
| **Host Adapters / UI Modules** | `flow-git-cas`: `cas.rs` (BLAKE3 CAS + `reflink_copy`), `worktree.rs` (detached Git worktrees + hidden refs), `leases.rs` (SQLite leases)<br>`flow-harnesses`: `runner.rs` (`HeadlessHarnessAdapter`), `parser.rs`, `coalescer.rs`, `platform.rs` (OS process-tree guard), `provider_detect.rs` (`HostCliProviderDetector`, `extract_version_line`, `build_cli_invocation_args`) | `@prometheon/ui`: stateless primitives (`Badge`, `Button`, `DrawerShell`, `ErrorBanner`, `Panel`, `PortPill`, status badges, `TokenChip`, plus SPEC-002 `IdenticonAvatar`, `NativeSelect`, `PromptTextarea`, `FieldErrorText`)<br>`@prometheon/nodes`: SPEC-001 node plugins (`Input`, `Harness`, `LoopController`, `LoopPackageContainer`) + SPEC-002 components (`AgentCard`, `AgentProfileForm`, `BaseFlowSlotNode`, `BaseFlowTerminalNode`)<br>`@prometheon/inspectors`: lazy DOM `@xterm/xterm` + diff/asset panel |
| **Runtime Shells** | `flow-daemon`: `db.rs` (SQLite WAL + `PersistingAssetStore`), `migrations/0002_projects_agents.sql`, `projects_db.rs`, `folder_probe.rs`, `routes.rs`, `projects_routes.rs` (`spec002_router`), `error.rs` (`DaemonError`, `Spec002ApiError`), `run_manager.rs` (`RunManager`, `ProjectWorkdirHarnessAdapter`), `main.rs` CLI<br>`flow-tauri`: thin Tauri v2 desktop wrapper | `@prometheon/canvas`: `FlowWorkbench`, `AppSidebar` (with folder-backed Project switcher + Global Agent Library shortcut), `WorkspacePages`, `FlowCanvas`, `WorkbenchToolbar`, `LazyInspectorHost`, plus SPEC-002 `workspace/` views (`ProjectHomePage`, `ProjectWorkspaceView`, `FlowsTab`, `AgentsTab`, `SpecsTab`, `InstructionTab`, `FoldersTab`, `BaseFlowCanvas`) |

---

## 2. End-to-End Type Safety Pipeline

Prometheon maintains a **single source of truth** for wire types in Rust (`crates/flow-contracts/src/lib.rs` and `crates/flow-contracts/src/projects_agents.rs`). Duplicate hand-written TypeScript wire definitions are banned across the entire workspace; even UI primitive packages (`@prometheon/ui`) alias contract types directly from `@prometheon/contracts`.

```mermaid
flowchart LR
    Rust["crates/flow-contracts (lib.rs + projects_agents.rs: Branded IDs, NonZeroU32, Tagged Enums)"]
    Export["crates/flow-contracts/src/export.rs (specta v2 + specta-serde + Remapper: 80 Registered Types)"]
    Bin["export-types CLI (--check mode)"]
    Bindings["packages/contracts/src/bindings.ts (81 Auto-Generated TS Types)"]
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
   - Branded `#[serde(transparent)]` Newtype wrappers cover both SPEC-001 (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`) and SPEC-002 prefixed Crockford Base32 ULID identifiers (`ProjectId` `prj_...`, `FlowTemplateId` `flw_...`, `AgentId` `agt_...`, `SpecId` `spc_...`), while `std::num::NonZeroU32` enforces non-zero loop caps (`LoopPolicy::max_iterations`) and positive agent invocation budgets (`InvocationBudgets::timeout_secs`, `max_turns`).
   - `flow-contracts`, `flow-engine`, `flow-git-cas`, `flow-daemon`, `flow-tauri`, and all non-FFI modules of `flow-harnesses` (including `provider_detect.rs`) enforce `#![forbid(unsafe_code)]` and `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]`.
   - Every core boundary is expressed as a trait in `crates/flow-contracts/src/traits.rs`: `WorktreeDriver`, `AssetStore`, `HarnessAdapter`, `NodeExecutor`, `RunEventSink`, and `CliProviderDetector`.

2. **Deterministic `specta` v2 Export (`crates/flow-contracts/src/export.rs`):**
   - Pinned `specta = "=2.0.0-rc.29"`, `specta-serde = "=0.0.16"`, `specta-typescript = "=0.0.16"`, and `specta-util = "=0.0.16"` register all **80 contract types** (36 SPEC-001 + 44 SPEC-002) via `collect_types()` and emit **81 TypeScript type exports** (including remapped `serde_json::Value`) using `specta_serde::Format`.
   - `specta_serde::Format` mirrors both SPEC-001 externally tagged enums (`FlowValue`, `NodeKind`, `RunEvent`, `BreakReason`) and SPEC-002 internally tagged discriminated unions (`OutputContract` with `#[serde(tag = "kind", rename_all = "snake_case")]` and `AgentRuntimeConfig` with `#[serde(tag = "runtime_kind", rename_all = "snake_case")]`) verbatim in TypeScript.
   - `specta_util::Remapper` remaps `serde_json::Number` to `specta_typescript::Number`, and explicit `#[specta(type = specta_typescript::Number)]` annotations on `u64`, `usize`, `f64`, and signed `i64` `*_utc_ms` timestamp fields (`created_at_utc_ms`, `updated_at_utc_ms`) ensure clean JavaScript `number` types without `bigint` mismatches.
   - `crates/flow-contracts/src/bin/export_types.rs` supports both generation (`pnpm run types:export`) and CI drift checks (`--check`), invoked via `pnpm run types:verify` (`scripts/verify-types.mjs`).

3. **TypeScript 7 Native Compilation & Type-Aware Linting:**
   - `tsconfig.base.json` configures **TypeScript 7 (`typescript@7.1.1-rc`)** with `strict: true`, `noUncheckedIndexedAccess: true`, `exactOptionalPropertyTypes: true`, `isolatedDeclarations: true`, `verbatimModuleSyntax: true`, `noImplicitOverride: true`, `noFallthroughCasesInSwitch: true`, and `composite: true`.
   - Root `tsconfig.json` wires all 6 workspace packages via project references and compiles them in parallel with `pnpm exec tsc --build --checkers 4`.
   - `.oxlintrc.json` runs `oxlint --type-aware` backed by `oxlint-tsgolint@7`, enforcing `typescript/no-explicit-any`, `typescript/no-unsafe-type-assertion`, `typescript/no-floating-promises`, `typescript/no-misused-promises`, and `typescript/switch-exhaustiveness-check`.
   - At the HTTP/WebSocket boundary, both `packages/domain/src/apiClient.ts` (SPEC-001) and `packages/domain/src/spec002ApiClient.ts` (SPEC-002) validate every incoming JSON payload and error envelope (`ApiErrorResponse` / `ApiErrorEnvelope`) with dedicated runtime parsers using zero `as` casts.

---

## 3. Functional Core / Imperative Shell Architecture

Prometheon isolates deterministic graph validation, loop termination logic, stream telemetry parsing, prompt composition, agent/flow-binding rules, and state transitions in pure functions over immutable data, while confining all side effects (Git CLI, filesystem probing/CAS, SQLite WAL, child process trees, HTTP/WS sockets, WebView lifecycles) to thin imperative adapters.

| Layer | Pure Functional Core | Imperative I/O Shell |
| :--- | :--- | :--- |
| **Graph & Scheduling (SPEC-001)** | `flow_engine::validate_flow`, `flow_engine::evaluate_loop_break`, `GraphTopology`, `SchedulerState` readiness/delivery transitions, `packages/domain/src/validation.ts`, `packages/domain/src/loopGroups.ts` | `FlowCoordinator::execute_flow` (`tokio::task::JoinSet`, `Semaphore`, `CancellationToken`, event emission) |
| **Projects, Prompts & Agents (SPEC-002)** | `flow_engine::project_rules` (`is_effectively_empty_instruction`, `estimate_token_count`, 3-layer `compose_system_prompt`, `render_agent_main_prompt`, `is_safe_relative_path`, `validate_asset_output_subdir`, `validate_agent_profile_fields`, `evaluate_flow_binding`, `build_single_agent_flow_graph`), `flow_harnesses::provider_detect` (`extract_version_line`, `build_cli_invocation_args`), TS parity in `packages/domain/src/agentFormRules.ts` (`isEffectivelyEmptyInstruction`, `validateAgentDraft`, `mapApiErrorsToFields`) & `packages/canvas/src/workspace/BaseFlowCanvas.tsx` (`buildBaseFlowTopology`) | `HostCliProviderDetector` (`PATH` lookup, `1500 ms` `--version` subprocess probes, `30 s` `RwLock` TTL cache), `folder_probe` (`canonicalize`, ephemeral write-probe file, `git rev-parse`, `atomic_write_spec_to_project`), `projects_db` (`sqlx` transactions across 6 SPEC-002 tables), `projects_routes` (`spec002_router`), `ProjectWorkdirHarnessAdapter` (`RunManager::start_run_with_workdir`) |
| **Git & CAS** | `validate_blake3_hash`, `sharded_blob_path`, `sanitize_path_segment`, `validate_hidden_ref`, `parse_producer_node_from_ref`, `combine_diff_output`, `lease_id_for` | `FsAssetStore` (`tokio::fs`, `reflink_copy`), `GitWorktreeDriver` (`git -C` subprocesses + `repo_locks`), SQLite `worktree_leases` |
| **Harnesses & Streams** | `parse_telemetry_line`, `merge_quota_status`, `render_template`, `expand_request_templates`, `LogCoalesceBuffer` | `HeadlessHarnessAdapter` (`tokio::process::Command`), `platform::ProcessTreeGuard` (Unix `kill(-pgid)` / Win32 Job Objects), `spawn_log_coalescer` |
| **Daemon & Shell** | `error_to_http_parts`, `is_terminal_run_status`, `synthesize_replay_events`, `folder_access_mode_*`, `project_spec_status_*`, `build_origin_init_script`, `resolve_data_dir`, `resolve_static_dir`, `resolve_initial_webview_url` | `DaemonDb` (`sqlx::SqlitePool`), Axum router + WebSocket handlers, `RunManager` task lifecycle, Tauri `WebviewWindowBuilder` |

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

### 3.3 Project Workspaces, Clean Repo Guarantee, 3-Layer Prompt Composition & Base Flows (SPEC-002)

#### Mental Model & Clean Repo Guarantee

SPEC-002 introduces a strict separation between **user deliverables** and **orchestrator state**:

1. **`root_path` is strictly a deliverable sink:** A Project points to any existing writable local directory (`root_path`), whether it is a **Git repository** or a **plain Non-Git folder** (e.g., an asset or research directory). Prometheon **never** creates hidden `.prometheon/` directories, config files, or database files inside `root_path`.
2. **`{FLOW_DATA_DIR}` owns all orchestrator state:** SQLite WAL tables (`projects`, `project_linked_folders`, `project_specs`, `project_spec_versions`, `agent_profiles`, `project_flow_bindings` from `crates/flow-daemon/migrations/0002_projects_agents.sql`), immutable BLAKE3 CAS blobs, run scratch directories, and execution logs live exclusively under `{FLOW_DATA_DIR}`.
3. **Zero-Artifact Folder Probing (`crates/flow-daemon/src/folder_probe.rs`):** `inspect_folder()` canonicalizes the path, verifies directory metadata, checks real OS write capability via a unique temp probe file (created and immediately unlinked, leaving zero files behind), and detects the active Git branch via isolated `git -C <dir> rev-parse --abbrev-ref HEAD` (with a 2-second timeout and cleared `GIT_*` parent variables). Non-Git directories succeed identically with `git_branch: None` (rendered with a `Non-Git` badge in `ProjectHomePage`, `ProjectWorkspaceView`, and `AppSidebar`).
4. **Explicit `"Copy to project"` Spec Export:** Project specifications and their append-only Markdown version history (`v1`, `v2`, ...) stay in SQLite until the user explicitly invokes `POST /api/specs/{id}/copy-to-project`. Only then does `atomic_write_spec_to_project()` stage the selected Markdown version through a sibling temporary file (`write_all` -> `sync_all` -> atomic `rename`) into `{root_path}/docs/product-spec.md`.
5. **Non-Destructive Project Deletion:** `DELETE /api/projects/{id}` removes SQLite metadata and cascades linked folders, specs, bindings, and project-scoped agents without deleting or modifying any file inside `root_path`.

#### Deterministic 3-Layer System Prompt Composition & Single Agent Flow Execution

When launching `Single Agent Flow` (`POST /api/projects/{id}/flows/flw_single_agent/runs`), `projects_routes::run_project_flow` validates the brief (or selected non-archived Project Spec), verifies slot readiness via `evaluate_flow_binding()`, and invokes pure functions in `crates/flow-engine/src/project_rules.rs` and `crates/flow-harnesses/src/provider_detect.rs`:

1. **3-Layer System Prompt (`compose_system_prompt`):** Always assembled in exact order and joined by `\n\n`:
   - **Layer 1 (`PromptPartOrigin::AgentSystem`):** `agent.runtime.system_prompt.trim()` (included when non-empty).
   - **Layer 2 (`PromptPartOrigin::ProjectInstruction`):** `project.core_instruction.trim()` — **automatically omitted** when `is_effectively_empty_instruction()` returns `true` (i.e., the Markdown contains only whitespace and the three seeded headings `## Global rules`, `## Architecture guidelines`, `## Working with the folders`).
   - **Layer 3 (`PromptPartOrigin::ProjectFolders`):** Always appended deterministic Markdown summary of `root_path`, `asset_output_subdir`, and every entry in `linked_folders` (with `ReadWrite`/`ReadOnly` access, `[primary output]`, optional `git_branch`, and description).
2. **Single-Pass Main Prompt (`render_agent_main_prompt`):** Expands `{{brief}}`, `{{requirement}}`, `{{project.name}}`, `{{project.root_path}}`, `{{iteration}}`, and `{{max_iterations}}` in a single non-recursive pass so substituted user text containing `{{...}}` is never re-expanded.
3. **Credential-Free CLI Arguments & Flow Graph Compilation:** `build_cli_invocation_args()` maps `provider`, `model`, `effort`, composed system prompt, and rendered task prompt into clean provider-specific flags (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`), and `build_single_agent_flow_graph()` produces a validated SPEC-001 2-node `FlowGraph` (`input_brief -> worker`).
4. **Deliverable Sink Redirection (`ProjectWorkdirHarnessAdapter`):** `resolve_target_workdir()` selects `{root_path}/{asset_output_subdir}` (when `output_contract.kind() == OutputKind::Asset` and `asset_output_subdir != "."`) or `root_path` directly, verifies writability, and executes via `RunManager::start_run_with_workdir()`. `ProjectWorkdirHarnessAdapter` redirects only `req.workdir` to the project folder while keeping `req.scratch_dir`, `req.log_file`, SQLite run records, and CAS blobs strictly isolated inside `{FLOW_DATA_DIR}`.

```mermaid
flowchart LR
    subgraph DataDir["Orchestrator Private State ({FLOW_DATA_DIR})"]
        ProjMeta["Project Record (root_path, asset_output_subdir, linked_folders)"]
        CoreInstr["Project Core Instruction (core_instruction Markdown)"]
        SpecStore["Versioned Specs (project_specs + project_spec_versions)"]
        AgentProf["Worker AgentProfile (CliHarness: provider, model, effort, prompts)"]
        RunState["SQLite Run Telemetry + Scratch/Logs + BLAKE3 CAS"]
    end

    subgraph PureCore["Pure Functional Core (flow-engine + flow-harnesses)"]
        Compose["compose_system_prompt (1. AgentSystem -> 2. Non-Empty ProjectInstruction -> 3. ProjectFolders)"]
        RenderMain["render_agent_main_prompt (Single-Pass: brief, requirement, project vars)"]
        CliArgs["build_cli_invocation_args (Credential-Free Provider Flags)"]
        BuildGraph["build_single_agent_flow_graph (input_brief -> worker FlowGraph)"]

        Compose --> CliArgs
        RenderMain --> CliArgs
        Compose --> BuildGraph
        RenderMain --> BuildGraph
        CliArgs --> BuildGraph
    end

    subgraph ExecShell["Execution Shell (flow-daemon + flow-harnesses)"]
        WorkdirAdapt["RunManager::start_run_with_workdir (ProjectWorkdirHarnessAdapter)"]
        HostCli["Local OS CLI Harness (claude / codex / agy / pi / hermes / opencode)"]
        WorkdirAdapt --> HostCli
    end

    subgraph CleanFolder["User Workspace Folder (Git Repo or Non-Git Directory)"]
        RootSink["Project root_path (or {root_path}/{asset_output_subdir} for Asset)"]
        CopiedSpec["{root_path}/docs/product-spec.md (Explicit Copy to project only)"]
    end

    AgentProf --> Compose
    AgentProf --> RenderMain
    CoreInstr -->|"omitted if default headings only"| Compose
    ProjMeta --> Compose
    ProjMeta --> RenderMain
    SpecStore -->|"active non-archived spec or brief"| RenderMain
    SpecStore -.->|"POST /api/specs/{id}/copy-to-project (atomic rename)"| CopiedSpec
    BuildGraph --> WorkdirAdapt
    HostCli -->|"writes code, docs, or assets directly"| RootSink
    HostCli -->|"30 Hz logs, tokens, scratch, CAS blobs"| RunState
```

#### Two Seeded Base Flows & Role-Slot Compatibility (`BaseFlowCanvas`)

Every Project automatically seeds bindings for two immutable `FlowTemplate` blueprints (`seeded_flow_templates()`):

- **`Single Agent Flow` (`flw_single_agent`, runnable in SPEC-002):** 1 required slot (`worker`, accepts any `OutputKind`) wired from Brief/Spec input to the Project Root deliverable sink.
- **`Software Team Flow` (`flw_software_team`, SPEC-003 preview topology):** 4 required role slots with strict `OutputKind` enforcement (`spec_writer -> Text`, `planner -> Data`, `developer -> Code`, `qa_reviewer -> Verdict`) and a visual dashed amber `Review Loop` edge from `qa_reviewer` back to `developer`. Users can bind and persist agents on all four slots in SPEC-002 (receiving `422 incompatible_output_contract` on mismatches), while launching `flw_software_team` is intentionally guarded until SPEC-003 (`runnable_in_current_tier: false`, returning `422 flow_not_runnable`).

```mermaid
flowchart LR
    subgraph SingleFlow["Single Agent Flow (flw_single_agent — Runnable in SPEC-002)"]
        SA_In["Brief / Spec Input"]
        SA_Worker["1. Worker Agent (Any OutputKind)"]
        SA_Out["Project Root Folder Assets (root_path / asset_output_subdir)"]
        SA_In --> SA_Worker --> SA_Out
    end

    subgraph TeamFlow["Software Team Flow (flw_software_team — Preview Topology, Execution in SPEC-003)"]
        ST_In["Brief / Spec"]
        ST_Spec["1. Spec Writer (Required: Text)"]
        ST_Plan["2. Planner (Required: Data)"]
        ST_Dev["3. Developer (Required: Code)"]
        ST_QA["4. QA Reviewer (Required: Verdict)"]
        ST_Out["Project Repo"]

        ST_In --> ST_Spec --> ST_Plan --> ST_Dev --> ST_QA --> ST_Out
        ST_QA -.->|"Review Loop (SPEC-003)"| ST_Dev
    end
```

---

## 4. Host-Native Isolation & Zero-Credential Execution

### 4.1 Zero-Credential & Zero-Docker Design

Prometheon strictly forbids API key fields, secret vaults, OAuth token stores, `.env` credential loaders, and Docker containers:
- `HostCliProviderDetector` (`crates/flow-harnesses/src/provider_detect.rs`) discovers all 6 supported CLI providers (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`) solely by scanning executable files on `PATH` (or injected test search paths) and running `<binary> --version` concurrently with a `1500 ms` timeout (`DEFAULT_PROBE_TIMEOUT_MS`), orphan-free `ProcessTreeGuard` cleanup, and a `30 s` in-memory cache (`DEFAULT_CACHE_TTL_SECS`, bypassable via `GET /api/providers?refresh=true`). It never reads or stores API keys, tokens, or auth config files.
- `HeadlessHarnessAdapter` (`crates/flow-harnesses/src/runner.rs`) executes local CLI binaries directly as the host OS user via `tokio::process::Command`, inheriting `PATH`, `HOME`/`USERPROFILE`, `SSH_AUTH_SOCK`, OS keychains, and active CLI subscriptions.
- Only scratch directories and run metadata are overridden per invocation: `TMPDIR`, `TEMP`, and `TMP` are pointed to `{data_dir}/runs/{run_id}/scratch/{node_id}`, and `FLOW_RUN_ID`, `FLOW_NODE_ID`, and `FLOW_ITERATION` are injected.
- Template arguments and prompts are expanded in a single non-recursive pass by `render_template()` (`crates/flow-harnesses/src/parser.rs`) and `render_agent_main_prompt()` (`crates/flow-engine/src/project_rules.rs`) so user inputs containing `{{...}}` are never re-evaluated.
- Both `HarnessNode` config editors and `AgentProfileForm` enforce zero credential inputs at the UI layer, disable uninstalled CLI providers in the selector, and mark existing agents whose CLI disappeared from `PATH` with an amber `"CLI Missing"` warning.

### 4.2 Native Git Worktree Isolation & Crash-Safe Leases (`crates/flow-git-cas`)

Parallel flow branches execute concurrently against the same Git repository without colliding on files, indexes, or local branches:

- **Detached Worktree Creation:** `GitWorktreeDriver::acquire()` executes `git -C <repo_root> worktree add --detach <worktree_path> <base_ref>`, placing checkouts under `{data_dir}/worktrees/{safe_run}/{safe_node}` (where `sanitize_path_segment()` prevents path traversal and uses a 12-hex BLAKE3 suffix for unsafe identifiers).
- **Parent Environment Isolation:** Every `git` invocation clears `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, and `GIT_COMMON_DIR`, and sets `GIT_TERMINAL_PROMPT=0` so enclosing Git hooks or developer worktrees cannot hijack flow checkouts.
- **Per-Repository Metadata Mutex:** `GitWorktreeDriver` holds `repo_locks: Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>` keyed by canonical `repo_root`. Metadata-mutating operations (`worktree add`, `worktree remove --force`, `worktree prune`, `update-ref`) acquire the repository's async mutex, while concurrent harness file reads/writes run fully in parallel inside their own worktrees.
- **Hidden Ref Checkpointing:** `checkpoint()` validates the target ref with `validate_hidden_ref()` (explicitly forbidding `refs/heads/*`), stages all changes (`git add -A`), captures `git diff --cached --stat` + `git diff --cached` into CAS as `diff.patch` (`text/x-diff`), creates a detached commit (`-c user.name=Prometheon -c user.email=prometheon@local -c commit.gpgsign=false commit --no-verify --allow-empty`), and updates `refs/flows/{run_id}/{node_id}/iter_{n}` under the repo lock. Source repository local branches and working trees remain completely untouched.
- **Run Branches:** A plain run publishes its work as `prometheon/run-<8 hex>[/<node>]` (listed as `result_branches`); a session's step runs publish none, since their work goes onto the session's branch (and a card's). The app never deletes `prometheon/run-*` branches that earlier sessions left: list them with `git branch --list 'prometheon/run-*'` and remove one with `git branch -D <name>`.
- **Exclusive Handoff Reuse:** Within a single loop's sequential iterations (`iteration > 1`), `FlowCoordinator` passes `exclusive_handoff = true`, allowing `GitWorktreeDriver` to verify and reuse the existing worktree in-place while refreshing its SQLite lease TTL.
- **Crash-Safe SQLite `worktree_leases` & Boot Pruning:**
  - Schema (`crates/flow-git-cas/src/leases.rs`): `worktree_leases (id, run_id, node_id, repo_root, worktree_path, pid, created_at_ms, expires_at_ms)` with indexes on `(run_id, node_id)` and `(expires_at_ms)` and default TTL `DEFAULT_LEASE_TTL_MS = 3_600_000` (1 hour).
  - Lease rows are persisted **before** `git worktree add --detach` is invoked (and cleaned up if `git worktree add` fails), guaranteeing that even an abrupt `SIGKILL` leaves a recoverable record.
  - On every run completion or cancellation, `FlowCoordinator::release_all_worktrees()` and `RunManager::sweep_leases_for_run()` invoke `worktree_driver.release()`, removing the checkout directory, running `git worktree prune`, and deleting the SQLite lease row.
  - On daemon startup (`start_daemon()` / `start_daemon_with_detector()`), `worktree_driver.prune_expired_leases()` automatically removes any expired leases or leases whose checkout directories no longer exist on disk.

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
  - `flow-daemon` honors `--data-dir <PATH>` (`FLOW_DATA_DIR`), `--host`, `--port` (including `0` for OS-assigned ephemeral ports), and `--static-dir`. How many agents run at once is the `concurrency` app setting (`/api/settings/concurrency`), live; a run's branches stay under its global cap. All orchestrator state (`state.db`, `cas/`, `worktrees/`, `runs/`) resides exclusively under `{data_dir}`.

---

## 5. Frontend Micro-Module Architecture

Prometheon isolates frontend features as **compile-time `pnpm` workspace micro-modules** wired with TypeScript 7 project references (`composite: true`). **Module Federation and iframes are intentionally prohibited**—avoiding duplicate React/Zustand runtimes and preventing WebView WebGL context exhaustion.

### 5.1 Workspace Package Layout & `PluginRegistry`

| Package | Responsibility | Key Exports |
| :--- | :--- | :--- |
| `@prometheon/contracts` | Generated `specta` wire types, UI plugin interfaces, SPEC-002 constants & helpers | `bindings.ts` (81 types), `NodePlugin`, `InspectorPlugin`, `PluginRegistry`, `createPluginRegistry`, `CANONICAL_PORTS`, `isPortCompatible`, `FLOW_TEMPLATE_SINGLE_AGENT`, `FLOW_TEMPLATE_SOFTWARE_TEAM`, `DEFAULT_CORE_INSTRUCTION`, `ALL_CLI_PROVIDER_IDS`, `ALL_EFFORT_LEVELS`, `ALL_OUTPUT_KINDS`, `getOutputContractKind` |
| `@prometheon/domain` | Pure TS validation, SPEC-002 agent form rules, decoupled Zustand stores, cast-free HTTP/WS clients, starter flows & loop groups | `validateFlowGraph`, `validateProposedEdge`, `agentFormRules.ts` (`isEffectivelyEmptyInstruction`, `validateAgentDraft`, `mapApiErrorsToFields`), `useFlowGraphStore`, `useRunTelemetryStore`, `useNavigationStore`, `useProjectStore`, `useAgentRosterStore`, `createFlowApiClient`, `createSpec002ApiClient`, `Spec002ApiError`, `createParallelFanOutFlow`, `createBoundedLoopFlow`, `loopGroups.ts` |
| `@prometheon/ui` | Stateless design primitives using contract types directly | `Badge`, `Button`, `DrawerShell`, `ErrorBanner`, `Panel`, `PortPill`, `NodeStatusBadge`, `RunStatusBadge`, `QuotaStatusBadge`, `TokenChip`, plus SPEC-002 `IdenticonAvatar` (`computeIdenticonCells`), `NativeSelect`, `PromptTextarea`, `FieldErrorText` |
| `@prometheon/nodes` | Isolated starter `NodePlugin` cards & config editors + SPEC-002 Agent & Base Flow nodes | `inputNodePlugin`, `harnessNodePlugin`, `loopControllerNodePlugin`, `LoopPackageContainer`, `STARTER_NODE_PLUGINS`, plus SPEC-002 `AgentCard`, `AgentProfileForm`, `BaseFlowSlotNode`, `BaseFlowTerminalNode`, `agentHelpers.ts` |
| `@prometheon/inspectors` | Lazy-loaded inspector plugin + DOM `@xterm/xterm` & diff/asset panel | `.` entry (`nodeInspectorPlugin`, `STARTER_INSPECTOR_PLUGINS`, `AssetAndDiffPanel`), `./drawer` entry (`NodeInspectorDrawer`, `XtermLogViewer`) |
| `@prometheon/canvas` | React Flow v12 workbench shell, sidebar navigation, SPEC-002 Project Workspace UI, Vite 7 build | `FlowWorkbench`, `AppSidebar`, `WorkspacePages`, `FlowCanvas`, `LazyInspectorHost`, `WorkbenchToolbar`, `resolveApiBaseUrl`, `createDefaultPluginRegistry`, plus SPEC-002 `ProjectHomePage`, `ProjectWorkspaceView`, `FlowsTab`, `AgentsTab`, `SpecsTab`, `InstructionTab`, `FoldersTab`, `BaseFlowCanvas` (`buildBaseFlowTopology`) |

`packages/canvas/src/registry.ts` assembles the typed `PluginRegistry` at compile time via `createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS)`, validating exhaustively that `Input`, `Harness`, and `LoopController` plugins are registered.

### 5.2 Decoupled Zustand Stores

To keep React Flow canvas interactions and workspace tabs smooth at 60 FPS even while multiple harnesses stream logs and token telemetry at 30 Hz, frontend state is split into strictly decoupled stores:

- **`useFlowGraphStore` (`packages/domain/src/flowGraphStore.ts`):**
  - Owns `flowId`, `name`, `description`, `nodes`, `edges`, `selectedNodeId`, `validationErrors`, `lastConnectionError`, and `isDirty`.
  - `FlowCanvas` subscribes **strictly** to `useFlowGraphStore` and **never** subscribes to `useRunTelemetryStore`.
  - Renders `Forward` edges as solid cyan lines (`#38bdf8`) and `LoopBack` edges as animated dashed amber lines (`#f59e0b`, `strokeDasharray: "6 4"`), auto-promoting connections targeted at `is_loop_feedback` ports to `LoopBack`.
- **`useRunTelemetryStore` (`packages/domain/src/runTelemetryStore.ts`):**
  - Owns `activeRunId`, `runStatus`, `runError`, `totalTokens`, `wsState`, and per-node maps `nodesById`, `logsByNodeId`, and `rolledBackRefByNodeId` indexed by `NodeId`.
  - Handles all 7 `RunEvent` variants exhaustively (`event satisfies never`), accumulates per-node `tokenUsage` across loop iterations while syncing run-wide `totalTokens`, and caps `logsByNodeId[nodeId]` to `MAX_LOG_LINES_PER_NODE = 2000` entries to bound memory.
  - Each memoized `PrometheonCanvasNode` card subscribes only to its own slice via `selectNodeRuntime(data.flowNode.id)`, `LazyInspectorHost` subscribes only to `selectNodeRuntime(node.id)` and `selectNodeLogs(node.id)`, and `AppSidebar`'s isolated `WatchLiveIndicator` subscribes strictly to `runStatus === 'Running'`.
- **`useProjectStore` (`packages/domain/src/projectStore.ts`):**
  - Owns folder-backed `projects`, `activeProjectId`, `activeTab` (`flows` | `agents` | `specs` | `instruction` | `folders`), `specs`, `includeArchivedSpecs`, `activeSpecDetail`, `projectFlows`, and mapped inline `fieldErrors` from `Spec002ApiError`.
  - Drives `ProjectHomePage`, the 5-tab `ProjectWorkspaceView` (`FlowsTab`, `AgentsTab`, `SpecsTab`, `InstructionTab`, `FoldersTab`), `BaseFlowCanvas`, and the sidebar `WORKSPACES` switcher.
- **`useAgentRosterStore` (`packages/domain/src/agentRosterStore.ts`):**
  - Owns host-detected `providers` (`GET /api/providers` with `refresh=true` support), Global + Project `agents`, referentially stable scope selectors, case-insensitive unique copy duplication, and inline `409`/`422` field error mapping (`duplicate_name`, `unsupported_effort`, `agent_in_use`).
- **`useNavigationStore` (`packages/domain/src/navigationStore.ts`):**
  - Owns top-level page routing (`home`, `dashboard`, `watch`, `agents`, `library`, `flows`) and sidebar collapse state.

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
   - Resolves an isolated `data_dir` using `resolve_data_dir()`: `FLOW_DATA_DIR` env override -> OS `app.path().app_data_dir()` -> `{temp_dir}/prometheon-data`.
   - Discovers built SPA assets via `static_dir_candidates()` + `resolve_static_dir()` (checking bundled resource `dist`/`canvas-dist`/root and ancestor `packages/canvas/dist` directories containing `index.html`).
   - Boots `flow_daemon::start_daemon()` in-process bound strictly to `127.0.0.1:0`, serving the exact same SPEC-001 and SPEC-002 HTTP/WS APIs as standalone browser mode.
2. **Pre-Script Origin Injection:**
   - Generates `window.__PROMETHEON_DAEMON_ORIGIN__ = "<escaped-origin>";` via `build_origin_init_script()` (escaping `"`, `\`, `<`, `>`, `&`, control chars, U+2028, and U+2029) and attaches it to `WebviewWindowBuilder::initialization_script()` before any page script executes.
   - When built static UI exists (`has_static_dir == true`), opens `WebviewUrl::External(daemon_origin)` directly at `1440x900` (`DEFAULT_WINDOW_WIDTH` x `DEFAULT_WINDOW_HEIGHT`). Otherwise opens `WebviewUrl::App("index.html")` (Vite `devUrl` `http://127.0.0.1:5421` in dev mode, or bundled `crates/flow-tauri/web-shell/index.html` diagnostic shell).
   - `crates/flow-tauri/capabilities/default.json` grants only minimal `"core:default"` window permissions for `"main"`.
3. **Graceful Exit Cleanup:**
   - Stores `RunningDaemon` in `ManagedDaemon`; on `tauri::RunEvent::Exit`, `shutdown_managed_daemon()` calls `running.shutdown()`, cancelling active runs, killing child process trees, releasing Git worktree leases, stopping Axum, and closing the SQLite WAL pool.
4. **Unified Frontend Origin Resolution (`packages/canvas/src/origin.ts`):**
   - `resolveApiBaseUrl()` resolves the daemon origin in deterministic priority order:
     1. `globalThis.__PROMETHEON_DAEMON_ORIGIN__` (Tauri WebView injected ephemeral loopback origin)
     2. `import.meta.env.VITE_API_BASE_URL` (explicit build/environment override)
     3. `window.location.origin` (Browser mode over `http:`/`https:`, ignoring `file:`, `tauri:`, `about:`, `tauri.localhost`, and `null`)
     4. `http://127.0.0.1:8421` default fallback (with Vite dev server proxying `/api` with `ws: true` to `FLOW_DAEMON_ORIGIN ?? http://127.0.0.1:8421`).

---

## 7. Scope Boundaries (SPEC-001 and SPEC-002 vs Deferred SPEC-003)

| Capability Area | Implemented in SPEC-001 + SPEC-002 | Deferred to SPEC-003+ |
| :--- | :--- | :--- |
| **Projects, Specs & Clean Repo Guarantee** | Folder-backed Projects with Git + Non-Git parity (`folder_probe`), Clean Repo Guarantee (`root_path` = deliverable sink, `{FLOW_DATA_DIR}` = SQLite/CAS/logs), linked folders (`ReadWrite`/`ReadOnly`), Project Core System Instruction with empty-heading detection & `> 8,000` char token-budget warning, append-only versioned Project Specs (`v1`, `v2`, ...) with explicit atomic `"Copy to project"` -> `{root_path}/docs/product-spec.md`, 5-tab `ProjectWorkspaceView` & `ProjectHomePage` | Native OS directory-picker dialog bridge (currently direct path input with live server validation), multi-repo cross-project artifact linking |
| **Providers & Agent Profiles** | Host-native CLI discovery across 6 CLIs (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`) via `HostCliProviderDetector` (`1500 ms` `--version` probe, `30 s` cache, `Refresh CLIs`), static model/effort catalogs + custom free-text models, Global & Project-scoped `AgentProfile` CRUD (`409` case-insensitive uniqueness, `409 agent_in_use` delete protection, `422` effort/provider/path-traversal validation), deterministic `IdenticonAvatar`, `AgentCard`, `AgentProfileForm` (zero credentials) | `CustomProgram` Python (`uv run`) & Bun TypeScript JSON-RPC coded-agent workers (wire variant reserved in `AgentRuntimeConfig`, rejected with `422 unsupported_runtime_kind` in SPEC-002), dynamic Skills & MCP library registry population |
| **Flows & Execution Engine** | Statically validated DAG + bounded-cycle `FlowCoordinator` (`Input`, `Harness`, `LoopController`, 6-level `evaluate_loop_break`, Git worktree checkpoint/rollback, `FlowValue::Skip`), plus two seeded Base Flows (`flw_single_agent` runnable end-to-end into `root_path`/`asset_output_subdir` via 3-layer prompt composition & `ProjectWorkdirHarnessAdapter`; `flw_software_team` 4-role preview topology with persisted slot bindings & `OutputKind` validation in `BaseFlowCanvas`) | Multi-turn `Software Team Flow` runtime execution (`POST .../flw_software_team/runs` returns `422 flow_not_runnable`), inter-agent `ask_agent` consultation loop, pure Code transform & Router nodes |
| **Harness Transports** | `HeadlessHarnessAdapter` (piped stdout/stderr, JSON/text token & quota parser, 33 ms coalescing, OS process-tree cleanup) | Interactive `portable-pty` / ConPTY + `vt100` emulation, `agent-client-protocol` (ACP) adapter |
| **Asset Viewers (Inspector)** | Lazy DOM `@xterm/xterm` live log viewer, unified Git diff stat/patch preview, inline text asset preview & CAS HTTP `Range` download links | CodeMirror 6 editor/diff viewer, React Three Fiber `.glb`/`.gltf` 3D viewer, HTML5 Range `<video>` / image media viewers |
| **Packaging & Ops** | Embedded `flow-daemon` in `flow-tauri` + standalone `flow-daemon` CLI + Vite 7 SPA bundle | Signed installers (`.dmg`, `.msi`, `.AppImage`), CAS garbage collection / hidden ref pruning policies, paginated run history & Dashboard analytics |

For detailed HTTP/WebSocket schemas and SQLite tables across SPEC-001 and SPEC-002, see [`docs/api-reference.md`](./api-reference.md). For SPEC-001 requirement-to-test traceability, see [`docs/spec-001-implementation.md`](./spec-001-implementation.md).
