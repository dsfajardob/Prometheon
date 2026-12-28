# EPC-025 review: PARTS-03

Reviewed 2026-12-27 against the row PARTS-03 of `docs/plan/LINE-C-THEMES-BUILD.md` §F.4, the spec row PARTS-03 (`docs/plan/LINE-C-THEMES.md:1080`) and §5.1 to §5.2 (C1, C3, C4, C8, C11), `docs/plan/themes/TASK-RULES.md`, the PARTS-01 rows of `docs/plan/themes/GAPS.md`, and `definitions/theme-contract.json` on `epic/EPC-025-themes`. Diff `abdedaed..task/PARTS-03`, one commit, tip `3b0f9180`. `abdedaed` is the merge base and is on the epic. Since then the epic has gained CONTRACT-02, KIT-01, ENGINE-04, PARTS-04, APPEARANCE-04 and EPICFIX-01 (tip `e871684e`); none of them touches a file of this task, and no open task branch does.

Nothing was run in the worktree or in the main checkout, nothing there was changed but this file, and no server was started by hand. Every run was on copies of the trees in `scratchpad/rev-PARTS-03/r2/`, with the root's tools and the main checkout's `capture.sh`.

| Task | Tip | Verdict |
|---|---|---|
| PARTS-03 | `3b0f9180` | **PASS**. No blocking finding. Three notes for the orchestrator (N1 to N3), none of which this task can settle within its files |

Scope and size: 9 files, +365 −17; 114 added lines outside the new test (cap 650). Eight files are the row's. The ninth, `packages/ui/src/themeTokens.test.ts`, is N2.

## The checks

| # | Asked | Result |
|---|---|---|
| 1 | The parts, variants, tones and states match the contract | Holds |
| 2 | `page-title` is on the `PageLayout` titles | Holds, at both heading levels |
| 3 | Status shapes are unchanged | Holds |
| 4 | Avatar colours are identical to today | Holds, in light and dark |
| 5 | No class or test-id change beyond the parts | Holds |
| 6 | Zero visual change | Holds: the stylesheet is byte-identical and 32,988 elements keep their classes, computed paint and boxes |
| 7 | A clean merge onto the epic tip | Holds, onto `e871684e`; the type check and the tests pass on the merged tree |

## What holds

1. **Parts and facets.** `part()` is typed from the generated contract, so a name the contract does not list does not compile. Each use was also checked against the contract's meaning:
   - `card` with the host-written states (`ShadcnLayout.tsx:25`), `card-header` (`:40`), `separator` with its orientation as the variant (`:104`), `skeleton` (`:122`), `kbd` (`:137`), `empty` (`:174`), `alert` with the tone of its variant, `default`→`neutral`, `destructive`→`danger` (`:249-278`, exhaustive with `satisfies never`). Title, description, content and footer have no part, and the contract has none for them.
   - `panel` (`Panel.tsx:18`) and its title row as `card-header` (`:27`).
   - `page` (`PageLayout.tsx:38`), `page-header`, `page-title` on the `h1` or `h2` of `PageHeader` (`:94`), `section-heading` on the heading itself (`:140`), which suits its `text`/`heading`/`markable` flags; `stat` with tone and the host states `first`/`last` (`:220`) and `stat-value` with tone.
   - `status-glyph` with the run status of the shape, folded exactly as `statuses.*.shapes` (`StatusBadge.tsx:93-111`, `:148`). The test reads the fold from the contract JSON, so the two cannot drift. The quota dot is `status-glyph` by tone (`:320`), as the part's note asks where there is no run status.
   - `token-chip` (`TokenChip.tsx:35`), `port-pill` with its kind by data type (`PortPill.tsx:24-85`), `avatar` on the uploaded picture and `avatar` `identicon` on the drawn one (`IdenticonAvatar.tsx:109`, `:128`).
   - Left out, and correctly: no `relative isolate` on the decorable parts (the PARTS-02 ruling in GAPS gives position and isolation to the compiler, and adding them would move pixels), no `variant` on `status-glyph` (the families are ALTS-04's), no `data-state` unless a host passes one. No host passes `state` yet.
2. **`page-title`.** It is on the heading of `PageHeader` at level 1 and level 2. In the app, the 38 page headers met on the places below all carry exactly one `page-title`.
3. **Status shapes.** `shapeArt`, `shapeColor`, the `data-shape` attribute and the presentation tables are unchanged in the diff. The only addition on the glyph is `data-part` and `data-status`.
4. **Avatar colours.** The palette now holds `var(--avatar-0)` to `var(--avatar-9)` in index order (`IdenticonAvatar.tsx:26-40`). In `styles.css` those ten are defined once, on `:root` (no `.dark` value), with the same ten strings as the old literals, index by index. In the browser, 524 identicon cells of 36 avatars have the same computed `fill` at the base and the tip, in both modes. The order is pinned by `themeTokens.test.ts:196`, and the values by `definitions/themes/base/theme.json` through `sync-builtin-theme.mjs --verify-css` in the gate. `var()` in an SVG `fill` attribute was already used by the same component (`fill="var(--muted)"`) and 13 other places, so WebKit is not asked for anything new. `computeIdenticonCells().color` is now a CSS reference rather than a colour literal; nothing outside the tests reads it, in this repo or in the sibling repos.
5. **No class or test-id change.** The diff adds spreads and reflows two elements (`Panel.tsx:26-29`, `PageLayout.tsx:139-142`) without changing their class strings. In the app (below), all 32,988 elements keep their tag, class and inline style; beyond the part attributes, the only attribute differences are values made anew on every run (see "Runs").
6. **Zero visual change.** See "Runs": the page's stylesheet is byte-identical, it has no selector on any attribute that `part()` writes, and every element keeps its computed paint and box. The pictures agree, the one exception being the known fit offset of screen 05.
7. **Merge.** `git merge-tree` onto `e871684e` is clean, and onto the other open branches (PARTS-02, CONTRACT-04). On the merged tree, `tsc --build` exits 0 and `oxlint --type-aware --deny-warnings` on the nine files exits 0 (details in "Runs").

## Notes for the orchestrator (not blocking)

- **N1. The contract's `status` part is written by nothing.** `RunStatusBadge` (`StatusBadge.tsx:281`) and `NodeStatusBadge` (`:297`) render `<Badge tone>`: on the epic today the badge root has no part at all, and once PARTS-02 lands it is `badge` with a tone. Only the glyph inside carries the run status. A pack that styles the part `status` by status (bitfire's state by pattern, ink's drawn status word) matches nothing. Styling `badge` by tone instead also restyles every other badge of that tone (scope, count and quota badges). This task cannot fix it within its files: `Badge.tsx` is PARTS-02's, and wrapping the badge would add an element. Ruling needed: either `Badge` takes a part override and the two status badges write `part('status', { status })` (ALTS-04 owns `StatusBadge.tsx` next and depends on this task), or the next contract edit (CONTRACT-04) says that a status badge is `badge` plus `status-glyph` and drops or retargets `status`. For the run and node badges, the badge tones map one to one onto the contract's fold (`info`→running, `success`→done, `danger`→failed, `warning`→blocked, `neutral`→idle), so either way is cheap.
- **N2. `themeTokens.test.ts` is outside the row.** The edit is forced: TOKENS-01's test parsed the literal palette that this row's acceptance removes. It is one assertion (`:196`), which now pins the token names and their order; the values stay pinned by the base pack and `--verify-css`. No open branch touches the file. Accept it with the merge. The test's title still says "values" (nit).
- **N3. Two primitives of `ShadcnLayout.tsx` stay untagged.** `ResizableHandle` (`:362`, an interactive element under C3) and `ScrollArea` (`:154`) have no part in the contract. `resize-handle` is already logged for CONTRACT-04 (GAPS, row PARTS-04). When it lands, someone must tag `ResizableHandle`, and no row owns `ShadcnLayout.tsx` after this one.

Seen on the way, outside this task: at the merge base, `tsc --build` fails on `packages/ui/src/theming/Icon.tsx` (contract v1.1 icons `monitor`, `moon` and `sun` had no Lucide entry). So this task's gate could not reach 0 at its base. EPICFIX-01 (`ab6ec1d3`, merged) fixes it, and the merge onto the current tip type-checks clean.

## Runs

- **The author's evidence.** `scratchpad/PARTS-03/` does not exist; the machine rebooted at about 22:41. The commit message reports 32 of 40 pictures byte-identical and 8 within the tolerance. Own captures were taken instead.
- **Captures.** The main checkout's `scripts/orchestration/capture.sh`, without `CAPTURE_PORTS` (it took 3917/5917/9317). There was one scratch copy of the merge base, plus the epic's KIT-01 driver, fixtures and `theme-compare.mjs`, which the base lacks. The base was taken first; then the tip's nine files were copied in and the tip was taken on the same daemon build. The driver (`r2/driver.mjs`) ran the ten-screen driver (20/20 screens each time, the only problems being the known `prompt-parts` 404s). Then, in light and in dark, it dumped every element of 28 places: Home, Agents, Flows, Library, Dashboard, Watch, the Trading desk editor, Settings and its 12 sections, and the 8 tabs of a seeded session. The dump holds tag, class, inline style, attributes, 19 computed properties and the box. The properties: color, background, border color, width and radius, shadow, font size and weight, line height, fill, stroke, padding, gap, display, position, isolation, opacity and animation.
- **Element comparison** (`r2/compare2.py`). 32,988 elements, all of them paired in order, with no structural difference.
  - The 19 computed properties are identical on every element.
  - Boxes are identical except one span of the startup strip, whose text holds the capture's out folder (`cap-base` against `cap-tip`).
  - One inline style differs: a live timeline bar, at 0.12% against 0.15%.
  - The attribute differences are all values made per run: project and flow ids, React ids, times, live progress rings, xyflow edge paths at float precision (`507.8907289940672` against `507.890625`). The only other one is the avatar's `fill` attribute, an oklch literal against `var(--avatar-N)`, with the same computed fill.
  - The tip adds 430 part attributes and the base has none: `section-heading` 96, `status-glyph` 76 (done 58, running 16, idle 2), `stat` and `stat-value` 52 each (`neutral`), `page`, `page-header` and `page-title` 38 each, `avatar` `identicon` 36, `kbd` 2, `separator` `horizontal` 2. Card, panel, alert, empty, skeleton, token chip and port pill do not appear on those places; `partsLayout.test.tsx` covers them.
- **Stylesheet** (`r2/driver2.mjs`, a second base and tip pair). The page's whole CSS text is byte-identical at base and tip, in light and in dark: one sheet of 168,424 characters. The full computed style of `html` and `#root` is identical. The CSS has no selector on `data-part`, `data-variant`, `data-size`, `data-tone`, `data-kind`, `data-state` or `data-status`, and no `:has()`, so the new attributes cannot change a computed style. A whole-style hash per element is useless for this comparison: Chromium lists custom properties in a different order on every page load.
- **Pictures**, compared with `theme-compare.mjs --same`: 31 of 40 are identical and 7 are within the tolerance (at most 7 pixels, by at most 4 of 255). `05-live-light` differs on 16,964 pixels because the canvas sits half a pixel lower: the manifest viewport is `translate(38px, 135.744px)` at the base and `136.244px` at the tip. That is the fit offset logged in GAPS ("KIT-01 final"). `05-live-dark`, with the same viewport in both runs, is identical.
- The earlier reviewer's runs in `scratchpad/rev-PARTS-03/` (cap-base3 against cap-tip3, with their own property list) agree.
- **Gate pieces on the merged tree.**
  - Onto `e871684e`: `tsc --build` exits 0, and vitest on `packages/ui`, `nodes` and `inspectors` passes 402 of 402 tests (50 files).
  - Onto the previous tip `0b01e9b0`, with the Icon.tsx gap patched in the scratch copy only: `packages/canvas`, `domain` and `contracts` pass 2,337 of 2,337 (236 files). The two commits added to the epic since then do not touch these files, and no test of theirs queries a part attribute.
  - `oxlint --type-aware --deny-warnings` on the nine files exits 0.
