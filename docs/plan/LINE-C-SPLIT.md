# Line C, step 1: core, plugins and languages split apart

Decided by the user on 2026-12-27. This is the first step of Line C. It starts once epic 019 and LANGUAGE are on `dev`. The rest of Line C still waits for the user.

## Decisions

| ID | Decision | Replaces |
|---|---|---|
| D-091 | **Three homes, each its own git repo.** `Documents/Prometheon/` becomes a plain parent folder. It holds `prometheon/` (the core repo, moved in with its history), `plugins/<id>/` (one repo per plugin: `knowledge`, `prompt-lab`) and `languages/<lang>/` (one repo per language other than English; only `es` today). The core holds the interfaces that plugins and language packs join through, and nothing of any single plugin or language. The core's gate tests the core only. Each plugin and language repo runs its own tests against the published interface. | D-072 (a). AGENTS.md §1, §2 (Optional Plugins), §4.4, §5; HC6's package list. |
| D-092 | **A language is an installable data pack.** The pack is a manifest (`prometheon-language.json`: schema version, language tag, name, the core version range it fits) plus one catalog JSON with the same keys as the English catalog. The user installs it over the app. It goes into `FLOW_DATA_DIR/languages/<tag>/`, which is app-level config. The daemon lists installed packs and serves their catalogs. A missing key falls back to English. A pack is never code: its strings are text, and they go through the same secret and size checks as any imported definition. English stays built into the core. | The compiled `packages/ui/src/i18n/es.ts` and the Spanish tests in core. |
| D-093 | **Plugin run API.** Prompt Lab moves out completely, so the daemon keeps no plugin code. The host module (`PluginHostModule`, Prompt Lab's lab routes and runner) goes. In its place the core offers every plugin the same small API: start an agent run, read its result, and propose a definition change that the user accepts or rejects. A plugin can call it only when it is installed and on, and only after the user grants it `runs.start` or `definitions.propose`. Every run a plugin starts is listed under that plugin and obeys the usual run limits. | D-073 (host modules, and "no host API for community plugins to start runs"). |
| D-094 | **Plugin screens are declared views only.** No plugin code runs in the app: there are no compiled plugin modules. The core draws every plugin screen from data. It gains the view kinds that Knowledge and Prompt Lab need, at least a form (fields, validation, submit action) and a matrix (rows × columns of scored cells). `packages/canvas/src/plugins/knowledge/` and `prompt_lab/` are removed, and their screens are rebuilt as declared views in the plugin repos. | D-071 (2) (compiled modules for first-party plugins). |

## Acceptance

1. `Documents/Prometheon/prometheon` is the core repo, with its full history and every worktree path repaired. `Documents/Prometheon/plugins/knowledge`, `plugins/prompt-lab` and `languages/es` exist, each its own git repo with its own code, tests and README.
2. The core repo has no Spanish catalog, no plugin folder under `plugins/` or `packages/canvas/src/plugins/<id>/`, no host module and no plugin-specific tests. Its full gate is green.
3. Spanish works once installed: install the pack, pick Español in Settings, and the app reads in Spanish. Uninstall it, and the app falls back to English.
4. Knowledge and Prompt Lab work once installed and turned on: their screens are drawn from declared views, and Prompt Lab runs experiments through the run API after the user grants it. With no plugin installed, the app shows only the Plugins section of Settings.
5. The interfaces are documented in the core repo: `docs/PLUGINS.md` (manifest, declared views, run API, grants) and `docs/LANGUAGES.md` (pack format, keys, how to test a pack).

## Order

1. **Contracts (Fable):** the language pack manifest and catalog schema, the languages routes, the run API routes and grants, and the form and matrix view kinds. The orchestrator edits AGENTS.md, HC6 and RULES.md to match.
2. **Core (Opus), in parallel where files don't overlap:**
   - language packs: loading and serving, the picker listing installed packs, and Spanish out of the core;
   - the run API, with the host module and lab code removed;
   - the form and matrix renderers, with the compiled plugin screens removed.
3. **Outside repos (Opus):**
   - `languages/es` from today's catalog, with its parity test;
   - `plugins/knowledge` (its server and tests, plus declared views);
   - `plugins/prompt-lab` (the lab logic in its own server over the run API, rubrics, declared views).
4. **Move:** with nothing running, move the core repo into `prometheon/` and run `git worktree repair`. Sessions then start in the new folder.

Every outside repo stays local: nothing is pushed anywhere until the user says so.
