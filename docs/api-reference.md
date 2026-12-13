# Prometheon API, CLI & Persistence Reference

This reference documents the implemented **SPEC-001** runtime interfaces of Prometheon: the `flow-daemon` CLI, `flow-tauri` desktop shell runtime environment, HTTP REST API, WebSocket event streaming protocol, canonical node ports, and SQLite WAL / filesystem storage layout.

> **Scope Note (SPEC-001 vs. Future Milestones):** Every flag, route, event, port, and table below reflects the live codebase in `crates/*` and `packages/*`. Deferred **SPEC-002/003** capabilities—such as interactive PTY/ACP harness streaming, Bun/`uv` coded-agent JSON-RPC workers, 3D/video/CodeMirror inspectors, flow deletion endpoints, and paginated run history APIs—are not yet implemented and are explicitly excluded from active contracts.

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
| `--data-dir <PATH>` | `FLOW_DATA_DIR` | `PathBuf` | `.flow-data` | Isolated root directory for `state.db`, CAS blobs (`cas/`), Git worktrees (`worktrees/`), and run scratch/log files (`runs/`). Created automatically if missing. |
| `--host <ADDR>` | — | `String` | `127.0.0.1` | Local TCP bind host address. |
| `--port <PORT>` | — | `u16` | `3000` | Local TCP bind port. Pass `0` to bind an OS-assigned ephemeral port (`127.0.0.1:0`). |
| `--max-concurrency <N>` | — | `usize` | `4` | Maximum concurrent harness executions per run (semaphore-bounded; values `< 1` are clamped to `1`). |
| `--static-dir <PATH>` | — | `PathBuf` (optional) | `None` | Optional directory containing built frontend SPA assets (e.g., `packages/canvas/dist`). When the directory exists, non-`/api/*` routes serve static files with SPA fallback to `{static_dir}/index.html`. |
| `-h`, `--help` | — | — | — | Prints CLI usage information. |
| `-V`, `--version` | — | — | — | Prints crate version (`0.1.0`). |

#### Logging (`RUST_LOG`)

`flow-daemon` initializes `tracing_subscriber` with `EnvFilter::try_from_default_env()`. When `RUST_LOG` is unset, it defaults to:

```text
flow_daemon=info,flow_engine=info,flow_git_cas=info,flow_harnesses=info,tower_http=info
```

#### Startup & Shutdown Lifecycle

1. **Startup (`start_daemon`):**
   - Creates `--data-dir` if absent.
   - Opens `{data_dir}/state.db` in SQLite WAL mode and executes idempotent schema migrations for all 5 tables.
   - Runs `worktree_driver.prune_expired_leases()` to remove stale or orphaned Git worktrees left behind by prior crashes.
   - Binds the TCP listener (resolving `:0` if ephemeral) and logs `Prometheon flow-daemon ready` with the resolved HTTP origin.
2. **Graceful Shutdown (`Ctrl-C` / `RunningDaemon::shutdown`):**
   - Cancels every active run (`RunManager::cancel_all_active`), waiting up to `1900 ms` per run for OS process-tree termination and sweeping any lingering `worktree_leases`.
   - Stops the Axum HTTP/WS listener cleanly and closes the SQLite connection pool.

---

### 1.2 `flow-tauri` Desktop Runtime Environment

Source: `crates/flow-tauri/src/lib.rs`, `crates/flow-tauri/tauri.conf.json`, `packages/canvas/src/origin.ts`

`flow-tauri` is a thin Tauri v2 native WebView wrapper containing **zero** orchestration IPC commands. On boot it starts `flow-daemon` in-process on `127.0.0.1:0` (ephemeral loopback port, `max_concurrency = 4`), opens a resizable `1440x900` window (`label = "main"`), and shuts down the embedded daemon cleanly on `RunEvent::Exit`.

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
3. Otherwise, the WebView opens `WebviewUrl::App("index.html")` (using `devUrl = http://127.0.0.1:5173` in Tauri dev mode, or the bundled `crates/flow-tauri/web-shell/index.html` fallback which probes `window.__PROMETHEON_DAEMON_ORIGIN__`).

#### Frontend API Base URL Resolution (`packages/canvas/src/origin.ts`)

`resolveApiBaseUrl()` resolves the daemon origin identically across Desktop and Web in this strict priority order:

1. `window.__PROMETHEON_DAEMON_ORIGIN__` (non-blank string injected by `flow-tauri`)
2. `import.meta.env.VITE_API_BASE_URL` (optional Vite build/runtime override)
3. `window.location.origin` (when `http:` or `https:`, excluding `file:`, `tauri:`, `about:`, `tauri.localhost`, and `"null"`)
4. Fallback default: `http://127.0.0.1:3000`

---

## 2. REST API Reference

Source: `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/error.rs`, `crates/flow-contracts/src/lib.rs`, `packages/domain/src/apiClient.ts`

All API routes are mounted under `/api`. Unknown paths under `/api/*` return a JSON `404` (`ApiErrorResponse`) and never fall through to the SPA fallback.

### 2.1 Wire Serialization & Error Format

#### Rust / Serde Enum Convention

All wire contracts are generated from `crates/flow-contracts` via `specta` v2 with `specta_serde::Format` (Serde's default externally tagged enum representation):

- Unit variants serialize as JSON strings: `"Healthy"`, `"Skip"`, `"MaxIterationsReached"`, `"Forward"`, `"LoopBack"`.
- Tuple / struct variants serialize as single-key JSON objects: `{"Text": "hello"}`, `{"Input": {"value": {"Text": "hello"}}}`, `{"DataConditionMet": {"predicate_index": 0}}`.
- Rust `Option<T>` fields serialize as `null` when absent and accept omitted or `null` values on input.

#### Standard Error Envelope (`ApiErrorResponse`)

Every handler-level error returns JSON conforming to `ApiErrorResponse`:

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

#### HTTP Status & Error Code Matrix

| HTTP Status | `code` | Trigger Condition |
| --- | --- | --- |
| `400 Bad Request` | `BAD_REQUEST` | Blank/whitespace `{id}` path parameter on `PUT /api/flows/{id}`. |
| `400 Bad Request` | `INVALID_INPUT` | Malformed BLAKE3 hash on `GET /api/assets/{hash}` (must be 64 lowercase ASCII hex characters) or invalid input contract error. |
| `404 Not Found` | `NOT_FOUND` | Unknown `/api/*` endpoint, missing flow ID, or missing run ID (including before WebSocket upgrade). |
| `404 Not Found` | `ASSET_NOT_FOUND` | Valid 64-hex BLAKE3 hash whose blob does not exist in `{FLOW_DATA_DIR}/cas/blobs/`. |
| `422 Unprocessable Entity` | `VALIDATION_FAILED` | Flow graph failed static validation (`validate_flow`). `validation_errors` contains all detected `ValidationError` entries. |
| `500 Internal Server Error` | `ENGINE_ERROR` | Unexpected coordinator / execution engine failure. |
| `500 Internal Server Error` | `INTERNAL_ERROR` | Database, filesystem I/O, Git, harness, or serialization error. |

> **Note:** Malformed JSON syntax or schema-deserialization failures (such as `max_iterations: 0`, which violates `NonZeroU32`) are rejected directly by Axum's `Json` extractor before entering the route handler (`400`/`422`).

#### `ValidationError` Variants

| Variant | JSON Shape | Meaning |
| --- | --- | --- |
| `DuplicateNodeId` | `{"DuplicateNodeId": {"node_id": "..."}}` | Two or more nodes share the same `id`. |
| `DuplicateEdgeId` | `{"DuplicateEdgeId": {"edge_id": "..."}}` | Two or more edges share the same `id`. |
| `MissingNode` | `{"MissingNode": {"edge_id": "...", "node_id": "..."}}` | Edge references a `source_node` or `target_node` not present in `nodes`. |
| `MissingPort` | `{"MissingPort": {"edge_id": "...", "node_id": "...", "port_id": "...", "direction": "Input" \| "Output"}}` | Edge references a port ID missing from the node's `inputs` or `outputs`. |
| `IncompatiblePortTypes` | `{"IncompatiblePortTypes": {"edge_id": "...", "source_type": "...", "target_type": "..."}}` | Source output `PortDataType` is not compatible with target input `PortDataType`. |
| `InvalidLoopBackTarget` | `{"InvalidLoopBackTarget": {"edge_id": "...", "target_node": "...", "target_port": "..."}}` | A `LoopBack` edge does not target a `LoopController` node's `is_loop_feedback: true` input port. |
| `UnguardedCycle` | `{"UnguardedCycle": {"nodes": ["node-a", "node-b"]}}` | Strongly connected component (or self-loop) formed solely by `Forward` edges (detected via Tarjan's SCC). |

---

### 2.2 Endpoint Reference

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

### 2.3 Typed Frontend API Client

`packages/domain/src/apiClient.ts` exposes `createFlowApiClient(baseUrl: string)` implementing all REST and WebSocket routes (`listFlows`, `getFlow`, `saveFlow`, `startRun`, `getRun`, `cancelRun`, `assetUrl`, `fetchAssetText`, `connectRunEvents`). Every response and WebSocket frame is runtime-validated without `any` or unsafe `as` casts, and HTTP error responses throw a typed `FlowApiError` exposing `status`, `code`, `message`, and `validationErrors`.

---

## 3. WebSocket Event Streaming Protocol

Source: `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/run_manager.rs`, `crates/flow-harnesses/src/coalescer.rs`

### 3.1 Connection Endpoints

- **Primary:** `GET /api/runs/{id}/ws` (`ws://127.0.0.1:<port>/api/runs/{id}/ws`)
- **Compatibility Alias:** `GET /api/runs/{id}/events` (identical handler)

If `{id}` does not exist in memory or SQLite, the server rejects the request with HTTP `404 Not Found` (`ApiErrorResponse`) prior to WebSocket upgrade.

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

Source: `crates/flow-daemon/src/db.rs`, `crates/flow-git-cas/src/leases.rs`, `crates/flow-git-cas/src/cas.rs`, `crates/flow-git-cas/src/worktree.rs`, `crates/flow-engine/src/coordinator.rs`

### 5.1 SQLite Connection Configuration

Database path: `{FLOW_DATA_DIR}/state.db`

| Setting | Value |
| --- | --- |
| `PRAGMA journal_mode` | `WAL` |
| `PRAGMA synchronous` | `NORMAL` |
| `PRAGMA foreign_keys` | `ON` |
| `busy_timeout` | `5000 ms` (5 s) |
| Connection pool `max_connections` | `8` |

### 5.2 Database Tables (5 Tables)

#### 1. `flows`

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

#### 2. `runs`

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

#### 3. `node_runs`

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

#### 4. `assets`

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

#### 5. `worktree_leases`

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

### 5.3 `{FLOW_DATA_DIR}` Filesystem Layout

```text
{FLOW_DATA_DIR}/
├── state.db                                # SQLite WAL database (5 tables above)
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
