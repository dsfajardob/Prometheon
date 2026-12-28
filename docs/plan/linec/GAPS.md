# Line C gaps and rulings

Merge target for Line C tasks: `epic/EPC-026-line-c` (cut from dev f094c9d5). Only the user merges onward.

| Task | Gap | Ruling / owner |
|---|---|---|
| C1 | ~1,020 non-test lines against the 650 cap | Orchestrator grants [size-ok] (D-040), reviewer confirms no padding |
| C1 | docs/LANGUAGES.md status note still says the routes don't answer | C10 (or the doc pass at the end of Line C) updates it |
| C1 | After C1 merges, any change to packages/ui/src/i18n/en.ts must rerun `node scripts/export-english-catalog.mjs` | Every later Line C and theme task brief says so; C6 must regenerate en.json when it merges after C1 |
| C6 | es.ts edited (new keys), conflicts with C2's removal of es.ts | C2 removes es.ts after C6 merges and moves the keys into the Spanish pack |
| C6 | invocation picker empty (no route lists a project's past runs); definition_setting picker lists only agent prompt/model/effort; data_file placeholders like {run_id} unfilled; a missing data file shows the error, not the empty state | C7 (runs, proposals) owns the run list route and placeholders; picker breadth to C7; empty-state follow-up in C7 |
| C3 | The app can't install plugins until C8 sends the confirmed notice hash | C8 must land on epic/EPC-026-line-c before Line C leaves the epic |
| C3 | Rollback has no body; it treats the restored version's notice as confirmed only if the record had one | Reviewer judges; if weak, C8 adds a notice confirm to rollback |
| C3 | Host listener tool missing from the trust review; unknown uses_grants tokens accepted; `plugin check` notice output untested | C8 (trust review shows the listener); unknown tokens → C4 refuses them with the host API; CLI test → C10 |
| C1 review | pack_store.rs link swapped between check and open is read (TOCTOU; FIFO hangs); crash leftovers never cleaned and a pack mid-replace can vanish; minor: unreadable manifest listed compatible, replaces_version unchecked; LANGUAGES.md §4 codes | C1-FIX (before the themes line reuses pack_store.rs in PACK-01) |
| C2 | PackNotice.tsx is a locked trust surface on the themes epic, but <Protected> exists only there | C2 builds it self-contained; when the two epics meet, the theme side wraps it (owner: PACK-03 / merge to dev) |
| C2 | es.ts removal conflicts with themes-epic and C6 edits to es.ts | Resolve at merge: keys move to the languages/es pack; es.ts stays deleted |
| C6 review | Daemon doesn't honour `open_arguments` (plugin_host_routes.rs:758-781): no secret scan, no 256 KiB cap, no scope; declared forms get 422; list/multi_select/definition_setting values can't pass | Added to C4's scope (orchestrator message to the C4 builder) |
| C6 review | C7's row lacks PluginSlotHost.tsx and any daemon file, so it can't deliver the data_file placeholders or the run-list route; a required invocation field makes its form unsendable | C7's row gains PluginSlotHost.tsx, the placeholder fill, and a project run-list route (daemon file named at dispatch) |
| C3 review | Until C8 lands: every plugin installed before C3 is needs_approval and drops out of runs, agent list, actions and host modules; the app can't approve it; app updates get 409 | C8 must land before Line C leaves the epic (hard condition for the hand-off to the user) |
| C3 review | Bidi/invisible characters pass the shared notice text check (extension_pack.rs:161); the themes epic logged the same as its gap (9) | Fixed in C3's fix round on Line C; the themes epic takes it at the dev merge (resolve any extension_pack.rs conflict in favour of both) |
| C3 review | `plugin check` notice output untested; plugin_check_integration.rs is in no row | C10's row gains crates/flow-daemon/tests/plugin_check_integration.rs |
| C6 fix check | Notes 7–9: draw caps and moving a destructive first button into the menu → C7; raw <button> → themes SWEEP (PLUGVIEW-01); worker cold start only if a plain pattern is ever cut | as listed |
| C1-FIX | pack_store API changed: write_lock() → store.writing(); read/record → store.open(id).read()/.record(); check_source_folder → open_source_folder | PACK-01 brief uses the new API when it reuses pack_store.rs for themes |
| C3 fix round | Command-line caps chosen by the builder: 200 chars a part, 1,000 a command line; ZWNJ/ZWJ stay allowed in notice texts | Accepted (orchestrator); documented in PLUGINS.md by C8 |
| plugins/knowledge (3daeff8) | Host version: manifest asks host_api {2,2} per §6.2; the host stays 1 until C5, so the plugin can't run in the app before C5 | Keep {2,2} (§6.2 wins). C5 raises the host to 2; the dev sync (C10) installs it after C5 |
| plugins/knowledge | Switch delivery: brain_write and knowledge_enabled stay in uses_grants until C11 delivers PROMETHEON_AGENT_SWITCHES_JSON | C3 already accepts both tokens; C11 removes them from the plugin's uses_grants in the same hand-off |
| plugins/knowledge | No marker syntax for switch sections in skill text (§6.13); kept `prometheon:grant:brain_write` | C11 defines `prometheon:switch:<id>` and reads the old marker |
| plugins/knowledge | No plugin localization: plugins aren't told the app language, so views are English only (the compiled screens had Spanish) | Contract follow-up CONTRACT-C1 (before C5): host passes PROMETHEON_LANGUAGE (tag) to the plugin server and view data refreshes on language change; plugin ships its own strings |
| plugins/knowledge | Per-turn surface can't be hidden before its file exists; key_value has no format; refusal reason shown only when not marked error; header-action auto form marks every argument without a default required; graph drawn as an indented list; open_surface can't target an inspector panel for a run | C7 (missing-file → empty/hidden, header form optional args); CONTRACT-C1 (key_value format, refusal wording, open_surface target); graph radial drawing → PLUGVIEW (themes) |
| C2 | Out-of-row edits: main.tsx, KeyboardShortcutsModal, palette English/Spanish toggle removed (palette.toEnglish/toSpanish keys gone), builtinSections, workerApiClient parseAppSettings bug fix (locale.language was dropped; pre-existing), ~45 test files | Reviewer judges; the parseAppSettings fix is a real pre-existing bug and is kept |
| C2 | Folder install button (FolderPickerModal path) has no test | C8 adds it with the plugin install dialog tests |
| C2 | Spanish text now lives in languages/es (built from C2's saved es.ts table plus C6's new keys) | languages/es repo task (step 3) |
