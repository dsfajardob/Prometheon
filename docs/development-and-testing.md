# Prometheon Development & Testing Guide

This guide covers local development workflows, end-to-end Rust-to-TypeScript contract evolution (`specta` v2 -> TypeScript 7), the deterministic `fake-harness` testing architecture, the complete test suite inventory, and the multi-agent Git worktree + Pre-Main Verification Gate workflow.

> **Core Constraints (`AGENTS.md`):**
> - **Zero Credentials:** Never add API key inputs, secret vaults, OAuth token stores, or `.env` LLM key loaders. CLI harnesses run directly as the local OS user.
> - **No Docker:** All workflows, tests, and agents run natively on the host OS using isolated `git worktree` checkouts and isolated `--data-dir` / ephemeral `--port 0` daemon instances.
> - **SPEC-001 Scope:** This guide documents the implemented SPEC-001 vertical slice (6 Rust crates + 6 `pnpm` workspace packages). Deferred SPEC-002/003 milestones—such as Bun/`uv` coded-agent worker fixtures, interactive PTY/ACP harness tests, and 3D/video/CodeMirror inspector suites—are not yet implemented.

---

## 1. Prerequisites & Workspace Overview

### Required Host Tooling

| Tool | Expected Version / Notes |
| --- | --- |
| **Rust & Cargo** | Rust edition `2024` toolchain (`cargo`, `clippy`) |
| **Node.js** | Modern LTS (used by `scripts/verify-types.mjs` and `tests/fixtures/fake-harness.mjs`) |
| **pnpm** | `pnpm@12.29.0` (declared in `package.json`) |
| **Git** | Standard host `git` CLI supporting `git worktree` and `git update-ref` |

### Key Frontend Toolchain Versions (`package.json`)

- **TypeScript 7 Native Go Compiler:** `typescript@7.1.1-rc` (`tsc --build --checkers 4`)
- **Type-Aware Linter:** `oxlint@^1.97.0` + `oxlint-tsgolint@^7.0.2009` (`oxlint --type-aware`)
- **Test Runner:** `vitest@^5.1.2` with `happy-dom@^21.0.4` (`1440x900` desktop viewport baseline)
- **Bundler:** `vite@^7.3.8` (`packages/canvas/vite.config.ts`)

### Initial Install

```bash
pnpm install
cargo check --workspace
```

### Root `package.json` Scripts

| Command | Underlying Action |
| --- | --- |
| `pnpm run types:export` | `cargo run --manifest-path crates/flow-contracts/Cargo.toml --bin export-types -- packages/contracts/src/bindings.ts` |
| `pnpm run types:verify` | `node scripts/verify-types.mjs` (verifies `bindings.ts` matches Rust contracts with `--check`) |
| `pnpm run typecheck` | `pnpm exec tsc --build --checkers 4` |
| `pnpm run lint` | `pnpm exec oxlint --type-aware` |
| `pnpm run build` | `pnpm --filter @prometheon/canvas build` |
| `pnpm run dev` | `pnpm --filter @prometheon/canvas dev` |
| `pnpm test` | `pnpm exec vitest run` |

---

## 2. Local Development Workflows

### 2.1 Running One or More Isolated `flow-daemon` Instances

`flow-daemon` never relies on hardcoded global directories or ports. Always isolate concurrent dev or agent instances with distinct `--data-dir` (or `FLOW_DATA_DIR`) and `--port` values:

```bash
# Instance A (default port 3000)
cargo run -p flow-daemon -- \
  --data-dir /tmp/prometheon-dev-a \
  --host 127.0.0.1 \
  --port 3000 \
  --max-concurrency 4

# Instance B (isolated port 4100 and separate SQLite/CAS/worktree root)
FLOW_DATA_DIR=/tmp/prometheon-dev-b \
  cargo run -p flow-daemon -- --port 4100

# Instance C (OS-assigned ephemeral loopback port)
cargo run -p flow-daemon -- --data-dir /tmp/prometheon-ephemeral --port 0
```

When `--port 0` is used, read the resolved origin from startup logs:

```text
INFO flow_daemon: Prometheon flow-daemon ready url=http://127.0.0.1:54321
```

> **Tip (`fake-harness` on `PATH`):** The built-in starter templates in `packages/domain/src/templates.ts` (`Parallel Fan-Out` and `Bounded Loop`) invoke `cli_bin: "fake-harness"`. Add `tests/fixtures` to your `PATH` before launching `flow-daemon` to run those templates immediately with zero real LLM calls:
> ```bash
> export PATH="$PWD/tests/fixtures:$PATH"
> ```

---

### 2.2 Running the Vite Dev Server (`packages/canvas`)

`packages/canvas/vite.config.ts` serves the Flow Workbench on `http://127.0.0.1:5173` and proxies all `/api` HTTP requests and WebSocket upgrades (`ws: true`) to `process.env.FLOW_DAEMON_ORIGIN ?? 'http://127.0.0.1:3000'`.

```bash
# Default: proxies /api -> http://127.0.0.1:3000
pnpm run dev

# Targeting an isolated daemon running on port 4100
FLOW_DAEMON_ORIGIN=http://127.0.0.1:4100 pnpm run dev
```

For direct cross-origin API calls without the Vite proxy (permitted by `CorsLayer::permissive()` on `flow-daemon`), set `VITE_API_BASE_URL` (evaluated by `resolveApiBaseUrl()` in `packages/canvas/src/origin.ts`):

```bash
VITE_API_BASE_URL=http://127.0.0.1:4100 pnpm run dev
```

---

### 2.3 Building the Production SPA & Serving Directly from `flow-daemon`

Build the static frontend bundle into `packages/canvas/dist` (splitting `xterm`, `xyflow`, and `react-vendor` manual chunks while keeping `@prometheon/inspectors` lazy-loaded):

```bash
pnpm run build
```

Then serve both the SPA and `/api/*` from a single `flow-daemon` process:

```bash
cargo run -p flow-daemon -- \
  --data-dir /tmp/prometheon-prod-local \
  --port 3000 \
  --static-dir packages/canvas/dist
```

Open `http://127.0.0.1:3000` in any desktop browser. Because `resolveApiBaseUrl()` uses `window.location.origin` for `http:`/`https:`, API and WebSocket traffic automatically targets the serving daemon origin.

---

### 2.4 Running the Tauri v2 Desktop Shell (`flow-tauri`)

`flow-tauri` boots `flow-daemon` in-process on `127.0.0.1:0`, injects `window.__PROMETHEON_DAEMON_ORIGIN__` via WebView initialization script, and opens a `1440x900` native window.

```bash
# 1. Build the static frontend so flow-tauri auto-discovers packages/canvas/dist
pnpm run build

# 2. Launch the desktop shell with an isolated data directory
FLOW_DATA_DIR=/tmp/prometheon-tauri-dev cargo run -p flow-tauri
```

- If `FLOW_DATA_DIR` is omitted, `flow-tauri` uses the OS application data directory (`dev.prometheon.flow`), falling back to `{temp_dir}/prometheon-data`.
- If `packages/canvas/dist/index.html` has not been built yet, `flow-tauri` loads `WebviewUrl::App("index.html")`, which resolves to `devUrl` (`http://127.0.0.1:5173`) under Tauri dev workflows or the bundled fallback page `crates/flow-tauri/web-shell/index.html` (which verifies embedded daemon health via `window.__PROMETHEON_DAEMON_ORIGIN__`).

---

## 3. End-to-End Contract Evolution Workflow (`specta` v2 -> TypeScript 7)

All wire DTOs live in a **single source of truth**: `crates/flow-contracts/src/lib.rs`. Never hand-write duplicate wire interfaces in TypeScript or manually edit `packages/contracts/src/bindings.ts`.

### Step-by-Step Workflow

1. **Edit Rust contracts (`crates/flow-contracts/src/lib.rs` & `src/traits.rs`):**
   - Prefer branded Newtype wrappers (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`) and non-zero/enum types over raw primitives.
   - Derive `Serialize, Deserialize, Type` on every wire type.
2. **Register new top-level types (`crates/flow-contracts/src/export.rs`):**
   - Add `.register::<MyNewType>()` inside `collect_types()` so `specta` exports it deterministically.
3. **Export TypeScript bindings:**
   ```bash
   pnpm run types:export
   ```
   This builds and runs `crates/flow-contracts/src/bin/export_types.rs` (`export-types`) to overwrite `packages/contracts/src/bindings.ts`.
4. **Update TypeScript consumers:**
   - Update runtime parsers in `packages/domain/src/apiClient.ts` (all responses and WebSocket `RunEvent` frames are validated strictly without `any` or unsafe `as` casts).
   - Update any exhaustive `satisfies never` switches across `packages/contracts/src/plugins.ts`, `packages/domain/`, `packages/nodes/`, and `packages/inspectors/`.
5. **Verify sync, TS 7 build, and type-aware linting:**
   ```bash
   pnpm run types:verify && pnpm run typecheck && pnpm run lint
   ```
   `scripts/verify-types.mjs` invokes `export-types packages/contracts/src/bindings.ts --check` (automatically adding `~/.cargo/bin` to `PATH` when needed) and exits non-zero if `bindings.ts` drifts from Rust contracts by even a single byte.

### Specta v2 (`=2.0.0-rc.29`) Conventions & Gotchas

`Cargo.toml` pins `specta = "=2.0.0-rc.29"`, `specta-serde = "=0.0.16"`, `specta-typescript = "=0.0.16"`, and `specta-util = "=0.0.16"`. Follow these exact conventions when adding fields:

1. **Annotate `u64`, `usize`, and `f64` fields with `specta_typescript::Number`:**
   Specta v2 rejects `u64`/`usize` export by default (to guard against JS `BigInt` precision loss) unless explicitly mapped to JS `number`. Annotate fields as done across `crates/flow-contracts/src/lib.rs`:
   ```rust
   #[specta(type = specta_typescript::Number)]
   pub size_bytes: u64,

   #[specta(type = Option<specta_typescript::Number>)]
   pub max_duration_ms: Option<u64>,

   #[specta(type = specta_typescript::Number)]
   pub predicate_index: usize,
   ```
2. **`serde_json::Number` Remapping:**
   `crates/flow-contracts/src/export.rs` applies a `specta_util::Remapper` rule mapping `<serde_json::Number as Type>` -> `<specta_typescript::Number as Type>` so `serde_json::Value` exports cleanly as:
   ```ts
   export type Value = null | boolean | number | string | Value[] | { [key in string]: Value };
   ```
3. **Wire-Accurate Serde Formatting:**
   `render_typescript()` calls `Typescript::default().export(&types, specta_serde::Format)`, emitting exact externally-tagged union types that match `serde_json` at runtime.

### Compiler & Linter Enforcement

- **Rust workspace crates** enforce `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]` everywhere and `#![forbid(unsafe_code)]` across every crate and module (`flow-contracts`, `flow-engine`, `flow-git-cas`, `flow-daemon`, `flow-tauri`, plus `coalescer`, `parser`, and `runner` in `flow-harnesses`), isolating OS process-group/Job-Object FFI solely in `crates/flow-harnesses/src/platform.rs`.
- **TypeScript 7 (`tsconfig.base.json`)** enforces `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, `isolatedDeclarations`, `isolatedModules`, `verbatimModuleSyntax`, `noImplicitOverride`, `noFallthroughCasesInSwitch`, and project references (`composite: true` across the 6 packages listed in root `tsconfig.json`).
- **Oxlint (`.oxlintrc.json`)** runs with `--type-aware` (`oxlint-tsgolint@7`), turning `typescript/no-explicit-any`, `typescript/no-unsafe-type-assertion`, `typescript/no-floating-promises`, `typescript/no-misused-promises`, and `typescript/switch-exhaustiveness-check` into hard errors. Auto-generated `packages/contracts/src/bindings.ts` is explicitly ignored in `.oxlintrc.json`.

---

## 4. Testing Architecture & `tests/fixtures/fake-harness`

### Pragmatic Testing Rules

- **Fake CLI Harnesses Only:** Automated tests **never** invoke paid or network-dependent CLIs (`claude`, `codex`, `agy`, `pi`, `hermes`). All harness E2E and daemon integration tests execute `tests/fixtures/fake-harness`.
- **Host-Native Isolation:** Rust integration tests spin up temporary Git repos (`tempfile::TempDir`), isolated `--data-dir` trees, and ephemeral `127.0.0.1:0` servers.
- **Single Desktop Viewport Baseline:** Vitest (`vitest.config.ts`, `scripts/vitest.setup.ts`) runs all frontend tests in `happy-dom` pinned to `window.innerWidth = 1440` and `window.innerHeight = 900` (with lightweight `ResizeObserver` and `DOMMatrixReadOnly` shims).

### Cross-Platform Wrappers (`tests/fixtures/`)

| File | Platform | Implementation |
| --- | --- | --- |
| `tests/fixtures/fake-harness` | macOS / Linux | POSIX `#!/usr/bin/env sh` wrapper executing `exec node "$(dirname "$0")/fake-harness.mjs" "$@"` |
| `tests/fixtures/fake-harness.cmd` | Windows | Batch wrapper executing `@node "%~dp0fake-harness.mjs" %*` |
| `tests/fixtures/fake-harness.mjs` | All | Portable Node.js ESM CLI supporting both `--flag value` and `--flag=value` syntax |

### Environment Variables Consumed by `fake-harness.mjs`

Injected automatically by `HeadlessHarnessAdapter` (`crates/flow-harnesses/src/runner.rs`):

- `FLOW_ITERATION` — Current 1-based loop iteration (parsed as positive integer; defaults to `1`).
- `FLOW_NODE_ID` — Current node ID used in default edit/artifact contents (defaults to `'unknown-node'`).
- *(Also injected by `HeadlessHarnessAdapter`: `FLOW_RUN_ID`, `TMPDIR`, `TEMP`, `TMP`.)*

### Complete `fake-harness` Flag Reference (All 19 Flags)

Source: `tests/fixtures/fake-harness.mjs`

| Flag | Value | Repeatable | Behavior |
| --- | --- | :---: | --- |
| `--edit` | `<path>` | Yes | Creates parent directories and writes/appends a file relative to `cwd` (worktree). Defaults to `"Edited by <FLOW_NODE_ID> on iteration <FLOW_ITERATION>\n"` if no `--content`/`--append` applies. |
| `--content` | `<text>` | Yes | Sets overwrite text for the immediately preceding `--edit` (if it does not yet have `--content`/`--append`) and also updates the global fallback content for subsequent `--edit` flags. |
| `--append` | `<text>` | Yes | Sets append text for the immediately preceding `--edit` (if unset) and also updates the global fallback append text for subsequent `--edit` flags. Takes precedence over `--content` when both globals exist. |
| `--write-artifact` | `<path>` | Yes | Creates parent directories and writes an output artifact file relative to `cwd`. Defaults to `"Artifact from <FLOW_NODE_ID> on iteration <FLOW_ITERATION>\n"` if no content is specified. |
| `--artifact-content` | `<text>` | Yes | Sets text for the immediately preceding `--write-artifact` (if unset) and updates the global fallback content for subsequent `--write-artifact` flags. |
| `--tokens-in` | `<uint>` | No | Enables emitting a `{"type":"usage","usage":{"input_tokens":...,"output_tokens":...}}` JSON line on stdout and sets `input_tokens` (defaults to `0`). |
| `--tokens-out` | `<uint>` | No | Enables emitting the usage JSON line on stdout and sets `output_tokens` (defaults to `0`). |
| `--result-json` | `<json>` | No | Emits a JSON line on stdout (re-serialized if valid JSON, otherwise printed raw) captured by `flow-harnesses` into the `result` output port (`FlowValue::Json`). |
| `--pass-on-iteration` | `<pos-int>` | No | Emits `{"tests_passed": <FLOW_ITERATION >= N>, "iteration": <FLOW_ITERATION>}` on stdout for deterministic `JsonPointerTruthy` loop-break tests. |
| `--quota-warning-on-iteration` | `<pos-int>` | No | When `FLOW_ITERATION >= N`, emits `{"type":"quota","status":"warning","message":"Approaching subscription quota"}` on stdout. |
| `--quota-exhausted-on-iteration` | `<pos-int>` | No | When `FLOW_ITERATION >= N`, triggers quota exhaustion: emits `{"type":"quota","status":"exhausted","provider":"fake-cli","reset_unix_ms":1799999999000}` on stdout, writes `HTTP 429: subscription quota exhausted` to stderr, and sets default exit code to `1`. |
| `--quota-exhausted` | *(boolean)* | No | Unconditionally triggers the same quota-exhausted JSON/stderr output and default exit code `1` on every iteration. |
| `--spawn-grandchild-sleep` | `<ms>` | No | Spawns a detached-stdio child Node process sleeping for `<ms>` ms, prints `{"grandchild_pid": <pid>}` on stdout, sleeps `<ms>` ms, and unrefs it. Used to verify OS process-tree termination (zero orphan grandchildren). |
| `--pid-file` | `<path>` | No | Atomically writes the spawned grandchild PID (via temp file + rename) to `<path>` (resolved against `cwd`) when combined with `--spawn-grandchild-sleep`. |
| `--sleep-ms` | `<ms>` | No | Sleeps for `<ms>` milliseconds before exiting (useful for timeout, concurrency, and cancellation tests). |
| `--log-burst` | `<uint>` | No | Emits `<N>` alternating lines (`[burst] stdout line <idx>` on even indices, `[burst] stderr line <idx>` on odd indices) to exercise 30 Hz log coalescing without data loss. |
| `--exit-code` | `<int>` | No | Overrides the process exit code (takes precedence over the default exit code `1` on quota exhaustion and `0` on normal exit). |
| `--prompt` | `<text>` | No | Prints `[fake-harness] prompt: <text>` to stdout (commonly paired with `{{prompt}}` template expansion). |
| `--ignore-sigterm` | *(boolean)* | No | Installs a no-op `SIGTERM` handler in both `fake-harness.mjs` and any spawned grandchild process to verify `SIGTERM -> 1500 ms grace -> SIGKILL` escalation on Unix. |

#### Example Invocations

```bash
# Simulate iteration 2 of a loop passing tests with token telemetry and a file edit
FLOW_ITERATION=2 FLOW_NODE_ID=worker-1 \
  ./tests/fixtures/fake-harness \
  --edit solution.txt --content "fixed\n" \
  --tokens-in 80 --tokens-out 35 \
  --pass-on-iteration 2

# Simulate quota exhaustion on iteration 3 (exits 1 + emits JSON envelope + HTTP 429 stderr)
FLOW_ITERATION=3 ./tests/fixtures/fake-harness --quota-exhausted-on-iteration 3

# Verify cancellation kills a grandchild process that ignores SIGTERM
./tests/fixtures/fake-harness \
  --spawn-grandchild-sleep 30000 \
  --pid-file /tmp/grandchild.pid \
  --ignore-sigterm
```

---

## 5. Test Suite Inventory & Execution Commands

The SPEC-001 codebase currently ships **101 automated tests** (**56 Rust** + **45 Vitest**).

### 5.1 Rust Backend & Desktop Suites (56 Tests)

| Crate | Test File | Count | Scope Covered |
| --- | --- | :---: | --- |
| `flow-contracts` | `crates/flow-contracts/src/lib.rs` | 3 | `PortDataType::is_compatible_with`, saturating `TokenUsage::total()`, `specta` TypeScript rendering (`FlowGraph`, `LoopPolicy`, `RunEvent`). |
| `flow-engine` | `crates/flow-engine/src/validator.rs` | 8 | Valid DAG & `LoopController` cycles; rejects `Text -> Workspace`, invalid `LoopBack` targets/ports, 2-node & self-loop unguarded cycles, duplicate IDs, missing nodes/ports. |
| `flow-engine` | `crates/flow-engine/src/loop_eval.rs` | 4 | Continue-on-no-break, all 3 `DataPredicate` variants (`Equals`, `JsonPointerTruthy`, `NumberAtLeast`), exact 6-level `BreakReason` priority ordering, `QuotaStatus::Warning` vs `Exhausted`. |
| `flow-engine` | `crates/flow-engine/src/coordinator.rs` | 8 | Semaphore-bounded parallel fan-out, loop break on iteration 2 with post-loop gating, quota exhaustion rollback to `iter_2`, active cancellation worktree lease release, `FlowValue::Skip` propagation, CoW asset input materialization + glob capture, timeout rollback preserving static inputs, invalid-graph preflight rejection. |
| `flow-git-cas` | `crates/flow-git-cas/tests/git_cas_integration.rs` | 5 | BLAKE3 CAS dedup/read-only `0o444`/materialize/hash validation; parallel detached worktree isolation & `refs/flows/.../iter_N` checkpoints; rollback restoration; SQLite lease persistence, release & `prune_expired_leases`; path sanitization & hidden ref validation. |
| `flow-harnesses` | `crates/flow-harnesses/src/parser.rs` | 5 | Claude/OpenAI/generic usage JSON envelopes, quota warning/exhausted JSON & plain-text detection, result JSON extraction, quota severity merging, single-pass `{{var}}` template rendering. |
| `flow-harnesses` | `crates/flow-harnesses/src/coalescer.rs` | 2 | High-rate burst coalescing at 33 ms (~30 Hz) with zero lost bytes; stream & node separation (`Stdout` vs `Stderr`). |
| `flow-harnesses` | `crates/flow-harnesses/src/runner.rs` | 1 | `prompt_template` and `args_template` expansion with `FlowValue::Text` inputs and built-in variables. |
| `flow-harnesses` | `crates/flow-harnesses/tests/harness_e2e.rs` | 5 | End-to-end `fake-harness` file edits + glob capture + tokens + result JSON + log file; quota exhaustion on iteration 3; log burst coalescing; cancellation process-tree cleanup (zero orphan grandchildren); `SIGTERM`-ignored `SIGKILL` escalation. |
| `flow-daemon` | `crates/flow-daemon/src/db.rs` | 2 | Enum SQLite string round-trips (`RunStatus`, `NodeRunStatus`, `AssetKind`); SQLite WAL pragma + `PersistingAssetStore` metadata indexing. |
| `flow-daemon` | `crates/flow-daemon/src/run_manager.rs` | 1 | `LogCoalesceBuffer` FIFO merging per `(node_id, stream)` ignoring empty chunks. |
| `flow-daemon` | `crates/flow-daemon/tests/daemon_integration.rs` | 7 | `PUT /api/flows/{id}` `422 VALIDATION_FAILED`; flow CRUD + WAL + `/api/health` CORS + SPA fallback; `GET /api/assets/{hash}` immutable cache + `206 Partial Content` + `400`/`404`; full parallel fan-out vertical slice (Git refs, CAS logs, WS replay); bounded cycle data-predicate break & quota rollback; `POST /api/runs/{id}/cancel` kills grandchild `< 2s` & clears leases; `start_daemon` startup lease pruning. |
| `flow-tauri` | `crates/flow-tauri/src/lib.rs` | 5 | JS-escaped `window.__PROMETHEON_DAEMON_ORIGIN__` init script; `FLOW_DATA_DIR` precedence; ephemeral loopback `DaemonConfig`; static dir discovery & `WebviewUrl` selection; live in-process `flow-daemon` boot on `127.0.0.1:0`. |

### 5.2 Vitest Frontend Suites — `1440x900` Baseline (45 Tests)

| Package | Test File | Count | Scope Covered |
| --- | --- | :---: | --- |
| `@prometheon/contracts` | `packages/contracts/src/plugins.test.ts` | 2 | `isPortCompatible` matrix matching SPEC-001; `getNodeKindTag` & `createDefaultPortsForKind`. |
| `@prometheon/domain` | `packages/domain/src/validation.test.ts` | 6 | `Text -> Workspace` rejection, `Workspace -> Any` & `Text -> Text` acceptance, invalid `LoopBack` targets/ports, 2-node & self-loop unguarded cycles, duplicate/missing IDs, starter template validation. |
| `@prometheon/domain` | `packages/domain/src/stores.test.ts` | 7 | `useFlowGraphStore` connection validation & `lastConnectionError`; `useRunTelemetryStore` handling all 7 `RunEvent` variants without mutating graph store, token accumulation, log buffer capping; `FlowApiClient` `422 FlowApiError` & cast-free `parseRunEvent`. |
| `@prometheon/ui` | `packages/ui/src/primitives.test.tsx` | 11 | `1440x900` viewport check, `Button`, `Badge`, `NodeStatusBadge`, `RunStatusBadge`, `QuotaStatusBadge`, `TokenChip`, `PortPill`, `DrawerShell`, `ErrorBanner`, `Panel`. |
| `@prometheon/nodes` | `packages/nodes/src/nodes.test.tsx` | 8 | `PluginRegistry` assembly, `QuotaStatus`/`BreakReason` formatting, `InputNode` card + config editor (`Workspace` sync), `HarnessNode` card (`RolledBack` + `Exhausted`, CLI profile presets with zero credential inputs), `LoopControllerNode` card + policy/predicate editor. |
| `@prometheon/inspectors` | `packages/inspectors/src/inspectors.test.tsx` | 5 | Lazy `nodeInspectorPlugin.loadComponent()` resolution, Git snapshot & deduplicated CAS asset extraction, ANSI log formatting & unified diff stats, full `NodeInspectorDrawer` rendering with diff fetch and CAS links. |
| `@prometheon/canvas` | `packages/canvas/src/canvas.test.tsx` | 6 | Full `FlowWorkbench` at `1440x900` (zero credential fields), template switching (`Forward` + animated dashed `LoopBack`), SPEC-001 Scenario 1 edge rejection in `ErrorBanner`, lazy inspector mount/unmount & editing, Save/Run/Cancel + streamed `RunEvent` telemetry updates, `resolveApiBaseUrl()` precedence. |

### 5.3 Running Full & Targeted Tests

```bash
# Run all 56 Rust tests across the workspace
cargo test --workspace

# Run a single Rust crate or integration test binary
cargo test -p flow-engine
cargo test -p flow-daemon --test daemon_integration
cargo test -p flow-harnesses --test harness_e2e

# Run a single Rust test by name substring
cargo test -p flow-daemon --test daemon_integration cancel_active_run

# Run all 45 Vitest frontend tests (1440x900 desktop baseline)
pnpm test

# Run a single Vitest test file or filter by test title
pnpm exec vitest run packages/canvas/src/canvas.test.tsx
pnpm exec vitest run -t "SPEC-001"
```

---

## 6. Multi-Agent Git Worktree Workflow & Pre-Main Verification Gate

Prometheon uses a strict host-native Git worktree branching model defined in `AGENTS.md` so multiple coding agents can work concurrently on isolated crates or packages without clobbering working trees, SQLite databases, or ports.

### Branch Hierarchy

```text
main                                    # Protected trunk — NEVER commit or push directly
 └── feat/<feature-name>                # Feature integration branch for review & verification
      ├── agent/<feature-name>/<slug-1> # Parallel agent sub-branch in its own git worktree
      └── agent/<feature-name>/<slug-2> # Parallel agent sub-branch in its own git worktree
```

### Parallel Agent Protocol

1. **Commit Contracts First:** Commit shared Rust traits (`crates/flow-contracts/src/traits.rs`), wire DTOs (`src/lib.rs`), and generated TypeScript bindings (`packages/contracts/src/bindings.ts`) onto `feat/<feature-name>` before branching parallel workers.
2. **Create One Git Worktree per Agent:**
   ```bash
   git worktree add ../wt-<feature-name>-<task-slug> \
     -b agent/<feature-name>/<task-slug> \
     feat/<feature-name>
   ```
   - Modify only your assigned crate(s) or `packages/*` slice.
   - Always run daemons or tests with an isolated `--data-dir` / `FLOW_DATA_DIR` and ephemeral `--port 0`.
3. **Integrate Back into `feat/<feature-name>`:**
   - Pass relevant local Rust/TS checks and tests inside the agent worktree.
   - Rebase onto `feat/<feature-name>`, merge cleanly into `feat/<feature-name>`, and remove the temporary worktree:
     ```bash
     git worktree remove ../wt-<feature-name>-<task-slug>
     ```

### Mandatory 5-Step Pre-Main Verification Gate

Before requesting human review and merge approval from `feat/<feature-name>` into `main`, stop on `feat/<feature-name>` and run **all five** checks in sequence:

```bash
# 1. Strict Rust Compile & Lint (forbids warnings, unwrap/expect, wildcard enum arms)
cargo clippy --workspace --all-targets -- -D warnings

# 2. Specta Contract Sync + TypeScript 7 Native Parallel Build + Type-Aware Oxlint
pnpm run types:verify && pnpm exec tsc --build --checkers 4 && pnpm exec oxlint --type-aware

# 3. Backend Functional, Cycle, Worktree, CAS, Harness & Daemon Integration Tests
cargo test --workspace

# 4. Frontend Core Flow & UI Tests (1440x900 desktop baseline)
pnpm test

# 5. Diff Review Summary
git log --oneline main..feat/<feature-name>
git diff --stat main...feat/<feature-name>
```

All five outputs must be presented cleanly before merging to `main`.
