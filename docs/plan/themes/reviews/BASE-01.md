# EPC-025 wave 4, review of BASE-01 (the built-in `base` pack and `--verify-css`)

Reviewed 2026-12-27 against the row "BASE-01" of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4, `docs/plan/LINE-C-THEMES.md` §6, `definitions/theme-contract.json` (version 1, 175 variables) and `docs/plan/themes/TASK-RULES.md`. The diff is `epic/EPC-025-themes...task/BASE-01` at `8c103234` (merge base `4029a671`): 3 files, +761, the three the row names. In the worktree only `node scripts/sync-builtin-theme.mjs --verify-css` ran (it writes nothing; the tree stayed clean). Everything else ran on copies in `/private/tmp/claude-501/s/168256980452/scratchpad/rev-base01/`. The gate stays the orchestrator's.

| Task | Tip | Verdict |
|---|---|---|
| BASE-01 | `8c103234` | **BLOCK**, three findings, all in `scripts/sync-builtin-theme.mjs` |

The pack is right. All 175 tokens equal what the app draws today in both modes, the values chosen for tokens with no CSS are right or have no reader, the pack is inside every bound of the contract, and it holds no private data. The two JSON files need no edit, so `THEME-04` can copy them as they are.

What blocks is the verifier. It catches every changed value of a declaration it reads (98 of my mutations), and raises no false alarm. But it passes three kinds of real difference: a declaration that is removed, a token set by any rule other than the first `:root` and the first `.dark`, and a number written without its unit. With all three applied at once to a copy of the stylesheet it still prints "the pack and styles.css agree" and exits 0, while a browser draws seven tokens differently. Each fix is a few lines in the script.

## What holds

- **All 175 tokens, both modes (350 values).** A browser was the judge of meaning. Chromium 159 (headless Brave, driven over a pipe, no port and no server) loaded the worktree's real stylesheet, compiled by the repo's Tailwind 4.3.5 over the real sources, beside declarations written from `theme.json` by code that shares nothing with the verifier. Each value was read through a typed property (`background-color`, `box-shadow`, `background-image`, `font-family`, `transition-timing-function` and so on), so the browser states what it means.
  - 120 tokens by their variable: the 119 that `styles.css` declares, and `--spacing`, which Tailwind's theme layer declares. With the 12 React Flow variables that is 264 values, all equal.
  - 35 tokens by the utility the components use today: `canvas-foreground` against `.text-foreground`; the 20 weights against `.font-normal` to `.font-bold`; `text.xs` to `text.3xl` against `.text-xs` to `.text-3xl` (12 to 30 px at the 16 px root); `blur-xs`, `-sm`, `-md` against `.backdrop-blur-*` (4, 8, 12 px); `elevation.2xs` to `md` against `.shadow-2xs` to `.shadow-md`. All equal. For the four shadows that is after dropping Tailwind's four empty ring layers and reading `rgba(0, 0, 0, a)` as `oklch(0 0 0 / a)`.
  - 20 tokens have no variable and no utility. Fourteen state a fact of today that was checked another way: `body` has no variation axes and normal tracking, the compiled sheet has no `backdrop-saturate` utility, `font-min` 0 swaps nothing, and the terminal follows the mode (`packages/inspectors/src/XtermLogViewer.tsx:29`). Six have no reader at all: `avatar-foreground`, `heading-1` to `heading-3`, `note` and `ease-exit`.
- **No other rule moves a token today.** In the compiled sheet, outside `:root` and `.dark`, a contract variable is set only by Tailwind's theme layer (`--spacing`, `--text-xs` to `--text-3xl`, `--blur-*`, equal to the pack) and by the two Compact rules (`packages/canvas/src/styles.css:645-651`). No code sets a custom property inline, and `index.html` puts `.dark` on the root element, so reading `.dark` over `:root` is right.
- **Terminal.** The 40 `term-*` values convert back to exactly the sRGB bytes xterm gets today: the twelve per mode that `buildTerminalPalette` sets (`XtermLogViewer.tsx:29-64`) and the defaults of xterm 5.5.0 for ANSI 0, 4, 5, 7, 8, 12, 13 and 15.
- **Avatars.** `avatar-0` to `avatar-9` are the ten literals of `IDENTICON_PALETTE` (`packages/ui/src/IdenticonAvatar.tsx:27-38`).
- **The values chosen for tokens with no CSS.**
  - `canvas-foreground` is `{color.foreground}`, a reference, as the contract says of base. Text on the canvas is `text-foreground` today, and a theme that changes only `foreground` still moves it.
  - `elevation.2xs` to `md` are Tailwind 4.3.5's `shadow-2xs` to `shadow-md`, layer by layer. They are the four the app uses (`shadow-2xs` 8 times, `-xs` 6, `-sm` 3, `-md` 1); no `shadow-lg` or larger is used, and no shadow color utility overrides them.
  - `blur-xs`, `-sm`, `-md` are 4, 8 and 12 px, the three steps in use. `saturate-glass` is 1: no glass is saturated today (the one `saturate-50` is a filter on disabled nodes).
  - The weights are 400, 500, 600 and 700 for each role, which is what `font-normal` to `font-bold` give whatever the role.
  - Tracking 0 and no axes equal `normal`. `font-min` 0 never swaps a font.
  - `density.comfortable` is 0.25 rem, Tailwind's `--spacing`. `terminal.scheme` is `follow`.
  - `heading-1` to `heading-3` (20, 18, 16), `note` (16) and `ease-exit` (the curve of `ease`) have no reader: no part style picks a heading or note step in base, and nothing animates an exit with its own easing. They are inside their bounds, at the floor for `heading-3` and `note`. Harmless.
  - `avatar-foreground` is `oklch(0.985 0 0)`. Nothing reads it: the identicon draws cells, not letters. See the note for the orchestrator on its contrast.
- **Leaving out `font.heading`, `font.display` and `font.note` is right.** The contract sets a role that is left out in `font-sans`, and a font value has no form that refers to another role. If base wrote the sans stack three more times, a theme that sets only `font.sans` would keep base's stack for its headings, because a token a theme leaves out keeps the value of base. Today's `--font-heading: var(--font-sans)` says the same, and the verifier refuses a pack that gives `font.heading` a stack of its own.
- **Valid against the contract.** A validator written for this review found nothing but the three fonts left out: every name exists, every color is a listed form inside the OKLCH bounds, `scrim` has an alpha of 0.32 and 0.68 (0.2 to 0.85), every shadow has at most three layers inside the layer bounds, the ambient gradient is inside the size and position bounds, the text steps equal their reference sizes, Compact is not above Comfortable, the control heights stay over 18 px at Compact, the font families match the family pattern, and no value holds a refused character.
- **Slots and manifest.** All 37 slots are present at their defaults. The manifest has every required field of spec §6.2, the id `base`, both modes, contract 1, `core.min` 0.1.0 (the core's version), no asset, no icon set, and its description says these are today's values until `BASE-02`.
- **No private data.** No path, address, name or key in the three files; they are plain ASCII but for two middle dots in a message of the script.
- **The verifier, where it reads.** 139 mutations on a scratch copy of the tree. The 16 respellings that mean the same pass: `1.000` as `1`, a hue on a color without chroma, 268 as 628, `150ms` as `0.15s`, a shadow with its color first, `inset` last, families without quotes, four equal corners, a comment inside a value. 98 real differences fail: every field of a color, a shadow, the gradient, a font stack, a duration, an easing, a radius; a reference to another token or a literal in its place; a React Flow variable; an unknown variable; a shared token changed in `.dark`; a token missing from `.dark` or from the pack; an unknown token, block or slot; a slot away from its default; the manifest's id, modes and contract. No false alarm.

## Blocking findings

1. **A declaration that is removed passes.** The comparison walks only what the stylesheet declares (`scripts/sync-builtin-theme.mjs:358-382`). A token with no declaration goes to a list that is printed (`:384-389`) and, in the header's words, "listed, not refused" (`:15`). Nothing holds that list, or the counts the row names.
   - Fails, each with exit 0:
     - Delete `--card` from `:root` (it stays in `.dark`). The token is not even listed, because the list wants it absent from both rules. Light mode has no card color.
     - Delete `--radius-pill`. The output says "not in styles.css yet (57)" instead of 56.
     - Delete all 72 declarations from the light palette to `--ambient`. The output says "60 custom properties in :root ... 190 compared ... the pack and styles.css agree".
   - Scenario: wave 4 runs `TOKENS-02`, a codemod over `packages/canvas/src`, beside this task. A merge that drops a line of `:root` leaves the app without that value, and the verifier agrees. `TOKENS-03` then takes "pack and stylesheet are equal" as given, its generated file brings the value back, and its before and after pictures differ with nothing to say which side is today's look.
   - Fix: hold the list. Keep the names of the tokens that have no CSS yet (56 today) in the script. A token that is missing from `:root` and not on the list is a difference, and so is a token on the list that is declared. `TOKENS-03` empties the list.

2. **Only the first `:root` rule and the first `.dark` rule are read.** `cssCustomProperties` takes "the first rule whose selector is exactly" the one asked for (`:269-281`), and the modes are built as `.dark` over `:root` whatever their order in the file (`:353`).
   - Fails, each with exit 0: a second `:root { --canvas: ... }` at the end of the file; a second `.dark { --popover: ... }`; the same in `html { ... }`, in `:root.dark { ... }` and in an `@media (prefers-color-scheme: dark)` rule; `.dark` moved above `:root`. In the browser the second `:root` rule changes `--canvas` in both modes.
   - Scenario: `styles.css` is 651 lines, `TOKENS-03` splits it into layers and a generated file, and `GRAPH-02` edits the edge rules lower in it. A rule added there, say `:root { --nav-rail-width: 96px; }` beside the rules that use it, changes the shell while the verifier still reads 88 px from the first rule. `TOKENS-03` inherits this reader for its own check.
   - Fix: read every rule. Refuse a second `:root` or `.dark` rule, `.dark` before `:root`, and a contract variable set by any other rule outside the `@theme` blocks, except a named list (today the two Compact rules, `styles.css:645-651`).

3. **A number without its unit is accepted on the stylesheet side.** `canonLength` (`:100-104`) and `canonTime` (`:106-110`) give a bare number the token's unit. That is the contract's rule for a pack's JSON, not for CSS, but `canonCss` (`:246-251`) and `cssShadow` (`:146`) use the same two functions for the stylesheet.
   - Fails, each with exit 0: `--text-4xs: 9`, `--radius-md: 6`, `--duration-fast: 150`, `--spacing-compact: 0.2`, `--elevation-card: 0 1 2px ...`. In the browser the radius becomes 0, the duration 0 s, the text takes its parent's size and the shadow is dropped, because each use is invalid.
   - Scenario: the pack holds bare numbers (`"md": 6`, `"fast": 150`), and `TOKENS-03` makes this script write the stylesheet from the pack. A writer that forgets one unit is the most likely mistake there, and this comparison is the writer's own check.
   - Fix: on the stylesheet side a length or a time needs its unit, unless it is 0.

## Smaller takes

- **Bounds the header promises.** The header says a pack that "holds a number outside its bounds" is refused (`:9`), but the check reads only a plain number (`:309-312`). A corner of 64 px in a list (the bound is 32), a `scrim` alpha of 0.95 and a shadow blur of 200 px pass when the stylesheet says the same. The pack is inside all of them. Check them, or say "plain numbers" in the header.
- **Two unread lengths compare equal.** A shadow length that cannot be read becomes `null` on both sides and `canonShadowLayers` only looks at the color (`:121`), so a pack `"y": "1em"` equals a stylesheet `1rem`. Make an unread length a difference, as an unread color is.
- **A generic family in quotes.** `cssFont` strips the quotes of every family (`:204`), so `"sans-serif"`, a family of that name, equals the generic `sans-serif`.
- **Three kinds of value will read as different the day they get CSS.** A choice is compared in JSON quotes against bare text (`:237` against `:261`), font axes as `{}` against `normal`, and tracking as `0` against `0em` because `css_unit` is not written (`:233-235`). This fails on the safe side, but `TOKENS-03` meets it on its first run for 11 tokens.
- **The first output line.** It says "175 tokens in 2 modes" (`:386`); the pack sets 172 and three follow sans.
- **Size.** +761 against the 650-line guard, and the row has no `[size-ok]`. 357 lines are the pack's data and the script is 404. Fine as data; the row could carry the mark.

## For the orchestrator (not this task)

- **Contract: the fonts that follow sans.** That heading, display and note fall back to sans is prose only (`token_groups.font.note`). The script names the three roles itself (`:30`) and `ENGINE-03` will have to do the same. Put it on the three tokens as data.
- **Nothing runs `--verify-css`.** No test calls it and the gate does not. Run it at the `TOKENS-02` merge and at the feature merge, or let `TOKENS-03` call it from `themeTokens.test.ts`, which it owns.
- **Base has no `graph` and no `terminal` section.** The row asks for tokens and slots only. But the contract says a graph or terminal field a theme leaves out keeps the value of base (`defaults`), those fields carry no default, and `TOKENS-03` generates `builtinRuntime.generated.ts` from this pack. No row before it owns writing today's values into the pack: the terminal at 12 px, 1.35, no blink and its own font stack (`XtermLogViewer.tsx`), and the edge paints of `graphSkin`.
- **`touches`.** `["tokens", "fonts", "layout"]` is written before any rule works the list out, and spec §6.2 has the host refuse a manifest that says otherwise. With every slot at its default and no font file, whoever writes that rule (`ENGINE-03` or `PACK-01`) checks base against it.
- **Letters on avatar colors.** `avatar-foreground` on the ten avatar colors gives 3.07 to 5.72:1, under 4.5:1 on six of them. A dark ink (`oklch(0.160 0.014 274)`) gives 3.25 to 6.07:1. No single ink reaches 4.5:1 on all ten, so the avatar pair that is still to be added can hold 3:1 with today's colors, not the text floor. It matters when `avatar.model: monogram` is built.
- **Text steps in px.** The pack's 12 to 30 px equal Tailwind's rem steps only at a 16 px root. The contract's unit is px, so once `TOKENS-03` writes them the seven steps no longer follow a changed default font size of the browser. A contract decision; worth one line where it is recorded.

## Not checked

- The gate and the vitest suite were not run by this review.
- The app itself was not started: no `capture.sh` run and no daemon build. The browser check used the real stylesheet compiled over the real sources, on a static page. What that cannot show is a value the app sets at run time, and the source sets none.
- The slots were checked to be the contract's defaults, not that each default is what the app does today. That is the contract's claim, reviewed with `CONTRACT-01`.
- The epic tip has moved past the merge base (`GRAPH-01`). None of the files this task reads changed there: the contract, `styles.css`, `XtermLogViewer.tsx` and `IdenticonAvatar.tsx` are the same.

## Fix check (4f8ad5df)

Checked 2026-12-27. The delta is `git diff 8c103234 4f8ad5df`: one file, `scripts/sync-builtin-theme.mjs`, +272 −81. The pack, the contract and the stylesheet are byte for byte what the first round read, so the 350 values of "What holds" stand. In the worktree only `--verify-css` ran (exit 0, the tree stayed clean); the mutations ran on the scratch copy. The gate and the vitest suite were not run here.

| Task | Tip | Verdict |
|---|---|---|
| BASE-01 | `4f8ad5df` | **PASS**, three follow-ups for `TOKENS-03`, which owns the script next |

### The three findings

1. **Removed declarations: fixed.** `NO_CSS_YET` names the 56 tokens with no CSS. A token or a React Flow variable that a mode lacks fails unless it is on the list; a listed name that is declared fails; a listed name that is no token fails. The three deletions of the first round fail, the 72 light declarations included. So do a React Flow variable deleted from `:root` and a token moved from `:root` into `.dark`.
2. **Every rule is read: fixed.** A second `:root` or `.dark` rule, `.dark` before `:root`, and a token set in `html`, in `:root.dark` or in a media rule all fail. So do the forms I added: `:ROOT`, `:root, :host`, `:root` inside `@layer`, `.dark` inside `@supports`, a media rule inside a media rule, keyframes that move a token, a component rule, a React Flow variable set on `.react-flow`, the Compact selector reused for another token, the Compact rule inside a media rule, a rule nested in `:root`, a `.dark` that is not closed, and both rules turned into selector lists.
3. **Units: fixed.** On the stylesheet side a length needs its unit unless it is 0, and a time needs `ms` or `s` even at 0. The five cases of the first round fail, and so do a bare control height, a bare shell length, one bare corner in a list of four, a bare blur in a dark shadow and a duration in `px`.

The smaller takes are in as well: bounds of a corner list, of a color's alpha and of shadow layers and their count; an unread shadow length is a difference; a quoted generic family is not the generic; choices, font axes and tracking compare in their CSS forms; the first line says "172 of 175 set".

### The rerun

191 cases: the 139 of the first round and 52 new ones.

- 25 respellings that mean the same pass. The new ones cover what a stricter reader could trip on: a brace inside a string, a comment that looks like a rule, a semicolon inside a `url()`, another rule with a variable that is no token, a shared token repeated in `.dark` with the same value.
- 150 real differences fail: the 16 the first round saw pass, the three bounds cases, and 131 others.
- No false alarm, and nothing missed.
- 6 cases change a pack value that has no CSS inside its bounds (for example `text.xs` 13). They pass, as they must: no stylesheet can confirm them, so those values rest on the first round.
- 10 cases are recorded under "What is left".

The fix round reports 46 planted cases of its own. They are not in the diff, so they were not read.

### What is left

None of these is one of the three findings. They go to `TOKENS-03`.

1. **The `@theme` blocks are not read.** This is the exception the first review wrote into its own fix. `@theme { --spacing: 0.3rem; --text-xs: 13px; --blur-md: 20px; }` exits 0, and Tailwind then writes the three into its theme layer (compiled and seen), so every spacing, the 12 px text and the blur of floating chrome change while the pack says 0.25 rem, 12 and 12. It is open for the 11 tokens with no CSS that bear Tailwind's own names: `--spacing`, `--text-xs` to `--text-3xl`, `--blur-xs` to `--blur-md`. `themeTokens.test.ts` already holds `@theme inline` to color mappings and `@theme reference` to the `:root` values; nothing holds the plain `@theme` block. Refuse a name of `NO_CSS_YET` there, in the script or in that test.
2. **One file, top-level rules.** `TOKENS-03` moves the values into `theme.generated.css` and puts the sheet in layers. The script reads `styles.css` only and now refuses `:root` inside `@layer`, so it must learn both. Until then a local `@import` that sets a token is not seen.
3. **The Compact rules are allowed by selector, not by value.** `--spacing: 0.5rem` in the first of them passes, though Compact then no longer reads `density.compact`. Hold the two values: `var(--spacing-compact)` and the Comfortable unit.

Seen and fine: the bounds of a gradient and of a color's lightness, chroma and hue are not checked, and the header no longer promises them (they are the daemon's). A hex color, which the contract allows in a pack, is refused as unread; right for base, whose colors are OKLCH. A stray closing brace hides the rules after it from the script, but Tailwind refuses to compile such a sheet ("Missing opening {"), so it cannot ship.

### `avatar-foreground`

The fix round's claim holds. The ten avatar colors have a luminance of 0.126 to 0.278, so no ink reaches 4.5:1 on all of them: pure black does best with 3.52:1 at worst, pure white reaches 3.21:1, today's `oklch(0.985 0 0)` 3.07:1. Keeping today's value is right: it is at least 3:1 on every avatar color and nothing reads it. For the orchestrator: the avatar pair still to be added can be a 3:1 pair with these colors, or the avatar colors change with `BASE-02` or with the task that builds `avatar.model: monogram`.

### Size

The whole diff is now +952 (the script 595, the pack's data 357) against the 650-line guard, and the row has no `[size-ok]`. The orchestrator's mark to give.
