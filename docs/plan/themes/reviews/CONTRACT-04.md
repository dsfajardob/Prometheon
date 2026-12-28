# EPC-025, review of CONTRACT-04 (theme contract v1.2)

Reviewed 2026-12-28 by an independent reviewer. The diff is `git show 5922ecdc`: one commit on `task/CONTRACT-04` over `e871684e`, 3 files, +351 −45. It was read against `docs/plan/themes/GAPS.md`, `TASK-RULES.md`, the contract sections of `docs/plan/LINE-C-THEMES.md` and `LINE-C-THEMES-BUILD.md`, the overlay code at the epic tip `c5bc35fb`, the ENGINE-02 reader on `task/ENGINE-02` (`c5ccc9f5`, plus the uncommitted fix in its worktree, read only) and the designs in `../theme-proposals/` (`DESIGN.md` texts only). Every probe ran in `/private/tmp/claude-501/s/168256980452/scratchpad/rev-CONTRACT-04/`, on a clone with its own module cache.

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-04 | `5922ecdc` | **BLOCK**, two findings, a few sentences of JSON each: the tilt rule still admits parts that are not cards (and now admits the new resize bar too), and the art rule does not say what happens to an art it cannot read |

The edit does what its 1.2 entry says. It adds without renaming or removing, every new rule I traced is grounded in the code, and the base pack passes every pair. Two of the gaps the brief gave it are not settled: the ENGINE-02 review's tilt row, and the outcome of a bad art (part of the ENGINE-02 art row). Findings 3 to 5 do not block.

## Runs (scratch merge of `5922ecdc` onto `c5bc35fb`, clean, no conflict)

- `node scripts/export-theme-contract.mjs --check`: exit 0. `--scan-icons --check`: exit 0, 134 names from 139 identifiers in 139 files and 3 drawn by the host. `--format` leaves the JSON unchanged.
- Contracts vitest: 16 files, 509 tests pass. Also all of `packages/ui`, `packages/canvas/src/protectedSurfaces.test.tsx` and contracts together: 34 files, 718 tests pass. `tsc --build --checkers 4`: exit 0. `node --test scripts/theme-tools/theme-tools.test.mjs`: 12 pass, 4 skipped. `sync-builtin-theme.mjs --verify-css`: the pack and styles.css agree.
- **The ENGINE-02 reader reads v1.2.** `theme_contract.rs`, both as committed and with the worktree fix, was built into a scratch binary (serde_json 1.0.157, thiserror 2.0.21, offline). `ThemeContract::from_slice` reads v1.1 and v1.2 without error: 112 parts, 64 pairs, `button` with `open`, `resize-handle` with its four states. The reader ignores `follows`, `at_most`, `at_least`, `found_by`, `theme_file`, `manifest`, `assets.art`, `assets.sprite.id` and the new `aliases` keys. Its interim art reading (`theme_pack/art.rs`) is the shape v1.2 writes down.
- **The base pack passes all 64 pairs in both modes.** I computed them myself from `definitions/themes/base/theme.json` (OKLCH to sRGB, WCAG luminance), with 0 failures. The new pairs: `menu-label` 6.27:1 in light and 6.12:1 in dark. `command`, `command-input` and `dialog-header` give 18.48:1 and 15.40:1, because base has `card-foreground` = `popover-foreground`.

## What holds

- **Additions only.** A structural diff of v1.1 against v1.2 finds no removed key. What changed: prose notes; the icon scan counts; the file of `destructive-confirmation`; `open` inserted into `button.states` before `busy`, which keeps the global state order; four pairs inserted before the terminal pair, with the first 16 pairs unchanged. No code keys on the old `ShadcnOverlays.tsx` entry of `THEME_PROTECTED_FILES`.
- **Grounded in code.**
  - `naming.pack_id` is the same string as `THEME_PACK_ID_PATTERN` (`crates/flow-contracts/src/themes.rs:84`), and the test reads it from there. The device names are those of `is_windows_device_name` on task/ENGINE-02 (com0 to 9, lpt0 to 9).
  - The 200-character manifest texts match `PACK_MANIFEST_TEXT_MAX_CHARS`, and the description cap of 500 matches `THEME_DESCRIPTION_MAX_CHARS` on task/ENGINE-02. The base description has 259 characters.
  - `at_most` and `at_least` match ENGINE-02's `ZONE_RULES`, including the refusal as `invalid_value`.
  - `follows` matches `FOLLOWS_SANS` in `sync-builtin-theme.mjs`, and the test ties the two together.
  - `arcs`, `arc_slack`, the mirrored S/T control point, `written_back` and the double 8 KiB cap match `theme_values.rs`: `PathData::parse` at `:1436-1437`, `arc_inside` at `:1567` with `SLACK` 0.001, and `Display` for `PathData` and `Decimal`.
  - `pack_bytes_note` matches ENGINE-02's `check.rs:72`. Together with spec §6.6 (an asset the manifest does not list is `bad_asset`), "every file" is unambiguous.
- **Touches as data.** `found_by` gives the same ten names as `touches.names`, and its terms say the same as their prose (one nit below). The base pack's `touches` (tokens, fonts, layout) is exactly what the terms find. Counting names "as written", before unknown or guarded names are left out, is the forward-compatible choice. Without it, a pack with only new names would fail `touches_mismatch` on an older core. ENGINE-02 counts touches as applied, so that switch belongs to ENGINE-03 (already in the gap log).
- **Aliases are coherent.** There is one key form per map. Token aliases stay inside their group, and references are read through an alias. Today the token, part and slot maps are empty and the six icon aliases pass the existing test.
- **The destructive-confirmation path is right.** `overlays/Dialog.tsx` wraps scrim and panel in `<Protected level="guarded">` for `role="alertdialog"`, and `AlertDialogContent` is `DialogContent` with that role. `ShadcnOverlays.tsx` only re-exports. The guarded root sits above the `dialog` part, so no themed dialog element encloses the guarded subtree, which was the ENGINE-02 review's worry. The emergency-stop note is accurate: `NavStopButton` (`NavFooterActions.tsx:27`) renders no `<Protected>`.
- **The new parts match the code on the epic.**
  - `command` is `Command` (bg-popover, text-popover-foreground). It is the palette in `CommandDialog` and in `GlobalCommandPalette`, and the picker in a popover in `TargetBranchPicker`.
  - `command-input` is the row of `CommandInput`. `menu-label` is `DropdownMenuLabel` and the `CommandGroup` heading (muted-foreground on popover).
  - `dialog-header` is `DialogHeader`. Its title really is `text-card-foreground` on the panel's `bg-popover`, which is the pair as written.
  - `resize-handle` covers `ResizableHandle` (`ShadcnLayout.tsx:362`), `DrawerShell.tsx:186` and the sidebar handle. All are role separator, `vertical` moves sideways, and `dragging` is the host's own state. `button.open` is `aria-expanded` on `PopoverTrigger` and `ActionMenuTrigger`.
- **Gaps closed**:
  - ENGINE-02 (a), apart from finding 2.
  - ENGINE-02 (b), (c), (d), (f) and (g). Entry (e), the dropped guarded entries, is rightly left to PACK-01.
  - PARTS-04, apart from `isolate` on the drawer, which is code.
  - APPEARANCE-04 (3): the path is fixed and emergency-stop is left with a reason. The other surfaces with no files fall under `protected.rule`.
  - The CONTRACT-02 fix check, KIT-05 fix (both path rules), the CONTRACT-01 AlertDialog path, and the `resize-handle` part of PARTS-03.
- **The tests mean something, mostly.** The new tests would fail on:
  - a pack id pattern or manifest cap that drifts from Rust;
  - a follower list that drifts from the sync script;
  - an `at_most` to a missing or choice slot, or defaults out of order;
  - art forms that drift from the slots' `takes`, or a `described` path that resolves to nothing;
  - `Dialog.tsx` losing its `<Protected>`;
  - touches tests that name an unknown section or asset kind.
  See finding 5 for the weak spots.

## Blocking findings

1. **The tilt rule still admits any part with a `dragging` state, and this edit adds one more.** `definitions/theme-contract.json:1669-1675` keeps `"flag": "label", "or_state": "dragging"`. The build plan (§B.2, `LINE-C-THEMES-BUILD.md:210`) says "label parts; any card in state `dragging`". The ENGINE-02 review asked for the parts by name, and the gap log gave that to this task (`GAPS.md:62`, "CONTRACT-04 (tilt parts)"). The edit neither settles it nor gives a reason. It also adds `dragging` to `resize-handle` (`:879-885`), so the parts that may tilt are now `card`, `board-card`, `node-card`, `row` and `resize-handle`.
   - Fails on: a theme writes `parts.resize-handle.dragging.tilt: 3`. ENGINE-02 accepts it (`theme_pack/parts.rs:160` lets any part with the `or_state` state through). ENGINE-05 then writes a 3° rotation on the sidebar or drawer bar while it is held, so the bar slants across the edge of the pane. The same goes for `row.dragging.tilt` on a list row being reordered. No design asks for either. ink, ink_2 and galley tilt only a card in the hand.
   - Fix: name the parts in a new key, for example `"or_state_parts": ["card", "board-card", "node-card"]`, and add a test that every part listed has the state. A new key leaves v1.1 readers working. Retyping `or_state` would make ENGINE-02's `as_str` read it as none. If `row` should tilt, say so in the same list.

2. **The art rule does not say what happens to an art it cannot read.** `:1883`: "An art is an object that holds exactly one key of the forms ... and the slot takes that form (takes). Every other field ... is reported and ignored." The rule does not say what happens with no key of the forms, with two, or with a form the slot does not take. ENGINE-02 refuses all three as `invalid_value` (`theme_pack/art.rs:51-60`). That conflicts with the contract's `about` and spec §5.1 ("names the core does not know are reported and ignored ... A theme is never broken by a core update").
   - Fails on: a later version adds a fourth form, or widens `brand.mark` to take `sprite`, both of which are additions within version 1. A pack written for it, for example `art: { "brand.mark": { "sprite": "logo" } }`, is then refused as a whole by a v1.2 core instead of losing one slot. A pack author reading v1.2 cannot tell which of the two outcomes to expect.
   - Fix: one sentence in `assets.art.rule`. Two keys of the forms are refused (`invalid_value`). An art with no key this file knows, or in a form its slot does not take, is reported and ignored, and the slot shows the built-in art. A test can pin the three cases as data, for example `"outcomes"`.

## Other findings (not blocking)

3. **The `status` ruling (`GAPS.md:65`) does not fit the data.** v1.2 keeps `status` (`:1049-1053`) with `statuses` and no `tones`. The ruling has the status badges pass `part('status', {tone})`, but `PartFacets<'status'>['tone']` only takes `undefined`, so ALTS-04's call does not compile. With a cast, it would write a `data-tone` that no `status` rule matches, so bitfire's and ink's styles by status would still match nothing. Fix in the ruling, not in the contract: `part('status', { status })`, with the fold PARTS-03 N1 gives (`info` to running, `success` to done, `danger` to failed, `warning` to blocked, `neutral` to idle). Optionally add a note on `status` saying which badges write it.
4. **The scroll part of the PARTS-03 row is neither added nor declined.** The ruling sends "`resize-handle`/scroll parts" to PARTS-05 "once CONTRACT-04 adds the parts". No design styles a scroll area, and its scrollbar color is already the token `scrollbar`, so leaving it out is defensible, but say so. Otherwise PARTS-05 waits for a part that will not come, and `ScrollArea` (`ShadcnLayout.tsx:154`) remains a primitive root with no part under C3.
5. **Two values are pinned to literals while their engine constants exist.** `arc_slack` is checked against `0.001` (`themeContract.test.ts:714`), and the path cap is not checked at all. `theme_values.rs` already has `SLACK` (`:1574`) and `MAX_PATH_BYTES` (`:19`) on the epic. Read them as the test already reads `THEME_PACK_ID_PATTERN`, so a change on either side fails. The alias test is empty today for tokens, parts and slots; that is fine until there is a first entry.

## Nits

- `touches.names.images` says "the pack has drawings (vectors.json)", while its term is `{ "manifest": "vectors" }`. The two differ for a `vectors.json` with no drawings. Align one of them.
- The note on `button.open` says "a menu or a popover", but the state matches any `aria-expanded="true"`. A disclosure toggle tagged `button` will match it too.
- `command-input` sits on the row, so `:focus-visible`, the browser form of `focus`, never matches it. Say that the host writes the state from focus within the row. Its `control` flag gives `lift`, whose states (hover, active, pressed) the part does not have.
- `art.forms.picture.fields_of: "picture"` is relative to `assets`, while `theme_file.*.described` uses root paths (`assets.art`). Use one style (`assets.picture`, `assets.backdrop`). The `tokens` line of `theme_file` leaves out the custom level (`tokens.<block>.custom.<group>.<name>`).

## For the orchestrator

- **The emergency-stop row is wrong.** `GAPS.md:66` (1) says NAV-02 wraps `NavStopButton` "as locked". The contract (emergency-stop, `guarded`, with the guarded slot `stop.model`) and spec §4.3 both say guarded. Wrapping it locked fails `protectedSurfaces.test.tsx`, which requires the contract's level, and changing the level breaks `stop.model`. Correct the row to guarded.
- **Nothing writes the five new parts yet.** PARTS-04 is merged, and no row owns tagging them in `overlays/Command.tsx`, `Dialog.tsx`, `DropdownMenu.tsx`, `DrawerShell.tsx` or `AppSidebar.tsx`; PARTS-05 has only `ShadcnLayout.tsx`. Spec §5.5 T4 fails on "a contract part no component uses" with no baseline, and `status` waits on ALTS-04. Name an owner before PARTS-07.
- **For the ENGINE-03 switch to v1.2:**
  - `ValueType::named` has no `sprite`, so reading `assets.art.forms` through `read_fields` fails the whole contract load ("an unknown type").
  - The picture form has neither `type` nor `fields` ("no type").
  - Touches move from "as applied" to "as written".
  - The new `layout` rule (anchors) changes what an existing name means inside version 1. No pack exists yet, so nothing breaks today.
- **For ENGINE-06:** `dialog-header`, `command` and `command-input` hold muted text under their own classes: the description, the placeholder, the group headings and the empty line. Their pairs measure only the main text, and the contract test allows one pair per part. When a theme gives one of these parts a fill, the muted text is not checked. Either measure `muted-foreground` against a part's themed fill as well, or allow a second pair per part.
- **`follows` relies on base leaving its followers out.** Base has no terminal section today. If TOKENS-03 writes `terminal.font` into base, a theme's mono no longer reaches the terminal. A test that base sets no field marked `follows` would keep that from happening.

## Fix check (2026-12-28)

| Task | Tip | Verdict |
|---|---|---|
| CONTRACT-04 | `91bd76c3` (on `5922ecdc`) | **PASS**. Both blocking findings and findings 4 and 5 are fixed, and so are all the nits |

The fix is `git show 91bd76c3`: 3 files, +79 −19. It was checked on a scratch merge onto the epic tip `0174f9be`, which now includes ENGINE-02. The merge is clean.

- **Finding 1, tilt.** `effects.tilt.or_state_parts` is `card`, `board-card` and `node-card`, each of which has `dragging`. `row` and `resize-handle` drop out. The descriptor gains `or_state` and `or_state_parts`. A test makes every effect with `or_state` name its parts and checks that each part has that state. The key is new, so v1.1 readers keep working.
- **Finding 2, art.** `assets.art.rule` and `outcomes` settle the three cases:
  - two form keys: refused (`invalid_value`);
  - no form key: ignored and listed in `unknown_names`, and the slot shows the built-in look;
  - a form the slot does not take: the same.
  The test reads the refusal codes and report fields from `crates/flow-contracts/src/themes.rs`, so a renamed code fails it. `unknown_names` fits, because on a newer pack the form, or the wider `takes`, is what this core does not know.
- **Finding 4.** The scroll part is declined, with the reason in a note on the token `scrollbar`: the browser draws the scrollbar and there is no element to style.
- **Finding 5.** `max_bytes`, `arc_slack`, `number.decimals` and `value_rules.max_bytes` are now read from `theme_values.rs` (`MAX_PATH_BYTES`, `SLACK`, `SCALE`, `MAX_VALUE_BYTES`). A new test checks that base sets no font role that follows another, and no terminal font.
- **Nits.** The `images` prose now matches its term. The notes on `button.open` and `command-input` say how each state matches. `command-input` drops `control`; v1.1 has no such part, so nothing is removed. `fields_of` uses root paths. The `tokens` line shows the custom level.
- **Runs on the merge `1491214d`.**
  - `export-theme-contract.mjs --check`: exit 0. `--scan-icons --check`: exit 0 (134 from 139 identifiers in 139 files and 3 drawn). `--format` leaves the JSON unchanged.
  - Contracts vitest: 16 files, 509 tests pass. With `packages/ui` and `protectedSurfaces.test.tsx`: 34 files, 726 tests pass.
  - `tsc --build --checkers 4`: exit 0. theme-tools: 12 pass, 4 skipped.
  - `cargo test -p flow-engine --lib theme`: 29 pass and 1 ignored, among them `the_built_in_pack_passes…`, `the_contract_reads_into_the_model` and `every_hostile_pack_is_refused…`. So the base pack passes all 64 pairs under ENGINE-02's own checker. `cargo test -p flow-contracts --lib theme`: 6 pass.
- **ENGINE-02's reader on the epic reads v1.2, new keys included.** I built a scratch binary from `crates/flow-engine/src/theme_contract.rs` at `0174f9be` and read v1.1, v1.2 and the fixed v1.2 with it: no error, 112 parts, 64 pairs, `command-input` flags `surface` and `text`. `or_state_parts` and `assets.art.outcomes` stay in `raw` and are not typed: `EffectSpec.parts` of tilt is empty.

For the orchestrator. Until ENGINE-03 switches, ENGINE-02 on the epic differs from the data in two places:
- it still lets `row` and `resize-handle` tilt while dragging (`theme_pack/parts.rs:157-162` reads `or_state` only);
- it refuses an art with no form or with a form its slot does not take (`theme_pack/art.rs:51-61`), where `outcomes` says to report and ignore it.

Add both to the ENGINE-03 switch list in the CONTRACT-04 row of `GAPS.md`, which names neither today.

Nit, from the first commit, missed in the first review: `at_most` now has two shapes. On a slot it is a slot name (`"meter.low-zone"`). In `token_groups.density` it is a map (`{ "compact": "comfortable" }`, which ENGINE-02 reads at `across.rs:228`). The descriptor describes only the first. One sentence in the descriptor saying so is enough.
