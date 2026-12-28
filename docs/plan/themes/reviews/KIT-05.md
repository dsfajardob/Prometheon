# EPC-025 review: KIT-05

Reviewed 2026-12-27 against the row KIT-05 of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4 (with §A.2, §A.3, §B.4 and §C), `definitions/theme-contract.json`, the engine's path rule (`crates/flow-engine/src/theme_values.rs`, the same file at the merge base and at the epic tip) and `docs/plan/themes/TASK-RULES.md`. Diff `epic/EPC-025-themes...task/KIT-05`, tip `b2773c6c`, merge base `4029a671`. The main checkout was only read, apart from this file. The tools ran from the worktree as committed, read the proposals in place and wrote only to the scratch folder. The gate stays the orchestrator's.

| Task | Tip | Verdict |
|---|---|---|
| KIT-05 | `b2773c6c` | **BLOCK**, five findings to fix (1 to 5), four small ones for the same pass (6 to 9) |

The SVG reading, the pen and the color maths are sound, and every file the tools wrote from the real proposals passes the bounds. It is blocked because `vectors-from-svg` names two colors wrongly on the real proposals and exits 0, and because three more cases write a wrong or unusable file without failing.

## Size: `[size-ok]` is justified

5 files, +1092, all named by the row. The gate counts 899 non-test lines against 650; the other 193 are the test file.

- **Dead weight:** about ten lines. The only code no proposal reaches is the selector reading of `tokens-from-css.mjs:125` (`.dark`, `prefers-color-scheme`, `data-theme`): all six `theme.css` files are one `@theme` block with `-light-` and `-dark-` names. All 45 roles of the role table are used by at least one proposal. The shapes are the row's plus Lucide's one ellipse, and the three source kinds (folder, sprite, `lucide-react`) are each used by a planned theme.
- **Duplication:** none. No function is written twice across the four tools; they share one path reader and writer, one SVG reader and one color converter. Nothing like them exists in JS in the repo: the other path and color code is the engine's Rust and a test-only OKLab to sRGB in `packages/ui/src/themeTokens.test.ts`. The path check is by nature a second copy of the engine's rule, so it has to agree with it (finding 3).
- **Density:** 62 of the 899 non-test lines are over 120 columns, about 960 lines if wrapped there. `scripts/sync-definitions.mjs` has 83 such lines in 1,449, so the style is the house's and the count is not hidden in long lines.

The size is the row's scope: four tools on a core the repo did not have. The fixes below add roughly 40 to 60 lines. The gate reads the mark from the row, so it has to be written there.

## What was run

| Tool | Input | Result |
|---|---|---|
| `icons-from-svg` | ink's sprite (61 symbols) | 48 icons, grid 24, stroke 1.7, exit 0. Numbers identical to the sprite |
| `icons-from-svg` | `lucide-react` (131 names) | 131 icons, exit 0. Overlaid on the renderer's own drawing of the original elements (314 paths, 42 circles, 29 rects, 16 lines, 2 polylines, 1 ellipse): no deviation |
| `icons-from-svg`, in memory | 119 Phosphor icons (kiln, faceplate, galley) and 42 pixel icons (bitfire) inlined in the proposals' pages | Fill style detected, 256 scaled to 24, identical by eye, none refused |
| `roughen-icons --onto` | Lucide onto ink's 48 | 131 icons, 112,578 bytes, largest path 1,701 bytes, exit 0. Same seed, same bytes |
| `vectors-from-svg --css` | ink's 12 files | 7 drawings, exit 0, one wrong token (finding 1) |
| `vectors-from-svg --css` | ink_2's 12 files | Both tiles refused, exit 1. With a colors file for them: exit 0, one wrong token (finding 1) |
| `tokens-from-css` | the six `theme.css` | 69 to 97 properties each, no bounds problem, exit 0 |
| The test file | as committed | 9 pass in 0.4 s. Without the proposals: 4 pass, 5 skipped |

Every icons and vectors file above was also checked by a port of the engine's `PathData::parse` and `arc_inside` written for this review, plus the contract's counts, ids, widths, dashes and sizes: no problem in any of them.

## Findings to fix

1. **`vectors-from-svg` takes the nearest color as a match and writes it** (`vectors-from-svg.mjs:24`, `:42-46`).
   - ink, run as the header says (`--css` only): `tile-light` gets `accent`. Its `#D3D3D2` is 0.003 from `selected` and 0.009 from `grid-dot`. `tile-dark` gets `canvas-dots`, so the pair is not merged and the file holds two tiles with different tokens. Exit 0.
   - ink_2, once a colors file names the two tile colors: the logo's outline `#202122` gets `canvas-dots` (the dark grid line, 0.014 away; the light foreground is 0.037 away, past the limit). Drawn with the draft tokens, the outline is pale grey in light and nearly gone in dark. Exit 0.
   - The limit is 0.03, and ink's own `selected` and `grid-dot` are 0.012 apart, so it cannot tell one theme's tokens apart. The only sign is "(nearest, …)" in a stderr line.
   - The test passes because it hands over the two colors the tool gets wrong (`theme-tools.test.mjs:153`).
   - Alpha goes the same way: a color with `fill-opacity` or `opacity` under 1, or an 8-digit hex, takes an opaque token with a note (`:46`, `:67`). Probe: `#FF7A2F` at 0.4 is written as `primary`.
   - Fix: a color takes a token only from the colors file or from an exact match in the file's mode. Anything else, and any lost alpha the colors file does not name, is refused with exit 1, with the nearest token printed as a hint. Print the other tokens that hold the same color (ink's `#202122` is seven tokens), and say when a `-light` and `-dark` pair differs only in token names.

2. **An icon or drawing that loses a shape is written anyway** (`icons-from-svg.mjs:233-235`, `:241`; `vectors-from-svg.mjs:105`).
   - A shape or group with `transform`, and a `use`, are left out with a `note:` and exit 0. Probes: a pencil whose ferrule is a rotated `rect` is written without it; a cog made of a `circle`, two `use` and a translated group keeps only the circle; a drawing for `vectors.json` loses its rotated `rect` the same way.
   - The engine checks bounds, not pictures, so nothing later catches it. The test asserts this behavior (`theme-tools.test.mjs:63`, `:78`).
   - None of the real sources has a transform (0 in 353 icons), so no planned theme is hurt today. An author converting a Figma or Illustrator export is.
   - Fix: such an icon or drawing is refused (exit 1) and left out, so the built-in icon shows. Applying `translate`, `scale` and `rotate` is optional.

3. **The path check is weaker than the engine's, so the tool can pass a file the app refuses** (`icons-from-svg.mjs:147-167`, `:137-144`, `:116-117`; engine `theme_values.rs:1440-1556`, `:1567`).
   - Arcs: the tool checks end points and radii; the engine also checks where the arc is furthest out. Probe: `M2 12A10 14 0 0 1 22 12` is written with exit 0 and the engine rule answers "arc extreme 12,-2 outside the box".
   - Size: the engine measures a path as it writes it back, with a space before each command (`:1547-1554`); the tool measures its own form without them, and `packPaths` fills each string to 8,192 of those bytes. Probe: one path of 7,931 bytes passes the tool and is 9,051 bytes written back. Any drawing over about 7 KB of path data meets this.
   - The real outputs are far from both (largest path 2,140 bytes, every arc inside).
   - Fix: write the space between commands, or count it; check arc extremes as the engine does, or on the points `arcPoints` already makes (`roughen-icons.mjs:53`).

4. **A second context erases the first** (`icons-from-svg.mjs:374`, `roughen-icons.mjs:158-160`, `:178`).
   - Both tools write `{ sets: { <context>: … } }` and nothing else. Probe: `icons-from-svg … --out icons.json`, then `icons-from-svg … --context nav --out icons.json`, leaves only `nav`, exit 0. `roughen-icons --onto` a file with `default` and `nav` writes only `default`.
   - kiln needs both in one file: light in the dock, regular elsewhere (§A.1, §B.4).
   - Fix: keep the other contexts of an existing `--out` and of `--onto`, or refuse to write over them.

5. **The tests miss what the findings and eight mutations show.**
   - The vectors test hides finding 1 and the icon test asserts finding 2. Add ink with `--css` alone expecting the two tiles refused, and a transformed shape expecting exit 1.
   - Of twelve mutations tried on a copy, four were caught. These eight passed all nine tests: a rounded `rect` drawn square, an ellipse's `ry` ignored, a view box origin ignored, the `style` attribute ignored, the mode filter of the palette removed, `packPaths` never splitting, pen ends that never run on, closed shapes that never overlap. One expected string each closes the first five, and one drawing over 8 KiB the sixth.
   - Without the proposals, `roughen-icons` and `vectors-from-svg` run no assertion. The seed, box and grammar checks need only Lucide, and one written SVG covers vectors.

## Small ones, same pass

6. **`tokens-from-css` writes the path it was given into the draft** (`tokens-from-css.mjs:190`). Called with an absolute path, `source` holds the home folder and the account name, in a file meant for a theme repo. Write the file name only.
7. **Two rows that want one token: the first wins without a word, and a name coincidence outranks the role table** (`tokens-from-css.mjs:161-162`, `:171`). ink_2's `--font-heading` (JetBrains Mono, its small heading) is spelled like the contract's CSS variable, so it takes `font.heading` ahead of `--font-screen-title` (Caveat). §A.3 wants Caveat there. Mark the losing row, and rank a CSS-name match with the role table, not above it.
8. **Straight strokes are wavier than ink's** (`roughen-icons.mjs:121`). At UI size the 83 roughened icons read as the same hand as the 48 drawn ones. Enlarged, the roughened line crosses the clean line 1.09 times per 10 units on straight runs against ink's 0.65 (63 runs on the 48 shared icons); the peak offset is the same (0.54) and corners are as tight as ink's. The wave count is per stroke, not per length, so the minus of `zoom-out` is a tilde and the bars of `pause-circle` bend where ink's short strokes are one shallow bow. Scale the count with the length and add crossings per length to the pen test.
9. **Paint that is dropped without a note.**
   - Lucide's per-element `fill` is replaced (`icons-from-svg.mjs:274`): the four dots of `palette` lose it and draw hollow in WebKit when the clean set is used as it is.
   - `fill-rule` is not read (`:173`), so an even-odd icon in a fill set, or drawing, fills its holes. No real source uses it. Refuse or note it.
   - A path whose `stroke-width` is not a number is dropped without a note (`icons-from-svg.mjs:252`); a browser draws it at 1.
   - A missing input file ends in a raw stack trace (`roughen-icons.mjs:158`), and a second positional argument is ignored by `roughen-icons` and `tokens-from-css`.

## What held

- **SVG reading.** Paths (relative, shorthand, packed arc flags, implicit repeats), lines, circles, ellipses, rects with radii, polylines, symbols, inherited paint and the `style` attribute all come out right on the four real sources. Fill and stroke sets are told apart, and the stroke width is scaled with the box.
- **The pen.** Seeded and repeatable, always inside the box, one stroke per element as ink draws, drawn icons kept byte for byte under `--onto`. The match with ink's hand holds by eye at UI size (finding 8 is the one difference).
- **Colors.** `#ff0000` is `oklch(0.628 0.2577 29.2339)`; alpha, shorthand hex and `oklch()` read back exactly. Exact matches are right: ink's four frames, and its logo, which follows the mode as the proposal's own pictures do.
- **The drafts.** Sane for all six: `primary-text` to `primary`, `primary` to `primary-solid` and `ring`, surfaces, text, status, hairlines, terminal, fonts and the shell sizes, each inside its bounds. They suggest 20 to 22 of the 79 color tokens per mode and leave sizes, radii and most weights to the author.
- **No dependency, no network, no private data.** Only `node:` modules and each other. Lucide is read as text from the dependency the repo already has. No address, path or name in the five files. The test writes its own SVG text to the system temp folder and removes it; no proposal file or part of one is in the repo.
- **The C2PA manifest** inside ink's `logo-mark.svg` and `icons.svg` reaches no output.

Sheets, while the scratch folder lasts:

- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-parse-a.svg.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-parse-b.svg.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-hands.svg.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-mixed.svg.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-short2-crop.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-vec-ink-crop.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-vec-ink_2-crop.png`

## For the orchestrator

- **The count in §A.2 is stale.** ink draws 48 of the contract's 131 names, so 83 are roughened, not 75. Twelve of its 61 symbols are not contract names (`command ellipsis group radio replace shell split summary sun tag text wrench`) and `home` and `house` are both drawn. If any of the twelve should stand for an app icon, THEME-02's map file has to say so.
- **The test file runs from no command.** Neither the gate nor `package.json` runs `node --test scripts/theme-tools/theme-tools.test.mjs`, and the row does not own those files.
- **The contract says less than the engine.** `value_types.path.rule` names end points, control points and radii; the engine also refuses arc extremes outside the box and a path over 8 KiB as written back. Finding 3 follows the engine. The contract text could gain the two sentences.
- **Two inconsistencies of the proposals themselves** that THEME-02 and THEME-07 meet: ink's tile SVG is `#D3D3D2` where its `theme.css` has `grid-dot` `#d0d0cf`, and ink_2's `logo-mark.svg` is ink's file with ink's colors. Both need a colors file whatever the tool does.
- **ink's skyline and sleeping robot are not files.** They are inline in `html/01-home.html`, painted by a class and CSS variables (`var(--soft)`, `var(--sheet)`). `vectors-from-svg` takes files with literal colors, so THEME-02 lifts the two by hand first (949 and 442 bytes of path data).

## Fix check (cf49f260)

Checked 2026-12-27. The delta is `git diff b2773c6c cf49f260`: one commit, 24 files, +650 −263, the five tool files and 19 new files under `scripts/theme-tools/fixtures/`. The tools ran from the worktree as committed and wrote only to the scratch folder; the worktree stayed clean. The gate was not run here.

| Task | Tip | Verdict |
|---|---|---|
| KIT-05 | `cf49f260` | **PASS**, six things left to fix forward, none of them a finding of the first round |

### The five findings

1. **Colors: fixed.** A color takes a token from the colors file or from an exact match in the file's mode, and nothing else.
   - ink with `--css` alone: both tiles refused, exit 1, the nearest token given as a hint (`accent`, 0.003 away; `canvas-dots`, 0.012 away). The other five drawings are written with the tokens of the first round.
   - ink_2 with `--css` alone: the logo's three colors and both tiles refused, exit 1.
   - With a colors file both write six drawings, the tiles merged into `tile`. Drawn with the draft tokens, both logos and all frames are right in both modes.
   - "Exact" is 0.0005 in OKLab, under one step of 8-bit hex: `#c9c9c9` against a token at `#c8c8c8` is 0.003 away and is refused.
   - Lost alpha is refused: `fill-opacity`, an 8-digit hex, a group's `opacity` (multiplied down the tree) and `currentColor` under an opacity. The colors file can accept one by naming the color with its alpha.
   - Tokens that share the color are printed, and so is a pair that differs only in token names.
2. **Lost shapes: fixed.** Transforms and `use` are applied; what cannot be carried refuses the icon or drawing with exit 1.
   - 30 generated cases, drawn over WebKit's own rendering of the source: translate, rotate about a point, scale, both mirrors, `matrix`, `skewX`, `skewY`, nested groups, a list with commas, arcs with large flags and rotated ellipses, round rects, circles, lines, polylines and polygons, `use` with `x` and `y`, with a transform, of a group that has its own transform, nested, and by `xlink:href`, a view box with an origin and a 256 box. The converted outline lies on the source in every cell.
   - Against matrix maths written for this check, the 18 path cases are within 0.01 units as written, except three that carry the half arcs of "What is left" 5. Those three are exact before rounding.
   - Refused, each probed: text, an image, a nested `svg`, a `use` of a symbol, an unknown transform, an even-odd fill, a stroke width that is not a number, a translucent icon, and a stroke under an uneven scale or a skew.
   - The probes of the first round: the pencil keeps its ferrule and the cog has its four parts.
3. **The path rule: fixed.** `checkPath` is now the engine's rule.
   - The engine's own `PathData::parse`, `arc_inside`, lexer and screen were copied unchanged out of `theme_values.rs` into a program in the scratch folder and compiled with `rustc` alone. `checkPath` ran against it on 230,000 generated paths: 61,878 accepted, about 51,000 refused for an arc extreme, 243 for size as read or as written back, the rest for points, grammar, exponents and forbidden characters, with numbers a fifth decimal either side of the edge. No disagreement.
   - Every path written from the real proposals passes that program too (8 files, the longest path 1,807 bytes as written back), and so do the generated cases.
   - Paths are written with the space the engine writes, and the packer counts it. The two probes of the first round are refused.
4. **Contexts: fixed.** A second `--context` keeps the first, `--onto` a file of two keeps the other, and a file that is not an `icons.json` is not written over (exit 2).
5. **Tests: fixed.** 16 tests pass in 0.9 s; 12 run without the proposals.
   - The eight mutations that survived the first round are all caught.
   - Of 57 mutations tried on a copy, 48 are caught. The nine that survive sit in branches no fixture reaches ("What is left" 4).
   - The 22 mutations the fix round reports are not in the diff, so they were not read.

### The small ones

- **6, the source path:** the draft holds `theme.css`.
- **7, two rows and one token:** the role table goes before a name match and the losing row is listed. ink_2's `font.heading` is Caveat. No other token of the six drafts changed.
- **8, the pen:** short strokes are one bow. The minus of `zoom-out` and the bars of `pause-circle` now read like ink's own `minus` and `pause`, and the three-hands sheet still reads as one hand. On the measure of the first round the crossings per 10 units are 0.52 against ink's 0.52 on runs of 12 units or more (0.71 before). On runs of 8 to 12 units they are still 1.43 against 0.55, and 1.04 against 0.65 over all (1.09 before).
- **9, dropped paint:** Lucide's own `fill` is kept and noted on `palette`, an even-odd fill and a bad stroke width are refused, a missing file is one line with exit 2, and a second input is refused.

### Size

The tools are 1,110 lines (899 before). With the fixtures the gate counts 1,175 non-test lines.

- **No padding.** The port of the engine's rule is about 110 of the 211 added lines, written line for line beside the Rust, which is what let the comparison above come out clean. The rest is the transform maths (about 35), the reader that carries matrices and `use`, the context-keeping writer and the one-line error exit. `tokens-from-css` shrank: the selector reading is gone.
- **Nothing unused:** every function and import has a caller, and there is no debug output.
- **One repeat of about ten lines:** an arc's centre form is worked out in `arcInside` (`icons-from-svg.mjs:198-214`) and again in `arcPoints` (`roughen-icons.mjs:56-72`). The first mirrors the Rust, so it is better left.

`[size-ok]` stands.

### What is left

None of these is a finding of the first round, and no planned theme meets one: Lucide, Phosphor, pixelarticons and ink's files paint with attributes and use no dash under a transform, no mask and no overlapping fills. They are for the next change to these files, before `KIT-03` tells outside authors to use the tools.

1. **A style sheet is not read, and nothing says so** (`icons-from-svg.mjs:306`, `:309-317`). Shapes painted through `class` and a `<style>` element, which is Illustrator's default export, are read as filled black. Probe: a folder of three stroke icons written that way becomes a fill set of open lines (the minus draws nothing), exit 0, no note. `vectors-from-svg` refuses the same file only because black is no token. Refuse a drawing whose shapes carry `class` beside a `<style>`.
2. **A dash is not scaled with its stroke** (`icons-from-svg.mjs:407`). Under `scale(2)` a width of 1.5 becomes 3, which is right, and its dash `3 2` stays `3 2`, exit 0. Scale the dash by the same factor.
3. **Joining and splitting filled shapes changes their holes** (`icons-from-svg.mjs:519-524`, `vectors-from-svg.mjs:91`). Both are older than the fix.
   - A filled ring of 13 KB of path data is split between its two subpaths and written as two filled discs, exit 0.
   - An icon's elements are joined into one string, so a filled element drawn over another in the opposite direction becomes a hole: a solid square with a small square on it is written as a frame.
   - Refuse a fill that needs a split, and write one string per filled element.
4. **Nine mutations survive.**
   - The order of a child's transform and its parent's, `skewX` read as `skewY`, the second number of `scale`, the stroke width under a scale, the refusal of a stroke under an uneven scale, the refusal of a translucent icon, and the paint problems in `vectors-from-svg`. The behavior is right in each (the probes above); no fixture has a scale, a skew or a transform inside a transformed group.
   - The pen's short strokes waving like long ones (`roughen-icons.mjs:124`): the crossings check reads runs of 10 units or more (`theme-tools.test.mjs:180`), where the change does nothing.
   - The packer's count of the joining space, at the exact limit.
   - One fixture with a scaled and skewed group inside a turned one, two more refused symbols, an even-odd drawing and a crossings count on runs under 8 units close them.
5. **A half arc moves up to 0.11 units at two decimals** (`icons-from-svg.mjs:519`). When the radius of a half circle or half ellipse rounds up, the arc is no longer a half and flattens: Lucide's `paperclip` by 0.106, Phosphor's `eye-off` by 0.111, a half circle under a skewing matrix in the transform cases by 0.111. Nothing shows at UI size, and the first round wrote the same. The engine keeps four decimals: write arc radii with three, or round them down.
6. **A clip path, a mask and a filter are noted, not applied, with exit 0** (`icons-from-svg.mjs:389-390`). The header says so. A clip the size of the frame, as Figma writes, cuts nothing; a mask or a filter always changes the picture (probe: a masked line is written whole). Refuse those two.

Smaller: for a file without `-light` or `-dark` the match line does not say which mode's token matched (`vectors-from-svg.mjs:47-49`); the tokens that share the color are listed.

### For the orchestrator

- **The row needs two edits for the gate.** `scripts/theme-tools/fixtures/` is not among the row's files, and the `[size-ok]` mark is not in the row. The gate reads both from the row.
- **The fixtures are synthetic:** 19 files, 65 lines, 4 KB. None of their path data is in a proposal's assets, their palette is called made up and six of its eight colors are in no proposal's `theme.css` (the other two are plain greys), and they hold no path, name or address.
- **THEME-02 and THEME-07 need a colors file** for the tiles, and THEME-07 for the logo as well. The refusal prints the nearest token for each.
- **Still open from the first round:** the test file runs from no command, and §A.2 says 75 of 136 where it is 83 of 131.

Sheets, while the scratch folder lasts:

- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-tf-crop.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/sheet-tf-shapes-crop.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/fixpen/sheet-short-new-crop.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/fixpen/hands-top.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/fix/sheet-vec-ink-crop.png`
- `/private/tmp/claude-501/s/168256980452/scratchpad/KIT-05-review/fix/sheet-vec-ink_2-crop.png`
