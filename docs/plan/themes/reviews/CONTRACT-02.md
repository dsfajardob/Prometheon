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

## Fix check (a17095e0)

Checked 2026-12-27. The delta is `git diff a07d3532 a17095e0`: one commit, 7 files, +475 −112. Same method as above: nothing edited in the worktree or in the main checkout, cargo on the task tree with `CARGO_TARGET_DIR=target/wt-CONTRACT-02` at a five-minute load between 5.8 and 7.5, the tree clean before and after, every probe in `rev-CONTRACT-02/`. Contract v1.1 is on `epic/EPC-025-themes` now, so the fix was probed on an in-memory merge of `a17095e0` with the epic tip (`git merge-tree`): no conflict. Line numbers below are those of `a17095e0`.

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-02 | `a17095e0` | **PASS**. The four findings and the five small ones are fixed, the four extra calls hold, and both open points are ruled below. Six leftovers, none blocking |

### The four findings

1. **`ThemeTouch` exported twice: fixed.** The Rust side is `ThemePackTouch` (`themes.rs:127`, `bindings.ts:14611`), with the same ten values. The old name is gone from `crates/` and `packages/contracts/src`.
   - `tsc -p packages/contracts` on the merged tree: exit 0. Control: the same tree with the bindings of `a07d3532` stops at `index.ts(23,1)` with TS2308 again.
   - On the merged tree the two lists are one type. A probe file in which `ThemePackTouch` and the generated `ThemeTouch` must each take the other compiles, and stops compiling when one side gains a member.
   - Not done, and not possible on this branch, which still has contract v1: a committed test that ties the two lists (leftover 1).
2. **A preview's assets: fixed.** `ThemeCompiledAsset.path` names its two forms (`themes.rs:545-553`): a path on the daemon that starts with `/`, which the app puts the daemon's address before, or in a preview a whole `data:` URL, which it never does. The preview says that its assets are `data:` URLs and that it may weigh a third more than the pack (`:637-640`). `preview_path` says it is the first form (`:725-726`).
3. **`too_large` has a unit: fixed.** `unit: ThemeSizeUnit` on the variant (`:433-438`), one of `bytes`, `entries`, `pixels` and `seconds` (`:351-361`). It is required: a `too_large` without it does not read, which is right while nothing writes the code yet. The comment says which code a list answers (`:430-432`), and it is the one wave 1 already sends (`flow-engine/src/theme_values.rs:53`).
4. **The pack id grammar: fixed.** It is on the type (`:94-100`) and in three constants (`:84-88`: the pattern, 2 and 40), with the reserved ids, the device names of Windows and the code each answers. A test builds the pattern from the two lengths (`:982`). The device list is wider than mine by `com0` and `lpt0`. As far as I know Microsoft's list of names to avoid has both; I did not look it up here, and refusing two more ids costs nothing either way.

### The five small ones

5. **Closed causes: fixed.** `ThemeBadAssetCause` (`:366`, six members) on `bad_asset` (`:456-459`) and `ThemeRawCssCause` (`:384`, two) on `raw_css_invalid` (`:477-480`). A cause outside the list does not read. Raw CSS over its cap answers `too_large` in bytes (`:427-428`). The constructs under `takes_address` are those of spec §4.6 (`LINE-C-THEMES.md:384`), word for word. `ThemePackRefusal` says which two `reason` fields stay text and why (`:394-396`).
6. **The two rulings in words: fixed, and one of them is now enforced.** `dev` "is a label and grants nothing" (`:664-667`). `raw_theme_css` is turned on "never by a file" (`preferences.rs:154-156`), and the import now does that (extra call 3).
7. **`Fonts`: fixed** (`:130-131`). The enum also says that the contract decides what each name counts (`:121-122`).
8. **Advisories: fixed.** `advisories` on the report (`:337-341`), a serde default, skipped when empty. A report without the key reads and writes back unchanged. Its comment is narrower than the contract (leftover 2).
9. **The body cap: fixed.** `THEME_PACK_BODY_MAX_BYTES` is 24 MiB (`:77-82`) and the two routes name it (`:41`). The new test reads `pack_bytes` and `raw_css_bytes` from the contract and holds the constant above what they need (`:982`): 16 MiB as base64 is 21.3 MiB, 256 KiB of raw CSS with every byte as a six-character escape is 1.5 MiB, together 22.8 MiB. The JSON parts travel as JSON values (`ThemePackFile`, `:241-255`), so they do not grow. Both limits are the same numbers in v1.1.

Also taken from the short takes and the notes: the consent hash (`:679-680`, `:706-708`), the manifest a newer core wrote (`:180-183`), `compiled_hash` (`:598-599`), no path in Diagnostics (`diagnostics.rs:129-131`, `:136-137`), the built-in look's name (`:743`), `default_pack` (`:756-760`, optional; a list without it reads and writes back unchanged) and `art` (`:230`, leftover 5). Short takes 7, 8 and 9 were left as they are, which is fine.

### The four extra calls

1. **`pixels` and `seconds`: right.** Both caps are contract data (`assets.kinds.image.max_side_px` 4096, `assets.kinds.sound.max_seconds` 5). As `bad_asset` they would lose the two numbers the sentence needs. "Rounded up to a whole second" keeps `size` above `max` for anything over the cap: 5.2 seconds is 6 against 5.
2. **`items` on `out_of_bounds`: right.** It keeps wave 1's mapping instead of moving a list's count to `too_large`, and it can say too few, which the contract needs (`min_items` in nine places). It is skipped when false, so a plain `out_of_bounds` has the shape it had: `"items": false` reads and is written without the key.
   - The comment's rule of thumb is a little off (`:430-431`). Of its three examples only a dash is bounded with `min_items` and `max_items`; a shadow has `max_layers` and an icon `max_paths`. The examples settle it. Where the contract gives only a most, ENGINE-02 sends the real fewest as `min`.
3. **The import leaves out only `true`, and only while the switch is off: right** (`flow-daemon/src/settings_portable.rs:122-134`, `:230-254`).
   - Proved by the new integration test (`tests/settings_portable_integration.rs:221`). Off, and the file says `true`: the key is left out, `refused` names `appearance.raw_theme_css` with the code `not_imported`, and the rest of the group is applied. On, and the file says `true`: nothing is refused and nothing changes. The file says `false`: applied, and named under `changed`.
   - Letting a file turn the switch off is the safe direction. Off drops raw CSS from every pack, the preview names the change before the person applies it, and consent stays per pack in the install records, which no settings file carries. Refusing the key both ways would make a file exported with the switch on show a refusal on the very computer it came from, for no gain.
   - Read, not run: the current value is read under the settings write lock and the write happens under the same lock (`:230`, `:322`); what is written is the value the key was taken out of, never the file's own; any value but the boolean `true` goes on to the typed check, and only the boolean `true` reads as on there; a dry run builds the same preview (`:314`). The other writers of the settings are `PATCH` and `PUT /api/settings`, the routes Settings itself uses.
   - It is behaviour in a file outside the row, and it belongs here. This diff is what made the key a setting, so without the change the epic would hold commits where an import turns the switch on.
4. **The doc-only lines: fine, as promises that three later tasks keep.** No type can hold them, so each goes into a brief with a test.
   - `compiled_hash` never covers the raw CSS (`:598-599`): RAW-02 reads `report.raw_css.used`.
   - Consent without a hash, or with another hash than the pack's, answers `notice_not_confirmed` (`:679-680`), and raw CSS is used only while the recorded hash equals the pack's raw notice hash as it is now and the switch is on (`:706-708`): RAW-01.
   - `schema_version` and `core.min` are read from the plain JSON before the typed manifest (`:180-183`): ENGINE-02.

### The two open points, ruled

- **`origin` stays required and has no default. PACK-01 writes it on every install** (`:705`).
  - No theme record exists before this epic, so nothing old has to read. A default would turn a record that lost the key into a `user` pack without a word, and the dev sync would no longer know that pack as one of its own to refresh (`:664-665`).
  - For PACK-01: the store it shares with the language packs writes the caller's record whole (generic over the record, or the theme code writes `install.json` itself). It writes `user`, `bundled` or `dev` on its three paths and never reads `origin` from a request.
  - A folder whose `install.json` does not read as `ThemePackInstallRecord` is not an installed pack: not listed (`record` is required on `InstalledThemePack`, `:720`), not worn, and an install of that id goes through as a new one. One test for that.
- **`pack_bytes` is the sum of the pack's files.** That is every file of the pack at its own size, as it lies in a folder: the manifest, `theme.json`, `icons.json`, `vectors.json`, the raw CSS and each listed asset. It is never the weight of the single-file form.
  - One pack must get one answer whichever way it travels, and the 24 MiB body cap and its test are sized on this reading.
  - For the contract, wording only, in its next edit: a line at `assets.limits` (`theme-contract.json:1738` on the epic) that says so and that the base64 of the single-file form is not counted. The same line should say how a JSON part that arrives inline is measured, as the bytes the host writes, because `theme_bytes`, `icons_bytes` and `vectors_bytes` raise the same question.

### Left over, none blocking

1. **No test ties `ThemePackTouch` to `touches.names`.** They are equal today because two people typed the same ten names. After the merge one test does it: in `themes.rs`, beside the new test that already reads the contract (`:982`), compare the ten variants as written with the keys of `touches.names`. At the merge, or in ENGINE-02.
2. **The comment on `advisories` says less than the contract** (`:337-338`: "the terminal's ANSI colors on its background"). On the epic `contrast_advisories` (`theme-contract.json:2384`) has 26 pairs: 16 ANSI colors on `term-background`, and 10 on `canvas` (six status colors, four edge colors). It also takes every edge paint at its opacity. ENGINE-06 follows the contract. Drop the words in the brackets when the file is next touched.
3. **`wrong_format` says "first bytes"** (`:367`). A picture or a sound with the right first bytes that cannot be measured (cut short, no size or length to read) has no cause of its own, and the engine has to measure both. `wrong_format` is the nearest: ENGINE-02 uses it and widens the line by a few words.
4. **`not_imported` is shown in the daemon's English.** The import list words three codes from the catalog and prints `message` for any other (`packages/canvas/src/settings/DataStorageSection.tsx:50`). The UI task that puts the raw CSS switch into Settings adds the code to `REASONS` with a catalog line.
5. **`art` is this diff's name** (`:230`). It is the name the runtime object already had, and the wire fixes no key, so nothing breaks. The contract on the epic still has no line for it: `sprites`, `graph`, `terminal`, `annotations` and the tokens each have a `json` line, and the art slots and the sound slot (`assets.slots`, `theme-contract.json:1749`) have none. The log has no ruling either. Rule the two names and put them into the contract before the engine task that reads them.
6. **The constants do not reach TypeScript.** `THEME_PACK_ID_PATTERN` and the body cap are Rust constants, and the bindings carry types only. PACK-04's hint under the id field would type the pattern again. `naming.pack_id` in the contract ("Contract data" above) gives it to both sides through the generated file.

### Runs

- `export-types` to a scratch file, then `cmp` with the committed `bindings.ts` of `a17095e0`: equal.
- `cargo test -p flow-contracts --lib`: 189 pass, six of them in `themes`.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0.
- `cargo test -p flow-daemon --test settings_portable_integration`: 3 pass, the new one among them. `cargo test -p flow-daemon --lib settings`: 11 pass.
- A second probe crate on the task's `flow-contracts`: 15 JSON cases.
- `git merge-tree` of `a17095e0` with the epic tip, twice, because KIT-01 was merged into the epic meanwhile (seven files, none under `crates/` or `packages/contracts`): clean at `23d975fe` and at `4520f971`. `tsc -p packages/contracts --noEmit` passes on both merged trees. The control and the type probe ran on the first.
- Not run: the gate, the TypeScript build of the workspace, the UI tests and the rest of `cargo test`. The new test of `themes.rs` was not run against contract v1.1; the two limits it reads are the same numbers there.

### For the orchestrator

- **Merge.** Clean on the epic tip, and `tsc` passes on the result. Add the test of leftover 1 at the merge or hand it to ENGINE-02.
- **Size.** This round is +475 −112. Against `4029a671` the task is now 11 files, +1965 −20: `themes.rs` is 1,019 lines and `bindings.ts` accounts for 713 changed lines. The row still has no `[size-ok]`.
- **Scope.** `settings_portable.rs` (+40) and its integration test (+56) are outside the row and are no longer compile-only. Accepted, for the reason under extra call 3. RAW-01 has nothing left to strip; it keeps the test.
- **Next contract edit**, wording and data only: `naming.pack_id` (the pattern of `themes.rs:84`), what `pack_bytes` counts, and a `json` line for the art slots and for the sound slot. It can ride with the two path rules logged for KIT-05.
- **Spec.** §6.2 (`LINE-C-THEMES.md:656`) still gives the id grammar without `_`.
- **Briefs**, in place of the list above:
  - ENGINE-02: the id check from the constants, with the device names and the reserved ids; the code and the unit of each cap (`too_large` in `bytes`, `entries`, `pixels` or `seconds`; a list that is a value answers `out_of_bounds` with `items`); `schema_version` and `core.min` before the typed manifest; `wrong_format` for a file it cannot measure.
  - ENGINE-06: a pair of `contrast_advisories` under its floor goes to `advisories`, never to `contrast`.
  - PACK-01: `data:` URLs in the preview; the body limit of the two POST routes raised to `THEME_PACK_BODY_MAX_BYTES` (axum's default is 2 MiB); a lenient inline body; `origin` written on every install, and a record that does not read means not installed.
  - PACK-02: check `appearance.theme_pack` at write; `default_pack` in the list; no path in a refusal that goes into Diagnostics.
  - PACK-04: two sentences for `out_of_bounds`, one per unit for `too_large`, one per cause for `bad_asset` and `raw_css_invalid`; never put an address before a `data:` URL.
  - RAW-01: keep `import_never_turns_raw_theme_css_on` green; raw CSS used only by equal hash; `notice_not_confirmed` without one.
  - RAW-02: watch `report.raw_css.used`, since `compiled_hash` does not move with it.
