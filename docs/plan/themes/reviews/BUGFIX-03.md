# EPC-025 review: BUGFIX-03

Reviewed 2026-12-28 against the GAPS rows "APPEARANCE-04" (item 1) and "APPEARANCE-04 review", the APPEARANCE-04 review (`reviews/APPEARANCE-04.md`: findings 1 and 2, short take 2), `docs/plan/themes/TASK-RULES.md`, and §4.3 of `docs/plan/LINE-C-THEMES.md`. Diff `e871684e..f7b4966e`, two commits.

Nothing ran in the worktree or in the main checkout, and no server was started. Every run was on a scratch clone (`scratchpad/rev-BUGFIX-03/`): the task merged onto the epic tip `c5bc35fb`, the task tip alone, and the base `e871684e`.

| Task | Tip | Verdict |
|---|---|---|
| BUGFIX-03 | `f7b4966e` | **PASS**. The fix is right and narrow, and the new tests fail on the mutations they target. Two small findings (1, 2): two lines of the fix are still unpinned by any test. They can land as a fixup with the merge, or with the next task that edits these files |

Scope and size: 4 files, +105 −9; 33 lines without the tests. All four are the files the brief names.

## The checks

| # | Asked | Result |
|---|---|---|
| 1 | Production behaviour unchanged, and the focus still returns on close | Holds. First open and close behave exactly as on the base. One rare path differs, for the better: a surface shown again after a Suspense re-suspend (short take 1). The new install-dialog effect is the intended change |
| 2 | The ref can't restore focus into a stale or closed panel, or steal it after a real unmount | Holds, by construction and by probe. One of its guards is not pinned by any test (finding 1) |
| 3 | The tests fail on the mutations | Holds for all four targets. Two clauses of the fix are untested (findings 1, 2) |
| 4 | A scratch merge onto `c5bc35fb` is clean, and tsc plus the ui and canvas tests pass | Holds. Clean merge, `tsc` exits 0, and all 183 ui and canvas test files pass (1,531 tests) |

## What holds

1. **The StrictMode fix** (`packages/ui/src/focusTrap.ts:49-65`).
   - The cleanup now records the control it takes the focus from, only when that control was inside the panel (`:63`), and then focuses the opener as before (`:64`).
   - The next setup reads the ref and clears it (`:52-53`). It focuses that control only if all of these hold (`:55`): the focus is outside the panel, the focus is still on the opener, and the panel still contains the control. Otherwise it falls back to `initial(panel)` as before.
   - With an empty ref (every first mount, and every mount in production), the setup is the same as on the base. The return-on-close logic (`:59-62`) is unchanged; it only fills the ref.
2. **Why it is safe.**
   - The ref belongs to one instance. After a real unmount no setup can run, so it cannot steal anything.
   - It holds at most the value of the last cleanup, and the next setup clears it.
   - It is only used while the focus still sits where the cleanup itself put it (the opener), and only on a control that is still inside the panel the setup reads at that moment.
   - A closed surface unmounts (`Dialog` returns `null`, and the drawers are rendered conditionally). The hook's dependencies are stable for its three callers (`Dialog.tsx:91`, `DrawerShell.tsx:84`, `LazyInspectorHost.tsx:232`), so no other cleanup/setup pair happens while a surface is mounted. The app uses no React `<Activity>`: the `Activity` in `WorkspacePages.tsx:868` is the lucide icon.
3. **Probes** (base `e871684e`, then tip):
   - `DialogContent` with an `<input>` and then an `autoFocus` button, under StrictMode: the input on the base, the button on the tip. Without StrictMode: the button on both.
   - The same under StrictMode, closed with Escape and opened again: the focus returns to the opener on both, and lands on the button again on the tip.
   - Through `PluginsSectionView` under StrictMode: the install dialog opens on `plugin-install-cancel` (it opened on the location field before), the update dialog on `plugin-update-cancel`, and Cancel gives the focus back to "Install a plugin".
   - A surface under a Suspense boundary that suspends again and is then shown: identical on base and tip when the focus is left alone (React restores it) and when the user moves it elsewhere while it is hidden (no steal; a docked drawer leaves it there).
4. **The tests, against mutations** (on the merge):
   - `focusTrap.ts` as on the base: all five StrictMode cases fail (Dialog, AlertDialog, CommandDialog, the overlay drawer and the docked drawer; `accessibilityPrimitives.test.tsx:88`).
   - `useArmedConfirm(true)` for Install: `protectedSurfaces.test.tsx:307` fails.
   - A boolean update key: `:328` fails.
   - The install dialog without the new effect, or without its Install clause: `:274` fails.
   - Each StrictMode case also checks the return to the opener on close.
5. **Short take 2** (`PluginInstallDialog.tsx:57-67`).
   - When a look ends, a focus left on `<body>`, on nothing, or on Install (the reused "Look at it" node) goes to Cancel. A focus the user put elsewhere, such as typing in the location field (which ends the look through `forget()`), stays where it is.
   - At mount, `autoFocus` has already put the focus on Cancel before this effect runs, so it does nothing. Under StrictMode, the effect's second run sees the focus on the opener and leaves it to `useFocusReturn`.
6. **Runs.**
   - `tsc --build --checkers 4` on the merge: exit 0.
   - `vitest run packages/ui packages/canvas` on the merge: 183 files and 1,531 tests pass.
   - `oxlint --type-aware` on the four files: exit 0.
   - The author's fast gate: green twice.

## Findings (small, not blocking)

1. **No test pins the guard "the focus is still on the opener"** (`focusTrap.ts:55`).
   - Mutation: drop `document.activeElement === opener &&`. Every test in the two touched test files still passes.
   - Failure scenario (probed): a docked drawer under a Suspense boundary that suspends again. While the drawer is hidden, the user moves the focus to another control. When the drawer shows again, the mutated hook pulls the focus back into it (`mid`); as committed, it stays on the control the user chose (`elsewhere`), as on the base.
   - Dropping `panel.contains(back)` or the clearing at `:53` changes no test and no probe either. Both are cheap safety, but neither is pinned.
   - Fix: one test in `accessibilityPrimitives.test.tsx` with a re-suspending `Suspense` around the docked drawer. Move the focus out while it is hidden, and expect the focus to stay out after release.
2. **The test for short take 2 covers only jsdom's path** (`protectedSurfaces.test.tsx:274`).
   - jsdom keeps the focus on a button that becomes disabled, so the test passes through the Install clause.
   - Chromium drops that focus to `<body>`, which is where the author's capture log found it, and that case goes through the body clause (`PluginInstallDialog.tsx:64`). Removing that clause fails no test.
   - Fix: in the test, blur the button after the click (`look.blur()`), as the browser does, and expect Cancel.

## Short takes

1. **One production path changes, for the better.** A surface that is hidden by a Suspense re-suspend and shown again, while the focus still sits on its opener, now gets back the control the user was on (probed: `mid`). Before, a covering surface went to its first control and a docked drawer left the focus on the opener. This can only happen when a `Suspense` above an open surface suspends again. I did not hunt for such a case in the app; the boundaries I looked at sit inside the surfaces or around whole views.
2. **A drawer and a dialog that mount in the same commit under StrictMode** still open on the dialog's first control, not on its `autoFocus` one. This is the same on base and tip and happens in dev only. The outer drawer's cleanup runs first and takes the focus out of both, so the inner dialog's cleanup has nothing to record. Not worth more code unless such a screen exists.
3. **The new effect finds Cancel and Install through their `data-testid`s** (`PluginInstallDialog.tsx:64-65`). It works, and TASK-RULES keeps those ids stable, but a ref on Cancel would not tie production code to test ids. This is a nit.
4. **Not verified in a real browser.** No capture was asked for or made. The Chromium path is covered by reading the code and by finding 2's proposed test, not by a picture.

## For the orchestrator

- **Merge:** clean onto `c5bc35fb`; nothing to add by hand.
- **Fixup (optional before merge):** findings 1 and 2 are one test each, in `accessibilityPrimitives.test.tsx` and `protectedSurfaces.test.tsx`.
- **GAPS:** item 1 of the APPEARANCE-04 row, the "APPEARANCE-04 review" row and short take 2 are closed by this task.
