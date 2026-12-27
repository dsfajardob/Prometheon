# EPC-025 review: PARTS-08

Reviewed 2026-12-27 against the row PARTS-08 of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4 and `docs/plan/themes/TASK-RULES.md`. Diff `dev...task/PARTS-08`, tip `580375c7`, merge base `3889021d`. When reviewed, `dev` was at `b1a7669b`, where `packages/` is the same as at the merge base. `dev` has since taken `97c04462` (the Line C split contracts), which touches neither `ShadcnOverlays.tsx` nor `overlays/`; `git merge-tree dev task/PARTS-08` is clean.

| Task | Tip | Verdict |
|---|---|---|
| PARTS-08 | `580375c7` | **PASS**, no finding |

Scope and size: 9 files, +1393 −1292, all named by the row. No test file is in the diff. `[size-ok]` is in the row and in the commit subject.

## What was checked

1. **Every moved line is the same.** The old file without its imports was compared line by line, whitespace included, with the eight new files joined in their old order, without their imports. Two things differ and nothing else:
   - the seven section banner comments are gone;
   - `Popover.tsx:5-6` and `:12-13`: `PopoverContextValue` and `PopoverContext` are now exported, and the context has a written type, `Context<PopoverContextValue | null>`. `isolatedDeclarations` asks for it and it is the type that was inferred. `DropdownMenu.tsx` needs the export (`:66`, `:110`).
2. **Module state is still one instance each, in one file.**
   - Contexts: `Tabs.tsx:11`, `Dialog.tsx:15`, `Popover.tsx:12`, `Command.tsx:13`, `Tooltip.tsx:21`. Each provider and each reader is in the file of its context, except the two readers in `DropdownMenu.tsx`, which import the one `PopoverContext`. `AlertDialog.tsx` and `CommandDialog` reach the dialog context only through the components of `Dialog.tsx`.
   - Toast store: `toastListeners`, `toastQueue` and `toastCounter` (`Toast.tsx:31-33`) with `toast`, `dismissToast`, `clearToasts` and `Toaster`, all in `Toast.tsx`.
   - No second copy of a module can load: the package has one entry (`package.json` exports `.` as `src/index.ts`), `index.ts` takes every name from `./ShadcnOverlays`, and only `ShadcnOverlays.tsx` and the files of `overlays/` import a file of `overlays/`.
3. **No import cycle among the eight files.** `AlertDialog` and `Command` import `Dialog`; `DropdownMenu` imports `Popover`. `DropdownMenu` and `Tooltip` import only a type of `Dialog`, which `verbatimModuleSyntax` removes. `Tabs`, `Dialog`, `Popover` and `Toast` import no sibling. See take 1 for the cycle that was there before.
4. **The export set is the same.** 44 values and 26 types before. `ShadcnOverlays.tsx` re-exports the same 44 and 26 by name, each from the file that declares it, values as values and types as types. `index.ts` is not in the diff. The two new exports of `Popover.tsx` are in neither.
5. **No test is edited.**
6. **Sizes:** `Command.tsx` 237, `Toast.tsx` 227, `Dialog.tsx` 204, `Tabs.tsx` 190, `DropdownMenu.tsx` 168, `Popover.tsx` 153, `Tooltip.tsx` 89, `AlertDialog.tsx` 30, `ShadcnOverlays.tsx` 95.

Also held: Tailwind reads the folder `../../ui/src` (`packages/canvas/src/styles.css:5`), so the classes in `overlays/` are still found. The gate's color grep and the glossary test walk folders. No test or script reads `ShadcnOverlays.tsx` as text.

## Runs

- In the task worktree, tracked files untouched (vitest wrote its cache under `node_modules/`, which the gate clears): `tsc -p packages/ui --noEmit` with the build info sent to a scratch folder, exit 0; `oxlint --type-aware --deny-warnings` on the nine files, exit 0; `vitest run packages/ui`, 13 files and 97 tests pass; `BuilderSaveDialog`, `askBefore`, `templateUpgrades` and `sessionKanbanEnhancements` in `packages/canvas`, which use toasts, dialogs and menus through `@prometheon/ui`, 29 tests pass. The full gate stays the orchestrator's.
- From a scratch folder, against the `dev` tree and against the task tree: the implementer's dump plus 17 states of mine. 53 states, byte-identical. The implementer's 36 states come out the same as their `dump-before.json`. Mine cover what theirs left out: a menu item that closes its menu and gives the focus back to the trigger, a press outside and inside an open popover, Escape, the backdrop and the close button of a dialog, the backdrop of an alert dialog, a command dialog that filters and picks, two `Toaster`s reading one store, a toast action, the cap of four toasts, the dismiss button and `toast.clear`.

## Short takes, none blocking

1. **The cycle that was there before now has more files on it.** `ShadcnOverlays.tsx` imported `./i18n`, `i18n/formatters.ts:2` imports `../RelativeTime`, and `RelativeTime.tsx:6` imports `./ShadcnOverlays`. Now `Dialog.tsx`, `Command.tsx` and `Toast.tsx` import `../i18n`, so they, `AlertDialog.tsx` and `ShadcnOverlays.tsx` are on that cycle. It is safe in every load order: the only values read while a module loads are the aliases of `AlertDialog.tsx:22-30`, which name function declarations of `Dialog.tsx`, and those of `DropdownMenu.tsx:8-9`, which name `Popover.tsx`, a file that is not on the cycle. Everything else is read at render time. A later task can end the cycle with one line, `RelativeTime.tsx` importing from `./overlays/Tooltip`, which does not import `i18n`. PARTS-08 could not, since no importing file may change.
2. **The implementer's dump never clicks a toast action.** It dismisses `toast-3`, the only toast with an action, one step before it looks for the action button, so `toast.actioned` equals `toast.dismissed`. The code is the same line for line and my run covers the click.
3. `PopoverContext` is internal by a comment only. That is enough here: the package entry does not export it.
