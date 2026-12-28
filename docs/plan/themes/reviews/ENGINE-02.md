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

## Fix check (tip `e3767a10`)

Checked 2026-12-28 by the same reviewer. The fix round is one commit, `c5ccc9f5..e3767a10`. Line numbers below are those of `e3767a10`.

| Task | Tip | Verdict |
|---|---|---|
| ENGINE-02 | `e3767a10` | **PASS**: findings 1 to 8 are fixed and hold against fresh attempts to get round them. Minor 11, 12, 13 and the second half of 15 are fixed, with one leftover each in 11 and 13 (below). The items left (9, 10, 14, the first half of 15) are acceptable for this task, provided they are logged. No regressions |

Method:
- I read the fix diff: `images.rs`, `assets.rs`, `check.rs`, `manifest.rs`, `walk.rs`, `values.rs`, `tokens.rs`, `across.rs`, `art.rs`, `icons.rs`, `parts.rs`, `clean.rs`, `mod.rs`, plus `extension_pack.rs`, `language_pack.rs` and `theme_contract.rs`.
- In a scratch copy of the tip, the branch's tests pass (`cargo test -p flow-engine --lib -- theme_ language_pack extension_pack`: 43 passed, 1 ignored, the preview sheet). Clippy is clean (`cargo clippy -p flow-engine --all-targets -- -D warnings`). All 90 hostile fixtures pass their test.
- I re-ran my 136 earlier probes (A to K) on both tips and compared the verdicts. Every change is a refusal that used to be a pass: A23, A24, C13, C15, C16, D01, D04, D06, D09, F02, F03, G03, I02, I03, I04, I09, J03, K05 and K06. Nothing that was refused now passes.
- I added 62 new probes (L, M and four language-pack cases). Across all of them, 0 panics; the slowest new case, 20,000 unique keys, takes 75 ms.

### Findings 1 to 8

1. **Fixed: the still-picture check now fails closed.**
   - PNG (`images.rs:111`): the walk has no count cap. It answers "still" only on reaching IDAT, refuses an acTL before it, and treats running out of bytes or an IEND before IDAT as unread, which is refused `wrong_format`.
   - WebP (`:141`): the walk covers the whole RIFF body and needs image data. ANIM, ANMF or the VP8X animation flag anywhere counts as moving.
   - AVIF (`:179`): refused for `avis` among any of its brands, or a top-level `moov`. Its top-level boxes must cover the file exactly.
   - Attempts and results:
     - Refused `animated`: an acTL after 5,000 fillers (L04); the VP8X flag alone (L10); an ANMF after an odd chunk with its pad (L11); an ANMF after a simple VP8L (L13); `avis` only in compatible_brands (L16); `moov` in a last box of size 0 (L17), in a 64-bit size box (L18), under major brand `avif` (L20) and after 70 boxes (L21).
     - Refused `wrong_format`: a chunk length of 0xFFFFFFFF (L02) or 2^31−1 (L06); IEND before IDAT (L05); a WebP chunk size of 0xFFFFFFFF (L09); an odd chunk with no pad (L12); a WebP with no image data (L14); bytes after the last AVIF box (L19).
     - Pass, and correctly so:
       - A truncated IDAT (L01) is a broken still picture.
       - An acTL after IDAT (L03) is skipped by APNG decoders.
       - A RIFF size that ends before an ANIM and ANMF tail (L07): libwebp's demuxer stops reading at the end of the RIFF body.
       - A RIFF size larger than the file (L08) is a truncated still picture.
       - A `moov` nested under `meta` (L15): libavif and the other readers look for `moov` only at the top level.
2. **Fixed: numbers written as text.**
   - Code: `art.rs:111` (sprite fps and frames), `icons.rs:41` (icon grid) and `across.rs:277` (meter zones) read through `number_at`, the same parser the field check uses, and refuse a value it cannot read.
   - Probes: I02, I03, I04 and I09 are now refused. So are `"24.0"` and `" 24"` for fps (L53, L54), a good zone written as text under the low zone (L55), and a text zone over its bound (L56).
3. **Fixed: dangling custom colors and the scrim chain.**
   - Code:
     - A custom value that names something unknown is left out, along with everything that stands on it, until nothing changes (`tokens.rs:107-118`, `:124`).
     - A custom color given in fewer modes than its use is read in is refused (`walk.rs:173`).
     - A scrim chain the pack writes into must end in a color whose alpha can be checked against the bounds (`across.rs:175`).
   - Probes:
     - A chain a → b → unknown leaves a, b and the primary that uses them out, and reports them; the returned theme holds no `{custom.…}` (L42).
     - A scrim on such a chain is left out, so the base scrim stays (L43, K06).
     - Each of these is refused: light-only custom colors used in a two-mode pack (L40); an alpha of 0.01 reached directly, through a token or through a custom color (L44, L45, L49b); a light scrim that resolves to the base's opaque primary (L46); cycles through the scrim and through a custom color (L48, L49).
     - Light-only custom colors pass in a light-only pack (L41, L47).
4. **Fixed: `install.json`.**
   - Code: the file is known only when `ThemeCheckContext.installed` is set, and never as a link (`check.rs:108`).
   - Probes: refused in a source pack (C15, M01), as a link even in an installed pack (C16, M02), and under another letter case (M03). It is accepted in an installed pack (M01 `[installed]`). A theme file named `Install.json` is refused (M04).
5. **Fixed: duplicate keys.**
   - Code: `parse_pack_json` (`extension_pack.rs:298`) reads every JSON file of a theme pack with a visitor that refuses a key given twice in any object. Nesting depth stays under serde's limit (130 levels: `unreadable`, L37).
   - Refused probes: a key twice at depth 61 with a secret in the first copy (L30); inside arrays in `icons.json` (L31); in a `vectors.json` path (L32); `core.min` twice in the manifest (L33); and a key that appears twice only after a `\u` escape is decoded (L34).
   - A near-duplicate key (`"a "`) is kept, and the secret it holds is refused (L35).
6. **Fixed: guarded entries are checked, then listed.**
   - Code: a guarded part, slot, art slot or anchor is checked like any other, then left out and recorded in `CheckedThemePack.ignored` (`parts.rs:43`, `:231`, `art.rs:24`, `:142`). This is not on the wire yet, as GAPS rules.
   - Probes: an invalid guarded slot or part is refused (G03, J03). G01 and J01 list the entries they ignore. A pack holding only guarded entries still answers `nothing_to_use` (G02, J02).
7. **Fixed: size.** `theme_pack/` is 16 files. The largest are `tests.rs` (598 lines) and `walk.rs` (555), all under 800. About 3,800 lines are non-test code, which is moved code under the row's `[size-ok]`. `theme_contract.rs` is judged below.
8. **Fixed: a token block for a mode the pack lacks is refused** (`tokens.rs:45-49`): F02, F03, and L50 to L52, including an empty block.

### The minor findings

- **11 (WAV length): fixed as reported, with a leftover.** A byte rate that disagrees with the sample rate and frame size is refused (`assets.rs:52`, D09). Two other files still read shorter than they play. The length comes from `asset_measures`, which predates the task.
  - L25: a WAV with a 1 s `data` chunk and then a 59 s one passes. Players built on FFmpeg, as in Chromium, move on to the next `data` chunk.
  - L27: an Ogg file whose last page claims 1 s after 60 s of pages passes. Only the last granule is read (`asset_measures.rs:394`).
  - Not blocking, because this is a sound's length cap, not a security boundary. Suggested fix: refuse a second `data` chunk, and take the largest granule over every page of the stream.
- **12: fixed.** A huge radius is answered with the field's bounds, 0 to 32 (K03).
- **13: fixed, with a leftover.**
  - Fixed: a folder ending in a dot is refused (C13). The manifest's file names are compared case-folded (`manifest.rs:247`).
  - Leftover nit: a folder whose name differs only in case from a file at the top level, such as `Theme.json/a.png` beside `theme.json` (M05), passes. On a disk that ignores case, the install would fail to write one of them. Harmless, but cheap to refuse along with the rest.
- **15, second half: fixed.** `ContractError` pointers now carry their key (`theme_contract.rs` around `:310`, `:760`, `:775` and `:803`).

### The items left, judged

- **9 (bidi and zero-width characters in manifest texts; B01, B02 still pass): acceptable to leave here, but not past PACK-01.**
  - Why leave it here: the check lives in the shared `check_pack_text`, so changing it would also change language packs, which this row keeps unchanged.
  - Why PACK-01 at the latest: the name and author appear in the consent notice, where a bidi override can change what the user reads.
  - Action: log it in GAPS for PACK-01, or for a shared-helper fix that covers both kinds at once.
- **10 (secrets in PNG text chunks, bytes after IEND; D03, D05 still pass): acceptable.**
  - Assets are served as pictures, never read as text by agents, and scanning binary chunks invites false positives.
  - The polyglot risk belongs to the serving task: serve assets with `X-Content-Type-Options: nosniff` and the media type from the sniff. Note it in GAPS for the compiler or serving task.
- **14 (anchors count as applied while no touch covers them; K01 passes with `touches: []`): acceptable as a contract gap.** Which touch annotations fall under is a contract decision (gap g). Leave it logged.
- **15, first half (secret locations in mixed formats): acceptable.** It is cosmetic; unify the formats when PACK-01 shows them.

### Language packs

Their behaviour is unchanged. The diff to `language_pack.rs` adds one function, `read_language_pack_json`, plus documentation and a test, and changes no existing check. No daemon or UI code reads language packs yet, so nothing calls the new function. The probes confirm it refuses a key twice in the catalog, deep in the manifest and through a `\u` escape.

Refusing duplicate keys is acceptable for language packs too:
- A language pack is downloaded content, and a key given twice is the same hiding place for a secret.
- No tool writes duplicate keys on purpose (RFC 8259 asks for unique names).
- The refusal uses `unreadable` and never quotes the text.

Two follow-ups:
- The module documentation says the daemon reads sources with this function. The language installer, when it is written, must do so.
- `docs/LANGUAGES.md` should tell authors about the rule.

### `theme_contract.rs` (1,497 lines, about 1,340 of them non-test)

Leave it for now. RULES.md forbids dispatching a task into a file over about 800 lines. No later row of `LINE-C-THEMES-BUILD.md` names this file, and its content is one cohesive reader.

However, §F's "contract changes after wave 1" fixes may need to change the reader. Add the file to the oversized list, so that the first such fix either gets a split task first or a brief that names the one function to edit.

### Nits for the author or PACK-01 (not blocking)

- **Stale documentation.** `theme_pack/mod.rs:10-11` and the doc comment on `CheckedThemePack::ignored` (`:124-127`) still say a token block for a missing mode is listed in `ignored`. The code refuses it (`tokens.rs:45`), which is the better outcome.
- **Duplicate entry paths.** `check.rs:37` keeps the first of two entries with the same path. The second is neither counted nor checked. A folder cannot hold two, but an archive can. PACK-01 should refuse duplicate paths when it reads an archive, or the check should refuse them itself.
- **An AVIF that starts with the icon signature.** `assets.rs:14` tries AVIF before the signature table. So a file whose first four bytes are `00 00 01 00` (the ICO signature, read here as an `ftyp` box of 256 bytes) passes as AVIF (L23). Chromium chooses its decoder from the first bytes and checks ICO before AVIF, so it would decode this file as an icon. Nothing in an icon animates. Refusing an AVIF that starts with `00 00 01 00` or `00 00 02 00` closes this.
