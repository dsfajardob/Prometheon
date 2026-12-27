# EPC-025 wave 1, review B: TOKENS-01

Reviewed 2026-12-27 against `docs/plan/LINE-C-THEMES-BUILD.md` (§F.1, §F.3, §F.6, §B.3), `docs/plan/LINE-C-THEMES.md` (§3.1, §3.5, §5.3), `DESIGN.md` and `docs/plan/themes/TASK-RULES.md`. The diff is against the merge base `3889021d`; `dev` has not touched either file since. Nothing was run in the worktree and the gate stays the orchestrator's. Probes ran on copies in `/private/tmp/claude-501/s/168256980452/scratchpad/wave1b/`.

| Task | Tip | Verdict |
|---|---|---|
| TOKENS-01 | `24f2dff2` | **PASS**, eleven short takes, none blocking |

## TOKENS-01: PASS

Scope and size: 2 files, +261 −27, both owned (`packages/canvas/src/styles.css`, `packages/ui/src/themeTokens.test.ts`). No component, no `DESIGN.md`, no plan file. The added lines hold no hex, `rgb()`, `hsl()`, gray utility or `transition-all`; every new color literal is a token declaration inside `:root` or `.dark`; the only cast in the test is `as const`.

The claim of zero visual change holds. It rests on two things: the implementer's dumps, which are sound for what they reach, and a check of the compiled stylesheet that reaches every selector and state the dumps do not.

### The check that covers every state

Both tips were compiled with the installed Tailwind 4.3.5, scanning the same sources Vite scans, as the dev build and again through Lightning CSS as the production build does. The stylesheets the two capture runs applied equal these compiles (but for what Vite's wider scan adds: `.antialiased` from `index.html` in both runs, and an unused `.font-heading` in the `dev` run), so the dumps really are `dev` against the tip.

The compiled diff is small and has no other content:

- 16 radius declarations in 13 rules go from a length to `var(--radius-*, <the same length>)`.
- `font-sans` and `font-mono` go from the stack to `var(--font-*, <the same stack>)`; Tailwind's `--default-font-family` and `--default-mono-font-family` likewise.
- `--default-transition-duration` and `--default-transition-timing-function` read `--duration-fast` and `--ease-standard`.
- Eight host rules read a token where they had a literal (two transitions, the port shadow, `::selection`, three scrollbar colors, the Compact spacing unit), and the four mini map literals go through `--minimap-*`.
- `--font-sans`, `--font-mono` and `--radius-lg` move from Tailwind's theme layer to the unlayered `:root`, same values.

Then the 59 token references of the compiled "after" file were replaced by the `:root` and `.dark` values and the result was compared with the compiled "before" file, line by line. What is left is 13 utility classes that no component uses (take 6) and the `color-mix` fallback of the selection color, which moved from `::selection` into `:root` and means the same in a browser with or without `color-mix`. Every `var(--x, fallback)` carries a fallback equal to its `:root` value (0 mismatches).

So for every selector in the stylesheet the declared value is the same once the variables resolve, provided no element below `:root` declares one of these tokens again. None does: no rule of `styles.css` outside `:root`, `.dark` and the Compact rule sets a custom property, and no component writes one in a `style`. `.dark` is only ever on `<html>` (`theme.tsx:64`), and React Flow's own `dark` class repeats the same values.

### The implementer's evidence

- **The driver does what it says.** 14 states (Home, Settings, Settings in Compact, the flow editor, the editor with a wire over a compatible port, session Summary, session Turn; light and dark), every element with a test id plus the `react-flow__*` and `prometheon-*` elements, `::before` and `::after` where they have content, 480 longhand properties each, `::selection` on the body and every custom property of the root.
- **The compare does not hide anything.** It reports elements present on one side only (0 and 0), fails on a different property list, and renames only run-time ids. Run again on the two attached dumps it prints the attached text byte for byte: 2,270,400 values, 0 differ, 0 root variables changed or gone, 66 new.
- **The dumps are not empty agreement.** Inside one dump, light and dark differ in 6,681 values, Compact changes 354, the dragged wire changes 11 on one port (among them `box-shadow: oklch(0.6 0.145 162 / 0.25) 0px 0px 0px 3px`), and the mini map mask reads `oklch(0.92 0.006 268 / 0.65)`. The states took effect in both runs.
- **The same-DOM swap is the stronger half.** It puts the `dev` stylesheet on the page the new one just styled and finds 0 differences in all 14 states; the 66 missing tokens prove the swap happened.
- **Limits.** Most elements have no test id (73 entries are compared on Settings, 82 on a session, pseudo-elements included), and four of the 14 states repeat the elements of another. The figure is honest but it is a sample; the compiled check above is what closes the gap.
- **The pictures match.** Ten of the 14 pairs are identical pixel for pixel. The two session Summary pairs differ only in the clock text of one line ("05:57 PM" against "06:01 PM"). The two mid-drag pairs differ in 20 and 24 scattered pixels by 1 to 5 levels of 255; the swap-free run of the same stylesheet (`cap-probe`, its applied stylesheet is byte-identical to `cap-after`'s) matches `dev` in those two states with 0 differing pixels, so that noise comes from the swap step re-drawing the canvas, not from the stylesheet. Signed as "must match" (§F.6).

### States the dump does not reach

Each is covered by the compiled check; this is why each is safe.

- **Hover and focus.** The only changed rules with a pointer state are the React Flow control button and the port handle; their transitions compute to `0.15s` and `cubic-bezier(0.22, 1, 0.36, 1)` as before (both dumps show it at rest). `hover:` and `focus:` utilities compile as before but for radius and font, which are value-equal.
- **Popovers, dialogs, the inspector drawers, the Board.** They are portals under `<body>`, so they inherit the `:root` tokens; their classes compile to the same values.
- **The terminal.** xterm does not read the `term-*` tokens yet. `XtermLogViewer.tsx` is untouched and still hands xterm its `rgb()` palette and its own font stack; the tokens only exist, pinned to those values by the test.
- **The mini map.** In the dump (mask and 27 nodes, same fills). The session graph, the base canvas and the Knowledge graph read the same root variables.
- **Print.** `styles.css` has no print rule.
- **Reduced motion.** The two guards set `transition-duration: 0.01ms !important` as a longhand, which still beats the shorthands that now carry `var(--duration-fast)` (`styles.css:618-638`).
- **Compact.** `--spacing: var(--spacing-compact)` is `0.2rem`; the reset for canvases and terminals keeps its literal. Settings in Compact is in the dump.
- **WebKit.** Not run. Tauri on macOS draws with WebKit; the argument above does not depend on the engine.

### `@theme reference` against `inline`

Right for the purpose. `reference` stops Tailwind from emitting the variable and makes each utility read `var(--name, <value>)`, so the `:root` value is in force and the fallback is the same value. Probed with 32 class forms against both stylesheets:

- **Colors:** untouched. The 43 `--color-*` mappings stay in `@theme inline`, so `bg-popover/90`, `text-muted-foreground/70`, `border-border/60`, `ring-ring/40` and `from-primary/10` compile to the same text.
- **Shadows:** the same text. `shadow-card` was and is `--tw-shadow: var(--elevation-card)`; `shadow-card/50`, `shadow-primary/30` and `shadow-status-error/40` are the same too. `shadow-primary` (4 uses) is still the size, not the color.
- **Arbitrary values:** `rounded-(--radius-md)`, `rounded-[calc(var(--radius-lg)-2px)]`, `font-(family-name:--font-mono)`, `text-[11px]`, `text-sm/6` compile the same. No component uses an arbitrary value that names a moved token.
- **Changed:** only `rounded-*` (also with `!`), `font-sans`, `font-mono`, `font-heading`, to the `var()` form.
- **Inline styles:** the eight `var(--font-mono)` and `var(--font-sans)` in `FlowCanvas.tsx`, `BaseFlowCanvas.tsx` and `MiniFlowGraphPreview.tsx` resolve as before; both variables existed on the root before and keep their values.

### Terminal colors

Exact. All 40 values (20 per mode) were converted back with the OKLab matrices the test uses and with the CSS Color 4 path through XYZ: 120 of 120 channels equal xterm's palette (the 12 colors of `buildTerminalPalette` and xterm 5.5.0's own defaults for the eight slots it leaves unset), and the two alphas are equal. The nearest channel is 0.39 of a step from a rounding boundary. Chromium 159 agrees on a plain file page in three ways: the computed color, the painted pixel in a screenshot and a canvas read (0 of 120 off each). Its own conversion sits closer to the boundary: 0.17 of a step at worst (`term-ansi-10` light, red 15.67 for 16). The ten avatar values equal `IDENTICON_PALETTE` as text.

### Tests

Meaningful. Sixteen mutations of the stylesheet were run against the four new tests on a scratch copy; ten fail a test, as they should: a `:root` value that leaves its `@theme reference` twin, the reverse, a wrong elevation behind a shadow name, a non-color back in `@theme inline`, a token missing from `.dark`, a color or an easing literal back in a host rule, a terminal color nudged in light (0.002 of lightness) and in dark (0.006), an avatar hue moved by 2. The six that pass are in take 4.

### Short takes, none blocking

1. **`--shadow-*` are not run-time variables, and the comment says they are** (`styles.css:293-295`, `:323-326`; the commit message repeats it). Tailwind reads the raw value for a shadow size, so `shadow-card` reads `--elevation-card` directly, and `reference` no longer emits `--shadow-card` even on request. A pack that writes `--shadow-card`, or a class `shadow-(--shadow-card)`, changes nothing. No use exists today, and CONTRACT-01 (`a8b23839`) already names them `--elevation-*`, so only the comment is wrong. TOKENS-03 owns the file next and can fix the sentence.
2. **Derived tokens are resolved once, on the root.** `--selection` (`:68`), `--scrollbar` (`:69`), `--font-heading`, `--font-display`, `--font-note` (`:18-20`) and Tailwind's `--default-transition-*` (`:331-332`) and `--default-font-family` hold a resolved value that children inherit. Before, `::selection` and the scrollbar rules read `--primary` and `--border-strong` where they were used. Nothing differs today. A scope that sets `--primary` again without `--selection` keeps the outer selection color: that is the locked surface of spec §5.3 step 2 and the preview subtree of PARTS-05. Likewise `--duration-fast` set on a subtree does not reach `transition-colors` there. TOKENS-03's generated rule must repeat the derived declarations in every scope it resets; Tailwind's `--default-*` cannot be scoped that way.
3. **Do not cite `cap-after/term-after.json`.** The driver's canvas reading says 50 of 114 channels are one off, which contradicts "converts back exactly". The same read on a file page gives 0 off, so the capture browser altered it; most likely Brave's canvas fingerprint noise, which applies to the capture's http origin (not confirmed further). Two consequences: a capture driver must compare screenshots, never canvas reads (KIT-01, GRAPH-07); and xterm takes that same canvas path for any color that is not hex or `rgb()` and refuses one with alpha, so `--term-selection` and the rest must reach it as spec §3.5 says, converted by the host.
4. **What the tests do not catch.** (a) `--default-transition-duration` set back to a literal: nothing pins that Tailwind's transitions follow the motion tokens. (b) A hex or `hsl()` literal in a host rule: the scan at `themeTokens.test.ts:188` looks for `oklch(`, `cubic-bezier(` and `rgb(` only, and the gate's grep skips `styles.css`. (c) A token dropped from `@theme reference` only (tried with `--font-display`: its utility disappears). (d) A mini map `--xy-*` variable back to a literal inside `.dark`. (e) A value changed in `:root` and in its twin together: by design, until BASE-01's `--verify-css` pins today's values. No unit test compiles the stylesheet, so a Tailwind upgrade that changed what `reference` emits would show only in pictures; "no upgrade in this epic" covers it. TOKENS-03 owns the test next and can add (a) to (d).
5. **BASE-01's row counts are stale.** It says `:root` and `.dark` hold 63 and 62 custom properties; after this merge they hold 132 and 84. Of the 120 that are not `--xy-*`, the contract names 119 with the same CSS name. The one it does not is `--radius` (`:12`, `0.5rem`, read by nothing), which `--verify-css` will meet.
6. **The token list in the test becomes CSS.** `@source "../../ui/src"` scans test files, so the quoted names in `themeTokens.test.ts` compile to 13 unused classes (`.font-display`, `.text-4xs`, `.ease-emphasized` and so on). Harmless, about 1 KB, and TOKENS-02 makes most of them real.
7. **Literals a later sweep still has to move.** `duration-150`, `-200`, `-300` (9 uses) and `ease-out` (1) in components do not follow the motion tokens; 18 uses of Tailwind's own `shadow-2xs` to `shadow-md` (already in `GAPS.md`); in the stylesheet `font-size: 9px` (`:461`), `0.65s linear` on the running edge (`:540`) and the canvas reset `--spacing: 0.25rem` (`:650`); xterm's font stack and size in `XtermLogViewer.tsx`.
8. **`DESIGN.md` is behind.** §2.2 still says "Radii (`@theme inline`)" and §3 does not list the new tokens. It is the orchestrator's file.
9. **Control heights are fixed lengths** (`:39-41`) while `h-6` to `h-8` shrink under Compact. Already ruled in `GAPS.md` ("control heights follow density"); PARTS-02 must not read the tokens before that ruling is in the stylesheet, or Compact controls stop shrinking.
10. **Another engine may convert a terminal color one step off.** The reference math has a margin of 0.39 of a step, Chromium's own conversion 0.17. Invisible, and it only matters if a later task paints a `term-*` token through CSS next to cells xterm paints from hex.
11. **For the next "must match" task:** pin the page clock (KIT-01's driver does) and take the pictures in a run without the same-DOM swap. Then all 14 pairs are identical and nobody has to explain 20 pixels.
