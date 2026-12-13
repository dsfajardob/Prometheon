# AGENTS.md — Project Architecture & Agent Operating Manual

## 1. Product Scope
Cross-platform desktop and web orchestrator for CLI-based LLM harnesses (`agy`, `claude`, `codex`, `pi`, `opencode`, `hermes`) and declarative role/user agents.
- **Core Concept:** Everything executes as a **Flow** (state-guarded directed graph supporting bounded cycles, **Rounds**, and personalized **Turns**, always anchored by `Start` and `End` nodes).
  - **Flow Nodes (`[Start, Input, Agent, Loop, End]`):**
    - **`Start` / `End`:** Explicit entry (`▷ Start`) and terminal (`□ End`) anchors present on every flow graph. `End` (`□ End`) is a strict visual-only termination anchor derived from the final turn (zero ports `inputs: []` / `outputs: []`, non-executable, and disallowed as a connection endpoint).
    - **`Input`:** Feeds workspace repositories or media/context (`Workspace`, `Text`, `Code`, `Image`, `Video`).
    - **`Agent`:** Binds to any pre-configured CLI harness or config-backed agent (or `AutoDecision` / `LoopRouter` / `HumanReview` gate), belongs to a visual **Turn** container, visibly displays its typed **Output** (`Any`, `Code`, `Asset`, `Cards`, `Verdict`, `Text`, `Data`), and connects via **Output Handoff**, **Conversation (Talk-Line)**, or **Next Round** edges. Session `Board` (Kanban) availability is strictly contract-driven by `OutputContract::Cards` / `OutputKind::Cards` (on any agent, turn `output_spec`, turn outputs, or linked flow)—never hardcoded agent names.
    - **`Loop`:** Packages agents in a bounded iterative cycle via explicit `LoopBack` edges.
- **Pure Code Classes vs. External File Definitions (Agents, Flows & Sessions):**
  - **Harnesses & Agents:** Every CLI harness (`AntigravityHarness` / `agy` including Nano Banana asset generation, `ClaudeCodeHarness` / `claude`, `CodexHarness` / `codex`, `PiHarness` / `pi`, `OpenCodeHarness` / `opencode`, `HermesHarness` / `hermes`) MUST be a concrete struct/class implementing `CliHarnessBackend`, while user/preset agents are declarative JSON config files (`definitions/agents/*.json` + `{FLOW_DATA_DIR}/agents/<id>.json`) pointing to those harness classes.
  - **Flow Engine, Flow & Session Definitions:** Core flow compilation, `Start`/`End` invariants, turn/round grouping, and cycle execution MUST live in pure code classes (`TurnRoundFlowEngine` implementing `FlowEngineBackend`), while Created Flows (`{FLOW_DATA_DIR}/flows/<id>.json`), Flow Templates (`definitions/flows/*.json` + `{FLOW_DATA_DIR}/flow-templates/<id>.json`), and Session Templates (`definitions/sessions/*.json` + `{FLOW_DATA_DIR}/session-templates/<id>.json`) are declarative JSON definitions.
  - **Versioned Definitions Bundle & Schema-Validated Import/Export:** Versioned defaults in `definitions/{agents,flows,sessions}/*.json` are validated and synced to the offline bundle (`packages/domain/src/generatedDefinitions.ts`) via `scripts/sync-definitions.mjs` and loaded at runtime by `flow-daemon` (`FLOW_DEFINITIONS_DIR` / embedded fallback) and `DefinitionRegistry` (`@prometheon/domain`) alongside `{FLOW_DATA_DIR}/{agents,flows,flow-templates,session-templates}/*.json`. Both Rust (`flow-daemon`) and TypeScript (`DefinitionRegistry`) enforce schema-validated JSON import/export (schema version, safe IDs, `harness_class` / `engine_class` alignment, visual-only `End` checks, and zero-credential secret scanning).
- **Bounded Cycles:** Every cycle MUST declare a `LoopPolicy` that breaks deterministically on **ExecutionContext** signals: **data predicates**, **iteration caps (`NonZeroU32`)**, **wall-clock timeouts**, **token budgets**, or **CLI subscription quota warnings/exhaustion**.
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
   - Define boundaries in `crates/flow-contracts` (`CliHarnessBackend`, `HarnessAdapter`, `AssetStore`, `WorktreeDriver`, `NodeExecutor`, `LoopPolicy`) and `packages/contracts` (`NodePlugin`, `InspectorPlugin`, `PortSchema`) before writing implementations.
   - Evolve existing Specta wire structs non-destructively using `#[serde(default, skip_serializing_if = "Option::is_none")] pub field: Option<T>` so generated TypeScript types stay backward-compatible under `exactOptionalPropertyTypes: true`.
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
├── definitions/              # Versioned external JSON definitions (synced + runtime-loaded)
│   ├── agents/               # Built-in raw CLI & role agent config JSONs (*.json)
│   ├── flows/                # Built-in FlowConfigFile template JSONs (*.json)
│   └── sessions/             # Built-in SessionTemplateConfigFile JSONs (*.json)
├── scripts/
│   ├── sync-definitions.mjs  # Validates definitions/*.json & generates offline TS bundle
│   └── verify-types.mjs      # Verifies Specta TypeScript contract parity
├── crates/
│   ├── flow-contracts/       # Branded IDs, FlowValue, LoopPolicy, CliHarnessBackend + specta
│   ├── flow-engine/          # Pure functional graph typechecker, SCC loop & DAG scheduler
│   ├── flow-harnesses/       # Concrete CLI harness classes, adapters + token/quota parsers
│   ├── flow-git-cas/         # Git worktree driver (iter_N refs) + BLAKE3/reflink CAS
│   ├── flow-daemon/          # Axum HTTP/WS server, SQLite WAL & definitions/FLOW_DATA_DIR JSON store
│   └── flow-tauri/           # Thin Tauri v2 desktop wrapper booting flow-daemon
├── packages/
│   ├── contracts/            # specta-generated TS types + UI plugin interfaces
│   ├── domain/               # Harness classes, DefinitionRegistry, generatedDefinitions & Zustand stores
│   ├── ui/                   # Reusable stateless UI primitives & folder picker modal
│   ├── canvas/               # Home, 9-view Sessions, Flows directory/turn-graph & Workspaces
│   ├── nodes/                # [Input, Agent, Loop] node plugins + AgentCard & InsideAgentEditor
│   └── inspectors/           # Lazy-loaded terminal, 3D, video, and diff drawers
└── tests/
    └── fixtures/             # Deterministic fake CLI scripts (tokens, 429 quotas, assets)
```

---

## 6. UI & UX Design Principles (Sober, Minimalist, User-Centric)
1. **Sober Matte Carbon Palette:**
   - Ground every screen in deep matte carbon (`#0b0b0d` canvas background, `#121215` elevated panels/cards, `border-zinc-800` hairlines, `text-zinc-100` primary copy, `text-zinc-400` secondary metadata).
   - Reserve saturated color strictly for semantic signals: emerald (`Valid` / `Succeeded`), sky (`Output` forward handoff), soft violet (`Conversation` talk-line), amber (`LoopBack` / `Needs you` / `Nano Banana`), and rose (`Failed` / `Quota Exhausted`). Avoid decorative gradients or visual noise.
2. **User Mental Models Over Engine Jargon:**
   - Never expose raw scheduler terminology (`Parallel Fan-Out`, `Bounded Loop`, `LoopController`, `SCC`) as primary UI labels.
   - Speak in clear workflow terms:
     - **Home:** `Needs you` (human-in-the-loop gates), `Continue` (active/resumable runs), `The last 30 days` (health & usage), and `Projects` (native folder-picker backed).
     - **Sessions:** Personalized user-authored **Turns** (with `None`, `Optional`, or `Required` outputs) across 9 focused views (`Summary`, `Turn`, `Board`, `Plan`, `Graph`, `Usage`, `Assets`, `Timeline`, `Replay` — never `Retrospective`).
     - **Flows:** Keep the **Flows Directory Page** strictly focused on **Created Flows** (at the beginning, `+ New Flow`) and **Templates** (at the end) with miniature graph previews and confirmation modals on every `Duplicate` and `Delete` action; open the **Dedicated Flow Graph View** as a separate screen featuring an upper Turn & Round timeline, a left drag-and-drop Agents & Nodes palette, `▷ Start` and `□ End` nodes, and visual Turn containers framing the graph.
3. **Visible Capabilities, Commands & Outputs:**
   - Every Agent page MUST surface its backing CLI harness class, interactive personalized commands (`/status`, `/usage`, etc.), and—for non-raw agents—its declarative config JSON (`agents/<id>.json`).
   - Every Agent node on a flow graph MUST visibly display its assigned **Turn** and declared **Output Type** (`code`, `asset`, `any`, `cards`, `verdict`, `text`, `data`).
4. **Progressive Disclosure & Native Ergonomics:**
   - Keep node cards lightweight on the canvas; mount heavy editors, logs, config JSON previews, and media viewers lazily on demand. Always provide browsable host folder pickers rather than forcing users to type raw filesystem paths.

---

## 7. Pragmatic Testing Strategy
- **Core Behavior & Breakers:** Test trait contracts, concrete harness classes & personalized commands, declarative agent config files, graph port typechecking, parallel fan-out, cyclic loop termination (data predicate, max iterations, timeout, token limit, and quota exhaustion rollback), worktree isolation, and CAS integrity.
- **Fake CLI Harnesses Only:** **NEVER** call real paid CLIs in automated tests. Use deterministic scripts in `tests/fixtures/` emitting realistic JSON token usage and simulated quota signals, and always pass `Stdio::null()` + bounded timeouts when probing CLI binaries so tests never hang on interactive TTY prompts.
- **No Test Bloat:** Do not write redundant permutation tests or test guarantees already enforced by Rust/TypeScript 7 types.
- **Single Viewport Baseline:** Run UI tests only against a `1440x900` desktop viewport; skip mobile/multi-resolution matrices.

---

## 8. Branching & Parallel Multi-Agent Way of Work

### Role Split & Quota Discipline
- **Carbon (Primary Orchestrator & Validator):** Owns specification discovery, shared `crates/flow-contracts` + `specta` schema commits (`packages/contracts/src/bindings.ts`), architectural audits of subagent definition/registry code, worktree merge gates, and final E2E validation. Leaves implementation edits exclusively to parallel worktree implementers.
- **High-Reasoning Worktree Workforce (`Model: "pro"` / `xhigh` tier):** Fan out across 3–4+ fine-grained, non-overlapping crate or `packages/<slice>` git worktrees per wave. Decouple sibling UI worktrees at compile time by defaulting new optional component props to Zustand store / `DefinitionRegistry` selectors so sibling slices compile and test independently without merge conflicts.
- **Prompt Subagent Termination & 95% Quota Guard:** Terminate each subagent immediately upon worktree merge to free active sessions, keep subagent briefs scoped to exact file lists rather than full repo dumps, and monitor rolling CLI/model usage windows continuously—pausing new waves at **95%** rolling quota usage until the window refreshes, then resuming cleanly from committed checkpoints.

### Branch Hierarchy
1. `main` — Protected trunk. **Agents MUST NEVER commit or push directly to `main`.**
2. `feat/<feature-name>` — **Feature Integration Branch** for human review and verification gates.
3. `agent/<feature-name>/<task-slug>` — **Parallel Agent Sub-Branches** when multiple agents collaborate on one feature.

### Parallel Agent Protocol
1. **Audit Existing Tests & Commit Contracts First:** Check existing integration/UI tests for strict assertions before modifying shared schemas, then commit shared Rust traits and regenerated `specta` bindings (`packages/contracts/src/bindings.ts`) on `feat/<feature-name>` before branching worktrees.
2. **One Git Worktree per Agent (Sandbox-Friendly Layout):**
   ```bash
   git worktree add .worktrees/wt-<feature-name>-<task-slug> -b agent/<feature-name>/<task-slug> feat/<feature-name>
   ```
   - Modify **only** your assigned crate or `packages/<slice>/src` files so sibling worktrees merge conflict-free.
   - **Offline Worktree Verification:** Inside `.worktrees/*`, do **not** run `pnpm` (which triggers store/tarball network checks in sandboxed environments) or symlink root `node_modules`. Instead, link per-package `packages/<pkg>/node_modules` dependencies to the root workspace and invoke `./node_modules/.bin/tsc`, `./node_modules/.bin/oxlint`, `./node_modules/.bin/vitest`, and `~/.cargo/bin/cargo` directly. Clean temporary `node_modules` / `dist` links before committing the worktree.
3. **Integrate Back to Feature Branch:** Pass compile, lint, and unit tests inside the worktree, commit on `agent/<feature-name>/<task-slug>`, merge `--no-ff` into `feat/<feature-name>`, and remove the worktree and sub-branch immediately.

### Mandatory Pre-Main Verification Gate
Stop on `feat/<feature-name>` and present all five results before requesting human merge approval to `main`:
1. **Strict Rust Compile & Lint:** `cargo clippy --workspace --all-targets -- -D warnings`
2. **Specta Sync + TS 7 Native Check & Lint:** `pnpm run types:verify && pnpm exec tsc --build --checkers 4 && pnpm exec oxlint --type-aware`
3. **Backend Functional & Cycle Tests:** `cargo test --workspace`
4. **Frontend Core Flow Tests:** `pnpm test` (`1440x900` desktop baseline)
5. **Diff Review Summary:** `git log --oneline main..feat/<feature-name>` and `git diff --stat main...feat/<feature-name>`
