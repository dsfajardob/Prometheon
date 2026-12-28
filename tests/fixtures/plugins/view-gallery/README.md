# `view-gallery` fixture plugin

Deterministic fixture plugin for checking all 12 declared plugin views across themes and slots (`PLUGVIEW-02`, `docs/plan/LINE-C-THEMES.md` §9.5).

## What is included

- **Host API 2 (`host_api: { min: 2, max: 2 }`):** exercises all 12 declared view kinds across all five slots.
- **All five slots:** `app_page`, `project_section`, `session_view_section` (`session_view: "summary"`), `inspector_panel`, and `agent_section`.
- **All 12 view kinds:** `table`, `key_value`, `cards`, `text`, `diff`, `trace`, `graph`, `form`, `matrix`, `stack`, `runs`, and `proposals`, plus an explicit empty-list surface (`app_empty_cards`) on `app_page`.
- **No grants:** installs and turns on through the public plugin routes without requesting any host grant or spending quota.
- **Awkward content:**
  - Long unbroken identifier tokens and long paths
  - A wide 10-column table with nulls, numbers, arrays, objects, and HTML/markdown literals
  - Empty lists (`empty_table.json`, `empty_cards.json`, `empty_trace.json`, `empty_graph.json`, `empty_matrix.json`, `empty_stack.json`, plus `set_mode` switching between `"full"` and `"empty"`)
  - A deterministic tool error (`trigger_error` -> `gallery_fail`)
- **Offline MCP server (`server.mjs`):** speaks JSON-RPC 2.0 over stdio (both newline-delimited and `Content-Length` framed) and writes exclusively inside `${PROMETHEON_PLUGIN_DATA_DIR}/gallery/`.

## Verification

```sh
flow-daemon plugin check ./tests/fixtures/plugins/view-gallery --smoke
```
