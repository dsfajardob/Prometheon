# Prometheon API, CLI & Persistence Reference

This reference documents the implemented **SPEC-001** and **SPEC-002** runtime interfaces of Prometheon: the `flow-daemon` CLI, `flow-tauri` desktop shell runtime environment, HTTP REST API (low-level flows/runs/assets plus SPEC-002 providers, projects, specs, Base Flows, and agent profiles), WebSocket event streaming protocol, canonical node ports, and SQLite WAL / filesystem storage layout.

> **Scope Note (SPEC-001 + SPEC-002 Implemented vs. SPEC-003+ Deferred):** Every flag, route, event, port, error code, and table below reflects the live codebase in `crates/*` and `packages/*`. Implemented capabilities cover **SPEC-001** (bounded-cycle DAG/loop flow engine, headless CLI execution, Git worktree checkpoint/rollback, BLAKE3 CAS with HTTP `Range` serving, and 30 Hz WebSocket telemetry) and **SPEC-002** (host CLI provider discovery, folder-backed Project workspaces, versioned Project Specifications with explicit copy-to-project, two seeded Base Flows with role-slot binding and `Single Agent Flow` execution, and Agent Profile CRUD with catalog/effort validation). Deferred **SPEC-003+** capabilities—including multi-turn `Software Team Flow` runtime execution (`flw_software_team` returns `422` `flow_not_runnable`), `CustomProgram` Python workers via `uv run` (reserved wire variant in `AgentRuntimeConfig`; rejected with `422` `unsupported_runtime_kind`), interactive PTY/ACP harness streaming, Bun/`uv` coded-agent JSON-RPC workers, 3D/video/CodeMirror inspectors, low-level flow deletion endpoints, and paginated run history APIs—are not yet executable and are explicitly marked where reserved.

> **Zero-Credential & Host-Native Policy:** Prometheon never stores API keys, accepts LLM bearer tokens, or runs Docker containers. All API endpoints are designed for local loopback execution (`127.0.0.1`) with permissive local CORS (`CorsLayer::permissive()`) so the browser SPA and the Tauri v2 WebView communicate with `flow-daemon` identically.

---

## 1. Runtime CLI & Environment Reference

### 1.1 `flow-daemon` CLI Flags & Environment Variables

Source: `crates/flow-daemon/src/main.rs`, `crates/flow-daemon/src/lib.rs`

```bash
cargo run -p flow-daemon -- [OPTIONS]
```

| Flag | Env Var | Type | Default | Description |
| --- | --- | --- | --- | --- |
| `--data-dir <PATH>` | `FLOW_DATA_DIR` | `PathBuf` | `<OS data home>/dev.prometheon.flow` | App data folder (definitions, settings, `state.db`), shared with the desktop app. The OS data home is `~/Library/Application Support` (macOS), `%APPDATA%` (Windows) or `$XDG_DATA_HOME` / `~/.local/share` (Linux). Created automatically if missing; on Unix the folder is 0700 and the app's files 0600. A `state.db` written by a newer Prometheon is refused at start without being changed; an older one is backed up beside itself (`state.db.pre-migration.<ms>.v<schema>.bak`, newest five kept) before its upgrade and restored if the upgrade fails. |
| `--host <ADDR>` | — | `String` | `127.0.0.1` | Local TCP bind host address. |
| `--port <PORT>` | — | `u16` | `8421` | Local TCP bind port. Pass `0` to bind an OS-assigned ephemeral port (`127.0.0.1:0`). |
| `--static-dir <PATH>` | — | `PathBuf` (optional) | `None` | Optional directory containing built frontend SPA assets (e.g., `packages/canvas/dist`). When the directory exists, non-`/api/*` routes serve static files with SPA fallback to `{static_dir}/index.html`. |
| `-h`, `--help` | — | — | — | Prints CLI usage information. |
| `-V`, `--version` | — | — | — | Prints crate version (`0.1.0`). |

#### Logging (`RUST_LOG`)

`flow-daemon` initializes `tracing_subscriber` with `EnvFilter::try_from_default_env()`. When `RUST_LOG` is unset, it defaults to:

```text
flow_daemon=info,flow_engine=info,flow_git_cas=info,flow_harnesses=info,tower_http=info
```

#### Startup & Shutdown Lifecycle

1. **Startup (`start_daemon` / `start_daemon_with_detector`):**
   - Creates `--data-dir` if absent.
   - Opens `{data_dir}/state.db` in SQLite WAL mode and executes idempotent schema migrations for all **11 tables** (5 SPEC-001 core tables + 6 SPEC-002 tables from `migrations/0002_projects_agents.sql`).
   - Runs `worktree_driver.prune_expired_leases()` to remove stale or orphaned Git worktrees left behind by prior crashes.
   - Initializes `HostCliProviderDetector` (`30 s` cache TTL, `1500 ms` per-CLI `--version` probe timeout) and mounts both SPEC-001 routes and `spec002_router()` under `/api`.
   - Binds the TCP listener (resolving `:0` if ephemeral) and logs `Prometheon flow-daemon ready` with the resolved HTTP origin.
2. **Graceful Shutdown (`Ctrl-C` / `RunningDaemon::shutdown`):**
   - Cancels every active run (`RunManager::cancel_all_active`), waiting up to `1900 ms` per run for OS process-tree termination and sweeping any lingering `worktree_leases`.
   - Stops the Axum HTTP/WS listener cleanly and closes the SQLite connection pool.

---

### 1.2 `flow-tauri` Desktop Runtime Environment

Source: `crates/flow-tauri/src/lib.rs`, `crates/flow-tauri/tauri.conf.json`, `packages/canvas/src/origin.ts`

`flow-tauri` is a thin Tauri v2 native WebView wrapper containing **zero** orchestration IPC commands. On boot it starts `flow-daemon` in-process on `127.0.0.1:0` (ephemeral loopback port), opens a resizable `1440x900` window (`label = "main"`), and shuts down the embedded daemon cleanly on `RunEvent::Exit`.

#### Environment Variables & Globals

| Symbol | Scope | Behavior |
| --- | --- | --- |
| `FLOW_DATA_DIR` | Process env | Overrides the embedded daemon data directory. Precedence: (1) non-blank `FLOW_DATA_DIR`, (2) OS app data directory (`dev.prometheon.flow`), (3) `{temp_dir}/prometheon-data`. |
| `RUST_LOG` | Process env | Tracing filter. Defaults to `flow_tauri=info,flow_daemon=info,flow_engine=info,flow_git_cas=info,flow_harnesses=info,tower_http=info`. |
| `window.__PROMETHEON_DAEMON_ORIGIN__` | WebView JS global | Injected via Tauri `WebviewWindowBuilder::initialization_script` before any page script executes (e.g., `"http://127.0.0.1:54321"`), escaped against `<`, `>`, `&`, U+2028, and U+2029. |

#### Static Asset Discovery & Initial URL Selection

1. `flow-tauri` checks candidate directories in order for a folder containing `index.html`:
   - `{resource_dir}/dist`, `{resource_dir}/canvas-dist`, `{resource_dir}`
   - Ancestor `packages/canvas/dist` relative to `current_dir`
   - Ancestor `packages/canvas/dist` relative to `current_exe`
2. If a static directory is found, the embedded `flow-daemon` mounts it via `static_dir` and the WebView opens `WebviewUrl::External(daemon.origin())`.
3. Otherwise, the WebView opens `WebviewUrl::App("index.html")` (using `devUrl = http://127.0.0.1:5421` in Tauri dev mode, or the bundled `crates/flow-tauri/web-shell/index.html` fallback which probes `window.__PROMETHEON_DAEMON_ORIGIN__`).

#### Frontend API Base URL Resolution (`packages/canvas/src/origin.ts`)

`resolveApiBaseUrl()` resolves the daemon origin identically across Desktop and Web in this strict priority order:

1. `window.__PROMETHEON_DAEMON_ORIGIN__` (non-blank string injected by `flow-tauri`)
2. `import.meta.env.VITE_API_BASE_URL` (optional Vite build/runtime override)
3. `window.location.origin` (when `http:` or `https:`, excluding `file:`, `tauri:`, `about:`, `tauri.localhost`, and `"null"`)
4. Fallback default: `http://127.0.0.1:8421`

---

## 2. REST API Reference

Source: `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/projects_routes.rs`, `crates/flow-daemon/src/folder_probe.rs`, `crates/flow-daemon/src/error.rs`, `crates/flow-contracts/src/lib.rs`, `crates/flow-contracts/src/projects_agents.rs`, `crates/flow-engine/src/project_rules.rs`, `crates/flow-harnesses/src/provider_detect.rs`, `packages/domain/src/apiClient.ts`, `packages/domain/src/spec002ApiClient.ts`

All API routes are mounted under `/api`. Unknown paths under `/api/*` return a JSON `404` (`ApiErrorResponse`) and never fall through to the SPA fallback.

### 2.1 Wire Serialization & Error Format

#### Rust / Serde Enum Convention & Identifiers

All wire contracts are generated from `crates/flow-contracts` into `packages/contracts/src/bindings.ts` via `specta` v2 with `specta_serde::Format`:

- **Externally Tagged Enums (Serde Default — SPEC-001 & Unit Enums):**
  - Unit variants serialize as JSON strings: `"Healthy"`, `"Skip"`, `"MaxIterationsReached"`, `"Forward"`, `"LoopBack"`, `"ReadWrite"`, `"ReadOnly"`, `"Draft"`, `"InProgress"`, `"Done"`, `"Archived"`, `"SingleAgent"`, `"SoftwareTeam"`, `"ClaudeCode"`, `"Codex"`, `"Antigravity"`, `"Pi"`, `"Hermes"`, `"OpenCode"`, `"Low"`, `"Medium"`, `"High"`, `"Max"`, `"Text"`, `"Code"`, `"Data"`, `"Verdict"`, `"Asset"`.
  - Tuple / struct variants serialize as single-key JSON objects: `{"Text": "hello"}`, `{"Input": {"value": {"Text": "hello"}}}`, `{"DataConditionMet": {"predicate_index": 0}}`.
- **Internally Tagged Enums (SPEC-002):** Two SPEC-002 discriminated unions use `#[serde(tag = "...", rename_all = "snake_case")]`:
  - **`OutputContract`** (discriminated by `"kind"`):
    - `{"kind": "text", "expected_files": ["docs/spec.md"]}`
    - `{"kind": "code", "check_command": "cargo test"}` (`check_command` is nullable)
    - `{"kind": "data", "json_schema": {"type": "object"}}` (`json_schema` is nullable)
    - `{"kind": "verdict"}`
    - `{"kind": "asset", "accepted_mimes": ["image/png"]}`
  - **`AgentRuntimeConfig`** (discriminated by `"runtime_kind"`):
    - `{"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "claude-sonnet-4-6", "effort": "High", "system_prompt": "...", "main_prompt": "...", "tools": {...}}`
    - `{"runtime_kind": "custom_program", "source_path": "...", "approved_hash": null, "recognized_framework": null, "enabled": false}` *(reserved for SPEC-003+; rejected with `422` `unsupported_runtime_kind` in SPEC-002)*
- **Optional Fields:** Rust `Option<T>` fields serialize as `null` when absent and accept omitted or `null` values on input.
- **SPEC-002 Prefixed ULIDs & Timestamps:** Persistent SPEC-002 records use 30-character prefixed Crockford Base32 ULIDs (`<prefix>_<26-char ULID>`): `prj_` (`ProjectId`), `fld_` (`LinkedFolder.id`), `spc_` (`SpecId`), `spv_` (`ProjectSpecVersion.id`), `agt_` (`AgentId`), plus seeded template IDs `flw_single_agent` and `flw_software_team` (`FlowTemplateId`). SPEC-002 timestamps (`created_at_utc_ms`, `updated_at_utc_ms`) are UTC epoch milliseconds (`i64`, exported to TypeScript as `number`).

#### SPEC-001 Standard Error Envelope (`ApiErrorResponse`)

All SPEC-001 handlers (`/api/flows*`, `/api/runs*`, `/api/assets/{hash}`) and the `/api/*` 404 fallback return JSON conforming to `ApiErrorResponse`:

```json
{
  "code": "VALIDATION_FAILED",
  "message": "Flow validation failed with 2 error(s)",
  "validation_errors": [
    {
      "IncompatiblePortTypes": {
        "edge_id": "edge-bad-type",
        "source_type": "Text",
        "target_type": "Workspace"
      }
    },
    {
      "UnguardedCycle": {
        "nodes": ["node-a", "node-b"]
      }
    }
  ]
}
```

##### SPEC-001 HTTP Status & Error Code Matrix

| HTTP Status | `code` | Trigger Condition |
| --- | --- | --- |
| `400 Bad Request` | `BAD_REQUEST` | Blank/whitespace `{id}` path parameter on `PUT /api/flows/{id}`. |
| `400 Bad Request` | `INVALID_INPUT` | Malformed BLAKE3 hash on `GET /api/assets/{hash}` (must be 64 lowercase ASCII hex characters) or invalid input contract error. |
| `404 Not Found` | `NOT_FOUND` | Unknown `/api/*` endpoint, missing flow ID, or missing run ID (including before WebSocket upgrade). |
| `404 Not Found` | `ASSET_NOT_FOUND` | Valid 64-hex BLAKE3 hash whose blob does not exist in `{FLOW_DATA_DIR}/cas/blobs/`. |
| `422 Unprocessable Entity` | `VALIDATION_FAILED` | Flow graph failed static validation (`validate_flow`). `validation_errors` contains all detected `ValidationError` entries. |
| `409 Conflict` | `STORE_NEWER_THAN_APP` | A write that would change something a newer Prometheon wrote (its `schema_version` is newer than this version knows): the SQLite stores (`state.db`, a workspace's `store.db`), a flow or flow-template file, an agent file, a session-template file, the app settings file (`{FLOW_DATA_DIR}/settings.json`) or a project settings file (`<workspace>/.prometheon/settings.json`). Nothing is written; install a newer Prometheon to change it. Routes that answer `{ detail, fields, status }` (agents, settings, projects, session templates) send the same 409 with the message in `detail`. |
| `500 Internal Server Error` | `ENGINE_ERROR` | Unexpected coordinator / execution engine failure. |
| `500 Internal Server Error` | `INTERNAL_ERROR` | Database, filesystem I/O, Git, harness, or serialization error. |

##### `ValidationError` Variants

| Variant | JSON Shape | Meaning |
| --- | --- | --- |
| `DuplicateNodeId` | `{"DuplicateNodeId": {"node_id": "..."}}` | Two or more nodes share the same `id`. |
| `DuplicateEdgeId` | `{"DuplicateEdgeId": {"edge_id": "..."}}` | Two or more edges share the same `id`. |
| `MissingNode` | `{"MissingNode": {"edge_id": "...", "node_id": "..."}}` | Edge references a `source_node` or `target_node` not present in `nodes`. |
| `MissingPort` | `{"MissingPort": {"edge_id": "...", "node_id": "...", "port_id": "...", "direction": "Input" \| "Output"}}` | Edge references a port ID missing from the node's `inputs` or `outputs`. |
| `IncompatiblePortTypes` | `{"IncompatiblePortTypes": {"edge_id": "...", "source_type": "...", "target_type": "..."}}` | Source output `PortDataType` is not compatible with target input `PortDataType`. |
| `InvalidLoopBackTarget` | `{"InvalidLoopBackTarget": {"edge_id": "...", "target_node": "...", "target_port": "..."}}` | A `LoopBack` edge does not target a `LoopController` node's `is_loop_feedback: true` input port. |
| `UnguardedCycle` | `{"UnguardedCycle": {"nodes": ["node-a", "node-b"]}}` | Strongly connected component (or self-loop) formed solely by `Forward` edges (detected via Tarjan's SCC). |

#### SPEC-002 Structured Error Envelope (`ApiErrorEnvelope`)

Source: `crates/flow-contracts/src/projects_agents.rs`, `crates/flow-daemon/src/error.rs` (`Spec002ApiError`)

Every SPEC-002 route (`/api/providers`, `/api/projects*`, `/api/specs*`, `/api/flow-templates`, `/api/agents*`) returns JSON conforming to `ApiErrorEnvelope`, enabling deterministic form field mapping in the UI:

```json
{
  "status": 422,
  "detail": "Agent profile validation failed",
  "fields": [
    {
      "field": "runtime.provider",
      "code": "provider_not_installed",
      "message": "CLI provider 'Codex' (codex) is not installed on this host"
    },
    {
      "field": "runtime.effort",
      "code": "unsupported_effort",
      "message": "Model 'claude-haiku-4-5' does not support effort level selection"
    }
  ]
}
```

- `status` (`u16`): Matches the HTTP status code (`400`, `404`, `409`, `422`, `500`).
- `detail` (`string`): Human-readable error summary.
- `fields` (`FieldValidationError[]`): Zero or more structured `{ field, code, message }` entries for inline form or slot validation display.

##### SPEC-002 HTTP Status & `FieldValidationError` Code Matrix

| HTTP Status | `fields[].code` | Typical `fields[].field` | Trigger Condition |
| --- | --- | --- | --- |
| `400 Bad Request` | *(none — `fields: []`)* | — | Mapped from `DaemonError::BadRequest` on run startup. |
| `404 Not Found` | *(none — `fields: []`)* | — | Missing project, spec, flow template, or agent ID (including `project_id` on `POST /api/agents` or `spec_id` on flow run launch). |
| `404 Not Found` | `version_not_found` | `version` | Requested `version` does not exist for the spec on `POST /api/specs/{id}/copy-to-project`. |
| `409 Conflict` | `duplicate_root_path` | `root_path` | Another project already uses the same canonicalized `root_path` (`UNIQUE` constraint on `projects.root_path`). |
| `409 Conflict` | `duplicate_name` | `name` | An agent with the same case-insensitive name (`LOWER(name)`) already exists in the same scope (Global Library or within the same `project_id`). |
| `409 Conflict` | `agent_in_use` | `id` | `DELETE /api/agents/{id}` rejected because the agent is still assigned to one or more `project_flow_bindings` slots; `detail`/`message` lists each `project_name (flow_template_id / slot_key)`. |
| `422 Unprocessable Entity` | `required` | `name`, `role`, `title`, `brief`, `runtime.model` | Required text value is empty or whitespace-only (or both `brief` and selected spec markdown body are empty on run launch). |
| `422 Unprocessable Entity` | `invalid_directory` | `root_path`, `linked_folders.<idx>.path` | Directory path is blank, does not exist, cannot be canonicalized/read, or points to a non-directory (e.g., regular file). |
| `422 Unprocessable Entity` | `folder_not_writable` | `root_path`, `linked_folders.<idx>.path` | Directory fails write probe on disk (enforced for `root_path`, primary output folders, `ReadWrite` linked folders, `copy-to-project`, and `Single Agent Flow` target workdir / `asset_output_subdir`). |
| `422 Unprocessable Entity` | `invalid_relative_path` | `asset_output_subdir`, `output_contract.expected_files` | Path contains `..`, leading `/` or `\`, Windows drive prefix (`C:`), NUL byte, or is blank (`"."` is permitted for `asset_output_subdir` only; rejected for `expected_files`). |
| `422 Unprocessable Entity` | `multiple_primary_folders` | `linked_folders` | `PATCH /api/projects/{id}` specifies more than one linked folder with `is_primary_output: true`. |
| `422 Unprocessable Entity` | `primary_must_be_read_write` | `linked_folders.<idx>.access` | A linked folder with `is_primary_output: true` uses `access: "ReadOnly"`. |
| `422 Unprocessable Entity` | `provider_not_installed` | `runtime.provider`, `slot_assignments.<slot_key>` | Selected `CliProviderId` is not installed (`installed == false`) on the host `PATH` (enforced on agent create/update, strict flow binding save, and run launch). |
| `422 Unprocessable Entity` | `unsupported_effort` | `runtime.effort` | Selected `effort` is non-null for a catalog model with empty `supported_efforts`, or is not included in that catalog model's `supported_efforts`. Custom free-text model IDs allow any `Option<EffortLevel>`. |
| `422 Unprocessable Entity` | `unsupported_runtime_kind` | `runtime.runtime_kind`, `slot_assignments.<slot_key>` | `AgentRuntimeConfig` uses `"runtime_kind": "custom_program"`, which is reserved for SPEC-003+. |
| `422 Unprocessable Entity` | `invalid_mime` | `output_contract.accepted_mimes` | Blank/whitespace entry in `OutputContract` (`kind: "asset"`) `accepted_mimes`. |
| `422 Unprocessable Entity` | `unknown_slot` | `slot_assignments.<slot_key>` | `PUT /api/projects/{id}/flows/{flow_id}` includes a `slot_key` not declared on the `FlowTemplate`. |
| `422 Unprocessable Entity` | `unassigned_slot` | `slot_assignments.<slot_key>` | Required role slot has no assigned agent (reported in `slot_readiness` on `GET`/`PUT`, and causes `422` on `POST .../runs`). |
| `422 Unprocessable Entity` | `agent_not_found` | `slot_assignments.<slot_key>` | Assigned `AgentId` does not exist or is not visible to the project (neither global nor owned by `{id}`). |
| `422 Unprocessable Entity` | `incompatible_output_contract` | `slot_assignments.<slot_key>` | Assigned agent's `output_contract.kind()` does not match the slot's `required_output` (`Text`, `Data`, `Code`, or `Verdict`). |
| `422 Unprocessable Entity` | `archived_spec` | `spec_id` | Selected `spec_id` has status `"Archived"` and cannot launch a flow run. |
| `422 Unprocessable Entity` | `spec_wrong_project` | `spec_id` | Selected `spec_id` belongs to a different project than `{id}`. |
| `422 Unprocessable Entity` | `flow_not_runnable` | `flow_id` | Attempted to run `flw_software_team` (`runnable_in_current_tier: false`; multi-turn execution arrives in SPEC-003). |
| `500 Internal Server Error` | *(none — `fields: []`)* | — | Unexpected database, filesystem I/O, serialization, or execution engine error. |

> **Note:** Malformed JSON syntax or schema-deserialization failures (such as `max_iterations: 0`, `budgets.timeout_secs: 0`, or `budgets.max_turns: 0`, which violate `NonZeroU32`) are rejected directly by Axum's `Json` extractor before entering the route handler (`400`/`422`).

---

### 2.2 SPEC-001 Endpoint Reference (Flows, Runs & Assets)

#### Summary Table

| Method | Path | Success Status | Response Type |
| --- | --- | --- | --- |
| `GET` | `/api/health` | `200 OK` | `{ "status": "ok" }` |
| `GET` | `/api/flows` | `200 OK` | `FlowSummary[]` |
| `GET` | `/api/flows/{id}` | `200 OK` | `FlowGraph` |
| `PUT` | `/api/flows/{id}` | `200 OK` | `FlowGraph` |
| `POST` | `/api/flows/{id}/runs` | `202 Accepted` | `StartRunResponse` |
| `GET` | `/api/runs/{id}` | `200 OK` | `RunDetailsResponse` |
| `POST` | `/api/runs/{id}/cancel` | `200 OK` | `CancelRunResponse` |
| `GET` | `/api/runs/{id}/ws` | `101 Switching Protocols` | WebSocket (`RunEvent` JSON frames) |
| `GET` | `/api/runs/{id}/events` | `101 Switching Protocols` | Compatibility alias for `/api/runs/{id}/ws` |
| `GET` | `/api/assets/{hash}` | `200 OK` / `206 Partial Content` / `304 Not Modified` | Raw blob stream |

---

#### `GET /api/health`

Liveness probe used by the browser UI, Tauri fallback shell, and tests.

- **Status Codes:** `200 OK`
- **Response Body:**

```json
{
  "status": "ok"
}
```

---

#### `GET /api/flows`

Lists all persisted flows ordered by `updated_at_ms DESC, id ASC`.

- **Status Codes:** `200 OK`, `500 INTERNAL_ERROR`
- **Response Body (`FlowSummary[]`):**

```json
[
  {
    "id": "flow-bounded-loop",
    "name": "Bounded Loop",
    "description": "Runs an iterative harness guarded by a LoopController until /tests_passed is truthy or loop bounds break.",
    "node_count": 4,
    "edge_count": 5,
    "updated_at_ms": 1765594553000
  }
]
```

---

#### `GET /api/flows/{id}`

Retrieves the full persisted `FlowGraph` for `{id}`.

- **Path Parameters:** `id` (`FlowId` string)
- **Status Codes:** `200 OK`, `404 NOT_FOUND`, `500 INTERNAL_ERROR`
- **Response Body:** `FlowGraph` (see schema in `PUT /api/flows/{id}`).

---

#### `PUT /api/flows/{id}`

Validates and upserts a `FlowGraph`.

- **Path Parameters:** `id` (`FlowId` string; must not be empty or whitespace-only)
- **Request Headers:** `Content-Type: application/json`
- **Behavior:**
  - If `graph.id` in the request body differs from path `{id}`, the daemon normalizes `graph.id` to match `{id}` before validating and saving.
  - Runs `flow_engine::validate_flow(&graph)`. If any validation errors exist, returns `422 Unprocessable Entity` (`VALIDATION_FAILED`) without modifying SQLite.
  - Upserts the validated graph into `flows` and returns the normalized `FlowGraph`.
- **Status Codes:** `200 OK`, `400 BAD_REQUEST`, `422 VALIDATION_FAILED`, `500 INTERNAL_ERROR`

##### Request / Response Schema (`FlowGraph`)

```json
{
  "id": "flow-bounded-loop",
  "name": "Bounded Loop",
  "description": "Iterative fix loop guarded by a LoopController.",
  "nodes": [
    {
      "id": "input-workspace",
      "label": "Workspace Input",
      "position": { "x": 60, "y": 220 },
      "kind": {
        "Input": {
          "value": {
            "Workspace": {
              "repo_root": "/path/to/repo",
              "commit_sha": "HEAD",
              "hidden_ref": "HEAD",
              "diff_asset": null
            }
          }
        }
      },
      "inputs": [],
      "outputs": [
        {
          "id": "out",
          "label": "Output",
          "data_type": "Workspace",
          "required": false,
          "is_loop_feedback": false
        }
      ]
    },
    {
      "id": "loop-controller",
      "label": "Loop Controller",
      "position": { "x": 380, "y": 220 },
      "kind": {
        "LoopController": {
          "policy": {
            "max_iterations": 5,
            "max_duration_ms": 120000,
            "max_loop_tokens": 50000,
            "max_run_tokens": null,
            "break_on_quota_warning": true,
            "until_data": [
              {
                "JsonPointerTruthy": {
                  "port": "feedback",
                  "pointer": "/tests_passed"
                }
              }
            ]
          }
        }
      },
      "inputs": [
        { "id": "in", "label": "Entry", "data_type": "Any", "required": false, "is_loop_feedback": false },
        { "id": "feedback", "label": "Loop Feedback", "data_type": "Any", "required": false, "is_loop_feedback": true }
      ],
      "outputs": [
        { "id": "continue", "label": "Continue", "data_type": "Any", "required": false, "is_loop_feedback": false },
        { "id": "exit", "label": "Exit", "data_type": "Any", "required": false, "is_loop_feedback": false },
        { "id": "break_reason", "label": "Break Reason", "data_type": "Json", "required": false, "is_loop_feedback": false }
      ]
    },
    {
      "id": "harness-loop-body",
      "label": "Iterative Harness",
      "position": { "x": 740, "y": 100 },
      "kind": {
        "Harness": {
          "cli_bin": "fake-harness",
          "args_template": ["--edit", "solution.txt", "--pass-on-iteration", "2"],
          "prompt_template": "Iterate until tests pass.",
          "output_globs": ["solution.txt"]
        }
      },
      "inputs": [
        { "id": "workspace", "label": "Workspace", "data_type": "Workspace", "required": false, "is_loop_feedback": false },
        { "id": "prompt", "label": "Prompt", "data_type": "Text", "required": false, "is_loop_feedback": false },
        { "id": "asset", "label": "Asset", "data_type": "Asset", "required": false, "is_loop_feedback": false },
        { "id": "feedback", "label": "Feedback", "data_type": "Any", "required": false, "is_loop_feedback": false }
      ],
      "outputs": [
        { "id": "workspace", "label": "Workspace", "data_type": "Workspace", "required": false, "is_loop_feedback": false },
        { "id": "result", "label": "Result JSON", "data_type": "Json", "required": false, "is_loop_feedback": false },
        { "id": "text", "label": "Stdout Text", "data_type": "Text", "required": false, "is_loop_feedback": false },
        { "id": "asset", "label": "Output Asset", "data_type": "Asset", "required": false, "is_loop_feedback": false }
      ]
    }
  ],
  "edges": [
    {
      "id": "edge-loop-entry",
      "source_node": "input-workspace",
      "source_port": "out",
      "target_node": "loop-controller",
      "target_port": "in",
      "kind": "Forward"
    },
    {
      "id": "edge-loop-workspace",
      "source_node": "input-workspace",
      "source_port": "out",
      "target_node": "harness-loop-body",
      "target_port": "workspace",
      "kind": "Forward"
    },
    {
      "id": "edge-loop-continue",
      "source_node": "loop-controller",
      "source_port": "continue",
      "target_node": "harness-loop-body",
      "target_port": "feedback",
      "kind": "Forward"
    },
    {
      "id": "edge-loop-feedback",
      "source_node": "harness-loop-body",
      "source_port": "result",
      "target_node": "loop-controller",
      "target_port": "feedback",
      "kind": "LoopBack"
    }
  ]
}
```

##### Nested Contract Types

- **`FlowValue`:**
  - `{"Text": "string"}`
  - `{"Json": <arbitrary JSON value>}`
  - `{"Asset": AssetHandle}`
  - `{"Workspace": GitSnapshot}`
  - `"Skip"`
- **`AssetKind`:** `"Text" | "Code" | "Image" | "Video" | "Model3d" | "Log" | "Binary"`
- **`AssetHandle`:** `{ "hash": "<64 lowercase hex>", "kind": AssetKind, "mime": "text/plain", "size_bytes": 128, "filename": "node.log", "producer_node": "node-id" }`
- **`GitSnapshot`:** `{ "repo_root": "/abs/or/rel/path", "commit_sha": "HEAD", "hidden_ref": "refs/flows/<run>/<node>/iter_1", "diff_asset": AssetHandle | null }`
- **`DataPredicate`:**
  - `{"Equals": {"port": "feedback", "expected": <JSON value>}}` (matches `FlowValue::Json` structurally, or `FlowValue::Text` when `expected` is a JSON string)
  - `{"JsonPointerTruthy": {"port": "feedback", "pointer": "/tests_passed"}}` (RFC 6901 pointer; empty pointer `""` evaluates root; falsy: `null`, `false`, `0`, `""`, `[]`, `{}`)
  - `{"NumberAtLeast": {"port": "feedback", "pointer": "/score", "min": 90.0}}`
- **`LoopPolicy`:**
  - `max_iterations`: integer `>= 1` (`NonZeroU32` — required)
  - `max_duration_ms`: integer `>= 0` or `null`
  - `max_loop_tokens`: integer `>= 0` or `null`
  - `max_run_tokens`: integer `>= 0` or `null`
  - `break_on_quota_warning`: `boolean`
  - `until_data`: `DataPredicate[]`

---

#### `POST /api/flows/{id}/runs`

Starts a new asynchronous run for the persisted flow `{id}`.

- **Path Parameters:** `id` (`FlowId`)
- **Request Body:** None
- **Behavior:**
  - Loads the persisted `FlowGraph` (`404 NOT_FOUND` if missing) and re-validates it (`422 VALIDATION_FAILED` if invalid).
  - Generates a UUIDv4 `run_id`, persists an immutable flow snapshot in `runs` (`status = "Queued"`) plus `Pending` rows in `node_runs` for every node, registers the live broadcast/history handle in `RunManager`, and spawns `FlowCoordinator::execute_flow` in the background.
- **Status Codes:** `202 Accepted`, `404 NOT_FOUND`, `422 VALIDATION_FAILED`, `500 INTERNAL_ERROR`
- **Response Body (`StartRunResponse`):**

```json
{
  "run_id": "550e8400-e29b-41d4-a716-446655440000",
  "flow_id": "flow-bounded-loop",
  "status": "Queued"
}
```

---

#### `GET /api/runs/{id}`

Returns the latest persisted summary and per-node execution snapshots (ordered by `node_id ASC`) for run `{id}`.

- **Path Parameters:** `id` (`RunId`)
- **Status Codes:** `200 OK`, `404 NOT_FOUND`, `500 INTERNAL_ERROR`
- **Response Body (`RunDetailsResponse`):**

```json
{
  "summary": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "flow_id": "flow-bounded-loop",
    "status": "Succeeded",
    "started_at_ms": 1765594553100,
    "finished_at_ms": 1765594554250,
    "total_tokens": {
      "input_tokens": 200,
      "output_tokens": 90
    }
  },
  "nodes": [
    {
      "node_id": "harness-loop-body",
      "status": "Succeeded",
      "iteration": 2,
      "token_usage": {
        "input_tokens": 160,
        "output_tokens": 70
      },
      "quota_status": "Healthy",
      "break_reason": null,
      "outputs": {
        "result": {
          "Json": {
            "tests_passed": true,
            "iteration": 2
          }
        },
        "workspace": {
          "Workspace": {
            "repo_root": "/path/to/repo",
            "commit_sha": "7c9b6b1d34f5...",
            "hidden_ref": "refs/flows/550e8400-e29b-41d4-a716-446655440000/harness-loop-body/iter_2",
            "diff_asset": {
              "hash": "a1b2c3...64hex",
              "kind": "Text",
              "mime": "text/x-diff",
              "size_bytes": 248,
              "filename": "diff.patch",
              "producer_node": "harness-loop-body"
            }
          }
        }
      },
      "log_asset": {
        "hash": "d4e5f6...64hex",
        "kind": "Log",
        "mime": "text/plain",
        "size_bytes": 512,
        "filename": "harness-loop-body.log",
        "producer_node": "harness-loop-body"
      },
      "error": null
    }
  ]
}
```

- **`RunStatus`:** `"Queued" | "Running" | "Succeeded" | "Failed" | "Cancelled"`
- **`NodeRunStatus`:** `"Pending" | "Running" | "Succeeded" | "Skipped" | "Failed" | "Cancelled" | "RolledBack"`

---

#### `POST /api/runs/{id}/cancel`

Cancels an active run, terminates spawned CLI process trees, and releases worktree leases.

- **Path Parameters:** `id` (`RunId`)
- **Request Body:** None
- **Behavior:**
  - If the run is currently active: signals its `CancellationToken` (terminating child/grandchild process groups via `SIGTERM` -> `1500 ms` grace -> `SIGKILL` on Unix, or `KILL_ON_JOB_CLOSE` Job Objects on Windows), awaits run completion for up to `1900 ms`, sweeps any lingering worktree leases for `run_id`, and returns `cancelled: true`.
  - If the run exists in memory or SQLite but is already finished: sweeps any lingering worktree leases for `run_id` and returns `cancelled: false`.
  - If the run does not exist in memory or SQLite: returns `404 NOT_FOUND`.
- **Status Codes:** `200 OK`, `404 NOT_FOUND`, `500 INTERNAL_ERROR`
- **Response Body (`CancelRunResponse`):**

```json
{
  "run_id": "550e8400-e29b-41d4-a716-446655440000",
  "cancelled": true
}
```

---

#### `GET /api/assets/{hash}`

Streams an immutable Content-Addressed Storage (CAS) blob by its BLAKE3 hex digest.

- **Path Parameters:** `hash` (`Blake3Hash` — **must** be exactly 64 lowercase ASCII hex characters `[0-9a-f]{64}`).
- **Request Headers (optional):**
  - `Range: bytes=<start>-<end>` (standard RFC 9110 byte ranges served via `tower_http::services::ServeFile`)
  - Conditional caching headers (`If-Modified-Since`, `If-None-Match`, etc.)
- **Response Headers (on `200`, `206`, and `304`):**
  - `Cache-Control: public, max-age=31536000, immutable`
  - `Content-Type: <assets.mime>` (loaded from SQLite `assets` table when recorded; otherwise guessed by `ServeFile`)
  - `Accept-Ranges: bytes` / `Content-Range: bytes <start>-<end>/<total>` (on `206 Partial Content`)
- **Status Codes:**
  - `200 OK` — Full blob payload.
  - `206 Partial Content` — Byte-range slice for `Range` requests.
  - `304 Not Modified` — Conditional request match.
  - `400 Bad Request` (`code: "INVALID_INPUT"`) — Hash is not 64 lowercase hex characters (also blocks path traversal attempts).
  - `404 Not Found` (`code: "ASSET_NOT_FOUND"`) — Hash format is valid, but no blob exists at `{FLOW_DATA_DIR}/cas/blobs/{h[0..2]}/{h[2..4]}/{hash}`.

---

### 2.3 SPEC-002 Endpoint Reference (Providers, Projects, Specs, Base Flows & Agents)

Source: `crates/flow-daemon/src/projects_routes.rs`, `crates/flow-daemon/src/projects_db.rs`, `crates/flow-daemon/src/folder_probe.rs`, `crates/flow-contracts/src/projects_agents.rs`, `crates/flow-engine/src/project_rules.rs`, `crates/flow-harnesses/src/provider_detect.rs`

All SPEC-002 endpoints are mounted under `/api` via `spec002_router()` and return structured `ApiErrorEnvelope` responses on errors (`400`, `404`, `409`, `422`, `500`).

#### Summary Table

| Method | Path | Query Params | Success Status | Response Type |
| --- | --- | --- | --- | --- |
| `GET` | `/api/providers` | `refresh` (`bool`, default `false`) | `200 OK` | `DetectedProvider[]` |
| `GET` | `/api/projects` | — | `200 OK` | `Project[]` |
| `POST` | `/api/projects` | — | `201 Created` | `Project` |
| `GET` | `/api/projects/{id}` | — | `200 OK` | `Project` |
| `PATCH` | `/api/projects/{id}` | — | `200 OK` | `Project` |
| `DELETE` | `/api/projects/{id}` | — | `204 No Content` | *(empty)* |
| `GET` | `/api/projects/{id}/specs` | `include_archived` (`bool`, default `false`) | `200 OK` | `ProjectSpecSummary[]` |
| `POST` | `/api/projects/{id}/specs` | — | `201 Created` | `ProjectSpecDetail` |
| `GET` | `/api/specs/{id}` | — | `200 OK` | `ProjectSpecDetail` |
| `PATCH` | `/api/specs/{id}` | — | `200 OK` | `ProjectSpecDetail` |
| `POST` | `/api/specs/{id}/copy-to-project` | — | `200 OK` | `CopySpecToProjectResponse` |
| `GET` | `/api/flow-templates` | — | `200 OK` | `FlowTemplate[]` |
| `GET` | `/api/projects/{id}/flows` | — | `200 OK` | `ProjectFlowView[]` |
| `PUT` | `/api/projects/{id}/flows/{flow_id}` | — | `200 OK` | `ProjectFlowView` |
| `POST` | `/api/projects/{id}/flows/{flow_id}/runs` | — | `202 Accepted` | `StartRunResponse` |
| `GET` | `/api/agents` | `project_id` (`ProjectId`, optional) | `200 OK` | `AgentProfile[]` |
| `POST` | `/api/agents` | — | `201 Created` | `AgentProfile` |
| `GET` | `/api/agents/{id}` | — | `200 OK` | `AgentProfile` |
| `PUT` | `/api/agents/{id}` | — | `200 OK` | `AgentProfile` |
| `DELETE` | `/api/agents/{id}` | — | `204 No Content` | *(empty)* |

---

#### Providers

##### `GET /api/providers`

Detects locally installed CLI harnesses on the host `PATH` without reading, storing, or transmitting any credentials.

- **Query Parameters:**
  - `refresh` (`boolean`, optional, default `false`): When `true`, bypasses the `30 s` (`DEFAULT_CACHE_TTL_SECS`) in-memory detection cache and re-probes all 6 providers concurrently.
- **Detection Behavior (`HostCliProviderDetector`):**
  - Always returns all 6 providers in deterministic order (`ClaudeCode`, `Codex`, `Antigravity`, `Pi`, `Hermes`, `OpenCode`).
  - Resolves each binary on `PATH` (requiring executable permissions `0o111` on Unix; checking `.exe`, `.cmd`, `.bat`, and bare filename on Windows) and runs `<resolved_path> --version` with a `1500 ms` (`DEFAULT_PROBE_TIMEOUT_MS`) timeout and orphan-free process-tree cleanup (`ProcessTreeGuard`).
  - Extracts the first non-empty trimmed line from `stdout` (falling back to `stderr`). Missing binaries, non-zero exits, or timeouts report `installed: false`, `version: null`, and `resolved_path: null`.
  - Always attaches each provider's static `catalog_models` list (`static_catalog_models`).
- **Status Codes:** `200 OK`
- **Response Body (`DetectedProvider[]`):**

```json
[
  {
    "id": "ClaudeCode",
    "display_name": "Claude Code",
    "binary_name": "claude",
    "installed": true,
    "version": "claude 2.1.0",
    "resolved_path": "/usr/local/bin/claude",
    "catalog_models": [
      {
        "id": "claude-opus-4-6",
        "label": "Claude Opus 4.6",
        "supported_efforts": ["Low", "Medium", "High", "Max"]
      },
      {
        "id": "claude-sonnet-4-6",
        "label": "Claude Sonnet 4.6",
        "supported_efforts": ["Low", "Medium", "High"]
      },
      {
        "id": "claude-haiku-4-5",
        "label": "Claude Haiku 4.5",
        "supported_efforts": []
      }
    ]
  }
]
```

##### Static Provider & Model Catalog (`static_catalog_models`)

| `CliProviderId` | `display_name` | `binary_name` | Catalog Model IDs & `supported_efforts` |
| --- | --- | --- | --- |
| `ClaudeCode` | `Claude Code` | `claude` | `claude-opus-4-6` (`Low`, `Medium`, `High`, `Max`), `claude-sonnet-4-6` (`Low`, `Medium`, `High`), `claude-haiku-4-5` (`[]`) |
| `Codex` | `Codex` | `codex` | `gpt-5.4` (`Low`, `Medium`, `High`, `Max`), `gpt-5.3-codex` (`Low`, `Medium`, `High`), `gpt-5.3-codex-mini` (`[]`) |
| `Antigravity` | `Antigravity` | `agy` | `gemini-3.1-pro` (`Low`, `Medium`, `High`, `Max`), `gemini-3-flash` (`Low`, `Medium`, `High`), `gemini-3-flash-lite` (`[]`) |
| `Pi` | `Pi` | `pi` | `pi-default` (`Low`, `Medium`, `High`), `pi-fast` (`[]`) |
| `Hermes` | `Hermes` | `hermes` | `hermes-default` (`Low`, `Medium`, `High`), `hermes-fast` (`[]`) |
| `OpenCode` | `OpenCode` | `opencode` | `opencode-default` (`Low`, `Medium`, `High`), `opencode-fast` (`[]`) |

---

#### Projects & Linked Folders

##### `GET /api/projects`

Lists all persisted Projects ordered by `updated_at_utc_ms DESC, id ASC` (with each project's `linked_folders` ordered by `is_primary_output DESC, id ASC`).

- **Behavior:** Refreshes live `(is_writable_on_disk, git_branch)` for every linked folder against the host filesystem via `probe_existing_folder_status`. If a previously linked folder was deleted or became read-only, the call still succeeds and reports `is_writable_on_disk: false` and `git_branch: null`.
- **Status Codes:** `200 OK`, `500`
- **Response Body:** `Project[]` (see `Project` schema below).

##### `POST /api/projects`

Validates a local directory and creates a folder-backed Project workspace.

- **Request Headers:** `Content-Type: application/json`
- **Request Body (`CreateProjectRequest`):**

```json
{
  "name": "Prometheon",
  "description": "Local-first multi-agent orchestrator workspace",
  "root_path": "/Users/dev/projects/prometheon",
  "asset_output_subdir": "outputs"
}
```

- **Behavior:**
  - Trims `name` (`422` `required` if empty) and validates `asset_output_subdir` (defaults to `"."` if omitted/`null`; accepts `"."` or a safe relative path without `..`, leading `/`/`\`, drive prefixes, or NUL bytes; otherwise `422` `invalid_relative_path`).
  - Canonicalizes `root_path` via `tokio::fs::canonicalize`, verifies it is a directory (`422` `invalid_directory`), probes writability by creating and immediately deleting a temporary `.prometheon_write_probe_<uuid>` file (`422` `folder_not_writable` if read-only), and detects the Git branch via `git -C <dir> rev-parse --abbrev-ref HEAD` (`2 s` timeout, `GIT_TERMINAL_PROMPT=0`, stripped `GIT_*` env vars; `null` for non-Git directories).
  - Transactionally inserts the Project (`id: prj_...`), creates the initial primary `LinkedFolder` (`id: fld_...`, `label: "Project Root"`, `is_primary_output: true`, `access: "ReadWrite"`), seeds `core_instruction` with `DEFAULT_CORE_INSTRUCTION` (`"## Global rules\n\n## Architecture guidelines\n\n## Working with the folders\n"`), and seeds empty `{}` rows in `project_flow_bindings` for both `flw_single_agent` and `flw_software_team`.
- **Status Codes:** `201 Created`, `409 Conflict` (`duplicate_root_path`), `422 Unprocessable Entity`, `500`
- **Response Body (`Project`):**

```json
{
  "id": "prj_01JXYZ00000000000000000001",
  "name": "Prometheon",
  "description": "Local-first multi-agent orchestrator workspace",
  "root_path": "/Users/dev/projects/prometheon",
  "asset_output_subdir": "outputs",
  "linked_folders": [
    {
      "id": "fld_01JXYZ00000000000000000002",
      "path": "/Users/dev/projects/prometheon",
      "label": "Project Root",
      "is_primary_output": true,
      "access": "ReadWrite",
      "is_writable_on_disk": true,
      "git_branch": "feat/002-projects-flows-agents",
      "description": ""
    }
  ],
  "core_instruction": "## Global rules\n\n## Architecture guidelines\n\n## Working with the folders\n",
  "created_at_utc_ms": 1765594553000,
  "updated_at_utc_ms": 1765594553000
}
```

##### `GET /api/projects/{id}`

Retrieves a single `Project` by `ProjectId` with live-probed `is_writable_on_disk` and `git_branch` on every linked folder.

- **Path Parameters:** `id` (`ProjectId`)
- **Status Codes:** `200 OK`, `404 Not Found`, `500`
- **Response Body:** `Project`

##### `PATCH /api/projects/{id}`

Partially updates Project metadata, Core System Instruction, asset output subdirectory, or replaces the linked folder list.

- **Path Parameters:** `id` (`ProjectId`)
- **Request Headers:** `Content-Type: application/json`
- **Request Body (`UpdateProjectRequest` — all fields optional / nullable):**

```json
{
  "name": "Prometheon",
  "description": "Updated workspace description",
  "asset_output_subdir": "outputs",
  "core_instruction": "## Global rules\nAlways enforce strict typing.\n",
  "linked_folders": [
    {
      "id": "fld_01JXYZ00000000000000000002",
      "path": "/Users/dev/projects/prometheon",
      "label": "Main Repo",
      "is_primary_output": true,
      "access": "ReadWrite",
      "description": "Primary deliverable repository"
    },
    {
      "id": null,
      "path": "/Users/dev/design-refs",
      "label": "Design Refs",
      "is_primary_output": false,
      "access": "ReadOnly",
      "description": "Read-only brand and UI assets"
    }
  ]
}
```

- **Behavior:**
  - Omitted or `null` fields preserve existing persisted values.
  - When `linked_folders` is provided, it replaces all `project_linked_folders` rows transactionally:
    - Enforces at most one folder with `is_primary_output: true` (`422` `multiple_primary_folders`) and requires primary folders to use `access: "ReadWrite"` (`422` `primary_must_be_read_write`).
    - Canonicalizes and inspects every folder (`linked_folders.<idx>.path` -> `invalid_directory`). Any folder with `is_primary_output: true` or `access: "ReadWrite"` must be writable on disk (`422` `folder_not_writable`); non-primary `ReadOnly` folders are accepted even if read-only on disk.
    - Existing non-blank `id` values are retained; omitted/blank `id` values receive a new `fld_...` ULID.
    - If a primary folder is included, `project.root_path` is updated to its canonical path (still subject to `UNIQUE(root_path)` -> `409` `duplicate_root_path`).
  - When `linked_folders` is omitted, existing linked folders are live-probed before returning.
  - Preserves `created_at_utc_ms` and advances `updated_at_utc_ms`.
- **Status Codes:** `200 OK`, `404 Not Found`, `409 Conflict` (`duplicate_root_path`), `422 Unprocessable Entity`, `500`
- **Response Body:** `Project`

##### `DELETE /api/projects/{id}`

Removes a Project's metadata row from SQLite.

- **Path Parameters:** `id` (`ProjectId`)
- **Behavior:**
  - Cascades deletion inside SQLite (`ON DELETE CASCADE`) to `project_linked_folders`, `project_specs`, `project_spec_versions`, `project_flow_bindings`, and project-owned `agent_profiles` (`project_id = {id}`). Global Library agents (`project_id IS NULL`) are unaffected.
  - **Clean Repo Guarantee:** Never modifies or deletes user files on disk inside `root_path`.
- **Status Codes:** `204 No Content`, `404 Not Found`, `500`

---

#### Project Specifications

##### `GET /api/projects/{id}/specs`

Lists specifications belonging to Project `{id}`, ordered by `updated_at_utc_ms DESC, id ASC`.

- **Path Parameters:** `id` (`ProjectId`)
- **Query Parameters:**
  - `include_archived` (`boolean`, optional, default `false`): Excludes specs with `status: "Archived"` unless `true`.
- **Status Codes:** `200 OK`, `404 Not Found` (missing project), `500`
- **Response Body (`ProjectSpecSummary[]`):**

```json
[
  {
    "id": "spc_01JXYZ00000000000000000010",
    "project_id": "prj_01JXYZ00000000000000000001",
    "title": "Checkout Flow Spec",
    "status": "Draft",
    "current_version": 2,
    "updated_at_utc_ms": 1765594600000
  }
]
```

##### `POST /api/projects/{id}/specs`

Creates a new versioned Project Specification (`status: "Draft"`, `current_version: 1`) along with its immutable `v1` entry.

- **Path Parameters:** `id` (`ProjectId`)
- **Request Headers:** `Content-Type: application/json`
- **Request Body (`CreateProjectSpecRequest`):**

```json
{
  "title": "Checkout Flow Spec",
  "markdown_body": "# Checkout Flow\n\n## Goals\nSupport one-click checkout.\n",
  "author_label": "user"
}
```

- **Behavior:** Trims `title` (`422` `required` if empty). `author_label` is optional and defaults to `"user"` when omitted or blank.
- **Status Codes:** `201 Created`, `404 Not Found` (missing project), `422 Unprocessable Entity`, `500`
- **Response Body (`ProjectSpecDetail`):**

```json
{
  "spec": {
    "id": "spc_01JXYZ00000000000000000010",
    "project_id": "prj_01JXYZ00000000000000000001",
    "title": "Checkout Flow Spec",
    "status": "Draft",
    "current_version": 1,
    "updated_at_utc_ms": 1765594553000
  },
  "versions": [
    {
      "id": "spv_01JXYZ00000000000000000011",
      "spec_id": "spc_01JXYZ00000000000000000010",
      "version": 1,
      "markdown_body": "# Checkout Flow\n\n## Goals\nSupport one-click checkout.\n",
      "author_label": "user",
      "created_at_utc_ms": 1765594553000
    }
  ]
}
```

##### `GET /api/specs/{id}`

Returns a `ProjectSpecDetail` containing the spec summary and all append-only versions ordered by `version ASC`.

- **Path Parameters:** `id` (`SpecId`)
- **Status Codes:** `200 OK`, `404 Not Found`, `500`
- **Response Body:** `ProjectSpecDetail`

##### `PATCH /api/specs/{id}`

Updates spec metadata (`title`, `status`) and/or appends a new immutable markdown version.

- **Path Parameters:** `id` (`SpecId`)
- **Request Headers:** `Content-Type: application/json`
- **Request Body (`UpdateProjectSpecRequest` — all fields optional / nullable):**

```json
{
  "title": "Checkout Flow Spec (Revised)",
  "status": "InProgress",
  "markdown_body": "# Checkout Flow\n\n## Goals\nSupport one-click checkout and receipts.\n",
  "author_label": "user"
}
```

- **Behavior:**
  - `status` accepts `"Draft" | "InProgress" | "Done" | "Archived"`.
  - If `title` is present and trims to empty, returns `422` (`field: "title"`, `code: "required"`).
  - **Append-Only Versioning:** Whenever `markdown_body` is present, the daemon atomically increments `current_version` (`current_version + 1`) and appends a new `project_spec_versions` row (`spv_...`) without modifying prior versions. Updating only `title` or `status` leaves `current_version` and `versions` unchanged.
- **Status Codes:** `200 OK`, `404 Not Found`, `422 Unprocessable Entity`, `500`
- **Response Body:** `ProjectSpecDetail`

##### `POST /api/specs/{id}/copy-to-project`

Explicitly materializes a spec version's markdown into `{project.root_path}/docs/product-spec.md`.

- **Path Parameters:** `id` (`SpecId`)
- **Request Headers:** `Content-Type: application/json` *(optional — empty body is accepted)*
- **Request Body (`CopySpecToProjectRequest`, optional):**

```json
{
  "version": 2
}
```

- **Behavior:**
  - If the request body or `version` is omitted/`null`, selects `spec.current_version`. If the requested version does not exist, returns `404` with `fields: [{ "field": "version", "code": "version_not_found", ... }]`.
  - Atomically writes the markdown via `atomic_write_spec_to_project`: creates `{root_path}/docs/` if missing, writes to a sibling temporary file `.product-spec.<uuid>.tmp`, calls `sync_all()`, and atomically renames it to `{root_path}/docs/product-spec.md`.
- **Status Codes:** `200 OK`, `404 Not Found`, `422 Unprocessable Entity` (`folder_not_writable` on `PermissionDenied`), `500`
- **Response Body (`CopySpecToProjectResponse`):**

```json
{
  "written_path": "/Users/dev/projects/prometheon/docs/product-spec.md",
  "version": 2,
  "bytes_written": 68
}
```

---

#### Base Flows & Single-Agent Execution

##### `GET /api/flow-templates`

Returns the two immutable built-in Base Flow templates (`seeded_flow_templates()`).

- **Status Codes:** `200 OK`
- **Response Body (`FlowTemplate[]`):**

```json
[
  {
    "id": "flw_single_agent",
    "kind": "SingleAgent",
    "name": "Single Agent Flow",
    "summary": "Run one configured worker agent against a brief or spec and materialize deliverables directly into the project root folder.",
    "role_slots": [
      {
        "slot_key": "worker",
        "label": "Worker Agent",
        "description": "Executes one-shot tasks and writes code, markdown, or standalone assets into the project workspace.",
        "required_output": null,
        "required": true
      }
    ],
    "runnable_in_current_tier": true
  },
  {
    "id": "flw_software_team",
    "kind": "SoftwareTeam",
    "name": "Software Team Flow",
    "summary": "Four-role engineering team (Spec Writer, Planner, Developer, QA Reviewer loop) with strict output-contract handoffs.",
    "role_slots": [
      {
        "slot_key": "spec_writer",
        "label": "Spec Writer",
        "description": "Turns a raw brief into a structured technical specification document.",
        "required_output": "Text",
        "required": true
      },
      {
        "slot_key": "planner",
        "label": "Planner",
        "description": "Produces structured JSON task plans and acceptance criteria from the spec.",
        "required_output": "Data",
        "required": true
      },
      {
        "slot_key": "developer",
        "label": "Developer",
        "description": "Implements code changes in the project workspace and runs verification checks.",
        "required_output": "Code",
        "required": true
      },
      {
        "slot_key": "qa_reviewer",
        "label": "QA Reviewer",
        "description": "Audits the developer diff and emits an Approve/Reject verdict inside the review loop.",
        "required_output": "Verdict",
        "required": true
      }
    ],
    "runnable_in_current_tier": false
  }
]
```

##### `GET /api/projects/{id}/flows`

Returns both built-in Base Flow templates joined with Project `{id}`'s persisted `ProjectFlowBinding` rows and live preflight `slot_readiness`.

- **Path Parameters:** `id` (`ProjectId`)
- **Behavior:**
  - Evaluates bindings via `evaluate_flow_binding(..., strict_provider_installed = false)` against agents visible to Project `{id}` (Global Library + project-owned) and the cached `DetectedProvider` snapshot.
  - `ready_to_run` is `true` only when `template.runnable_in_current_tier == true` **and** every slot in `slot_readiness` has `valid == true`.
  - If an assigned agent's CLI was uninstalled after saving, `GET` still returns `200 OK` with that slot marked `valid: false` and `provider_not_installed` in `slot_readiness[].issues` (enabling the amber `"CLI Missing"` warning in the UI).
- **Status Codes:** `200 OK`, `404 Not Found` (missing project), `500`
- **Response Body (`ProjectFlowView[]`):**

```json
[
  {
    "template": {
      "id": "flw_single_agent",
      "kind": "SingleAgent",
      "name": "Single Agent Flow",
      "summary": "Run one configured worker agent against a brief or spec and materialize deliverables directly into the project root folder.",
      "role_slots": [
        {
          "slot_key": "worker",
          "label": "Worker Agent",
          "description": "Executes one-shot tasks and writes code, markdown, or standalone assets into the project workspace.",
          "required_output": null,
          "required": true
        }
      ],
      "runnable_in_current_tier": true
    },
    "binding": {
      "project_id": "prj_01JXYZ00000000000000000001",
      "flow_template_id": "flw_single_agent",
      "slot_assignments": {
        "worker": "agt_01JXYZ00000000000000000020"
      },
      "updated_at_utc_ms": 1765594700000
    },
    "ready_to_run": true,
    "slot_readiness": [
      {
        "slot_key": "worker",
        "agent_id": "agt_01JXYZ00000000000000000020",
        "valid": true,
        "issues": []
      }
    ]
  }
]
```

##### `PUT /api/projects/{id}/flows/{flow_id}`

Validates and persists role-slot assignments for Project `{id}` on Base Flow `{flow_id}`.

- **Path Parameters:**
  - `id` (`ProjectId`)
  - `flow_id` (`FlowTemplateId`: `"flw_single_agent"` or `"flw_software_team"`)
- **Request Headers:** `Content-Type: application/json`
- **Request Body (`UpdateFlowBindingRequest`):**

```json
{
  "slot_assignments": {
    "spec_writer": "agt_01JXYZ00000000000000000021",
    "planner": "agt_01JXYZ00000000000000000022",
    "developer": "agt_01JXYZ00000000000000000023",
    "qa_reviewer": "agt_01JXYZ00000000000000000024"
  }
}
```

- **Behavior:**
  - Runs `evaluate_flow_binding(..., strict_provider_installed = true)`:
    - Rejects unknown slot keys (`unknown_slot`), non-existent or out-of-scope agent IDs (`agent_not_found`), mismatched `output_contract.kind()` vs `required_output` (`incompatible_output_contract`), uninstalled CLI providers (`provider_not_installed`), and `CustomProgram` runtimes (`unsupported_runtime_kind`) with `422`.
    - Partial bindings (omitting one or more slots) are allowed to save; omitted required slots report `valid: false` with `unassigned_slot` in `slot_readiness` and set `ready_to_run: false`.
  - Upserts `project_flow_bindings` and returns the updated `ProjectFlowView`.
- **Status Codes:** `200 OK`, `404 Not Found` (missing project or unknown `flow_id`), `422 Unprocessable Entity`, `500`
- **Response Body:** `ProjectFlowView`

##### `POST /api/projects/{id}/flows/{flow_id}/runs`

Launches an asynchronous execution of Project `{id}`'s Base Flow `{flow_id}` using the SPEC-001 execution engine.

- **Path Parameters:**
  - `id` (`ProjectId`)
  - `flow_id` (`FlowTemplateId`: `"flw_single_agent"` is runnable in SPEC-002; `"flw_software_team"` returns `422` `flow_not_runnable`)
- **Request Headers:** `Content-Type: application/json`
- **Request Body (`RunSingleAgentFlowRequest`):**

```json
{
  "brief": "Implement the health check endpoint and unit tests.",
  "spec_id": "spc_01JXYZ00000000000000000010"
}
```

- **Behavior:**
  1. **Tier Guard:** `flw_software_team` immediately returns `422` (`field: "flow_id"`, `code: "flow_not_runnable"`). Any other unknown `flow_id` returns `404`.
  2. **Brief & Spec Resolution:**
     - Requires a non-empty `brief` or a non-empty active `spec_id` belonging to Project `{id}` (`422` `required`, `spec_wrong_project`, `archived_spec`; `404` if `spec_id` does not exist).
     - When both `brief` and the spec's `current_version` markdown are non-empty, composes:
       `"{brief}\n\n## Specification: {title} (v{current_version})\n\n{spec_markdown}"`.
  3. **Binding & Provider Preflight:** Verifies `Single Agent Flow` has a valid assigned `worker` agent (`ready_to_run == true`), uses `runtime_kind: "cli_harness"`, and has an installed CLI binary on the host.
  4. **Deterministic 3-Layer System Prompt (`compose_system_prompt`) & Main Prompt Rendering (`render_agent_main_prompt`):**
     - System prompt parts joined by `\n\n` in exact order:
       1. `AgentSystem` — `agent.runtime.system_prompt.trim()` (if non-empty)
       2. `ProjectInstruction` — `project.core_instruction.trim()` (omitted when `is_effectively_empty_instruction` is true, i.e., only whitespace and the 3 default headings)
       3. `ProjectFolders` — always-included Markdown summary of `root_path`, `asset_output_subdir`, and `linked_folders` (`label`, `path`, `access`, `is_primary_output`, `git_branch`, `description`)
     - `main_prompt` expands `{{brief}}`, `{{requirement}}`, `{{project.name}}`, `{{project.root_path}}`, `{{iteration}}` (`"1"`), and `{{max_iterations}}` (`"1"`) in a single non-recursive pass (falling back to the effective brief when `main_prompt` renders empty).
  5. **Credential-Free CLI Invocation & Deliverable Workdir:**
     - Builds provider-specific arguments via `build_cli_invocation_args` (never passing API keys or tokens) and compiles a 2-node SPEC-001 `FlowGraph` (`flow_id = "flw_single_agent_{project_id}"`, `input_brief -> worker`).
     - Targets `project.root_path` for `Code | Text | Data | Verdict` contracts, or `{root_path}/{asset_output_subdir}` (created on demand if `asset_output_subdir != "."`) for `OutputKind::Asset`, verifying the directory is writable (`422` `invalid_directory` / `folder_not_writable`).
     - Starts the run via `RunManager::start_run_with_workdir`: the CLI executes with `workdir` set to the project deliverable directory while `scratch_dir`, `log_file`, SQLite state, and CAS blobs remain isolated inside `{FLOW_DATA_DIR}`.
     - Clients monitor and control the returned `run_id` through SPEC-001 endpoints (`GET /api/runs/{run_id}/ws`, `GET /api/runs/{run_id}`, `POST /api/runs/{run_id}/cancel`).
- **Status Codes:** `202 Accepted`, `404 Not Found`, `422 Unprocessable Entity`, `500`
- **Response Body (`StartRunResponse`):**

```json
{
  "run_id": "550e8400-e29b-41d4-a716-446655440000",
  "flow_id": "flw_single_agent_prj_01JXYZ00000000000000000001",
  "status": "Queued"
}
```

---

#### Agent Profiles

##### `GET /api/agents`

Lists saved `AgentProfile` records ordered by `name_lower ASC, id ASC`.

- **Query Parameters:**
  - `project_id` (`ProjectId`, optional; blank/whitespace treated as omitted):
    - When omitted: returns **Global Library** agents (`project_id IS NULL`).
    - When provided: returns **Global Library** agents (`project_id IS NULL`) **plus** project-scoped agents owned by `project_id`.
- **Status Codes:** `200 OK`, `500`
- **Response Body:** `AgentProfile[]` (see `AgentProfile` schema below).

##### `POST /api/agents`

Validates and creates a new Global Library (`project_id: null`) or project-scoped (`project_id: "prj_..."`) `AgentProfile`.

- **Request Headers:** `Content-Type: application/json`
- **Request Body (`CreateAgentProfileRequest`):**

```json
{
  "project_id": null,
  "name": "Rust Engineer",
  "role": "Backend Developer",
  "avatar_cas_hash": null,
  "runtime": {
    "runtime_kind": "cli_harness",
    "provider": "ClaudeCode",
    "model": "claude-sonnet-4-6",
    "effort": "High",
    "system_prompt": "Follow strict typing and zero-unwrap rules.",
    "main_prompt": "Project {{project.name}} ({{project.root_path}}): {{brief}}",
    "tools": {
      "read": true,
      "edit": true,
      "shell": true,
      "web": false,
      "library_item_ids": []
    }
  },
  "output_contract": {
    "kind": "code",
    "check_command": "cargo test --workspace"
  },
  "budgets": {
    "timeout_secs": 300,
    "max_turns": 12,
    "max_consults": 0
  }
}
```

- **Validation Rules (`validate_agent_profile_fields` + SQLite constraints):**
  - If `project_id` is non-null, verifies the referenced Project exists (`404` otherwise).
  - Trims `name`, `role`, and `runtime.model`; requires non-empty `name`, `role`, and `runtime.model` (`422` `required`).
  - Rejects `"runtime_kind": "custom_program"` (`422` `unsupported_runtime_kind`).
  - Requires `runtime.provider` to be currently installed on host `PATH` (`422` `provider_not_installed`).
  - If `runtime.model` matches a `CatalogModel` for `runtime.provider`, validates `runtime.effort` against `supported_efforts` (`422` `unsupported_effort` when non-null on an empty `supported_efforts` list or absent from the list). Custom free-text models outside the static catalog accept any `Option<EffortLevel>`.
  - For `output_contract.kind == "text"`, every entry in `expected_files` must be a safe relative path (`422` `invalid_relative_path`). For `output_contract.kind == "asset"`, every entry in `accepted_mimes` must be non-blank (`422` `invalid_mime`).
  - `budgets.timeout_secs` (`NonZeroU32`) and optional `budgets.max_turns` (`Option<NonZeroU32>`) must be `>= 1`; `budgets.max_consults` is `Option<u32>`.
  - Enforces case-insensitive name uniqueness within scope (`idx_agents_global_name` / `idx_agents_project_name` -> `409` `duplicate_name`).
- **Status Codes:** `201 Created`, `404 Not Found` (missing `project_id`), `409 Conflict` (`duplicate_name`), `422 Unprocessable Entity`, `500`
- **Response Body (`AgentProfile`):**

```json
{
  "id": "agt_01JXYZ00000000000000000020",
  "project_id": null,
  "name": "Rust Engineer",
  "role": "Backend Developer",
  "avatar_cas_hash": null,
  "runtime": {
    "runtime_kind": "cli_harness",
    "provider": "ClaudeCode",
    "model": "claude-sonnet-4-6",
    "effort": "High",
    "system_prompt": "Follow strict typing and zero-unwrap rules.",
    "main_prompt": "Project {{project.name}} ({{project.root_path}}): {{brief}}",
    "tools": {
      "read": true,
      "edit": true,
      "shell": true,
      "web": false,
      "library_item_ids": []
    }
  },
  "output_contract": {
    "kind": "code",
    "check_command": "cargo test --workspace"
  },
  "budgets": {
    "timeout_secs": 300,
    "max_turns": 12,
    "max_consults": 0
  },
  "created_at_utc_ms": 1765594553000,
  "updated_at_utc_ms": 1765594553000
}
```

##### `OutputContract` & `AgentRuntimeConfig` Wire Shapes

| Type | Variant | Wire JSON Shape |
| --- | --- | --- |
| `OutputContract` | `Text` | `{"kind": "text", "expected_files": ["docs/spec.md"]}` |
| `OutputContract` | `Code` | `{"kind": "code", "check_command": "cargo test"}` *(nullable `check_command`)* |
| `OutputContract` | `Data` | `{"kind": "data", "json_schema": {"type": "object"}}` *(nullable `json_schema`)* |
| `OutputContract` | `Verdict` | `{"kind": "verdict"}` |
| `OutputContract` | `Asset` | `{"kind": "asset", "accepted_mimes": ["image/png", "model/gltf-binary"]}` |
| `AgentRuntimeConfig` | `CliHarness` | `{"runtime_kind": "cli_harness", "provider": "ClaudeCode", "model": "...", "effort": "High", "system_prompt": "...", "main_prompt": "...", "tools": {...}}` |
| `AgentRuntimeConfig` | `CustomProgram` *(SPEC-003+ reserved)* | `{"runtime_kind": "custom_program", "source_path": "...", "approved_hash": null, "recognized_framework": null, "enabled": false}` |

##### `GET /api/agents/{id}`

Retrieves a single `AgentProfile` by `AgentId`.

- **Path Parameters:** `id` (`AgentId`)
- **Status Codes:** `200 OK`, `404 Not Found`, `500`
- **Response Body:** `AgentProfile`

##### `PUT /api/agents/{id}`

Replaces the mutable fields of an existing `AgentProfile` while preserving its `id`, `project_id` scope, and `created_at_utc_ms`.

- **Path Parameters:** `id` (`AgentId`)
- **Request Headers:** `Content-Type: application/json`
- **Request Body (`UpdateAgentProfileRequest`):** Same shape as `CreateAgentProfileRequest` **without** `project_id` (`name`, `role`, `avatar_cas_hash`, `runtime`, `output_contract`, `budgets`).
- **Behavior:** Runs the same `validate_agent_profile_fields` checks and scope-local case-insensitive uniqueness check (`409` `duplicate_name`) as `POST /api/agents`.
- **Status Codes:** `200 OK`, `404 Not Found`, `409 Conflict` (`duplicate_name`), `422 Unprocessable Entity`, `500`
- **Response Body:** `AgentProfile`

##### `DELETE /api/agents/{id}`

Deletes an `AgentProfile` if it is not referenced by any project flow binding.

- **Path Parameters:** `id` (`AgentId`)
- **Behavior:**
  - Queries `project_flow_bindings` via `find_agent_flow_usages(&agent_id)`. If any slot in any project references `{id}`, rejects deletion with `409 Conflict` (`fields: [{ "field": "id", "code": "agent_in_use", "message": "..." }]`), listing each `project_name (flow_template_id / slot_key)`.
  - Otherwise removes the row from `agent_profiles`.
- **Status Codes:** `204 No Content`, `404 Not Found`, `409 Conflict` (`agent_in_use`), `500`

---

#### Prompt Parts by Source (EPC-021 FTR-SEEN)

Each run stores one row per prompt part in its workspace's `store.db` (`prompt_parts`, step 64): its source category (`flow`, `agent`, `project`, `pinned_file`, `library_skill`, `plugin_skill`, `plugin_context`, `handoff`, `card`, `runtime_context`), the item it came from (the plugin for the two plugin sources), its tokens and whether they were `counted` by the tokenizer the model's harness definition names (`models[].tokenizer`) or `estimated` (characters / 4). Labels and the model are masked before they are stored; part texts stay in the invocation row and are never copied here. The flow step's part is the template's own words as the CLI got them; the text handed into its slots (an input's value, the run's brief) is a `handoff` part of its own (origin `HandedInput`). For a CLI without a system prompt the library and plugin skill text put in front of the task is counted once, as its skill parts. The count covers what Prometheon wrote into the prompt, not what the CLI adds on its own.

| Method | Path | Response |
|---|---|---|
| `GET` | `/api/invocations/{id}/prompt-parts` | `InvocationPromptPartsResponse`: the parts in prompt order, the shares by source (largest first, percent of all tokens, 0 when there are none) and the tokenizer that counted. The parts are kept when the invocation starts, so a live one answers them. A run from before the counts, or a live one whose parts were not kept, answers `recorded: false`; an unknown id is `404`. |
| `GET` | `/api/runs/{id}/prompt-parts?node_id=` | One `InvocationPromptPartsResponse` per counted invocation of the run, in the order they ran, optionally for one node. A run no store knows is `404`. |
| `GET` | `/api/prompt-parts/summary?agent_id=&session_id=&project_id=&days=` | `PromptSourceBreakdownResponse`: the shares over every counted run the filters keep, demo runs left out; `project_id` reads only that project's store, `days` the last N days. Each store sums its own rows. Without `agent_id` or `session_id` the summary covers the last 30 days unless `days` is given, and never more than 366. |

### 2.4 Typed Frontend API Clients

Both frontend clients are exported from `@prometheon/domain` (`packages/domain/src/index.ts`), perform strict runtime parsing of every JSON payload and WebSocket frame with **zero `any`** and **zero unsafe `as` casts**, and normalize trailing slashes on `baseUrl`.

#### `FlowApiClient` & `FlowApiError` (`packages/domain/src/apiClient.ts`)

`createFlowApiClient(baseUrl: string)` implements all SPEC-001 REST and WebSocket routes:

- **Methods:** `listFlows`, `getFlow`, `saveFlow`, `startRun`, `getRun`, `cancelRun`, `assetUrl`, `fetchAssetText`, `connectRunEvents`.
- **Error Type (`FlowApiError`):** Typed `Error` subclass exposing `readonly status: number`, `readonly code: string`, `message`, and `readonly validationErrors: readonly ValidationError[]` parsed from `ApiErrorResponse`.

#### `Spec002ApiClient` & `Spec002ApiError` (`packages/domain/src/spec002ApiClient.ts`)

`createSpec002ApiClient(baseUrl: string)` implements all 20 SPEC-002 REST routes with runtime parsers for internally tagged `AgentRuntimeConfig` (`runtime_kind`) and `OutputContract` (`kind`) unions:

| Method | HTTP Route | Return Type |
| --- | --- | --- |
| `getProviders(refresh?)` | `GET /api/providers` (`?refresh=true`) | `Promise<DetectedProvider[]>` |
| `listProjects()` | `GET /api/projects` | `Promise<Project[]>` |
| `createProject(req)` | `POST /api/projects` | `Promise<Project>` |
| `getProject(id)` | `GET /api/projects/{id}` | `Promise<Project>` |
| `updateProject(id, req)` | `PATCH /api/projects/{id}` | `Promise<Project>` |
| `deleteProject(id)` | `DELETE /api/projects/{id}` | `Promise<void>` |
| `listProjectSpecs(projectId, includeArchived?)` | `GET /api/projects/{id}/specs` (`?include_archived=true`) | `Promise<ProjectSpecSummary[]>` |
| `createProjectSpec(projectId, req)` | `POST /api/projects/{id}/specs` | `Promise<ProjectSpecDetail>` |
| `getSpec(specId)` | `GET /api/specs/{id}` | `Promise<ProjectSpecDetail>` |
| `updateSpec(specId, req)` | `PATCH /api/specs/{id}` | `Promise<ProjectSpecDetail>` |
| `copySpecToProject(specId, req?)` | `POST /api/specs/{id}/copy-to-project` | `Promise<CopySpecToProjectResponse>` |
| `listFlowTemplates()` | `GET /api/flow-templates` | `Promise<FlowTemplate[]>` |
| `listProjectFlows(projectId)` | `GET /api/projects/{id}/flows` | `Promise<ProjectFlowView[]>` |
| `updateProjectFlowBinding(projectId, flowId, req)` | `PUT /api/projects/{id}/flows/{flow_id}` | `Promise<ProjectFlowView>` |
| `runSingleAgentFlow(projectId, req)` | `POST /api/projects/{id}/flows/flw_single_agent/runs` | `Promise<StartRunResponse>` |
| `listAgents(projectId?)` | `GET /api/agents` (`?project_id=...`) | `Promise<AgentProfile[]>` |
| `createAgent(req)` | `POST /api/agents` | `Promise<AgentProfile>` |
| `getAgent(id)` | `GET /api/agents/{id}` | `Promise<AgentProfile>` |
| `updateAgent(id, req)` | `PUT /api/agents/{id}` | `Promise<AgentProfile>` |
| `deleteAgent(id)` | `DELETE /api/agents/{id}` | `Promise<void>` |

- **Error Type (`Spec002ApiError`):** Typed `Error` subclass exposing `readonly status: number`, `readonly detail: string` (also set as `Error.message`), and `readonly fields: readonly FieldValidationError[]` parsed from `ApiErrorEnvelope` (falling back to raw response text or `HTTP <status>` when non-JSON, or when response JSON validation fails).

---

## 3. WebSocket Event Streaming Protocol

Source: `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/run_manager.rs`, `crates/flow-harnesses/src/coalescer.rs`

### 3.1 Connection Endpoints

- **Primary:** `GET /api/runs/{id}/ws` (`ws://127.0.0.1:<port>/api/runs/{id}/ws`)
- **Compatibility Alias:** `GET /api/runs/{id}/events` (identical handler)

Both SPEC-001 runs (`POST /api/flows/{id}/runs`) and SPEC-002 `Single Agent Flow` runs (`POST /api/projects/{id}/flows/flw_single_agent/runs`) stream identically over these endpoints. If `{id}` does not exist in memory or SQLite, the server rejects the request with HTTP `404 Not Found` (`ApiErrorResponse`) prior to WebSocket upgrade.

Every server-to-client message is a UTF-8 WebSocket **Text** frame containing a single JSON-encoded `RunEvent`. Client-to-server text/binary frames are ignored; client `Close` frames terminate the server loop cleanly.

### 3.2 Replay, Catch-Up & Coalescing Semantics

1. **In-Memory Sequenced Replay + Live Broadcast (`RunSubscription::Live`):**
   - Each active run maintains an in-memory `Vec<SequencedRunEvent>` (monotonic `seq` starting at `1`) and a `tokio::sync::broadcast` channel with capacity `2048`.
   - Up to `64` (`MAX_RETAINED_COMPLETED_RUNS`) completed runs retain their full in-memory sequenced event history so late-connecting clients still receive the exact live event sequence (including coalesced `NodeLogChunk` frames and `rolled_back_to_ref` metadata).
   - On WebSocket connect, the handler first subscribes to the broadcast channel, then replays the cloned `history` snapshot while tracking `last_sent_seq`. When switching to live `broadcast_rx.recv()`, any frame with `seq <= last_sent_seq` is skipped—guaranteeing **zero gaps and zero duplicates**.
   - If a slow consumer triggers `RecvError::Lagged`, the server automatically replays missed frames with `seq > last_sent_seq` from `history`.
2. **Post-Restart / Evicted SQLite Fallback (`RunSubscription::Historical`):**
   - If the run is no longer in `RunManager`'s in-memory registry (e.g., after daemon restart or eviction beyond 64 completed runs), `subscribe_run` loads `RunDetailsResponse` from SQLite and calls `synthesize_replay_events(&details)`:
     1. `RunStateChanged` (`status: "Running"`, `timestamp_unix_ms: started_at_ms`)
     2. For each persisted node snapshot (sorted by `node_id ASC`):
        - `NodeTelemetry` (if `token_usage.total() > 0` or `quota_status != Healthy`)
        - `NodeOutputProduced` (one event per entry in `outputs`)
        - `LoopBreakTriggered` (if `break_reason` is non-null; `rolled_back_to_ref` is `null` in synthesized SQLite replay)
        - `NodeLogSealed` (if `log_asset` is non-null)
        - `NodeStateChanged` (final persisted status & iteration)
     3. Terminal `RunStateChanged` (`Succeeded`, `Failed`, or `Cancelled`, if terminal)
   - Raw streaming `NodeLogChunk` frames are not stored in SQLite; historical clients fetch full logs from `GET /api/assets/{log_asset.hash}`.
3. **30 Hz (`33 ms`) Log Coalescing (`LogCoalesceBuffer`):**
   - `DaemonEventSink` intercepts `RunEvent::NodeLogChunk` events and merges consecutive text slices per `(node_id, stream)` in FIFO discovery order (ignoring empty chunks and advancing `timestamp_unix_ms` to the latest chunk).
   - A background ticker flushes buffered chunks every `LOG_COALESCE_INTERVAL_MS = 33 ms` (~30 Hz ceiling).
   - Whenever any **non-log** `RunEvent` arrives (`flush_and_publish`), or when the run finishes, all buffered log chunks are flushed immediately beforehand—preserving causal ordering and guaranteeing zero dropped bytes.
4. **Automatic Close:**
   - The server sends a WebSocket `Close` frame immediately after delivering a terminal `RunStateChanged` (`Succeeded`, `Failed`, or `Cancelled`), after completing a `Historical` replay, or when the broadcast sender closes.

### 3.3 `RunEvent` Variants Reference

All 7 variants defined in `crates/flow-contracts/src/lib.rs`:

| Variant | Persisted to SQLite | Coalesced | Description |
| --- | --- | --- | --- |
| `RunStateChanged` | `runs.status`, `finished_at_ms`, `error` | No (flushes logs) | Run lifecycle transition (`Queued` -> `Running` -> `Succeeded` / `Failed` / `Cancelled`). |
| `NodeStateChanged` | `node_runs.status`, `iteration`, `error` | No (flushes logs) | Per-node lifecycle transition (`Pending`, `Running`, `Succeeded`, `Skipped`, `Failed`, `Cancelled`, `RolledBack`). |
| `NodeTelemetry` | `node_runs.input_tokens`/`output_tokens`/`quota_json`, `runs.input_tokens`/`output_tokens` | No (flushes logs) | Incremental node token usage, cumulative run tokens, and updated `QuotaStatus`. |
| `NodeLogChunk` | No (full raw log sealed via `NodeLogSealed`) | Yes (33 ms / 30 Hz per `(node_id, stream)`) | Coalesced stdout, stderr, or system log text slice. |
| `NodeOutputProduced` | `node_runs.outputs_json` | No (flushes logs) | Typed `FlowValue` emitted on a node's output port. |
| `LoopBreakTriggered` | `node_runs.break_reason_json`, `iteration` | No (flushes logs) | Deterministic loop termination with `BreakReason` and optional Git rollback ref. |
| `NodeLogSealed` | `node_runs.log_asset_json` | No (flushes logs) | Immutable CAS `AssetHandle` for the node's sealed raw log file. |

#### JSON Wire Examples for All 7 Variants

**1. `RunStateChanged`**
```json
{
  "RunStateChanged": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "status": "Running",
    "timestamp_unix_ms": 1765594553120,
    "error": null
  }
}
```

**2. `NodeStateChanged`**
```json
{
  "NodeStateChanged": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "node_id": "harness-loop-body",
    "status": "Running",
    "iteration": 1,
    "timestamp_unix_ms": 1765594553150,
    "error": null
  }
}
```

**3. `NodeTelemetry`**
```json
{
  "NodeTelemetry": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "node_id": "harness-loop-body",
    "iteration": 1,
    "token_usage": {
      "input_tokens": 80,
      "output_tokens": 35
    },
    "run_tokens": {
      "input_tokens": 80,
      "output_tokens": 35
    },
    "quota_status": "Healthy"
  }
}
```
Other `quota_status` shapes:
- `{"Warning": {"message": "Approaching subscription quota"}}`
- `{"Exhausted": {"provider": "fake-cli", "reset_unix_ms": 1799999999000}}`

**4. `NodeLogChunk`**
```json
{
  "NodeLogChunk": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "node_id": "harness-loop-body",
    "stream": "Stdout",
    "text": "[fake-harness] prompt: Iterate until tests pass.\n",
    "timestamp_unix_ms": 1765594553185
  }
}
```
(`stream` is `"Stdout" | "Stderr" | "System"`.)

**5. `NodeOutputProduced`**
```json
{
  "NodeOutputProduced": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "node_id": "harness-loop-body",
    "port_id": "result",
    "value": {
      "Json": {
        "tests_passed": true,
        "iteration": 2
      }
    }
  }
}
```

**6. `LoopBreakTriggered`**
```json
{
  "LoopBreakTriggered": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "node_id": "loop-controller",
    "iteration": 3,
    "reason": {
      "QuotaTriggered": {
        "status": {
          "Exhausted": {
            "provider": "fake-cli",
            "reset_unix_ms": 1799999999000
          }
        }
      }
    },
    "rolled_back_to_ref": "refs/flows/550e8400-e29b-41d4-a716-446655440000/harness-loop-body/iter_2"
  }
}
```

`BreakReason` evaluation priority (`crates/flow-engine/src/loop_eval.rs` `evaluate_loop_break`):
1. `{"DataConditionMet": {"predicate_index": <usize>}}` — first matching entry in `policy.until_data`
2. `{"QuotaTriggered": {"status": <QuotaStatus>}}` — always on `Exhausted`; on `Warning` only when `policy.break_on_quota_warning == true`
3. `"MaxIterationsReached"` — `ctx.iteration >= policy.max_iterations`
4. `"TimeoutReached"` — `ctx.elapsed_ms >= policy.max_duration_ms`
5. `"LoopTokenBudgetReached"` — `ctx.loop_tokens.total() >= policy.max_loop_tokens`
6. `"RunTokenBudgetReached"` — `ctx.run_tokens.total() >= policy.max_run_tokens`

**7. `NodeLogSealed`**
```json
{
  "NodeLogSealed": {
    "run_id": "550e8400-e29b-41d4-a716-446655440000",
    "node_id": "harness-loop-body",
    "log_asset": {
      "hash": "d4e5f6a7b8c90123456789abcdef0123456789abcdef0123456789abcdef0123",
      "kind": "Log",
      "mime": "text/plain",
      "size_bytes": 512,
      "filename": "harness-loop-body.log",
      "producer_node": "harness-loop-body"
    }
  }
}
```

---

## 4. Canonical Port Reference & Compatibility Rules

Source: `crates/flow-contracts/src/lib.rs` (`ports::*`, `default_ports_for_kind`), `packages/contracts/src/plugins.ts` (`CANONICAL_PORTS`, `createDefaultPortsForKind`), `crates/flow-engine/src/validator.rs`

### 4.1 Canonical Ports by Node Kind

#### `Input` Node

| Direction | Rust Constant | TS Constant | Port ID | Label | `data_type` | `required` | `is_loop_feedback` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Output | `ports::INPUT_OUT` | `CANONICAL_PORTS.INPUT_OUT` | `out` | `Output` | Derived from `Input.value` (`Text` / `Json` / `Asset` / `Workspace`; `Any` if `Skip`) | `false` | `false` |

#### `Harness` Node

| Direction | Rust Constant | TS Constant | Port ID | Label | `data_type` | `required` | `is_loop_feedback` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Input | `ports::HARNESS_IN_WORKSPACE` | `CANONICAL_PORTS.HARNESS_IN_WORKSPACE` | `workspace` | `Workspace` | `Workspace` | `false` | `false` |
| Input | `ports::HARNESS_IN_PROMPT` | `CANONICAL_PORTS.HARNESS_IN_PROMPT` | `prompt` | `Prompt` | `Text` | `false` | `false` |
| Input | `ports::HARNESS_IN_ASSET` | `CANONICAL_PORTS.HARNESS_IN_ASSET` | `asset` | `Asset` | `Asset` | `false` | `false` |
| Input | `ports::HARNESS_IN_FEEDBACK` | `CANONICAL_PORTS.HARNESS_IN_FEEDBACK` | `feedback` | `Feedback` | `Any` | `false` | `false` |
| Output | `ports::HARNESS_OUT_WORKSPACE` | `CANONICAL_PORTS.HARNESS_OUT_WORKSPACE` | `workspace` | `Workspace` | `Workspace` | `false` | `false` |
| Output | `ports::HARNESS_OUT_RESULT` | `CANONICAL_PORTS.HARNESS_OUT_RESULT` | `result` | `Result JSON` | `Json` | `false` | `false` |
| Output | `ports::HARNESS_OUT_TEXT` | `CANONICAL_PORTS.HARNESS_OUT_TEXT` | `text` | `Stdout Text` | `Text` | `false` | `false` |
| Output | `ports::HARNESS_OUT_ASSET` | `CANONICAL_PORTS.HARNESS_OUT_ASSET` | `asset` | `Output Asset` | `Asset` | `false` | `false` |

> **Harness Runtime Inputs & Environment:**
> - Any `FlowValue::Asset` input is Copy-on-Write materialized (`reflink-copy`) into `{workdir}/.flow-inputs/{port_id}/{filename}` prior to spawning the CLI.
> - `prompt_template` and `args_template` expand `{{var}}` placeholders in a single pass using `{{prompt}}`, `{{iteration}}`, `{{workdir}}`, `{{node_id}}`, `{{run_id}}`, and any `FlowValue::Text` input keyed by its `port_id`.
> - `HeadlessHarnessAdapter` inherits the local OS user environment (`PATH`, `HOME`/`USERPROFILE`, `SSH_AUTH_SOCK`, etc.) and injects `TMPDIR`, `TEMP`, `TMP` (all set to the node's isolated scratch directory), `FLOW_RUN_ID`, `FLOW_NODE_ID`, and `FLOW_ITERATION`.

#### `LoopController` Node

| Direction | Rust Constant | TS Constant | Port ID | Label | `data_type` | `required` | `is_loop_feedback` |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Input | `ports::LOOP_IN` | `CANONICAL_PORTS.LOOP_IN` | `in` | `Entry` | `Any` | `false` | `false` |
| Input | `ports::LOOP_FEEDBACK` | `CANONICAL_PORTS.LOOP_FEEDBACK` | `feedback` | `Loop Feedback` | `Any` | `false` | **`true`** |
| Output | `ports::LOOP_CONTINUE` | `CANONICAL_PORTS.LOOP_CONTINUE` | `continue` | `Continue` | `Any` | `false` | `false` |
| Output | `ports::LOOP_EXIT` | `CANONICAL_PORTS.LOOP_EXIT` | `exit` | `Exit` | `Any` | `false` | `false` |
| Output | `ports::LOOP_BREAK_REASON` | `CANONICAL_PORTS.LOOP_BREAK_REASON` | `break_reason` | `Break Reason` | `Json` | `false` | `false` |

### 4.2 Port Type Compatibility Matrix

Rule (`PortDataType::is_compatible_with` in Rust & `isPortCompatible` in TypeScript):

```text
compatible(source, target)  <=>  (source == target) || (target == Any)
```

| Source Output \ Target Input | `Text` | `Json` | `Asset` | `Workspace` | `Any` |
| --- | :---: | :---: | :---: | :---: | :---: |
| **`Text`** | Yes | No | No | No | Yes |
| **`Json`** | No | Yes | No | No | Yes |
| **`Asset`** | No | No | Yes | No | Yes |
| **`Workspace`** | No | No | No | Yes | Yes |
| **`Any`** | **No** | **No** | **No** | **No** | Yes |

Notice that `Any` is a wildcard **sink** (target), never a wildcard source: connecting an `Any` output (such as `LoopController.continue`) directly to a strongly-typed `Workspace` or `Text` input is rejected. Connect `LoopController.continue` to a `Harness` node's `feedback` (`Any`) input, and wire the `Workspace` directly from the `Input` node (or upstream `Harness.workspace`).

### 4.3 Edge & Cycle Structural Rules

Validated identically in both `flow_engine::validate_flow` (Rust) and `validateFlowGraph` (`packages/domain/src/validation.ts`):

1. All `node.id` and `edge.id` values must be unique.
2. Every edge must reference existing nodes and matching port IDs (`outputs` for `source_port`, `inputs` for `target_port`) with compatible types.
3. `EdgeKind::LoopBack` edges **must** target a `NodeKind::LoopController` node on an input port with `is_loop_feedback: true` (canonically `feedback`).
4. When `EdgeKind::LoopBack` edges are removed, the remaining `EdgeKind::Forward` subgraph must be a DAG (zero strongly connected components of size `> 1` and zero self-loops).

---

## 5. SQLite WAL Schema & `{FLOW_DATA_DIR}` Layout

Source: `crates/flow-daemon/src/db.rs`, `crates/flow-daemon/migrations/0002_projects_agents.sql`, `crates/flow-daemon/src/projects_db.rs`, `crates/flow-daemon/src/folder_probe.rs`, `crates/flow-git-cas/src/leases.rs`, `crates/flow-git-cas/src/cas.rs`, `crates/flow-git-cas/src/worktree.rs`, `crates/flow-engine/src/coordinator.rs`

### 5.1 SQLite Connection Configuration

Database path: `{FLOW_DATA_DIR}/state.db`

| Setting | Value |
| --- | --- |
| `PRAGMA journal_mode` | `WAL` |
| `PRAGMA synchronous` | `NORMAL` |
| `PRAGMA foreign_keys` | `ON` |
| `busy_timeout` | `5000 ms` (5 s) |
| Connection pool `max_connections` | `8` |

### 5.2 Database Tables (11 Tables: 5 SPEC-001 + 6 SPEC-002)

On startup, `DaemonDb::connect` runs idempotent `CREATE TABLE IF NOT EXISTS` statements for the 5 SPEC-001 core tables (`flows`, `runs`, `node_runs`, `assets`, `worktree_leases`) and then executes `crates/flow-daemon/migrations/0002_projects_agents.sql` via `sqlx::raw_sql` to create the 6 SPEC-002 tables and their indexes. Foreign-key cascades (`ON DELETE CASCADE`) are enforced at runtime via `PRAGMA foreign_keys = ON`.

#### SPEC-001 Core Tables

##### 1. `flows`

Persists validated flow definitions and summary metadata.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | `FlowId` |
| `name` | `TEXT` | `NOT NULL` | Display name |
| `description` | `TEXT` | `NOT NULL` | Description text |
| `graph_json` | `TEXT` | `NOT NULL` | Full JSON-serialized `FlowGraph` |
| `node_count` | `INTEGER` | `NOT NULL` | Count of `graph.nodes` |
| `edge_count` | `INTEGER` | `NOT NULL` | Count of `graph.edges` |
| `updated_at_ms` | `INTEGER` | `NOT NULL` | Unix epoch milliseconds |

##### 2. `runs`

Persists immutable flow snapshots and run-level execution summaries.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | UUIDv4 `RunId` |
| `flow_id` | `TEXT` | `NOT NULL` | `FlowId` |
| `flow_snapshot_json` | `TEXT` | `NOT NULL` | JSON snapshot of `FlowGraph` at run start |
| `status` | `TEXT` | `NOT NULL` | `"Queued"`, `"Running"`, `"Succeeded"`, `"Failed"`, or `"Cancelled"` |
| `started_at_ms` | `INTEGER` | `NOT NULL` | Unix epoch milliseconds |
| `finished_at_ms` | `INTEGER` | Nullable | Populated on terminal transition |
| `input_tokens` | `INTEGER` | `NOT NULL DEFAULT 0` | Cumulative run input tokens |
| `output_tokens` | `INTEGER` | `NOT NULL DEFAULT 0` | Cumulative run output tokens |
| `error` | `TEXT` | Nullable | Optional failure reason |

- **Index:** `idx_runs_flow_id ON runs (flow_id)`

##### 3. `node_runs`

Persists per-node execution snapshots for each run.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `run_id` | `TEXT` | `NOT NULL`, Composite PK `(run_id, node_id)` | Owning `RunId` |
| `node_id` | `TEXT` | `NOT NULL`, Composite PK `(run_id, node_id)` | `NodeId` |
| `status` | `TEXT` | `NOT NULL` | `"Pending"`, `"Running"`, `"Succeeded"`, `"Skipped"`, `"Failed"`, `"Cancelled"`, or `"RolledBack"` |
| `iteration` | `INTEGER` | `NOT NULL` | Latest loop/execution iteration (`0` while pending) |
| `input_tokens` | `INTEGER` | `NOT NULL DEFAULT 0` | Accumulated node input tokens |
| `output_tokens` | `INTEGER` | `NOT NULL DEFAULT 0` | Accumulated node output tokens |
| `quota_json` | `TEXT` | `NOT NULL` | JSON-serialized `QuotaStatus` |
| `break_reason_json` | `TEXT` | Nullable | JSON-serialized `BreakReason` |
| `outputs_json` | `TEXT` | `NOT NULL` | JSON object mapping `PortId -> FlowValue` |
| `log_asset_json` | `TEXT` | Nullable | JSON-serialized `AssetHandle` for sealed node log |
| `error` | `TEXT` | Nullable | Optional node error message |

##### 4. `assets`

Indexes metadata for blobs sealed into the BLAKE3 CAS by `PersistingAssetStore` (`ON CONFLICT(hash) DO NOTHING`).

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `hash` | `TEXT` | `PRIMARY KEY` | 64-char lowercase hex BLAKE3 digest |
| `kind` | `TEXT` | `NOT NULL` | `"Text"`, `"Code"`, `"Image"`, `"Video"`, `"Model3d"`, `"Log"`, or `"Binary"` |
| `mime` | `TEXT` | `NOT NULL` | MIME type returned as `Content-Type` by `GET /api/assets/{hash}` |
| `size_bytes` | `INTEGER` | `NOT NULL` | Exact blob byte length |
| `filename` | `TEXT` | `NOT NULL` | Original or synthetic filename (e.g., `diff.patch`, `node.log`) |
| `producer_node` | `TEXT` | `NOT NULL` | `NodeId` that produced the asset |
| `created_at_ms` | `INTEGER` | `NOT NULL` | Unix epoch milliseconds |

##### 5. `worktree_leases`

Crash-safe lease table tracking active Git worktree checkouts (created by `flow_git_cas::init_worktree_leases_schema`). Rows are persisted **before** invoking `git worktree add --detach` so crashes never leak unreferenced directories. Default TTL is `3_600_000 ms` (1 hour).

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | Deterministic lease ID (`{run_id}:{node_id}`) |
| `run_id` | `TEXT` | `NOT NULL` | Owning `RunId` |
| `node_id` | `TEXT` | `NOT NULL` | Owning `NodeId` |
| `repo_root` | `TEXT` | `NOT NULL` | Canonical host Git repository path |
| `worktree_path` | `TEXT` | `NOT NULL` | Isolated checkout directory under `{FLOW_DATA_DIR}/worktrees/` |
| `pid` | `INTEGER` | `NOT NULL` | Daemon process ID that acquired the lease |
| `created_at_ms` | `INTEGER` | `NOT NULL` | Lease creation timestamp (Unix ms) |
| `expires_at_ms` | `INTEGER` | `NOT NULL` | Expiration timestamp (`created_at_ms + ttl_ms`) |

- **Indexes:**
  - `idx_worktree_leases_run_node ON worktree_leases (run_id, node_id)`
  - `idx_worktree_leases_expires_at ON worktree_leases (expires_at_ms)`

---

#### SPEC-002 Migration Tables (`crates/flow-daemon/migrations/0002_projects_agents.sql`)

##### 6. `projects`

Persists folder-backed Project workspace metadata and Core System Instructions.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | Prefixed ULID (`prj_...`) |
| `name` | `TEXT` | `NOT NULL` | Trimmed display name |
| `description` | `TEXT` | `NOT NULL` | Project description |
| `root_path` | `TEXT` | `NOT NULL UNIQUE` | Canonicalized primary workspace directory path (`409` `duplicate_root_path` on conflict) |
| `asset_output_subdir` | `TEXT` | `NOT NULL` | `"."` or safe relative subfolder (e.g., `"outputs"`) for `OutputKind::Asset` deliverables |
| `core_instruction` | `TEXT` | `NOT NULL` | Markdown Project Core System Instruction (seeded with the 3 default headings) |
| `created_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |
| `updated_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |

##### 7. `project_linked_folders`

Persists the primary output directory and any additional `ReadWrite` or `ReadOnly` directories linked to a Project.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | Prefixed ULID (`fld_...`) |
| `project_id` | `TEXT` | `NOT NULL REFERENCES projects(id) ON DELETE CASCADE` | Owning `ProjectId` |
| `path` | `TEXT` | `NOT NULL` | Canonicalized directory path |
| `label` | `TEXT` | `NOT NULL` | Human-readable label (e.g., `"Project Root"`) |
| `is_primary_output` | `INTEGER` | `NOT NULL` | Boolean flag (`1` = primary output folder, `0` = secondary) |
| `access` | `TEXT` | `NOT NULL` | `"ReadWrite"` or `"ReadOnly"` |
| `git_branch` | `TEXT` | Nullable | Last detected Git branch (refreshed live on `GET`) |
| `description` | `TEXT` | `NOT NULL` | Optional guidance surfaced in the `ProjectFolders` prompt layer |

- **Index:** `idx_project_linked_folders_project_id ON project_linked_folders(project_id)`
- **Note:** `LinkedFolder.is_writable_on_disk` is not stored as a column; it is probed live against the host filesystem on `GET /api/projects` and `GET /api/projects/{id}`.

##### 8. `project_specs`

Persists top-level metadata and status for versioned Project Specifications.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | Prefixed ULID (`spc_...`) |
| `project_id` | `TEXT` | `NOT NULL REFERENCES projects(id) ON DELETE CASCADE` | Owning `ProjectId` |
| `title` | `TEXT` | `NOT NULL` | Spec display title |
| `status` | `TEXT` | `NOT NULL` | `"Draft"`, `"InProgress"`, `"Done"`, or `"Archived"` |
| `current_version` | `INTEGER` | `NOT NULL` | Latest version number (`>= 1`) |
| `created_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |
| `updated_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |

- **Index:** `idx_project_specs_project_id ON project_specs(project_id)`

##### 9. `project_spec_versions`

Append-only history of markdown bodies for every Project Specification. Saving edits always inserts a new row (`version = current_version + 1`) and never mutates prior versions.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | Prefixed ULID (`spv_...`) |
| `spec_id` | `TEXT` | `NOT NULL REFERENCES project_specs(id) ON DELETE CASCADE` | Owning `SpecId` |
| `version` | `INTEGER` | `NOT NULL`, `UNIQUE(spec_id, version)` | Monotonic version number (`1`, `2`, ...) |
| `markdown_body` | `TEXT` | `NOT NULL` | Full Markdown content for this revision |
| `author_label` | `TEXT` | `NOT NULL` | `"user"` (default) or run/session label |
| `created_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |

##### 10. `agent_profiles`

Persists both Global Library (`project_id IS NULL`) and project-scoped (`project_id IS NOT NULL`) Agent Profiles with zero stored credentials.

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `id` | `TEXT` | `PRIMARY KEY` | Prefixed ULID (`agt_...`) |
| `project_id` | `TEXT` | Nullable, `REFERENCES projects(id) ON DELETE CASCADE` | `NULL` = Global Library; non-null = project-owned |
| `name` | `TEXT` | `NOT NULL` | Trimmed display name & `ask_agent` handle |
| `name_lower` | `TEXT` | `GENERATED ALWAYS AS (LOWER(name)) STORED` | Stored generated column enforcing case-insensitive name uniqueness |
| `role` | `TEXT` | `NOT NULL` | Short role subtitle shown on Agent Cards |
| `avatar_cas_hash` | `TEXT` | Nullable | Optional BLAKE3 CAS hash (`IdenticonAvatar` used when `NULL`) |
| `runtime_json` | `TEXT` | `NOT NULL` | Internally tagged `AgentRuntimeConfig` JSON (`runtime_kind`) |
| `output_contract_json` | `TEXT` | `NOT NULL` | Internally tagged `OutputContract` JSON (`kind`) |
| `budgets_json` | `TEXT` | `NOT NULL` | `InvocationBudgets` JSON (`timeout_secs`, `max_turns`, `max_consults`) |
| `created_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |
| `updated_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |

- **Partial Unique Indexes (Case-Insensitive Scope Uniqueness — mapped to `409` `duplicate_name`):**
  - `idx_agents_global_name`: `CREATE UNIQUE INDEX idx_agents_global_name ON agent_profiles(name_lower) WHERE project_id IS NULL;`
  - `idx_agents_project_name`: `CREATE UNIQUE INDEX idx_agents_project_name ON agent_profiles(project_id, name_lower) WHERE project_id IS NOT NULL;`

##### 11. `project_flow_bindings`

Persists per-project role-slot assignments for each built-in Base Flow template (`flw_single_agent` and `flw_software_team`, seeded as `{}` when a Project is created).

| Column | Type | Constraints | Notes |
| --- | --- | --- | --- |
| `project_id` | `TEXT` | `NOT NULL REFERENCES projects(id) ON DELETE CASCADE`, Composite PK `(project_id, flow_template_id)` | Owning `ProjectId` |
| `flow_template_id` | `TEXT` | `NOT NULL`, Composite PK `(project_id, flow_template_id)` | `"flw_single_agent"` or `"flw_software_team"` |
| `slot_assignments_json` | `TEXT` | `NOT NULL` | JSON map `slot_key -> AgentId` (e.g., `{"worker": "agt_..."}`) |
| `updated_at_utc_ms` | `INTEGER` | `NOT NULL` | UTC epoch milliseconds |

---

### 5.3 `{FLOW_DATA_DIR}` Filesystem Layout

```text
{FLOW_DATA_DIR}/
├── state.db                                # SQLite WAL database (11 tables above)
├── state.db-wal                            # SQLite write-ahead log (runtime)
├── state.db-shm                            # SQLite shared-memory index (runtime)
├── cas/
│   ├── blobs/
│   │   └── {h[0..2]}/
│   │       └── {h[2..4]}/
│   │           └── {blake3_hash}           # Immutable read-only (0o444) content blob
│   └── tmp/
│       └── stage-{pid}-{nanos}-{seq}.tmp   # Atomic staging files before rename into blobs/
├── worktrees/
│   └── {safe_run_id}/
│       └── {safe_node_id}/                 # Detached `git worktree` checkout (removed on release)
│           └── .flow-inputs/{port}/{file}  # CoW-materialized Asset inputs (if any)
└── runs/
    └── {run_id}/
        ├── scratch/
        │   └── {node_id}/                  # Isolated TMPDIR/TEMP/TMP (and workdir if no Workspace input)
        └── logs/
            └── {node_id}.log               # Raw combined stdout/stderr log (sealed into CAS on exit)
```

> **Hidden Git Checkpoint Refs:** Checkpoints are written directly inside the target Git repository under hidden refs matching `refs/flows/{run_id}/{node_id}/iter_{n}` (never touching `refs/heads/*`). Rollback resets the worktree via `git reset --hard <hidden_ref>` and `git clean -fd`.

---

### 5.4 Clean Repo Guarantee & Project Workspace Filesystem Contract

Prometheon keeps user project directories (`{root_path}`) free of orchestrator metadata and intermediate state:

1. **All Orchestrator State Lives in `{FLOW_DATA_DIR}`:** SQLite tables (projects, linked folders, versioned spec history, agent profiles, flow bindings, runs), intermediate BLAKE3 CAS blobs, `TMPDIR`/`TEMP`/`TMP` scratch files, and raw node logs live exclusively under `{FLOW_DATA_DIR}`.
2. **Zero-Artifact Folder Probing (`folder_probe.rs`):** Writability probing creates a temporary `.prometheon_write_probe_<uuid>` file and removes it immediately before returning; Git branch detection invokes `git -C <dir> rev-parse --abbrev-ref HEAD` read-only with `GIT_TERMINAL_PROMPT=0` and a `2 s` timeout.
3. **Explicit Copy-to-Project Only (`{root_path}/docs/product-spec.md`):** Creating or editing specs never writes to the project directory. `{root_path}/docs/product-spec.md` is **only** written when the user explicitly triggers `POST /api/specs/{id}/copy-to-project`, staged atomically through `.product-spec.<uuid>.tmp` + `sync_all()` + `rename`.
4. **Deliverable Sink on Flow Runs:** When running `Single Agent Flow` (`POST /api/projects/{id}/flows/flw_single_agent/runs`), `ProjectWorkdirHarnessAdapter` directs the worker's `workdir` to `{root_path}` (or `{root_path}/{asset_output_subdir}` for `OutputKind::Asset` when `asset_output_subdir != "."`) so deliverables materialize directly in the project workspace while scratch files and logs stay inside `{FLOW_DATA_DIR}`.
5. **Non-Destructive Project Deletion:** `DELETE /api/projects/{id}` deletes only SQLite metadata rows (cascading to child tables) and never modifies or deletes files inside `{root_path}`.
