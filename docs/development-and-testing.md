# Prometheon Development & Testing Guide

This guide covers local development workflows, end-to-end Rust-to-TypeScript contract evolution (`specta` v2 -> TypeScript 7), the deterministic `fake-harness` and `fake-cli-provider` testing architecture, the complete test suite inventory (**206 automated tests**: 92 Rust + 114 Vitest), and the multi-agent Git worktree + Pre-Main Verification Gate workflow.

> **Core Constraints (`AGENTS.md`):**
> - **Zero Credentials:** Never add API key inputs, secret vaults, OAuth token stores, or `.env` LLM key loaders. CLI harnesses run directly as the local OS user.
> - **No Docker:** All workflows, tests, and agents run natively on the host OS using isolated `git worktree` checkouts and isolated `--data-dir` / ephemeral `--port 0` daemon instances.
> - **SPEC-001 + SPEC-002 Scope:** This guide documents the implemented **SPEC-001** (bounded-cycle DAG/loop engine, Git worktrees, BLAKE3 CAS, headless CLI runner, Tauri v2/Browser shell) and **SPEC-002** (host CLI provider discovery across 6 CLIs, folder-backed Project workspaces with Clean Repo Guarantee, versioned Project Specifications, Agent Profiles, and Base Flows with runnable `Single Agent Flow`) codebase across all 6 Rust crates and 6 `pnpm` workspace packages. Deferred **SPEC-003+** milestones—such as multi-turn `Software Team Flow` runtime execution, `CustomProgram` (`uv run` Python / Bun TS) coded-agent worker fixtures, interactive PTY/ACP harness tests, and 3D/video/CodeMirror inspector suites—are not yet implemented.

---

## 1. Prerequisites & Workspace Overview

### Required Host Tooling

| Tool | Expected Version / Notes |
| --- | --- |
| **Rust & Cargo** | Rust edition `2024` toolchain (`cargo`, `clippy`) |
| **Node.js** | Modern LTS (used by `scripts/verify-types.mjs`, `tests/fixtures/fake-harness.mjs`, and `tests/fixtures/fake-cli-provider.mjs`) |
| **pnpm** | `pnpm@12.29.0` (declared in `package.json`) |
| **Git** | Standard host `git` CLI supporting `git worktree`, `git update-ref`, and `git rev-parse` |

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

`flow-daemon` enforces a local Origin check, so when running Vite separately from `make dev`, pass `--allowed-origin http://127.0.0.1:5173,http://localhost:5173` (or `FLOW_ALLOWED_ORIGINS`) to `flow-daemon` so browser POST and WebSocket requests through the proxy are accepted.
The same flag also allows direct cross-origin API calls via `VITE_API_BASE_URL` (evaluated by `resolveApiBaseUrl()` in `packages/canvas/src/origin.ts`):
`FLOW_ALLOWED_ORIGINS=http://127.0.0.1:5173,http://localhost:5173 cargo run -p flow-daemon -- --port 4100`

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

All wire DTOs live in a **single source of truth**: `crates/flow-contracts/src/lib.rs` (SPEC-001 flow/run/asset contracts) and `crates/flow-contracts/src/projects_agents.rs` (SPEC-002 project/spec/base-flow/provider/agent contracts). Never hand-write duplicate wire interfaces in TypeScript or manually edit `packages/contracts/src/bindings.ts`.

### Step-by-Step Workflow

1. **Edit Rust contracts (`crates/flow-contracts/src/lib.rs`, `src/projects_agents.rs`, & `src/traits.rs`):**
   - Prefer branded Newtype wrappers (`FlowId`, `NodeId`, `PortId`, `RunId`, `Blake3Hash`, plus SPEC-002 prefixed ULIDs `ProjectId`, `FlowTemplateId`, `AgentId`, `SpecId`) and non-zero/enum types (`NonZeroU32`) over raw primitives.
   - Derive `Serialize, Deserialize, Type` on every wire type.
2. **Register new top-level types (`crates/flow-contracts/src/export.rs`):**
   - Add `.register::<MyNewType>()` inside `collect_types()` so `specta` exports it deterministically. `export-types` currently registers **80 contract types** (36 SPEC-001 + 44 SPEC-002), emitting **81 exported TypeScript types** in `packages/contracts/src/bindings.ts` (including remapped `Value`).
3. **Export TypeScript bindings:**
   ```bash
   pnpm run types:export
   ```
   This builds and runs `crates/flow-contracts/src/bin/export_types.rs` (`export-types`) to overwrite `packages/contracts/src/bindings.ts`.
4. **Update TypeScript consumers:**
   - Update runtime parsers in `packages/domain/src/apiClient.ts` (SPEC-001 flows/runs/WS `RunEvent`) and `packages/domain/src/spec002ApiClient.ts` (SPEC-002 providers/projects/specs/flows/agents and `ApiErrorEnvelope`). All responses and error payloads are validated strictly without `any` or unsafe `as` casts.
   - Update any exhaustive `satisfies never` switches across `packages/contracts/src/plugins.ts`, `packages/contracts/src/projectsAgents.ts`, `packages/domain/`, `packages/nodes/`, `packages/inspectors/`, and `packages/canvas/`.
5. **Verify sync, TS 7 build, and type-aware linting:**
   ```bash
   pnpm run types:verify && pnpm run typecheck && pnpm run lint
   ```
   `scripts/verify-types.mjs` invokes `export-types packages/contracts/src/bindings.ts --check` (automatically adding `~/.cargo/bin` to `PATH` when needed) and exits non-zero if `bindings.ts` drifts from Rust contracts by even a single byte.

### Specta v2 (`=2.0.0-rc.29`) Conventions & Gotchas

`Cargo.toml` pins `specta = "=2.0.0-rc.29"`, `specta-serde = "=0.0.16"`, `specta-typescript = "=0.0.16"`, and `specta-util = "=0.0.16"`. Follow these exact conventions when adding fields or enums:

1. **Annotate `u64`, `usize`, `f64`, and `i64` `*_utc_ms` fields with `specta_typescript::Number`:**
   Specta v2 rejects 64-bit integer (`u64`, `i64`, `usize`) export by default (to guard against JS `BigInt` precision loss) unless explicitly mapped to JS `number`. Annotate all 64-bit numeric fields—including SPEC-002 signed `i64` UTC millisecond timestamps (`created_at_utc_ms`, `updated_at_utc_ms` on `Project`, `ProjectSpecSummary`, `ProjectSpecVersion`, `ProjectFlowBinding`, and `AgentProfile`)—as done across `crates/flow-contracts/src/lib.rs` and `src/projects_agents.rs`:
   ```rust
   #[specta(type = specta_typescript::Number)]
   pub size_bytes: u64,

   #[specta(type = Option<specta_typescript::Number>)]
   pub max_duration_ms: Option<u64>,

   #[specta(type = specta_typescript::Number)]
   pub predicate_index: usize,

   #[specta(type = specta_typescript::Number)]
   pub created_at_utc_ms: i64,

   #[specta(type = specta_typescript::Number)]
   pub updated_at_utc_ms: i64,
   ```
2. **Internally Tagged Enums in SPEC-002 (`#[serde(tag = "...")]`) vs Externally Tagged Enums in SPEC-001:**
   `render_typescript()` calls `Typescript::default().export(&types, specta_serde::Format)`, which mirrors every enum's exact serde representation in TypeScript:
   - SPEC-001 enums (`FlowValue`, `NodeKind`, `RunEvent`, `BreakReason`, `QuotaStatus`) use default externally tagged representations.
   - SPEC-002 discriminated unions use **internally tagged** serde attributes:
     - `OutputContract` (`#[serde(tag = "kind", rename_all = "snake_case")]`) exports as `{ kind: "text"; expected_files: string[] } | { kind: "code"; check_command?: string | null } | { kind: "data"; json_schema?: Value | null } | { kind: "verdict" } | { kind: "asset"; accepted_mimes: string[] }`.
     - `AgentRuntimeConfig` (`#[serde(tag = "runtime_kind", rename_all = "snake_case")]`) exports as `{ runtime_kind: "cli_harness"; provider: CliProviderId; ... } | { runtime_kind: "custom_program"; ... }`.
   - Always narrow internally tagged unions via `switch (contract.kind)` / `switch (runtime.runtime_kind)` with an exhaustive `satisfies never` default branch.
3. **`serde_json::Number` Remapping:**
   `crates/flow-contracts/src/export.rs` applies a `specta_util::Remapper` rule mapping `<serde_json::Number as Type>` -> `<specta_typescript::Number as Type>` so `serde_json::Value` exports cleanly as:
   ```ts
   export type Value = null | boolean | number | string | Value[] | { [key in string]: Value };
   ```

### Compiler & Linter Enforcement

- **Rust workspace crates** enforce `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::wildcard_enum_match_arm)]` everywhere and `#![forbid(unsafe_code)]` across every crate and module (`flow-contracts`, `flow-engine`, `flow-git-cas`, `flow-daemon` including `folder_probe`, `projects_db`, and `projects_routes`, `flow-tauri`, plus `coalescer`, `parser`, `provider_detect`, and `runner` in `flow-harnesses`), isolating OS process-group/Job-Object FFI solely in `crates/flow-harnesses/src/platform.rs`.
- **TypeScript 7 (`tsconfig.base.json`)** enforces `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, `isolatedDeclarations`, `isolatedModules`, `verbatimModuleSyntax`, `noImplicitOverride`, `noFallthroughCasesInSwitch`, and project references (`composite: true` across the 6 packages listed in root `tsconfig.json`).
- **Oxlint (`.oxlintrc.json`)** runs with `--type-aware` (`oxlint-tsgolint@7`), turning `typescript/no-explicit-any`, `typescript/no-unsafe-type-assertion`, `typescript/no-floating-promises`, `typescript/no-misused-promises`, and `typescript/switch-exhaustiveness-check` into hard errors. Auto-generated `packages/contracts/src/bindings.ts` is explicitly ignored in `.oxlintrc.json`.

---

## 4. Testing Architecture & Deterministic CLI Fixtures

### Pragmatic Testing Rules

- **Fake CLI Harnesses Only:** Automated tests **never** invoke paid or network-dependent CLIs (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`). SPEC-001 harness/cycle tests execute `tests/fixtures/fake-harness`, and SPEC-002 provider detection & Single Agent Flow tests install temporary executable shims delegating to `tests/fixtures/fake-cli-provider.mjs`.
- **Host-Native Isolation:** Rust integration tests spin up temporary Git repos and plain non-Git folders (`tempfile::TempDir`), isolated `--data-dir` trees, injected search-path `HostCliProviderDetector::with_options(Some(vec![bin_dir]), ...)` instances, and ephemeral `127.0.0.1:0` servers.
- **Single Desktop Viewport Baseline:** Vitest (`vitest.config.ts`, `scripts/vitest.setup.ts`) runs all frontend tests in `happy-dom` pinned to `window.innerWidth = 1440` and `window.innerHeight = 900` (with lightweight `ResizeObserver` and `DOMMatrixReadOnly` shims).

### 4.1 `tests/fixtures/fake-harness` (SPEC-001 Loop, Quota, Burst & Process-Tree Fixture)

#### Cross-Platform Wrappers (`tests/fixtures/`)

| File | Platform | Implementation |
| --- | --- | --- |
| `tests/fixtures/fake-harness` | macOS / Linux | POSIX `#!/usr/bin/env sh` wrapper executing `exec node "$(dirname "$0")/fake-harness.mjs" "$@"` |
| `tests/fixtures/fake-harness.cmd` | Windows | Batch wrapper executing `@node "%~dp0fake-harness.mjs" %*` |
| `tests/fixtures/fake-harness.mjs` | All | Portable Node.js ESM CLI supporting both `--flag value` and `--flag=value` syntax |

#### Environment Variables Consumed by `fake-harness.mjs`

Injected automatically by `HeadlessHarnessAdapter` (`crates/flow-harnesses/src/runner.rs`):

- `FLOW_ITERATION` — Current 1-based loop iteration (parsed as positive integer; defaults to `1`).
- `FLOW_NODE_ID` — Current node ID used in default edit/artifact contents (defaults to `'unknown-node'`).
- *(Also injected by `HeadlessHarnessAdapter`: `FLOW_RUN_ID`, `TMPDIR`, `TEMP`, `TMP`.)*

#### Complete `fake-harness` Flag Reference (All 19 Flags)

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

#### Example `fake-harness` Invocations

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

### 4.2 `tests/fixtures/fake-cli-provider.mjs` (SPEC-002 Provider Detection & Single Agent Flow Fixture)

Source: `tests/fixtures/fake-cli-provider.mjs`

Used by `crates/flow-harnesses/tests/provider_detect.rs` and `crates/flow-daemon/tests/spec002_integration.rs` to test all 6 supported CLI providers (`claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`) deterministically without touching the developer's host `PATH` or invoking paid CLIs.

Tests create temporary POSIX (`chmod 0755`) or Windows (`.cmd`) shims inside a `TempDir` `bin/` folder (e.g., `bin/claude`, `bin/codex`) that `exec node <repo>/tests/fixtures/fake-cli-provider.mjs --provider <name> "$@"`, and inject that folder into `HostCliProviderDetector::with_options(Some(vec![bin_dir]), ...)` or `flow_daemon::start_daemon_with_detector()`.

When invoked without `--version` / `-V` (normal Single Agent execution), `fake-cli-provider.mjs` writes a Markdown deliverable into `cwd` (recording provider, model, effort, composed system prompt, and task prompt), emits a `{"type":"usage","usage":{"input_tokens":...,"output_tokens":...}}` JSON envelope on stdout, and emits a `{"type":"result","ok":...,"provider":...,"model":...,"effort":...,"deliverable":...}` JSON line on stdout.

#### Environment Variables Consumed by `fake-cli-provider.mjs` (All 11)

| Environment Variable | Default | Behavior |
| --- | --- | --- |
| `FAKE_CLI_PROVIDER` | Inferred from `argv[1]` basename if one of `claude`, `codex`, `agy`, `pi`, `hermes`, `opencode`; else `'claude'` | Selects simulated CLI identity and default version string (`claude 2.1.0-fake`, `codex 0.114.0-fake`, `agy 1.2.0-fake`, `pi 0.48.0-fake`, `hermes 0.9.0-fake`, `opencode 1.0.0-fake`). |
| `FAKE_CLI_VERSION` | `null` (uses per-provider default) | Overrides the version string printed on `--version` / `-V`. |
| `FAKE_CLI_VERSION_STDERR` | `'0'` (stdout) | Set to `'1'` to print the `--version` line to `stderr` instead of `stdout` (verifies `extract_version_line()` stderr fallback). |
| `FAKE_CLI_SLEEP_MS` | `null` (`0`) | Non-negative millisecond delay before printing version or executing (verifies `HostCliProviderDetector`'s `1500 ms` timeout guard and orphan-free termination). |
| `FAKE_CLI_EXIT_CODE` | `null` (`0`, or `1` on quota exhaustion) | Signed integer process exit code override. Non-zero exit on `--version` causes `HostCliProviderDetector` to report `installed: false`. |
| `FAKE_CLI_DELIVERABLE` | `'agent-output.md'` | Relative file path created inside `cwd` (i.e., the project's `root_path` or `asset_output_subdir`) during non-version execution. |
| `FAKE_CLI_DELIVERABLE_CONTENT` | `null` (auto-generated Markdown summary) | Overrides the exact file contents written to the deliverable file. |
| `FAKE_CLI_NO_DELIVERABLE` | `'0'` | Set to `'1'` to skip writing any deliverable file. |
| `FAKE_CLI_TOKENS_IN` | `120` | Non-negative integer `input_tokens` emitted in the stdout `usage` JSON envelope. |
| `FAKE_CLI_TOKENS_OUT` | `45` | Non-negative integer `output_tokens` emitted in the stdout `usage` JSON envelope. |
| `FAKE_CLI_QUOTA_EXHAUSTED` | `'0'` | Set to `'1'` to emit `{"type":"quota","status":"exhausted","provider":"<provider>","reset_unix_ms":1799999999000}` on stdout, write `HTTP 429: subscription quota exhausted` to stderr, skip deliverable creation, and default exit code to `1`. |

#### Supported CLI Flags & Provider Compatibility Subcommands

Both `--flag value` and `--flag=value` forms are supported (CLI flags take precedence over environment defaults):

| Flag / Subcommand | Value | Purpose |
| --- | --- | --- |
| `--version`, `-V` | *(boolean)* | Version probe mode: prints version line (or stderr failure if `--exit-code != 0`) and exits immediately. |
| `--provider` | `<name>` | Overrides `FAKE_CLI_PROVIDER`. |
| `--fake-version` | `<text>` | Overrides `FAKE_CLI_VERSION`. |
| `--version-stderr` | *(boolean)* | Same as `FAKE_CLI_VERSION_STDERR=1`. |
| `--sleep-ms` | `<ms>` | Overrides `FAKE_CLI_SLEEP_MS`. |
| `--exit-code` | `<int>` | Overrides `FAKE_CLI_EXIT_CODE`. |
| `--deliverable` | `<path>` | Overrides `FAKE_CLI_DELIVERABLE`. |
| `--deliverable-content` | `<text>` | Overrides `FAKE_CLI_DELIVERABLE_CONTENT`. |
| `--no-deliverable` | *(boolean)* | Same as `FAKE_CLI_NO_DELIVERABLE=1`. |
| `--tokens-in` | `<uint>` | Overrides `FAKE_CLI_TOKENS_IN`. |
| `--tokens-out` | `<uint>` | Overrides `FAKE_CLI_TOKENS_OUT`. |
| `--quota-exhausted` | *(boolean)* | Same as `FAKE_CLI_QUOTA_EXHAUSTED=1`. |
| `exec`, `chat`, `run` | *(subcommand)* | Accepted as the leading provider subcommand (`codex exec`, `hermes chat`, `opencode run`). |
| `--model`, `-m` | `<model>` | Captures model name into deliverable summary and result JSON. |
| `--effort`, `--thinking`, `-c` | `<level>` / `model_reasoning_effort=<level>` | Captures reasoning effort level across Claude/Antigravity/Hermes/OpenCode (`--effort`), Pi (`--thinking`), and Codex (`-c model_reasoning_effort="..."`). |
| `--system-prompt`, `--append-system-prompt` | `<text>` | Captures composed 3-layer system prompt into the deliverable body for end-to-end assertion. |
| `--prompt`, `--query`, `-q`, positional args | `<text>` | Captures task prompt (falls back to joined positional args after flags or `--`). |
| `--print`, `-p`, `--json`, `--output-format`, `--format` | *(boolean / value)* | Accepted cleanly as no-op compatibility flags emitted by `build_cli_invocation_args()`. |

#### Example `fake-cli-provider.mjs` Invocations

```bash
# Simulate a Codex --version probe emitting version text on stderr
node ./tests/fixtures/fake-cli-provider.mjs --provider codex --version --version-stderr

# Simulate a hanging provider probe that triggers HostCliProviderDetector's 1500 ms timeout
FAKE_CLI_SLEEP_MS=5000 node ./tests/fixtures/fake-cli-provider.mjs --provider pi --version

# Simulate a Claude Code Single Agent Flow run writing a deliverable into the current directory
node ./tests/fixtures/fake-cli-provider.mjs \
  --provider claude --print --output-format json \
  --model claude-sonnet-4-6 --effort high \
  --append-system-prompt "Layer 1\n\n## Project Folders" \
  --deliverable docs/output.md \
  "Summarize the workspace layout"
```

---

## 5. Test Suite Inventory & Execution Commands

The SPEC-001 + SPEC-002 codebase ships **206 automated tests** (**92 Rust** + **114 Vitest**).

### 5.1 Rust Backend & Desktop Suites (92 Tests)

| Crate | Test File | Count | Scope Covered |
| --- | --- | :---: | --- |
| `flow-contracts` | `crates/flow-contracts/src/lib.rs` | 3 | `PortDataType::is_compatible_with`, saturating `TokenUsage::total()`, `specta` TypeScript rendering (`FlowGraph`, `LoopPolicy`, `RunEvent`). |
| `flow-contracts` | `crates/flow-contracts/src/projects_agents.rs` | 3 | Prefixed Crockford Base32 ULID generation (`prj_`, `agt_`, `spc_`, `spv_`), `OutputContract::kind()` mapping across all 5 variants, `seeded_flow_templates()` IDs/runnable flags/role slots. |
| `flow-engine` | `crates/flow-engine/src/validator.rs` | 8 | Valid DAG & `LoopController` cycles; rejects `Text -> Workspace`, invalid `LoopBack` targets/ports, 2-node & self-loop unguarded cycles, duplicate IDs, missing nodes/ports. |
| `flow-engine` | `crates/flow-engine/src/loop_eval.rs` | 4 | Continue-on-no-break, all 3 `DataPredicate` variants (`Equals`, `JsonPointerTruthy`, `NumberAtLeast`), exact 6-level `BreakReason` priority ordering, `QuotaStatus::Warning` vs `Exhausted`. |
| `flow-engine` | `crates/flow-engine/src/coordinator.rs` | 8 | Semaphore-bounded parallel fan-out, loop break on iteration 2 with post-loop gating, quota exhaustion rollback to `iter_2`, active cancellation worktree lease release, `FlowValue::Skip` propagation, CoW asset input materialization + glob capture, timeout rollback preserving static inputs, invalid-graph preflight rejection. |
| `flow-engine` | `crates/flow-engine/src/project_rules.rs` | 8 | `is_effectively_empty_instruction` (default headings/whitespace/CRLF), `estimate_token_count` (`chars / 4`), 3-layer `compose_system_prompt` ordering & empty-instruction omission, single-pass `render_agent_main_prompt`, `is_safe_relative_path` & `validate_asset_output_subdir` traversal/absolute rejection, `validate_agent_profile_fields` (installed provider, catalog efforts, custom free-text models), `evaluate_flow_binding` (strict vs inspect modes, incompatible outputs), `build_single_agent_flow_graph` producing a valid SPEC-001 `FlowGraph`. |
| `flow-git-cas` | `crates/flow-git-cas/tests/git_cas_integration.rs` | 5 | BLAKE3 CAS dedup/read-only `0o444`/materialize/hash validation; parallel detached worktree isolation & `refs/flows/.../iter_N` checkpoints; rollback restoration; SQLite lease persistence, release & `prune_expired_leases`; path sanitization & hidden ref validation. |
| `flow-harnesses` | `crates/flow-harnesses/src/parser.rs` | 5 | Claude/OpenAI/generic usage JSON envelopes, quota warning/exhausted JSON & plain-text detection, result JSON extraction, quota severity merging, single-pass `{{var}}` template rendering. |
| `flow-harnesses` | `crates/flow-harnesses/src/coalescer.rs` | 2 | High-rate burst coalescing at 33 ms (~30 Hz) with zero lost bytes; stream & node separation (`Stdout` vs `Stderr`). |
| `flow-harnesses` | `crates/flow-harnesses/src/runner.rs` | 1 | `prompt_template` and `args_template` expansion with `FlowValue::Text` inputs and built-in variables. |
| `flow-harnesses` | `crates/flow-harnesses/src/provider_detect.rs` | 4 | `extract_version_line` trimming & stderr fallback, OS-specific candidate executable filenames, clean credential-free `build_cli_invocation_args` across all 6 providers, omission of optional flags when blank/absent. |
| `flow-harnesses` | `crates/flow-harnesses/tests/harness_e2e.rs` | 5 | End-to-end `fake-harness` file edits + glob capture + tokens + result JSON + log file; quota exhaustion on iteration 3; log burst coalescing; cancellation process-tree cleanup (zero orphan grandchildren); `SIGTERM`-ignored `SIGKILL` escalation. |
| `flow-harnesses` | `crates/flow-harnesses/tests/provider_detect.rs` | 5 | Controlled-`PATH` provider detection (stdout/stderr versions, non-zero exit & directory rejection), `1500 ms` probe timeout abort with zero orphans, 30 s TTL cache & `force_refresh`, all 6 providers' metadata/catalogs, Single Agent invocation against `fake-cli-provider.mjs` writing deliverable & reporting token usage. |
| `flow-daemon` | `crates/flow-daemon/src/db.rs` | 2 | Enum SQLite string round-trips (`RunStatus`, `NodeRunStatus`, `AssetKind`); SQLite WAL pragma + `PersistingAssetStore` metadata indexing. |
| `flow-daemon` | `crates/flow-daemon/src/folder_probe.rs` | 5 | Writable non-Git dir probe leaving zero artifacts, Git dir active branch detection, missing path & regular file `422 invalid_directory` rejection, read-only dir detection without error, `atomic_write_spec_to_project` creating `docs/product-spec.md` with zero leftover temp files. |
| `flow-daemon` | `crates/flow-daemon/src/projects_db.rs` | 6 | `FolderAccessMode`/`ProjectSpecStatus` round-trips, idempotent `0002_projects_agents.sql` migration across reconnects, Project CRUD + seeded Base Flow bindings + duplicate `root_path` rejection + cascade delete, append-only spec versioning & archived filtering, case-insensitive `name_lower` agent uniqueness across Global vs Project scopes, `find_agent_flow_usages` bind/unbind tracking. |
| `flow-daemon` | `crates/flow-daemon/src/run_manager.rs` | 1 | `LogCoalesceBuffer` FIFO merging per `(node_id, stream)` ignoring empty chunks. |
| `flow-daemon` | `crates/flow-daemon/tests/daemon_integration.rs` | 7 | `PUT /api/flows/{id}` `422 VALIDATION_FAILED`; flow CRUD + WAL + `/api/health` CORS + SPA fallback; `GET /api/assets/{hash}` immutable cache + `206 Partial Content` + `400`/`404`; full parallel fan-out vertical slice (Git refs, CAS logs, WS replay); bounded cycle data-predicate break & quota rollback; `POST /api/runs/{id}/cancel` kills grandchild `< 2s` & clears leases; `start_daemon` startup lease pruning. |
| `flow-daemon` | `crates/flow-daemon/tests/spec002_integration.rs` | 5 | End-to-end SPEC-002 HTTP/WS acceptance tests: **AC1** folder-backed Git + Non-Git projects, Clean Repo Guarantee, read-only guard, non-destructive delete; **AC2** spec v1/v2 versioning, explicit atomic `copy-to-project` -> `docs/product-spec.md`, archived guard; **AC3** Single Agent Flow 3-layer prompt composition & `root_path` deliverable execution; **AC4** agent validation (uninstalled CLI, 409 duplicate name, unsupported effort, path traversal); **AC5** Base Flows `OutputKind` compatibility, `flw_software_team` `422 flow_not_runnable`, and `409 agent_in_use` delete protection. |
| `flow-tauri` | `crates/flow-tauri/src/lib.rs` | 5 | JS-escaped `window.__PROMETHEON_DAEMON_ORIGIN__` init script; `FLOW_DATA_DIR` precedence; ephemeral loopback `DaemonConfig`; static dir discovery & `WebviewUrl` selection; live in-process `flow-daemon` boot on `127.0.0.1:0`. |

### 5.2 Vitest Frontend Suites — `1440x900` Baseline (114 Tests)

| Package | Test File | Count | Scope Covered |
| --- | --- | :---: | --- |
| `@prometheon/contracts` | `packages/contracts/src/plugins.test.ts` | 2 | `isPortCompatible` matrix matching SPEC-001; `getNodeKindTag` & `createDefaultPortsForKind`. |
| `@prometheon/domain` | `packages/domain/src/validation.test.ts` | 6 | `Text -> Workspace` rejection, `Workspace -> Any` & `Text -> Text` acceptance, invalid `LoopBack` targets/ports, 2-node & self-loop unguarded cycles, duplicate/missing IDs, starter template validation. |
| `@prometheon/domain` | `packages/domain/src/stores.test.ts` | 7 | `useFlowGraphStore` connection validation & `lastConnectionError`; `useRunTelemetryStore` handling all 7 `RunEvent` variants without mutating graph store, token accumulation, log buffer capping; `FlowApiClient` `422 FlowApiError` & cast-free `parseRunEvent`. |
| `@prometheon/domain` | `packages/domain/src/loopGroups.test.ts` | 9 | Loop package membership detection, `480x320` minimum bounds, multi-step loop chains, pre-LoopBack authoring isolation, non-overlapping sibling loop bounds, `+ Add Step` auto-wiring, `applyProjectRepoPath`, atomic `updateNodePositions`. |
| `@prometheon/domain` | `packages/domain/src/navigationStore.test.ts` | 4 | Default `flows` page & `1440x900` baseline, routing across all 6 `AppPage`s + sidebar collapse, project list persistence & default deletion guard, malformed `localStorage` recovery. |
| `@prometheon/domain` | `packages/domain/src/agentFormRules.test.ts` | 13 | Prompt template variables & constants, `isEffectivelyEmptyInstruction` default-heading parity, `estimateTokenCount`, `isSafeRelativePath` traversal/absolute/NUL/drive rejection, catalog models & supported efforts vs custom models, `createEmptyAgentDraft`, `AgentProfile` round-trip converters, `validateAgentDraft` (required fields, uninstalled CLI, case-insensitive scoped duplicates, effort rules, path traversal), `mapApiErrorsToFields`. |
| `@prometheon/domain` | `packages/domain/src/spec002Stores.test.ts` | 7 | Cast-free `Spec002ApiClient` endpoints & `ApiErrorEnvelope` parsing; `useProjectStore` project/spec/flow-binding CRUD & `422` `fieldErrors`; `useAgentRosterStore` provider/agent loading, referentially stable scope selectors, unique case-insensitive `Copy` duplication, `409 duplicate_name`/`422 unsupported_effort`/`409 agent_in_use` handling. |
| `@prometheon/ui` | `packages/ui/src/primitives.test.tsx` | 11 | `1440x900` viewport check, `Button`, `Badge`, `NodeStatusBadge`, `RunStatusBadge`, `QuotaStatusBadge`, `TokenChip`, `PortPill`, `DrawerShell`, `ErrorBanner`, `Panel`. |
| `@prometheon/ui` | `packages/ui/src/spec002Primitives.test.tsx` | 5 | `FieldErrorText` alert rendering, deterministic symmetric 5x5 `IdenticonAvatar` + `avatarUrl` fallback, `NativeSelect` controlled/disabled/error accessibility, `PromptTextarea` cursor-aware variable chip insertion & non-blocking `> 8,000`-char amber warning. |
| `@prometheon/nodes` | `packages/nodes/src/nodes.test.tsx` | 9 | `PluginRegistry` assembly, `QuotaStatus`/`BreakReason` formatting, `InputNode` card + config editor (`Workspace` sync), `HarnessNode` card (`RolledBack` + `Exhausted`, CLI profile presets with zero credential inputs), `LoopControllerNode` card + policy/predicate editor, `LoopPackageContainer` execution grid & `+ Add Step` callback. |
| `@prometheon/nodes` | `packages/nodes/src/spec002Nodes.test.tsx` | 9 | `AgentCard` identicon/runtime/output/scope/callbacks & amber `"CLI Missing"` warning; `AgentProfileForm` disabled uninstalled CLIs, zero credentials, no `CustomProgram` option, catalog effort rules vs custom free-text model, `{{brief}}` variable chip insertion, duplicate-name/path-traversal/inline `serverErrors`, scope toggle, conditional `OutputContract` fields, tool checkboxes, budgets & edit mode; `BaseFlowSlotNode` & `BaseFlowTerminalNode` slot pickers, incompatible output markings, issues, and loop handles. |
| `@prometheon/inspectors` | `packages/inspectors/src/inspectors.test.tsx` | 5 | Lazy `nodeInspectorPlugin.loadComponent()` resolution, Git snapshot & deduplicated CAS asset extraction, ANSI log formatting & unified diff stats, full `NodeInspectorDrawer` rendering with diff fetch and CAS links. |
| `@prometheon/canvas` | `packages/canvas/src/canvas.test.tsx` | 9 | Full `FlowWorkbench` at `1440x900` (zero credential fields), template switching (`Forward` + animated dashed `LoopBack`), SPEC-001 Scenario 1 edge rejection in `ErrorBanner`, lazy inspector mount/unmount & editing, Save/Run/Cancel + streamed `RunEvent` telemetry updates, `resolveApiBaseUrl()` precedence, 6-page sidebar navigation & collapse, Projects Browser repo path application, `LoopPackageContainer` packaging & `+ Add Step`. |
| `@prometheon/canvas` | `packages/canvas/src/workspace/projectTabs.test.tsx` | 8 | `ProjectHomePage` recency ordering, Git/Non-Git pills, project create/reset & inline `422`/`409` `FieldErrorText`; `SpecsTab` v1->v2 history, archived toggle, explicit `"Copy to project"`; `InstructionTab` empty-headings pill, active prose switch, char/token metrics & `> 8,000`-char warning; `FoldersTab` primary `root_path`, `asset_output_subdir`, linked folder add/remove & Non-Git workspace pill. |
| `@prometheon/canvas` | `packages/canvas/src/workspace/baseFlowsAgents.test.tsx` | 6 | `FlowsTab` & `BaseFlowCanvas` for `Single Agent Flow` (brief + non-archived spec only, Watch link) and `Software Team Flow` (4 role slots, SPEC-003 disabled Run notice, dashed Review Loop edge, `422` `ErrorBanner` on mismatch); `AgentsTab` detected host CLI pills, `Refresh CLIs`, `CLI Missing` badge, scope filters, zero-credential create drawer, `409 agent_in_use`, Global Agent Library reuse (`projectId === null`), 5-tab `ProjectWorkspaceView` header & Non-Git badge. |
| `@prometheon/canvas` | `packages/canvas/src/spec002Workspace.test.tsx` | 4 | Full end-to-end `FlowWorkbench` SPEC-002 integration at `1440x900`: folder-backed Project creation (`422` read-only guard -> 5-tab workspace + sidebar switcher sync); Global Agent Library & Project Agents tab (`Refresh CLIs`, disabled uninstalled CLI, catalog effort vs custom model, `409` duplicate & bound delete); Software Team `422` check + SPEC-003 Run disable & Single Agent Flow live WebSocket telemetry streaming into Watch; Specs (`v1 -> v2 -> Copy to project`), Instruction, Folders, and zero credential inputs. |

### 5.3 Running Full & Targeted Tests

```bash
# Run all 92 Rust tests across the workspace
cargo test --workspace

# Run targeted SPEC-002 Rust unit & integration suites
cargo test -p flow-contracts projects_agents
cargo test -p flow-engine project_rules
cargo test -p flow-harnesses --test provider_detect
cargo test -p flow-daemon folder_probe
cargo test -p flow-daemon projects_db
cargo test -p flow-daemon --test spec002_integration

# Run targeted SPEC-001 Rust integration suites
cargo test -p flow-engine
cargo test -p flow-harnesses --test harness_e2e
cargo test -p flow-daemon --test daemon_integration
cargo test -p flow-daemon --test daemon_integration cancel_active_run

# Run all 114 Vitest frontend tests (1440x900 desktop baseline)
pnpm test

# Run targeted SPEC-002 Vitest suites
pnpm exec vitest run packages/ui/src/spec002Primitives.test.tsx
pnpm exec vitest run packages/domain/src/agentFormRules.test.ts packages/domain/src/spec002Stores.test.ts
pnpm exec vitest run packages/nodes/src/spec002Nodes.test.tsx
pnpm exec vitest run packages/canvas/src/workspace/projectTabs.test.tsx packages/canvas/src/workspace/baseFlowsAgents.test.tsx packages/canvas/src/spec002Workspace.test.tsx

# Run targeted SPEC-001 Vitest suites or filter by title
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

1. **Commit Contracts First:** Commit shared Rust traits (`crates/flow-contracts/src/traits.rs`), wire DTOs (`src/lib.rs`, `src/projects_agents.rs`), and generated TypeScript bindings (`packages/contracts/src/bindings.ts`) onto `feat/<feature-name>` before branching parallel workers.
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

# 3. Backend Functional, Cycle, Worktree, CAS, Harness & SPEC-002 Daemon Integration Tests
cargo test --workspace

# 4. Frontend Core Flow & SPEC-002 Workspace Tests (1440x900 desktop baseline)
pnpm test

# 5. Diff Review Summary
git log --oneline main..feat/<feature-name>
git diff --stat main...feat/<feature-name>
```

All five outputs must be presented cleanly before merging to `main`.
