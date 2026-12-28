# EPC-025 review: ENGINE-02

Reviewed 2026-12-27 by an independent Opus reviewer (not the implementer). Checked against the ENGINE-02 row of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4 and its §B.2 to §B.5, spec THEMECONTRACT-03 and §6.2 to §6.7 of `docs/plan/LINE-C-THEMES.md`, `definitions/theme-contract.json`, `crates/flow-contracts/src/themes.rs`, the rulings in `docs/plan/themes/GAPS.md` and `docs/plan/themes/TASK-RULES.md`. The diff is `25b767b2..task/ENGINE-02`, tip `c5ccc9f5`. Line numbers below are those of the tip. The epic is now at `1024e201`; its one change to these paths since the base is `651e5a43`, which edits the contract's `protected` files. `git merge-tree` is clean.

| Task | Tip | Verdict |
|---|---|---|
| ENGINE-02 | `c5ccc9f5` | **BLOCK**: three blocking findings, each a small fix. (1) A moving PNG passes the still-picture check. (2) Numbers written as text skip the sprite flash cap, the meter zone rule and the icon grid. (3) A reference to a dropped custom color stays in the theme the checker returns and gets past the scrim's alpha floor. Five more findings belong in the same round. Everything else the row asks for holds |

Scope: `extension_pack.rs` (+52 −1; this is the row's `pack_common.rs` under its existing name), `language_pack.rs` (+5 −13), `lib.rs` (+2), `theme_contract.rs` (new, 1,496 lines), `theme_pack.rs` (new, 3,748 lines), `theme_values.rs` (+73 −20, ordered by the CONTRACT-01 ruling in GAPS), and 72 fixtures (70 hostile packs plus `_valid` and `_rich`). No file outside the row and that ruling. Size is finding 7.

Method: I read all four Rust files in full. I ran the branch's own tests (`cargo test -p flow-engine --lib -- theme_ language_pack extension_pack`: 40 passed, 1 ignored) and `cargo clippy -p flow-engine --all-targets -- -D warnings` (clean). I also wrote 120 hostile packs of my own, run through the public `check_theme_pack` in a scratch copy, each under `catch_unwind` and timed. Their IDs are cited below.

## What holds (the points the brief asked me to confirm)

1. **Nothing panics, and the deny lints are kept.** The 120 probes produced 0 panics. Outside the tests there is no `unwrap`, `expect`, `panic!`, `unreachable!` or `unsafe`. The only direct indexes are constant indexes into fixed arrays (`:866`, `:988`). Every slice is read with `get`. The ISO box walk always moves forward (a box size is at least its header, and size 0 takes the rest). `lib.rs` keeps `forbid(unsafe_code)` and the three denies; the diff only adds two `pub mod` lines and no `allow`.
2. **Refusals carry the code and the JSON path,** apart from findings 12 and 15:
   - The 70 fixtures pass their own test.
   - Traversal: C01 to C11 and C17 each answer `outside_pack` or `invalid_manifest` at `assets[i].file`.
   - Links (C18, fixtures 19 and 66) are refused, apart from finding 4.
   - A key with odd characters is shown by its position (`#1`) and never repeated (B04, B07, H13).
   - Secrets in an asset id, a file name, an unknown field, a JSON `\u` escape, a safe-shaped pack id or an icon path are refused at the right location (E01 to E07).
   - Cycles are caught: through a custom color with an alpha (F01), across the shared and dark blocks (F06), a color naming itself (F04), and fonts (F05, F07). The scrim floor is held through a custom color per mode (F08).
   - Every flag rule holds: tilt only while dragging, glow by variant, state and status, glass, lift, opacity, tape, animation (H01 to H14). Animation periods are held, also when written as text (H15, H16). So are the vector caps (I06, I07), the per-mode shape (J06, J07) and the asset kind and format allowed in each place (J04, J08).
3. **Size and depth are bounded.**
   - 5,000 nested arrays: serde's depth limit answers `unreadable` (A01). 120 nested objects under an unknown key: fine (A02).
   - Numeric edges, among them 1e308, 2^64, NaN, Infinity, an exponent, `0x6`, a NUL byte, a u64 schema version and a contract of 2^32: all refused or held (A03 to A20).
   - Speed: 20,000 unknown keys take 106 ms (A21) and 40,000 unknown icons 336 ms (I11). The largest legal `vectors.json` (64 drawings × 32 paths of arcs) takes 236 ms (I08).
   - 65 custom tokens and 65 drawings are refused.
4. **The language pack behaves as before.** The only change in `language_pack.rs` replaces the core-range block with `check_pack_core_range`: same order (min, then max), same fields, same sentences. `check_pack_manifest_text` passes the same 200-character cap to `check_pack_text`. All 13 `language_pack` and `extension_pack` tests pass.
5. **The contract is passed in, not embedded.** `ThemeCheckContext { contract, base, core_version, builtin }`. The only `include_bytes!` of the contract is in the test modules, and `the_contract_is_an_argument` checks a pack against an edited contract. One limit, recorded under the contract gaps: the value parsers' bounds are compiled into `theme_values` (pinned to this contract by a test).
6. **The base pack passes** as the built-in one with 0 unknown names, and any other pack is refused `builtin_theme` for the id `base`.
7. **The earlier rulings are met.**
   - Radial gradients: `size` only on an ellipse; `at` from −50 to 150 for radial and 0 to 100 for conic; all pinned to the contract.
   - Fonts follow sans (BASE-01).
   - The touches test (CONTRACT-02).
   - The view box range and the count of segments against the file cap (WAVE1-A).
   - `{custom.x}` allowed as a whole value; font `faces`, `animation`, `only_with` and the guarded lists read (CONTRACT-01).

## Blocking findings

1. **A moving picture passes the still-picture check** (`theme_pack.rs:2343-2357`, also `:2364-2376` and `:2379`). The PNG chunk walk stops after 4,096 chunks and then answers "still".
   - Failure (D01): a PNG whose IHDR is followed by 4,100 empty ancillary chunks (`prVt`, 12 bytes each, about 49 KB), then `acTL`, IDAT, IEND, passes. The same file with `acTL` as its first chunk is refused `animated` (D02). Browsers act on an `acTL` anywhere before IDAT, so the picture moves. That breaks the contract's `still: true` for images, the reduced-effects promise and the sprite flash cap.
   - The same open-on-doubt shape appears twice more:
     - The WebP walk answers "still" after 64 chunks (D06). This is harmless today, because libwebp refuses `ANMF` frames without the VP8X animation flag.
     - AVIF is judged by its brands only (D04: major brand `mif1`, compatible `avif`, a top-level `moov` with a track, passes). libavif's automatic source picks the tracks when the major brand is neither `avif` nor `avis`.
   - Fix: walk PNG chunks to IDAT with no count cap (each step moves at least 12 bytes inside a 4 MiB file), and refuse when the walk ends before IDAT. Refuse when the WebP walk runs out. Refuse an AVIF with a top-level `moov`. Add D01 and D04 to `hostile/`.
2. **Numbers written as text skip the rules that compare values** (`:1638-1650` sprites, `:2791-2806` meter zones, `:1723-1726` icon grid). The field checks accept "a number, or the same number as text" (`value_types.number`). These three rules then read `Value::as_f64`, which is `None` for text, and skip.
   - Failure (I02): a sprite `{ "fps": "24", "frames": 2 }` passes and plays 12 loops a second; the same sprite with the number `24` is refused at max 6 (I01). The contract's `assets.sprite.rule` is "a sheet never flashes faster than three times a second", a photosensitivity guard. `"frames": "2"` passes the same way (I03).
   - Also: `"meter.critical-zone": "0.3"` above a low zone of 0.1 passes (I04; refused as a number, I05). An icon set with `"grid": "12"` has its paths checked against the default box of 24, so a path to 20 passes (I09; refused with the number 12, I10) and the icon draws outside its box.
   - Fix: one helper that reads these through `number_from_json`; add the three cases to `hostile/`.
3. **A reference to a custom color whose value was dropped stays in the returned theme and gets past the scrim floor** (`:1140-1158`, `:829-830`, `:2694-2737`).
   - How: a custom color whose value names an unknown token has that value reported and dropped, but its name stays in `self.custom`. Every later `{custom.c}` therefore passes `reference`. `clean` removes the value and keeps the uses, and `alphas` skips a chain that does not resolve to a literal.
   - Failure (K06): `custom.color.c = "{color.nope}"` and `color.scrim = "{custom.c} / 1"` pass. The theme returned holds `"scrim": "{custom.c} / 1"` and an empty `custom.color`. The compiler will write `var(--x-c)` for a variable that is never declared, so the scrim computes to transparent, under its alpha floor of 0.2.
   - The same happens to any color (K05: `primary: "{custom.c}"`). The doc comment at `:134-137` promises the returned theme is free of "references to unknown tokens".
   - Fix: after the custom values are checked, remove a name with no value left from `self.custom`, so its uses are reported and dropped. Make `alphas` refuse a scrim chain that does not resolve, rather than skip it.

## To fix in the same round

4. **An entry named `install.json` is never checked** (`:3065-3066`).
   - It is not listed, not scanned for secrets, not size-capped beyond the pack total, and it passes even as a link. That contradicts `:100-101`, "a link is never followed: it is refused".
   - Failure: C15, an `install.json` with `"raw_css_confirmed": true`, a notice hash and an `sk-` key, passes. C16, a link, passes.
   - It is safe today only while PACK-01 never copies or reads a source's install record.
   - Fix: give `ThemeCheckContext` an `installed: bool`, true only when re-checking `{FLOW_DATA_DIR}/themes/<id>/`. Otherwise refuse `install.json` as unlisted. Always refuse a link.
5. **A duplicate key hides a secret from the scan** (`:2058`, `:2983`, `:2483-2496`). Files are parsed into a `Value`, where the last duplicate key wins, and only that value is scanned.
   - Failure: A23, a manifest with `"name": "sk-…", "name": "Fixture"`, passes. A24 does the same in `theme.json`. The original bytes, key included, travel in the pack folder and in the single-file pack.
   - Fix: also scan the UTF-8 text of each JSON file (keep the scan of the parsed value, for `\u` escapes), or refuse duplicate keys. Language packs have the same gap, which predates this task.
6. **Guarded entries are dropped before they are checked, and leave no trace** (`:1236-1240` parts, `:1423-1427` slots, `:1571-1574` art, `:1669-1671` anchors; each calls only `notes.drop`).
   - Failure: J03, `"stop.model": "url(x)"`, passes. G03, `answer-key` with a selector key and `position`, passes. J02, a pack whose only change is faceplate's planned `"stop.model": "round"`, is refused `nothing_to_use` with no hint why.
   - Spec §6.5 says `theme check --strict` also fails "on any unknown or ignored entry". It cannot do that without the list.
   - Fix (no wire change): check a guarded entry as if it were open, then drop it. Keep the paths in a new engine-side field, `CheckedThemePack.ignored: Vec<String>`, for `--strict` and for PACK-01's report field (GAPS ruling). The judgment is in its own section below.
7. **Size.** `theme_pack.rs` is 3,748 lines (3,266 before the tests) and `theme_contract.rs` 1,496 (1,339): about 4,600 lines of code outside the tests.
   - `docs/plan/RULES.md:132` puts a realistic task at about 450 lines of formatted code outside the tests. §F.1 plans no task above about 1,500 changed lines.
   - The row's `[size-ok]` reason is "moved code", but only about 100 lines moved.
   - ENGINE-06 (contrast) and ENGINE-07 (raw CSS, "called here", `:3101`) must edit `theme_pack.rs`. That is above the 800-line threshold for dispatching into a file (RULES `:101`, `:129`).
   - Fix: this fix round splits `theme_pack.rs` into a folder module (manifest, assets, walk, cross-value rules, touches), and the orchestrator records a size ruling in GAPS.
8. **Token blocks for a mode the pack does not have are kept, counted and never cross-checked** (`:3159-3166`, `:2551-2553`).
   - Failure: F02, a light-only pack with a color cycle in its `dark` block, passes, with the block kept and counted as applied. F03, a dark scrim at alpha 1, passes.
   - §6.7 says a one-mode pack decides the mode, so today this is dead data. But the report overstates what applies, and the compiler receives values nothing checked.
   - Fix: drop such blocks and list them as ignored, or run the cross-value rules on every block present.

## Minor

9. Manifest texts may hold format characters: `extension_pack.rs:169` refuses only `char::is_control`.
   - U+202E (bidi override), U+200B, U+2060 and U+2066 to U+2069 pass in name, author and description (B01, B02), and show on the locked notice. `unsafe_id` repeats an id that holds them (B06).
   - This predates the task and is shared with language packs, so it is a follow-up row for `extension_pack`.
10. Metadata inside pictures (PNG `tEXt`, `iTXt` and `zTXt`; EXIF and XMP) is not scanned for secrets (D05). Bytes after IEND are accepted (D03). Both are acceptable with the planned `nosniff` and sandbox serving; consider stripping metadata at install.
11. A WAV's length is read from its declared byte rate (`asset_measures::wav`). 60 s of 8 kHz audio that declares 800,000 bytes a second passes as 0.6 s (D09). The 5 s stop at playback is the real guard. Cross-check the byte rate against sample rate × block align.
12. `out_of_bounds` names the parser's magnitude limits instead of the field's once |v| > 1,000,000. A radius of 1e7 answers min −1000000, max 1000000 (K03), where 50 answers 0 to 32 (K04). The cause is `theme_values.rs:182`, reached through `theme_pack.rs:326`.
13. Paths that collide on Windows or on case-insensitive disks pass. A folder `a.` (C13, `:1998-2007`) is stored as `a` on Windows, and `A/x.png` and `a/x.png` count as distinct at `:2200`. PACK-01 must compare case-folded paths, or this check refuses them.
14. Annotation anchors count as applied while `annotations` is off. A pack holding only anchors, with `touches: []`, passes although it draws nothing (K01). Declaring `layout` for it is refused (K02). This is the author's gap (g).
15. Nits:
    - The secret `location` mixes field names (`name`, `assets[0].id`) with pointers (`prometheon-theme.json#/x-note`).
    - A few `ContractError.at` pointers leave out the key (`theme_contract.rs:312-313`, `:763-774`, `:803-807`).

## Guarded entries: is dropping them silently acceptable?

Dropping is the right outcome. Nothing guarded reached the returned theme in G01 to G05 and J01 to J03. A Cyrillic lookalike of `question.layout` is reported as unknown and dropped too (B07). This also holds the D-099 boundary while `guarded` lists nothing.

Doing it silently is not acceptable:
- `--strict` cannot see these entries.
- An author such as faceplate gets no answer to "why is my round stop button ignored".
- Content that was never checked passes today, and will be refused the day the contract opens that entry.

So a report list is needed. Under the existing ruling, the wire field belongs to PACK-01. ENGINE-02 should check before it drops and keep the list now (finding 6), so PACK-01 only has to carry it.

## The author's contract gaps, judged

| Gap | Judgment |
|---|---|
| (a) No JSON shape for the `art` section | Real. The interim reading `art: { <slot>: { image, …picture fields } \| { vector } \| { sprite } }` matches the style of `sprites`. CONTRACT-04 should adopt it |
| (b) No cap for a theme's description (the engine set 500) | Real. The shared cap is 200 and the base pack's description is 259 characters. An engine constant is acceptable until CONTRACT-04 puts manifest caps in data |
| (c) Rules written only as prose (meter zone order, an unset role is sans, touches tests) | Real. `ZONE_RULES` and the sans rule are code. They should become data, and finding 2 shows why a single reader matters |
| (d) The path rule says nothing of arc extremes or written-back length | Real, but already logged from KIT-05 |
| (e) Guarded entries dropped with no report | Real. See finding 6 and the section above |
| (f) The key form of `aliases.tokens` | Real. No effect today, because the list is empty; `alias_of` accepts both forms |
| (g) A pack of only annotations matches no touch | Real but harmless at run time (finding 14) |
| New: `tilt.or_state: dragging` | Any part with a dragging state takes tilt, `row` and `node-card` included, where §B.2 says "any card". The contract should name the parts |
| New: the contract as an argument | The value parsers' bounds are compiled into `theme_values` and pinned to this contract by a test. So `theme check --contract` against a core with other value bounds still checks values with this core's bounds. State it in the doc, or read those bounds from the model |

## Outside this task, for ENGINE-03 and ENGINE-05

A `decoration` or `frame` on `dialog`, `drawer`, `popover` or `toast` is drawn on that part's pseudo-element. Where the protected wrapper sits inside such an element (AlertDialogContent inside DialogContent, per the PARTS-01 rules in GAPS), an `after` picture can cover a guarded surface. The compiler should write no decoration on a part whose element contains a protected subtree, or the wrapper should stack above it with its own isolation and z-index.
