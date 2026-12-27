# EPC-025 wave 1, review A: NAV-01 and ENGINE-01

Reviewed 2026-12-27 against `docs/plan/LINE-C-THEMES-BUILD.md` (§F.1, §F.3, §B) and `docs/plan/themes/TASK-RULES.md`. Both diffs are against the merge base `3889021d`. Nothing was run in the worktrees; the gate stays the orchestrator's. Probes ran on copies in a scratch folder.

| Task | Tip | Verdict |
|---|---|---|
| NAV-01 | `f137e1f2` | **PASS** |
| ENGINE-01 | `24176a79` | **BLOCK**, one finding, a fix of about ten lines plus a test |

## NAV-01: PASS

Scope and size: 10 files, +1083 −752, all owned (`AppSidebar.tsx` and the nine files of the brief under `packages/canvas/src/shell/nav/`). No test file is in the diff. `AppSidebar.tsx` is 196 lines.

How it was checked: every line of the old file was matched, ignoring indentation, against the new ten files. What does not match is only renames (`sidebarCollapsed` to `compact`, `searchQuery` to `query`, `stopError` to `stop.error`, `handleOpenWorkspaceProject` to `onOpenProject`, `APP_SCOPE` to `PLUGIN_PAGE_SCOPE`), the component and hook scaffolding, and the item class strings, which are now built with a width word and give the old strings for `vertical`.

- **Markup:** unchanged. The sections return fragments, so the children of `<nav>` and of the scroll box are the same elements in the same order. All test ids match (34 distinct patterns, same counts).
- **State:** the search text, the drag ref and the width stay in `AppSidebar`. Stop everything and the plugin page dialog are in the two hooks, called by `AppSidebar`, so the state lives in the same component as before. The set-state-during-render pair of the plugin dialog moved as it was.
- **Hooks, effects, memo dependencies:** the same hooks with the same dependency lists. The one effect of the file (project triggers) keeps its place after the plugin scopes hook. Hooks come before every early return.
- **`NavProjects` is mounted at two places** (folded and open), so it remounts on a fold. It holds no state, so nothing is lost; the old code unmounted the same subtree.
- **Handlers, keyboard, focus:** the resize handle, `[` and `SIDEBAR_TOGGLE_ID` are untouched in `AppSidebar`. The Home click, the pin, expand, trigger and flow handlers are the same calls.
- **No width, collapse or resize logic in the sections:** none reads or sets `sidebarCollapsed`, `sidebarWidthPx` or a style. The folded projects key calls `onExpand`, which the sidebar gives.
- **`orientation` and `compact`:** sensible. `navItemClassName` (`navPageMeta.tsx:130`) gives a full-width row in a column, its own width in a bar and a square key in compact form. `NavFooterActions.tsx:56` keeps a bar's actions in one row. `NavStopAlert` and `NavStopButton` are exported apart, which the context bar needs. The list sections draw nothing in compact form.
- **Exports kept:** `AppSidebarProps`, `SIDEBAR_TOGGLE_ID`, `toggleSidebarFromKeyboard`, `AppSidebar`, same module.

Short takes, none blocking:

1. `orientation` is accepted and unused by `NavBrand`, `NavAgentLibrary`, `NavFlows`, `NavShowArchived` and the two stop parts. Stated in their comments; fine until NAV-03 and NAV-04 use it.
2. The sections still paint with the sidebar's tokens (`bg-sidebar-accent`, `ring-sidebar` on the two compact dots), and the folded projects key keeps its `flex-col px-2` wrapper (`NavProjects.tsx:205`). Right for a move; a dock or a top bar will show the sidebar's color there until SWEEP-06 tags the parts.
3. The plan meter's client and the search text are still resolved in `AppSidebar.tsx:73-82`. The other three navigations will need the same two lines; NAV-02 owns that file and can lift them.

## ENGINE-01: BLOCK

Scope and size: 4 files, +2109, all owned. `lib.rs` gains three `pub mod` lines and nothing else; the two placeholders are one doc line each. `theme_values.rs` is 1,578 lines of code and 526 of tests (accepted in `GAPS.md`); it was read in full.

### Finding

1. **Path data that parses can be written back as text the parser refuses** (`theme_values.rs:1439` caps the input at 8 KiB; `Display` at `:1531-1547` writes a longer form). The writer repeats every command letter, puts a space before every number and writes `0.5` for `.5`, so minified path data grows by up to two times. Measured: `M12 12` followed by `l.5.5-.5-.5` 470 times is 5,176 bytes and parses; it is written as 9,406 bytes and `PathData::parse` answers `TooLong`. `M0 0` followed by 8,188 `Z` goes from 8,192 to 16,380 bytes.
   - Failure: ink's drawn frames and skyline are the large paths of §B.4. One of 5 KiB from an optimizer installs from the folder. Wherever the host parses its own written form again (a pack written by `theme pack`, a stored normalized theme checked at the next start, ENGINE-04 holding its output to this parser), the same drawing is refused as `too_large`.
   - This breaks the brief's "writing a parsed value and parsing it again gives the same value" and the module's own claim at `:5-6`. The round-trip test (`:1694-1708`) has only short paths.
   - Fix: refuse at parse a path whose written form passes `MAX_PATH_BYTES` (count it while reading, or compare `to_string().len()`), so that what is accepted always reads back. Add one case near the cap to the round-trip test. This also bounds the segments of one path at about 4,096.

### What held

- **Input text to CSS or to an error:** none found. Every value is written from numbers and fixed words. The three names that are kept (`FontFamily`, `AssetId`, `TokenRef`) are limited to `[A-Za-z0-9 -]` or `[a-z0-9_-]`, and the family is always quoted. `ValueError` is `Copy` and holds only numbers and enums. Fuzzing 1.3 million inputs (a hostile alphabet, then grammar-shaped paths, shadows and gradients) gave no written character outside `[A-Za-z0-9 .,()%/"_#-]`.
- **Bypasses:** non-ASCII and control bytes are refused before any grammar, so homoglyphs and unicode escapes have no way in. `\`, `;`, `@`, quotes, `!`, `<`, `>`, `/*` and stray braces are refused. Function names are an allow-list compared without case; `_oklch(`, `oklch (`, `rgb(url(x))`, two calls in one value and a reference inside a call are all refused. Exponents (`1e3`, `1E-4`, `1.e5`, inside paths too), `NaN` and infinities are refused. A whole part above 1,000,000 is refused; the fifth decimal rounds and later ones are dropped.
- **Bounds:** inclusive and exact at both ends for steps (1 to 32), bezier y, shadows (6), stops (2 to 8), blur, spread, weight, axes, hex lengths, the 8 KiB cap and the view box edges. A value up to 0.00004 past a bound rounds onto it, which is harmless.
- **Panics:** none. No `unwrap`, `expect`, slice index or unchecked arithmetic that input can reach; text is sliced only with `get`, `split_once` and `strip_*`. The fuzz ran with overflow checks on: 0 panics.
- **DoS:** linear. Length is checked first (a 1 MiB string is refused at once), lists are counted before they are read, and the worst 8 KiB paths parse in under a millisecond in a debug build.
- **Round trip:** holds for every other type, also from JSON text (0 failures in the fuzz; 140,608 hex colors read back equal).
- **Crate denials:** kept. No `allow` attribute; the file passes `clippy -D warnings` with the crate's three denials and `forbid(unsafe_code)` in an isolated build, and its six tests pass there.

### Short takes, none blocking

1. **The box bounds what is written, not what is drawn** (`:1490-1506`). `S` and `T` mirror the last control point, which is never checked, and an arc may sweep outside: `M12 12Q0 0 23 23T12 12` and `M0 12A24 24 0 1 0 0.01 12` both pass a 24 by 24 box and draw well outside it. The comment at `:1434-1436` says more than the code does. A drawing is clipped by its own viewport, so this is not a way to cover a control, but ENGINE-04 ("stays inside its box") and ICONS should not read it as a guarantee about geometry.
2. **A line break inside path data is refused** as a control character (`:377-378`), though the path grammar allows it and the lexer has arms for it (`:279`, also `:770`) that can never run. Either allow tab, line feed and carriage return in path data or drop the dead arms; a path pasted from an editor with wrapped lines fails with `Forbidden(Character)`.
3. **Memory:** one 8 KiB path can hold 8,189 segments of 64 bytes, about 0.5 MiB. The fix above halves it. ENGINE-02 should still count segments or paths against the file's cap.
4. **The hostile table reaches the JSON types through one field each** (`:1603-1626`): the color of a shadow and of a stop, and one axis. The number fields of shadows and gradients, `Time::from_json` and `FontWeight::from_json` are not in it (the last two have no test at all). They share `json_scalar`, and a probe confirmed they refuse the same inputs, but nothing pins it. Add `x`, `blur`, `angle` and `at` rows with the fix.
5. **A JSON number with an exponent is accepted** (`:417-420`): `serde_json` has already made it a number, and it is bounded and written by the host. Only text with an exponent is refused. Fine; worth one line in the contract notes.
6. `json_text` (`:460`) is public and returns the input text as it is. It is only an accessor, but in this module it is the one function that hands text back; `pub(crate)` or private would keep the rule simple for ENGINE-02.
7. Accepted and normalized, not harmful: `5.`, `oklch(0.5,,,0.1 20)`, `rgb(255 0 0 0.5)`, `steps(04)`. A font family is always quoted, so `sans-serif` names a family, not the generic; the system stacks of §B.3 need their own form in ENGINE-02.

## Fix check (10d9f2ec): PASS

Delta `git diff 24176a79 10d9f2ec`: one file, `theme_values.rs`, +243 −56, read in full. In an isolated build its seven tests pass and `clippy -D warnings` is clean with the crate's denials; no `allow`, `unwrap` or `expect` was added.

- **The blocking case is closed.** A path is refused as `TooLong` when its written form passes 8 KiB (`:1548-1554`). The 5,176-byte minified path, the run of `Z` and the implicit lines are refused; a path written at 8,184 and at 8,191 bytes is accepted and reads back equal. Over 3,000 repeated units near the cap and 230,000 random mixed paths, every accepted path was written within the cap and read back equal.
- **Arc extents (`arc_inside`, `:1567-1635`): no bypass and no false refusal.** The centre form follows SVG F.6.5 and F.6.6. 2.5 million random arcs in five boxes were compared with a sampler written apart from it, which picks the centre by testing the flags and walks the arc in 6,000 steps. They covered rotated ellipses, all four flag pairs, absolute and relative forms, radii of 0 and of 0.0001, radii that must be scaled up, end points on the edges and end points 0.0001 apart. No accepted arc left its box by more than the 0.001 slack, and no arc that stayed inside with room was refused. A zero radius is a line and equal end points draw nothing, as the grammar says. An almost closed arc with the large flag is refused; the same with the small flag passes.
- **`S` and `T`:** the mirrored control point is checked, a chain of `T` mirrors the mirrored point, and a command of another family resets it. An interpreter written apart from the parser sampled every curve of the accepted mixed paths: none drew outside.
- **No panic:** 0 in 1.9 million inputs with overflow checks on, at the largest magnitudes a box can have too. No value in the arc code can become NaN for finite input, so the comparisons cannot fail open.
- **Line breaks:** tab, line feed and carriage return now pass the first screen for every type, not only for paths. Font family, asset id and token names still refuse them; numbers, colors and easings trim them. No written form holds one (1.5 million inputs with line breaks in the alphabet).
- **The hostile table** has 22 entry points, with the JSON number fields and `Time::from_json` and `FontWeight::from_json` among them; numbers now name the reason (`Exponent`, `NotFinite`). `json_text` is private.

Notes for later tasks, none blocking:

1. The slack is 0.001 in the box's own units, so it is a visible share of a box smaller than about 0.1. In a box a million wide, float error lets an arc with radii of 0.0001 and 1,000,000 pass about 0.1 outside. ENGINE-02 should hold `viewBox` sizes to a sane range (icons are 24).
2. `ViewBox::new` takes a box that reaches past 1,000,000 (an origin plus a size), while a written number stops at 1,000,000. Harmless, and closed by the same range check.
3. The segments of a long refused path are still built before the cap is checked (about 0.5 MiB for 8 KiB of `Z`), then dropped.
