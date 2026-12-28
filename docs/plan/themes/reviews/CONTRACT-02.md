# EPC-025 review: CONTRACT-02 (theme pack wire types)

Reviewed 2026-12-27 against the row CONTRACT-02 of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4, the spec row THEMECONTRACT-01 and §4.6 and §6 of `docs/plan/LINE-C-THEMES.md`, `crates/flow-contracts/src/extensions.rs` and `languages.rs` (parity), `docs/plan/themes/TASK-RULES.md`, and the orchestrator's rulings in the last CONTRACT-02 row of `docs/plan/themes/GAPS.md`, read as requirements. Also against contract v1.1 on `task/CONTRACT-03` (`fd006b61`). Diff `4029a671..task/CONTRACT-02`, tip `a07d3532`: 9 files, +1599 −17. Line numbers below are those of the tip.

Nothing was edited in the worktree or in the main checkout, and no server was started. Cargo ran on the task tree with `CARGO_TARGET_DIR=target/wt-CONTRACT-02`, at a five-minute load of 2 to 4; the tree was clean before and after. Every probe is in the scratch folder `rev-CONTRACT-02/`. The gate stays the orchestrator's.

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-02 | `a07d3532` | **BLOCK**, four findings to fix (1 is shared with CONTRACT-03), five small ones for the same pass |

The shapes are sound and the trust model has no hole on the wire. What blocks is small and all of it is cheaper before ENGINE-02 and PACK-04 build on these types: one exported name that collides with CONTRACT-03, two rulings that the types do not carry yet (where a preview's pictures load from, and the pack id grammar), and one refusal the UI cannot word because its numbers have no unit. Of the four, only finding 3 changes a shape, by one field.

## The checks asked for

| # | Asked | Result |
|---|---|---|
| 1 | Optional fields: old settings, Diagnostics and error JSON still read; new fields skip when unset | Holds. `themes` is a serde default, not an `Option`, so it is always written. |
| 2 | No trust bypass: `dev` only labels, no request claims `bundled`, the notice hash is echoed, raw CSS consent is a notice hash | Holds on the wire. The ruling's words are not in the comment (finding 6). Two notes for the engine. |
| 3 | The flattened install record still reads as the shared record | Holds. The other way round does not (short take 2). |
| 4 | `AppearancePreferences` losing `Copy` | Harmless. |
| 5 | The open maps are bounded somewhere | Holds; the places are listed under "What holds" 5. One bound has no home: the body of the two POST routes (finding 9). |
| 6 | The refusal shape lets the UI word every refusal from the catalog | By code, yes: 20 codes, each with typed fields. By cause, no: `too_large` has no unit (finding 3), and `bad_asset` and `raw_css_invalid` carry their cause as English text (finding 5). |
| 7 | Bindings regenerated, not hand-edited | Holds, byte for byte. |
| 8 | Files outside the row are compile-only | Holds. |
| 9 | `ThemeTouch` equals the `touches` names of contract v1.1 | Equal, in the same order. The name `ThemeTouch` itself is exported by both tasks (finding 1); one doc line is narrower than v1.1 (finding 7). |

## What holds

1. **Optional fields.** Probed with a small crate on the task's `flow-contracts`:
   - `{"appearance":{"theme":"dark","density":"compact","motion":"reduced"},"start_page":"flows"}` reads as `AppSettings` and writes back identical. `AppearancePreferences::default()` writes `{}`; the three new keys as `null` read and write `{}` (`preferences.rs:146-154`).
   - `{"status":422,"detail":"x","fields":[]}` reads as `ApiErrorEnvelope` and writes back identical (`projects_agents.rs:1089-1091`).
   - `{"plugins":[],"language_packs":[]}` reads as `DiagnosticsExtensions` (`diagnostics.rs:159-160`, and the test at `themes.rs:837-857`). It writes back with `"themes":{"packs":[],"raw_css_enabled":false}`: a default, never skipped. In TypeScript it is `themes?: DiagnosticsThemes` (`bindings.ts:3721`). Nothing in the daemon or the UI reads the extensions list yet, so nothing compares it.
   - App defaults: `effects: auto`, `raw_theme_css: false`, no `theme_pack` (`preferences.rs:225-227`), and the leaf test names the two new paths.
2. **Trust, as far as types can hold it.**
   - `InstallThemePackRequest.dev` is a `bool` (`themes.rs:563-566`). A body with `"origin":"bundled"` reads and the key is dropped; `"dev":"bundled"` does not read. `ThemePackOrigin` appears only in what the daemon writes (`:601`, `diagnostics.rs:121`). No type gives `origin` an effect.
   - `confirmed_notice_hash` is required: a body without it, or with `null`, does not read (`:554`). The preview hands it out at `notice.notice_hash` (`:441`), where KIT-01's driver was told to read it, and the record keeps it (the shared `PackInstallRecord`).
   - Raw CSS consent is a hash in all three places: the install request (`:558-562`), the PUT body (`:576-578`) and the record (`:602-605`). The raw notice hash covers id, version and stylesheet (`:412-413`), so an edited stylesheet no longer matches a recorded consent. Both routes say `raw_css_off` while the switch is off.
   - Project overrides cannot reach appearance (`ProjectPreferenceOverrides` holds `default_cli` and `default_max_parallel_cards` only), so no workspace file turns the switch on or picks a theme.
3. **The install record.** `{"installed_at_utc_ms":7,"confirmed_notice_hash":"h","content_hash":"c","origin":"bundled","confirmed_raw_css_notice_hash":"r"}` reads as `PackInstallRecord`; the theme's own two keys are read past. That is what `extensions.rs:71-72` asks: beside the record, never inside it. In TypeScript it is `{ origin, confirmed_raw_css_notice_hash? } & PackInstallRecord` (`bindings.ts:14278`), and the time is still a `number`.
4. **`Copy`.** `AppearancePreferences` is built or read in five places (`flow-contracts/src/preferences.rs:221`, `:348`; `flow-engine/src/preferences.rs:263`, `:302`; `flow-daemon/src/settings.rs:997`), four of them tests, none of which copied it. The whole workspace compiles and lints clean, all targets. The resolver and the settings PATCH work on JSON, so the new leaves need no code there.
5. **Where the open maps are bounded.** `ThemeJsonObject` (`themes.rs:79`) fixes no key and no size. The bounds are:
   - Files and counts: `definitions/theme-contract.json` `assets.limits` (`:1524`: 64 assets; manifest 16 KiB, theme 512 KiB, icons and vectors 1 MiB each, raw CSS 256 KiB, pack 16 MiB, compiled stylesheet 256 KiB, 64 installed) and `assets.kinds` (`:1514`: font 2 MiB and 8 of them, picture 4 MiB and 4096 px a side, sound 512 KiB), with 64 drawings and 8 paths an icon. `themes.rs:12-13` points there. Checked by `flow-engine` in ENGINE-02 (`theme_pack.rs`, `pack_common.rs`), which takes the contract as an argument.
   - Depth: `serde_json` stops at 128 levels. An object nested 200 deep does not read as `ThemePackTheme`.
   - A request body: axum's default of 2 MiB, which the daemon raises per route (`sessions_routes.rs:1151` counts the base64 third). No theme route exists yet.
   - What the daemon answers: each list of a report at 200 (`themes.rs:75`, `:291`); the runtime sections hold only what the checked theme sets.
6. **Parity with language packs.** Same tags and field names for the source, preview, install request, installed pack and list; same codes where they mean the same (`unreadable`, `unsupported_schema_version`, `invalid_manifest`, `needs_newer_core`, `secret_found`, `nothing_to_use`, `notice_not_confirmed`, `already_installed`, `not_installed`, `too_many_packs`). One difference, for the better: `unusable` is the refusal itself (`:627-630`), where a language pack has a sentence.
7. **Against the contract.** `ThemePackAsset` is `id`, `kind`, `file`, `axes` (`:138-149`): weight and style left the manifest for the faces of a font value in CONTRACT-01's fix round. `indistinct_status` of spec §6.6 is rightly gone: `status_rule` (`theme-contract.json:682`) lets status colors repeat. The reserved ids answer `builtin_theme` with the id. `BUILTIN_THEME_ID` is `base` (D-101).
8. **Bindings.** A fresh `export-types` into the scratch folder equals the committed `bindings.ts` byte for byte. The diff takes away four lines, all comment text. All 33 new types are registered (`export.rs:673`, `:1180-1209`, `:1293-1295`). None of the 33 names is exported by another module of `packages/contracts/src/index.ts` at this tip.
9. **Scope.** Three files outside the row: `projects_agents.rs` +3 (the optional `theme_refusal`, which the task names), `flow-daemon/src/error.rs:237` and `triggers_service.rs:1267` (`theme_refusal: None` in the two struct literals). No `packs.rs` and no edit to `languages.rs`: P0 landed the shared types as `extensions.rs`, and the language shapes are untouched.

## Runs

- `export-types` to a scratch file, then `cmp` with the committed file: equal.
- `cargo test -p flow-contracts --lib`: 188 pass, five of them in `themes`.
- `cargo check --workspace --all-targets` and `cargo clippy --workspace --all-targets -- -D warnings`: exit 0.
- `cargo test -p flow-engine --lib preferences`: 4 pass. `cargo test -p flow-daemon --lib settings`: 11 pass.
- A probe crate with a path dependency on the task's `flow-contracts`: 39 JSON cases.
- `tsc` on the `bindings.ts` of this tip beside the `themeContract.generated.ts` of `fd006b61`, and beside that of `4029a671`.
- Not run: the TypeScript build of the workspace, the UI tests and the rest of `cargo test`.

## Findings to fix

1. **`ThemeTouch` is exported twice once CONTRACT-03 is in** (`packages/contracts/src/bindings.ts:14580` here; `themeContract.generated.ts:14` at `fd006b61`; `index.ts:1` and `:23` re-export both files whole).
   - Fails: the two tasks share no file, so git merges them without a word. Then `tsc` stops at `index.ts`: `error TS2308: Module './bindings' has already exported a member named 'ThemeTouch'`. Probed with the two files as they are; with the generated file of the merge base it compiles. Each tip passes its own gate, so the first gate to see it is the one after the second merge. The review of CONTRACT-03 does not have it.
   - Also: nothing ties the two lists together. They are equal today because two people typed the same ten names.
   - Fix: one side renames. The generated side is the natural one: its other names end in `Name` (`ThemeLayerName`, `ThemeFlagName`), CONTRACT-03 has a fix round open, and `ThemePackMode` here already stepped around the generated `ThemeMode`. Then one test in `themeContract.test.ts` that `THEME_TOUCHES` holds every member of the binding's `ThemeTouch` and nothing else.

2. **A preview has nowhere to load its pictures and fonts from** (`themes.rs:452-455`, `:538-541`). Ruling: preview assets are data URLs in the preview. The comment on `ThemeCompiledAsset.path` says the opposite of what that needs: a path "without the daemon's own address", and "the app joins the two".
   - Fails, one way: PACK-01 puts `data:image/webp;base64,…` into `path`, and the client of PACK-04 joins as told: `http://127.0.0.1:<port>data:image/webp…`. The specimen shows no backdrop and falls back on every font, and the person confirms an install without having seen the look.
   - Fails, the other way: PACK-01 reads the comment and answers `/api/themes/<id>/assets/<hash>.<ext>` for a pack that is not installed. Every asset is a 404. For an update the id is installed, with other hashes, so it is a 404 again.
   - PACK-04 depends on this task alone, so it may start before PACK-01 has an opinion.
   - Fix: say it on the field. Either `path` is "a path on the daemon, starting with `/`, or in a preview a whole `data:` URL; join only the first", or the field becomes `url` with the same two forms. Add that a preview may then weigh a third more than the pack (`pack_bytes` as base64). The page policy of §4.6 takes `data:` for pictures and fonts and not for sound, which is fine while the specimen plays none.

3. **`too_large` has numbers without a unit** (`themes.rs:340-346`). "`size` and `max` are bytes, or entries for a list", and nothing in the refusal says which.
   - Fails: a manifest with 70 assets answers `{ "code": "too_large", "path": "prometheon-theme.json#/assets", "size": 70, "max": 64 }`. The one sentence of the catalog for `too_large` either formats bytes ("70 B, the most is 64 B") or names no unit ("theme.json is too large: 600000, the most is 524288"). The UI cannot tell the two by the path: a list over its cap and a text value over its byte cap are both `file#/pointer`.
   - It is already read two ways: wave 1's `ValueError::code()` sends a list with too many entries to `out_of_bounds` and a value over its bytes to `too_large` (`flow-engine/src/theme_values.rs:53-54`), while this comment sends a list to `too_large`.
   - Two caps of the contract are in neither unit: the side of a picture (4096 px) and the length of a sound (5 seconds).
   - Fix: a `unit` on the variant (`bytes`, `entries`; `pixels` and `seconds` if those two caps answer `too_large` rather than `bad_asset`), and one line that says which code a list over its cap answers, so ENGINE-02 and `theme_values.rs` agree.

4. **The pack id grammar is written nowhere** (`themes.rs:81-87`). Ruling: `^[a-z][a-z0-9_-]{1,39}$`, underscore allowed. The comment says "a short lowercase name that is a safe folder name on every system".
   - The only grammar in the repository is spec §6.2 (`LINE-C-THEMES.md:656`): letters, digits and `-`. The contract's `naming.pack_names` (`theme-contract.json:7`) is for assets, drawings and custom tokens: no lower bound and 64 bytes.
   - Fails: ENGINE-02's row sends its author to the spec for the id check. Built from §6.2, `ink_2` is refused as `unsafe_id`, and `ink_2` is a pack the plan builds (§D, THEME-07). Built from `pack_names`, `a` and a 64-character id pass, and the client's hint in PACK-04 says a third thing.
   - Fix: the grammar in the comment, as `LanguageTag` has its own (`languages.rs:84-88`): 2 to 40 characters, a lowercase letter first, then lowercase letters, digits, `-` and `_`. Name the device names of Windows there too, as the language tag does: `con`, `prn`, `aux`, `nul`, `com1` to `com9` and `lpt1` to `lpt9` all match the pattern and are not in `reserved_ids`.

## Small ones, same pass

5. **Two refusals carry a closed list of causes as English text** (`bad_asset.reason`, `themes.rs:359-365`; `raw_css_invalid.reason`, `:382-387`). The comments list them: six for an asset (wrong first bytes, animated, a link, outside the pack, not listed, missing), three for raw CSS (takes an address, not well formed, over its cap).
   - Fails: with a Spanish pack the dialog reads "El archivo grid no se puede usar: It is an animated picture." The catalog has one sentence per code (spec THEMEPACK-04) and cannot word the cause, and no language pack can translate it.
   - Fix: an enum for each (`wrong_format`, `animated`, `link`, `outside_pack`, `unlisted`, `missing`; `takes_address`, `malformed`), and raw CSS over its cap answers `too_large`, where `line` means nothing. `invalid_value.reason` and `invalid_manifest.reason` can stay text: the tail is open, the engine's `ValueError` prints no input, and language packs do the same.
   - Or the orchestrator rules that an English detail is accepted here as it is for language packs. Either way before ENGINE-02 writes `bad_asset`.

6. **Two rulings are met in shape but not in words.**
   - `dev` (`themes.rs:563-566`): add that it grants nothing. The notice hash, every check and the raw CSS consent hold as for any install. Otherwise a later task hangs a shortcut on it.
   - `raw_theme_css` (`preferences.rs:150-154`): add that an imported settings file never turns it on.
   - This diff is what opens that path. At the merge base `appearance.raw_theme_css` in a PATCH or an import is "not a setting", because the typed settings drop it (`flow-daemon/src/settings.rs:485`). From this merge on it is a field, so `POST /api/settings/import` stores `true` (`settings_portable.rs:202-216`). Nothing reads it until RAW-01, whose brief must strip it on import.
   - The same holds for `appearance.theme_pack`: any text is stored, `../../x` included. PACK-02 adds the id check beside the language one (`settings.rs:327`), and no route builds a folder from an id it has not checked.

7. **`ThemeTouch::Fonts` says less than v1.1** (`themes.rs:109-110`: "A packaged font"). In v1.1 `fonts` also counts a font token with local families only, a reference to a role, and `terminal.font`. An engine author who reads the Rust comment refuses, as `touches_mismatch`, a pack that follows the contract. Fix: say on the enum that what each name counts is the contract's (`touches.names`), and drop or correct the line.

8. **The report cannot carry an advisory** (`themes.rs:302-304`: "Each meets its floor: one that does not is a refusal, never a warning"). v1.1 adds `contrast_advisories` (`theme-contract.json:2310` at `fd006b61`), which go "in the report of an install" with ratio and floor, and never refuse.
   - Fails: a pack whose ANSI blue is 2.1:1 on the terminal background. ENGINE-06 either drops the advisory, against v1.1, or puts it in `contrast`, and a UI that draws that list as passed rows shows 2.1:1 as passing.
   - Fix: `advisories: Vec<ThemeContrastResult>` with a serde default, skipped when empty.

9. **Nothing says what bounds the body of the two POST routes** (`themes.rs:36-40`). `languages.rs:39` names its constant; here the cap is `pack_bytes` in the contract, which does not say whether it counts the files or the single-file form with its base64. Fails: with the default, an inline pack over 2 MiB is a bare 413; with `pack_bytes`, a 13 MiB pack installs from a folder and not from the browser. Fix: one sentence here, and the contract says what `pack_bytes` measures.

## Short takes, none blocking

1. **`{"use": true}` with no hash reads** (`themes.rs:571-579`). RAW-01 answers `notice_not_confirmed`. And "used" has to mean that the recorded hash equals the pack's current raw notice hash, not that one is recorded: `:602-605` only says "Missing: not used".
2. **A record without `origin` does not read** (`missing field origin`, `:601`). THEMEPACK-01 wants the pack store "the one the language packs use". If that store writes the shared record, every theme it installs is unreadable. Either the store is generic over the record, or `origin` gets a default of `user`.
3. **A manifest that names a touch, an asset kind or a mode this core lacks does not read at all** (`unknown variant cursors`). So "a name the contract lacks is reported and ignored" does not hold for those three lists. ENGINE-02 should read `schema_version` and `core.min` from the raw JSON first, so that such a pack answers `needs_newer_core`. For an inline source the typed body fails in the extractor before any `theme_refusal` can be written; PACK-01 takes that body leniently.
4. **`compiled_hash`** (`:499-501`) does not say whether it moves when `raw_css_path` comes or goes. If it does not, a second window keeps a withdrawn raw stylesheet until it reloads. RAW-02 should watch `report.raw_css.used` as well.
5. **Diagnostics and paths.** `unusable` and `refused_bundled` put a refusal into a problem report (`diagnostics.rs:130-131`, `:136-139`). `unreadable.detail` must not hold an absolute path there; the plugin entry promises "no path and no URL".
6. **`BuiltinTheme.name`** (`:638`) is the daemon's English. The picker should word the built-in look from the catalog.
7. **`contrast`** is capped at 200 like every list, but has no count beside it, so the UI cannot say how many more were measured.
8. **The manifest cap is in two places**: `PACK_MANIFEST_MAX_BYTES` (`extensions.rs:30`) and `assets.limits.manifest_bytes`. Both are 16384 today.
9. **A pack whose installed manifest no longer parses cannot be listed**, since `manifest` is required (`:612`). Language packs have the same hole.

## For the orchestrator

- **Merge order.** Finding 1 has to be settled before the second of CONTRACT-02 and CONTRACT-03 merges, whichever that is.
- **Size.** 1,004 hand-written lines against the 650 cap, and the row has no `[size-ok]`. `themes.rs` is 362 lines of types, 255 of comments and 219 of tests; no logic, nothing dead. The bindings add 595 generated lines.
- **Row against diff.** No `packs.rs` (P0 made it `extensions.rs`). `theme_packs` became `themes`, as ruled. The authored theme is one open map, not six: a voice is a slot, the drawings are a file of their own, an effect is a property of a part style.
- **Gaps the log has no ruling for.**
  - The art-slot section: the contract lists the art slots (`assets.slots`) and no section of `theme.json` that fills them; the runtime object has `art`. The contract needs the section before ENGINE-02.
  - `vectors` on the manifest, `axes` on a font asset and `raw_css_path` on the compiled theme: the diff's choices agree with the contract and the spec. Confirm them.
- **One gap of mine.** APPEARANCE-02 marks the configured default pack. The values in force name it only while `appearance.theme_pack` is unset, so once the person picks another theme the UI cannot know it. `ThemesListResponse` needs an optional `default_pack`.
- **Contract data.** The pack id grammar as `naming.pack_id`, and what `pack_bytes` measures.
- **Briefs.**
  - ENGINE-02: the id grammar with the device names; the unit and the code of each cap; `core.min` before the typed manifest.
  - PACK-01: data URLs in the preview; the body cap; a lenient inline body.
  - PACK-02: check `appearance.theme_pack` at write.
  - RAW-01: strip `raw_theme_css` from an import; `used` by equal hash.
