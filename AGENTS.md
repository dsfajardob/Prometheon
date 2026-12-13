# AGENTS.md — Project Architecture & Agent Operating Manual

## 1. Product Scope
Cross-platform desktop and web orchestrator for CLI-based LLM harnesses (`claude`, `codex`, `agy`, `pi`, `hermes`) and coded agents.
- **Core Concept:** Everything is a **Flow** (state-guarded directed graph supporting bounded cycles). Nodes represent Harness Agents, Coded Agents, pure Code transforms, Routers/Loop Controllers, or Inputs (text, images, files). Edges pass strictly typed values and produce **Assets** (text, code, diffs, images, `.glb`/`.gltf` 3D models, videos, logs).
- **Bounded Cycles:** Flows may contain cycles via explicit `LoopBack` edges. Every cycle MUST declare a `LoopPolicy` that breaks deterministically on **ExecutionContext** signals: **data predicates**, **iteration caps (`NonZeroU32`)**, **wall-clock timeouts**, **token budgets**, or **CLI subscription quota warnings/exhaustion**.
- **Target Platforms:** **macOS** (primary), **Windows**, **Linux**, and modern **Desktop Web Browsers**.

---

## 2. Technology Stack (Keep It Simple & Strictly Typed)
- **Desktop Shell:** **Tauri v2** (thin native WebView wrapper — zero orchestration logic in Tauri IPC so Web and Desktop stay 100% identical).
- **Orchestration Daemon (`crates/`):** **Rust** (`tokio`, `axum` HTTP + WebSockets, `petgraph` SCC + flow scheduler, `portable-pty` + `vt100` + `agent-client-protocol`, `sqlx` SQLite WAL, `blake3` + `reflink-copy` CAS).
- **End-to-End Type Bridge:** **`specta` (v2 / `specta-typescript`)** — Rust structs, branded Newtype IDs, and tagged enums auto-generate all TypeScript contracts. Never hand-write duplicate wire types.
- **TypeScript Toolchain:** **TypeScript 7 (`typescript@^7.1`, native Go compiler)** using parallel `tsc --build --checkers 4` + **`oxlint` with `oxlint-tsgolint@7`** (`oxlint --type-aware`) for Go-powered type-aware linting.
- **Frontend (`packages/`):** **React 19**, **Vite 7**, **`@xyflow/react` (v12)**, **Zustand**, **Tailwind CSS v4**.
- **Asset Viewers (Inspector-only):** `@xterm/xterm`, CodeMirror 6, React Three Fiber, HTML5 Range media.
- **Coded Agent Workers:** Local **Bun** (TypeScript) and **`uv`** (Python) JSON-RPC worker processes.

---

## 3. Zero-Credential Policy & Host-Native Isolation (NO DOCKER)
1. **Zero Credentials in App:**
   - **NEVER** build API key inputs, secret vaults, OAuth token stores, `.env` LLM key loaders, or billing proxies.
   - CLI harnesses run directly as the local OS user to inherit active terminal sessions, user subscriptions, SSH agents, and OS keyrings.
2. **Docker Is BANNED:**
   - Containers break host TTY/ConPTY session inheritance, keychain access, and local CLI subscriptions.
3. **Host-Native Isolation:**
   - **Git Worktrees:** Every parallel Flow branch—and every parallel development agent—runs inside an isolated `git worktree`. Loop iterations commit sequential snapshots to hidden refs (`refs/flows/<run_id>/<node_id>/iter_<n>`) for zero-copy rollback on quota/time breaks.
   - **Instance Isolation:** The daemon MUST always honor `--data-dir <PATH>` (`FLOW_DATA_DIR`) and `--port <PORT>` (including `127.0.0.1:0` ephemeral ports). Never hardcode global paths or fixed ports.
   - **Process Tree Cleanup:** Use Unix process groups (`setpgid`) on macOS/Linux and **Windows Job Objects** (`KILL_ON_JOB_CLOSE`) on Windows.

---

## 4. Coding Principles: Strict Types, Interfaces, Functional Core
1. **Make Illegal States Unrepresentable:**
   - Use branded Newtypes (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`, `NonZeroU32`) rather than raw `String` or `u32`.
   - Rust engine/contract crates enforce `#![forbid(unsafe_code)]` and `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]`.
   - TypeScript enforces `strict: true`, `noUncheckedIndexedAccess: true`, `exactOptionalPropertyTypes: true`, `isolatedDeclarations: true`, exhaustive `satisfies never` switches, and **zero `any` or unsafe `as` casts**.
2. **Interfaces & Traits First:**
   - Define boundaries in `crates/flow-contracts` (`HarnessAdapter`, `AssetStore`, `WorktreeDriver`, `NodeExecutor`, `LoopPolicy`) and `packages/contracts` (`NodePlugin`, `InspectorPlugin`, `PortSchema`) before writing implementations.
3. **Functional Core, Imperative Shell:**
   - Graph SCC cycle validation, port typechecking, `evaluate_loop_break()`, topological scheduling decisions, and stream parsers MUST be **pure functions** over immutable data.
   - Isolate all mutable I/O (PTYs, `git` CLI, SQLite, filesystem, WebSockets) in thin boundary adapters.
4. **Compile-Time Workspace Micro-Modules (No Runtime Micro-Frontends):**
   - Do **NOT** use Module Federation or iframes (avoids duplicate bundles and WebView WebGL context exhaustion).
   - Isolate features via `pnpm` workspace packages (`contracts`, `domain`, `ui`, `canvas`, `nodes/*`, and lazy-loaded `inspectors/*`) wired through a typed `PluginRegistry` with TypeScript 7 project references (`composite: true`).

---

## 5. Repository Layout
```text
/
├── AGENTS.md                 # Single source of truth for all coding agents
├── CLAUDE.md                 # Contains "@AGENTS.md"
├── tsconfig.base.json        # TypeScript 7 (Go native compiler) strict config
├── crates/
│   ├── flow-contracts/       # Branded IDs, FlowValue, LoopPolicy, traits + specta
│   ├── flow-engine/          # Pure functional graph typechecker, SCC loop & DAG scheduler
│   ├── flow-harnesses/       # ACP, headless JSON, PTY adapters + token/quota parsers
│   ├── flow-git-cas/         # Git worktree driver (iter_N refs) + BLAKE3/reflink CAS
│   ├── flow-daemon/          # Axum HTTP/WS server & SQLite persistence
│   └── flow-tauri/           # Thin Tauri v2 desktop wrapper booting flow-daemon
├── packages/
│   ├── contracts/            # specta-generated TS types + UI plugin interfaces
│   ├── domain/               # Pure TS graph port validator & Zustand selectors
│   ├── ui/                   # Reusable stateless UI primitives
│   ├── canvas/               # React Flow graph shell (lightweight cards + loop edges)
│   ├── nodes/                # Isolated node plugins (harness, code, loop-guard, input)
│   └── inspectors/           # Lazy-loaded terminal, 3D, video, and diff drawers
└── tests/
    └── fixtures/             # Deterministic fake CLI scripts (tokens, 429 quotas, assets)
```

---

## 6. Pragmatic Testing Strategy
- **Core Behavior & Breakers:** Test trait contracts, graph port typechecking, parallel fan-out, cyclic loop termination (data predicate, max iterations, timeout, token limit, and quota exhaustion rollback), worktree isolation, and CAS integrity.
- **Fake CLI Harnesses Only:** **NEVER** call real paid CLIs in automated tests. Use deterministic scripts in `tests/fixtures/` emitting realistic JSON token usage and simulated quota signals.
- **No Test Bloat:** Do not write redundant permutation tests or test guarantees already enforced by Rust/TypeScript 7 types.
- **Single Viewport Baseline:** Run UI tests only against a `1440x900` desktop viewport; skip mobile/multi-resolution matrices.

---

## 7. Branching & Parallel Multi-Agent Workflow

### Branch Hierarchy
1. `main` — Protected trunk. **Agents MUST NEVER commit or push directly to `main`.**
2. `feat/<feature-name>` — **Feature Integration Branch** for human review and verification gates.
3. `agent/<feature-name>/<task-slug>` — **Parallel Agent Sub-Branches** when multiple agents collaborate on one feature.

### Parallel Agent Protocol
1. **Commit Contracts First:** Commit shared Rust traits and `specta` exports on `feat/<feature-name>` before branching parallel agents.
2. **One Git Worktree per Agent:**
   ```bash
   git worktree add ../wt-<feature-name>-<task-slug> -b agent/<feature-name>/<task-slug> feat/<feature-name>
   ```
   Modify only your assigned crate or `packages/*` slice and use an isolated `--data-dir`.
3. **Integrate Back to Feature Branch:** Pass checks locally, rebase onto `feat/<feature-name>`, merge into `feat/<feature-name>`, and remove the agent worktree.

### Mandatory Pre-Main Verification Gate
Stop on `feat/<feature-name>` and present all five results before requesting human merge approval to `main`:
1. **Strict Rust Compile & Lint:** `cargo clippy --workspace --all-targets -- -D warnings`
2. **Specta Sync + TS 7 Native Check & Lint:** `pnpm run types:verify && pnpm exec tsc --build --checkers 4 && pnpm exec oxlint --type-aware`
3. **Backend Functional & Cycle Tests:** `cargo test --workspace`
4. **Frontend Core Flow Tests:** `pnpm test` (`1440x900` desktop baseline)
5. **Diff Review Summary:** `git log --oneline main..feat/<feature-name>` and `git diff --stat main...feat/<feature-name>`