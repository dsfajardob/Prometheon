# Prometheon

**Prometheon** is a cross-platform (**macOS**, **Windows**, **Linux**) desktop and web orchestrator for CLI-based LLM harnesses (`claude`, `codex`, `agy`, `pi`, `hermes`) and coded agents.

Everything in Prometheon is modeled as a **Flow**—a state-guarded directed graph supporting both parallel fan-out and **bounded cycles**. Nodes exchange strictly typed values (`Text`, `Json`, `Asset`, `Workspace`, `Skip`), run parallel branches inside isolated host-native `git worktree` checkouts, and persist outputs as content-addressed **Assets**. Every cycle enters through an explicit `LoopBack` edge guarded by a `LoopPolicy` that breaks deterministically on **ExecutionContext** signals: data predicates, CLI quota warnings/exhaustion, iteration caps (`NonZeroU32`), wall-clock timeouts, or loop/run token budgets.

> **Current status:** The **SPEC-001 Vertical Slice** is implemented end-to-end (headless CLI harnesses, graph validation & bounded-cycle execution, Git worktree checkpoints/rollback, BLAKE3 CAS, Axum HTTP/WS daemon, thin Tauri v2 desktop shell, and React 19 + React Flow v12 canvas with lazy `@xterm/xterm` & diff/asset inspector). Interactive PTY/ACP sessions, 3-way merge nodes, Bun/`uv` coded-agent workers, and 3D/video inspectors are planned for **SPEC-002** and **SPEC-003**—see [Implementation Status & Roadmap](#implementation-status--roadmap).

```mermaid
flowchart LR
    UI["Desktop (Tauri v2) / Browser UI — React 19 + @xyflow/react v12"]
    Daemon["flow-daemon — Axum HTTP/WS (/api/*) + SQLite WAL"]
    Engine["flow-engine — SCC Validator, Loop Breaker & FlowCoordinator"]
    Harnesses["flow-harnesses — Headless CLI Runner & 30 Hz Coalescer"]
    GitCas["flow-git-cas — Git Worktree Driver & BLAKE3/reflink CAS"]
    Host["Host OS — Local CLI Sessions, Git Repos & Process Groups / Job Objects"]

    UI <-->|"HTTP + WebSocket (/api/runs/{id}/ws)"| Daemon
    Daemon --> Engine
    Engine --> Harnesses
    Engine --> GitCas
    Harnesses --> Host
    GitCas --> Host
```

---

## Core Architectural Principles

1. **Zero-Credential Host-Native Execution:** Prometheon never stores API keys, secret vaults, OAuth tokens, `.env` LLM key loaders, or billing proxies. CLI harnesses execute directly as the local OS user so they inherit active terminal sessions, OS keyrings, SSH agents, and existing CLI subscriptions.
2. **No Docker:** Containers break host TTY/ConPTY inheritance, OS keychain access, and local CLI subscriptions. All execution and workspace isolation is host-native.
3. **Native `git worktree` Isolation & Hidden-Ref Snapshots:** Parallel Flow branches run in isolated detached `git worktree` checkouts tracked by SQLite leases (`worktree_leases`). Loop iterations checkpoint to hidden Git references (`refs/flows/<run_id>/<node_id>/iter_<n>`) without touching `refs/heads/*`, enabling zero-copy rollback when a loop breaks on quota exhaustion, timeout, or token budgets.
4. **BLAKE3 / `reflink-copy` Content-Addressed Storage (CAS):** Outputs, unified diffs, and sealed execution logs are stored as immutable, read-only blobs under `<data-dir>/cas/blobs/{h[0..2]}/{h[2..4]}/{hash}` with copy-on-write (`reflink-copy`) materialization and HTTP `Range` streaming.
5. **End-to-End Rust-to-TypeScript Contracts (`specta` v2):** All wire types, branded Newtype IDs (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`), and tagged enums are defined once in `crates/flow-contracts` and exported to `packages/contracts/src/bindings.ts` via `specta` v2 (`specta-typescript`). Duplicate hand-written wire types are forbidden and drift is blocked by `pnpm run types:verify`.
6. **Strict TypeScript 7 + Type-Aware `oxlint` & Safe Rust:**
   - TypeScript uses the native Go compiler (`typescript@7.1.1-rc`) with parallel project references (`tsc --build --checkers 4`), `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, and `isolatedDeclarations`, paired with `oxlint --type-aware` (`oxlint-tsgolint@7`).
   - Rust crates enforce `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]` and `#![forbid(unsafe_code)]` everywhere except OS process-group/Job-Object syscalls isolated in `crates/flow-harnesses/src/platform.rs`.
7. **Thin Tauri v2 Shell with 100% Browser Parity:** `crates/flow-tauri` contains zero orchestration IPC commands. It boots `flow-daemon` in-process on `127.0.0.1:0`, injects `window.__PROMETHEON_DAEMON_ORIGIN__` before any script executes, and renders the exact same React 19 + Vite 7 workbench over HTTP and WebSockets.

---

## Workspace & Repository Structure

### Rust Workspace (`crates/*`)

| Crate | Path | Responsibility |
| --- | --- | --- |
| `flow-contracts` | [`crates/flow-contracts`](crates/flow-contracts) | Branded Newtype IDs, `FlowGraph`, `FlowValue`, `LoopPolicy`, `BreakReason`, `RunEvent`, async boundary traits (`WorktreeDriver`, `AssetStore`, `HarnessAdapter`, `NodeExecutor`, `RunEventSink`), and `export-types` (`specta` v2) binary. |
| `flow-engine` | [`crates/flow-engine`](crates/flow-engine) | Pure functional `validate_flow()` (`petgraph` Tarjan SCC cycle validation + port compatibility), pure `evaluate_loop_break()` breaker precedence, and actor-driven async `FlowCoordinator` (parallel fan-out, bounded cycles, `Skip` propagation, rollback). |
| `flow-git-cas` | [`crates/flow-git-cas`](crates/flow-git-cas) | Native `GitWorktreeDriver` (detached worktrees, `refs/flows/<run_id>/<node_id>/iter_<n>` checkpoints/rollbacks, SQLite lease pruning) and `FsAssetStore` (sharded BLAKE3 CAS + `reflink-copy` CoW materialization). |
| `flow-harnesses` | [`crates/flow-harnesses`](crates/flow-harnesses) | `HeadlessHarnessAdapter` subprocess runner, template interpolation, stdout/stderr token & quota stream parser, 30 Hz (`33 ms`) log coalescer, and cross-platform process-tree termination (Unix `process_group(0)` / `SIGKILL`, Windows Job Objects `KILL_ON_JOB_CLOSE`). |
| `flow-daemon` | [`crates/flow-daemon`](crates/flow-daemon) | Standalone & embeddable Axum HTTP/WebSocket daemon (`/api/*`), optional SPA static server (`--static-dir`), SQLite WAL persistence (`state.db`), `PersistingAssetStore`, and `RunManager` with replayable event history. |
| `flow-tauri` | [`crates/flow-tauri`](crates/flow-tauri) | Thin Tauri v2 desktop wrapper (`1440x900` default window) embedding `flow-daemon` on `127.0.0.1:0`, honoring `FLOW_DATA_DIR`, injecting `window.__PROMETHEON_DAEMON_ORIGIN__`, and shutting down cleanly on exit. |

### TypeScript Workspace (`packages/*`)

Compile-time `pnpm` workspace micro-modules wired via TypeScript 7 project references (`composite: true`) and a typed `PluginRegistry` (no Module Federation or iframes):

| Package | Path | Responsibility |
| --- | --- | --- |
| `@prometheon/contracts` | [`packages/contracts`](packages/contracts) | Auto-generated `specta` v2 bindings (`src/bindings.ts`), canonical port constants, and typed UI plugin interfaces (`NodePlugin`, `InspectorPlugin`, `PluginRegistry`). |
| `@prometheon/domain` | [`packages/domain`](packages/domain) | Pure TypeScript graph & port validator, loop-execution group detector (`detectLoopExecutionGroups`), starter Flow templates (`Parallel Fan-Out`, `Bounded Loop`), decoupled Zustand stores (`useFlowGraphStore`, `useRunTelemetryStore`, `useNavigationStore`), and typed HTTP/WS `FlowApiClient`. |
| `@prometheon/ui` | [`packages/ui`](packages/ui) | Stateless Tailwind CSS v4 primitives (`Button`, `Badge`, `Panel`, `DrawerShell`, `ErrorBanner`, `PortPill`, `TokenChip`, `NodeStatusBadge`, `RunStatusBadge`, `QuotaStatusBadge`). |
| `@prometheon/nodes` | [`packages/nodes`](packages/nodes) | Isolated `NodePlugin` cards and inspectors for `Input`, `Harness`, and the `LoopPackageContainer` execution-grid container (`LoopController`) (`STARTER_NODE_PLUGINS`). |
| `@prometheon/inspectors` | [`packages/inspectors`](packages/inspectors) | Lazy-loaded `NodeInspectorDrawer` (`@prometheon/inspectors/drawer`) with `@xterm/xterm` log viewer, unified Git diff summary, and CAS asset previews/downloads—kept out of the initial canvas bundle. |
| `@prometheon/canvas` | [`packages/canvas`](packages/canvas) | React 19 + Vite 7 + `@xyflow/react` v12 workbench (`FlowWorkbench`, collapsible `AppSidebar` with 6 pages & Projects Browser, `WorkspacePages`, subflow `FlowCanvas`, `WorkbenchToolbar`, `LazyInspectorHost`, `resolveApiBaseUrl()`). |

### Test Fixtures & Scripts

| Path | Responsibility |
| --- | --- |
| [`tests/fixtures/`](tests/fixtures) | Cross-platform deterministic fake CLI harness (`fake-harness`, `fake-harness.cmd`, `fake-harness.mjs`) simulating file edits, globbed artifacts, token usage JSON, iteration-gated pass conditions, quota warning/exhaustion signals, log bursts, and grandchild process cleanup. Automated tests never invoke paid CLIs. |
| [`scripts/`](scripts) | `verify-types.mjs` (runs `export-types --check` for CI/local drift verification) and `vitest.setup.ts` (`1440x900` desktop viewport baseline for frontend tests). |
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
make dev           # Build & run flow-daemon (127.0.0.1:3000) + Vite dev server (http://127.0.0.1:5173)
make prod          # Build frontend + release flow-daemon serving SPA & API at http://127.0.0.1:3000
make dev-desktop   # Run Vite dev server + Tauri v2 desktop window
make prod-desktop  # Build frontend + release Tauri v2 desktop window
make build         # Build production frontend bundle + release flow-daemon binary
make check         # Run full Rust + Specta + TS 7 + oxlint + Vitest verification suite
make help          # List targets and default variables
```

Override defaults inline to run isolated instances side by side:

```bash
make dev PORT=3001 VITE_PORT=5174 DATA_DIR=/tmp/prometheon-2
make prod PORT=4000 DATA_DIR=/tmp/prometheon-prod MAX_CONCURRENCY=8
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
# Fixed local port (http://127.0.0.1:3000)
cargo run -p flow-daemon -- \
  --data-dir .flow-data \
  --port 3000 \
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
| `--data-dir <PATH>` | `FLOW_DATA_DIR` | `.flow-data` | Isolated root for `state.db`, `cas/`, worktrees, and run scratch/logs. |
| `--host <HOST>` | — | `127.0.0.1` | Local bind host address. |
| `--port <PORT>` | — | `3000` | Local bind port (`0` selects an OS-assigned ephemeral port). |
| `--max-concurrency <N>` | — | `4` | Maximum concurrent harness executions per run (clamped to `>= 1`). |
| `--static-dir <PATH>` | — | *(none)* | Optional directory containing built frontend static assets (SPA fallback to `index.html`). |

</details>

### 5. Run Frontend Dev Mode Alongside `flow-daemon`

Run the daemon API server and the Vite 7 hot-reload dev server (`http://127.0.0.1:5173`) in two terminals:

```bash
# Terminal 1: start flow-daemon API/WS server
cargo run -p flow-daemon -- --data-dir .flow-data --port 3000

# Terminal 2: start Vite 7 dev server (proxies /api HTTP + WS to http://127.0.0.1:3000)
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

### Deferred — SPEC-002 (Interactive PTY/ACP & Merge Nodes)

- Interactive PTY (`portable-pty` + `vt100`) and Agent Client Protocol (`agent-client-protocol`) bidirectional harness adapters.
- Interactive terminal attachment in the inspector drawer.
- 3-way Git merge and conflict-resolution nodes for combining parallel `git worktree` branches.

### Deferred — SPEC-003 (Coded Agent Workers & Rich Media Inspectors)

- Local **Bun** (TypeScript) and **`uv`** (Python) JSON-RPC worker processes for Coded Agent and pure Code transform nodes.
- Lazy-loaded rich asset inspectors: CodeMirror 6 editor/diff viewer, React Three Fiber (`.glb`/`.gltf` 3D models), and HTML5 `Range` video player.

---

## Documentation Index

| Document | Description |
| --- | --- |
| [`docs/architecture.md`](docs/architecture.md) | System architecture, functional core / imperative shell boundaries, data & control flow, Git worktree + CAS design, and Tauri/browser parity. |
| [`docs/spec-001-implementation.md`](docs/spec-001-implementation.md) | Detailed breakdown of the SPEC-001 Vertical Slice implementation across all 6 Rust crates and 6 TypeScript packages, plus deferred SPEC-002/003 scope. |
| [`docs/api-reference.md`](docs/api-reference.md) | Complete `flow-daemon` HTTP/WebSocket endpoint catalog, `specta` wire types, `RunEvent` streaming semantics, and CAS HTTP `Range` serving. |
| [`docs/development-and-testing.md`](docs/development-and-testing.md) | Local dev workflows, parallel git worktree contributor workflow, `fake-harness` fixture reference, and the 5-step verification gate. |
| [`AGENTS.md`](AGENTS.md) | Authoritative project architecture, coding invariants, zero-credential/no-Docker policy, and multi-agent operating manual. |

---

## License

Dual-licensed under **MIT OR Apache-2.0** (see [`Cargo.toml`](Cargo.toml)).
