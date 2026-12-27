# AGENTS.md — Project Architecture & Agent Operating Manual

## 1. Product Scope
Cross-platform desktop and web orchestrator for CLI-based LLM harnesses (`agy`, `claude`, `codex`, `pi`, `opencode`, `hermes`) and declarative role/user agents.
- **Core Concept:** Everything executes as a **Flow** (a directed acyclic graph of **Steps** anchored by `Start`, Entry `Inputs`, and `End` nodes, where bounded iterative **Loops**—whose iterations are **Rounds**—and multi-turn agent **Conversations** are scoped cleanly inside Steps).
  - **Flow Nodes (`[Start, Input, Agent, Loop, End]`):**
    - **`Start` / `End`:** Explicit entry (`▷ Start`) and terminal (`□ End`) anchors present on every flow graph. `End` (`□ End`) is a strict visual-only termination anchor derived from the final step (zero ports `inputs: []` / `outputs: []`, non-executable, and disallowed as a connection endpoint).
    - **`Input`:** Feeds workspace repositories or media/context (`Workspace`, `Text`, `Code`, `Image`, `Video`), framed as explicit Flow Entry Inputs (`▷ Start → Inputs → Step 1`) rather than orphan nodes inside steps.
    - **`Agent`:** Binds to any pre-configured CLI harness or config-backed agent (or `AutoDecision` / `LoopRouter` / `HumanReview` gate), belongs to a visual **Step** container (each Step declaring an editable named & typed output `output_name · OutputKind` and optional `conversation_turns` for multi-turn collaborative conversations), visibly displays its typed **Output** (`Any`, `Code`, `Asset`, `Cards`, `Verdict`, `Text`, `Data`), and connects via **Output Handoff** or **Conversation (Talk-Line)** edges. Session `Board` (Kanban) availability is strictly contract-driven by `OutputContract::Cards` / `OutputKind::Cards` (on any agent, step/turn `output_kind` / `output_spec`, turn outputs, or linked flow)—never hardcoded agent names.
    - **`Loop`:** Packages agents inside a **Step** in a bounded iterative cycle via explicit `LoopBack` edges, where each iteration of the loop is one **Round**.
- **Pure Code Classes vs. External File Definitions (Agents, Flows & Sessions):**
  - **Harnesses & Agents:** Every CLI harness (`AntigravityHarness` / `agy` including Nano Banana asset generation, `ClaudeCodeHarness` / `claude`, `CodexHarness` / `codex`, `PiHarness` / `pi`, `OpenCodeHarness` / `opencode`, `HermesHarness` / `hermes`) MUST be a concrete struct implementing `CliHarnessBackend` (`crates/flow-harnesses/src/classes/`, registered in `DefaultHarnessRegistry`, described by `definitions/harnesses/<id>.json`), while user/preset agents are declarative JSON config files (`definitions/agents/*.json` + `{FLOW_DATA_DIR}/agents/<id>.json`) pointing to those harness classes. Agents that belong to one project live only in that workspace's store. A flow file names its agents by id (`NodeKind::Agent`); the pure binder (`crates/flow-engine/src/agent_binding.rs`) turns them into runnable harness nodes when a run starts, so a flow file never holds a command line. Which CLIs are installed has one source: `GET /api/harnesses` (descriptor plus detection, read from one cache in the daemon), refreshed only by `POST /api/harnesses/refresh`.
  - **Flow Engine, Flow & Session Definitions:** Core flow compilation, `Start`/`End` invariants, turn/round grouping, and cycle execution MUST live in pure code classes (`TurnRoundFlowEngine` implementing `FlowEngineBackend`), while Created Flows (`{FLOW_DATA_DIR}/flows/<id>.json`), Flow Templates (`definitions/flows/*.json` + `{FLOW_DATA_DIR}/flow-templates/<id>.json`), and Session Templates (`definitions/sessions/*.json` + `{FLOW_DATA_DIR}/session-templates/<id>.json`) are declarative JSON definitions.
  - **Versioned Definitions Bundle & Schema-Validated Import/Export:** Versioned defaults in `definitions/{agents,flows,harnesses,sessions}/*.json` are validated and synced to the offline bundle (`packages/domain/src/generatedDefinitions.ts`) via `scripts/sync-definitions.mjs` and loaded at runtime by `flow-daemon` (`FLOW_DEFINITIONS_DIR` / embedded fallback) alongside `{FLOW_DATA_DIR}/{agents,flows,flow-templates,session-templates}/*.json`. The UI reads agents, flows and templates from the daemon; their bundled copies are read only when no daemon client exists (tests). After editing a shipped flow run `node scripts/sync-definitions.mjs` and `node scripts/export-compiled-flows.mjs`: the golden files in `tests/fixtures/compiled-flows/` pin what each shipped flow compiles to. Definition files are the truth for global agents and flows: at start the daemon rebuilds its index (`state.db`) from the shipped definitions with the user's files on top (a user file wins by id), and every write through the API writes the file first. Both Rust (`flow-daemon`) and TypeScript (`DefinitionRegistry`) enforce schema-validated JSON import/export (schema version, safe IDs, `harness_class` / `engine_class` alignment, visual-only `End` checks, and zero-credential secret scanning).
- **Bounded Cycles:** Every cycle MUST declare a `LoopPolicy` that breaks deterministically on **ExecutionContext** signals: **data predicates**, **iteration caps (`NonZeroU32`)**, **wall-clock timeouts**, **token budgets**, or **CLI subscription quota warnings/exhaustion**.
- **Target Platforms:** **macOS** (primary), **Windows**, **Linux**, and modern **Desktop Web Browsers**.

---

## 2. Technology Stack (Keep It Simple & Strictly Typed)
- **Desktop Shell:** **Tauri v2** (thin native WebView wrapper — zero orchestration logic in Tauri IPC so Web and Desktop stay 100% identical).
- **Orchestration Daemon (`crates/`):** **Rust** (`tokio`, `axum` HTTP + WebSockets, `petgraph` SCC + flow scheduler, `sqlx` SQLite WAL, `blake3` + `reflink-copy` CAS). CLI harnesses run as plain child processes in their own process group; there is no PTY layer yet.
- **End-to-End Type Bridge:** **`specta` (v2 / `specta-typescript`)** — Rust structs, branded Newtype IDs, and tagged enums auto-generate all TypeScript contracts. Never hand-write duplicate wire types.
- **TypeScript Toolchain:** **TypeScript 7 (`typescript@^7.1`, native Go compiler)** using parallel `tsc --build --checkers 4` + **`oxlint` with `oxlint-tsgolint@7`** (`oxlint --type-aware`) for Go-powered type-aware linting.
- **Frontend (`packages/`):** **React 19**, **Vite 7**, **`@xyflow/react` (v12)**, **Zustand**, **Tailwind CSS v4**, **`shadcn/ui` (`@prometheon/ui` / `components.json`)**, and the **OKLCH Dual-Theme Design System ([`DESIGN.md`](DESIGN.md))**.
- **Asset Viewers (Inspector-only):** `@xterm/xterm` and HTML5 media today; CodeMirror 6 and React Three Fiber are not installed yet (add them with the task that first needs them).
- **Optional Plugins:** installable, off until enabled, zero processes and zero prompt tokens when off (`docs/PLUGINS.md`, plan EPC-024). A plugin never stores credentials and keeps its data in `<workspace>/.prometheon/plugins/<id>/`. No plugin UI code loads at run time: community plugins declare their views as data that the host draws; first-party plugin screens are compiled into `packages/canvas/src/plugins/<id>/`.
- **Coded Agent Workers (not built yet):** Local **Bun** (TypeScript) and **`uv`** (Python) JSON-RPC worker processes.

---

## 3. Zero-Credential Policy & Host-Native Isolation (NO DOCKER)
1. **Zero Credentials in App:**
   - **NEVER** build API key inputs, secret vaults, OAuth token stores, `.env` LLM key loaders, or billing proxies.
   - CLI harnesses run directly as the local OS user to inherit active terminal sessions, user subscriptions, SSH agents, and OS keyrings.
   - **A secret is refused wherever an agent or a flow is written** (create, update, import, duplicate, file load): a key-shaped value, or a key variable with a value assigned, answers 422 with the field named. The bare NAME of an environment variable is allowed (`env_names`). The key shapes and the key variable names are data in `definitions/secret-patterns.json`, read by the daemon and by the UI.
   - **User text is never a CLI option:** a prompt goes after `--`, inside `--flag=value` or on stdin, and a model or effort id that starts with `-` or contains whitespace is refused. Every flag a harness class passes is confirmed against that CLI's own help (`checked_versions` in its descriptor; empty means unconfirmed).
2. **Docker Is BANNED:**
   - Containers break host TTY/ConPTY session inheritance, keychain access, and local CLI subscriptions.
3. **Host-Native Isolation:**
   - **Git Worktrees:** Every parallel Flow branch—and every parallel development agent—runs inside an isolated `git worktree`. Loop iterations commit sequential snapshots to hidden refs (`refs/flows/<run_id>/<node_id>/iter_<n>`) for zero-copy rollback on quota/time breaks. A run never checks out or merges into the user's branches: parallel branches meet by a merge at fan-in (a conflict fails that node), and on success the run publishes its work as a new branch `prometheon/run-<8 hex>[/<node>]`, listed as `result_branches` on the run. A workspace that is not a Git repository runs its nodes one after another in the folder itself.
   - **Instance Isolation:** The daemon MUST always honor `--data-dir <PATH>` (`FLOW_DATA_DIR`) and `--port <PORT>` (including `127.0.0.1:0` ephemeral ports). Never hardcode global paths or fixed ports.
   - **Process Tree Cleanup:** Use Unix process groups (`setpgid`) on macOS/Linux and **Windows Job Objects** (`KILL_ON_JOB_CLOSE`) on Windows.
4. **Work Lives in the Workspace (Prometheon Manages No Code, Assets or Outputs):**
   - This is a rule about the product at run time: the agents of a flow work inside the user's target project/workspace folder. (Coding agents building Prometheon itself keep working in this repository's `.worktrees/`, §8.) Everything flow agents produce and everything that records their work (Git worktrees, run scratch folders and logs, assets, sessions, turns, cards, runs, the event log, project settings) lives in `<workspace>/.prometheon/`, or in the workspace itself as the user's own files where a flow puts them.
   - `FLOW_DATA_DIR` holds only app-level config: agent, flow, harness and session-template definition files, app settings and the list of known workspaces. Never write code, assets, outputs, logs or records there. The one exception is an index for screens that span workspaces, which must be rebuildable from the workspaces alone.
   - Paths inside a workspace come only from `WorkspacePaths` (`crates/flow-contracts/src/workspace.rs`). `.prometheon/` is kept out of the user's Git status through `.git/info/exclude`; never edit the user's `.gitignore` for it.
   - A run or a session always has a workspace folder. Never fall back to the daemon's current directory.
   - Each workspace has one store (`<workspace>/.prometheon/store.db`). A read opens it read-only and takes no lock; only a write takes the folder lock, upgrades the schema and marks runs that a stopped daemon left behind as failed. Events are committed to the store before they are broadcast. A GET never changes state and never starts a process.

---

## 4. Coding Principles: Strict Types, Interfaces, Functional Core
1. **Make Illegal States Unrepresentable:**
   - Use branded Newtypes (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`, `NonZeroU32`) rather than raw `String` or `u32`.
   - Rust engine/contract crates enforce `#![forbid(unsafe_code)]` and `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]`.
   - TypeScript enforces `strict: true`, `noUncheckedIndexedAccess: true`, `exactOptionalPropertyTypes: true`, `isolatedDeclarations: true`, exhaustive `satisfies never` switches, and **zero `any` or unsafe `as` casts**.
2. **Interfaces & Traits First:**
   - Define boundaries in `crates/flow-contracts` (the traits `CliHarnessBackend`, `HarnessRegistry`, `HarnessAdapter`, `FlowEngineBackend`, `NodeExecutor`, `EventStore`, `AssetStore`, `WorktreeDriver`; `LoopPolicy` is plain data read by the pure `evaluate_loop_break()`) and `packages/contracts` (`NodePlugin`, `InspectorPlugin`, `HarnessScreenPlugin`, `SessionViewPlugin`, `OutputRendererPlugin`, `PortSchema`) before writing implementations.
   - Evolve existing Specta wire structs non-destructively using `#[serde(default, skip_serializing_if = "Option::is_none")] pub field: Option<T>` so generated TypeScript types stay backward-compatible under `exactOptionalPropertyTypes: true`.
3. **Functional Core, Imperative Shell:**
   - Graph SCC cycle validation, port typechecking, `evaluate_loop_break()`, topological scheduling decisions, and stream parsers MUST be **pure functions** over immutable data.
   - Isolate all mutable I/O (PTYs, `git` CLI, SQLite, filesystem, WebSockets) in thin boundary adapters.
4. **Compile-Time Workspace Micro-Modules (No Runtime Micro-Frontends):**
   - Do **NOT** use Module Federation or iframes (avoids duplicate bundles and WebView WebGL context exhaustion).
   - Isolate features via `pnpm` workspace packages (`contracts`, `domain`, `ui`, `canvas`, `nodes/*`, and lazy-loaded `inspectors/*`) wired through a typed `PluginRegistry` with TypeScript 7 project references (`composite: true`).

---

## 5. Repository Layout
This repo is the core. It sits in a workspace folder beside its sibling repos: `../plugins/<id>/`, `../languages/<tag>/` and `../themes/<id>/`, each its own git repo, plus `../theme-proposals/` (design input). The core never reads them, except `scripts/dev/sync-extensions.mjs` for the dev build. See `../AGENTS.md`.

```text
/
├── AGENTS.md                 # Architecture rules and operating manual for all coding agents
├── IMPLEMENTATION_PLAN.md    # What is built, in which order, by whom; live tracker and resume notes
├── CLAUDE.md                 # Contains "@AGENTS.md"
├── DESIGN.md                 # Canonical OKLCH Dual-Theme & shadcn/ui Design System spec
├── components.json           # shadcn/ui (nova + Tailwind v4) workspace configuration
├── tsconfig.base.json        # TypeScript 7 (Go native compiler) strict config
├── plugins/                  # Optional plugins (prometheon-plugin.json + stdio MCP server each); SDK guide in docs/PLUGINS.md
├── definitions/              # Versioned external JSON definitions (synced + runtime-loaded)
│   ├── agents/               # Built-in raw CLI & role agent config JSONs (*.json)
│   ├── flows/                # Built-in FlowConfigFile template JSONs (*.json)
│   ├── harnesses/            # One descriptor per CLI harness: models, efforts, commands, checked versions (*.json)
│   └── sessions/             # Built-in SessionTemplateConfigFile JSONs (*.json)
├── scripts/
│   ├── orchestration/        # Task briefs, worktrees, sub-agent dispatch, the verification gate and isolated UI captures
│   ├── sync-definitions.mjs  # Validates definitions/*.json & generates offline TS bundle
│   ├── export-compiled-flows.mjs # Refreshes tests/fixtures/compiled-flows after a shipped flow changes
│   └── verify-types.mjs      # Verifies Specta TypeScript contract parity
├── crates/
│   ├── flow-contracts/       # Branded IDs, FlowValue, LoopPolicy, CliHarnessBackend + specta
│   ├── flow-engine/          # Pure functional graph typechecker, agent binder, SCC loop & DAG scheduler
│   ├── flow-harnesses/       # Concrete CLI harness classes (src/classes/), DefaultHarnessRegistry, runner + token/quota parsers
│   ├── flow-git-cas/         # Git worktree driver (iter_N refs) + BLAKE3/reflink CAS
│   ├── flow-daemon/          # Axum HTTP/WS server, definition files in FLOW_DATA_DIR, the app's state.db & one SQLite store per workspace
│   └── flow-tauri/           # Thin Tauri v2 desktop wrapper booting flow-daemon
├── packages/
│   ├── contracts/            # specta-generated TS types + UI plugin interfaces
│   ├── domain/               # Daemon API clients, DefinitionRegistry, generatedDefinitions (bundle for tests) & Zustand stores
│   ├── ui/                   # Reusable stateless UI primitives & folder picker modal
│   ├── canvas/               # Home, 9-view Sessions, Flows directory/turn-graph, Workspaces, per-harness screens (src/harness/), Settings (src/settings/) & first-party plugin screens (src/plugins/<id>/, mounted only while that plugin is on)
│   ├── nodes/                # [Start, Input, Agent, Loop, End] node plugins + AgentCard & InsideAgentEditor
│   └── inspectors/           # Lazy-loaded log terminal, asset/diff panels and typed output renderers
└── tests/
    └── fixtures/             # Deterministic fake CLI scripts (tokens, 429 quotas, assets) & compiled-flow golden files
```

---

## 6. UI & UX Design Principles — Dual-Theme Design System ([`DESIGN.md`](DESIGN.md))
All frontend work across `packages/{ui,nodes,inspectors,canvas}` MUST follow **[`DESIGN.md`](DESIGN.md)** (**"Machined Titanium"** Light & **"Carbon Graphite"** Dark) without exception:
1. **Dual-Theme OKLCH Token Discipline (`DESIGN.md` §1–§3):**
   - **Light Default ("Machined Titanium" `:root`) & First-Class Dark Mode ("Carbon Graphite" `.dark`):** Recessed low-glare infinite graph viewport (`--canvas`) paired with elevated `--card` node surfaces, `1px` `--border` hairlines, and a 4-tier dark carbon luminance ladder (never pure `#000000` or white-on-white). Theme state (`Light / Dark / System`) persists zero-flash via `localStorage['prometheon.theme.v1']` (`packages/canvas/index.html` + `@prometheon/ui` `useTheme` / `ThemeToggle`) and binds directly to `@xyflow/react` `colorMode` and `@xterm/xterm` `buildTerminalPalette`.
   - **Zero Hardcoded Colors or `transition-all`:** Never use hardcoded hex values or raw Tailwind neutral/gray utilities (`bg-zinc-*`, `bg-slate-*`, `bg-gray-*`, `bg-neutral-*`, `bg-black`, `bg-white`, `dark:*`) in UI or graph components. Reference semantic `OKLCH` tokens (`bg-canvas`, `bg-background`, `bg-card`, `bg-popover`, `bg-muted`, `border-border`, `text-foreground`, `text-muted-foreground`, `--primary`, `--status-{idle,running,success,warning,error,accent}`, `--edge-*`, `--port-*`), standardize controls on `@prometheon/ui` `shadcn/ui` primitives (`components.json`), and apply `tabular-nums` to all live metrics, counters, zoom readouts, and timestamps.
2. **User Mental Models Over Engine Jargon:**
   - Never expose raw scheduler terminology (`Parallel Fan-Out`, `Bounded Loop`, `LoopController`, `SCC`) as primary UI labels.
   - Speak in clear workflow terms:
     - **Home:** `Needs you` (human-in-the-loop gates), `Continue` (active/resumable runs), `The last 30 days` (health & usage), and `Projects` (native folder-picker backed).
     - **Sessions:** Personalized user-authored **Turns** (with `None`, `Optional`, or `Required` outputs) across 9 focused views (`Summary`, `Turn`, `Board`, `Plan`, `Graph`, `Usage`, `Assets`, `Timeline`, `Replay` — never `Retrospective`).
     - **Flows:** Keep the **Flows Directory Page** strictly focused on **Created Flows** (at the beginning, `+ New Flow`) and **Templates** (at the end) with miniature graph previews and confirmation modals on every `Duplicate` and `Delete` action by default (the user may turn off in Settings only the confirmations of actions that can be undone, D-069); open the **Dedicated Flow Graph View** as a separate screen featuring an upper **Step DAG** timeline (showing each Step's named & typed output), a left drag-and-drop Agents & Nodes palette, `▷ Start`, framed Entry `Inputs`, visual **Step** containers (each with an editable `Out: <name> · <Kind>` popover and optional `Conversation · N turns` badge), inner-Step `Loop` packages (`Rounds`), `□ End`, and floating matte HUD chrome (`bg-popover/90 backdrop-blur-md`).
3. **Visible Capabilities, Commands & Outputs:**
   - Every Agent page MUST surface its backing CLI harness class, interactive personalized commands (`/status`, `/usage`, etc.), and—for non-raw agents—its declarative config JSON (`agents/<id>.json`).
   - Every Agent node on a flow graph MUST visibly display its assigned **Step** and declared **Output Type** (`code`, `asset`, `any`, `cards`, `verdict`, `text`, `data`), an `8px` semantic status dot (pulsing only when `Running`), `>= 14px` `.prometheon-port-handle` hit targets with live drag-time port compatibility feedback (`data-port-compatible`), Step-output-aware wireless **`⇥ In` / `⇢ Feeds` data portal chips** (referencing upstream named & typed Step outputs like `spec · Text` or `cards · Cards`, paired with matching payload pills on Step-to-Step DAG spine arrows and zero `"Data wires"` toggle clutter), and a self-contained `--status-accent` **On-Card `"Can talk"` footer chip** with a 1-click `Popover` peer checklist (never detached floor chips or synthetic hover/consult wires).
4. **Progressive Disclosure, Layout Stability & Keyboard Discipline (`DESIGN.md` §5):**
   - Keep node cards lightweight on the canvas; mount heavy editors, bottom-pinned streaming terminal logs (`XtermLogViewer`), config JSON previews, and media viewers lazily inside resizable drawers (`DrawerShell` / `LazyInspectorHost`, overlaying cleanly on `< 1280px` split-screen viewports so canvas layout never jumps). Guard all canvas keyboard shortcuts with `isEditableElementFocused`, support undo/confirmation on destructive multi-node deletions, and always provide browsable host folder pickers rather than forcing raw path entry.

---

## 7. Pragmatic Testing Strategy
- **Core Behavior & Breakers:** Test trait contracts, concrete harness classes & personalized commands, declarative agent config files, graph port typechecking, parallel fan-out, cyclic loop termination (data predicate, max iterations, timeout, token limit, and quota exhaustion rollback), worktree isolation, and CAS integrity.
- **Fake CLI Harnesses Only:** **NEVER** call real paid CLIs in automated tests. Use deterministic scripts in `tests/fixtures/` emitting realistic JSON token usage and simulated quota signals, and always pass `Stdio::null()` + bounded timeouts when probing CLI binaries so tests never hang on interactive TTY prompts.
- **No Test Bloat:** Do not write redundant permutation tests or test guarantees already enforced by Rust/TypeScript 7 types.
- **Single Viewport Baseline:** Run UI tests only against a `1440x900` desktop viewport; skip mobile/multi-resolution matrices.

---

## 8. Branching & Multi-Agent Way of Work

[`IMPLEMENTATION_PLAN.md`](IMPLEMENTATION_PLAN.md) is the single source of truth for what is built, in which order and by whom. It is a frozen archive that `scripts/orchestration/brief.py` parses: never read it whole. **Every session starts with [`STATUS.md`](STATUS.md) (the only live status file) and [`docs/plan/RULES.md`](docs/plan/RULES.md) (constraints, quota rules, routing, review levels); where this section and `RULES.md` differ, `RULES.md` wins.** The plan's hard constraints override everything else.

### Roles
- **Orchestrator:** owns the plan, the traits and wire types in `crates/flow-contracts`, the config schemas, the plugin interfaces in `packages/contracts`, and every merge decision. Answers sub-agents' questions and fixes the plan when a question exposes a gap.
- **Implementation sub-agents:** one task of the plan each, from a self-contained brief (`scripts/orchestration/brief.py <task id>`), in a worktree that is already prepared for them. They commit on their task branch only: they never merge, switch branches, create worktrees or run `dispatch.sh`. They may add wire types, optional fields and trait methods that have a default; changing an existing trait method or required field is an orchestrator decision. They never edit the plan, `AGENTS.md` or `DESIGN.md`.
- **Reviewers:** review the diff before every merge into a feature or epic branch. Findings go back to the implementer and only the fix is reviewed again. UI diffs are also checked against [`DESIGN.md`](DESIGN.md).
- **Quota:** check the sub-agent CLI's usage at every feature merge and pause dispatch when a rolling window is nearly used up; resume from the committed tracker.

### Branch Hierarchy
1. `main` — Protected trunk. **Agents MUST NEVER commit or push directly to `main`**, never force-push and never rewrite history.
2. `epic/<EPIC>-<name>` — One per epic of the plan, each starting at the tip of the previous one.
3. `feature/<EPIC>-<feature>` — One per feature, from its epic branch.
4. `task/<task id>` — One per task, from its feature branch, in the worktree `.worktrees/<task id>`.

### Rules Inside a Task Worktree (for whoever implements the task)
- Modify **only** the files the task names so sibling worktrees merge conflict-free.
- **Offline Worktree Verification:** Inside `.worktrees/*`, do **not** run `pnpm` (which triggers store/tarball network checks in sandboxed environments) or symlink root `node_modules`. `wt-new.sh` has already linked per-package `packages/<pkg>/node_modules` to the root workspace; invoke the root's `node_modules/.bin/tsc`, `oxlint`, `vitest` and `~/.cargo/bin/cargo` directly.

### Task Protocol
Steps marked *(orchestrator)* are never done by an implementation sub-agent.
1. **Contracts First:** Shared Rust traits, wire types and the regenerated `specta` bindings (`packages/contracts/src/bindings.ts`) are merged before the tasks that implement them start.
2. **One Git Worktree per Task** *(orchestrator)*:
   ```bash
   scripts/orchestration/wt-new.sh <task id> task/<task id> feature/<EPIC>-<feature>
   scripts/orchestration/dispatch.sh <task id>      # the same, plus the brief and the sub-agent run
   ```
3. **Gate** *(implementer, then orchestrator again)*: `scripts/orchestration/gate.sh <worktree> [--rust]` must exit 0 (TypeScript build, type-aware lint, UI tests, `DESIGN.md` token check, the generated definitions bundle check and, with `--rust`, the Specta sync check, `cargo clippy -D warnings` and `cargo test`). Add `--rust` whenever the diff touches `crates/` or `packages/contracts/src/bindings.ts`. Act on its exit status, never on filtered output. The implementer then commits on `task/<task id>` and stops.
4. **Review, Then Merge** *(orchestrator)*: After the review passes, merge `--no-ff` into the feature branch and remove the worktree, the task branch and `target/wt-<task id>` immediately. A finished feature passes the gate and a review as a whole and is then merged `--no-ff` into its epic branch.
5. **Record It** *(orchestrator)*: After every merged task, update the tracker and the resume notes in `IMPLEMENTATION_PLAN.md` and commit.

### Verification Gate Before Any Merge Request to `main`
Present all five results on the epic branch before asking a human to merge to `main`:
1. **Strict Rust Compile & Lint:** `cargo clippy --workspace --all-targets -- -D warnings`
2. **Specta Sync + TS 7 Native Check & Lint:** `pnpm run types:verify && pnpm exec tsc --build --checkers 4 && pnpm exec oxlint --type-aware`
3. **Backend Functional & Cycle Tests:** `cargo test --workspace`
4. **Frontend Core Flow Tests & `DESIGN.md` Token Compliance:** `pnpm test` (`1440x900` desktop baseline) + zero hardcoded color/`transition-all` matches per [`DESIGN.md`](DESIGN.md) §6
5. **Diff Review Summary:** `git log --oneline main..<epic branch>` and `git diff --stat main...<epic branch>`
