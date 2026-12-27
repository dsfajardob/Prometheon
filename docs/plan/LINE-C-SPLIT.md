# Line C, step 1: core, plugins and languages split apart

Decided by the user on 2026-12-27. This is the first step of Line C. It starts once epic 019 and LANGUAGE are on `dev`. The rest of Line C still waits for the user.

## Philosophy (user, 2026-12-27)

- **We own the core and nothing else.** Prometheon's team is responsible for the core app and the interfaces it offers. Plugins, add-ons, mods and languages belong to the community, which is free to create them. Our own Knowledge, Prompt Lab and Spanish are plugins and packs like anyone else's: they live outside the core and use only the public interfaces. They get no back door.
- **Interfaces are the product surface.** The core's job toward extensions is a stable, documented, versioned contract (`docs/PLUGINS.md`, `docs/LANGUAGES.md`) plus the safety rails around it. It is not reviewing, hosting or fixing other people's code.
- **No marketplace now.** Packs and plugins install from a folder or archive the user picks. A catalog or marketplace may come later. Nothing in this step depends on one, and none is built.
- **The user is warned, because we don't own outside logic.** Installing a plugin is the user's decision, and the app says so plainly before anything is installed:
  - the plugin is made by a third party and is not checked by Prometheon;
  - it runs programs on this computer as the user;
  - it may ask for grants (to start agent runs, which spend the user's CLI subscriptions, or to propose definition changes);
  - Prometheon can't answer for what it does.

  The notice names the plugin's author and the grants it requests. The user must confirm it, and the user can turn the plugin off or uninstall it from the same place. A language pack is data only, so it gets a lighter notice: translated by its author, not reviewed by Prometheon. Diagnostics lists the installed plugins and packs, so a problem report shows when outside code is involved.
- **The three-folder layout is our development setup only.** The user's real install and user testing never run from these repos. The core never looks for plugins or packs in sibling folders: it finds them only through its normal install path. A developer who wants to wire the folders together does that on their own.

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
5. Installing a plugin shows the third-party notice (author, "runs programs on this computer", the requested grants, "not checked by Prometheon"). Nothing is installed until the user confirms. A language pack shows the lighter notice. Diagnostics lists what is installed.
6. The core finds plugins and packs only through its install path. Nothing reads `../plugins` or `../languages`.
7. The interfaces are documented in the core repo: `docs/PLUGINS.md` (manifest, declared views, run API, grants) and `docs/LANGUAGES.md` (pack format, keys, how to test a pack).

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
