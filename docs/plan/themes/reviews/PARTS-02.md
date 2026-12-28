# EPC-025 review: PARTS-02

Reviewed 2026-12-27 against the row PARTS-02 of `docs/plan/LINE-C-THEMES.md` (line 1079) and of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4 ("Spec PARTS-02"), `docs/plan/themes/TASK-RULES.md`, the GAPS rows "TOKENS-01" (control heights follow density) and "PARTS-02", and `definitions/theme-contract.json` at the task tip and on `epic/EPC-025-themes` (`0b01e9b0`, contract v1.1, PARTS-04 merged). Diff `98477d08..task/PARTS-02`, one commit, tip `b56475b8`. `98477d08` is the merge base and is on the epic.

Nothing was run in the worktree or in the main checkout, nothing there was changed but this file, and no server was started. Every run was on a `--shared` clone in the scratch folder `rev-PARTS-02/r2/`, with the root tools. The browser runs used headless Brave over a debugging pipe, on static pages that load the stylesheet built with the repo's own Tailwind 4.3.5 from each tree.

| Task | Tip | Verdict |
|---|---|---|
| PARTS-02 | `b56475b8` | **BLOCK**. One fix that changes code (1) and one comment fix (2), both in `classNames.ts` and the test. Finding 3 is for the orchestrator: the author's gap 1 needs more than the one-line follow-up the plan expects |

Scope and size: 7 files, all of them in the row, +352 −18. Without the test, 113 lines are added (the cap is 650).

## The checks

| # | Asked | Result |
|---|---|---|
| 1 | Every facet matches the contract | Holds, at the tip and against the epic's contract v1.1 |
| 2 | Heights are exactly today's at Comfortable and Compact, including callers' `h-*` overrides and the sort order | Holds at a 16 px root font size, for every caller in the code today. Fails at any other root size: finding 1. The comment about sort order is wrong for larger overrides: finding 2 |
| 3 | No class or test-id change beyond the parts and heights | Holds |
| 4 | Field's invalid and disabled context | Holds |
| 5 | A merge onto the epic tip is clean; tsc and the UI tests pass | Holds. The only errors are already on the epic and are fixed by `task/EPICFIX-01` |
| 6 | Gap 1: is a one-line follow-up after TOKENS-03 enough? | No, not as worded: finding 3 |

## What holds

1. **Facets.** `part()` is typed from the generated contract, so a wrong name does not compile. The entries for `button`, `badge`, `field`, `field-label`, `toggle-group`, `toggle-item`, `chip` and `alert` are the same at the tip and on the epic.
   - `Button` (`Button.tsx:115`): `default` is written as `primary` and `destructive` as `danger`, which match their classes. All five sizes are contract sizes. Pressed, busy and disabled stay as `aria-pressed`, `aria-busy` and `:disabled`, the forms the contract's state rules match.
   - `Badge` (`Badge.tsx:60-73`): it carries a tone or a variant, never both, as its classes do. `destructive` becomes the tone `danger`.
   - `field` goes on the box itself, never on a wrapper. `Input` and `Select` are `md` (`ShadcnInputs.tsx:68`, `:201`), and so is the `NativeSelect` box (`NativeSelect.tsx:100`). `Textarea` and the prompt box have no size (`ShadcnInputs.tsx:144`, `PromptTextarea.tsx:225`). Invalid stays as `aria-invalid`, which all four set.
   - `toggle-group` and `toggle-item` take the size the group gives (`:290`, `:339`), and pressed stays as `aria-pressed`. The prompt's insert buttons are `chip` with the tone `neutral`; its length warning is `alert` with the tone `warning` (`PromptTextarea.tsx:256`, `:279`).
2. **Heights at a 16 px root font size**, measured in a browser on the base and on the merge with the same markup:
   - Comfortable: 32, 28 and 24 px.
   - Compact: 25.594, 22.391 and 19.188 px, which is Chrome's 1/64 px rounding of 25.6, 22.4 and 19.2.
   - Inside a canvas inside a Compact page: 32, 28 and 24 px.
   - The icon sizes are 32 and 28 px everywhere, and 25.594 and 22.391 px at Compact.
   - The base and the merge give the same numbers, and so do the author's probes in the real pages.
3. **Callers' overrides today.** An AST scan of `packages/` and `plugins/` found 60 direct height or size classes on the primitives, plus 86 uses of `FIELD_CLASS` and of the two constants built from it. Every one is at or below the primitive's own step (`h-5` to `h-8`, `size-6`), or it is `h-auto`. Measured:
   - `md` with `h-6` or `h-7`, `sm` with `h-6`, and `icon-sm` with `size-6` stay at the primitive's height, as before.
   - `h-auto` still wins, as before.
   - Three class names hold an expression (`FlowDefaultPinsDialog.tsx:47`, `BoardView.tsx:681`, `CardDiffViewer.tsx:666`). None of them adds a height.
4. **Sort order** in the built stylesheet: the new classes sit after `h-72` and after every `h-[…]` value in use, `h-[clamp(…)]` included, and before `h-auto`, `h-full`, `h-px` and `h-screen`. That position keeps every override in use today as it was. It is not where `h-8` stood: see finding 2.
5. **Badges.** `rounded-pill` compiles to `border-radius: var(--radius-pill, 4px)`, the same 4 px as `rounded-sm`. It sorts between `rounded-md` and `rounded-sm`, and no class in use falls between those two. No caller passes a `rounded-*` class to `Badge`.
6. **Classes and test ids.** Every string literal of the six changed source files was compared, base against tip.
   - What changed: `h-6`, `h-7`, `h-8`, `size-7` and `size-8` became the new classes, and `rounded-sm` became `rounded-pill` in `Badge`.
   - The five long class strings are otherwise identical, word for word.
   - No test id, role or ARIA literal changed. Everything else added is a part name, a facet or an import.
7. **Field context** (`ShadcnInputs.tsx:384`, `:414`, `:427-430`).
   - `Field` gives `{ invalid, disabled }` to its labels. `FieldLabel` writes them into `data-state`. Outside a `Field` it writes no state, and inside nested Fields the inner one wins.
   - `NativeSelect` and `PromptTextarea` draw their own labels with their own `disabled` and error state (`NativeSelect.tsx:83`, `PromptTextarea.tsx:202`).
   - `data-state` lands only on labels. `FieldLabel` wraps its children in a `span` and the other two labels hold text only, so no label is the direct parent of a control. This task therefore does not widen PARTS-04's finding 1 in `accessibilityAudit.ts`.
8. **Merge.** `task/PARTS-02` merges into `0b01e9b0` with no conflict.
   - tsc on the merge gives exactly the epic's one error (`theming/Icon.tsx:143`: `monitor`, `moon`, `sun`), and the UI tests give the epic's one failure (the `<Icon>` test).
   - With `task/EPICFIX-01` merged as well: tsc exits 0. The UI tests pass: 16 files, 151 tests, which is the epic's 143 plus the 8 new ones. All 2,828 vitest tests pass.
   - `oxlint --type-aware --deny-warnings` reports one error, the same with and without this task (`scripts/orchestration/theme-screens.driver.mjs:261`).
9. **The author's evidence.** I looked at the pictures and read `compare.mjs` and the driver.
   - The dump records the box, `height` and the corner radii of every element. The result is 0 differences in 57,462 elements, over 96 pictures of 62 screens.
   - The picture differences are noise:
     - The "Runs & other" size on Settings › Data reads 65 B before and 66 B after.
     - The corners of the brand mark (x 12 to 33, y 12 to 15) are antialiased differently. The noise run shows the same pixels.
     - The rest are deltas of 1 or 2 levels.
   - Every capture was taken at a 16 px root font size, so none of them can see finding 1.

## Findings

**1. The heights no longer follow the root font size.** `packages/ui/src/classNames.ts:36-38`, `:43-44` (and the comment at `:27-28`). **Blocking.**

- **Cause.** Each class computes `token + (var(--spacing) − 0.25rem) × k`. The token is in px (`--control-height-md: 32px`), but the subtracted base is in rem. The result equals the old `k × var(--spacing)` only when 1 rem is 16 px.
- **Failure scenario.** The web build in Chrome, with the browser's font size set to "Large" (a 20 px default). Text (`text-xs` is 0.75 rem, 15 px) and paddings (`px-3`, 15 px) still grow; the controls no longer do. Measured with the merged stylesheet:

  | Root, density | Base (md / sm / xs) | Tip (md / sm / xs) |
  |---|---|---|
  | 20 px, Comfortable | 40 / 35 / 30 | 32 / 28 / 24 |
  | 20 px, Compact | 32 / 28 / 24 | 24 / 21 / 18 |
  | 14 px, Comfortable | 28 / 24.5 / 21 | 32 / 28 / 24 |

  At 20 px and Compact, an `xs` button or toggle draws an 18 px box around a 20 px line of text. Desktop web browsers are a target platform (AGENTS.md §1), and the row allows no visual change.
- **Fix (in the task's own file).** Write `4px` where the five classes say `0.25rem`. The height becomes `token + (spacing − 4px) × k`, which is exactly `k × spacing` for today's tokens at any root size and either density.
  - Measured with that change: identical to the base at 16, 20 and 14 px roots, in both densities and inside the canvas.
  - The one exception is `xs` at Compact under a 14 px root: 16.8 px becomes 18 px, the contract's `min_scaled_px` floor.
  - At 16 px nothing moves, so the author's captures stay valid.
  - The test's own arithmetic already uses `(spacing - 4)` in px (`partsControls.test.tsx:208`). Only its pattern at `:202` and the comment change.

**2. The comment on sort order says the opposite of what happens for larger overrides.** `classNames.ts:32-33` and `partsControls.test.tsx:201`. Not blocking alone; fix it in the same round.

- **What happens.** `h-8` used to sort between `h-7` and `h-9`. The new class sorts after `h-72` and after every `h-[…]`. So a caller's override larger than the primitive's step used to win, and now loses. Measured, base then tip:
  - `md` with `h-9`: 36 then 32 px. With `h-10`: 40 then 32. With `h-[36px]`: 36 then 32.
  - `sm` with `h-8`: 32 then 28. `xs` with `h-7`: 28 then 24.
  - `icon-sm` with `size-8`: 32 then 28. `icon` with `size-10`: 40 then 32.
- **Today.** No caller does this (check 3), so nothing changes today. There is no class that could keep the old numeric interleaving, so the behaviour itself is acceptable.
- **Failure scenario.** A later SWEEP or ALTS task writes `<Input className="h-9 …">` for a taller search box, or `<Button size="sm" className="h-8">`. It is drawn at 32 or 28 px with no warning, and the comment says it would work.
- **Fix.** Say what is true: "a caller's `h-<number>` or `h-[length]` never wins over it; `h-auto`, `h-full` and `h-fit` still do; pass a size instead".

**3. Gap 1 (Compact subtracts instead of multiplying): deferring it is fine, but a one-line follow-up after TOKENS-03 is not enough.** For the orchestrator, not for the author.

- **Why deferring is fine.** Until PARTS-05 can put a pack's stylesheet on the page, only the built-in values apply. With those, the current formula is exact (and with finding 1 fixed, exact at every root size).
- **Why one line is not enough.**
  1. **Comfortable is wrong as well, not only Compact.** `density.comfortable` is `--spacing` itself (contract, 0.2 to 0.3 rem). So the formula adds `k × (spacing − 4px)` at Comfortable too. Measured with packs simulated on the page:
     - With `density.comfortable` at 0.3 rem, `md`, `sm` and `xs` draw at 38.4, 33.6 and 28.8 px instead of the tokens' 32, 28 and 24.
     - At 0.2 rem they draw at 25.6, 22.4 and 19.2 px.
     - A 44 px token at 0.3 rem draws 50.4 px, over the contract's maximum of 44.
     - The contract says the tokens are the heights at Comfortable, and that Compact multiplies them by `density.compact / density.comfortable`.
  2. **CSS cannot compute that ratio here.** Dividing one length by another needs typed arithmetic, which cannot be assumed in every engine the app ships on (WebKit on macOS, WebKitGTK on Linux). The compiler knows both numbers, so it has to write the ratio as a plain number, for example `--control-scale: 0.8` on the Compact page rule and `1` in the in-canvas reset. That is work for the compiler (ENGINE-03, whose acceptance does not name it) and for the generated stylesheet (TOKENS-03).
  3. **The new class must keep the `h-[max(` form,** for example `h-[max(18px,calc(var(--control-height-md)*var(--control-scale,1)))]`. Built and measured, it sorts next to today's class. Switching to `h-(--control-height-md)` would sort it before every `h-<number>`, and 17 call sites in the code today would change height:
     - `Input` with `h-6` goes from 32 to 24 px: `flows/StepInspectorDrawer.tsx:373`, `:1303`, `flows/TalkLineSettingsPopover.tsx:122`, `workspace/ProjectEnvironmentPanel.tsx:108`.
     - `Input` with `h-7` goes from 32 to 28 px: `session/SessionPauseBanner.tsx:114`, `settings/PlansPricesSection.tsx:235`.
     - `Button size="sm"` with `h-6` goes from 28 to 24 px: `session/SessionWorkspace.tsx:1143`, `:1165`, `:1186`, `workspace/ProjectAgentsOverridesView.tsx:427`, `nodes/src/AgentCard.tsx:1178`.
     - `FIELD_CLASS` with `h-7` goes from 32 to 28 px: `session/BoardView.tsx:1015`, `session/PreviewControlsPanel.tsx:193`, `workspace/ProjectEnvironmentPanel.tsx:301`, `inspectors/src/NodeInspectorDrawer.tsx:810`.
     - `icon-sm` with `size-6` goes from 28 to 24 px: `versions/UndoBanner.tsx:22`, `ui/src/overlays/Toast.tsx:219`.
  4. **The canvas.** The contract gives `control` the value `canvas: host`, but a pack's token reaches the controls on the flow canvas today: with `md` at 40 px, the canvas buttons measure 40. The in-canvas reset (`styles.css:649`) has to reset `--control-height-*` to the host's values as well.
  5. **The root font size (finding 1).** Today heights follow it. If they should keep doing so under packs, the compiler writes the px tokens as rem (px ÷ 16). Otherwise the contract should say that control heights do not follow it.
- **Recommendation.**
  - Write these five points into the GAPS row.
  - Give TOKENS-03 `packages/ui/src/classNames.ts` and `partsControls.test.tsx`, and give the ENGINE-03 brief the scale and the canvas reset.
  - Land the follow-up before PARTS-05 merges.
  - Test it with a pack whose density is 0.3 / 0.2 rem and whose `md` is 40 px. Expect 40 px at Comfortable, 26.67 px at Compact and 32 px on the canvas.

## Short takes, none blocking

1. The test covers `<Field invalid>` only. One more case with `<Field disabled>` would pin the other half of the context (`ShadcnInputs.tsx:414`).
2. The context value is a new object on every render of `Field` (`:414`). This is harmless: the labels inside re-render with `Field` anyway.
3. The prompt's insert chips keep `rounded-sm` (`PromptTextarea.tsx:263`), although `styles.css:37` says `radius-pill` is for "badges and chips". The row names badges only. The chips belong to PARTS-03, or to a theme's `chip` rule.
4. PARTS-07's rule T1 ("an arbitrary value for a themable property") must accept an arbitrary value that reads a contract variable. Otherwise the five classes would count against it if the scanner ever reads constants.

## For the orchestrator

1. **Author fix round:** finding 1 (`0.25rem` becomes `4px` in five classes, plus the test pattern and the comment) and finding 2 (comment only). Re-check with a probe at a 20 px root.
2. **Finding 3:** amend the GAPS row "PARTS-02", the TOKENS-03 row (files) and the ENGINE-03 brief before those tasks start.
3. **Errors already on the epic:** tsc and `theming.test.tsx` until `task/EPICFIX-01` merges, and the oxlint error in `theme-screens.driver.mjs:261`, which remains even with EPICFIX-01.

## Runs

- Scratch merge: a `--shared` clone; `epic/EPC-025-themes` (`0b01e9b0`) with `task/PARTS-02` merged, and a second tree with `task/EPICFIX-01` merged on top. Dependencies were linked as `wt-new.sh` does, plus `lucide-react`.
  - tsc: merge exit 2, the same single error as on the epic. Merge plus EPICFIX-01: exit 0.
  - UI vitest: merge, 1 failure (the epic's). Merge plus EPICFIX-01: 151 of 151.
  - Full vitest: 2,828 of 2,828. oxlint: one error, the same as the epic plus EPICFIX-01.
- Stylesheets: built from the base (`98477d08`) and from the merge with the repo's Tailwind. The rule order of every `h-*` and `size-*` was compared, and `rounded-pill` was checked.
- Browser: headless Brave, the same markup on the base and the merged stylesheet.
  - Densities: Comfortable, Compact, and a canvas inside a Compact page.
  - Overrides: 12 of them.
  - Root font sizes: 16, 20 and 14 px.
  - Simulated packs: `--spacing` at 0.3 and 0.2 rem; `md` at 40 and `xs` at 20 px.
  - The 4 px variant of the classes.
- Scans: an AST scan of the primitives' `className` and of `FIELD_CLASS` across `packages/` and `plugins/`, and a comparison of string literals, base against tip.

## Fix check (tip `4035561a`)

| Task | Tip | Verdict |
|---|---|---|
| PARTS-02 | `4035561a` | **PASS**. Findings 1 and 2 are closed. The 18 px floor difference is accepted (below). Finding 3 stands for the orchestrator |

**What changed.** `b56475b8..4035561a` touches two files, `classNames.ts` and `partsControls.test.tsx`, +30 −22.
- The string literals of the six source files were compared again. Only the five class strings changed, `0.25rem` to `4px`. Every other change is a comment or the test.

**Finding 1, closed.** Measured in headless Brave with the stylesheet built from the merge, base against fix, the same markup. Roots of 9, 12, 14, 16, 20 and 24 px; both densities; in the page and in a canvas inside it.
- At 16, 20 and 24 px, every size is identical to the base: `md`, `sm`, `xs`, `icon` and `icon-sm`. So is every override in use today: `h-6`, `h-7`, `size-6` and `h-auto`.
- At 14 px it is identical except `xs` at Compact, 16.797 → 18 px.
- The author's live probe (`PARTS-02/probe/roots.json`: 6 screens, roots of 14, 16 and 20 px, both densities) shows the same. Its only mismatches are eight `xs` buttons at 14 px Compact, 18 px against 16.797.

**Finding 2, closed.** The comment (`classNames.ts:35-38`) now says what happens.
- Measured at 16 px: a larger override loses. `md` with `h-9` or `h-[36px]` draws 32 px, `sm` with `h-8` draws 28 and `icon` with `size-10` draws 32. `h-auto` still wins.
- The test's comment points to that rule.

**Test.** It checks roots of 14, 16 and 20 px in both densities against `max(18, k × spacing)`. It passes.

**Merge onto the current epic tip** `e871684e` (APPEARANCE-04 and EPICFIX-01 now merged): no conflict.
- tsc exits 0. UI vitest: 151 of 151. Full vitest: 2,874 of 2,874. `oxlint --type-aware --deny-warnings` exits 0.
- The caller scan on this tip finds the same 60 overrides and 86 `FIELD_CLASS` uses (one line number moved).

**The floor: accepted; it does not have to match today exactly.**
1. **The contract requires it.** `control.min_scaled_px` is 18: "never goes under". Packs need it: a pack with a 20 px `xs` would draw 16 px at Compact without it. Dropping it to keep the old 16.8 px would leave the floor enforced nowhere.
2. **It never shows by default.** It appears only when the browser's default font is set below 16 px. It never shows in the desktop app or at a browser's default settings.
3. **Nothing gets worse.** Controls only grow, nothing clips, and click targets get larger.

It reaches further than the comment says (`classNames.ts:32-33`: "only at Compact under a root of 15px or less, where xs stops at 18px"). Measured:
- At a 12 px root (Chrome's "Small" preset) and Compact: `sm` goes 16.8 → 18 and `xs` 14.4 → 18; `md` stays at 19.2.
- At 9 px ("Very small"): all three draw 18 px in both densities and in the canvas. The base gave 13.5 to 18 at Comfortable and 10.8 to 14.4 at Compact.
- The same three reasons hold there.

Comment nit, not blocking: correct it when TOKENS-03 rewrites this formula (finding 3). For example: "wherever 6, 7 or 8 spacing units fall under 18px: below a 15px root at Compact, below 12px at Comfortable".

**For the orchestrator.** Record the floor difference as accepted in the GAPS row "PARTS-02". Finding 3 (the gap 1 follow-up: scale written by the compiler, the `h-[max(` form kept, canvas reset, row owners, before PARTS-05) is unchanged.
