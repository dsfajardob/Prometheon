# EPC-025 review: PARTS-01

Reviewed 2026-12-27 against the row PARTS-01 of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4, the spec row PARTS-01 and §3.3 to §3.5, §4.3 and §5.2 of `docs/plan/LINE-C-THEMES.md`, `definitions/theme-contract.json` with `packages/contracts/src/themeContract.generated.ts`, and `docs/plan/themes/TASK-RULES.md`. Diff `epic/EPC-025-themes...task/PARTS-01`, tip `142621ef`, merge base `4029a671`. The epic has since taken GRAPH-01 (`2efbfe3d`), which touches only `packages/canvas`; `git merge-tree` of the two is clean. Nothing was run in the worktree or in the main checkout and no server was started; the gate stays the orchestrator's. Every probe ran on copies in the scratch folder (`rev-PARTS-01/`).

| Task | Tip | Verdict |
|---|---|---|
| PARTS-01 | `142621ef` | **BLOCK**, two findings to fix (1, 2), two small ones for the same pass (3, 4) |

Scope and size: 9 files, +963 (603 without the test), all named by the row.

`part()` and `<Icon>` are right and can be built on as they are. What blocks is in `Protected.tsx`: the wrapper is not free of layout where the app spaces children with `space-y-*`, which is where the plugin notices, the gate banner, the question panel and a third of the error banners sit, and the late arming counts from the wrong moment in the one dialog the spec names first. Both are small changes to one file, and both are cheaper now than after PARTS-04 and APPEARANCE-04 have wrapped sixteen files.

## The seven checks

| # | Asked | Result |
|---|---|---|
| 1 | `part()` refuses wrong parts and facets | Holds for a literal name. A name typed as a union is a hole (finding 4). |
| 2 | Attribute names and value format | Hold. |
| 3 | `<Protected>` adds no box; nesting; guarded data | Nesting and guarded data hold. Focus, accessibility and `gap` parents hold. `space-y-*` and `divide-y` parents do not (finding 1). |
| 4 | 800 ms arming, again per opening, no stale timer | Holds as written. It counts from the caller's mount, not from the button (finding 2), and it cancels every key (finding 3). |
| 5 | `<Icon>` draws the same lucide output for all 131 names | Holds, byte for byte. |
| 6 | The export-star: collisions, bundle | No collision. +123 bytes in 4.9 MB, no icon added. |
| 7 | `lucide-react` without a lockfile change | Holds. Same specifier and version as the lockfile has; the update is three lines and needs no network. |

## What holds

1. **Typing of `part()`** (`part.ts:82-85`).
   - Each of the twelve `@ts-expect-error` lines of the test (`theming.test.tsx:97-116`, `:341-344`) was compiled without its directive: all twelve fail, each for the reason its comment gives (not a part, the Button spelling `destructive`, a card has no variants, `lg`, a button has no tones, a badge has no states, `open` on a row as a list and as a map, the shape `waiting`, `agent` on a port, `trash`, the alias `house`).
   - Seventeen more wrong calls are refused: an unknown facet key, a `string` variant, `null`, a status on `card`, a state of another part, `'busy selected'` as one state, a non-boolean in a state map, an empty list or map on a part without states, `'Button'`, a `string` name, `neutral` on `toast`, `icon` on `field`.
   - Seven right calls compile, among them every facet `undefined`, a `readonly` state list and a spread on `<div>` and `<button>`.
   - The directives are live: with two of them turned into valid calls the build fails with TS2578 at both lines.
2. **Attributes.** `data-part`, `data-variant`, `data-size`, `data-tone`, `data-kind`, `data-state` and `data-status`, as C4 names them. Values are the contract's names unchanged. `data-state` is the list of states that hold, separated by spaces, which is the contract's `state_matching`; a rule finds one with `[data-state~="busy"]`. A facet left out, an empty list and a map with nothing true write no attribute. No file of `packages/ui/src` uses any of these attributes today, and no Tailwind `data-[state=…]` class exists, so nothing collides in the primitives.
3. **`<Protected>`** (`Protected.tsx:41-52`).
   - Nesting: guarded in locked and locked in guarded both give `locked`, in the context and on the element.
   - Guarded data: `slotFollowsTheme` and `anchorFollowsTheme` read `THEME_GUARDED_SLOTS` and `THEME_GUARDED_ANCHORS`, both empty, so all 37 slots and all 15 anchors keep the built-in value in a guarded surface and in a locked one. That is D-099 as decided, and opening one is an edit of the contract only. Colors and radius are the compiler's side (`THEME_GUARDED_TOKEN_GROUPS`) and need nothing from React.
   - In a real engine (headless Brave, the app's own compiled stylesheet, which holds `.contents{display:contents}`): the wrapper has no box and cannot take the focus even with a `tabindex`; its children take it and `:focus-within` works; a custom property, a color and a font set on the wrapper reach the children, which is what the locked rule of §5.3 needs; the accessibility tree keeps the alert, the alert dialog with its name, the heading, the buttons and list items. In a `flex` parent with `gap` and in a grid with a spanning child the heights are the same with and without the wrapper (92 and 92, 84 and 84), an empty wrapper included. WebKit was not run.
   - Dialogs are drawn in place, not in a portal (`overlays/Dialog.tsx:90-94`), so a dialog inside the wrapper is inside it in the document too.
4. **`useArmedConfirm`** (`Protected.tsx:138-174`). Under `StrictMode`: no timer while closed, one while open, none after close or unmount; a click at 799 ms does nothing and at 800 ms confirms; closed at 500 ms and opened again, the count starts again; an armed surface that closes and opens is unarmed; no React error on unmount. `autoFocus` on Cancel wins over the dialog's own first focus, because `useFocusReturn` leaves a focus that is already inside (`focusTrap.ts:48`), and `Button` passes `autoFocus` on.
5. **`<Icon>`** (`Icon.tsx:143-301`). 131 names give 131 different components. For every name, `<Icon name>` and the lucide component render the same markup with six sets of props (none; class, stroke width and `aria-hidden`; size, color and absolute stroke width; label and role; class, style and fill; width, height, view box, id, tab index and a handler): 786 comparisons, all equal. The four UI packages import 136 lucide identifiers today; every one is one of the 131 components, five through an alias spelling (`TriangleAlert`, `CircleAlert`, `CircleCheck`, `CircleQuestionMark`, `ImageIcon`), and no contract name is without a user. Nothing imports `Icon` yet, so nothing on screen changes.
6. **Exports** (`index.ts:344-346`). None of the fourteen names of `theming/index.ts` is exported by name in `index.ts`, the two other barrels are empty, no package declares `Icon`, `Protected` or `part` at top level, and the whole workspace compiles. Bundle: `vite build` of `packages/canvas` at the merge base and at the tip gives 51 files each, 4,885,906 and 4,886,029 bytes. The 123 bytes: `index.js` +22, one `createContext(null)` left from `Protected.tsx:10` because `packages/ui` does not declare `sideEffects: false`; the `icons` chunk +101 with the same 130 exports (other short names); two section chunks +5 and −5. The stylesheet is identical. The icon table is not in the bundle while nothing imports `Icon`, and every lucide icon already goes to the one `icons` chunk (`packages/canvas/vite.config.ts`), so the table moves no icon later.
7. **`lucide-react`** (`packages/ui/package.json:14`). `^1.91.0` is the specifier `canvas`, `nodes` and `inspectors` carry, and the lockfile resolves it to `1.91.0`. `pnpm install --lockfile-only --offline` on a copy of the manifests adds exactly three lines, under `packages/ui` → `dependencies`: `lucide-react`, `specifier: ^1.91.0`, `version: 1.91.0(@types/react@19.3.3)(react@19.3.1)`. No package entry is new. Until those lines land, `pnpm install --frozen-lockfile` (CI) refuses the tree.

## Runs

All on copies of the task tree and of the merge base, with the root's tools.

- `tsc --build --checkers 4` on the whole workspace: exit 0. `oxlint --type-aware --deny-warnings packages/ui`: exit 0 (a planted `any` and a floating promise are reported, so it does lint these files).
- `vitest run packages/ui`: 14 files, 121 tests pass (13 and 106 at the merge base), 0.80 s against 0.76 s, so the lucide import costs the UI tests nothing that shows.
- My probes: 41 type cases; the icon comparison and import scan; three tests of the hook; two pages in headless Brave over a pipe, with no port.

## Findings to fix

1. **The wrapper changes layout wherever the parent spaces its children with `space-y-*` or `divide-y`** (`Protected.tsx:28-31`, `:47`). The comment says "wrapping a surface changes no layout". Tailwind writes the space as a margin on each direct child but the last (`:where(.space-y-4 > :not(:last-child))`). The wrapper becomes that child, and a margin on an element without a box does nothing. The app has 792 `space-y-*` in 169 files and 21 `divide-y`, tests not counted.
   - Measured with the app's stylesheet: in a `space-y-4` parent the gap after a wrapped surface is 0 px, not 16, and the parent is 76 px, not 92. In `divide-y` the wrapped row loses its line. An empty wrapper left as the last child of a `space-y-4 p-4` parent adds 16 px (88 to 104), because the child before it is no longer the last.
   - Fails, locked: `PluginUpdateBody` returns a fragment (`PluginUpdateDialog.tsx:38-47`) whose children are spaced by the `space-y-3` of `PluginsSection.tsx:253`. Wrapped, as the contract's list asks of that file, all of them are children of the wrapper and every 12 px gap of the update notice goes. `PluginInstallBody` in the same parent loses the gap to the error line.
   - Fails, guarded: `TurnGateBanner` and `AnswerGatePanel` are children of the `space-y-4` at `session/TurnView.tsx:606` (`:719`, `:724`); the banner then touches what follows it. `ErrorBanner` in `nodes/src/CustomAgentPanel.tsx:149-151` sits in a `space-y-4` section before a grid. By a walk of the JSX, 20 of 57 `ErrorBanner`, 22 of 84 `FieldErrorText` and 8 of 29 `AlertDialog` sites are direct children of a `space-y-*` parent.
   - Why it would pass unseen: PARTS-04 and APPEARANCE-04 are not `[visual]`, happy-dom has no layout, and the test here checks the class name only (`theming.test.tsx:139`). The trailing case is the shape the test itself models (`:207-221`, the wrapper around a dialog that renders nothing while closed).
   - Fix: let `<Protected>` be the surface's own root. It takes `className`, the DOM attributes (`role`, `id`, `data-testid`, `aria-*`) and a ref, with a few more tags for `as`, and falls back to `contents` only when no class is given. `ErrorBanner`'s `<div role="alert" className="rounded-lg …">` then becomes `<Protected level="guarded" role="alert" className="rounded-lg …">`: one element, no change, and the lint still finds `<Protected>`. Say in the comment where the bare wrapper is safe (a `gap` parent, a fixed overlay, the only child) and that it goes inside a dialog's open gate, not around it. Test both forms.

2. **The arming counts from the caller's mount, not from the moment the confirming button is on screen** (`Protected.tsx:128-130`, `:138`). `open` defaults to `true`, and the comment asks for it only "when the caller stays mounted while the surface closes".
   - Fails: `PluginInstallBody` mounts when the dialog opens. Its footer shows Preview first and puts Install in the same place once the preview is back (`PluginInstallDialog.tsx:81-83`). With `useArmedConfirm()`, or with the dialog's `open`, the button is armed seconds before it exists. Probe with that shape: wait 3 s, click Preview, click again at once; `install` runs. A double click on Preview installs the plugin, which is the click "already on its way" that §4.3 is about. A test that mounts the body and clicks at once still passes, so APPEARANCE-04's acceptance would not catch it.
   - Fix: make the argument required and name it for what it is, the confirming control being on screen (`useArmedConfirm(preview !== null && ok)`); or have the hook hand out a ref for the button and start the count when it mounts, which cannot be misused. Put the two-step case in the comment and in a test.

## Small ones, same pass

3. **An unarmed `guard` cancels the default of every event it is handed** (`Protected.tsx:165-168`). On a click or a submit that is right. On a key handler it is not: the test's own example guards `onKeyDown` on the dialog (`theming.test.tsx:274-297`), and there Tab, a typed letter and Escape are all cancelled for 800 ms (probed: `fireEvent.keyDown` returns `false` for each, `true` after). A locked dialog with a field and a guarded shortcut would drop what is typed right after it opens and hold Tab. Escape still closes a `Dialog`, which listens on the window first. Fix: for a key event skip the action and leave the default alone, or cancel only Enter and Space; say which in the comment.

4. **A part name typed as a union takes the facets of any of its members** (`part.ts:82-85`). The conditional types of the contract distribute, so these compile: `part(name as 'badge' | 'pill', { variant: 'outline' })` (a pill has no variants), `part(name as 'card' | 'button', { variant: 'primary', state: 'busy' })`, `part(name as 'card' | 'badge', { state: 'selected' })`, and with `name: ThemePartName` any facet of any part. A shared helper that picks between two parts then writes an attribute the contract does not list, and the compiler says nothing. Fix: take, for a union, only what every member takes. In a copy, a public signature with `[P extends ThemePartName ? (f: PartFacets<P>) => void : never] extends [(f: infer F) => void] ? F : never` refuses the four calls and keeps every case of check 1; the implementation signature stays wide. Add two of the calls to the `@ts-expect-error` block. `theming.test.tsx:88-91` (a wide name without facets) still compiles.

## Short takes, none blocking

1. **The count starts at the commit, not at the first paint.** For a surface opened by a click React runs the effect before the browser paints (React's documented order; not measured), so the button is armed up to one frame early. One frame is nothing here; a `requestAnimationFrame` before the timer would close it if it ever mattered.
2. **The exports test names four of the eight values** (`theming.test.tsx:352-359`). A later name in one of the three barrels that `index.ts` also exports by name loses silently (the named export wins, with no error); two barrels exporting one name is a compile error. Loop over the keys of the three barrels and compare each with `ui`.
3. **`guarded.art`, `fonts` and `effects` are not in the generated file**, so there is no `artFollowsTheme`. Nothing is open today (`question.art` is held by its slot). The first task that draws art inside a guarded surface needs the list exported.
4. **`as` is `div` or `span`.** A surface that is a list item or a table row cannot be wrapped without invalid nesting. Finding 1's fix covers it.

## For the orchestrator

- **Lockfile at merge:** the three lines of check 7; `pnpm install --lockfile-only --offline` writes them.
- **Contract gap, the plugin notice.** `protected.surfaces.plugin-notice` lists the three body files. The dialog they are shown in (panel, title, close button, error line) is drawn by `packages/canvas/src/settings/PluginsSection.tsx:250-254`, which is not listed, so the locked subtree would start inside a themed dialog.
- **APPEARANCE-04 brief.** The plugin install and update dialogs have no Cancel button; the close button is the last control of the panel. The update dialog's first control is its confirm button (`PluginUpdateDialog.tsx:45`), so it takes the focus on open today (`overlays/Dialog.tsx:84`). "The focus starts on Cancel" needs a Cancel with `autoFocus` in both.
- **Sweep.** 18 hand-written `data-state`, `data-status`, `data-tone` and `data-kind` attributes in 13 files of `canvas`, `nodes` and `inspectors` carry other vocabularies (`working`, session statuses). Where such an element becomes a part, the attribute written later in the JSX wins, and a test that reads the old value breaks.
