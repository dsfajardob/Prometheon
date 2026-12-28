# Prometheon Open Plugin SDK & Authoring Guide

Prometheon supports an open, schema-validated plugin format (`prometheon-plugin.json`) that lets users and the community extend any CLI harness or declarative agent with opt-in **MCP tools**, **agent skills**, **screens drawn from data**, **agent runs** and **improvement proposals**, with zero engine code changes.

## Who owns what

- **Prometheon's team owns the core app and the interfaces in this guide. It owns nothing else.** Plugins, add-ons and mods belong to whoever writes them, and the community is free to write them.
- **Our own plugins are ordinary plugins.** Knowledge and Prompt Lab live outside the core, in their own repositories, and use only what this guide describes. There is no private interface, no code of any plugin inside the daemon or the app, and no back door.
- **The interface is the product.** What the core owes a plugin author is a stable, documented, versioned contract and the safety rails around it. It does not review, host or fix other people's code.
- **The user is told, because we cannot answer for outside code.** Before anything is installed the app shows a notice: who the author is, that the plugin runs programs on this computer as the user, which grants it asks for, and that Prometheon has not reviewed it. Nothing is installed until the user confirms. The user can turn a plugin off or uninstall it from the same place.
- **No marketplace now.** A plugin is installed from a folder the user picks, or from a Git repository the user names at a pinned commit. Zip and tar archives are not read; they may come later. There is no catalog, no signing and no automatic update. One may come later; nothing here depends on it.
- **The core finds plugins in one place only:** the ones the user installed. The app never looks in a folder next to it. Developers who keep the core and their plugins side by side install them through the same public routes, by hand or with a script of their own (§6.12).

> **Status.** Sections 1 to 6 describe what is built. The third-party notice (§6.3), host grants and the host API (§7), and the view kinds and parts added for D-094 (§8) are the agreed contract of **host API 2**: their wire types are in `crates/flow-contracts/src/plugin_host.rs` and `plugin_views.rs`, and the host implements them in Line C step 2, when it also drops host modules and compiled screens and starts reporting `PROMETHEON_HOST_API_VERSION=2`. Agent switches (§6.13) are a contract too: the two switches of today become a plugin's own in a later task.

## 1. Architecture & Core Invariants

Prometheon plugins are governed by five architectural rules:

1. **Opt-In & Zero Overhead When Disabled (HC1 / HC5):** Plugins are declarative packages discovered through `prometheon-plugin.json`. Neither the Rust daemon (`crates/*`) nor the React workbench (`packages/*`) hardcodes plugin names. When a plugin is not installed or is disabled for a project/agent, Prometheon spawns **zero processes**, registers **zero file watchers**, and adds **zero tokens** to agent prompts.
2. **Zero-Credential Policy (HC2):** Plugins **never** collect, store, or proxy API keys, tokens, passwords, or `.env` secrets. A manifest may only declare bare host environment variable **names** in `env_names` (for example `["CONFLUENCE_BASE_URL"]`), inherited directly from the local OS user environment. Any key-shaped value or secret assignment (`KEY=sk-...`) is rejected by Prometheon's secret scanner (`definitions/secret-patterns.json`). `settings_schema` must never ask for credentials.
3. **Strict Workspace Storage Boundary (HC8):** All runtime data produced by a plugin—indexes, caches, and per-run traces—must be written **exclusively** inside `${PROMETHEON_PLUGIN_DATA_DIR}`, which resolves to `<workspace>/.prometheon/plugins/<plugin_id>/` via `WorkspacePaths::plugin_data_dir`. Plugins must never write runtime state into `FLOW_DATA_DIR` (which stores only installed plugin manifests/definitions and app settings) or mutate the user's workspace files unless a tool's explicit purpose is workspace editing.
4. **Host-Native Stdio Transport (No Docker):** Tool-providing plugins run as lightweight local child processes speaking **Model Context Protocol (MCP)** over JSON-RPC 2.0 `stdio`, cleaned up automatically with the run's OS process group / Job Object.
5. **No Plugin Code Inside the Core (D-093, D-094):** A plugin is its own files and its own process. The daemon holds no feature of any plugin and the app loads no interface code of any plugin: every plugin screen is data the host draws (§8), and everything a plugin needs from the host it asks for through the host API (§7), behind grants the user gives.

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
| `author` | `string` | No | Author or organization name. Shown in the third-party notice before install (§6.3); a plugin that states none is shown as having no stated author. Nobody checks it. |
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
Prometheon starts a plugin's `mcp_server` in five ways: as an MCP server of a CLI step (`claude`, `pi`), through the helper (`prometheon-tool plugin …`, for a CLI without MCP or a Code node), for an action the user clicks, for a context provider at run start, and to tell the plugin about its own runs and proposals (a host event, §7.5). One builder in the host gives the same environment in all five ways. The server starts with an empty environment and gets only these variables:

- **The OS baseline:** `PATH`, `HOME`, `TMPDIR`, `TEMP`, `TMP`, `USER`, `LOGNAME`, `LANG`, `LC_ALL`, `LC_CTYPE` (on Windows also `SYSTEMROOT`, `SYSTEMDRIVE`, `WINDIR`, `COMSPEC`, `PATHEXT`, `USERPROFILE`, `APPDATA`, `LOCALAPPDATA`), each with the host's value.
- **The names the plugin declares:** every name in `env_names` and in `permissions.reads_env`, each with the host's value when the host has one. The trust review shows these names; Prometheon never stores a value.
- **The `PROMETHEON_*` set below.** A variable without a value in that context (no run, no session) is not set at all.

| Environment Variable | Example Value | Guarantee & Usage |
| --- | --- | --- |
| `PROMETHEON_PLUGIN_ROOT` | `/Users/alex/.../plugins/graph-rag` | Read-only folder containing `prometheon-plugin.json` and plugin scripts (for a Git plugin, the project's copy, see §6.10). Never write here. |
| `PROMETHEON_WORKSPACE_ROOT` | `/Users/alex/projects/acme-api` | Target project workspace (or isolated Git worktree for the active parallel flow branch). |
| `PROMETHEON_PLUGIN_DATA_DIR` | `<workspace>/.prometheon/plugins/graph-rag` | **Exclusive writable directory** for plugin caches, indexes, and `inspector_trace` JSON files (HC8). Always the project's one data folder, also for a step in a worktree. |
| `PROMETHEON_PLUGIN_SETTINGS_JSON` | `{"note_limit":15,"notes_subdir":"."}` | Effective JSON object merging `settings_schema` defaults with project/agent overrides. |
| `PROMETHEON_HOST_API_VERSION` | `2` | The host's plugin API version (see `host_api`). |
| `PROMETHEON_INVOCATION_KIND` | `work` | `work`, `consult` or `trial` for a step's call; `action` for an action the user clicked; `host_event` when the host tells the plugin about its runs or proposals. |
| `PROMETHEON_RUN_ID` | `run_01j8...` | Active run identifier. For an action: the run the surface it was clicked on shows, when it shows one. Write per-run traces to `${PROMETHEON_PLUGIN_DATA_DIR}/.../${PROMETHEON_RUN_ID}.json`. |
| `PROMETHEON_NODE_ID` | `work` | The flow step the call is for. For an action: the step of the surface it was clicked on, when it has one. |
| `PROMETHEON_AGENT_ID` | `agt_01j8...` | The agent of that step (not set for a Code node). For an action: the agent of the surface it was clicked on, when it has one. |
| `PROMETHEON_SESSION_ID` | `ses_01j8...` | The session, when the run belongs to one. For an action: the session whose view it was clicked in. |
| `PROMETHEON_TURN_ID` | `trn_01j8...` | The session turn, when the run belongs to one. For an action: the turn whose view it was clicked in. |
| `PROMETHEON_HOST_URL` | `http://127.0.0.1:49152/api/plugin-host` | Where the plugin calls the host API (§7.3). Set only for an action and a host event. |
| `PROMETHEON_HOST_TICKET` | *(opaque)* | The ticket of this one call, sent as a bearer token to `PROMETHEON_HOST_URL`. It lives in memory only and ends with the call. Never write it anywhere. Set only for an action and a host event. |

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

### Step 3: Install in Settings → Plugins
Open **Settings → Plugins → Install plugin** in Prometheon:
- **Local Folder:** Browse to `my-glossary-plugin/` using the host folder picker.
- **Git Repository:** Name a Git repository URL (for example `https://github.com/org/prometheon-plugin-glossary`). Prometheon fetches it at a pinned commit and runs no post-install script.

Either way Prometheon first only reads the package: it validates `prometheon-plugin.json`, scans every file for secrets (`definitions/secret-patterns.json`) and shows two things, the **third-party notice** and the **trust review** (§6.3). Nothing is installed until the user confirms both.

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

> This walkthrough describes the plugin that became Knowledge. With D-091 the plugin and this walkthrough move to the plugin's own repository; the core keeps only the starter in [`docs/plugin-template/`](plugin-template/).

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
| `host_api` | `{ "min": n, "max": n }`: the range of the host's plugin API the plugin supports. The host is `2` once it offers §7 and §8 and no longer reads `host_module` and `ui_module`; a plugin that uses the host API or the newer views says `"min": 2`. Outside the range the plugin is listed as not compatible and cannot be turned on. |
| `permissions` | What the plugin declares (below). |
| `contributes.surfaces` | Screens the host draws from data (§6.4). |
| `contributes.actions` | Tools the user runs from a surface by an explicit click (§6.5). |
| `contributes.host_listener` | `{ "tool", "timeout_seconds"? }`: the tool the host calls when a run or a proposal of this plugin changes (§7.5). |
| `contributes.agent_switches` | Yes-or-no switches the plugin adds to every agent (§6.13). |
| `contributes.context_providers` | Tools the host may call at run start to pin context into a prompt (§6.5). |
| `contributes.data_globs` | The JSON files under the plugin's data folder the host may read for surfaces (`*`, `?` and `**` patterns). |
| `contributes.agents` / `flows` / `session_templates` | Contributed definitions (§6.6). |
| `settings_schema[]` additions | `scopes` (`app`, `project`, `agent`: where the setting can be changed; every scope when missing) and `permission: true` (a setting that requires a `default_value`, its safe value: it starts there and is forced to it on consult and trial runs). |

`permissions` holds lists of plain tokens and relative paths: `runs` (program names), `reads_env` (environment variable **names**, passed to the server like `env_names`), `writes` (named workspace folders besides the plugin's own data folder), `network_hosts`, `uses_grants` (the host grants it asks for, by token: `runs.start`, `records.read` and `definitions.propose` of §7.2) and `spends_quota` (it starts CLI runs). The two older tokens `brain_write` and `knowledge_enabled` in `uses_grants` are agent switches, not host grants (§6.13). Declaring is not enforcing, and asking for a grant gives none: these are what the user reads and approves in the trust review (§6.3), and a host grant is given by the user afterwards (§7.2). The server's environment holds only the OS baseline, the names it declares and the `PROMETHEON_*` set (section 3).

### 6.3 The Third-Party Notice and the Trust Review
**The notice comes first.** A plugin is someone else's program. Before anything is installed, the preview carries a notice (`PluginPreview.notice`) and the app shows it in plain words:

- **who made it:** the plugin's name, version and the author its manifest states. A manifest that states none can still be installed; the notice then says "no stated author";
- **it runs programs on this computer, as you:** the command lines listed;
- **what it asks for:** each host grant it requests, in words. `runs.start`: it can ask to start agent runs, which spend your own CLI subscriptions. `records.read`: it can read this project's sessions and past runs, through the runs it starts. `definitions.propose`: it can propose changes to your agents and flows. Installing gives none of them;
- **Prometheon has not reviewed it** and cannot answer for what it does.

The texts the notice shows are held short and plain, because the notice is what the user trusts: the name, the version, the author and the homepage are each at most 200 characters, with no control character, no hidden or bidirectional override character (ZWNJ and ZWJ stay allowed for scripts and emoji) and nothing that looks like a credential. The same plain-text check and 200-character cap apply to `mcp_server.command`, each entry of `mcp_server.args` and each token the trust review shows (`permissions.runs`, `permissions.writes`, `permissions.network_hosts` and tool names); the whole `mcp_server` command line (`command` and `args` joined by spaces) is at most 1,000 characters. A manifest that breaks any of these is refused before any notice is shown.

The user must confirm. The install request carries the notice's hash (`confirmed_notice_hash`) beside the review's; without it, or when the notice changed since it was shown, the install is refused with `notice_not_confirmed` and nothing is written. The hash covers every fact of the notice, the version included: a confirmed hash is for one version of one plugin, so **every update shows the notice again**, with what changed since (another author, other programs, other grants). A plugin installed before the notice existed is listed as needing approval until the user confirms it. Diagnostics lists every installed plugin with its author, where it came from, whether it is on and the grants it holds, so a problem report shows when outside code is involved.

**Then the trust review.** Install previews the package first: it reads every file (no symlinks, special files or nested `.git`; at most 5,000 files, 10 MB a file, 50 MB in all), scans for secrets, validates the manifest and builds the trust review from the manifest and the scanned files. The user approves the review; its hash is kept with the install. The review lists, in plain sentences: the commands it runs (the MCP server's command line and `permissions.runs`), the scripts and programs in its folder, what it offers (tools for agents, a skill, commands, traces), the tools its actions, context providers and host listener call, the definitions it adds, the skill file, the data files it reads, the environment variable names it reads, where it writes, the hosts it says it contacts, the app grants it uses, permission settings with their safe values, and whether it spends CLI quota. An update whose review widens any of these needs a new approval; a local folder whose files no longer hash to the approved content stops being effective until it is approved again.

### 6.4 Surfaces
**No UI code from a plugin is ever loaded** (D-071, D-094): no iframe, no remote module, no script evaluated from a plugin folder, and no screen of any plugin compiled into the app. A surface is data: `{ "id", "title", "slot", "view", "data_file", "session_view"?, "actions"? }`. The plugin writes `data_file` as JSON in its data folder (it must match a `data_globs` pattern), and the host reads it with a `GET` that never starts the plugin and draws it.

- **Slots:** `app_page`, `project_section`, `session_view_section` (with `session_view`, one of the nine session views), `inspector_panel`, `agent_section`. A slot this app does not know makes the plugin not compatible.
- **Where it is drawn.** `data_file` may hold `{run_id}`, `{node_id}`, `{session_id}`, `{turn_id}` and `{agent_id}`: the host puts in the id of the place the surface is drawn in (`reviews/{session_id}.json` in a session view, `paths/{run_id}.json` in the inspector). An id is letters, digits, `-` and `_` only. Where the place has no such id, or the file does not exist yet, the host draws the surface's title, its actions and an empty state.
- **Views.** `kind` tags the JSON: `table`, `key_value`, `cards`, `text`, `diff`, `trace`, `graph`, `form`, `matrix`, `stack`, `runs` and `proposals`. §8 is the reference for each kind and its parts. The surface's `view` names the kind its file starts with; a `stack` holds several. Every declared view fills the slot it is given and assumes no navigation model (`sidebar`, `topbar`, `dock`, or `rail`) or side.
- `actions` names the actions (by id) offered on the surface. If a plugin needs a view the host cannot draw, the view kind is added to the host for every plugin, never loaded from the plugin.

### 6.5 Actions, Context Providers and the Helper
The host starts a plugin's server only in these cases (D-078), each bounded (30 s by default, `timeout_seconds` up to 600 s for an action, 1 MiB of output on stdout and stderr together), run in its own process group (a Job Object on Windows) and ended as a whole tree:

- **As an MCP server of a CLI step** (`claude`, `pi`): at most one plugin server per step.
- **An action:** `{ "id", "label", "tool", "description"?, "timeout_seconds"?, "arguments"?, "open_arguments"?, "presents"? }`. `POST /api/plugins/{id}/actions/{action}` runs it once, on an explicit click: arguments are checked against `arguments` (the same field shapes as `settings_schema`; defaults fill what is missing), and each call is logged in `actions.log.jsonl` in the data folder. `PROMETHEON_INVOCATION_KIND` is `action`. An action with `"open_arguments": true` takes any JSON object (the values of a declared form, or the arguments a row or a cell gives it): the host checks only its size (256 KiB) and scans it for secrets, the form's rules are checked where the form is drawn, and the tool checks the rest. The request also says where the click happened (`scope`), which reaches the server as the `PROMETHEON_*_ID` variables of section 3. What the tool answers is in §8.5; `presents` (`drawer`, `dialog` or `inline`) says where the host draws a view it answers with. Only an action's call can ask the host to start runs (§7).
- **A context provider:** `{ "id", "label", "tool", "max_tokens"? }`. Called at run start only for agents or steps that opted into it, with `{ "query", "token_budget", "workspace" }`; the text it answers is cut to `max_tokens` (2,000 when missing) and shown as a prompt source of its own.
- **The helper form of tools:** a CLI without MCP and a Code node call a tool of a plugin that is on for that node as `prometheon-tool plugin <plugin_id> <tool> '<json>'`, bounded and logged as a tool call. A CLI without MCP is told the helper form of each tool in one generated paragraph.
- **A host event:** the plugin's `host_listener` tool, called after the user confirmed a batch of its runs, after each of those runs ended, and when the user settled one of its proposals (§7.5). `PROMETHEON_INVOCATION_KIND` is `host_event`.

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
- **No UI code**, for any plugin, ours included (§6.4). A screen is declared views.
- **No host module**, for any plugin, ours included. `host_module` and `ui_module` are gone from the manifest: a manifest that names one is not compatible with host API 2.
- **No way to write a definition.** A plugin proposes; only the user's acceptance writes (§7.6).
- **No run without the user's confirmation** of its count, and no run in the user's own files or branches (§7.4).
- **No registry yet:** no community listing, signing or automatic updates. Install is from a local folder or a Git URL at a pinned commit. Zip and tar archives are not read; they may come later.
- **No lookup outside the install path:** the host never searches a folder beside the app for plugins.
- **No table of its own in a workspace store** and no file outside the plugin's data folder (D-074). The host keeps its own records of what a plugin asked for (its run batches and its proposals) in the project's store, in tables that belong to the host and are the same for every plugin; a plugin reads them only through §7.

### 6.9 Rules for Authors
- **Install and trust** (D-075, D-080): from a local folder or a Git URL at a pinned commit, after the third-party notice and the trust review (§6.3). The previous pin is kept for rollback; uninstalling shows the plugin's data folder before deleting it.
- **Enablement layers** (D-076): installed plugins are off; the app, a project, an agent, a flow node or a session can turn one on, and the deciding layer is shown. Plugins are managed in **Settings → Plugins** (which replaces the Library and Project Settings paths named in section 4, steps 3–4).
- **Run environment:** section 3 lists every variable the server gets; it is the same for an MCP-wired server, the helper, an action and a context provider.
- **Data:** write only under `PROMETHEON_PLUGIN_DATA_DIR`; no plugin adds a table to a workspace store (D-074).

### 6.10 How the Host Runs a Plugin
- **Where the tools reach a step.** A CLI with MCP support (`claude`, `pi`) gets the plugin as an MCP server: at most one plugin server per step (the first by plugin id; the run notes each one left out). CLIs without MCP and Code nodes reach a plugin's tools through the helper: `prometheon-tool plugin <plugin id> <tool> '<json>'` calls one tool of a plugin that is on for that node, bounded and logged as a tool call. A CLI without MCP is told the helper form of each tool in one generated paragraph.
- **Routes.** `POST /api/plugins/{id}/actions/{action}` runs a declared action, `GET /api/plugins/{id}/data/{path}` reads a declared data file, and `GET /api/plugins/{id}/traces` lists the `inspector_trace` files by run and node, each only for a project where the plugin is on. `GET /api/plugins/scopes?project_id=<id>[&agent_id=<id>]` is read-only: each installed plugin's effective state for that project (and agent) with the layer that decided it and each layer's own change. A `GET` never starts the plugin. The `commands` capability is accepted in a manifest, but no panel reads it yet (`PLUGUI-05`).
- **Worktrees.** A node that works in a Git worktree gives the plugin that worktree as `PROMETHEON_WORKSPACE_ROOT`, through its MCP server and through the helper alike, while `PROMETHEON_PLUGIN_DATA_DIR` stays the project's one data folder.
- **Git plugins get a copy in each project.** A Git plugin runs from `<workspace>/.prometheon/library/<source>/`, a copy at the approved commit. The copy is made when the plugin is turned on for that project, when it is turned on for the app (in every known project that inherits it; the answer is `200` with `copy_failures` naming any project where that failed, else `204`), when a project is added while the plugin is on for the app (in the background, logged on failure), and by an update or a roll back (in every project where the plugin is on or that has a copy). Git never runs inside an existing copy: the pinned commit is fetched fresh into `library/.tmp-<id>` (hooks off, no Git configuration from the environment, `--` before the URL), its HEAD and content hash are checked there, and it replaces the old copy, which is deleted only when it is the project's own real folder with a real `.git` folder. A plain folder, a `.git` file pointing elsewhere or a link there is refused and nothing is deleted; a symlinked `.prometheon` or `.prometheon/library` answers `409 symlinked_workspace_folder`. A copy already at the approved pin is kept. During an update or a roll back, a project whose copy exists while a run or a call holds the plugin is left as it is and listed in `copy_failures` ("in use by a run"). Until a project has its copy, the plugin list shows it there as needing approval, "not fetched into this project yet", and a run that would use it says so in a run note.
- **When a change takes effect.** Once a change is accepted (turning a plugin off at app level, uninstalling, updating and rolling back first pass the in-use check of §6.6, and are refused while its contributions are still named), turning it off at any layer, or changing its files (a local folder's content no longer has the approved hash) takes effect at the plugin's next call: every helper call, action, host event and context provider call, every host API call, and the launch of every later step or round, checks again that the plugin is installed, listed On or Off (not changed, not incompatible), and still turned on by the current app and project layers with the run's saved agent and flow node layers. A refused launch starts the step without the plugin's server and adds a run note. A plugin server that is already running keeps running until its step ends; **Stop** cuts it immediately.
- **Uninstall.** `DELETE /api/plugins/{id}` (add `?delete_data=true` to also delete `<workspace>/.prometheon/plugins/<id>/` in every project; `GET /api/plugins/{id}/data-usage` shows the sizes first) answers `409 in_use` while anything the in-use check of §6.6 finds still uses the plugin, and `409 run_in_progress` while a run is going or anything holds the plugin: a run that uses it, an open batch of its runs (§7.4), an action, a context provider, a helper call or a host event. The read-only checks come first; the uninstall then claims the plugin, so nothing can take a new hold until it ends (an action started meanwhile answers `409 run_in_progress`, and a run started meanwhile goes without the plugin and says so). Each project's folders are deleted under that project's write lock; a project that cannot be opened answers `409 project_unavailable`, and a symlinked `.prometheon` folder answers `409 symlinked_workspace_folder`, before anything is deleted. An uninstall ends every grant the user gave the plugin (§7.2). It keeps the host's own records of the plugin's run batches and proposals, with or without `delete_data`: they are the project's record of what ran and what was changed.
- **Errors.** Every refusal of `/api/plugins*` is one envelope: `{ "status", "detail", "fields", "plugin_refusal" }`, where `plugin_refusal.code` names the case (`not_approved`, `in_use`, `run_in_progress`, `project_unavailable`, `no_earlier_version`, `plugin_not_enabled`, `notice_not_confirmed`, `grant_not_requested`, …). A refusal about a run batch or a proposal is `{ "code": "host", "refusal": { "code": … } }` with the codes of §7.8.
- **Effective outside a run.** For the routes and the host API, a plugin is on for a project when the app layer, the project's settings and the project's change to every agent (`__all__`) turn it on; agent, flow node and session layers belong to a run. For the app scope only the app layer counts.

### 6.11 Prometheon's Own Plugins
Knowledge (linked notes, ranked and budgeted retrieval, optional vector retrieval through the **user's own** endpoint, and the Brain) and Prompt Lab (experiments behind a confirmed run count, side-by-side scoring, and improvement proposals as diffs) are written by Prometheon's team and are plugins like any other. Each lives in its own repository, is installed like any plugin, shows the same notice and uses only this guide: declared views for its screens (§8) and, for Prompt Lab, the host API for its runs and proposals (§7). Neither is part of the core, and the core's tests know neither.

### 6.12 Developing a Plugin Next to the Core
The app never reads a sibling folder, in development either. What a developer can do is install through the public routes without a screen, because every value an install needs comes from its preview:

1. `GET /api/plugins` lists what is installed.
2. `POST /api/plugins/preview` with `{ "source": { "kind": "local_folder", "path" } }` answers the manifest, `review_hash`, `pin` and `notice`.
3. **A new id:** `POST /api/plugins/install` with the same `source`, `approved_review_hash`, `expected_pin` and `confirmed_notice_hash` (the notice's `notice_hash`).
4. **An installed id:** `POST /api/plugins/{id}/update` with `{ "apply": false }` answers `from_pin`, `to_pin`, `review_hash` and, when it has not been confirmed yet or changed, the `notice`. Equal pins with no `notice` mean nothing changed (an installed plugin whose notice has not been confirmed yet answers equal pins with a `notice`, and applying confirms it). Otherwise send `{ "apply": true, "approved_review_hash", "expected_pin": <to_pin>, "confirmed_notice_hash" }`. This is also how a local folder whose files changed is approved again.
5. Turning the plugin on (`PUT /api/plugins/{id}/enablement`) and giving a grant (`PUT /api/plugins/{id}/grants`) stay separate, explicit calls.

An update can be refused while something uses the plugin (`in_use`, `run_in_progress`, §6.10); a script tries again later.

Prometheon's own development setup does exactly this. The core's repository has a dev-only script, `scripts/dev/sync-extensions.mjs`, that installs the plugins, language packs and themes kept in folders beside the core into the **development** instance when it starts, and again when a folder changed. It is not part of the product and nothing in the app calls it. A script that confirms a notice does so for the developer who ran it, on an instance that developer already controls; the notice exists for people who install through the app.

### 6.13 Agent Switches
Some plugins need one yes-or-no answer per agent: may this agent write notes, does it get the project's knowledge. The core used to know two such switches by name (`brain_write`, `knowledge_enabled`). They become the plugin's own, declared in its manifest, so the core holds no plugin's words:

```json
"contributes": {
  "agent_switches": [
    { "id": "brain_write", "label": "Write notes", "description": "May add notes to the Brain.", "writes": true },
    { "id": "knowledge_enabled", "label": "Use the project's knowledge", "default_on": true }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `id` | 1 to 64 of `a-z 0-9 _`, unique in the plugin. |
| `label`, `description` | What the agent editor writes beside the switch. |
| `default_on` | What holds when nobody set it. Off when missing. |
| `writes` | Turning it on lets an agent change something that lasts. The host then holds it **off** wherever work is not real, whatever was set: a consult, a trial run, a run a plugin started, and a step of an imported flow the user has not approved yet. |

A plugin declares at most 8 switches. While the plugin is on, the host:

- draws each switch in the agent editor, and lets a flow step, a project and a session change it, like any agent setting (the most specific one wins), stored in `PluginOverride::switches` (`plugins.<plugin_id>.switches.<switch_id>`);
- hands the result to the plugin's server as `PROMETHEON_AGENT_SWITCHES_JSON`, one object from switch id to `true` or `false`, holding only this plugin's switches;
- keeps or cuts the parts of the plugin's skill text wrapped in `<!-- prometheon:switch:<id> -->` … `<!-- /prometheon:switch:<id> -->` (and still reads legacy `<!-- prometheon:grant:<id> -->` … `<!-- /prometheon:grant:<id> -->` markers).

What a switch means is the plugin's business. The host stores and delivers a boolean and nothing more. A switch is not a host grant: it asks nothing of the host, and the user sets it per agent, not per plugin.

## 7. The Host API (host API 2, D-093)

The host does three things for a plugin that a plugin cannot do for itself, each only after the user allowed it:

1. **start agent runs**, in batches the user confirms, and hand back their results;
2. **put the project's records in front of those runs** (a session's record, a past invocation's input);
3. **keep a proposed change to an agent or a flow** for the user to accept, edit or refuse.

It is the same for every plugin. There is nothing else: no host module, no route of a plugin's own, no way into the host's database.

### 7.1 The rules, and what they bind
- **Nothing starts before the user confirms a stated run count** (D-088). The host works out the count and the estimate, the host shows them, and the user answers in the host's own card. A plugin cannot confirm for the user.
- **A run never touches the user's files or branches.** Every run is a trial run: one agent, one input, in a scratch repository under the project's `.prometheon/`.
- **A plugin never writes a definition.** It proposes one setting; only the user's acceptance writes it, as a version that one click takes back.
- **Runs obey the usual limits.** Each takes a place in the run pool, waits out a CLI's limit hold, and stops on Emergency Stop.
- **Everything is listed under the plugin:** its batches, its runs and its proposals, for the user to see and stop.
- **Scores stay apart** (D-089): the host never blends a plugin's scores into one number (§8.4).
- **No credentials** (hard constraint 2): every text a plugin sends is scanned, and a credential-shaped value is refused.

**What these rules bind.** They bind a plugin that plays by this guide, and an agent that acts through one: an agent can never make a plugin start runs, give itself a grant or accept its own proposal. They are not a wall against a plugin's own program. A plugin runs on this computer as the user, and the app's own routes take no credential, so a plugin that means harm could call them, the user's confirm and accept among them. That cannot be closed from inside the app. It is why the notice before install says what it says (§6.3): installing a plugin is trusting its author with this computer.

### 7.2 Grants
| Grant | What the user allows | What it costs |
| --- | --- | --- |
| `runs.start` | The plugin may ask to start agent runs. Each batch still needs the user's confirmation. | Each run spends the user's own CLI subscription. |
| `records.read` | A run the plugin starts may be given a record of this project as input: a finished session's record, or the input of a past invocation. The agent reads it, and the plugin reads what the agent answers, so **this is the grant that lets a plugin see the project's records.** It is worth nothing without `runs.start`. | What is in those records leaves the host's hands: the plugin can keep it in its data folder. |
| `definitions.propose` | The plugin may read the settings a proposal can change and propose changes to them. Each proposal still needs the user's acceptance. | Nothing until the user accepts. |

With `runs.start` alone a plugin's runs read only the texts the plugin wrote itself and the outputs of its own earlier runs.

A plugin asks for a grant by naming its token in `permissions.uses_grants`. The notice at install lists what it asks for (§6.3). **Installing gives none.** The user gives each grant in **Settings → Plugins**, on the plugin's own page, for the whole app or for one project, and can take it back there at any time. A project's answer wins over the app's, either way: a project can refuse what the app allows, and allow what the app leaves unanswered. A grant the manifest does not ask for cannot be given (`grant_not_requested`). Taking `runs.start` back stops the plugin's open batches after the run that is going.

**Where the answers are kept.** On the plugin's installed record, in the app's own data folder: the answers for the whole app, and the answers of each project by that project's id. Never in a project's folder. So:

- a project folder that is copied, cloned or shared carries no grant, and neither an agent nor anyone else can give one by editing a file of the workspace;
- uninstalling a plugin ends every answer. A plugin installed later under the same id starts with none;
- an update that asks for a new grant has no answer for it, and the answers to grants it no longer asks for are dropped.

`GET /api/plugins/{id}/grants?project_id=<id>` reads a `PluginGrantsView` (requested, the app's answers, the project's, and what holds); `PUT /api/plugins/{id}/grants` takes `{ "scope": { "kind": "app" } | { "kind": "project", "project_id" }, "grants": [{ "grant", "allowed" }] }` (a `PluginGrantScope`: a project is named by its id, not by its folder as when a plugin is turned on) and replaces that scope's answers. A grant left out is not decided there.

### 7.3 Calling the host
The host starts a plugin's server in the cases of §6.5. In two of them, **an action the user clicked** and **a host event**, the server's environment holds:

- `PROMETHEON_HOST_URL`: a loopback URL of this app;
- `PROMETHEON_HOST_TICKET`: a ticket for this one call.

The plugin posts JSON to that URL with the ticket as a bearer token and reads JSON back:

```js
async function host(method, params = {}) {
  const response = await fetch(process.env.PROMETHEON_HOST_URL, {
    method: 'POST',
    headers: {
      'content-type': 'application/json',
      authorization: `Bearer ${process.env.PROMETHEON_HOST_TICKET}`,
    },
    body: JSON.stringify({ method, params }),
  });
  const answer = await response.json();          // { answer: "batch" | … | "refused", value: … }
  if (answer.answer === 'refused') throw new Error(answer.value.code);
  return answer.value;
}
```

A plugin written as a shell script calls the same thing through the helper, which reads the two variables and takes the call on its standard input: `echo '{"method":"runs.list","params":{}}' | prometheon-tool host`. (A short call may also be passed as one argument; a run's input can be larger than an argument may be.)

- The ticket names the plugin and the project, so no call carries either, and a plugin can only ever see its own batches and proposals in that project.
- The ticket is at least 128 random bits. It lives in the host's memory, is never written to a log, a record or an event, and ends when the call that got it ends (600 s at most). A server started for an agent's step, through the helper for an agent, or for a context provider gets no ticket: **an agent can never make a plugin start runs.**
- What a ticket allows depends on the call it was made for:

  | The call | Allowed |
  | --- | --- |
  | An action the user clicked | Every method but `runs.add`. |
  | `batch_confirmed`, `run_ended` | Every method but `runs.request`; `runs.add` for that batch only. |
  | `batch_ended`, `proposal_settled` | Every method but `runs.request` and `runs.add`. |

- The body is always a `PluginHostAnswer`. Read `answer`, not the HTTP status.

### 7.4 Runs
**The life of a batch:**

1. In an action, the plugin calls `runs.request` with a title, the runs in order, the follow-up runs it reserves, and its limits. Nothing starts. The answer is the batch in the state `awaiting_confirmation`, with the host's **preflight**: how many runs, on which CLI and plan, how many of them keep an edit or a shell tool, how many read a record of the project, the estimated tokens and cost, and any limit the estimate already passes.
2. The host shows that to the user, in the plugin's own `runs` view (§8.2) and under **Needs you** on Home. The user confirms the count, or declines. A batch nobody answers within an hour is dropped. If anything changed since the figures were shown, the confirmation is refused (`preflight_changed`, with the current hash), and the app reads the batch again and shows the fresh figures.
3. Once confirmed, the host runs the batch **one run after the other**, in order. After each run it calls the plugin's host listener (§7.5) and waits for it before it starts the next.
4. In that call the plugin may add follow-up runs (`runs.add`) out of what it reserved, such as a judge run over two outputs that now exist. Only out of what it reserved (below).
5. The batch ends `finished` (every run ran; some may have failed), or `stopped` with the reason: a limit was reached, the user cancelled, the plugin was turned off or lost its grant, the plugin cancelled, or the app stopped.

**One run** (`PluginRunSpec`):

| Field | Meaning |
| --- | --- |
| `key` | The plugin's own name for the run, unique in its batch: 1 to 64 of `A-Z a-z 0-9 . _ - : /` (`case_2/variant_b`). |
| `label` | What the user reads in the list of runs. |
| `agent_id` | An agent the user has: shipped, their own, the project's or one a plugin contributes. Never a command line. |
| `flow_node` | `{ "flow_id", "node_id" }`: run as that agent node of a flow, with the node's own settings. |
| `input` | The parts of the input, joined in order (below). |
| `system_prompt`, `main_prompt` | Replace the agent's own for this run. `main_prompt` replaces the node's task with `flow_node`. |
| `model`, `effort` | A model id and an effort id of the agent's CLI, checked like the agent's own. |
| `tools` | `agent` (as the agent is set up), `read_only` (no edit, shell, web or library items) or `none` (no file tools where the CLI can turn reading off; the preflight says where it cannot). |
| `plugins` | Plugins this run turns on or off, by id. A run can turn on only a plugin that is on for the project. |

**Input parts.** A plugin has no way into the host's records. It names a record, and the host fills it in for the agent:

| `kind` | The host puts in | Needs |
| --- | --- | --- |
| `text` | The `text`, as written. | |
| `recorded_invocation` | The recorded input of a past invocation of this project (`invocation_id`, as a form's `invocation` field picks it). | `records.read` |
| `session_record` | The record of a finished session of this project (`session_id`), as the host writes it for an agent to read: its turns, steps, outcomes and usage. | `records.read` |
| `run_output` | The output of an earlier run of the same batch (`key`). | |

A run that names a record without the `records.read` grant is refused (`grant_missing`, naming `records.read`), and so is its whole call. This guide does not promise that a plugin never sees a record: an agent that was given one can repeat it in its output, and the plugin reads that output. `records.read` is the user's yes to exactly that, and the confirmation says how many runs of a batch read records.

**Follow-up runs are held to their reservation.** A reservation (`follow_ups: [{ "agent_id", "model"?, "tools"?, "flow_node"?, "runs", "reads_records"?, "label"? }]`) is part of what the user confirmed: so many more runs of that agent, on that model, with those tools. `runs.add` takes a run only when it states the same `agent_id`, `model`, `tools` and `flow_node` as a reservation of its batch that still has runs left, and takes one run off it. A run that names a record matches only a reservation with `"reads_records": true` (which needs `records.read` at the request and is counted in `runs_reading_records`), and a follow-up run carries no `plugins` changes. Any other run is refused with `not_reserved`, and no run of that call is added. A missing `model` means the agent's own model and matches only a run that names none. The batch lists what is left of each reservation (`follow_ups_left`). A plugin that wants runs on another agent, another model or with other tools asks for a new batch, which the user confirms.

**Limits** (`PluginRunLimits`), confirmed with the batch and never passed: `max_runs` (required), `max_tokens`, `max_cost_usd`, `run_timeout_secs`. **Every CLI start counts** against `max_runs`: a follow-up run, and a run started again after a limit hold. When a run fails while its CLI is held, the batch is `paused` and goes on by itself once the hold clears. Tokens and cost in the preflight are estimates; when a limit is reached during the batch, the runs left are `skipped` with that reason.

**Bounds the host sets**, whatever a plugin asks: at most 200 runs in a batch, follow-ups included; one batch per plugin and project waiting or running at a time; 1 MiB of input for a run; 1 MiB of output handed back (a longer one is cut and marked `truncated`).

**While a batch is open** the plugin cannot be uninstalled, and the user's cancel always works, also after the plugin was turned off. Each run is an ordinary trial run of the project, marked with the plugin, its batch and its key.

### 7.5 The host listener
A plugin that starts runs or proposes changes declares the tool the host tells about them:

```json
"contributes": { "host_listener": { "tool": "on_host_event", "timeout_seconds": 60 } }
```

The host calls it with one `PluginHostEvent` as the tool's arguments:

| `event` | When | Holds |
| --- | --- | --- |
| `batch_confirmed` | The user confirmed; the first run starts after this call. | `batch` |
| `run_ended` | One run reached its end. | `batch_id`, `group`, `run` (state, usage, duration, output check), and `output` when it succeeded |
| `batch_ended` | The batch finished, was stopped or was declined. Nothing follows. | `batch` |
| `proposal_settled` | The user accepted, refused or undid a proposal. | `proposal` |

The call is bounded like an action (30 s when not stated, 600 s at most) and holds a ticket, so the plugin can record the result in its data files, read `runs.get` and propose with `definitions.propose`; in `batch_confirmed` and `run_ended` it can also add follow-ups to that batch with `runs.add` (§7.3). It cannot ask for a new batch: a batch always starts from a click. After the call the host tells the app the plugin's data may have changed, and its surfaces read their files again. A listener that fails or times out is noted on the batch, and the batch goes on.

A plugin without a listener still works: it reads `runs.list` the next time the user clicks one of its actions.

### 7.6 Proposals
A proposal changes **one setting of one agent or flow**, and nothing else can be proposed: no command line, no tool permission, no environment name, no new definition.

| Target `kind` | The setting |
| --- | --- |
| `agent_system_prompt`, `agent_main_prompt` | An agent's prompts (`agent_id`). |
| `flow_node_task` | The task of one agent node of a flow (`flow_id`, `node_id`). |
| `talk_line` | What the agents of one talk line talk about (`flow_id`, `talk_line_id`). |
| `agent_model`, `agent_effort` | An agent's model id or effort id. |
| `limit` | A whole number: an agent's `agent_timeout_secs`, `agent_max_turns` or `agent_max_consults`, a loop's `loop_max_iterations` (its rounds), or a talk line's `talk_line_max_messages`. |

- `definitions.settings` reads those settings as saved now (`PluginDefinitionSetting`: the target, the definition's name, the value, its revision), for the agents and flows named, or those of one session. It is the only way a plugin reads a definition.
- `definitions.propose` sends the target, the proposed value, the reason, and optionally a `group` of the plugin's own, the evidence (a session, runs, a note), the agent whose words it is, and `expected_before`. The host reads the value now as `before`, writes the diff itself, checks the value like the same setting of an agent, and keeps the proposal `pending`. When the setting no longer holds `expected_before`, the proposal is refused as stale (`target_changed`).
- **Only the user settles it**, on the host's own card (the `proposals` view, §8.2): accept as proposed, accept after editing the value, or refuse. Accepting writes the definition as a new version of its history; for a shipped or contributed definition that is the user's own copy, as with any edit. A proposal whose setting changed in the meantime cannot be accepted any more (`target_changed`).
- **Undo** writes the value before back as another version, and only while the proposal's change is still the one in place: the setting must still hold the value the acceptance wrote (`applied`). Once the user edited the setting by hand, or accepted another proposal on it, undo is refused with `target_changed` and nothing is written, so an undo never throws away a later change. The definition's own history can still take any version back.
- **A definition of the whole app is changed for every project.** The card says so (`app_wide`) when the agent or flow is not the project's own.
- After acceptance the host shows what the work around that setting did before and after (runs, successes, refused outputs, stuck runs, fallback moves), each count on its own and none below a minimum number of runs.
- A plugin holds at most 100 pending proposals in a project; a proposed value and a reason are at most 256 KiB each.

Even a click in the plugin's own view goes this way: a button "Use this variant" is an action whose tool calls `definitions.propose`, and the user accepts on the host's card.

### 7.7 Methods
| `method` | `params` | Answers `answer` | Needs |
| --- | --- | --- | --- |
| `runs.request` | `PluginRunBatchRequest` | `batch` | `runs.start`, and `records.read` when a run names a record or a reservation reads records; only in an action |
| `runs.add` | `{ "batch_id", "runs" }` | `batch` | `runs.start`, and `records.read` when a run names a record; only in `batch_confirmed` or `run_ended` of that batch; each run must match a reservation |
| `runs.get` | `{ "batch_id" }` | `batch` | |
| `runs.list` | `{ "group"? }` | `batches`, newest first | |
| `runs.output` | `{ "batch_id", "key" }` | `output` | |
| `runs.cancel` | `{ "batch_id" }` | `batch` | |
| `definitions.settings` | `PluginDefinitionQuery` | `settings` | `definitions.propose` |
| `definitions.propose` | `PluginProposalRequest` | `proposal` | `definitions.propose` |
| `definitions.proposals` | `{ "group"? }` | `proposals`, newest first | |

Reading and cancelling need no grant: they only concern what the plugin already started.

### 7.8 Refusals
`{ "answer": "refused", "value": { "code": … } }`:

| `code` | Meaning |
| --- | --- |
| `ticket_refused` | No ticket, an unknown one, or one whose call has ended. |
| `plugin_not_enabled` | The plugin is not installed, approved and on for this project. |
| `grant_missing` | The user has not given `grant` here. A run that names a record needs `records.read` besides `runs.start`. |
| `wrong_caller` | The call is allowed only in an action, or only in the batch's own host event. |
| `invalid` | The request does not fit: `field` names what, `reason` says why. |
| `secret_found` | A text looks like a credential: `field`, `pattern_id`. |
| `too_many_runs` | More runs than allowed or left: `asked`, `allowed`. |
| `not_reserved` | A follow-up run matches no reservation of its batch with runs left (the same agent, model, tools and flow node; a record only where the reservation reads records; no `plugins` changes): `key` names the run. No run of the call was added. |
| `batch_open` | The plugin already has a batch open in this project: `batch_id`. |
| `unknown_batch`, `unknown_run`, `unknown_proposal`, `unknown_target` | Nothing of this plugin has that id here; the setting does not exist. |
| `batch_state`, `proposal_state` | It is not in the state the request needs: `status`. |
| `preflight_changed` | The figures changed since the user saw them. `preflight_hash` is the current one; read the batch again for the figures. |
| `over_limits` | The batch would pass these `limits` as estimated. |
| `agent_not_runnable` | The agent does not exist here, is not a CLI agent, or belongs to a plugin that is off. |
| `target_changed` | The setting no longer holds the value the request rests on: the proposal's `before` when it is proposed or accepted, its `applied` when it is undone. Nothing was written. |
| `too_many_pending` | 100 proposals of this plugin already wait. |

### 7.9 The user's routes
These are the app's, not the plugin's. Each takes the project (`project_id`) and answers the one error envelope on a refusal.

| Route | Body → answer |
| --- | --- |
| `POST /api/plugin-host` | The plugin's own door (§7.3): `PluginHostCall` → `PluginHostAnswer`, with the ticket. |
| `GET /api/plugins/{id}/run-batches` | `?project_id&group&open_only` → `PluginRunBatchesResponse` |
| `GET /api/plugin-run-batches` | The same for every plugin (Home, **Needs you**). |
| `GET /api/plugins/{id}/run-batches/{batch}` | → `PluginRunBatchView` |
| `POST /api/plugins/{id}/run-batches/{batch}/confirm` | `{ "project_id", "confirmed_preflight_hash" }` → `PluginRunBatchView` |
| `POST /api/plugins/{id}/run-batches/{batch}/decline` | `{ "project_id" }` → `PluginRunBatchView` |
| `POST /api/plugins/{id}/run-batches/{batch}/cancel` | `{ "project_id" }` → `PluginRunBatchView`. Answers also while the plugin is off. |
| `GET /api/plugins/{id}/run-batches/{batch}/output` | `?project_id&key` → `PluginRunOutput` |
| `GET /api/plugins/{id}/run-batches/{batch}/ws` | A stream of `PluginRunBatchEvent` while the batch is open. |
| `GET /api/plugins/{id}/proposals` | `?project_id&group&status` → `PluginProposalsResponse` (each with its impact) |
| `GET /api/plugin-proposals` | The same for every plugin. |
| `POST /api/plugins/{id}/proposals/{proposal}/accept` | `{ "project_id", "edited_value"? }` → `PluginProposalView` |
| `POST /api/plugins/{id}/proposals/{proposal}/refuse` | `{ "project_id" }` → `PluginProposalView` |
| `POST /api/plugins/{id}/proposals/{proposal}/undo` | `{ "project_id" }` → `PluginProposalView`. Refused with `target_changed` when the setting no longer holds the value the acceptance wrote. |
| `GET` / `PUT /api/plugins/{id}/grants` | §7.2 |

A `GET` never starts a plugin and never changes anything.

### 7.10 An experiment, end to end
How a plugin such as Prompt Lab compares two versions of a prompt with nothing but this guide:

1. Its `app_page` surface shows a `stack`: a `table` of experiments from its own data file, and an action "New experiment" that `presents` a `form` in a dialog (the prompt to vary as a `definition_setting` field, the cases as a `list`, a judge as an `agent` field, the most runs as a `number`).
2. The form's submit action stores the experiment in the plugin's data folder and calls `runs.request`: one run per case and version, a reservation of judge runs (the judge agent, its model, `tools: "none"`, one run per case), the limits from the form, and the experiment's id as `group`. A case taken from a past invocation needs `records.read`.
3. The surface's `runs` view (`group`: that id) now shows the host's confirmation card. The user reads the count and confirms.
4. After each run the listener gets `run_ended`, writes the output and the figures into the experiment's `matrix` data file, and, once both versions of a case are done, adds the judge run for it with two `run_output` parts, stated exactly as it was reserved.
5. On `batch_ended` it writes the summary. The user marks cells Good or Bad with the cells' toggles.
6. "Propose this version" on a column is an action that calls `definitions.propose`. The `proposals` view shows the diff; the user accepts, edits or refuses.

## 8. Declared Views Reference (D-094)

Everything a plugin shows is JSON the host draws with its own components: a surface's data file, or the view an action answers with. Text is drawn as text (never HTML or markdown), a colour is a **tone** the design system maps, and a click is an **action** of the manifest. The plugin decides what to show by what it writes: a button that does not apply is left out, a figure that is not known is left out. The host computes nothing from the data but layout, formatting and a form's rules.

Every field marked `?` is optional, so data written for an older host stays valid. The types are `PluginViewData` and the parts in `crates/flow-contracts/src/plugin_views.rs`.

### 8.1 Parts used everywhere
| Part | Shape |
| --- | --- |
| Tone | `"neutral"`, `"info"`, `"success"`, `"warning"`, `"danger"` |
| Badge | `{ "label", "tone"? }` |
| Format | `"text"`, `"mono"`, `"number"`, `"percent"` (0 to 1), `"duration_ms"`, `"tokens"`, `"usd"`, `"date_time"` (ms since 1970). The data keeps the number; the host adds units and the language's own form. |
| Metric | `{ "label"?, "value"?, "format"?, "missing_reason"? }`. No `value` is drawn as a dash with the reason. |
| Action call | `{ "action", "label"?, "arguments"?, "confirm"?, "tone"?, "disabled_reason"? }`: an action of the manifest by id, with the arguments this row, cell or item gives it. |
| Confirm | `{ "title", "body"?, "confirm_label"?, "destructive"? }`: asked before the action runs. |

### 8.2 The kinds
| `kind` | Required | Optional |
| --- | --- | --- |
| `table` | `columns` (headers), `rows` (arrays of values) | `column_formats` (by position: `format`, `description`, `truncate`, `sortable`), `row_extras` (by position: `tone`, `badges`, `note`, `actions`, `open`), `filter` (`column`, `placeholder`, `prefix`), `empty_text` |
| `key_value` | `entries: [{ label, value }]` | `format`: `"list"` or `"tiles"` (figures side by side) |
| `cards` | `cards: [{ title, body?, badges? }]` | per card: `tone`, `toned_badges`, `entries`, `actions`; `empty_text` |
| `text` | `text` | `title` and `tone` (drawn as a notice), `mono` |
| `diff` | `before`, `after` | `path`, `unified` (a unified diff to draw instead), `changed_lines_only` |
| `trace` | `steps: [{ label, detail?, at_utc_ms? }]` | per step: `badges`, `entries`, `actions`; `empty_text` |
| `graph` | `nodes: [{ id, label }]`, `edges: [{ from, to, label? }]` | per node: `subtitle`, `group` (ring or tier, 0 at the focus), `badge`, `tone`, `open`; per edge: `emphasis`; `focus`, `layout` (`"auto"`, `"radial"`, `"layered"`), `summary`, `empty_text` |
| `form` | `fields`, `submit` | `values`, `description`, `secondary` (other buttons) |
| `matrix` | `columns`, `rows`, `cells` | `corner_label`, `empty_cell_text`, `empty_text` |
| `stack` | `sections: [{ view, title?, description?, badge?, actions?, collapsed? }]` | A stack with no section hides its surface. Stacks nest three deep at most. |
| `runs` | | `group`, `empty_text`. Drawn by the host from its own records: the plugin's batches with the count to confirm, the progress and the way to stop (§7.4). |
| `proposals` | | `group`, `statuses`, `empty_text`. Drawn by the host from its own records: the plugin's proposals with their diff and the user's accept, edit, refuse and undo (§7.6). |

`runs` and `proposals` hold no figures of the plugin's own. The plugin only says where the host's card goes and which group it shows, so what the user confirms and accepts is always the host's own words.

### 8.3 Form
```json
{
  "kind": "form",
  "fields": [
    { "key": "label", "label": "Label", "required": true, "field": { "type": "text", "max_length": 80 } },
    { "key": "mode", "label": "Input", "default_value": "written",
      "field": { "type": "select", "segmented": true,
                 "options": [{ "value": "written", "label": "Write" }, { "value": "recorded", "label": "Recorded run" }] } },
    { "key": "text", "label": "Text", "field": { "type": "text", "multiline": true },
      "visible_when": { "key": "mode", "is_one_of": ["written"] } },
    { "key": "criteria", "label": "Criteria",
      "field": { "type": "list", "max_items": 12, "add_label": "Add criterion", "fields": [
        { "key": "label", "label": "Criterion", "required": true, "field": { "type": "text" } },
        { "key": "weight", "label": "Weight", "default_value": 1, "field": { "type": "number", "min": 0, "step": 0.5 } },
        { "key": "must_pass", "label": "Must pass", "field": { "type": "boolean" } } ] } }
  ],
  "values": { "label": "Variant 1" },
  "submit": { "action": "save_variant", "label": "Save", "arguments": { "experiment_id": "lab_1" } }
}
```

A field is `{ "key", "label", "field", "required"?, "help"?, "placeholder"?, "default_value"?, "visible_when"?, "read_only"? }`. `key` is 1 to 64 of `A-Z a-z 0-9 _`. `field.type` is one of:

| `type` | Value sent | Rules |
| --- | --- | --- |
| `text` | string | `multiline`, `rows`, `min_length`, `max_length`, `pattern` (a regular expression the whole value must match; no look-around, no back-references, 200 characters at most) with `pattern_message`, `mono`, `compare_to` (a text the host shows the changed lines against as the user types) |
| `number` | number, or `null` when left empty | `integer`, `min`, `max`, `step` |
| `boolean` | `true` or `false` | |
| `select` | one option's `value` | `options: [{ value, label, description? }]`, `segmented` |
| `multi_select` | array of option values | `options`, `min_items`, `max_items` |
| `agent` | an agent id | Picked in the host's own agent picker. `cli_only`. |
| `definition_setting` | a proposal target (§7.6) as JSON | Picked in the host's own picker. `prompts_only`. |
| `invocation` | an invocation id | A recorded invocation of the project, picked in the host's own picker. `agent_key`: only those of the agent chosen in that field. |
| `list` | array of objects | `fields` (no list inside a list), `min_items`, `max_items`, `add_label` |

- `visible_when` shows a field, and sends its value, only while another field of the same form or list row holds one of the values named.
- On submit the host checks every rule, lays the values over `submit.arguments` and calls `submit.action`. That action declares `"open_arguments": true` (§6.5). The tool checks again: the values are the plugin's data.
- **No field takes a password, a key or a token.** The values pass the secret scan.
- A form holds at most 64 fields, a list at most 100 rows, and the arguments sent at most 256 KiB.

### 8.4 Matrix
Rows × columns of cells: cases against versions, inputs against models.

```json
{
  "kind": "matrix", "corner_label": "Case", "empty_cell_text": "Not run",
  "columns": [{ "id": "baseline", "label": "Current version" },
              { "id": "var_1", "label": "Friendlier", "actions": [{ "action": "propose", "label": "Propose this version", "arguments": { "variant": "var_1" } }] }],
  "rows": [{ "id": "c_1", "label": "Greeting",
             "notes": [{ "title": "The judge's verdict", "text": "The friendlier one answers the question first.", "tone": "info" }] }],
  "cells": [{ "row": "c_1", "column": "var_1",
              "status": { "label": "Done", "tone": "success" },
              "scores": [{ "label": "Accuracy", "value": 4, "out_of": 5, "reason": "One detail missing." },
                         { "label": "Judge", "text": "won", "tone": "success" }],
              "metrics": [{ "label": "Time", "value": 4200, "format": "duration_ms" },
                          { "label": "Cost", "format": "usd", "missing_reason": "This model has no price." }],
              "toggles": [{ "label": "Good", "pressed": true, "action": { "action": "mark", "arguments": { "cell": "c_1/var_1", "mark": "good" } } }],
              "actions": [{ "action": "show_output", "label": "Output", "arguments": { "cell": "c_1/var_1" } }] }]
}
```

- A column is `{ id, label, description?, badges?, actions? }`; a row is `{ id, label, description?, notes?, actions? }`; a note is a line the full width under its row.
- A cell is `{ row, column, status?, busy?, scores?, badges?, metrics?, text?, toggles?, actions? }`. A pair without a cell is drawn as `empty_cell_text`.
- **Each score is its own figure** (`{ label, value?, out_of?, text?, tone?, reason? }`). A cell may hold several; the host draws each and never adds them up (D-089).
- A toggle is a two-state button; a click runs its action and the plugin writes the new state.
- A long output is not a cell's `text`: it is an action that presents a view (§8.5).
- At most 2,000 cells.

### 8.5 What an action answers
An action's tool answers as any MCP tool does. When the text of its answer is a JSON object, the host reads these optional fields from it (`PluginActionAnswer`):

| Field | What the host does |
| --- | --- |
| `message`, `tone` | Shows one sentence to the user. |
| `view`, `view_title` | Draws the view where the action's `presents` says: `drawer`, `dialog` or `inline`. Read only for an action that declares `presents`. |
| `undo` | Offers this action call beside the message for a short while. |
| `open_surface` | Moves to another surface of the same plugin. |

Anything else is shown as finished. Either way the surface reads its data file again after the call.

### 8.6 Limits
A text field's `pattern` is the one small program a view carries. The app never runs it where it could hold the screen: each check runs off the screen's thread and is cut after 50 ms, a cut check counts as no match, and the field says the rule could not be checked. It is a help to the user, never a guard: the plugin's tool checks the value again.

A view (a data file or an action's answer) is at most 2 MiB. Over a cap, or with a shape the host cannot read, the surface says the plugin's data cannot be shown; it never draws part of it.

### 8.7 What a view cannot do
- Run code, load a script, an image from the network or a font.
- Draw HTML or markdown.
- Compute: sums, filters beyond the table's own text filter, and anything derived from other data are the plugin's to write.
- Open a screen of the host, or anything outside its own plugin's surfaces.
- Ask for a credential.

### 8.8 Checking Plugin Views Under Every Theme
Because declared views are drawn by the host on the theme contract (`docs/THEMES.md`), every plugin surface inherits the active theme pack and navigation model (`sidebar`, `topbar`, `dock`, or `rail`). You can verify your own plugin's surfaces in a real headless browser at `1440x900` against `base` and any set of theme packs with Prometheon's multi-theme check script:

```sh
node /path/to/prometheon/scripts/themed-views-check.mjs \
  --plugin . \
  --themes ../themes/kiln ../themes/ink ../themes/bitfire \
  --out /tmp/themed-views-out
```

What the script does:
- Boots an isolated Prometheon daemon (with fake CLIs and a scratch Git workspace, never touching your live app data or ports) and the built UI at `1440x900`.
- Installs your plugin (`--plugin .`) and each given theme folder through the public install routes, enables your plugin in the fixture project, and optionally runs a seed action (`--seed-action <action_id>`) or triggers an error action (`--error-action <action_id>`).
- When none of the given themes picks a non-default `nav.model` or `node.card`, it automatically adds a run with the core's `extreme-topbar` fixture so alternate navigation and node-card layouts are exercised too.
- Visits every slot your manifest declares (`app_page`, `project_section`, `session_view_section`, `inspector_panel`, `agent_section`) under each theme and asserts from computed browser styles that every view:
  1. **is drawn:** no error boundary, no unexpected load error, and no empty box where the view data has rows;
  2. **fits:** no window or slot horizontal overflow and no text cut without an ellipsis;
  3. **reads:** every enabled text run reaches at least `4.5:1` WCAG 2.1 contrast against the true painted background stack behind it;
  4. **works:** every visible enabled control is at least `24x24px`, is the top element at its own center, takes focus, and shows a visible focus indicator;
  5. **is on the contract:** every `[data-part]` inside the surface is a known contract part carrying the theme's tokens and is never wrapped in a locked trust scope.
- Writes `<out>/themed-views-report.json` and PNG screenshots under `<out>/screenshots/`, exiting `0` only when every assertion passes and `1` on any failure. Pass `--modes both` to check both light and dark modes on dual-mode packs.
