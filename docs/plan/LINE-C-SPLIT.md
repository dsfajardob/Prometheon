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
- **The folder layout is our development setup, and our dev build always shows the extensions.** The layout is `prometheon/`, `plugins/`, `languages/` and `themes/`. The user's real install and user testing never run from these repos. The core product never looks for extensions in sibling folders; it finds them only through its install path. **For our development flow, Knowledge, Prompt Lab, Spanish and our themes are standard** (user, 2026-12-27): a dev-only script in the core repo (`scripts/dev/sync-extensions.mjs`, run by the dev start command) installs every sibling extension into the dev instance's data folder through the same public install API (preview, then confirm; the developer is the one confirming), and reinstalls one whenever its folder changed. So every core change is seen together with the plugins, languages and themes. Their code and tests stay in their own repos: the core gate never runs them.
- **Plugins work with every theme.** We will ship 5 themes (the user specifies them). Every plugin screen must look right and stay usable under all 5, including the second navigation model and the second node card. Plugin screens are declared views that the core draws, so they inherit the theme. The core proves it with a check that renders each plugin view kind, and each slot (page, project section, session view section, inspector panel, agent section), under each of the 5 themes at 1440x900. A plugin repo can run the same check on its own views.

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
6. The core product finds extensions only through its install path; only the dev script `scripts/dev/sync-extensions.mjs` reads `../plugins`, `../languages` and `../themes`, and it installs them through the public API. The dev start command shows every sibling extension.
7. Every plugin view kind and slot renders correctly under each of the 5 shipped themes (the core's themed-views check is green).
8. The interfaces are documented in the core repo: `docs/PLUGINS.md` (manifest, declared views, run API, grants) and `docs/LANGUAGES.md` (pack format, keys, how to test a pack).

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
   Every folder gets the guide files agents read (user, 2026-12-27), so an agent works correctly whether it starts in the root or in any folder:
   - the root `Documents/Prometheon/` gets `AGENTS.md` (the layout; which repo owns what; commit in the repo you changed; the core never reads sibling folders except `scripts/dev/sync-extensions.mjs`; where the interface docs live), `CLAUDE.md` (`@AGENTS.md`) and `README.md`;
   - each container (`plugins/`, `languages/`, `themes/`) gets a short `AGENTS.md`, `CLAUDE.md` and `README.md` (what belongs here, how to add one, the contract to follow);
   - each extension repo gets `AGENTS.md` (purpose, its own tests, the interface it implements with a pointer to `../../prometheon/docs/PLUGINS.md`, `LANGUAGES.md` or the themes contract, the zero-credential rule, and never editing the core from here), `CLAUDE.md` (`@AGENTS.md`) and `README.md`;
   - the core's own `AGENTS.md` §5 names its siblings.

Every outside repo stays local: nothing is pushed anywhere until the user says so.
