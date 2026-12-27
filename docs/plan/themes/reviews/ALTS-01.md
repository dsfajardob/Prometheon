# EPC-025 review: ALTS-01

Reviewed 2026-12-27 against the row ALTS-01 of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4 and `docs/plan/themes/TASK-RULES.md`. Diff `dev...task/ALTS-01`, tip `e8f72f91`, merge base `3889021d`. `dev` has since taken `97c04462` (the Line C split contracts): seven files of `packages/`, none under `packages/canvas/src/home/`, and `git merge-tree dev task/ALTS-01` is clean. Before and after were compared on copies of the merge base and of the tip.

| Task | Tip | Verdict |
|---|---|---|
| ALTS-01 | `e8f72f91` | **PASS**, no finding |

Scope and size: 10 files, +1627 −1182, all under `packages/canvas/src/home/`. `BuilderStarter.tsx` and `FlowsSection.tsx` are not in the row; `GAPS.md` records them as accepted. No test file is in the diff. `HomeOverviewPage.tsx` is 328 lines.

How it was checked: every line of the old file was matched, ignoring indentation, against the ten new files, and each new file was read against the lines it replaces. What does not match is the scaffolding of the components and of the two hooks, and these renames: `displayedSessions` to `continueSessions`, the old `continueSessions` to `suggestedSessions`, `sortedStarterTemplates` to `starterTemplates`, `isCreateFormVisible` to `editor.visible`, and the form's state read through `editor.*`. Three helpers were cut out of inline code and compute the same (`isCurrentTurn`, `bucketActivityScore`, `maxBucketActivity` in `homeFormat.ts`). `history.total` and `history.shown` stand in for `sessions.length` and `historyShown`, which they equal.

## What was checked

1. **Hook order and the order of reads.**
   - The hooks that read stay in the page, through `useHomeOverview`, in their old order: `useIdentityOverviews`, `useDefinitionUpdates`, the session store, `useSessionsInside`, the roster store, `useRecentUsageTotals` (`useHomeOverview.ts:69-111`). No such hook moved into a section, so every one still runs after the sections' own reads, as before.
   - The sections are mounted in the old order of the markup, so their children read in the old order.
   - Measured with logging clients: at mount 11 reads in the same order (capabilities, the agents of two projects, the strip, the calendar, five identity reads, the template offers); after the projects change, the same three identity reads; after "Hand in", the same two picture reads.
   - Rules of hooks: `useHomeOverview` and `useProjectEditor` are called once, at the top of the page, with no condition (`HomeOverviewPage.tsx:192-193`). The three components that return early call their hooks first (`NewProjectForm.tsx:198-199`, `ContinueSection.tsx:111-113`, `HomeStrip.tsx:11-19`). No component is declared inside another.
2. **Effects and memos.** The one effect of the file (`HomeStrip`, `[load]`) moved as it was. All 14 memos are there with the same dependencies: `pictureClient` in the page; nine in `useHomeOverview`; `mergedFieldErrors` in `useProjectEditor`; the two folder handlers in `ProjectRootPicker`; the busiest day in `DailyActivityCard`, on `overview.dailyBuckets` as before.
3. **Where the state lives.** 16 `useState` before and after.
   - In the page as before: the wanted picture; the open history (`useHomeOverview`); the ten of the project form, its picker, its error and the project being removed (`useProjectEditor`).
   - Moved into a child: the builder line's text and its waiting flag (`BuilderStarter.tsx:24-25`) and the template being made (`FlowsSection.tsx:36`). Both children are mounted without a condition at a fixed place, so they live as long as the page.
   - `NewProjectFormPanel` holds no state, so closing the form does not lose what was typed. `ContinueSection` holds none, so the open history outlives a moment with nothing to continue.
4. **Handlers.** Each one makes the same calls with the same arguments. Two are now passed by name where an arrow stood (`ContinueSection.tsx:150`, `:158`); both ignore what they are called with.
5. **Exports.** `HomeOverviewPage.tsx` exports `HomeOverviewPageProps`, `HomeOverviewPage` and `HomeStrip` (re-exported at `:62`), as before. `home/index.ts` is not in the diff. `projectDashboard.test.tsx` still imports `HomeStrip` from the page.
6. **No test is edited.**

Also held: no import cycle among the ten files (`ContinueSection` takes only a type from `useHomeOverview`); the gate's color grep finds nothing in `home/` before or after; no test or script names the page's file by path.

## Runs

- In the task worktree, tracked files untouched (vitest wrote its cache under `node_modules/`, which the gate clears): `tsc -p packages/canvas --noEmit` with the build info sent to a scratch folder, exit 0; `oxlint --type-aware --deny-warnings packages/canvas/src/home`, exit 0; the 19 test files that import the page's module, 196 tests pass. The full gate stays the orchestrator's.
- From a scratch folder, against a copy of `packages/` at the merge base and one at the tip: the implementer's 14 states and 11 more of mine, plus a record of 29 probe values. All 26 files are byte-identical. My probes: the order of reads (above); the four form fields and the builder line keep their text through Cancel, a re-render and an error banner inserted above them; a field error from the app keeps the form open and "Open project" pressed; the open history returns open after the Continue section left and came back; removing a project shows "Removing…" on that row only, a refusal shows the banner, and dismissing it calls `onClearProjectErrors`; creating a project sends trimmed values with `.` for an empty output folder, disables the four fields and Browse while it waits, keeps the form on a refusal and empties it once made; the builder line sends the trimmed text with the project, waits, then clears and opens the Builder.

## Short takes, none blocking

1. **The page composes sections, and still owns one piece of logic.** The picture hand-in (the client memo, the state, the async handler and the dialog, `HomeOverviewPage.tsx:176-190` and `:254-266`) stayed, with the header's actions. The row says "only composes sections". It is a fair reading for a move, and the file is well under 400 lines. ALTS-02 owns this file and will need the same lines for the hero layout; a hook beside `useProjectEditor` would lift them.
2. **`NewProjectForm.tsx` is 495 lines.** The row caps only the page, so this passes. It holds the hook (147 lines), the form (230) and the picker (69); the hook can move out in one cut if a cap on new files is wanted.
3. **For ALTS-02: three states now live in `BuilderStarter` and `FlowsSection`.** That is safe while the page mounts each at one place. A layout that mounts either at a different place in the tree will remount it on a layout change and lose a prompt being typed. The form and the history do not have this risk; their state is in the page.
4. **`useI18n()` is now called at 15 places, up from 2:** twice in the page (the second in `useProjectEditor`), once in each section and card, and once in each `ContinueRow` and `ProjectRow`. Each is one more subscription to the language; nothing reads earlier or later because of it.
5. **`continueSessions` changed meaning inside the hook.** It is now the at most three sessions shown (the old `displayedSessions`); the old `continueSessions` is `suggestedSessions`. The comment at `useHomeOverview.ts:52` says so. Worth knowing when reading the hook beside the old file.
