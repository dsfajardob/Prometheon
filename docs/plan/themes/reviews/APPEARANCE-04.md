# EPC-025 review: APPEARANCE-04

Reviewed 2026-12-27 against the row APPEARANCE-04 of `docs/plan/LINE-C-THEMES.md` §10.4 (the build plan's row points to it), §4.3 and D-099 of the same file, `docs/plan/themes/TASK-RULES.md`, the rows "PARTS-01 review", "PARTS-01 fix check" and "APPEARANCE-04" of `docs/plan/themes/GAPS.md`, and the `protected` and `guarded` blocks of `definitions/theme-contract.json` at the tip and on `epic/EPC-025-themes` (`0b01e9b0`, contract v1.1 with PARTS-04). Diff `98477d08..651e5a43`, one commit.

Nothing ran in the worktree or in the main checkout, and no server was started. Every run was on a scratch clone (`scratchpad/rev-APPEARANCE-04/r2/`): the task merged onto the epic, the task tip alone, the base `98477d08`, and the epic alone.

| Task | Tip | Verdict |
|---|---|---|
| APPEARANCE-04 | `651e5a43` | **PASS**. The code holds on every check. Two findings in the new test (1, 2): it would not catch a wrongly keyed arm. A few lines, to land as a fixup with the merge |

Scope and size: 18 files, +437 −46; +125 −46 without the new test. 13 files are the row's. The other 5 are justified (check 7).

## The checks

| # | Asked | Result |
|---|---|---|
| 1 | Every surface the spec names is wrapped at its root DOM element, at the right level | Holds. 13 files, 16 marks: 6 locked, 10 guarded, as the contract lists them |
| 2 | Every return path carries the mark | Holds |
| 3 | Arming keyed by `review_hash` (install) and by `[review_hash, to_pin]` (update) | The code holds (probed). The test does not pin either key (findings 1, 2) |
| 4 | The old plugin tests still mean something | Holds |
| 5 | The focus starts on Cancel | Holds in tests and in a production build. In the dev build the install dialog starts on the location field, because of an older `focusTrap.ts` bug (see "The StrictMode finding"). The confirm never gets the first focus |
| 6 | Nothing else changed visually | Holds. The only visible change is the word Cancel |
| 7 | The edits outside the row are justified | Yes |
| 8 | The contract edit merges onto v1.1 without loss | Holds. The merge is clean, `--check` exits 0 and the new test passes 46 of 46 |

## What holds

1. **The marks, at the root.**
   - Locked: `PluginTrustReview.tsx:60` (the `<ul>`), `PluginInstallDialog.tsx:75` (the root `<div>`), `PluginUpdateDialog.tsx:46` (`as="div" className="space-y-3"`, the form the PARTS-01 fix check asked for), `PluginsSection.tsx:264` (a box-less `as="div"` around the dialog shell, only while it holds the install or update notice), `ExecutionDisclaimerPanel.tsx:48` (the `<section>`) and `:120` (the existing portal root `<div className="relative z-[60]">`).
   - Guarded: `DeleteImpactDialog.tsx:122` (box-less `as="div"` inside `target !== null`), `ProjectRecordsChoice.tsx:23` and `:67`, `AnswerGatePanel.tsx:163`, `TurnGateBanner.tsx:59`, `ConnectionStatusStrip.tsx:46` and `:59`, `RecoveryBannerStrip.tsx:85`, `LimitHoldStrip.tsx:67`, `NotificationPrompt.tsx:85`.
   - 13 marks only add the attribute to an element that was already there. The 3 that add an element follow the PARTS-01 wrap rules. The update body is a real box. The two box-less wrappers sit inside an open gate (`Dialog` returns `null` when closed) around a `fixed inset-0` overlay, so they leave no empty element and move nothing.
   - The levels match §4.3 and D-099: the plugin notices and the disclaimer are locked; the delete impact, the records choice, the two human decisions and the four strips are guarded. The usage and settings dialogs stay the theme's (tested at `protectedSurfaces.test.tsx:248`).
2. **Return paths.** Each component has one marked return besides `null`, except `ConnectionStatusStrip`, which has two, both marked. `PluginUpdateBody` used to return three ways (up to date, incompatible, the notice). It now has one return, so all three answers are inside the mark. The disclaimer dialog's four states are all under one portal root. The test renders 28 showings and checks the contract's level on each surface, or on its declared wrapper.
   - Mutations, run on the merged copy: when the version strip is left unmarked, Cancel loses `autoFocus`, Install loses its guard, or Update loses its guard, a test fails and names the cause.
3. **Arming, the code.**
   - **Install** (`PluginInstallDialog.tsx:63`): the key is the review hash exactly while Install is drawn, and `null` otherwise. Every change of location goes through `forget()` (`:36`), which sets the preview back to `null`, so a new review always waits again. The guard is built inside the handler (`:94`) because `install` touches refs (GAPS APPEARANCE-04, item 2).
   - **Update** (`PluginUpdateDialog.tsx:36`): the key is `JSON.stringify([review_hash, to_pin])` while the button is drawn, and `null` when the plugin is up to date or the update is refused. Stringifying keeps the key non-null when `review_hash` is null.
   - Probed: with the install dialog open for 3 s, a double click on "Look at it" installs nothing. When plugin b's update answer lands over plugin a's armed notice, which can happen (`PluginsSection.tsx:141`, `:177`), a click right then updates nothing. The new subject waits again.
4. **The old plugin tests.** The five confirm clicks (`pluginLifecycle.test.tsx:75`, `:105`, `:117`, `:157`, `pluginsSection.test.tsx:95`) now wait `ARMED_CONFIRM_DELAY_MS` first. What they assert is unchanged: the exact request, one install for two clicks (`:79`, which is still the busy dedupe), a late answer for an old source ignored, and a refusal going back to "Look at it". The wait is real time (8 waits of 800 ms across two files). They passed 5 runs in a row on the tip, where the hook is still a passive effect, and on the merge.
5. **Focus.** A new `ghost` Cancel with `autoFocus` sits first in both footers (`PluginInstallDialog.tsx:91`, `PluginUpdateDialog.tsx:56`), wired to the section's `close` (`PluginsSection.tsx:201`, `:213`).
   - Probed without StrictMode: install opens on `plugin-install-cancel` and update on `plugin-update-cancel`. After Cancel, the focus is back on "Install a plugin".
   - An update with nothing to confirm (up to date, refused) has no footer, so the focus is on the close button.
6. **Pictures.** I compared the author's 12 pairs (6 screens, light and dark, 1440x900) again, pixel by pixel, with my own decoder.
   - Delete impact, the disclaimer panel and the recovery banner are identical.
   - The three plugin screens differ only inside one 39 × 11 px box where "Cancel" is drawn (212, 242 and 217 px).
   - The capture log shows the update dialog's first focus moving from `plugin-update-confirm` (before) to `plugin-update-cancel` (after).
   - The surfaces not captured only gain one attribute, and nothing in the tree selects `data-protected` yet (grep over `packages/` and `scripts/`). `DeleteImpactDialog` has four mount sites. Its wrapper only exists while the dialog is open, and it holds a fixed overlay, so no sibling's margin changes.
7. **Outside the row.**
   - `definitions/theme-contract.json:1993` and `themeContract.generated.ts:1045` add `PluginsSection.tsx` to the plugin notice files. `PluginsSection.tsx` marks the dialog shell and passes `onCancel`. The PARTS-01 review ruling asked for both (GAPS "PARTS-01 review"), and the CONTRACT-01 ruling says each building task adds its own file to `protected`.
   - The two existing plugin test files must wait for the arm.
8. **Merge onto v1.1.**
   - Scratch merge of `task/APPEARANCE-04` onto `0b01e9b0`: no conflict. The merged contract is the epic's v1.1 plus that one line, and the generated file is the epic's plus one line.
   - `node scripts/export-theme-contract.mjs --check`: exit 0.
   - `protectedSurfaces.test.tsx`: 46 of 46. With the two plugin test files: 76 of 76.
   - On the epic, PARTS-04 puts its own guarded mark on the alert dialog's scrim. `DeleteImpactDialog.tsx:122` becomes a second guarded mark around it, which is harmless, and the `marksItself: false` case still holds.

## The StrictMode finding (GAPS row APPEARANCE-04, item 1)

**The finding is real, and it predates this task. The task makes it visible on one dialog; it does not introduce it.**

- **Mechanism.**
  - React applies `autoFocus` once, in the commit that mounts the element. Next, `useFocusReturn`'s layout effect finds the focus already inside the panel and leaves it there (`packages/ui/src/focusTrap.ts:48`).
  - In development, StrictMode then runs every effect's cleanup and setup once more on the same DOM. The cleanup reads "focus inside a closing surface" and hands it to the opener (`:49-54`).
  - The second setup finds the focus outside the panel and moves it to `initial(panel)`, the first focusable (`overlays/Dialog.tsx:84`). React does not apply `autoFocus` again.
- **Probe, the primitive alone.** A `DialogContent` holding an `<input>` and then a `<button autoFocus>`, opened from a focused button: without StrictMode the button gets the focus; with StrictMode, the input. The result is the same on the base `98477d08` and on the merge. Any `autoFocus` that is not the panel's first control is affected in dev.
- **Pre-existing.** `focusTrap.ts` is the same blob on dev, at the base, at the tip and on the epic. ACCESS-01 last changed it (`c52d5210`). `packages/canvas/src/main.tsx:39` wraps the app in `StrictMode`, and only a development build runs effects twice.
- **Effect here.**
  - The install dialog opens on Cancel in tests and in production. In dev it opens on the location field, as it already did before this task: the author's capture log shows `focus=plugin-install-location` both before and after, and my StrictMode probe shows the same.
  - The update dialog opens on Cancel in every mode, because Cancel is its first focusable.
  - In no mode does the confirm get the first focus, so §4.3's safety holds. The dev build is the one the capture kit runs, so no picture can show the install dialog focused on Cancel. `protectedSurfaces.test.tsx:257-271` is the evidence.
- **Owner:** BUGFIX-03, as GAPS rules. One direction: when the cleanup gives focus back while the panel is still connected, remember the element that held it, and on the next setup return to that element instead of `initial(panel)`. I did not try this.

## Findings (small, not blocking)

1. **The double-click test still passes if Install counts from the dialog's mount** (`protectedSurfaces.test.tsx:273-294`).
   - No time passes between the mount (`:276`) and the click on "Look at it" (`:279`). A count from the mount and a count from Install's appearance therefore end at the same moment.
   - Failure scenario: someone changes `PluginInstallDialog.tsx:63` to `useArmedConfirm(true)`, or passes the dialog's open state. That brings back the defect of the PARTS-01 review's finding 2, which the hook's required argument prevents only when callers pass the right value. All 46 tests still pass, and so do both plugin test files. In the app, the dialog has been open for seconds while the URL is typed, so a double click on "Look at it" installs the plugin without the wait. I probed this: with that change, installs = 1; as committed, 0.
   - Fix: add `wait(3000);` after `showInstall(client)` (before `:277`). I tried it: the committed code passes with the wait, and the mutation fails ("called 2 times").
2. **No test pins the update key** (`PluginUpdateDialog.tsx:36`). The test at `protectedSurfaces.test.tsx:296-311` only sees a freshly mounted body.
   - Failure scenario: someone changes the key to `true`. All tests pass. The user starts "Check for updates" on b, then on a; that menu item stays enabled (`PluginsSection.tsx:177`). a's notice opens and arms, and b's late answer replaces it in the same body (`load` sets `open` whatever is showing, `:141`). A click aimed at a's "Approve and update" then updates b. I probed this: with `true`, applyUpdate is called for b; as committed, it is not called.
   - Fix: render the body, wait 800 ms, rerender it with another `to_pin` (and once with another `review_hash`), click at once, and expect no `applyUpdate`. I tried this test: the committed code passes it, and the `true` key fails it ("called 2 times").

## Short takes

1. **`ShellFolderWarning` sits in a locked file and is not marked** (`ExecutionDisclaimerPanel.tsx:163-177`, used on the project tabs). It is a shell-folder note, not the disclaimer, and §4.3 does not name it, so leaving it unmarked is right by the text. A file-level list (and lint T6) cannot tell the two apart. CONTRACT-04 should decide whether the note is protected; if it is, it needs its own file.
2. **After "Look at it" the focus is on `<body>`**: `focus=BODY` in the author's capture log, before and after alike. The pressed button is disabled while the preview loads (`PluginInstallDialog.tsx:93`), the browser drops a disabled control's focus, and nothing takes it back when Install appears in its place. This is older than the task and fits with the BUGFIX-03 focus work. I did not check where Tab goes from there.
3. **The update key leaves out the plugin id.** In practice two plugins cannot share the same review hash and the same pin, but adding `entry.manifest.plugin_id` to the key costs nothing.
4. **A late usage or settings answer over the open install notice now remounts the dialog panel**, because the wrapper at `PluginsSection.tsx:264` comes and goes. Probed on the base and on the tip: the focus ends on `<body>` after closing in both cases, and on the tip it is put inside the new panel when the answer lands, where the base left it on `<body>`. No regression. The race itself (`:141`) is older.

## Runs

All runs were on the scratch clone, with the root's tools.

- `node scripts/export-theme-contract.mjs --check` on the merge: exit 0.
- `vitest run` of `protectedSurfaces.test.tsx` and the two plugin test files: 76 pass on the merge, and 76 pass 5 times in a row on the tip.
- `oxlint --type-aware` on the 17 changed TypeScript files: exit 0.
- `tsc --build --checkers 4`: exit 2 with one error, the same on the merge and on the epic alone: `packages/ui/src/theming/Icon.tsx:143`, the v1.1 icons `monitor`, `moon` and `sun`. That is the epic's own error; this task does not touch the file or the icon list.
- Probes:
  - first focus, with and without StrictMode, on the merge, the tip and the base;
  - the `focusTrap` primitive alone;
  - install after 3 s open;
  - the update swap;
  - six mutations of the committed code;
  - the two test fixes proposed above;
  - the late-answer race on the base and the tip;
  - the pixel comparison of the 12 picture pairs.

## For the orchestrator

- **Merge:** clean onto `0b01e9b0`; nothing to add by hand.
- **Fixup:** findings 1 and 2 touch only `protectedSurfaces.test.tsx`: one wait and one new test.
- **GAPS:** item 1 of the APPEARANCE-04 row stands as written; BUGFIX-03 can take short take 2 with it. Short take 1 goes to CONTRACT-04. Short take 3 goes to the next task that edits `PluginUpdateDialog.tsx`.
