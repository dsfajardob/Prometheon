# Prometheon

**Install with a coding agent.** Paste this prompt into Claude Code, Codex or any other coding agent:

```text
Install Prometheon on this computer by following INSTALL-WITH-AN-AGENT.md in the Prometheon
repository you are in; if you are not in one, ask me for its address and never search for it.
Install it for my user only from a release archive (scripts/install.sh or scripts/install.ps1)
after checking it against the release's SHA256SUMS; if it is already installed, use `prometheon
update` and ask me before stopping it. Run `prometheon doctor --json` and explain
anything that is not ok, and don't fix it without asking me: with no CLI installed it reports an
error, which is expected. Then start it with `prometheon start` in the background (it keeps
running) and tell me the address. Ask me first before any sign-in, any download of something you
will run, installing any other software, and any sudo or administrator command; the commands doctor
suggests are for me to approve. Never store or print API keys, tokens or passwords. Don't run paid
CLIs to test it, never pass --remove-data, and never pass --yes unless I said yes to its list.
```

**Prometheon** is a cross-platform (**macOS**, **Windows**, **Linux**) desktop and web orchestrator for CLI-based LLM harnesses (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`) and coded agents.

Everything in Prometheon is modeled around folder-backed **Project Workspaces**, reusable **Agent Profiles**, and state-guarded **Flows**—directed graphs supporting both parallel fan-out and **bounded cycles**. Nodes exchange strictly typed values (`Text`, `Json`, `Asset`, `Workspace`, `Skip`), run parallel branches inside isolated host-native `git worktree` checkouts, and persist outputs as content-addressed **Assets** or deliverables materialized into a project's `root_path`. Every cycle enters through an explicit `LoopBack` edge guarded by a `LoopPolicy` that breaks deterministically on **ExecutionContext** signals: data predicates, CLI quota warnings/exhaustion, iteration caps (`NonZeroU32`), wall-clock timeouts, or loop/run token budgets.

> **Current status:** Both **SPEC-001 (Vertical Slice)** and **SPEC-002 (Project Workspaces, Base Flows & Agent Profiles)** are implemented end-to-end—covering folder-backed Projects with Git/read-only probing, versioned Project Specs (`v1 -> v2` + Copy to project), Core System Instruction 3-layer prompt composition, two seeded Base Flows (`Single Agent Flow` runnable into `root_path` and `Software Team Flow` with 4 typed role slots), live host CLI provider discovery, Agent Profile Cards & controlled forms, bounded-cycle graph execution, Git worktree checkpoints/rollback, BLAKE3 CAS, Axum HTTP/WS daemon, thin Tauri v2 desktop shell, and React 19 + React Flow v12 workspace UI. Multi-turn `Software Team Flow` execution, `CustomProgram` Python (`uv run`) & Bun coded-agent workers, interactive PTY/ACP sessions, 3-way merge nodes, and 3D/video/CodeMirror inspectors are upcoming in **SPEC-003+**—see [Implementation Status & Roadmap](#implementation-status--roadmap).
>
> **Build in progress:** the product is being built end to end from [`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md), which lists every feature with its verified status and the order of work. Today the Sessions screens show and edit stored session state; they do not yet run a flow turn by turn. Running a flow from the flow editor or a project is real. By design Prometheon manages no code, assets or outputs: agents work inside the target project folder. Today run records and assets still sit in the app's data folder; they are moving into `<project>/.prometheon/`. "Implemented" above means the listed pieces exist and work; the plan holds the verified status of every feature.

```mermaid
flowchart LR
    UI["Desktop (Tauri v2) / Browser UI — React 19 + @xyflow/react v12 (5-Tab Project Workspace & Canvas)"]
    Daemon["flow-daemon — Axum HTTP/WS (/api/*, 20 SPEC-002 + SPEC-001 routes) + SQLite WAL (11 tables)"]
    Engine["flow-engine — SCC Validator, Loop Breaker, FlowCoordinator & Prompt/Binding Rules"]
    Harnesses["flow-harnesses — Headless CLI Runner, 6-CLI Host Detector & 30 Hz Coalescer"]
    GitCas["flow-git-cas — Git Worktree Driver & BLAKE3/reflink CAS"]
    Host["Host OS — Local CLI Sessions, Project Folders, Git Repos & Process Groups / Job Objects"]

    UI <-->|"HTTP + WebSocket (/api/runs/{id}/ws)"| Daemon
    Daemon --> Engine
    Engine --> Harnesses
    Engine --> GitCas
    Harnesses --> Host
    GitCas --> Host
```

---

## Core Architectural Principles

1. **Zero-Credential Host-Native Execution:** Prometheon never stores API keys, secret vaults, OAuth tokens, `.env` LLM key loaders, or billing proxies. CLI harnesses (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`) are discovered live on `PATH` and execute directly as the local OS user so they inherit active terminal sessions, OS keyrings, SSH agents, and existing CLI subscriptions.
2. **No Docker & Clean-Repo Guarantee:** Containers break host TTY/ConPTY inheritance, OS keychain access, and local CLI subscriptions. All execution and workspace isolation is host-native, and all orchestrator state (SQLite tables, versioned Project Specs, BLAKE3 CAS blobs, run logs) stays strictly inside `{FLOW_DATA_DIR}`—never cluttering a Project's `root_path` until explicit run deliverables or **"Copy to project"** (`docs/product-spec.md`).
3. **Native `git worktree` Isolation & Hidden-Ref Snapshots:** Parallel Flow branches run in isolated detached `git worktree` checkouts tracked by SQLite leases (`worktree_leases`). Loop iterations checkpoint to hidden Git references (`refs/flows/<run_id>/<node_id>/iter_<n>`) without touching `refs/heads/*`, enabling zero-copy rollback when a loop breaks on quota exhaustion, timeout, or token budgets.
4. **BLAKE3 / `reflink-copy` Content-Addressed Storage (CAS):** Outputs, unified diffs, and sealed execution logs are stored as immutable, read-only blobs under `<data-dir>/cas/blobs/{h[0..2]}/{h[2..4]}/{hash}` with copy-on-write (`reflink-copy`) materialization and HTTP `Range` streaming.
5. **End-to-End Rust-to-TypeScript Contracts (`specta` v2):** All wire types, branded Newtype IDs (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`, plus prefixed ULIDs `ProjectId`, `FlowTemplateId`, `AgentId`, `SpecId`), and tagged enums are defined once in `crates/flow-contracts` and exported to `packages/contracts/src/bindings.ts` (**81** exported TS types via `specta` v2 / `specta-typescript`). Duplicate hand-written wire types are forbidden and drift is blocked by `pnpm run types:verify`.
6. **Strict TypeScript 7 + Type-Aware `oxlint` & Safe Rust:**
   - TypeScript uses the native Go compiler (`typescript@7.1.1-rc`) with parallel project references (`tsc --build --checkers 4`), `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, and `isolatedDeclarations`, paired with `oxlint --type-aware` (`oxlint-tsgolint@7`).
   - Rust crates enforce `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]` and `#![forbid(unsafe_code)]` everywhere except OS process-group/Job-Object syscalls isolated in `crates/flow-harnesses/src/platform.rs`.
7. **Thin Tauri v2 Shell with 100% Browser Parity:** `crates/flow-tauri` contains zero orchestration IPC commands. It boots `flow-daemon` in-process on `127.0.0.1:0`, injects `window.__PROMETHEON_DAEMON_ORIGIN__` before any script executes, and renders the exact same React 19 + Vite 7 workbench over HTTP and WebSockets.

---

## Workspace & Repository Structure

### Rust Workspace (`crates/*`)

| Crate | Path | Responsibility |
| --- | --- | --- |
| `flow-contracts` | [`crates/flow-contracts`](crates/flow-contracts) | Branded IDs & prefixed ULIDs (`projects_agents.rs`), `FlowGraph`, `FlowValue`, `LoopPolicy`, `BreakReason`, `RunEvent`, `Project`, `FlowTemplate`, `AgentProfile`, `DetectedProvider`, `ApiErrorEnvelope`, static model catalogs, seeded Base Flows, async boundary traits (`WorktreeDriver`, `AssetStore`, `HarnessAdapter`, `NodeExecutor`, `RunEventSink`, `CliProviderDetector`), and `export-types` (`specta` v2) binary. |
| `flow-engine` | [`crates/flow-engine`](crates/flow-engine) | Pure functional `validate_flow()` (`petgraph` Tarjan SCC cycle validation + port compatibility), pure `evaluate_loop_break()` breaker precedence, pure `project_rules.rs` (3-layer `compose_system_prompt`, empty-heading detection, safe relative path checks, `validate_agent_profile_fields`, `evaluate_flow_binding`, `build_single_agent_flow_graph`), and actor-driven async `FlowCoordinator`. |
| `flow-git-cas` | [`crates/flow-git-cas`](crates/flow-git-cas) | Native `GitWorktreeDriver` (detached worktrees, `refs/flows/<run_id>/<node_id>/iter_<n>` checkpoints/rollbacks, SQLite lease pruning) and `FsAssetStore` (sharded BLAKE3 CAS + `reflink-copy` CoW materialization). |
| `flow-harnesses` | [`crates/flow-harnesses`](crates/flow-harnesses) | `HeadlessHarnessAdapter` subprocess runner, host CLI discovery (`provider_detect.rs`: `HostCliProviderDetector` with `1500 ms` probe timeout & `30 s` cache TTL + credential-free `build_cli_invocation_args`), template interpolation, stdout/stderr token & quota stream parser, 30 Hz (`33 ms`) log coalescer, and cross-platform process-tree termination (Unix `process_group(0)` / `SIGKILL`, Windows Job Objects `KILL_ON_JOB_CLOSE`). |
| `flow-daemon` | [`crates/flow-daemon`](crates/flow-daemon) | Standalone & embeddable Axum HTTP/WebSocket daemon (`/api/*`), optional SPA static server (`--static-dir`), SQLite WAL persistence (`state.db`, 11 tables including `migrations/0002_projects_agents.sql`), `projects_db.rs`, `folder_probe.rs`, `projects_routes.rs` (20 SPEC-002 REST endpoints + `Single Agent Flow` `root_path` execution), `PersistingAssetStore`, and `RunManager` with replayable event history. |
| `flow-tauri` | [`crates/flow-tauri`](crates/flow-tauri) | Thin Tauri v2 desktop wrapper (`1440x900` default window) embedding `flow-daemon` on `127.0.0.1:0`, honoring `FLOW_DATA_DIR`, injecting `window.__PROMETHEON_DAEMON_ORIGIN__`, and shutting down cleanly on exit. |

### TypeScript Workspace (`packages/*`)

Compile-time `pnpm` workspace micro-modules wired via TypeScript 7 project references (`composite: true`) and a typed `PluginRegistry` (no Module Federation or iframes):

| Package | Path | Responsibility |
| --- | --- | --- |
| `@prometheon/contracts` | [`packages/contracts`](packages/contracts) | Auto-generated `specta` v2 bindings (`src/bindings.ts`, 81 exported types), SPEC-002 constants & contract helpers (`src/projectsAgents.ts`), canonical port constants, and typed UI plugin interfaces (`NodePlugin`, `InspectorPlugin`, `PluginRegistry`). |
| `@prometheon/domain` | [`packages/domain`](packages/domain) | Pure TypeScript graph/port validator, `agentFormRules.ts` (catalog/effort/path/duplicate validation), loop-execution group detector (`detectLoopExecutionGroups`), starter Flow templates, decoupled Zustand stores (`useFlowGraphStore`, `useRunTelemetryStore`, `useNavigationStore`, `useProjectStore`, `useAgentRosterStore`), and runtime-validated HTTP/WS clients (`FlowApiClient`, `spec002ApiClient.ts`). |
| `@prometheon/ui` | [`packages/ui`](packages/ui) | Stateless Tailwind CSS v4 primitives (`Button`, `Badge`, `Panel`, `DrawerShell`, `ErrorBanner`, `PortPill`, `TokenChip`, `NodeStatusBadge`, `RunStatusBadge`, `QuotaStatusBadge`, plus SPEC-002 `IdenticonAvatar`, `NativeSelect`, `PromptTextarea`, `FieldErrorText`). |
| `@prometheon/nodes` | [`packages/nodes`](packages/nodes) | Isolated `NodePlugin` cards and inspectors (`Input`, `Harness`, `LoopPackageContainer` / `LoopController` in `STARTER_NODE_PLUGINS`), plus SPEC-002 `AgentCard`, controlled `AgentProfileForm`, and `BaseFlowSlotNode` / `BaseFlowTerminalNode`. |
| `@prometheon/inspectors` | [`packages/inspectors`](packages/inspectors) | Lazy-loaded `NodeInspectorDrawer` (`@prometheon/inspectors/drawer`) with `@xterm/xterm` log viewer, unified Git diff summary, and CAS asset previews/downloads—kept out of the initial canvas bundle. |
| `@prometheon/canvas` | [`packages/canvas`](packages/canvas) | React 19 + Vite 7 + `@xyflow/react` v12 workbench: `FlowWorkbench`, collapsible `AppSidebar` (live Project Switcher + Global Agent Library shortcut), `ProjectHomePage`, 5-tab `ProjectWorkspaceView` (`Flows`, `Agents`, `Specs`, `Instruction`, `Folders`), read-only `BaseFlowCanvas`, `WorkspacePages`, subflow `FlowCanvas`, `WorkbenchToolbar`, `LazyInspectorHost`, and `resolveApiBaseUrl()`. |

### Test Fixtures & Scripts

| Path | Responsibility |
| --- | --- |
| [`tests/fixtures/`](tests/fixtures) | Cross-platform deterministic fake CLI fixtures: `fake-harness` (`fake-harness.cmd`, `fake-harness.mjs`) for SPEC-001 execution/quota/cancellation tests and `fake-cli-provider.mjs` for SPEC-002 6-provider `PATH` detection (`--version`, hangs/timeouts, non-zero exits) and `Single Agent Flow` deliverable execution. Automated tests never invoke paid CLIs. |
| [`scripts/`](scripts) | `verify-types.mjs` (runs `export-types --check` for CI/local drift verification), `vitest.setup.ts` (`1440x900` desktop viewport baseline for frontend tests), and `dev/sync-extensions.mjs` (dev-only script that installs sibling `../plugins/*` and `../languages/*` through the public API when `make dev` runs). |
| [`Makefile`](Makefile) | One-command shortcuts for running dev (`make dev`), production (`make prod`), desktop (`make dev-desktop` / `make prod-desktop`), builds (`make build`), and full checks (`make check`). |

---

## Prerequisites

- **Rust (stable, Edition 2024)** with `clippy` (`rustup component add clippy`)
- **Node.js** (modern LTS with ESM support, used by workspace scripts and `tests/fixtures/fake-harness.mjs`)
- **pnpm** (`pnpm@12.29.0` declared in `package.json`, installable via Corepack or standalone)
- **git** CLI on `PATH` (required by `flow-git-cas` for detached `git worktree` and hidden-ref checkpoints)
- **Native Tauri v2 WebView system libraries** (only required to build/run `flow-tauri`: macOS Xcode Command Line Tools, Windows WebView2, or Linux WebKitGTK)

---

## Quickstart

### Makefile Shortcuts

After running `pnpm install`, use the root [`Makefile`](Makefile) for day-to-day dev and prod runs:

```bash
make dev           # Build & run flow-daemon (127.0.0.1:8421), sync sibling extensions, and start Vite dev server (http://127.0.0.1:5421)
make prod          # Build frontend + release flow-daemon serving SPA & API at http://127.0.0.1:8421
make dev-desktop   # Run Vite dev server + Tauri v2 desktop window
make prod-desktop  # Build frontend + release Tauri v2 desktop window
make build         # Build production frontend bundle + release flow-daemon binary
make check         # Run full Rust + Specta + TS 7 + oxlint + Vitest verification suite
make help          # List targets and default variables
```

Override defaults inline to run isolated instances side by side:

```bash
make dev PORT=3001 VITE_PORT=5174 DATA_DIR=/tmp/prometheon-2
make prod PORT=4000 DATA_DIR=/tmp/prometheon-prod
```

### 1. Install Dependencies

```bash
pnpm install
```

### 2. Export & Verify `specta` TypeScript Bindings

Regenerate `packages/contracts/src/bindings.ts` from `crates/flow-contracts` whenever Rust contract types change, or verify that the committed bindings are in sync:

```bash
pnpm run types:export
pnpm run types:verify
```

### 3. Build the Frontend Bundle

Builds the production SPA bundle into `packages/canvas/dist` (with `@xterm/xterm` split into a lazy chunk):

```bash
pnpm run build
```

### 4. Run `flow-daemon` in Browser Mode

Serve both the `/api/*` HTTP/WebSocket backend and the built SPA directly from `flow-daemon`:

```bash
# Fixed local port (http://127.0.0.1:8421)
cargo run -p flow-daemon -- \
  --data-dir /tmp/prometheon-dev \
  --port 8421 \
  --static-dir packages/canvas/dist
```

To run multiple isolated instances concurrently without port collisions, pass `--port 0` for an OS-assigned ephemeral port and a dedicated `--data-dir` (the daemon prints the resolved `http://127.0.0.1:<port>` origin on startup):

```bash
# Isolated instance on an ephemeral loopback port (127.0.0.1:0)
cargo run -p flow-daemon -- \
  --data-dir /tmp/prometheon-instance-1 \
  --port 0 \
  --static-dir packages/canvas/dist
```

<details>
<summary><code>flow-daemon</code> CLI Flags</summary>

| Flag | Environment Variable | Default | Description |
| --- | --- | --- | --- |
| `--data-dir <PATH>` | `FLOW_DATA_DIR` | `<OS data home>/dev.prometheon.flow` | App data folder (definitions, settings, `state.db`), the same one the desktop app uses. The OS data home is `~/Library/Application Support` on macOS, `%APPDATA%` on Windows and `$XDG_DATA_HOME` (or `~/.local/share`) on Linux. Folders the app creates there are 0700 and its files 0600 on Unix; a folder that already exists (an existing `--data-dir`, say) keeps its permissions. A file or store written by a newer Prometheon (the SQLite stores and the flow, agent, session-template, app settings and project settings files) is never written over: a change to it answers 409 and leaves it as it is. Keys a newer version added to those files are kept when this version writes them. |
| `--host <HOST>` | — | `127.0.0.1` | Local bind host address. |
| `--port <PORT>` | — | `8421` | Local bind port (`0` selects an OS-assigned ephemeral port). |
| `--static-dir <PATH>` | — | *(none)* | Optional directory containing built frontend static assets (SPA fallback to `index.html`). |

</details>

### 5. Run Frontend Dev Mode Alongside `flow-daemon`

Run the daemon API server and the Vite 7 hot-reload dev server (`http://127.0.0.1:5421`) in two terminals:

```bash
# Terminal 1: start flow-daemon API/WS server
cargo run -p flow-daemon -- --data-dir /tmp/prometheon-dev --port 8421

# Terminal 2: start Vite 7 dev server (proxies /api HTTP + WS to http://127.0.0.1:8421)
pnpm run dev
```

If `flow-daemon` is bound to a non-default port, override the Vite proxy target via `FLOW_DAEMON_ORIGIN`:

```bash
FLOW_DAEMON_ORIGIN=http://127.0.0.1:41234 pnpm run dev
```

### 6. Run the Tauri v2 Desktop Shell

Build the frontend assets first so the embedded daemon discovers `packages/canvas/dist`, then launch `flow-tauri`:

```bash
pnpm run build
cargo run -p flow-tauri
```

`flow-tauri` boots `flow-daemon` in-process on `127.0.0.1:0`, injects `window.__PROMETHEON_DAEMON_ORIGIN__` into the WebView, and opens a `1440x900` window. Set `FLOW_DATA_DIR=/path/to/data` to override the default OS application data directory. If `packages/canvas/dist` has not been built yet, the shell opens `crates/flow-tauri/web-shell/index.html` showing live embedded daemon health and build hints.

---

## Verification & Testing

Prometheon uses a 5-step verification gate (matching [`AGENTS.md`](AGENTS.md)) before merging any feature branch into `main`:

```bash
# 1. Strict Rust compile & lint across all workspace targets
cargo clippy --workspace --all-targets -- -D warnings

# 2. Specta binding sync + TypeScript 7 native check + type-aware oxlint
pnpm run types:verify && pnpm exec tsc --build --checkers 4 && pnpm exec oxlint --type-aware

# 3. Backend unit, graph, cycle/rollback, Git/CAS, harness, daemon & Tauri tests
cargo test --workspace

# 4. Frontend core flow, plugin & UI tests (Vitest + happy-dom, 1440x900 baseline)
pnpm test

# 5. Branch diff review summary (run on feat/<feature-name> before human merge review)
git log --oneline main..HEAD && git diff --stat main...HEAD
```

Shortcut scripts in `package.json`: `pnpm run typecheck` (`tsc --build --checkers 4`) and `pnpm run lint` (`oxlint --type-aware`). All automated backend and frontend tests use deterministic fixtures under [`tests/fixtures/`](tests/fixtures) and never call real paid LLM CLIs.

---

## Implementation Status & Roadmap

### Implemented — SPEC-001 (Vertical Slice)

- **Contracts & Type Bridge:** Branded IDs, `FlowGraph`, `FlowValue`, `LoopPolicy`, `BreakReason`, `RunEvent`, async I/O traits, and `specta` v2 TypeScript generation with drift checking.
- **Graph Validation & Bounded-Cycle Engine:** Pure `validate_flow()` (`petgraph` Tarjan SCC cycle validation + port typechecking), deterministic 6-tier `evaluate_loop_break()` precedence (`until_data` → `quota` → `max_iterations` → `max_duration_ms` → `max_loop_tokens` → `max_run_tokens`), parallel branch fan-out, `Skip` propagation, cancellation, and automatic rollback to prior `refs/flows/...` snapshots on quota/timeout/budget breaks.
- **Host-Native Worktrees & CAS:** Detached `git worktree` lifecycle with SQLite lease pruning, hidden-ref checkpointing/rollback, unified diff capture, and sharded BLAKE3 CAS with `reflink-copy` CoW materialization.
- **Headless CLI Harnesses:** Subprocess runner with template rendering, JSON/stdout token & quota parsing, 30 Hz (`33 ms`) log coalescing, and OS process-tree cleanup (Unix process groups + Windows Job Objects).
- **HTTP/WS Daemon & SQLite WAL:** Axum API (`/api/health`, `/api/flows`, `/api/flows/{id}`, `/api/flows/{id}/runs`, `/api/runs/{id}`, `/api/runs/{id}/cancel`, `/api/runs/{id}/ws` & `/api/runs/{id}/events`, `/api/assets/{hash}` with HTTP `Range` + immutable caching), replayable WebSocket event streams, and optional SPA serving.
- **Desktop & Web Workbench:** Thin Tauri v2 wrapper with full browser parity, React 19 + `@xyflow/react` v12 canvas, starter `Input` / `Harness` / `LoopController` node plugins, starter templates (`Parallel Fan-Out`, `Bounded Loop`), decoupled graph & telemetry Zustand stores, and lazy-loaded `NodeInspectorDrawer` (`@xterm/xterm` logs, unified diffs, CAS assets).

### Implemented — SPEC-002 (Project Workspaces, Base Flows & Agent Profiles)

- **Folder-Backed Projects & Clean-Repo Guarantee:** Home project picker (`ProjectHomePage`) and 5-tab `ProjectWorkspaceView` (**Flows**, **Agents**, **Specs**, **Instruction**, **Folders**), directory canonicalization + zero-clutter write probing (`ReadWrite` vs `ReadOnly`, `422 folder_not_writable`), optional Git branch detection (`Non-Git` asset folders work identically), and metadata-only project deletion that never touches user files on disk.
- **Core Instruction, 3-Layer Prompt Composition & Versioned Specs:** Seeded 3-heading `core_instruction` with pure empty-heading omission (`is_effectively_empty_instruction`), character/token gauge (`chars / 4`, amber warning above `8,000` chars), deterministic `[AgentSystem, ProjectInstruction, ProjectFolders]` prompt assembly, append-only Project Spec versioning (`v1 -> v2`, archived filtering & run guard), and atomic **"Copy to project"** materialization to `{root_path}/docs/product-spec.md`.
- **Two Seeded Base Flows & Role-Slot Binding:** Immutable `Single Agent Flow` (`flw_single_agent`, runnable into `root_path` with live WebSocket telemetry streaming into `Watch`) and `Software Team Flow` (`flw_software_team`, 4 typed slots `spec_writer`/`planner`/`developer`/`qa_reviewer` with output-contract `422` validation and read-only `BaseFlowCanvas` preview).
- **Live Host CLI Discovery & Agent Roster:** Zero-credential `HostCliProviderDetector` probing `claude`, `codex`, `agy`, `pi`, `hermes`, and `opencode` (`1500 ms` timeout, `30 s` TTL cache, `?refresh=true`), reusable `AgentCard` (with `IdenticonAvatar` and amber `"CLI Missing"` warning), controlled `AgentProfileForm` (native `<select>`, cursor-preserving `PromptTextarea` chips, catalog model/effort validation vs custom free-text models, case-insensitive `409` name uniqueness, safe relative `expected_files`, and `409 agent_in_use` deletion guard).
- **Persistence & REST API:** Idempotent SQLite WAL migration `migrations/0002_projects_agents.sql` (6 new tables, 11 total) and **20** SPEC-002 REST endpoints under `/api` returning structured `ApiErrorEnvelope` (`404`/`409`/`422`) field errors.

### Upcoming — SPEC-003+ (Multi-Turn Team Execution, Coded Agents & Rich Inspectors)

- **Multi-Turn `Software Team Flow` Runtime:** Backlog card board, human review gates, pause/resume banners, YOLO auto-gate switches, scheduled/file triggers, and freeform Base Flow graph editing.
- **Coded Agent Workers (`CustomProgram` & Bun/`uv`):** Executing user-written Python `CustomProgram` agents via `uv run` with code-hash review gates (wire variant already reserved in `AgentRuntimeConfig`), plus local Bun (TypeScript) and `uv` (Python) JSON-RPC worker processes and Router/Code transform nodes.
- **Interactive Harnesses & Merge Nodes:** Interactive PTY (`portable-pty` + `vt100`) and Agent Client Protocol (`agent-client-protocol`) bidirectional adapters, interactive terminal attachment, and 3-way Git merge / conflict-resolution nodes.
- **Rich Media Inspectors & Release Tooling:** Lazy-loaded CodeMirror 6 editor/diff viewer, React Three Fiber (`.glb`/`.gltf` 3D models), HTML5 `Range` video player, automated CAS/hidden-ref GC, and signed cross-platform Tauri v2 installers.

---

## Documentation Index

| Document | Description |
| --- | --- |
| [`docs/architecture.md`](docs/architecture.md) | System architecture, functional core / imperative shell boundaries, data & control flow, Git worktree + CAS design, and Tauri/browser parity. |
| [`docs/spec-001-implementation.md`](docs/spec-001-implementation.md) | Detailed breakdown and traceability matrix of the SPEC-001 Vertical Slice across all 6 Rust crates and 6 TypeScript packages. |
| [`docs/spec-002-implementation.md`](docs/spec-002-implementation.md) | Detailed implementation report, parallel phase breakdown, deliverables traceability table, and AC1–AC5 verification matrix for SPEC-002 (Project Workspaces, Base Flows & Agent Profiles). |
| [`docs/api-reference.md`](docs/api-reference.md) | Complete `flow-daemon` SPEC-001 & SPEC-002 HTTP/WebSocket endpoint catalog, `specta` wire types, `ApiErrorEnvelope`, `RunEvent` streaming semantics, SQLite WAL schema, and CAS HTTP `Range` serving. |
| [`docs/development-and-testing.md`](docs/development-and-testing.md) | Local dev workflows, parallel git worktree contributor workflow, `fake-harness` & `fake-cli-provider` fixture reference, and the 5-step verification gate. |
| [`AGENTS.md`](AGENTS.md) | Authoritative project architecture, coding invariants, zero-credential/no-Docker policy, and multi-agent operating manual. |

---

## License

Dual-licensed under **MIT OR Apache-2.0** (see [`Cargo.toml`](Cargo.toml)).
