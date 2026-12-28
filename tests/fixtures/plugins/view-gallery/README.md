# `view-gallery` fixture plugin

Deterministic fixture plugin for checking declared plugin views across themes and slots (`PLUGVIEW-02`, `docs/plan/LINE-C-THEMES.md` §9.5).

## What is included

- **All five slots:** `app_page`, `project_section`, `session_view_section` (`session_view: "summary"`), `inspector_panel`, and `agent_section`.
- **All seven view kinds active on `epic/EPC-025-themes`:** `table`, `key_value`, `cards`, `text`, `diff`, `trace`, and `graph` in every slot, plus an explicit empty-list surface (`app_empty_cards`) on `app_page`.
- **No grants:** installs and turns on through the public plugin routes without requesting any host grant or spending quota.
- **Awkward content:**
  - Long unbroken identifier tokens and long paths
  - A wide 10-column table with nulls, numbers, arrays, objects, and HTML/markdown literals
  - Empty lists (`empty_table.json`, `empty_cards.json`, `empty_trace.json`, `empty_graph.json`, plus `set_mode` switching between `"full"` and `"empty"`)
  - A deterministic tool error (`trigger_error` -> `gallery_fail`)
- **Offline MCP server (`server.mjs`):** speaks JSON-RPC 2.0 over stdio (both newline-delimited and `Content-Length` framed) and writes exclusively inside `${PROMETHEON_PLUGIN_DATA_DIR}/gallery/`.

## Line C step 2 epic merge note

On `epic/EPC-025-themes`, `PluginSlotHost.parsePluginViewData` and `PluginViewBody` handle the 7 view kinds listed above. The remaining 5 contract view kinds (`form`, `matrix`, `stack`, `runs`, `proposals`) are listed in `PENDING_LINEC_VIEW_KINDS` in `views.mjs`. When `epic/EPC-026-line-c` joins:

1. Add the 5 view payloads (full and empty where applicable) to `FULL_VIEWS` / `buildViewFiles` / `getViewByKey` in `views.mjs`.
2. Add the matching `contributes.surfaces` entries (and any `open_arguments` action if desired for `form`) to `prometheon-plugin.json`.
3. Update `host_api.min` only if the added surfaces require host API 2.

## Verification

```sh
flow-daemon plugin check ./tests/fixtures/plugins/view-gallery --smoke
```
