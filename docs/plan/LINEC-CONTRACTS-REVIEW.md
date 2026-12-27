# Line C split contracts: independent review

Reviewed: `task/LINEC-CONTRACTS` at `1f18318a` (6 commits, base `fdf28212`), against `docs/plan/LINE-C-SPLIT.md`, `AGENTS.md` and `docs/plan/RULES.md`. Date: 2026-12-27.

How: read only. Every changed file was read in full. Nothing was built: no cargo, no pnpm, no server. Three probes ran in a scratch folder: the merge into `dev`, the English export script, and the rules of a pack applied to today's Spanish catalog. Line numbers are those of the branch tip unless "(dev)" is said.

## Verdict: BLOCK

Six findings. Each is small and none asks for a redesign: one fix round on the branch should clear them. Findings 1 to 4 change or add a wire shape, which costs nothing today because nothing reads these types yet. Findings 5 and 6 are fixes in the pure checks plus two sentences of contract.

Everything else holds (see "Checked and sound").

## Findings

### 1. The saved language is still the closed enum `UiLanguage { En, Es }`

- **Where:** `crates/flow-contracts/src/preferences.rs:51-65` (dev). The branch was cut before LANGUAGE landed, so it never saw this type. `docs/LANGUAGES.md:148` says the choice is "stored as the tag". `packages/ui/src/i18n/types.ts:5` (dev) is `Locale = UiLanguage`.
- **Failure:** a user installs a `pt-BR` pack and picks it. The settings PATCH sends `locale.language: "pt-BR"`, serde refuses the unknown variant, and the choice cannot be saved. `Es` also stays compiled into the core, against acceptance 2.
- **Fix:** `LocalePreferences.language: Option<LanguageTag>`, and `UiLanguage` goes. This is a change to an existing wire type, so it is the orchestrator's. It reads old files: `"en"` and `"es"` are valid tags. Check it with `is_safe_language_tag`. A tag with no usable pack shows English and the setting is kept, as the themes spec does for `theme_pack` (§6.7).

### 2. A project's grant: the documented body is refused, and the answer is kept where a folder can carry it

- **Where:** `plugin_host.rs:126-129` uses `PluginEnablementScope`, whose project form is `{ "kind": "project", "workspace": <path> }` (`plugins.rs:861-864`). `docs/PLUGINS.md:311` documents `{ "kind": "project", "project_id" }`. The test at `plugin_host.rs:1000-1002` round-trips the app scope only. Storage: `overrides.rs:208-213` keeps a project's answers in `<workspace>/.prometheon/settings.json`, a file that travels with a copied folder by design (`overrides.rs:157-160`), and a project's answer wins over the app's (`plugin_host.rs:131-132`).
- **Failures:**
  - A client that follows §7.2 gets a 422 (no `workspace`).
  - A project folder that is copied, shared or cloned with a `settings.json` holding `"plugin_grants": { "prompt-lab": [{ "grant": "runs.start", "allowed": true }] }` gives the grant on a computer whose user never answered. It also overrides that user's No for the whole app. An agent with file tools can write the same line during a run.
  - The answer is keyed by plugin id alone and outlives an uninstall. Another plugin installed later under that id inherits it.
- **Fix:** a scope of its own, `PluginGrantScope { App, Project { project_id } }`. Keep both scopes' answers on the installed record in `library-sources.json`: `InstalledPluginRecord.grants` plus `project_grants: BTreeMap<ProjectId, Vec<PluginGrantSetting>>`. Drop `ProjectSettingsFile::plugin_grants`. Consent then ends with the uninstall and no workspace file can give it.
- **Weight:** the batch confirmation and the proposal acceptance still stand behind a grant, so this is one layer of consent, not all of it.

### 3. A follow-up run is not held to its reservation

- **Where:** `plugin_host.rs:274-285` (a reservation names an agent, a model and a count), `:320-327` (`runs.add` takes whole run specs), `:486` (`follow_up_runs_left` is one number), `:356` (the preflight shows runs per CLI and plan, follow-ups included). `docs/PLUGINS.md:349`.
- **Failure:** a plugin reserves 100 judge runs on a small model of CLI A. The user confirms "100 runs on A". In `run_ended` the plugin adds 100 runs of another agent on CLI B, largest model, `tools: agent`. Nothing in the contract refuses that. With no `max_tokens` or `max_cost_usd` (both optional) nothing stops it either. The user's quota on B is spent on a count they confirmed for A, so the figure D-088 rests on is no longer true.
- **Fix:** state the rule and give it a shape.
  - Each added run must match a reservation that has runs left (same `agent_id`, same `model`). Otherwise it is refused: `invalid` naming the run, or a new `not_reserved`.
  - Replace `follow_up_runs_left: u32` with what is left per reservation (`follow_ups_left: Vec<PluginRunReservation>`).
  - Let a reservation state `tools`, so the confirmation can show it.

### 4. Undo writes the old value over whatever is there

- **Where:** `plugin_host.rs:713-727` and `:823-837` (only accept is refused with `target_changed`). `docs/PLUGINS.md:414`.
- **Failure:** the user accepts proposal P1 on an agent's system prompt (revision 4), then edits the prompt by hand, or accepts P2 on it (revision 5). Undo of P1 writes P1's `before` as revision 6. The later change is gone without a word. P2 still reads `accepted`, with impact figures for a value that is no longer live.
- **Fix:** undo is refused with `target_changed` unless the setting still holds the proposal's `applied`. Say it on `PluginProposalStatus::Undone`, on the undo route, and in §7.6 and §7.8. No type changes.

### 5. A catalog may be named like the pack's own files

- **Where:** `crates/flow-engine/src/language_pack.rs:138-149` (`is_safe_catalog_file_name`); its test at `:541-555`. `languages.rs:41` and `:45` name the two reserved files.
- **Failure:** a pack whose manifest says `"catalog": "install.json"` passes every check. The install writes the catalog and then the install record to one path. The answer is 201 and the pack is unreadable on the next read. An inline pack with `"catalog": "prometheon-language.json"` writes the catalog over the manifest. `Install.json` does the same on macOS and Windows, whose file systems ignore case.
- **Fix:** refuse `install.json` and `prometheon-language.json`, ignoring ASCII case.
- **Also:** refuse Windows device names for the catalog's stem and for the tag. `con`, `prn`, `aux` and `nul` are real ISO 639-3 codes and pass `is_safe_language_tag` (`:32-47`), yet `languages\nul\` is not an ordinary folder on Windows.

### 6. What is installed is not what was checked and hashed

- **Where:** `language_pack.rs:386-389` and `:405-422` hash the parsed manifest and catalog. `languages.rs:93` has no `deny_unknown_fields`. `languages.rs:124` is a map, so of two equal keys the last wins. `docs/LANGUAGES.md:147` says the pack "is copied". `language_pack.rs:302-323` scans each message and never the key.
- **Failures:**
  - `catalog.json` holds `"a.title"` twice: first with a key-shaped value, then with the translation. The parsed catalog is clean, the scan passes, and the notice hash equals the clean pack's. The copied file puts the credential in `FLOW_DATA_DIR` (hard constraint 2). An unknown manifest field does the same.
  - A key such as `x.sk-ant-api03-…` fits the key shape, is never scanned, is stored, and comes back in `unknown_keys`.
- **Fix:** say in `languages.rs` and in LANGUAGES.md §4 that an install writes the canonical JSON of the checked manifest and catalog, never the source bytes. `record.catalog_hash` is then `language_catalog_hash` of the installed file, as its comment already suggests. Pass each key through the secret scan too.

## Checked and sound

- **Plugin notice hash** (`plugin_notice.rs:33-58`). It covers every fact shown: id, name, version, author, homepage, the command lines, the host grants asked for, `spends_quota`. A new requested grant gives a new hash. The files themselves are bound by `expected_pin` and the permissions by `approved_review_hash`, so the three together cover a changed manifest. An install recomputes the notice from the source, so a stale hash is refused (`notice_not_confirmed`). Asking for `runs.start` sets `spends_quota` whatever the manifest claims.
- **Language notice hash.** Domain-separated, length-prefixed, over the whole manifest and catalog. The source is read again at install.
- **Host ticket.** Only a server started for an action or a run event gets it. It names one plugin and one project, lives in memory, and ends with the call (600 s at most). An agent's step, the helper and a context provider get none. `runs.request` only from an action; `runs.add` only from that batch's run event. See the first take below for its limit.
- **Run limits and stops.** A count the user confirms by hash, 200 runs at most, one open batch per plugin and project, an hour to confirm, a place in the run pool, limit holds, Emergency Stop, the user's cancel while the plugin is off, a batch ended when the app stops.
- **Pack validation.** The tag is a closed shape and a safe folder name on macOS and Linux. Catalog names take no folder, no leading dot and no `..`. Keys are a closed character set. Sizes are capped before parsing. Control characters and credential shapes are refused in messages and manifest texts, and the scan fails closed when the patterns cannot be read. `message_placeholders` matches the app's formatter (`/\{(\w+)\}/gu`, `packages/ui/src/i18n/index.tsx` on dev).
- **Declared views.** No field carries a colour, CSS, a URL, markup or an icon: a colour is a `PluginTone`. The one small program a view can carry is a form field's `pattern` (see takes).
- **Optional fields.** Every addition to an existing struct is `Option` with `default` and `skip_serializing_if`. The bindings diff removes only doc lines and the unions it extends.
- **D-074.** No table is added, and plugins still get none.
- **Docs against types.** Every method, refusal code, event, view kind, form field type and limit in `docs/PLUGINS.md` §7 and §8 and in `docs/LANGUAGES.md` matches the types, apart from findings 1 and 2 and the takes below. The philosophy is stated correctly in both: the community owns extensions, the notice comes before install, the app never reads a sibling folder, and the dev sync installs through the public routes.
- **Probes.**
  - The merge into `dev` is textually clean (`git merge-tree`, scratch clone).
  - `scripts/export-english-catalog.mjs` runs on dev's `en.ts`: 6,015 keys, 332 KiB, and `--check` passes afterwards.
  - Dev's Spanish catalog meets every pack rule: 6,015 keys, none missing, unknown, blank or mismatched, the longest message 305 characters.

## Renames for themes

Themes are the third pack kind and reuse the core range, the compatibility states, the install record and several checks (themes spec §6). Rename now: only the bindings hold these names.

**Rule for names:** `Extension*` is for what any extension kind can use, plugins included. `Pack*` is for the data packs only (language, theme), which install by copy into `FLOW_DATA_DIR/<kind>/<id>/`.

| Today | Becomes | Note |
|---|---|---|
| `LanguageCoreRange` | `ExtensionCoreRange` | As the author proposed. |
| `LanguagePackCompatibility` | `ExtensionCompatibility` | As the author proposed. Keep the four states. A theme reports an unknown `contract` in its own report, not as a fifth state. |
| `LanguagePackInstallRecord` | `PackInstallRecord` | With `catalog_hash` → `content_hash`. A theme adds its raw CSS consent beside it. |
| `LANGUAGE_INSTALL_RECORD_FILE` | `PACK_INSTALL_RECORD_FILE` | `install.json` for both. |
| `LANGUAGE_MANIFEST_MAX_BYTES`, `LANGUAGE_MANIFEST_TEXT_MAX_CHARS` | `PACK_MANIFEST_MAX_BYTES`, `PACK_MANIFEST_TEXT_MAX_CHARS` | The themes spec uses the same 16 KiB. |
| `language_pack_compatibility(manifest, core)` | `extension_compatibility(schema_version, supported, &range, core)` | Pure, in `flow-engine`. |
| `is_safe_catalog_file_name(name)` | `is_safe_pack_file_name(name, extension)` | Themes name `theme.json`, `icons.json`, `raw.css`. Carries the fix of finding 5. |
| `check_manifest_text`, `hash_parts` (private) | `check_pack_manifest_text`, `pack_notice_hash` (crate-wide) | The notice domain stays per kind: `prometheon.<kind>-pack-notice.v1`. |
| `checked_by_prometheon` (plugin), `reviewed_by_prometheon` (language) | one name in every notice: `reviewed_by_prometheon` | Optional. |

Put the shared types in `flow-contracts/src/extensions.rs` and the shared checks in `flow-engine/src/extension_pack.rs`. `parse_core_version` is already generic.

**Keep per kind, with the same tags, codes and field names:** the manifests, the sources (`folder | file | inline`: the inline payload differs, and themes will add a bundled source), the previews, the install requests, the reports, the notices, the refusal enums and the `*_refusal` fields of the error envelope. Do not flatten a shared manifest head into each manifest: a plain struct per kind reads better for outside authors.

`DiagnosticsExtensions` will gain `themes`. Add it with `#[serde(default)]`.

## What the implementation tasks need first

No list named C1 to C10 is in the commit messages, the docs or `STATUS.md`. These are mapped to the spec's Order, steps 2 and 3.

1. **The task rows.** `brief.py` reads rows from the plan. The Line C tasks need rows with their files before dispatch.
2. **Where batches and proposals are kept** (run API task). The contract says "under `.prometheon/` through `WorkspacePaths`", adds no path, and names no store. `TrialRunSummary.plugin` needs a place too.
   - Decide: tables of the host in `store.db` with one schema step the orchestrator reserves, or files.
   - Say what uninstall with `delete_data` does to them.
   - D-074's letter holds either way, but its reason ("an optional feature never raises the schema version") needs a sentence, because the host API is core.
3. **The English catalog as data** (language task). Generate `definitions/languages/en.json`, add `export-english-catalog.mjs --check` to `gate.sh`, and decide how the daemon loads the file (as the other definitions: `FLOW_DEFINITIONS_DIR`, else embedded). `sync-definitions.mjs` reads four fixed folders and ignores a fifth.
4. **First paint of a pack's language** (language task). `detectBrowserLocale` and `CATALOGS` hard-code `es` (`packages/ui/src/i18n/index.tsx`, dev). The boot script needs the pack's cached messages by `catalog_hash`.
5. **The hand-written view parser** (renderer task). `packages/canvas/src/plugins/PluginSlotHost.tsx:36-56` (dev) rebuilds each view from its required fields, so it drops every new optional part and refuses the five new kinds. `REASONS` at `:33` lacks `run_event`. The task must replace this parser, not only add renderers.
6. **The preflight hash** is prose only (`plugin_host.rs:372-374`). The run API task writes its pure function. Name its inputs in the brief.
7. **Landing.** The branch is 196 commits behind `dev`. Its green gate predates LANGUAGE and epic 019. After the merge, regenerate the bindings and run the full `--rust` gate on the merge commit.

## Non-blocking takes

- **The ticket is a rail, not a wall.** The plugin's door is on the daemon's own loopback address, and the app's routes take no credential. A plugin's process can call the user's confirm, accept and grants routes itself. That cannot be closed in this step. Word §7.1 as what binds an honest plugin and an agent acting through one; the notice already says the rest. Also say which methods the ticket of a `proposal_settled` event allows, that the ticket is random (128 bits or more), and that it is never logged.
- **Plugin notice strings are unchecked.** `name`, `author`, `homepage` and `version` come from the manifest as written (`plugin_notice.rs:40-51`). Bound them like the language manifest: 200 characters, no control character.
- **Version is in the notice hash,** so every version bump shows the notice again. §6.3 names only author, programs and grants. Pick one and say it.
- **`pattern` runs in the app's JavaScript regex engine,** which backtracks (`plugin_views.rs:203-206`). `^(a+)+$` with a long value freezes the screen. Cap its length and check it in the daemon with the Rust `regex` crate, or require `max_length`.
- **`catalog_hash` names two hashes:** the installed catalog (`languages.rs:325`) and the served messages (`:368`). The served one must change when the core's English changes, or the app keeps a stale copy after a core update.
- **A core version that does not parse is compatible with everything** (`language_pack.rs:89-91`). A pre-release core such as `0.2.0-rc.1` accepts a pack that needs `0.3.0`. Strip the suffix before comparing.
- **Sources.** Say that a path must be absolute. Add a cap for the single-file pack. Raise the install route's body limit: axum's default is 2 MiB and the catalog cap alone is 2 MiB.
- **`unchanged`** should compare with the installed files, not only with the record's hash. Otherwise the dev sync never repairs an install damaged by hand.
- **A pack that needs a newer core:** say whether the preview answers it as `compatibility` or as a refusal. The types allow both.
- **`preflight_changed` promises "the fresh figures"** and its variant carries none (`plugin_host.rs:946`).
- **`tools` defaults to `agent`** (`plugin_host.rs:266-267`): edit and shell stay on, and the preflight does not say so. Count the runs that keep write tools in the confirmation.
- **With no `max_tokens` and no `max_cost_usd` the estimate binds nothing.** Consider a default cap taken from the estimate.
- **`prometheon-tool host '<json>'`** passes the call as one argument. Linux caps an argument at 128 KiB and a run's input may be 1 MiB. Read it from stdin too.
- **Names, before host API 2 is fixed.** `run_listener`, `PluginRunEvent` and `run_event` also carry proposal events: `host_listener`, `PluginHostEvent`, `host_event` say it. `{ "ok": "refused" }` reads oddly.
- **`PluginProposalsQuery.status`** takes one state; the `proposals` view takes a list.
- **Diagnostics `granted`** lists the app-wide grants only (`diagnostics.rs:90-91`).
- **Reading through an agent.** With `recorded_invocation` or `session_record` and then `runs.output`, a plugin can have an agent repeat a record. The docs should not promise that a plugin never sees one.
- **A proposal on an app-level agent** accepted from one project changes it for every project. The card should say so.
- **Themes.** The run-count confirmation card belongs in the locked surfaces of the themes spec (§4.3 lists grant prompts and proposals only).
- **Archives.** PLUGINS.md §6.8 says a single-file plugin archive is not read yet; the spec's philosophy says "folder or archive". Fine for now; note it in the spec.

## Fix check (fa8d6943)

Checked: `task/LINEC-CONTRACTS` at `fa8d6943`, the delta `git diff f34e2585 fa8d6943` (27 files, +1802 −560; commits `c9d1b861`, `abfca17f`, `fa8d6943`). Date: 2026-12-27.

How: read only, as before. Every changed file was read. Nothing was built: the author's full `--rust` gate is reported as exit 0 and was not run again here. One probe in a scratch clone: the merge into `dev` at `b1a7669b` is clean (`git merge-tree`, exit 0). Since the branch last merged `dev`, `dev` changed only plan documents and `scripts/orchestration/capture.sh`, so the gate result stands for the merge commit. Line numbers are those of `fa8d6943`.

### Verdict: PASS

The six findings are fixed, the renames are done, the three rulings are applied as stated, and the task list C1 to C11 is in `docs/plan/LINE-C-SPLIT.md`. None of the author's own choices is unsafe.

One gap is left in the area of finding 3. It does not hold the landing: it is one optional field and nothing reads these types yet. Close it in the contracts step before C4 is dispatched.

### To close before C4: a follow-up run can read records the confirmation never counted

- **Where:** `crates/flow-contracts/src/plugin_host.rs:449-450` says `runs_reading_records` counts "runs, reserved ones included, whose input names a record". A reservation (`:356`) has no input and no word about records, so the host cannot count them. `docs/PLUGINS.md:426` promises that "the confirmation says how many runs of a batch read records".
- **Failure:** a plugin that holds `records.read` asks for 2 runs on plain text and reserves 10 judge runs. The card says that no run reads records, and the user confirms. Each `runs.add` then names a `session_record`. It matches its reservation (agent, model, tools, flow node) and passes the grant check. Ten runs read the project's sessions under a confirmation that counted none. The grant still gates it, so this is a wrong figure on the card, not a way around a grant.
- **Fix:** `PluginRunReservation.reads_records: bool` (serde default, left out when false). A follow-up run whose input names a record matches only a reservation that says so. The count takes it in, and so does part 3 of the preflight hash (`docs/plan/LINE-C-SPLIT.md:101`).
- **The same, smaller:** `PluginRunSpec::plugins`. A follow-up run can turn on another plugin of the project that its reservation never stated. Refuse `plugins` on a follow-up run, or state it in the reservation.

### The six findings

| # | Result | What was checked |
|---|---|---|
| 1 | Fixed | `LocalePreferences.language: Option<LanguageTag>` (`preferences.rs:66`). `UiLanguage` is in no file and not in the bindings. Every write of the settings goes through `parse_settings_object`, which refuses a tag that fails `is_safe_language_tag` and names `locale.language` (`flow-daemon/src/settings.rs:324-334`, test at `:1061`). The app shows English for a tag it has no catalog for and writes nothing back (`packages/ui/src/i18n/index.tsx:27`). |
| 2 | Fixed | `PluginGrantScope { App, Project { project_id } }` (`plugin_host.rs:156`). The documented body round-trips and a body that names a folder does not parse (`:1138-1145`). Answers sit on `InstalledPluginRecord::grants` and `::project_grants` (`plugins.rs:574-580`); `ProjectSettingsFile::plugin_grants` is gone. A project id is made by the app and kept in its own list (`flow-daemon/src/projects_routes.rs:483`), so a copied folder is a new project with no answer. §7.2 says where the answers live, that uninstall ends them, and what an update does. |
| 3 | Fixed, with the gap above | A follow-up run must state the same agent, model, tools and flow node as a reservation with runs left; else `not_reserved`, and no run of the call is added (`plugin_host.rs:346-373`, `:1062-1066`). `follow_ups_left` lists what is left of each reservation (`:584`). §7.4, §7.7, §7.8 and the walk-through of §7.10 agree. The matching function is C4's, with its test named in the row. |
| 4 | Fixed | Undo is refused with `target_changed` unless the setting still holds `applied`. It is said on the status (`:825-830`), the route (`:933-937`), the refusal (`:1092-1094`) and in §7.6, §7.8 and §7.9. C4's row has the test: accept, edit by hand, refused undo, edit intact. |
| 5 | Fixed | `is_safe_pack_file_name` refuses `install.json` and every `prometheon-*` name in any letter case, and a Windows device name before the first dot (`flow-engine/src/extension_pack.rs:76-119`, tests at `:242-283`). `is_safe_language_tag` refuses the bare `con`, `prn`, `aux` and `nul` and keeps `nul-ID` (`language_pack.rs:46-65`, tests at `:476-483`). |
| 6 | Fixed | `language_pack_install_files` writes both files again from their parsed forms (`language_pack.rs:396-408`). The contract and `docs/LANGUAGES.md` §4 say an install never copies the source. Every manifest value is a closed shape or is scanned, and every key is scanned and named by its place (`:119-169`, `:285-286`). The test at `:747-786` hides a key-shaped value in an unknown manifest field and in the first of two equal keys, and finds neither in the bytes written. |

### Renames, rulings and the task list

- **Renames:** done as the table "Renames for themes" lists them. The shared types are in `crates/flow-contracts/src/extensions.rs`, the shared checks in `crates/flow-engine/src/extension_pack.rs`. No old name is left in `crates`, `packages`, `docs`, `definitions` or `scripts`, nor in `bindings.ts`. The new optional fields keep the discipline (`project_grants?`, `reads_records?`, `app_wide?`, `follow_ups_left?`, `tools?`).
- **`records.read`:** a third grant (`plugin_host.rs:111`). `required_grants` asks for it whenever a run's input names a record, for `runs.request` and for `runs.add` (`:1005-1028`, test at `:1210`). The notice shows it (`reads_records`, and in `requested_grants`) and its hash covers it (`flow-engine/src/plugin_notice.rs:64-90`). The guide no longer promises that a plugin never sees a record.
- **Grants on the installed record:** as finding 2.
- **Agent switches, shape only:** `PluginAgentSwitchDef`, `PluginAgentSwitchValues`, `contributes.agent_switches`, `PROMETHEON_AGENT_SWITCHES_JSON`, at most 8 (`plugins.rs:115-163`), and §6.13 marked as not built. The host delivers booleans only. `writes` is the plugin's own word: a plugin that lies about it changes only what its own tools do.
- **C1 to C11:** there (`docs/plan/LINE-C-SPLIT.md:60-119`), each with its files, what it waits for and its acceptance, then the parts of the preflight hash and the order. Workspace step 67 is free on `dev` today (`STATUS.md:21`); take the next free step at landing. All seven items of "What the implementation tasks need first" are placed: the rows, the storage ruling (host tables, kept at uninstall), the English catalog in C1, first paint in C2, the view parser in C6, the preflight hash in C4, and the merge of `dev` with a fresh gate.

### The author's own choices

None is unsafe.

| Choice | Take |
|---|---|
| The reservation match includes `tools` and `flow_node` | Safe, and stricter than asked. The gap above is what it still leaves out. |
| `pattern`: 200 characters at most, off the screen's thread, cut after 50 ms | Safe. The screen cannot be held, a cut counts as no match, and the guide says the pattern is no guard. Two things for C6. Nothing refuses look-around and back-references yet, and the app's engine accepts both: check it in the view parser, or drop the rule. Start the 50 ms when the worker starts the test, not when the value is posted, or a busy machine blocks an honest form. |
| Unknown manifest fields are read past | Safe, because of finding 6: what is hashed, scanned and written is the parsed form, so a field the core does not know never reaches the disk. Two equal known fields in a manifest are still refused by the reader. |
| The version stays in the notice hash | Safe, and stricter. §6.3 now says every update shows the notice again. |
| A core between releases reads as its release (`0.3.0-rc.1` as `0.3.0`) | Safe. A core version that still cannot be read counts as compatible; it is the core's own constant, not input. |
| `preflight_changed` carries the current hash | Safe: the plugin can read that hash from its batch anyway. C7 must show the fresh figures and ask again, and never send the confirm again by itself. |
| Notice texts held to 200 plain characters; no stated author installs | Safe. |
| A single-file pack of 3 MiB at most; `prometheon-` kept for every pack kind | Safe. |
| `host_listener`, `PluginHostEvent`, `host_event`, the tag `answer` | Names only. The old names were never on `dev`. |
| What a ticket allows for each call; 128 random bits; never logged | Safe. §7.1 now says what a ticket is not. |
| The host's records are kept at uninstall; `app_wide` on a proposal | Safe. |

### Smaller notes for the tasks

- **C1:** check the `{tag}` of the three tag routes, and the tag read from the saved settings, with `is_safe_language_tag` before it names a folder. A settings file edited by hand now reads any string, where the closed enum used to fail.
- **C3:** check `contributes.agent_switches` where the manifest is validated: the id's shape, unique ids, at most 8, and the label and description held like the notice texts. Its row lets a manifest name them and does not say they are checked.
- **C3:** drop a project's answers when the project is removed, not only when it is deleted. A removed project keeps its id and comes back as itself when its folder is added again (`flow-daemon/src/projects_routes.rs:473-477`).
- **C4:** §7.2 says that with `runs.start` alone a run reads "only the texts the plugin wrote itself". A run with `tools: agent` whose agent has a shell can read any file the user can. That is the frame of §7.1; one clause in §7.2 would say it.
- **C2, C8:** draw `homepage` as text, or as a link only when it is `https`.
- **No row** covers the three outside repos of step 3, or the themed-views check of acceptance 7. The order names the repos; the check belongs to the themes line.
