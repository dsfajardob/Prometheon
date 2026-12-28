# EPC-025 review: PARTS-04

Reviewed 2026-12-27 against the row PARTS-04 of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4, the spec row PARTS-04 and §3.3, §4.3, §5.2 (C3, C4, C8, C10) and §5.5 of `docs/plan/LINE-C-THEMES.md`, `docs/plan/themes/TASK-RULES.md`, the rows "PARTS-01 fix check" and "PARTS-04" of `docs/plan/themes/GAPS.md`, and `definitions/theme-contract.json` at the task tip and on `epic/EPC-025-themes` (`25b767b2`). Diff `98477d08..task/PARTS-04`, one commit, tip `9c479801`. `98477d08` is the merge base and is on the epic. The epic has changed 65 files since, none of them a file of this task, and no other open task branch touches these files.

Nothing was run in the worktree or in the main checkout, nothing there was changed but this file, and no server was started. Every run was on copies of the trees in a scratch folder, with the root tools.

The machine rebooted in the middle of this review. Every run below was made again after it. The one thing that could not be repeated is the look at the author's 28 pictures, which the reboot deleted; they were looked at before it (see "Runs").

| Task | Tip | Verdict |
|---|---|---|
| PARTS-04 | `9c479801` | **PASS**. One finding (1), in a file outside the task's row, for the orchestrator to land with this wave |

Scope and size: 15 files, +888 −159, 299 added lines without the test (cap 650, target about 400). Fourteen are the row's. The fifteenth, `packages/ui/src/theming/Protected.tsx`, holds the three hardenings that the PARTS-01 fix check gave to this task.

The brief asks whether the "Radix props" are untouched. There is no Radix in this repo: the overlays are hand-written (`packages/ui/src/focusTrap.ts`, `overlays/Dialog.tsx`). So the behaviour itself was compared, step by step, between the base and the tip.

## The checks

| # | Asked | Result |
|---|---|---|
| 1 | The parts and states match the contract | Holds, at the tip and against the epic's contract v1.1 |
| 2 | Focus trap, Escape, focus return, scrim click and keys are unchanged | Holds: 98 of 99 recorded steps are the same; the one difference is the intended wrapper of `ErrorState` |
| 3 | `AlertDialogContent`, `ErrorBanner`, `ErrorState` and `FieldErrorText` render guarded, with no wrapper that breaks layout | Holds |
| 4 | A crashed `ErrorBoundary` never blanks the app | Holds, and the test that says so fails when it should |
| 5 | The `Protected.tsx` hardenings are right and PARTS-01's tests still pass | Holds; takes 1 and 2 |
| 6 | `relative isolate` does not change the stacking of nested popovers or tooltips | Holds, measured in a browser |
| 7 | No class or test-id change beyond the parts | Holds: three class changes, each adding `isolate`, two of them `relative` as well |
| 8 | Gap 6, the accessibility audit | Real, but latent and narrower than written: finding 1 |

## What holds

1. **Parts and states.** `part()` is typed from the generated contract, so a wrong name does not compile. Every part, variant, size, tone and state the diff uses has the same entry at the tip (96 parts) and on the epic (107 parts); the only part that differs is `dialog`, which gains the flag `glass` on the epic.
   - Open state, `data-state="open"`: the dialog panel (`overlays/Dialog.tsx:115`, `FolderPickerModal.tsx:404`), the popover and menu surface (`overlays/Popover.tsx:163`) and the drawer (`DrawerShell.tsx:167`, with its variant `inline` or `overlay`). Each is drawn only while open.
   - `scrim` (`Dialog.tsx:100`, `FolderPickerModal.tsx:394`), `tabs` and `tab` (`overlays/Tabs.tsx:107`, `:143`), `tooltip` (`overlays/Tooltip.tsx:82`), `toast` with its tone, an error toast being `danger` (`overlays/Toast.tsx:183`), `menu-item` with the tone `danger` for a destructive item (`overlays/DropdownMenu.tsx:81`, `overlays/Command.tsx:206`), `separator`, `alert` with the tone `danger` on the error banner (`ErrorBanner.tsx:52`), `code` on the crash details (`ErrorBoundary.tsx:127`), and in the folder picker `link`, `field`, `checkbox`, `row` and `pill`.
   - A tab's selection and a disabled item stay on `aria-selected` and `:disabled` (C4). A folder row writes `selected` into `data-state` (`FolderPickerModal.tsx:703`), which is right: the row says it with `aria-pressed`, a form the contract's `selected` does not match.
   - The hand-tagged triggers name the size they are drawn at: `PopoverTrigger` is `md` at 32 px and `sm` at 28 px, the action menu's is `icon-sm`, as `Button.tsx` names the same heights.
2. **Behaviour.** One test file ran the same 10 scenes on the base and on the tip and recorded 99 steps: the page's HTML (without the part attributes and the two new class names), the focused element, the prevented defaults and the callbacks. It covers focus on opening (the `autoFocus` control, the first control, or the scrim when nothing can take focus), Tab and Shift+Tab wrapping, Escape, focus going back to the opener, a scrim click closing a dialog and not an alert dialog, an alert dialog opened inside a dialog, the command dialog, popover and menus (Escape, a press outside, choosing an item, a disabled item), tabs with the arrow keys, tooltip, toasts, both drawers and the folder picker. 98 steps are identical. The other is the `<div class="contents">` around `ErrorState`.
3. **Guarded marks.**
   - `AlertDialogContent`: `Dialog.tsx:158-164` puts the mark on the scrim `div` itself when the role is `alertdialog`, so there is no extra element and the panel is inside it. `overlays/AlertDialog.tsx:20` is the only place that sets that role; the 29 call sites of `AlertDialogContent` all go through it.
   - `ErrorBanner` (`ErrorBanner.tsx:49`) and `FieldErrorText` (`FieldErrorText.tsx:28`): the mark is on their own root element.
   - `ErrorState` (`ErrorBoundary.tsx:31`): `as="div"`, a `display: contents` wrapper, as GAPS ruled. `ErrorState` is drawn only by the fallback of `ErrorBoundary` (`:107`), which stands in four places in `packages/canvas/src`: twice in the flex column `main` (`FlowWorkbench.tsx:1425`, `pages/WorkspacePages.tsx:1168`), in the session view region, a block or a flex column (`session/SessionWorkspace.tsx:1242`), and in a block of the inspector (`LazyInspectorHost.tsx:614`). None spaces its children with `space-y-*` or `divide-y`. In a browser the crash screen has the same box with and without the wrapper in all three kinds of parent.
   - The tests render every return path, including the ones that draw nothing (`partsOverlays.test.tsx:409-518`).
4. **Crashed boundary.** The fallback goes through the `as` form of `<Protected>`, which cannot throw; only the default form throws, for a child that is not a DOM element (`theming/Protected.tsx:80`, `:85-89`). The test at `partsOverlays.test.tsx:462` crashes a child under a boundary with no boundary above it and expects the guarded crash screen. With `ErrorState` changed to the default form, that test and the `ErrorState` test fail, 2 of 18.
5. **Hardenings in `Protected.tsx`.**
   - `:195-212`: an unarmed guard now lets through only a cancelable event of the type `keydown`, `keyup` or `keypress` whose key does not activate. An item `{ key: 'install' }` or a React element with a `key` is dropped. With the base's filter put back, exactly the test at `partsOverlays.test.tsx:521` fails.
   - `:242`: the count is a layout effect, so the old count is cleared and the control disarmed in the commit that draws the new subject. With `useEffect` put back, exactly the test at `:554` fails.
   - `:226`: the example passes a key (`preview.hash`), not a boolean.
   - `theming/theming.test.tsx` is not in the diff. Its 19 tests pass at the tip and under both changes above.
6. **Stacking.** The tip's own stylesheet was built (`.isolate{isolation:isolate}` is in it) and a page drawn with the real classes: a dialog with an open popover and a tooltip that leaves the panel, an alert dialog opened in place inside a dialog panel, the folder picker with a tooltip, two toasts, and a floating `z-40` bar of the page behind. With and without the new classes, in light and dark, every box and every hit test is the same and the pictures of these four scenes are byte-identical.
   - Why: the scrim (`fixed`, `z-50`, a backdrop filter) is already a stacking context and the containing block of fixed descendants, and the panel is its only child. `isolation` creates no containing block, so a tooltip and a nested dialog's scrim are placed and clipped as before. A toast is already a stacking context through `backdrop-blur-md`.
   - `relative` is new on the folder picker's panel and on a toast. Neither has an absolutely positioned descendant; they draw `Button` and `ErrorBanner` only.
   - Only a descendant with a negative `z-index` could paint differently inside an isolated panel. The app's own classes have none. The built stylesheet has two, both third-party, and neither can show a change: `.react-flow__background` stays inside `.react-flow`, which xyflow makes a stacking context with an inline `z-index: 0`, and `.xterm .xterm-helper-textarea` is invisible (no size, no opacity, off screen).
   - What `isolate` buys, seen in a fifth scene of the same probe: a decoration on `::before` at `z-index: -1` paints over the panel's background and under its content. Without it the decoration is hidden behind the panel.
7. **Classes and test ids.** Every string literal of the 13 changed source files was compared, base against tip. Three class strings changed: `isolate` is added to the dialog panel, which was `relative` already (`Dialog.tsx:126`), and `relative isolate` to the folder picker's panel and to a toast (`FolderPickerModal.tsx:409`, `Toast.tsx:186`). No test id, role or ARIA literal changed. Everything else added is a part name, a facet or an import, plus the rename of a local variable `part` to `piece` in the folder picker.

## Finding

**1. The accessibility audit no longer reports a disabled control with no reason when its direct parent is an open overlay.** `packages/canvas/src/accessibilityAudit.ts:92`. Not blocking; outside the task's row.

- **The rule.** `hasDisabledReason` accepts a `title` or an `aria-describedby` on the control or on its parent, and also any `data-state` on the parent. That last clause is from ACCESS-03 (`f7c12721`). Nothing in the app names a reason that way: the tooltip writes no `data-state`, and the hand-written ones at the base are run states (`ReplayView`, `NestedFlowSteps`, `PlanView`, `TestResultsPanel`). So the clause was already wrong. Before this task no part wrote a state, so it rarely met a control.
- **What this task changes.** The dialog panel (`Dialog.tsx:115`) and the popover and menu surface (`Popover.tsx:163`) now carry `data-state="open"` and hold controls as direct children. The drawer carries it too (`DrawerShell.tsx:167`), but its body is one element further in.
- **Failure scenario.** A menu gets an item that is disabled while offline, with no title: `<DropdownMenuContent><DropdownMenuItem disabled>Export</DropdownMenuItem></DropdownMenuContent>`. At the base the audit says "disabled control gives no reason". At the tip it says nothing. Measured with seven such controls: the base reports 7, the tip 4. The three it misses are the item directly in `DropdownMenuContent`, a button directly in `PopoverContent` and a button directly in `DialogContent`. It still reports an item in `ActionMenu` (a `role="menu"` element sits between), a button in `DialogFooter`, a button in a drawer's body and a plain button.
- **Narrower than gap 6 says.** It is the direct parent, not any ancestor.
- **Why it does not block.** The finding is of the severity `minor`. The only test that reads the audit asserts `seriousFindings` (`packages/canvas/src/accessibility.test.tsx:69`, `:87`, `:115`), and none of its 22 screens has an open overlay: on the base and on the tip they give 0 serious and the same 10 minor findings, with no `data-state` element on any of them. Nothing passes today that failed before.
- **Minimal fix.** Delete `|| parent.hasAttribute('data-state')` from line 92. Tried on a copy of the tip: all seven controls are reported again and `accessibility.test.tsx` still passes, 6 tests.
- **When.** Before PARTS-02 and PARTS-03 merge. Each stateful part widens the hole: the folder rows already write `selected` and `current` (`FolderPickerModal.tsx:558`, `:703`).

## Short takes, none blocking

1. **Half of the new key filter has no test.** `Protected.tsx:205-207`: with the three lines that check the event's type removed and `isCancelable` kept, all 37 tests of `partsOverlays.test.tsx` and `theming.test.tsx` still pass. The test at `partsOverlays.test.tsx:521` only sends objects with no `preventDefault`. One more case would pin it: a cancelable event that is not a key event and carries a string `key`.
2. **The count now starts at the commit, not after the paint.** With a layout effect the 800 ms begin up to one frame before the control is visible. That is the right trade for closing the gap between commit and passive cleanup, and the margin over a double click stays large.
3. **An open action menu's trigger has no state a theme can match.** `DropdownMenu.tsx:125` is a `button` and says it is open with `aria-expanded`. The contract gives `button` no `open` state, so the host's accent fill is all a theme gets. One for CONTRACT-04.
4. **`CommandShortcut` could be the part `kbd`,** which the contract has. The author's gap already covers `command` and `command-input`.
5. **The folder picker's "open" button has no size** (`FolderPickerModal.tsx:763`, 24 px): the contract has no icon size that small. Leaving it out is right; naming a wrong size would not be.

## For the orchestrator

1. **Finding 1** is a one-line change in `packages/canvas/src/accessibilityAudit.ts`, a file of no open themes task.
2. **C8 has no single owner.** This task isolates the dialog, the folder picker and the toast in their host classes. The popover and menu are stacking contexts through `absolute z-40`. The other decorable parts it tags (`drawer`, `alert`, `separator`, `row`, hand-tagged `button`) are not isolated, and no other branch (PARTS-02, PARTS-03, APPEARANCE-04, the epic) uses `isolate`. No lint rule of §5.5 checks C8. Decide whether host classes or one rule of the built-in stylesheet owns it.
3. **Do not isolate the docked drawer as it is.** The author left it off, rightly. A drawer can open a dialog in place inside itself (`packages/canvas/src/flows/InPlaceSubFlowEditDrawer.tsx:180`). Measured: with `isolate` on the drawer, a `z-10` element of the page paints over the scrim of that dialog and takes its clicks.
4. **Lint T6.** The contract still lists `packages/ui/src/ShadcnOverlays.tsx` for the surface `destructive-confirmation`; the mark is now in `overlays/Dialog.tsx`. This is already in GAPS for CONTRACT-04 and nothing new.
5. **The epic is red on its own, not through this task.** With this task's 15 files laid over `25b767b2`: one `tsc` error, `packages/ui/src/theming/Icon.tsx(143,7)`, missing `monitor`, `moon` and `sun`, and one failing test, the `<Icon>` test of `theming.test.tsx`. The epic tree alone gives the same two, and the epic gate log shows them. This task's files compile against contract v1.1, and its 18 tests pass there.

## Runs

All after the reboot, on scratch copies of the base, the tip and the epic, with the root `tsc`, `oxlint`, `vitest` and `vite`.

- Tip: `tsc --build --checkers 4` exit 0; `oxlint --type-aware --deny-warnings packages/ui` exit 0. A planted type error and a planted lint error each made their run fail, so both are live.
- `vitest run packages/ui`: tip 15 files and 143 tests pass; base 14 files and 125 tests pass. The 18 new tests are the task's.
- Four changes to the tip's source, each undone and the file compared afterwards: `useEffect` for the count (1 test fails), the base's key filter (1 fails), only the event-type lines removed (none fails, take 1), `ErrorState` in the default form (2 fail).
- The behaviour probe: 11 tests pass on each tree; 99 steps, 1 difference.
- The audit probe on base and tip, then on the tip with line 92 fixed; the 22 screens of `accessibility.test.tsx` counted on base and tip.
- `vite build` of the tip's page for its stylesheet; headless Brave over a pipe, no port, on two static probe pages. Stacking: 45 measurements with and 45 without the new classes, of which 41 are equal and 4 are the `position` and `isolation` values themselves; 20 pictures (five scenes, with and without, light and dark). Drawer: 3 measurements with and without `isolate`.
- The task's files over the epic tree: `tsc` (the one error above), `oxlint packages/ui` (exit 0), `vitest run` of `packages/ui` and the accessibility test (148 of 149 pass).
- The author's evidence, looked at before the reboot: 28 pictures before and 28 after, 14 scenes in light and dark. All 28 pairs were byte-identical, and the console log showed they came from different source (the `ErrorBoundary` line number differs). Nothing was clipped or overlapping. They show no popover, tooltip or dialog nested in a dialog panel; the browser probe above covers that. The author's gate log read: tsc ok, oxlint ok, 1696 tests passed, token grep ok.

## Not checked

- The full gate, which is the orchestrator's. Only `packages/ui` and the accessibility test of `packages/canvas` were run here.
- The real app in a browser. The stacking probe is a static page with the app's classes and built stylesheet, not the running app.
- A theme's compiled rules on these parts: there is no engine on this branch to compile one.
