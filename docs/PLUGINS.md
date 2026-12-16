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
When Prometheon launches an enabled plugin's `mcp_server` for a run or turn, it injects five standard environment variables:
| Environment Variable | Example Value | Guarantee & Usage |
| --- | --- | --- |
| `PROMETHEON_PLUGIN_ROOT` | `/Users/alex/.../plugins/graph-rag` | Read-only folder containing `prometheon-plugin.json` and plugin scripts. Never write here. |
| `PROMETHEON_WORKSPACE_ROOT` | `/Users/alex/projects/acme-api` | Target project workspace (or isolated Git worktree for the active parallel flow branch). |
| `PROMETHEON_PLUGIN_DATA_DIR` | `<workspace>/.prometheon/plugins/graph-rag` | **Exclusive writable directory** for plugin caches, indexes, and `inspector_trace` JSON files (HC8). |
| `PROMETHEON_RUN_ID` | `run_01j8...` | Active run identifier. Write per-run traces to `${PROMETHEON_PLUGIN_DATA_DIR}/.../${PROMETHEON_RUN_ID}.json`. |
| `PROMETHEON_PLUGIN_SETTINGS_JSON` | `{"note_limit":15,"notes_subdir":"."}` | Effective JSON object merging `settings_schema` defaults with project/agent overrides. |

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
