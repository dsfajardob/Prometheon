# Prometheon Open Plugin SDK & Authoring Guide

Prometheon supports an open, schema-validated plugin format (`prometheon-plugin.json`) that lets users and the community extend any CLI harness or declarative agent with opt-in **MCP tools**, **agent skills**, **personalized commands**, and **Inspector traces**—with zero engine code changes.

## 1. Architecture & Core Invariants

Prometheon plugins are governed by four architectural rules:

1. **Opt-In & Zero Overhead When Disabled (HC1 / HC5):** Plugins are declarative packages discovered through `prometheon-plugin.json`. Neither the Rust daemon (`crates/*`) nor the React workbench (`packages/*`) hardcodes plugin names. When a plugin is not installed or is disabled for a project/agent, Prometheon spawns **zero processes**, registers **zero file watchers**, and adds **zero tokens** to agent prompts.
2. **Zero-Credential Policy (HC2):** Plugins **never** collect, store, or proxy API keys, tokens, passwords, or `.env` secrets. A manifest may only declare bare host environment variable **names** in `env_names` (for example `["CONFLUENCE_BASE_URL"]`), inherited directly from the local OS user environment. Any key-shaped value or secret assignment (`KEY=sk-...`) is rejected by Prometheon's secret scanner (`definitions/secret-patterns.json`). `settings_schema` must never ask for credentials.
3. **Strict Workspace Storage Boundary (HC8):** All runtime data produced by a plugin—indexes, caches, and per-run traces—must be written **exclusively** inside `${PROMETHEON_PLUGIN_DATA_DIR}`, which resolves to `<workspace>/.prometheon/plugins/<plugin_id>/` via `WorkspacePaths::plugin_data_dir`. Plugins must never write runtime state into `FLOW_DATA_DIR` (which stores only installed plugin manifests/definitions and app settings) or mutate the user's workspace files unless a tool's explicit purpose is workspace editing.
4. **Host-Native Stdio Transport (No Docker):** Tool-providing plugins run as lightweight local child processes speaking **Model Context Protocol (MCP)** over JSON-RPC 2.0 `stdio`, cleaned up automatically with the run's OS process group / Job Object.

## 2. `prometheon-plugin.json` Manifest Reference (Schema v1)

Every plugin directory contains a root `prometheon-plugin.json` file:

```json
{
  "schema_version": 1,
  "plugin_id": "my-plugin",
  "name": "My Knowledge Plugin",
  "version": "1.0.0",
  "description": "Concise summary shown in the Prometheon Library.",
  "author": "Your Name or Org",
  "license": "MIT",
  "capabilities": ["mcp_tools", "skill", "inspector_trace"],
  "env_names": ["CUSTOM_ENDPOINT_URL"],
  "settings_schema": [
    {
      "key": "max_results",
      "label": "Maximum results",
      "field_type": "integer",
      "default_value": 10,
      "min": 1,
      "max": 50,
      "description": "Upper bound on items returned per query."
    }
  ],
  "mcp_server": { "command": "node", "args": ["${PROMETHEON_PLUGIN_ROOT}/server.mjs"], "transport": "stdio" },
  "skill_file": "SKILL.md",
  "inspector_trace": { "label": "Lookup trace", "relative_glob": "traces/*.json" }
}
```

### Top-Level Fields
| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `schema_version` | `1` | Yes | Manifest schema version (`1`). |
| `plugin_id` | `string` | Yes | URL/path-safe slug (`^[a-z0-9][a-z0-9-]{1,62}$`). Determines `<workspace>/.prometheon/plugins/<plugin_id>/`. |
| `name` | `string` | Yes | Human-readable display title in the Library and Inspector. |
| `version` | `string` | Yes | Semantic version (`MAJOR.MINOR.PATCH`). |
| `description` | `string` | Yes | Concise summary of what the plugin adds and when to enable it. |
| `author` | `string` | No | Author or organization name. |
| `license` | `string` | No | SPDX license identifier (for example `MIT` or `Apache-2.0`). |
| `capabilities` | `string[]` | Yes | Subset of `["mcp_tools", "skill", "commands", "inspector_trace"]` matching declared sections. |
| `env_names` | `string[]` | No | Bare uppercase host environment variable **names** (`^[A-Z][A-Z0-9_]*$`) forwarded to the MCP server. Never values (HC2). |
| `settings_schema` | `SettingField[]` | No | Declarative typed settings rendered automatically in Project and Agent settings UI. |
| `mcp_server` | `McpServerSpec` | When `mcp_tools` | Command, arguments (`${PROMETHEON_PLUGIN_ROOT}` interpolated), and `"stdio"` transport. |
| `skill_file` | `string` | When `skill` | Safe relative path inside the plugin folder (e.g. `"SKILL.md"`) appended to enabled agents' guidance. |
| `inspector_trace` | `InspectorTraceSpec` | When `inspector_trace` | `{ "label": string, "relative_glob": string }` resolved strictly under `PROMETHEON_PLUGIN_DATA_DIR`. |

### `settings_schema` Entry Fields
Each object in `settings_schema` supports:
- `key` (`string`, required): Safe identifier key serialized in `PROMETHEON_PLUGIN_SETTINGS_JSON`.
- `label` (`string`, required): Human-readable control label.
- `field_type` (`"integer" | "number" | "string" | "boolean" | "enum"`, required): Control & validation type (password/secret inputs are forbidden by HC2).
- `default_value` (`number | string | boolean`, required): Default used when unconfigured.
- `min` / `max` (`number`, optional): Numeric bounds for `integer` and `number` fields.
- `options` (`string[]`, optional): Allowed values when `field_type` is `"enum"`.
- `description` (`string`, optional): Help text displayed under the setting control.

## 3. Runtime Environment Contract
Prometheon starts a plugin's `mcp_server` in four ways: as an MCP server of a CLI step (`claude`, `pi`), through the helper (`prometheon-tool plugin …`, for a CLI without MCP or a Code node), for an action the user clicks, and for a context provider at run start. One builder in the host gives the same environment in all four ways. The server starts with an empty environment and gets only these variables:

- **The OS baseline:** `PATH`, `HOME`, `TMPDIR`, `TEMP`, `TMP`, `USER`, `LOGNAME`, `LANG`, `LC_ALL`, `LC_CTYPE` (on Windows also `SYSTEMROOT`, `SYSTEMDRIVE`, `WINDIR`, `COMSPEC`, `PATHEXT`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`), each with the host's value.
- **The names the plugin declares:** every name in `env_names` and in `permissions.reads_env`, each with the host's value when the host has one. The trust review shows these names; Prometheon never stores a value.
- **The `PROMETHEON_*` set below.** A variable without a value in that context (no run, no session) is not set at all.

| Environment Variable | Example Value | Guarantee & Usage |
| --- | --- | --- |
| `PROMETHEON_PLUGIN_ROOT` | `/Users/alex/.../plugins/graph-rag` | Read-only folder containing `prometheon-plugin.json` and plugin scripts (for a Git plugin, the project's copy, see §6.10). Never write here. |
| `PROMETHEON_WORKSPACE_ROOT` | `/Users/alex/projects/acme-api` | Target project workspace (or isolated Git worktree for the active parallel flow branch). |
| `PROMETHEON_PLUGIN_DATA_DIR` | `<workspace>/.prometheon/plugins/graph-rag` | **Exclusive writable directory** for plugin caches, indexes, and `inspector_trace` JSON files (HC8). Always the project's one data folder, also for a step in a worktree. |
| `PROMETHEON_PLUGIN_SETTINGS_JSON` | `{"note_limit":15,"notes_subdir":"."}` | Effective JSON object merging `settings_schema` defaults with project/agent overrides. |
| `PROMETHEON_HOST_API_VERSION` | `1` | The host's plugin API version (see `host_api`). |
| `PROMETHEON_INVOCATION_KIND` | `work` | `work`, `consult` or `trial` for a step's call; `action` for an action the user clicked. |
| `PROMETHEON_RUN_ID` | `run_01j8...` | Active run identifier (not set for an action). Write per-run traces to `${PROMETHEON_PLUGIN_DATA_DIR}/.../${PROMETHEON_RUN_ID}.json`. |
| `PROMETHEON_NODE_ID` | `work` | The flow step the call is for (not set for an action). |
| `PROMETHEON_AGENT_ID` | `agt_01j8...` | The agent of that step (not set for an action or a Code node). |
| `PROMETHEON_SESSION_ID` | `ses_01j8...` | The session, when the run belongs to one. |
| `PROMETHEON_TURN_ID` | `trn_01j8...` | The session turn, when the run belongs to one. |

## 4. Step-by-Step Tutorial: Author, Test, Install & Publish

### Step 1: Create the Plugin Folder
Create a directory `my-glossary-plugin/` containing `prometheon-plugin.json`, `SKILL.md`, and `server.mjs` (using pure Node.js built-ins or your chosen runtime).

- **`SKILL.md`**: Write concise instructions teaching the agent *when* to call your MCP tools, *how* to bound tool calls, and *how* to cite results.
- **`server.mjs`**: Implement JSON-RPC 2.0 over `stdin`/`stdout` handling `initialize`, `notifications/initialized`, `tools/list`, and `tools/call`. Support both newline-delimited JSON-RPC lines and `Content-Length` framed messages for maximum MCP client compatibility, and validate that every workspace path stays inside `fs.realpathSync(process.env.PROMETHEON_WORKSPACE_ROOT)`.

### Step 2: Test Locally Over Stdio
Verify your server from a terminal without booting the full UI:

```sh
printf '%s\n%s\n%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
| PROMETHEON_WORKSPACE_ROOT="$PWD" \
  PROMETHEON_PLUGIN_DATA_DIR="$PWD/.prometheon/plugins/my-glossary-plugin" \
  PROMETHEON_RUN_ID="local-test" \
  PROMETHEON_PLUGIN_SETTINGS_JSON='{}' \
  node ./my-glossary-plugin/server.mjs
```

Or let Prometheon do it under the host's own limits: `flow-daemon plugin check ./my-glossary-plugin --smoke` (§6.7).

Confirm that:
1. `initialize` and `tools/list` return valid JSON-RPC 2.0 responses on `stdout` (send any debug diagnostics strictly to `stderr`).
2. All written cache/trace files appear only inside `$PWD/.prometheon/plugins/my-glossary-plugin/`.

### Step 3: Install via Prometheon's Library
Open **Library → Plugins → Install Plugin** in Prometheon:
- **Local Folder:** Browse to `my-glossary-plugin/` using the host folder picker. Prometheon validates `prometheon-plugin.json`, scans for forbidden secrets (`definitions/secret-patterns.json`), and registers the plugin.
- **Git / GitHub Repository:** Paste a Git repository URL (for example `https://github.com/org/prometheon-plugin-glossary`). Prometheon clones/fetches the plugin manifest cleanly without executing arbitrary post-install scripts.

### Step 4: Enable & Configure Per Project or Agent
Installed plugins remain **off by default**:
- **Per Project Workspace:** Enable the plugin in **Project Settings → Plugins** so all agents running in that project inherit its MCP tools and `SKILL.md`, with project-specific settings (such as `notes_subdir`).
- **Per Agent Profile:** Enable or override the plugin on a specific declarative agent (for example, giving a `Researcher` or `Architect` agent `graph-rag` while keeping raw coding agents lean).

### Step 5: Publish a Community Plugin
Before sharing your repository on GitHub:
- Include an open-source `LICENSE` and set `"license"` in `prometheon-plugin.json`.
- Keep runtime dependencies minimal (pure Node.js / Python stdlib preferred so users need no `npm install` step).
- Reject symlinks and `..` paths escaping `PROMETHEON_WORKSPACE_ROOT`.
- Double-check zero-credential compliance (`env_names` bare variable names only; zero secret inputs).

## 5. Reference Plugin Walkthrough: Graph RAG (`plugins/graph-rag/`)

`plugins/graph-rag/` is Prometheon's first-party optional reference plugin implementing wiki-style linked Markdown traversal (`FTR-GRAPHSEARCH`) strictly on top of `prometheon-plugin.json`:

- **Zero Watchers, Instant Mid-Session Re-Indexing:** On each MCP tool call, `graphRagCore.mjs` computes a SHA-256 directory signature over sorted `(relPath, size, mtimeMs)` metadata (capped at **5,000 files** and **200 KB per file**, skipping `.git`, `node_modules`, `target`, `.worktrees`, and `.prometheon` except `.prometheon/documents/`, which are indexed as linkless project spec/context notes). The parsed graph is cached at `${PROMETHEON_PLUGIN_DATA_DIR}/index.json` and rebuilt **only** when the signature changes—so notes created mid-session are discoverable on the very next tool call. Symlinks escaping the workspace root and unsafe `notes_subdir` values (`..` or leading `/`) are rejected.
- **Markdown & Wiki Link Graph:** Extracts YAML frontmatter (`title`, `tags`, `aliases`), `# Heading` fallback titles, inline `#tags`, `[[Target]]` / `[[Target|Label]]` / `[[Target#Heading]]` wikilinks, and relative `[Label](./path.md)` links (ignoring fenced code blocks), capturing the trimmed surrounding line on both outgoing links and resolved incoming **backlinks**, plus automatic index/hub detection (`Home`, `Index`, `Start`, `README`, `Contents`, `MOC`, or `#index` / `#moc` / `#hub`).
- **Four Bounded MCP Tools (`server.mjs`):**
  1. `brain_overview` (`{}`): Returns `{ total_notes, total_links, index_notes, most_linked_notes, top_folders, top_tags }`.
  2. `brain_search` (`{ query }`): Ranks notes by title, alias, tag, and body matches plus link-degree boost, returning **at most 8 entry points** with short excerpts—never dumping full note content.
  3. `brain_open` (`{ note }`): Resolves case-insensitively by id, path, title, or alias. Enforces the per-run `note_limit` budget (default `15`): re-opening an already-read note is free and adds no duplicate step, while exceeding `note_limit` returns `notes_left: 0` instructing the agent to synthesize. Each new open appends `{ step, note_id, title, path, via_note, via_link, opened_at_utc_ms }` (linking back to the most recently opened connected note).
  4. `brain_neighbors` (`{ note, depth?: 1 | 2 }`): Previews 1-hop and optional 2-hop neighbors and link counts without consuming `notes_left`.
- **Inspector Trace (`paths/<run_id>.json`):** Every newly opened note atomically updates `${PROMETHEON_PLUGIN_DATA_DIR}/paths/${PROMETHEON_RUN_ID}.json`, matched by `"inspector_trace": { "label": "Knowledge path", "relative_glob": "paths/*.json" }` so users can inspect the exact hop-by-hop Knowledge Path in Prometheon's Inspector drawer.

## 6. Manifest Schema v2 and the Plugin Platform (EPC-024)

Sections 1–5 stay the reference for schema v1. This section describes schema v2 as built: every v2 field is optional, so a v1 manifest stays valid (D-077). Start from the starter plugin in [`docs/plugin-template/`](plugin-template/) and check it offline with `flow-daemon plugin check` (§6.7).

### 6.1 What Stays True
- **Zero credentials, workspace-only data, stdio transport, no Docker** (section 1). The secret scan covers every file of the package, every v2 field, plugin settings and anything written through plugin routes.
- **Off means nothing:** a plugin that is not installed, not approved, not compatible or not turned on adds no process, no watcher, no prompt token, no route that answers and no screen element (D-076).
- **Validation:** `settings_schema` accepts `string`, `integer`, `number`, `boolean` and `enum` (with `options`) in v1 and v2 manifests alike. `default_value`, when given, must fit the field.

### 6.2 v2 Manifest Fields
| Field | Meaning |
| --- | --- |
| `schema_version: 2` | Opts in to the fields below. |
| `host_api` | `{ "min": n, "max": n }`: the range of the host's plugin API the plugin supports (today the host is `1`; it is raised only on a breaking change). Outside the range the plugin is listed as not compatible and cannot be turned on. |
| `permissions` | What the plugin declares (below). |
| `contributes.surfaces` | Screens the host draws from data (§6.4). |
| `contributes.actions` | Tools the user runs from a surface by an explicit click (§6.5). |
| `contributes.context_providers` | Tools the host may call at run start to pin context into a prompt (§6.5). |
| `contributes.data_globs` | The JSON files under the plugin's data folder the host may read for surfaces (`*`, `?` and `**` patterns). |
| `contributes.agents` / `flows` / `session_templates` | Contributed definitions (§6.6). |
| `host_module`, `ui_module` | First-party only: a feature compiled into the daemon, and a screen module compiled into the app. A manifest that names a `host_module` this app does not have is not compatible, and one host module belongs to one installed plugin. An unknown `ui_module` falls back to the declared surfaces. |
| `settings_schema[]` additions | `scopes` (`app`, `project`, `agent`: where the setting can be changed; every scope when missing) and `permission: true` (a setting that requires a `default_value`, its safe value: it starts there and is forced to it on consult and trial runs). |

`permissions` holds lists of plain tokens and relative paths: `runs` (program names), `reads_env` (environment variable **names**, passed to the server like `env_names`), `writes` (named workspace folders besides the plugin's own data folder), `network_hosts`, `uses_grants` (host grants such as `brain_write`) and `spends_quota` (it starts CLI runs). Declaring is not enforcing: these are what the user reads and approves in the trust review (§6.3). The server's environment holds only the OS baseline, the names it declares and the `PROMETHEON_*` set (section 3).

### 6.3 The Trust Review
Install previews the package first: it reads every file (no symlinks, special files or nested `.git`; at most 5,000 files, 10 MB a file, 50 MB in all), scans for secrets, validates the manifest and builds the trust review from the manifest and the scanned files. The user approves the review; its hash is kept with the install. The review lists, in plain sentences: the commands it runs (the MCP server's command line and `permissions.runs`), the scripts and programs in its folder, a host or UI module, what it offers (tools for agents, a skill, commands, traces), the tools its actions and context providers call, the definitions it adds, the skill file, the data files it reads, the environment variable names it reads, where it writes, the hosts it says it contacts, the app grants it uses, permission settings with their safe values, and whether it spends CLI quota. An update whose review widens any of these needs a new approval; a local folder whose files no longer hash to the approved content stops being effective until it is approved again.

### 6.4 Surfaces
**No UI code from a plugin is ever loaded at run time** (D-071): no iframe, no remote module, no script evaluated from a plugin folder. A surface is data: `{ "id", "title", "slot", "view", "data_file", "session_view"?, "actions"? }`. The plugin writes `data_file` as JSON in its data folder (it must match a `data_globs` pattern), and the host reads it with a `GET` that never starts the plugin and draws it.

- **Slots:** `app_page`, `project_section`, `session_view_section` (with `session_view`, one of the nine session views), `inspector_panel`, `agent_section`. A slot this app does not know makes the plugin not compatible.
- **Views and their data** (`kind` tags the JSON): `table` `{ columns, rows }`, `key_value` `{ entries: [{ label, value }] }`, `cards` `{ cards: [{ title, body?, badges? }] }`, `text` `{ text }`, `diff` `{ before, after, path? }`, `trace` `{ steps: [{ label, detail?, at_utc_ms? }] }`, `graph` `{ nodes: [{ id, label }], edges: [{ from, to, label? }] }`.
- `actions` names the actions (by id) offered on the surface. If a plugin needs a view the host cannot draw, the view kind is added to the host, never loaded from the plugin.

### 6.5 Actions, Context Providers and the Helper
The host starts a plugin's server only in these cases (D-078), each bounded (30 s by default, `timeout_seconds` up to 600 s for an action, 1 MiB of output on stdout and stderr together), run in its own process group (a Job Object on Windows) and ended as a whole tree:

- **As an MCP server of a CLI step** (`claude`, `pi`): at most one plugin server per step.
- **An action:** `{ "id", "label", "tool", "description"?, "timeout_seconds"?, "arguments"? }`. `POST /api/plugins/{id}/actions/{action}` runs it once, on an explicit click: arguments are checked against `arguments` (the same field shapes as `settings_schema`; defaults fill what is missing), and each call is logged in `actions.log.jsonl` in the data folder. `PROMETHEON_INVOCATION_KIND` is `action`.
- **A context provider:** `{ "id", "label", "tool", "max_tokens"? }`. Called at run start only for agents or steps that opted into it, with `{ "query", "token_budget", "workspace" }`; the text it answers is cut to `max_tokens` (2,000 when missing) and shown as a prompt source of its own.
- **The helper form of tools:** a CLI without MCP and a Code node call a tool of a plugin that is on for that node as `prometheon-tool plugin <plugin_id> <tool> '<json>'`, bounded and logged as a tool call. A CLI without MCP is told the helper form of each tool in one generated paragraph.

Never on a `GET`, a timer, an install, an update check or app start. There are no post-install scripts.

### 6.6 Contributed Definitions
`contributes.agents`, `flows` and `session_templates` name JSON files inside the plugin folder. While the plugin is installed, approved and on for the app, they form a read-only layer between the shipped definitions and the user's (a user file wins by id); flows are listed as templates. Each file passes the same checks as an import (schema, a safe id equal to the file name, CLI ids, `harness_class` and `engine_class`, the visual-only End, the secret scan). A collision is refused (`422 definition_collision`, naming the file and the other definition) at preview, install, update and roll back, and so by `plugin check`: an id already defined by a shipped definition, the user's own file or another installed plugin, and an agent name (trimmed, case ignored) already used by a shipped agent, a user file or another installed plugin's agent. When the agent index is rebuilt, shipped and user files are read before contributed ones, so a contributed agent never takes their name. A contributed file brings no host grant and no YOLO switch, and an agent may not be a custom program. Editing a contributed definition writes the user's own copy, which wins by id and stays when the plugin goes. While a plugin is not listed On (turned off, or its local files changed and need approval), its agents are left out of the agent list and the agent read, and a run that names one is refused, naming the plugin; a `GET` checks the plugin list and never rebuilds the index. A Git plugin's contributions do not load yet: only local and bundled plugins contribute.

**The in-use check.** One read-only check guards every change that would take contributions away: turning the plugin off at app level (the only layer that removes them), uninstall, update and roll back (an update or roll back counts only what the new version no longer brings; a definition the user's own file overrides never counts). It answers `409 in_use` and changes nothing while something names the plugin's contributed agents or flows: created flows, flow templates (the user's and other plugins'; the plugin's own leave with it), session templates (the user's `session-templates` files and other plugins'; the plugin's own leave with it), project flow bindings (a slot that names a contributed agent, or a binding to a contributed flow template), unfinished sessions and, for uninstall, agents, project agents and flow nodes that attach the plugin. The refusal lists them: `agents` (the contributed agents named, and those that attach the plugin), `flows`, `sessions` and `session_templates`. When nothing would leave (no contributed agent or flow is going, and it is not an uninstall), the projects are not scanned, so a missing project folder never blocks turning a plugin off; otherwise a project that cannot be read answers `409 project_unavailable`.

### 6.7 Check a Plugin Offline: `flow-daemon plugin check`
```sh
flow-daemon plugin check ./my-plugin           # validate, compatibility and the trust review
flow-daemon plugin check ./my-plugin --smoke   # also start the server once in a scratch workspace
```
The check runs the same validation as install's preview and prints the compatibility line and the trust review. It starts no server unless `--smoke` is given, binds no port, and keeps everything in a temporary folder: it never reads or writes your `--data-dir` / `FLOW_DATA_DIR` (contributed ids and agent names are checked against the shipped definitions only).

`--smoke` copies the plugin and makes a temporary workspace, then, through the host's bounded runner and its limits and environment, sends `initialize` and `tools/list`, checks that every tool an action or context provider names is listed, and runs each action whose arguments all have defaults once, with those defaults (an action with an argument that has no `default_value` is skipped: `Smoke check: action <id> skipped: it needs arguments`). An action that answers with `isError: true` passes with a note (`answered with an error`); only a JSON-RPC error, no answer, or a limit fails it. It fails when a call fails that way, times out or writes more than 1 MiB, or when any file outside `<workspace>/.prometheon/plugins/<id>/` was created, changed or removed (the workspace and the plugin copy are compared before and after). It does not sandbox the network or your home folder: keep a smoke check to plugins you are writing.

Exit codes: `0` the plugin passes; `1` it is refused (the field is named, as in `Refused: manifest.version (invalid_manifest): …`) or the smoke check failed; `2` bad usage (a missing or unreadable folder).

### 6.8 What Is Not Offered
- **No UI code loaded at run time** for any plugin (§6.4); first-party screens are compiled into the app (`packages/canvas/src/plugins/<ui_module>/`).
- **No host module for community plugins:** `host_module` names only features compiled into the daemon.
- **No registry yet:** no community listing, signing or automatic updates. Install is from a local folder or a Git URL at a pinned commit.
- **No host grants as JSON** in the run environment yet.

### 6.9 Rules for Authors
- **Install and trust** (D-075, D-080): from a local folder or a Git URL at a pinned commit, after the trust review. The previous pin is kept for rollback; uninstalling shows the plugin's data folder before deleting it.
- **Enablement layers** (D-076): installed plugins are off; the app, a project, an agent, a flow node or a session can turn one on, and the deciding layer is shown. Plugins are managed in **Settings → Plugins** (which replaces the Library and Project Settings paths named in section 4, steps 3–4).
- **Run environment:** section 3 lists every variable the server gets; it is the same for an MCP-wired server, the helper, an action and a context provider.
- **Data:** write only under `PROMETHEON_PLUGIN_DATA_DIR`; no plugin adds a table to a workspace store (D-074).

### 6.10 How the Host Runs a Plugin
- **Where the tools reach a step.** A CLI with MCP support (`claude`, `pi`) gets the plugin as an MCP server: at most one plugin server per step (the first by plugin id; the run notes each one left out). CLIs without MCP and Code nodes reach a plugin's tools through the helper: `prometheon-tool plugin <plugin id> <tool> '<json>'` calls one tool of a plugin that is on for that node, bounded and logged as a tool call. A CLI without MCP is told the helper form of each tool in one generated paragraph.
- **Routes.** `POST /api/plugins/{id}/actions/{action}` runs a declared action, `GET /api/plugins/{id}/data/{path}` reads a declared data file, and `GET /api/plugins/{id}/traces` lists the `inspector_trace` files by run and node, each only for a project where the plugin is on. `GET /api/plugins/scopes?project_id=<id>[&agent_id=<id>]` is read-only: each installed plugin's effective state for that project (and agent) with the layer that decided it and each layer's own change. A `GET` never starts the plugin. The `commands` capability is accepted in a manifest, but no panel reads it yet (`PLUGUI-05`).
- **Worktrees.** A node that works in a Git worktree gives the plugin that worktree as `PROMETHEON_WORKSPACE_ROOT`, through its MCP server and through the helper alike, while `PROMETHEON_PLUGIN_DATA_DIR` stays the project's one data folder.
- **Git plugins get a copy in each project.** A Git plugin runs from `<workspace>/.prometheon/library/<source>/`, a copy at the approved commit. The copy is made when the plugin is turned on for that project, when it is turned on for the app (in every known project that inherits it; the answer is `200` with `copy_failures` naming any project where that failed, else `204`), when a project is added while the plugin is on for the app (in the background, logged on failure), and by an update or a roll back (in every project where the plugin is on or that has a copy). Git never runs inside an existing copy: the pinned commit is fetched fresh into `library/.tmp-<id>` (hooks off, no Git configuration from the environment, `--` before the URL), its HEAD and content hash are checked there, and it replaces the old copy, which is deleted only when it is the project's own real folder with a real `.git` folder. A plain folder, a `.git` file pointing elsewhere or a link there is refused and nothing is deleted; a symlinked `.prometheon` or `.prometheon/library` answers `409 symlinked_workspace_folder`. A copy already at the approved pin is kept. During an update or a roll back, a project whose copy exists while a run or a call holds the plugin is left as it is and listed in `copy_failures` ("in use by a run"). Until a project has its copy, the plugin list shows it there as needing approval, "not fetched into this project yet", and a run that would use it says so in a run note.
- **When a change takes effect.** Once a change is accepted (turning a plugin off at app level, uninstalling, updating and rolling back first pass the in-use check of §6.6, and are refused while its contributions are still named), turning it off at any layer, or changing its files (a local folder's content no longer has the approved hash) takes effect at the plugin's next call: every helper call, host module tool call and context provider call, and the launch of every later step or round, checks again that the plugin is installed, listed On or Off (not changed, not incompatible), and still turned on by the current app and project layers with the run's saved agent and flow node layers. A refused launch starts the step without the plugin's server and adds a run note. A plugin server that is already running keeps running until its step ends; **Stop** cuts it immediately.
- **Uninstall.** `DELETE /api/plugins/{id}` (add `?delete_data=true` to also delete `<workspace>/.prometheon/plugins/<id>/` in every project; `GET /api/plugins/{id}/data-usage` shows the sizes first) answers `409 in_use` while anything the in-use check of §6.6 finds still uses the plugin, and `409 run_in_progress` while a run is going or anything holds the plugin: a run that uses it, an action, a context provider, a helper or module tool call or a session hook. The read-only checks come first; the uninstall then claims the plugin, so nothing can take a new hold until it ends (an action started meanwhile answers `409 run_in_progress`, and a run started meanwhile goes without the plugin and says so). Each project's folders are deleted under that project's write lock; a project that cannot be opened answers `409 project_unavailable`, and a symlinked `.prometheon` folder answers `409 symlinked_workspace_folder`, before anything is deleted.
- **Errors.** Every refusal of `/api/plugins*` and `/api/modules/*` is one envelope: `{ "status", "detail", "fields", "plugin_refusal" }`, where `plugin_refusal.code` names the case (`not_approved`, `in_use`, `run_in_progress`, `project_unavailable`, `no_earlier_version`, `plugin_not_enabled`, …).
- **Effective outside a run.** For the routes and host modules, a plugin is on for a project when the app layer, the project's settings and the project's change to every agent (`__all__`) turn it on; agent, flow node and session layers belong to a run. For the app scope only the app layer counts. A second plugin that names a host module another installed plugin already names is not compatible.

### 6.11 Planned First-Party Plugins
- **`knowledge`** (EPC-010): `plugins/graph-rag/` is planned to move to `plugins/knowledge/` with the plugin id `knowledge` (nothing was released under the old id). It adds incremental re-indexing by file hash, ranked and budgeted retrieval, optional vector retrieval through the **user's own** embedding endpoint and vector database (env var names only; Prometheon installs, hosts and stores none of it), and the Brain (state and notes written under the `brain_write` grant, with history and undo).
- **`prompt-lab`** (EPC-014): versioned prompts, experiments behind a stated and confirmed run count, side-by-side scoring, and improvement proposals as diffs to accept, edit or refuse. It is a host module, which community plugins cannot be. A running experiment holds the plugin, so an uninstall is refused until it ends; every CLI start counts against the confirmed run count; once the plugin is off for the project the experiment starts no further step, and its Cancel stays open for it (a host module's stop routes are the only ones outside the gate).
