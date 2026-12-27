# Line C, main priority: installable themes

Proposed 2026-12-27 and revised the same day with the user's answers. This is a spec, not code.

- **Decided.** The user answered the six open questions of the first draft on 2026-12-27, and then added two requirements: five themes ship, and every plugin screen must work under each of them. §2 says what is decided and what is still a proposal.
- **Who builds it.** A new session implements Line C, themes first. It builds on the split contracts, which stay on branch `task/LINEC-CONTRACTS` (not reviewed, full gate not finished) until they land on `dev`.
- **Still needed from the user.** The descriptions of the five themes, and two calls that come with them (§12).

The user, 2026-12-27: *"I want to add the capability of supporting themes, where themes can totally change and mutate the UI, again this will be downloaded and installed by the user... the components need to be suitable for the themes and be able to mutate with them. I think this is hard to achieve... this work relies mostly on the UI front part, could be hard to implement but will be awesome to have the chance of ultra personalizing the product!"*

**The approach in six lines.**

1. A theme is a **pack**, a fourth kind of extension beside plugins and language packs. Its layers are data: no CSS, no selector, no URL and no code.
2. It changes the app in six data layers: tokens, assets, part styles, host-made alternatives, shell layout, and the graph and terminal. The host parses every value and writes the stylesheet itself. The alternatives include a second navigation (a top bar) and a second node card.
3. Components join through one **theme contract** (`definitions/theme-contract.json`): named tokens, parts, variants, states, slots and icons. A lint keeps every component on it, and every screen is converted now, in three milestones.
4. Trust surfaces always wear the built-in look, readability is checked before install, and the built-in theme is always one key press away.
5. A seventh layer, **raw CSS**, exists behind a developer switch. It is never on screen together with a trust dialog, it can load nothing from outside the app, and the safe theme never loads it.
6. **Five themes** ship as first-party packs, and one check draws every plugin view kind in every slot under each of them.

Sections 3 to 10 answer the nine questions of the brief in order. Section 11 lists the edits this needs in `AGENTS.md`, `DESIGN.md` and the plan. Section 13 is the summary.

---

## 1. What binds this design

### 1.1 The Line C rules (`docs/plan/LINE-C-SPLIT.md`, D-091 to D-094)

- The community builds extensions. We own the core and its interfaces.
- An extension installs from a folder or a file the user picks. There is no marketplace and nothing updates by itself.
- A third-party notice is confirmed before anything is installed.
- No extension code ever runs in the app.
- The folder layout with sibling repos (`prometheon/`, `plugins/`, `languages/`, `themes/`) is for development only. The core product finds extensions through its install path alone.
- Our dev build always shows the extensions. A dev-only script, `scripts/dev/sync-extensions.mjs`, installs every sibling plugin, language and theme through the public install API when dev starts, and again when a folder changed (§6.9).
- Plugins work with every theme. Five themes ship, and every plugin screen must look right and stay usable under each (§9.5).

### 1.2 Hard constraints that apply (`docs/plan/RULES.md`)

- **HC4:** "Minimalist design language, with room for user personalization." Themes are that room. The minimalist language becomes the default theme's.
- **HC6:** the package graph stays as it is. `ui` depends only on `contracts`; `nodes` and `inspectors` on `contracts` and `ui`; only `canvas` on all.
- **HC8:** `FLOW_DATA_DIR` holds app-level config only. An installed theme is app-level config.
- **AGENTS.md §4.4:** no Module Federation, no iframes, no UI code loaded at run time.

### 1.3 What the UI code looks like today

Measured on `dev` at `90c14e32`, test files left out.

| | `ui` | `nodes` | `inspectors` | `canvas` | Total |
|---|---|---|---|---|---|
| Source files (`.ts`, `.tsx`) | 39 | 44 | 40 | 233 | 356 |
| `className=` | 315 | 884 | 957 | 5,685 | 7,841 |
| Raw `<button>` | 15 | 30 | 19 | 223 | 287 |
| Card-like class recipes written by hand | 5 | 14 | 8 | 95 | 122 |
| `<Card>` primitive used | 0 | 1 | 1 | 5 | 7 |

What already helps:

- **Color is fully tokenized.** The gate allows no hex and no raw palette utility, and it finds none. A theme that changes the 43 color variables of `packages/canvas/src/styles.css` reaches every screen today.
- **The primitives are ours.** `@prometheon/ui` is hand-written: no Radix, no `cva`, and `cn()` is a plain join. Every element a primitive renders can carry a name.
- **Inline styles are positional.** 71 `style={…}` in 34 files, almost all `width`, `height`, `left` and `top`.
- **Elevation is named.** 129 uses of `shadow-card`, `shadow-raised`, `shadow-pop` and `shadow-primary`; 4 others.
- **Density and motion are already root attributes** (`data-density`, `data-motion`), and compact density already works by overriding `--spacing`.

What stands in the way:

- **Radius and font utilities are literals.** The tokens sit in `@theme inline`, so Tailwind 4.3.5 compiles `rounded-lg` to `border-radius: 8px` and `font-sans` to the font list. Checked by compiling: `bg-card` gives `var(--card)`, `p-4` gives `calc(var(--spacing) * 4)`, `text-xs` gives `var(--text-xs)`, but the 890 named radius uses and 567 font uses can't change at run time.
- **Small text is 1,016 pixel literals.** `text-[11px]` 756 times, `text-[10px]` 123, `text-[13px]` 84, `text-[9px]` 17, three half-pixel sizes 34, `text-[12px]` 2.
- **Nothing has a stable name.** Zero `data-part`, one `data-slot`, seven `data-state`. The 2,066 `data-testid` are for tests and are not a contract.
- **Most surfaces are class recipes, not primitives.** 122 hand-written cards against 7 `<Card>`; 36 hand-written popovers; 64 hand-written pills; 287 raw buttons against 626 `<Button>`; 215 raw `<input>` against 96 `<Input>`.
- **Icons are imported one by one.** 136 different `lucide-react` icons across 128 files, plus 42 inline `<svg>`.
- **A few literal colors remain in code.** `XtermLogViewer.buildTerminalPalette` (26 `rgb()` values), `IdenticonAvatar` (11 `oklch()`), one port shadow and four minimap values in `styles.css`. `agentCardExport.ts` has its own palette for the exported picture and stays as it is.
- **Graph styling lives in script.** Edge widths and dash patterns are numbers in `FlowCanvas.tsx` (7,328 lines) and `flows/FlowEdgeRenderers.tsx`.
- **Graph geometry is fixed in pure code.** Card sizes and gaps are constants in `packages/domain/src/flowEngineClass.ts`, `loopGroups.ts` and `pipelineLayout.ts`, and node positions are saved in flow files.
- **Host rules in `styles.css` are unlayered,** and so is the imported `@xyflow/react` stylesheet. An unlayered rule beats every layered one, so a theme rule could not override them.
- **No font is bundled** and the app page has **no Content-Security-Policy** (`crates/flow-tauri/tauri.conf.json` sets `csp: null`).

What the second navigation and the second node card meet:

- **The shell is small; the sidebar is not.** `FlowWorkbench.tsx` holds the shell in about 15 lines: a `flex h-screen` box around `<AppSidebar>` and `<main>`. It is the only `h-screen` in the UI, so a bar above `<main>` breaks no page height. `AppSidebar.tsx` is one 905-line component: the 8 primary pages, the plugin pages, the project switcher with its search, the saved flows, the plan meter and Stop everything, together with its own width, collapse and resize logic.
- **One node card frame.** `packages/nodes/src/NodeCardShell.tsx` (395 lines) draws the card of the five node plugins that use it, in three zoom tiers, with ports placed by percent on its edges. Card sizes are constants in `packages/domain/src/flowEngineClass.ts`: agent 212 by 96, input 204 by 84, gates 132 by 64 and 184 by 76.
- **Plugin screens are drawn by the core.** There are 12 declared view kinds (`table`, `key_value`, `cards`, `text`, `diff`, `trace` and `graph` today; `form`, `matrix`, `stack`, `runs` and `proposals` on `task/LINEC-CONTRACTS`) in 5 slots (`app_page`, `project_section`, `session_view_section`, `inspector_panel`, `agent_section`). The renderers are in `packages/inspectors/src/pluginViews/` and stay in the core.

---

## 2. Decisions

The numbers follow D-094 and are proposals until the orchestrator writes them into the plan's §5. The **Status** column says which choices the user made on 2026-12-27. Those are settled.

| ID | Decision | Status |
|---|---|---|
| D-095 | **Themes are a fourth home.** A theme is an installable pack in its own repo, `themes/<id>/`, beside `plugins/<id>/` and `languages/<lang>/`. It installs into `FLOW_DATA_DIR/themes/<id>/`. The product never reads a sibling folder. Only the dev script `scripts/dev/sync-extensions.mjs` does, and it installs through the public API. | Decided by the user (`LINE-C-SPLIT.md`). Amends D-091. |
| D-096 | **A theme's layers are data.** Tokens, packaged assets, part styles and choices among host-made alternatives. The host parses every value into a typed value and writes the stylesheet. Raw CSS is a separate, optional layer under D-104. | Decided by the user. Answer 4 changed it: the first draft allowed no CSS at all. |
| D-097 | **The theme contract is the public interface.** `definitions/theme-contract.json` names every token, part, variant, state, slot, icon and asset slot, with bounds. It is versioned, read by the daemon and the UI, and documented in `docs/THEMES.md`. | Proposed. |
| D-098 | **The theme paints; the host lays out.** A theme changes sizes only through bounded scales and by choosing host-made alternatives. Graph geometry does not change with a theme. | Proposed. |
| D-099 | **Protected surfaces, two levels.** *Locked* surfaces always wear the built-in theme. *Guarded* surfaces take the theme's colors and radius but not its fonts, part styles, decorations or alternatives. | Decided by the user (answer 3). |
| D-100 | **Readability is enforced, and there is always a way back.** Contrast and status distinctness are checked at install, and a pack under a floor is refused. The first apply asks "keep it?" and reverts on no answer. The built-in theme is reachable by a key, a URL and a launch flag. | Decided by the user (answer 2: refuse, don't warn). |
| D-101 | **The built-in look is a pack.** The two current looks become `definitions/themes/default/`, compiled by the same compiler as any theme. Trust surfaces and the safe theme wear it. | Proposed. |
| D-102 | **The setting is a pack id beside the mode.** `appearance.theme` keeps meaning light, dark or system. `appearance.theme_pack` names the pack. | Proposed. |
| D-103 | **Every screen is converted now, by ratchet.** All three milestones are current work. A lint counts what is not on the contract, per file, against a committed baseline that can only fall, and the sweep brings it to zero. The redesign later arrives as a new default theme on a fully converted app. | Decided by the user (answer 1). |
| D-104 | **Raw CSS, behind a developer switch.** A pack may carry one stylesheet of the author's own. It is used only while the switch is on and the person has confirmed that pack's raw CSS. It loads in the last cascade layer and can load nothing from outside the app. It is never on screen together with a locked surface or a confirmation dialog. It is never loaded at boot or by the safe theme. The readability checks still run on the token layer. | Decided by the user (answer 4, against the first draft's advice). §4.6 records the risk that is left. |
| D-105 | **Two structural alternatives in the first cut.** Besides mirroring and repositioning, a theme can choose a second navigation (a top bar) and a second node card (the banner card). Both are core code. | Decided by the user (answer 5). |
| D-106 | **Five themes ship, and plugins work under each.** The five are first-party packs. A tweak editor comes later. A core check draws every plugin view kind in every slot under each theme, and a plugin repo can run it on its own views. | Decided by the user (answer 6, and the two requirements added after it). Which five, and how they reach an install, are in §12. |

---

## 3. What a theme can change, in layers (question 1)

Each layer is optional. A theme that sets only a few colors is a valid theme. Layers 1 to 6 are data. Layer 7 is the author's own stylesheet, and it has rules of its own (§3.7 and §4.6).

| # | Layer | What the theme sets | How the host applies it |
|---|---|---|---|
| 1 | Tokens | Color, type, radius, density, control sizes, elevation, motion, effects | CSS variables on `:root[data-theme-pack="<id>"]` |
| 2 | Assets | Fonts, an icon set, pictures, one sound | Files the daemon serves; icons the host draws |
| 3 | Part styles | The paint of each named part, per variant and state, plus decorations | Rules the host writes for `[data-part="…"]` |
| 4 | Alternatives | Which host-made alternative fills a slot, for example the navigation and the node card | React picks the component by slot |
| 5 | Layout | The shell arrangement | Slots and data attributes on the shell |
| 6 | Graph and terminal | Edges, background pattern, port shape, terminal palette and cursor | A typed runtime object read by xyflow and xterm code |
| 7 | Raw CSS | One stylesheet written by the author | Loaded last, and only behind the developer switch |

### 3.1 Tokens

Every token has a type and bounds in the contract. Today's variable names are kept, so existing classes keep working.

- **Color, per mode.** The 43 that exist (`canvas`, `background`, `card`, `popover`, `sidebar`, `secondary`, `muted`, `accent`, `field`, `scrim`, their foregrounds, `border`, `border-strong`, `input`, `primary`, `primary-solid`, `ring`, six `status-*`, `destructive`, four `edge-*`, two `port-*`). New: `selection`, `scrollbar`, `minimap-mask`, `minimap-node`, ten `avatar-*`, and the terminal set (`term-background`, `term-foreground`, `term-cursor`, `term-selection`, `term-ansi-0` to `term-ansi-15`).
- **Type.** `font-sans`, `font-mono`, `font-heading`. The size steps: `text-4xs` (9), `text-3xs` (10), `text-2xs` (11), `text-xs` (12), `text-mid` (13), `text-sm` (14) and the larger Tailwind steps. Each step may move between 0.85 and 1.25 times its default and never below 9px. Weights 300 to 800. Tracking -0.05em to 0.12em.
- **Radius.** `radius-xs` to `radius-2xl`, 0 to 32px, and a new `radius-pill` for badges and chips. True circles (dots, avatars) stay circles.
- **Density.** The page spacing unit for Comfortable and for Compact, 0.2rem to 0.3rem. The user's Density setting still picks which.
- **Control sizes.** `control-height-xs`, `-sm`, `-md`, each within 20 to 44px.
- **Elevation.** `elevation-card`, `-raised`, `-pop`, `-primary`, `node-shadow`, `node-shadow-selected`. Each is a list of at most four shadows: offset within 32px, blur up to 64px, spread within 16px.
- **Motion.** `duration-fast` (0 to 400ms), `duration-slow` (0 to 800ms), and an easing from a fixed list or four bounded numbers.
- **Effects.** HUD blur (0 to 40px), the ambient wash (a typed gradient or none), the scrim (alpha 0.2 to 0.85, and it must darken).

A theme may also define its own tokens under `custom` (typed the same way) and use them in part styles. That is how a part style differs between light and dark without a second set of rules.

### 3.2 Assets

All assets are files inside the pack. The daemon serves them; nothing is fetched from anywhere else.

- **Fonts.** `woff2` only. A token names a font asset, a font the user already has installed, and a host fallback list (`system-sans`, `system-serif`, `system-mono`, `system-rounded`).
- **Icons.** An icon set replaces any of the icon names of the contract (the 136 `lucide` names in use today). An icon is path data in JSON, never an SVG file. The host draws it in its own `<svg>` with `currentColor`. A name the set lacks keeps the built-in icon.
- **Pictures.** PNG, JPEG, WebP and AVIF, still images only. They fill named slots: `backdrop.app`, `backdrop.canvas`, `backdrop.nav`, `brand.mark`, `empty.default`. A part style may also use a packaged picture as its fill or as a decoration.
- **Sound.** One slot, `notify`: the notification sound, which today is a synthesized beep in `packages/domain/src/desktopNotifications.ts`. It plays only where and when the app already plays a sound, and never when the user turned sound off. More slots are added only when something plays them.

### 3.3 Part styles

A **part** is a named building block: `button`, `card`, `dialog`, `nav-item`, `node-card`. The contract lists each part with its variants, sizes and states. A theme gives a part a style block for its base look, for a variant and for a state.

What a style block may set, all of it **paint**:

| Group | Properties | Bounds |
|---|---|---|
| Fill | `background`: a color, a gradient, or a packaged picture with fit, position and opacity | Gradients of at most 6 stops |
| Ink | `color`, `icon_color` | |
| Border | `width`, `style`, `color`, per side | 0 to 4px; solid, dashed, dotted, double, none |
| Shape | `radius` (a radius token, a number or `pill`), `corner` (`round`, `bevel`, `notch`, `scoop` with a size) | 0 to 32px; corner size 0 to 16px |
| Shadow | A list of shadows | As for elevation |
| Text | `font`, `weight`, `style`, `transform`, `tracking`, `decoration`, a text shadow | No font size per part |
| Effect | `backdrop_blur`, `backdrop_saturate`; `opacity` in the `disabled` state only | Opacity 0.35 to 1 |
| Motion | `transition` duration and easing; an `animation` from a fixed list (`pulse`, `shimmer`, `scan`) | Reduced motion always wins |
| Lift | `translate_y`, `scale` in `hover` and `active` | Within 4px; 0.96 to 1.04 |
| Decoration | Up to two layers, `before` and `after`: fill, picture, border, radius, inset, opacity, blend, animation | Inset within 8px |

A **decoration** is how a theme adds scanlines, corner brackets, a glow or a texture. The host draws it behind the part's content and makes it ignore the pointer, so it can never cover a label or catch a click.

What a style block can't express: `display`, `visibility`, `position`, `z-index`, width, height, margin, padding, gap, `overflow`, `pointer-events`, `content`, `filter`, a font size, a selector, an at-rule, `!important`, or a URL.

### 3.4 Alternatives and layout

Where a theme wants a different **structure**, it picks among alternatives the host provides. The contract calls each choice point a **slot**. The alternatives are core code, tested by the core. The community grows the list by contributing alternatives to the core.

The first cut has two kinds.

**Mirror and reposition** what exists:

| Slot | Alternatives |
|---|---|
| `nav.side` (sidebar only) | `left`, `right` |
| `inspector.side` | `right`, `left` |
| `palette.side` (flow editor) | `left`, `right` |
| `hud.position` | `bottom`, `top` |
| `toast.corner` | the four corners |
| `dialog.placement` | `center`, `top` |
| `page.align` | `center`, `left` |

**Two structural alternatives** (D-105):

| Slot | Alternatives | What the second one is |
|---|---|---|
| `nav.model` | `sidebar`, `topbar` | One bar above the main area, in place of the column beside it |
| `node.card` | `standard`, `banner` | The same card box, with its title row drawn as a band across the top |

**The top bar** (`nav.model: topbar`):

- From left to right: the brand mark, the pages as tabs, a **More** menu for the tabs that do not fit, the project button, the plan meter in its compact form, Stop everything and the footer actions.
- The project button shows the open project's name. It opens one panel that holds what the lower half of the sidebar holds today: the project list with its search and Open folder, each project's sessions and triggers, the agent library row and the saved flows.
- Nothing is lost and nothing is new. Both navigations draw the same sections, with the same actions and the same `data-testid` values, so a script that clicks `nav-item-flows` works under either.
- What only a sidebar has does not apply: collapse, width and resize. The shortcut that toggles the sidebar moves focus to the bar.
- The main area keeps its full height below the bar, because only the shell uses the window height (§1.3).

**The banner card** (`node.card: banner`):

- The box is the standard card's: the same width per node kind, the same minimum height in each of the three zoom tiers, and ports at the same places on its edges. The layout code in `packages/domain`, saved positions and `FlowCanvas.tsx` do not change (D-098).
- The title row becomes a band across the top of the card: kind icon, title, token count and status dot on a filled strip, with the run status also drawn as a 2px rule under it. The band takes the height that the title row and the card's top padding take today.
- The body and the footer keep their content and their order. Everything AGENTS.md §6.3 requires stays on the card: the Step, the output type, the status dot (pulsing only while Running), the In and Feeds chips and the Can talk chip.
- A part style can tell the two apart: the design is the variant of the part `node-card`, and the band is the part `node-header`.

The exact look of both is settled against the five themes (§7.2). The constraints above are what the tasks are held to.

Tabs as pills or underlines, status as a dot or a shape, and similar looks need no alternative: part styles cover them. Later candidates for the same mechanism are a dock, floating panels and vertical session tabs.

### 3.5 Graph canvas and terminal

- **Graph.** Background pattern (`dots`, `lines`, `cross`, `none`) with gap and size. Per edge kind (hand-off, loop back, talk line, conditional, next round, running): width, dash pattern, path shape (`bezier`, `smoothstep`, `step`, `straight`) and arrow. Port shape (`circle`, `square`, `diamond`). Node cards, Step frames, Loop frames, edge labels, the minimap and the controls are parts and take part styles.
- **Graph geometry stays the host's.** Card widths, estimated heights, paddings and gaps come from `packages/domain` and from saved positions. Inside the canvas the spacing unit, control sizes and type sizes are reset to the host's values. Font family and all paint still apply. The banner node card keeps the standard card's box (§3.4).
- **Terminal.** The palette comes from the `term-*` tokens; the host hands them to xterm as `#rrggbb`, the form it reads without a canvas. The theme also sets the font, font size (10 to 16px), line height, cursor style (`block`, `bar`, `underline`) and blink.

### 3.6 The ceiling, stated plainly

With its data layers a theme can change every color, typeface, corner, border, shadow, texture, icon, picture and motion in the app. It can move the navigation to a top bar, redraw node cards as banner cards, rearrange the shell among host-made arrangements, and restyle the graph and the terminal. It can't move one button to a new place, invent a widget, or resize one part alone. That ceiling rises when the core adds an alternative or a contract property, which is a minor version change. It is the price of components that are tested once and still work under any theme.

Raw CSS (§3.7) has no such ceiling and no such promise.

### 3.7 Raw CSS, the seventh layer

A pack may also carry one stylesheet written by its author, `raw.css`. It can say anything CSS can say about anything in the page. It is for a person who wants a result the data layers can't express and accepts what comes with it:

- It is off unless the developer switch is on and the person has confirmed that pack's raw CSS.
- It targets the app's markup and class names, which are not an interface. Only the `data-part` names are stable. It can break at any update, and no report can say so beforehand.
- The five first-party themes do not use it. If one of them needs it, that is a gap in the contract to close.

§4.6 holds its rules and the risk that remains.

---

## 4. Safety model (question 2)

### 4.1 The choice

| Option | Expressive | Safe | Survives a core update | Where it stands |
|---|---|---|---|---|
| A. Tokens only | Low | Yes | Yes | Too little for "totally change" |
| B. The author's CSS | Highest | No: selectors reach everything, and a checker and a browser never parse alike | No: the markup and class names become the interface | **Allowed as an extra layer behind a developer switch** (user, answer 4). See §4.6 |
| C. **A data manifest the host compiles** | High | Yes, by construction | Yes: names are the interface | **The format.** See §4.2 to §4.5 |

The rule that makes C safe: **every value is parsed into a typed value and written back by the host.** A color is read into numbers and written from numbers. A length is a number with a bound. A selector is built by the host from contract names. A URL is built by the host from an asset's hash. The only text of the author's that reaches a compiled stylesheet is the name of a locally installed font, limited to letters, digits, spaces, `-` and `_`, and always quoted. The pack's name, author and description are drawn as text.

Sections 4.2 to 4.5 describe a theme's data layers. They hold for every theme, and they are all that applies to a theme without raw CSS.

### 4.2 What each threat meets

This table is about a theme's data layers. What raw CSS meets is in §4.6.

| Threat | Answer |
|---|---|
| Loading a remote URL (a privacy leak) | A theme can't write a URL. Assets are packaged and served by hash from `/api/themes/<id>/assets/`. As a second wall, the app page gets a Content-Security-Policy that allows pictures, fonts and media from its own origin only. |
| Hiding or covering a control | No property that hides, moves or stacks exists in the style language. Decorations sit behind content and ignore the pointer. |
| Spoofing a trust surface | Locked surfaces ignore the theme, and their confirm buttons arm late (§4.3). |
| A font that draws other words (glyph substitution) | Locked and guarded surfaces use the host's fonts. |
| Unreadable text | Contrast floors at install (§4.4). Type sizes have a lower bound. |
| Making danger look safe | The status signals must stay distinct (§4.4). Status shapes (`StatusIndicator`) are the host's and stay. |
| Losing the focus ring | The host writes the focus rule itself, after the theme's rules. The theme sets only its color, which must reach 3:1. |
| Motion that can't be stopped | Animations come from a fixed list, pictures are still images, and the reduced-motion rules are `!important` rules of the host in the first cascade layer (§5.3). The compiler never writes `!important`. |
| A script in an asset | No SVG files. Icons are path data checked against the path grammar. Every asset is checked by its first bytes and served with `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`. |
| A picture of a fake dialog | A picture can show anything but takes no input and no click. The app never asks for a credential, so there is nothing to ask for. The notice says a theme changes pictures. |
| A huge or deeply nested pack | Size caps on every file, on counts and on the compiled stylesheet (§6.5). |
| A secret in a pack | The same scan as every imported definition (`definitions/secret-patterns.json`). |
| The app made unusable | Keep-or-revert on first apply, and the safe theme (§4.5). |

### 4.3 Protected surfaces

A component marks a protected subtree with `<Protected level="locked">` or `level="guarded"` from `@prometheon/ui`. The compiled rules of every theme leave those subtrees out.

**Locked: always the built-in theme, in the current light or dark mode.**

- The third-party notices: plugin (`packages/canvas/src/settings/PluginTrustReview.tsx`, `PluginInstallDialog.tsx`, `PluginUpdateDialog.tsx`), language pack and theme pack.
- The raw CSS warning of the developer switch and each pack's raw CSS notice (§4.6).
- Plugin grant prompts and definition change proposals (Line C step 2).
- The execution disclaimer (`packages/canvas/src/trust/ExecutionDisclaimerPanel.tsx`).
- The theme's own keep-or-revert bar, the dialog that ends a raw CSS trial, and the safe-theme banner.

**Guarded: the theme's colors and radius, the host's fonts, no part styles, decorations or alternatives.**

- Destructive confirmations: `AlertDialog` in `packages/ui/src/ShadcnOverlays.tsx`, `settings/DeleteImpactDialog.tsx`, `settings/ProjectRecordsChoice.tsx`.
- Errors and refusals: `ErrorBanner`, `ErrorBoundary`, `FieldErrorText` (where a refused secret is named).
- Human decisions: `session/AnswerGatePanel.tsx`, `session/TurnGateBanner.tsx`, emergency stop.
- State strips: `ConnectionStatusStrip.tsx`, `RecoveryBannerStrip.tsx`, `components/LimitHoldStrip.tsx`, `NotificationPrompt.tsx`.

The contract lists these files with their level. The lint fails when a listed file stops rendering `<Protected>`.

**A locked confirm button arms late.** In a locked dialog the confirming button ignores clicks and key presses for its first 800 ms, and the focus starts on Cancel. A click that was already on its way when the dialog appeared confirms nothing. This holds under every theme.

**Under raw CSS,** a locked surface and every `AlertDialog` also switch the raw stylesheet off for as long as they are on screen (§4.6).

Why two levels: the app has about 90 dialogs and drawers (31 `Dialog`, 29 `AlertDialog`, 31 `DrawerShell`). If every confirmation looked built-in, a themed app would look half themed. If the install notice looked themed, a theme could dress it up.

### 4.4 Readability floors, checked at install

The checks are pure functions in `flow-engine`, the same ones the `theme check` command runs. They run per mode, with translucent colors laid over the surface they sit on.

- **Text pairs, 4.5:1.** The 15 pairs of `packages/ui/src/themeTokens.test.ts` (foreground on background, on canvas, on card; muted text on its four surfaces; each filled control's label), plus terminal text on the terminal background.
- **Signals, 3:1.** Each status signal and the focus ring on background, card and popover. Terminal colors 1 to 7 and 9 to 15 on the terminal background.
- **Distinct signals.** Running, success, warning and error must differ from each other by a minimum OKLab distance, and so must destructive and success.
- **Pictures behind text.** A backdrop picture has an opacity cap of 0.5. Contrast is computed against the darkest and the lightest the backdrop could be at that opacity.

The exact pair list and distances are fixed in task THEMECONTRACT-05 so that the built-in theme passes with today's values. A pack under a floor is **refused**, with the mode, the pair and the ratio named. It is not installed with a warning (the user's answer 2).

A pack that carries raw CSS is checked the same way, on its tokens. What its raw CSS then does to readability can't be checked (§4.6).

### 4.5 Preview, keep-or-revert, and the safe theme

1. **Preview before install.** The install dialog shows the notice, the report and a **specimen**: one panel with every part in every variant, drawn with the theme's data layers in a scoped subtree, in light and in dark. Nothing is written.
2. **Keep or revert.** The first time a pack version is applied, a locked bar asks "Keep this theme?" and counts down 15 seconds. No answer puts the previous theme back. A pack whose raw CSS is in use gets a trial instead (§4.6).
3. **The safe theme.** Any of these shows the built-in theme at once, with no pack stylesheet and no raw CSS, and changes no setting:
   - a key combination that works even while typing (proposed `Mod+Alt+Shift+0`; checked against browsers and the three systems when built);
   - `?theme=safe` in the address, read by the boot script before first paint;
   - `--safe-theme` on the desktop app, which opens the window with that address.

   A locked banner says the safe theme is on. It offers "Use my theme again", "Use my theme without its raw CSS" when the theme has any, and "Remove the theme".
4. **A reset from outside the app.** `flow-daemon theme reset` clears `appearance.theme_pack` and turns the raw CSS switch off.
5. **A pack that stops passing** after a core update is listed with its reason and not applied. The app shows the built-in theme.

### 4.6 Raw CSS behind a developer switch

The user decided this against the first draft's advice. So this section is built to make raw CSS as safe as it can be, and it ends with what is still not safe.

**What raw CSS is here:** text the host does not understand, applied to the whole page. The host can't make it harmless by checking it. So nothing below depends on the host reading the CSS correctly. Each rule depends on something the author's text can't reach: a setting, the browser's own loading policy, the order of cascade layers, or the stylesheet being switched off.

#### Two keys

1. **The developer switch.** `appearance.raw_theme_css`, off by default, shown as **Settings → Appearance → Raw theme CSS (developer)**. Turning it on opens a locked warning (wording below). Turning it off drops raw CSS from every pack at once.
2. **Consent per pack version.** A pack's raw CSS is used only after the person has confirmed the notice that names it. A pack installed while the switch was off keeps its raw CSS unused, and turning the switch on later does not start it. Appearance then offers "Use its raw CSS…" for that pack, which shows the same notice. A new version of the pack asks again.

With the switch off, a pack that carries raw CSS still installs. Its data layers work. The notice says the raw CSS is there and is not used, and the report repeats it.

#### How it is loaded

- **After the app is up, never before.** The boot script never loads raw CSS, and the first-paint copy in `localStorage` never holds it. The theme runtime adds it once the app has read its settings. A raw theme therefore shows its data layers first and its raw layer a moment later.
- **Never in the safe theme.** The key, `?theme=safe` and `--safe-theme` all lead to a page with no raw CSS, because only the runtime can load it and the runtime does not load it there.
- **As a file of its own, in the last cascade layer.** The runtime adds one `<style>` whose whole content is `@import url("<daemon>/api/themes/<id>/raw/<hash>.css") layer(pm-raw);`. The browser then puts the whole file into the layer `pm-raw`. The host never wraps or rewrites the author's text, so there is no brace to close early. An `@layer` inside the file becomes a sublayer of `pm-raw` and can't name a layer of the host.
- **No preview.** The specimen shows the data layers only. The trial below is the preview of the raw layer.

#### What the layer order gives

The app declares its layers once, before anything else: `pm-guard, theme, base, components, utilities, vendor, host, pm-pack, pm-raw`. The host keeps no rule of its own outside a layer.

| The author writes | It beats | It loses to |
|---|---|---|
| A normal declaration | Every normal declaration of the host and of the theme's data layers, whatever their specificity | Inline styles (the graph's node positions), and every `!important` of the host |
| An `!important` declaration | The above, and inline styles | Every `!important` in an earlier layer. `pm-guard` is the first layer, so nothing the author writes beats it |

- `pm-guard` holds only `!important` declarations: the reduced-motion rules and the node chrome resets, which are unlayered `!important` rules today. They move there because, among `!important` declarations, an earlier layer wins and an unlayered one loses to them all.
- So **reduced motion still wins** under raw CSS.
- `!important` is allowed in raw CSS. Forbidding it would protect nothing that the next rule does not protect better.

#### Trust surfaces: raw CSS is off while one is on screen

The rule: **raw CSS and a locked surface are never in the page at the same time.** The same holds for confirmation dialogs (`AlertDialog`).

- `<Protected level="locked">` and `AlertDialogContent` ask the theme runtime to suspend raw CSS. The runtime disables the raw stylesheet, and only then does the surface put its content into the page. When the last such surface is gone, the runtime enables the stylesheet again.
- While it is suspended, nothing of the author's applies anywhere. It can't restyle the surface, hide it, cover it, draw words over it or move the page under it. What is left is the theme's data layers, which already leave locked surfaces alone (§4.3).
- This does not depend on which selectors or properties the CSS uses, on `!important`, or on any list of ours being complete.
- The person sees the app drop to its look without raw CSS for as long as the dialog is open. That flip is deliberate. It is also how to tell a real dialog from a drawn one.
- While a pack's raw CSS is in use, a confirmation dialog also arms its confirming button late, as a locked dialog always does (§4.3). A double click that raw CSS invited can't confirm a delete.
- Guarded surfaces that sit inside a page (error banners, field errors, review gates, the connection strip) do not suspend raw CSS. They are on screen too often for that. Raw CSS can restyle them, and the risk list says so.

**Why the stylesheet is switched off, and the surface is not guarded by the cascade.** Two other designs were worked out and set aside:

- *Guard rules in the first layer.* `!important` rules in `pm-guard` can pin every property of a locked subtree, and raw CSS can't beat them. They protect the surface's own elements. They do not stop a rule on an ancestor (`html { display: none }`, an opacity, a transform), or another element drawn over the surface (a fixed box, a pseudo-element with a high `z-index`). Covering those means listing every way CSS can hide or cover, and such a list is never complete.
- *A shadow tree in the top layer.* Drawing locked surfaces in a shadow tree inside a modal `<dialog>` keeps outside selectors out and puts the surface above everything else. It still inherits through its host element, a `display: none` on an ancestor still removes it, and it needs the app's stylesheet a second time inside the shadow tree.

Switching the stylesheet off needs no list.

**The first use of a pack's raw CSS is a trial, not a bar.** The keep-or-revert bar can't be locked and also be on screen with raw CSS. So:

1. The theme is applied with its raw CSS for 15 seconds, with no host bar. The person looks around.
2. Raw CSS is suspended and a locked dialog asks: **Keep it**, **Use it without its raw CSS**, or **Go back**.
3. No answer within 30 seconds goes back.

The safe-theme key ends the trial at once.

#### Remote loads stay blocked, whatever the CSS says

- **The wall is the page's Content-Security-Policy.** The browser enforces it on every load a stylesheet can start: `img-src 'self' data: blob:`, `font-src 'self' data:`, `media-src 'self' blob:`, `style-src 'self' 'unsafe-inline'`, `object-src 'none'`. A picture, a cursor, a font or an `@import` from anywhere else is not fetched. The daemon sends the header with the app page, and the desktop app loads that same page from the daemon. Its fallback page gets the same policy through `tauri.conf.json`. The Vite dev server sends the same policy with the dev daemon's address added.
- **The static check is a courtesy.** At install the daemon reads the file as CSS tokens, with escapes resolved as the CSS Syntax specification says, and refuses it with the line named when it holds:
  - a construct that takes an address: `url()`, `src()`, a string inside `image-set()` or `image()`, `@import`, `@font-face`, `@namespace`;
  - something not well formed: an unclosed block, string or comment;
  - more than 256 KiB.
- **Raw CSS needs no address.** The host declares one variable per packaged picture (`--asset-<id>`) and one font family per packaged font (`asset-<id>`). The author writes `background-image: var(--asset-grid)` and `font-family: "asset-mono"`.
- **Inside the app's own address, the worst a stylesheet can cause is a GET.** A GET never changes state and never starts a process (AGENTS.md §3.4). That rule now also protects against themes, and a route that broke it would be a hole.

#### What still runs

- Every check of the data layers, with the contrast floors on the tokens. A raw theme whose tokens are unreadable is refused like any other.
- The asset checks, the size caps and the secret scan, which also read `raw.css`.
- Diagnostics says whether the switch is on and which pack is using raw CSS, so a problem report shows that the screen is not Prometheon's.

#### The wording

The developer switch, in a locked dialog:

> **Allow raw CSS in themes?**
>
> Raw CSS lets a theme change anything on screen, not only what Prometheon's theme format allows. Prometheon can't check it.
>
> With raw CSS, a theme can hide, move or cover any part of the app, and change what a button or a message says. It can also break after any update.
>
> It still can't run programs, read your files or use the network. Install notices and delete confirmations are always shown without it.
>
> Turn this on only for themes you wrote, or whose CSS you have read. To get out at any time, press **{keys}**.
>
> [Cancel] [Allow raw CSS]

The extra block in a pack's notice (§6.8) while the switch is on:

> **This theme carries raw CSS ({size}).** Prometheon has not checked it and can't. It can change anything on screen, including what buttons and messages say.
>
> [Show the CSS]
>
> ☐ I have read this CSS, or I trust its author.

"Show the CSS" shows the file as plain text inside the locked dialog. While the switch is off the block is one line: "This theme also carries raw CSS. It is not used: raw CSS is off in Settings."

#### The risk that is left

Stated plainly, for the plan and for `docs/THEMES.md`:

1. **Everything that is not a locked surface or a confirmation dialog can lie.** Raw CSS can restyle, hide, move or cover any ordinary control, error message, status dot or review gate, and can put its own words on them. A "Delete" button can read "Open". The honest confirmation that follows is the only check. Actions without a confirmation have none: those the person turned off in Settings, starting a run, answering a gate.
2. **It can draw a fake.** A convincing notice, banner or dialog can be drawn while no real one is open. A drawing takes no input, and a real notice or confirmation always arrives without raw CSS and with its confirm button armed late. A person can still be led to a first click on a real control they did not mean to press.
3. **Readability is no longer guaranteed.** The contrast floors, the lower bound on type size, the focus ring and the distinct status colors are checked on the tokens. Raw CSS can undo each of them. Reduced motion is the one that still holds.
4. **One wall against remote loads.** If the policy is wrong, or a WebView does not enforce it, a stylesheet can fetch from anywhere, and it can send out what it reads in the page one request at a time. The static check lowers the odds and does not replace the wall. Where the policy must allow loopback addresses (the dev server, and the desktop app's fallback page when the daemon serves no static files), a stylesheet can send GET requests to other programs listening on this computer. RAW-04 proves the wall in the capture browser. The desktop app on macOS and Linux draws with WebKit, where the same policy is standard but that test does not run.
5. **The suspension depends on `<Protected>`.** A new trust surface that is not mounted through it is exposed until the lint, a test or a review catches it.
6. **It can make the app unusable or slow.** The key works even with the whole page hidden. `?theme=safe`, the launch flag and `flow-daemon theme reset` do not need the page at all.
7. **It breaks without warning.** The compatibility report covers the data layers only.
8. **The two keys are settings, not locks.** A program that already runs as the user and can call the local API or write the settings file can turn the switch on and send the consent. The same reach installs a plugin, which runs programs.

A person who turns the switch on accepts 1 to 3 and 7. The tasks of FTR-RAW exist to keep 4 and 5 small and to prove 6.

---

## 5. The component contract (question 3)

### 5.1 The contract file

`definitions/theme-contract.json` is data, like `definitions/secret-patterns.json`. The daemon embeds it. `scripts/export-theme-contract.mjs` turns it into TypeScript unions in `packages/contracts/src/themeContract.generated.ts`, so a wrong part name is a compile error.

```json
{
  "contract_version": 1,
  "tokens": {
    "color": { "card": { "css": "--card", "role": "Elevated cards and node surfaces" } },
    "radius": { "lg": { "css": "--radius-lg", "min": 0, "max": 32, "default": 8 } }
  },
  "parts": {
    "button": {
      "variants": ["primary", "secondary", "outline", "danger", "ghost", "link"],
      "sizes": ["xs", "sm", "md", "icon", "icon-sm"],
      "states": ["hover", "active", "focus", "disabled", "pressed", "busy"],
      "decorable": true
    },
    "node-card": {
      "variants": ["standard", "banner"],
      "kinds": ["agent", "input", "loop", "gate", "start", "end", "subflow"],
      "states": ["selected", "running", "succeeded", "failed", "disabled"],
      "scope": "graph",
      "decorable": true
    }
  },
  "slots": {
    "nav.model": { "alternatives": ["sidebar", "topbar"], "default": "sidebar" },
    "nav.side": { "alternatives": ["left", "right"], "default": "left" },
    "node.card": { "alternatives": ["standard", "banner"], "default": "standard" }
  },
  "icons": ["home", "search", "trash-2"],
  "asset_slots": { "images": ["backdrop.app", "backdrop.canvas", "brand.mark"], "sounds": ["notify"] },
  "protected": { "packages/canvas/src/settings/PluginTrustReview.tsx": "locked" },
  "aliases": {}
}
```

The first contract holds about 75 parts:

- **Shell:** `app-backdrop`, `nav`, `nav-header`, `nav-item`, `nav-section-label`, `page`, `page-header`, `page-title`, `section-heading`, `toolbar`, `hud`.
- **Surfaces:** `card`, `card-header`, `panel`, `well`, `popover`, `menu`, `menu-item`, `dialog`, `drawer`, `tooltip`, `toast`, `scrim`.
- **Controls:** `button`, `field`, `field-label`, `toggle-group`, `toggle-item`, `tabs`, `tab`, `checkbox`, `radio`, `link`, `row`, `chip`.
- **Data:** `badge`, `pill`, `kbd`, `stat`, `separator`, `skeleton`, `empty`, `alert`, `progress`, `avatar`, `status`, `token-chip`, `port-pill`, `code`, `table`, `table-row`, `table-cell`.
- **Graph:** `graph-canvas`, `node-card`, `node-header`, `node-footer`, `step-frame`, `loop-frame`, `port`, `edge-label`, `minimap`, `graph-controls`, `step-rail`, `step-rail-node`.
- **Session:** `turn-line`, `turn-node`, `board-column`, `board-card`, `timeline-item`, `chat-bubble`, `diff-line`.
- **Plugin views:** `plugin-surface`, `view-heading`, `matrix-cell`. Everything else a declared view draws is one of the parts above.
- **Terminal:** `terminal`.

`nav` has the variants `sidebar` and `topbar`, and `node-card` the variants `standard` and `banner`, so a part style can differ between the two navigations and between the two cards.

**How the contract changes.** Inside one `contract_version`, names are only added. A renamed name keeps an entry in `aliases`. Removing a name raises `contract_version`. A theme written for another version still loads: names the core does not know are reported and ignored, and everything the theme does not set keeps the built-in value. A theme is never broken by a core update. It can only lose some of its styling, and the report says which.

### 5.2 The rules every component follows

| # | Rule |
|---|---|
| C1 | **Paint comes from tokens.** No hex, no `oklch()` or `rgb()` literal, no raw palette utility, no `dark:` (today's rule, widened to script). |
| C2 | **No arbitrary value for a themable property.** Type size, radius, shadow, font, color, tracking, duration and easing use named steps. Arbitrary values stay allowed for layout (`w-[212px]`, `max-h-[85vh]`, `grid-cols-[…]`). |
| C3 | **Every building block is a part.** The root of each primitive, each interactive element and each surface carries `{...part('name', facets)}`. |
| C4 | **Variants and states are attributes.** `part()` writes `data-part`, `data-variant`, `data-size`, `data-tone`, `data-kind` and `data-state`. A state the browser knows uses it (`:hover`, `:focus-visible`, `:disabled`, `aria-selected`, `aria-invalid`, `aria-expanded`, `aria-pressed`). Run status uses `data-status`. |
| C5 | **Icons go through `<Icon name="…">`.** No import from `lucide-react` outside `packages/ui/src/theming/Icon.tsx`. |
| C6 | **Structure choices go through `useThemeSlot('name')`,** switched exhaustively with `satisfies never`. |
| C7 | **No component assumes a side or a navigation.** The side of the navigation, inspector and palette is read from the shell, and no page assumes that a sidebar exists. |
| C8 | **A decorable part leaves `::before` and `::after` free** and is `relative isolate`. |
| C9 | **Text containers bend.** They truncate or wrap at any font and at type sizes up to 1.25 times the default. Fixed heights around text are for the graph only. |
| C10 | **Trust and decision surfaces are wrapped in `<Protected>`.** A locked surface reaches the page no other way, because `<Protected>` is also what switches raw CSS off (§4.6). |
| C11 | **Script-drawn visuals read the theme runtime.** xterm, xyflow props and SVG drawn from script use `useThemeRuntime()`, `currentColor` or `var(--token)`. |
| C12 | **Every primitive has a specimen entry** that shows each variant and state. |

The API, all in `@prometheon/ui` (`packages/ui/src/theming/`):

```tsx
// Typed against the generated contract: an unknown part or variant is a compile error.
part('button', { variant: 'primary', size: 'md' })
// -> { 'data-part': 'button', 'data-variant': 'primary', 'data-size': 'md' }

<Icon name="trash-2" className="size-3.5" />      // the built-in icon, or the theme's
const nav = useThemeSlot('nav.model');            // 'sidebar' | 'topbar'
const { terminal, graph } = useThemeRuntime();    // typed values for xterm and xyflow
<Protected level="locked">…</Protected>
```

A primitive after conversion (its classes do not change):

```tsx
// packages/ui/src/Button.tsx
<button {...part('button', { variant, size })} className={cn(BASE, getVariantClasses(variant), getSizeClasses(size), className)}>
```

A hand-written surface after conversion (tagged in place, classes unchanged, test ids unchanged):

```tsx
<div {...part('card')} className="rounded-lg border border-border bg-card p-4 shadow-card">
```

What the host writes for a theme that styles those two parts:

```css
@layer pm-pack {
  :root[data-theme-pack="phosphor"] [data-part="card"]:not(:where([data-protected], [data-protected] *)) {
    border-width: 1px; border-color: color-mix(in oklab, var(--primary) 35%, transparent);
  }
  :root[data-theme-pack="phosphor"] [data-part="button"][data-variant="primary"]:not(:where([data-protected], [data-protected] *)):hover {
    box-shadow: 0 0 16px 0 var(--x-glow);
  }
  /* written by the host for every theme, after the theme's rules */
  :root[data-theme-pack="phosphor"] [data-part]:focus-visible { outline: 2px solid var(--ring); outline-offset: 2px; }
}
```

### 5.3 The stylesheet, restructured once

Two tasks change `packages/canvas/src/styles.css` so a theme can win where it should and never where it should not: TOKENS-01 does step 1, TOKENS-03 does steps 2 to 4.

1. **Tokens become run-time variables.** Radius, fonts and the new type steps move out of `@theme inline`, so `rounded-lg` compiles to `var(--radius-lg)` and `font-mono` to `var(--font-mono)`. No component changes for the 890 radius uses and 567 font uses.
2. **The built-in values move to a generated file.** `packages/canvas/src/theme.generated.css` is the compiled default pack (§7), committed, with a staleness check. Its selectors are `:root, [data-protected="locked"]` for light and `.dark, .dark [data-protected="locked"]` for dark. That one rule is what locks a surface: it sets every token again on the protected element. A second rule sets only the font tokens again on `[data-protected="guarded"]`.
3. **Layers are declared in order:** `pm-guard, theme, base, components, utilities, vendor, host, pm-pack, pm-raw`. The `@xyflow/react` and xterm stylesheets go into `vendor`. Today's host rules (`.react-flow__*`, `.prometheon-*`) go into `host`. A theme's compiled rules arrive in `pm-pack` and so beat utilities and host rules. A pack's raw CSS, when it is used, arrives in `pm-raw`. No host rule stays outside a layer.
4. **Guards move to the first layer.** The reduced-motion rules and the node chrome resets are `!important` rules outside any layer today. They move into `pm-guard`, which holds nothing else. Among `!important` declarations the earliest layer wins, so nothing a theme carries can beat them: the compiler never writes `!important`, and raw CSS sits in the last layer (§4.6).

The risk in step 3 is a host rule that today loses to a vendor rule by specificity and starts winning. The acceptance is zero visual change, proven by comparing computed styles on Home, Settings, the flow editor and a session before and after.

### 5.4 The size of the conversion

| Work | Size | Kind |
|---|---|---|
| Radius and fonts become themable | 0 component edits | Stylesheet only (TOKENS-01, TOKENS-03) |
| Type sizes: `text-[Npx]` to named steps | 1,016 replacements in about 200 files | Codemod (TOKENS-02); the 34 half-pixel uses round by half a pixel |
| Bare `rounded` and 8 literal radii | 70 replacements | Same codemod; `rounded` is 4px, the same as `rounded-sm` |
| Literal colors in script and in the stylesheet | 3 files | By hand (TOKENS-01, PARTS-03, SKIN-04) |
| Primitives of `@prometheon/ui` get parts | 105 exported components; 25 of the 39 files need tags | By hand, with judgment (PARTS-02 to 04) |
| Icons through `<Icon>` | 128 files, 136 icon names | Codemod (SKIN-05) |
| Graph and terminal read the runtime | 9 files, two of them over 3,000 lines | By hand (SKIN-02 to 04) |
| Shell regions and slots | 6 files | By hand (SKIN-01) |
| Navigation: the sidebar split into sections, and the top bar | `AppSidebar.tsx` (905 lines) into 7 files; 2 new files | By hand (ALTS-01, ALTS-02) |
| Node card: a second frame | `NodeCardShell.tsx` (395 lines) into 4 files | By hand (ALTS-03) |
| Screens: tag controls and surfaces | About 210 files; about 580 raw controls and 700 surface recipes | By hand, by area (SWEEP-01 to 09) |
| Plugin view renderers and slot hosts | 2 renderer files today, more after Line C step 2; 2 host files | By hand (PLUGVIEW-01) |

Of the 356 source files, 240 need tags placed by hand. 17 of them are primitives (PARTS-02 to 04). 12 leave the core with the two plugins under D-094 (`packages/canvas/src/plugins/knowledge` and `prompt_lab`) and are not converted here. The other 211 are the sweep and the plugin view task: the declared-view renderers in `packages/inspectors/src/pluginViews/` are the host's and stay. 28 more files change by codemod alone and 88 are not touched.

**Tag, don't rewrite.** The sweep adds `part()` to the element that exists. It does not replace hand-written markup with primitives. That keeps every pixel and every `data-testid`. Rebuilding screens is the redesign's work, later, on an app that is already on the contract (§8).

**Whole-tree codemods need a quiet tree.** TOKENS-02 and SKIN-05 each touch more than a hundred files. Each runs alone on the four UI packages, after LANGUAGE is on `dev` (it touched 408 files), and merges the same day.

### 5.5 The lint that keeps components on the contract

One script, `scripts/theme-lint.mjs`, with no dependency. A Vitest test (`packages/ui/src/themeContract.test.ts`) and the gate's static checks both run it. It replaces the grep of `DESIGN.md` §6.

| Rule | What fails | Baseline |
|---|---|---|
| T1 | A color literal, a raw palette utility, `dark:`, `transition-all`, or an arbitrary value for a themable property | None: always zero |
| T2 | A raw `button`, `a`, `input`, `select`, `textarea` or `summary` outside `packages/ui/src` with no part | Per file, falls only |
| T3 | An element whose classes hold a surface fill (`bg-card`, `bg-popover`, `bg-sidebar`, `bg-field`, …) with a border, shadow or radius, and no part | Per file, falls only |
| T4 | A part, variant, slot or icon name not in the contract; a contract part no component uses | None |
| T5 | An import from `lucide-react` outside `Icon.tsx` | None, from SKIN-05 on |
| T6 | A file the contract lists as protected that does not render `<Protected>` | None |
| T7 | An inline `style` that sets a color, font, radius or shadow to a literal | None |

- The script reads JSX opening tags with a small brace-aware scanner, not a full parser. It sees the string literals inside a `className`. It does not see a class list kept in a constant elsewhere, so T3 is a floor and review covers the rest.
- The baselines live in `scripts/theme-lint-baseline/<area>.json`, one file per sweep area so parallel tasks do not collide. A count may fall and never rise. A new file starts at zero.
- When the last sweep task merges, the baselines are deleted and T2 and T3 are strict.

---

## 6. Pack format and lifecycle (question 4)

A theme pack is meant to feel like a language pack (`docs/LANGUAGES.md`): the same manifest fields, the same three sources, the same notice-then-confirm install, the same report, and the same `check` command.

### 6.1 The pack

```text
phosphor/
├── prometheon-theme.json      # the manifest: what the pack is, who made it, what it touches
├── theme.json                 # the theme: tokens, parts, slots, graph, terminal
├── icons.json                 # optional: the icon set
├── raw.css                    # optional: the author's own stylesheet (§4.6)
└── assets/
    ├── fonts/PhosphorMono.woff2
    ├── images/grid.webp
    └── sounds/blip.ogg
```

The same pack can be passed around as one file, `<id>.prometheon-theme-pack.json`, which holds the manifest, the theme, the icon set, the raw CSS as text and each asset as base64. That is the only archive form. There is no zip, as for language packs: no archive library and none of the bugs that come with unpacking. `flow-daemon theme pack <folder>` writes the file.

### 6.2 The manifest: `prometheon-theme.json`

```json
{
  "schema_version": 1,
  "id": "phosphor",
  "name": "Phosphor",
  "description": "A green terminal look with sharp corners.",
  "version": "1.0.0",
  "author": "Your name or group",
  "homepage": "https://example.org/phosphor",
  "license": "MIT",
  "core": { "min": "0.2.0", "max": "0.2.0" },
  "contract": 1,
  "modes": ["dark"],
  "theme": "theme.json",
  "icons": "icons.json",
  "touches": ["tokens", "fonts", "icons", "parts", "layout", "graph", "terminal", "images", "sounds"],
  "assets": [
    { "id": "mono", "kind": "font", "file": "assets/fonts/PhosphorMono.woff2", "weight": [400, 700] },
    { "id": "grid", "kind": "image", "file": "assets/images/grid.webp" },
    { "id": "blip", "kind": "sound", "file": "assets/sounds/blip.ogg" }
  ],
  "preview": "grid"
}
```

| Field | Required | Meaning |
|---|---|---|
| `schema_version` | Yes | `1`. The pack format. |
| `id` | Yes | `a-z`, digits and `-`, 2 to 40 characters, starting with a letter. It is the folder name once installed. `default`, `safe`, `system`, `light` and `dark` are taken. |
| `name`, `description` | Yes, No | Shown in the theme list and the notice, as text. |
| `version` | Yes | The pack's own version, `MAJOR.MINOR.PATCH`. |
| `author` | Yes | Who made it. Shown in the notice. Nobody checks it. |
| `homepage`, `license` | No | Shown as text. The app never opens or fetches the homepage. |
| `core.min`, `core.max` | Yes, No | The core versions the pack was written for, as for language packs. |
| `contract` | Yes | The `contract_version` the author wrote against. |
| `modes` | Yes | `["light"]`, `["dark"]` or both. |
| `theme`, `icons` | Yes, No | Plain file names beside the manifest. |
| `raw_css` | No | A plain file name beside the manifest: the pack's raw CSS (§4.6). A pack that has one lists `raw_css` in `touches`. |
| `touches` | Yes | What the pack changes. The host works the list out itself and refuses a manifest that says otherwise, so the notice is true. |
| `assets` | No | Each asset: an id, a kind, a path inside the pack. Fonts add `weight` and `style`. |
| `preview` | No | The id of a picture shown in the theme list. |

### 6.3 The theme: `theme.json`

```json
{
  "tokens": {
    "shared": {
      "radius": { "xs": 0, "sm": 0, "md": 2, "lg": 2, "xl": 4, "2xl": 4, "pill": 2 },
      "font": { "sans": { "asset": "mono", "fallback": "system-mono" }, "mono": { "local": ["JetBrains Mono"], "fallback": "system-mono" } },
      "motion": { "fast": 80, "slow": 160, "ease": "linear" }
    },
    "dark": {
      "color": {
        "canvas": "oklch(0.12 0.02 150)",
        "card": "oklch(0.17 0.03 150)",
        "foreground": "oklch(0.90 0.16 145)",
        "primary": "oklch(0.86 0.22 145)",
        "border": "{color.primary} / 0.22",
        "term-background": "{color.canvas}"
      },
      "elevation": { "card": [], "pop": [{ "blur": 24, "color": "{color.primary} / 0.25" }] },
      "custom": { "color": { "glow": "oklch(0.86 0.22 145 / 0.5)" } }
    }
  },
  "parts": {
    "card": { "base": { "border": { "width": 1, "color": "{color.primary} / 0.35" } } },
    "button": {
      "base": { "text": { "transform": "uppercase", "tracking": 0.06 } },
      "variant": {
        "primary": {
          "base": { "background": "{color.primary}", "color": "{color.canvas}" },
          "hover": { "shadow": [{ "blur": 16, "color": "{custom.glow}" }] }
        }
      }
    },
    "app-backdrop": { "base": { "decoration": { "after": { "image": "grid", "fit": "tile", "opacity": 0.08 } } } }
  },
  "slots": { "nav.model": "topbar", "node.card": "banner", "hud.position": "top" },
  "graph": {
    "background": { "pattern": "lines", "gap": 24 },
    "edges": { "handoff": { "path": "step", "width": 1.5 }, "talk": { "dash": [2, 4] } },
    "ports": { "shape": "square" }
  },
  "terminal": { "cursor": "block", "blink": true, "font_size": 13, "line_height": 1.3 },
  "sounds": { "notify": "blip" }
}
```

Value forms, each parsed and written back by the host:

- **Color:** `oklch(L C H)` or `oklch(L C H / A)`, `#rgb`, `#rrggbb`, `#rrggbbaa`, `transparent`, a reference `{color.<token>}` or `{custom.<name>}`, and a reference with an alpha, `{color.primary} / 0.22`.
- **Length:** a number, in the unit the property has, inside the property's bounds.
- **Shadow, gradient, font, picture:** objects with fixed fields, as in the example.
- **Icon:** in `icons.json`, a grid size, a style (`stroke` or `fill`), a stroke width, and per icon name a list of path strings checked against the SVG path grammar.

Whatever a theme leaves out keeps the built-in value. A theme is always laid over the default.

Raw CSS is not part of `theme.json`. It is the file the manifest names. It reaches the pack's pictures and fonts by the names the host gives them: `var(--asset-<id>)` and the font family `"asset-<id>"`.

### 6.4 Lifecycle

1. **Pick.** In **Settings → Appearance**, "Install a theme…" opens the host folder picker, or takes a single-file pack.
2. **Preview.** The app shows the notice, the report (what applies, what is unknown to this core and ignored, the contrast results, the assets and their sizes) and the specimen. Nothing is written.
3. **Confirm.** The pack is copied to `{FLOW_DATA_DIR}/themes/<id>/`: the manifest, the theme, the icon set, the raw CSS if it has one, the assets and `install.json` (when it was installed, the hash of the notice the user confirmed, the hash of the pack, and whether its raw CSS was confirmed). The compiled stylesheet is not stored: it is derived on read and cached in memory.
4. **List.** The theme appears in the picker with its name, author, version and modes.
5. **Apply.** Picking it saves `appearance.theme_pack` and switches the app at once. The first apply of a pack version asks keep-or-revert (§4.5), or runs the trial when its raw CSS is in use (§4.6).
6. **Update.** Installing a pack whose id is installed replaces it, after the notice, when the request says `replace`. The notice names what changed: the version, the author if it differs, and anything new in `touches`. A new version's raw CSS is not used until its own notice is confirmed. Nothing updates by itself.
7. **Uninstall.** Removing a pack deletes its folder. If it was the active theme, the app shows the built-in theme.

Diagnostics lists the installed themes (id, name, version, author, what each touches, which is active, whether the safe theme is on, whether raw CSS is on and which pack uses it), so a problem report shows when the look on screen is not Prometheon's.

### 6.5 Routes, command and limits

| Route | Body → answer |
|---|---|
| `GET /api/themes` | → the core version, the contract version, the built-in theme, the installed packs with compatibility and report. A read. |
| `POST /api/themes/preview` | A source → the manifest, compatibility, report, notice, `replaces_version`, `unchanged`, and the compiled theme for the specimen. Nothing is written. |
| `POST /api/themes` | The source, `confirmed_notice_hash`, `replace`, and the consent to its raw CSS when the person gave it → `201` the installed pack. |
| `GET /api/themes/{id}` | → the installed pack. |
| `GET /api/themes/{id}/compiled` | → the stylesheet, its hash, the fonts to preload, the runtime object, and the address of the raw CSS while it is in use. |
| `GET /api/themes/{id}/assets/{hash}.{ext}` | → the asset's bytes, immutable, `nosniff`, `Content-Security-Policy: sandbox`. |
| `PUT /api/themes/{id}/raw-css` | `use`, `confirmed_notice_hash` → the installed pack. Records or withdraws the consent to this pack version's raw CSS. Refused while the developer switch is off. |
| `GET /api/themes/{id}/raw/{hash}.css` | → the checked raw CSS, immutable, `nosniff`. `404` unless the switch is on and the consent is recorded. |
| `DELETE /api/themes/{id}` | → `204`. |

A source is `{ "kind": "folder", "path" }`, `{ "kind": "file", "path" }` or `{ "kind": "inline", "pack" }`, as for language packs. Applying a theme is the settings PATCH that exists; it has no route of its own.

```sh
flow-daemon theme check ./phosphor                    # the checks of install against this core's contract
flow-daemon theme check ./phosphor --strict           # also fail on any unknown or ignored entry
flow-daemon theme check ./phosphor --contract ./theme-contract.json   # against another core's contract
flow-daemon theme check ./phosphor --emit ./out       # also write the compiled stylesheet and runtime, to read
flow-daemon theme pack ./phosphor -o phosphor.prometheon-theme-pack.json
flow-daemon theme reset                               # back to the built-in theme, raw CSS off
```

`check` reads only the files named, binds no port and never touches `FLOW_DATA_DIR`. Exit codes as for `language check`: `0` passes, `1` refused, `2` bad usage.

Limits: manifest 16 KiB; `theme.json` 512 KiB; `icons.json` 1 MiB; a font 2 MiB; a picture 4 MiB; a sound 512 KiB (and playback stops at 5 seconds); raw CSS 256 KiB; 64 assets; 16 MiB a pack; 256 KiB of compiled stylesheet; 64 themes installed.

### 6.6 What is refused and what is reported

Refused, with nothing written, for what makes a pack unsafe or unreadable. Each refusal names the JSON path or the asset.

| Code | When |
|---|---|
| `unreadable`, `unsafe_id`, `builtin_theme`, `unsupported_schema_version`, `invalid_manifest`, `needs_newer_core` | As for language packs. |
| `too_large` | A cap of §6.5 is passed. |
| `invalid_value` | A value is not in one of the forms of §6.3. |
| `out_of_bounds` | A number is outside its bounds; the bounds are named. |
| `bad_asset` | Wrong first bytes for its kind, an animated picture, a link, a path outside the pack, an asset the manifest does not list. |
| `low_contrast`, `indistinct_status` | A floor of §4.4 is not met. |
| `touches_mismatch` | `touches` is not what the pack changes. |
| `secret_found` | A text looks like a credential. |
| `raw_css_invalid` | The raw CSS holds a construct that takes an address, is not well formed or is over its cap (§4.6). The line is named. |
| `raw_css_off` | A consent to raw CSS is sent while the developer switch is off. |
| `nothing_to_use` | Nothing in the pack is something this core can apply. |
| `notice_not_confirmed`, `already_installed`, `not_installed`, `too_many_packs` | As for language packs. |

Reported, and the pack installs: names this core does not know (ignored), names reached through an alias, how many entries of each layer apply, and whether the pack carries raw CSS, with its size and whether it is used. Compatibility comes from `core` exactly as for language packs (`compatible`, `outdated`, `needs_newer_core`).

### 6.7 The setting and a first paint with no flash

- `localStorage['prometheon.theme.v1']` and `appearance.theme` keep their meaning: the **mode**, `light`, `dark` or `system`. Nothing that reads them changes.
- New: `appearance.theme_pack` in `AppearancePreferences` (`crates/flow-contracts/src/preferences.rs`), optional. Missing or null means the built-in theme. The settings file wins, as for every setting (D-067).
- New: `appearance.raw_theme_css`, optional, off when missing. It is the developer switch of §4.6.
- New first-paint copy: `localStorage['prometheon.themepack.v1']`, the same pattern as `prometheon.prefs.v1`. It holds the pack id, its modes, the hash and text of the compiled stylesheet, the fonts to preload and the runtime object. It never holds raw CSS.
- A pack with one mode decides the mode while it is active. The mode toggle shows the other choices as unavailable. The saved mode is not changed, so going back to a two-mode theme restores it.
- `appearance.theme_pack` naming a pack that is not installed or not usable shows the built-in theme, and Appearance says why. The setting is kept.

The boot script in `packages/canvas/index.html` (it already sets the mode, density and motion before first paint) gains these steps:

1. If the address has `?theme=safe`, skip the rest.
2. Read the copy. Work out the mode: the pack's own if it has one mode, else the saved mode.
3. Set `data-theme-pack="<id>"` on the root element and put the stylesheet text into a `<style>` in `<head>`.
4. On any error, remove both and carry on with the built-in theme.

The boot script never loads raw CSS. The theme runtime adds it once the app is up (§4.6).

Once the app is up it asks the daemon for the active pack's hash, and it asks again when its window gets the focus. A different hash replaces the copy and the style, so a pack reinstalled from outside the app shows its new look. A pack that is gone clears them. Fonts load from the HTTP cache after the first visit; on the very first load the fallback font shows until the font arrives.

### 6.8 The notice

Lighter than a plugin's, because a theme is data. It is drawn in a locked surface. The wording goes into the English catalog (`packages/ui/src/i18n/en.ts`).

> **Install the theme "Phosphor"?**
>
> Made by **{author}**. Prometheon did not make it and has not reviewed it.
>
> It changes how the app looks and sounds: **colors, fonts, icons, layout, the graph, the terminal, pictures and one sound.**
>
> A theme is data, not a program. It can't run anything, read your files or use the network.
>
> If the app becomes hard to use, press **{keys}** to go back to the built-in look.
>
> Works in: **Dark only.** {n} of its settings are not known to this version and will be ignored.
>
> [Cancel] [Install]

A pack that carries raw CSS adds the block of §4.6 to this notice, right after the line that says a theme is data.

An update shows the same notice with what changed: "Update from 1.0.0 to 1.1.0. New in this version: sounds." and, when it applies, "The author changed from {a} to {b}."

### 6.9 Installing without a screen

A script installs a theme with the two calls the dialog makes. No route is special to it, and nothing is confirmed that the preview did not show.

1. `POST /api/themes/preview` with `{ "kind": "folder", "path": "<absolute path>" }`. The answer holds the notice and its hash, the report, `replaces_version` (the installed version of that id, if any) and `unchanged` (true when the installed pack has the same content).
2. Stop when `unchanged` is true.
3. `POST /api/themes` with the same source, the preview's notice hash as `confirmed_notice_hash`, and `replace: true` when the preview named a `replaces_version`.

No script can skip a check: a refused pack answers its code and the path, exactly as in the dialog.

What the dev script never does:

- **Apply a theme.** That is `appearance.theme_pack`, the person's choice in Settings.
- **Start raw CSS.** It sends no consent to raw CSS and never touches the developer switch. A sibling pack with raw CSS is installed with its raw CSS unused.

Whoever runs the script is the one confirming, so it prints what it installed and from which author.

**The dev build** uses this. `scripts/dev/sync-extensions.mjs` (dev-only, D-095) does these three steps for every folder under `../themes/` when dev starts, and again for a folder whose content changed. Plugins and language packs go the same way (`docs/PLUGINS.md` §6.12 and `docs/LANGUAGES.md` §7 on `task/LINEC-CONTRACTS`). A theme that is in use and is reinstalled shows its new look when the app's window next gets the focus (§6.7). The product itself has no code that reads `../themes`.

---

## 7. What ships (question 5)

### 7.1 In the core: one built-in theme

- **The built-in theme is to themes what English is to languages.** The two current looks, Machined Titanium and Carbon Graphite, become the light and dark modes of the pack `definitions/themes/default/` (`prometheon-theme.json` and `theme.json`). Its id is `default`. It can't be removed or replaced. Locked surfaces and the safe theme always wear it.
- **Written against the same contract.** The default pack goes through the same checks and the same compiler as any theme. `scripts/sync-default-theme.mjs` runs the compiler (the `compile-theme` program of `flow-engine`, as `scripts/verify-types.mjs` runs `export-types`) and writes `packages/canvas/src/theme.generated.css` and `packages/ui/src/theming/builtinRuntime.generated.ts` (the terminal palette, edge styles and slot defaults). Both are committed. Each carries a hash of its inputs and of its own body, so `--check` catches a stale or hand-edited file in the fast gate without Rust; with `--rust` it compiles again and compares.
- **What dogfooding means here.** The default pack holds every token value. The default *recipes* (which tokens a button uses) stay in the components' classes. Moving all paint out of the components would mean rewriting about 30,000 utility classes for no gain a theme author would see: part styles already override any recipe.
- **A test keeps it honest.** Compiling the default pack must give exactly the committed file, and the token table of `DESIGN.md` §3 is checked against `theme.json`.
- **A starting point in the core repo:** `docs/theme-template/`, a small pack that passes `theme check`, as `docs/plugin-template/` is for plugins.

### 7.2 Outside the core: five first-party themes

Five themes ship (D-106). The user describes them. Until then each is a task with its description open (§10.4, FTR-THEMES). The plan counts five packs. If today's look counts as one of the five (§12), four are packs and THEME-05 is dropped.

- **Each is a pack like anyone else's,** in its own repo under `themes/<id>/`, as Spanish is under `languages/es/`. It uses only the public format and gets no back door. `scripts/dev/sync-extensions.mjs` installs all five into every dev build.
- **Data layers only.** None of the five carries raw CSS. A look that can't be reached without it is a gap in the contract, and the fix goes into the core.
- **Together they exercise the whole contract:** both navigations, both node cards, every slot alternative, a packaged font, an icon set, pictures, the sound, part styles with decorations, graph and terminal settings, a one-mode pack and a two-mode pack. The checks of §9 report which of these no theme uses, and the `extreme` fixture covers what is left.
- **The first one built is the pilot.** It is finished before the other four start, so that what it finds missing in the contract is fixed once.
- **The earlier answer** (a high-contrast theme and one bold theme) is met if the five include them. If none of the five is a high-contrast theme, the fixtures still prove the readability checks.

What a description needs to say, so that a task can be written from it:

| Point | What to say |
|---|---|
| Name and id | The name shown, and a short id |
| Mood | One or two sentences, or reference pictures |
| Modes | Light, dark or both |
| Color | Surfaces, text, accent and the status colors |
| Type | Sans, mono and heading faces; packaged or already installed; larger or smaller than today |
| Shape and depth | Corners, borders, shadows, density |
| Icons | The built-in set, or its own |
| Navigation | Sidebar (left or right) or top bar |
| Node card | Standard or banner |
| Graph and terminal | Edges, background pattern and ports; terminal palette and cursor |
| Pictures and sound | Backdrops, the brand mark, the notification sound |

The core's gate tests the core and its fixture themes only. Each theme repo tests itself with `theme check --strict` and with the browser checks of §9.

---

## 8. Themes and the planned redesign (question 6)

**Decided: all three milestones are built now.** The app is fully on the contract before the redesign starts.

1. **Now:** the contract, the token foundation, the primitives, the pack plumbing, the shell with both navigations, the graph with both node cards, the terminal, and the sweep of every screen (M1, M2 and M3 of §10).
2. **The sweep tags in place.** It names the controls and surfaces that exist and does not rebuild them (§5.4). When it ends the lint is strict: an element that is off the contract fails the gate.
3. **The redesign later is a new default theme on a converted app.** Its visual language is written as `definitions/themes/default/` version 2, plus new primitives and new host-made alternatives where the structure changes. It is designed inside the contract, so everything it does a third-party theme can do too.
4. **A screen the redesign rebuilds stays at zero.** The strict lint holds it there. The cost the first draft wanted to avoid, touching those 210 files twice, is accepted. The second touch replaces markup that is already named, and it can't regress.
5. **`DESIGN.md` splits in two.**
   - **Part A, the theme contract:** what holds under any theme. Tokens only, parts and states, protected surfaces, the readability floors, the layout rules (one primary action per view, one visible action per row, progressive disclosure, keyboard discipline), `tabular-nums` on live numbers, graph geometry, and what both navigations and both node cards must show.
   - **Part B, the default theme:** Machined Titanium and Carbon Graphite as values and taste. The token table, the calm-surface rules, "no neon gradients", sentence-case headings. These bind the default theme and the core's own screens. They do not bind another theme.
6. **The redesign may raise `contract_version`.** If it renames or removes parts, themes written for version 1 still load through aliases and lose only what no longer exists. The five first-party themes are updated with it.

---

## 9. Testing (question 7)

The core tests the contract with fixtures. It does not test real themes or real plugins in its gate.

### 9.1 Fixtures

Themes, in `tests/fixtures/themes/`:

| Fixture | What it is | What it proves |
|---|---|---|
| `default` | The built-in pack | The compiler reproduces today's look |
| `sentinel` | Every token and every part set to a value seen nowhere else | Each token and part reaches the screen |
| `extreme` | Every bounded value at its limit, the largest fonts, every slot on its other alternative (top bar, banner card) | Layout holds at the edges of the bounds |
| `hostile/` | About 40 packs that each try one attack through the data layers: a URL in every string position, a broken-out declaration, `@import`, an escape sequence, a path outside the pack, a picture that is really SVG, an animated picture, a wrong font, a pack over each cap | Each is refused with the expected code |
| `raw-hostile/` | About 25 raw stylesheets that each try one thing: a remote picture, font or `@import` (plain, and spelled with escapes), hiding or covering a locked surface with `!important`, `html { display: none }`, drawn words over a confirm button, a fake notice, a transition that never ends | The static check refuses what it should, and the browser checks of §9.4 hold for the rest |

A plugin, in `tests/fixtures/plugins/view-gallery/`: one surface in each of the 5 slots, each showing all 12 view kinds, served by a small fake server.

### 9.2 Pure and daemon tests

**Rust, pure (`flow-engine`):**

- Table tests for every parser and every refusal.
- Golden files: each fixture's compiled stylesheet and runtime object, as `tests/fixtures/compiled-flows/` does for flows.
- An output check over every accepted fixture: no `url(` outside the theme's asset route, no `@import`, no `!important`, no `<`, every selector built from contract names.
- The contrast numbers match `packages/ui/src/themeTokens.test.ts` for today's pairs.
- The raw CSS check: every refusal of §4.6, with the escaped spellings.

**Daemon:** install, list, preview, replace and remove through the routes; `unchanged` and `replaces_version` in the preview; the notice hash; links refused; the asset headers; the page's policy header; the raw CSS route answering 404 without the switch or without consent; diagnostics; `theme check` exit codes.

### 9.3 Vitest (jsdom, 1440x900)

- The lint (`themeContract.test.ts`).
- `part()` and the generated types.
- The runtime store: apply, keep, revert on timeout (fake timers), the safe theme, a one-mode pack.
- Raw CSS in the store: never loaded by the boot script or in the safe theme; no enabled raw stylesheet while a locked surface or an `AlertDialog` is in the page; the trial and its dialog.
- The boot script, run against a fake `localStorage`.
- The Appearance section with a fake client: preview, notice, install, apply, remove, the developer switch and its warning.
- Protected surfaces render `<Protected>`, and a locked confirm button ignores a click in its first 800 ms.
- Both navigations expose the same pages and actions under the same test ids. Both node cards show the same content under the same test ids.

### 9.4 Browser checks of the core, one viewport, 1440x900

Through `scripts/orchestration/capture.sh` (headless browser, isolated daemon, fake CLIs). jsdom can't compute Tailwind styles, so these run in a real browser. They are milestone checks the orchestrator runs, not part of the per-task gate.

- **Reach.** With `sentinel` applied, the driver reads `getComputedStyle` of every part on the specimen and compares it with the sentinel values. This is a comparison of values, not of pixels.
- **Integrity.** With `extreme` applied, on Home, Settings, the flow editor and a session, under each of the four pairings of navigation and node card: nothing overflows the window, every interactive part is at least 24 by 24px, the focus ring shows, and a locked surface has the same computed styles as under the default theme.
- **Same boxes.** Every node of the fixture flow has the same width under both node cards and a height within the layout's overlap tolerance, in the three zoom tiers.
- **No change.** The four screens under `default` match the values captured before TOKENS-01.
- **The raw CSS walls.** For each stylesheet of `raw-hostile/`, loaded as a pack's raw CSS when the static check lets it through and otherwise put straight into the page by the driver, as if the check had missed it: no request leaves the app's address; a locked dialog opened under it has the built-in theme's computed styles and its confirm button is the top element at its own center; the safe address shows a page with no raw stylesheet; the key works with the whole page hidden.
- Screenshots of the fixtures are saved for a person to look at. They are not compared pixel by pixel.

### 9.5 Plugin views under every theme

Plugin screens are declared views that the core draws, so they inherit the theme. The core proves it, and a plugin repo can prove it for its own views, with one script:

```sh
node scripts/themed-views-check.mjs --themes <theme folder>... --plugin <plugin folder> [--out <folder>]
```

- **What it does.** It starts an isolated daemon and the built UI at 1440x900. It installs each theme and the plugin through the public install routes and turns the plugin on in a fixture project. Then, for each theme, it applies the theme and opens each of the plugin's surfaces.
- **The matrix.** Themes × slots (`app_page`, `project_section`, `session_view_section`, `inspector_panel`, `agent_section`) × the views each surface shows. When no theme given picks an alternative of `nav.model` or `node.card`, it adds one run with the `extreme` fixture, which picks them.
- **What it asserts for every view,** from computed styles in the real browser:
  - it is drawn: no error boundary, and no empty box where the view data has rows;
  - it fits: nothing overflows its slot or the window, and no text is cut without an ellipsis;
  - it reads: every run of text reaches 4.5:1 against what is painted behind it;
  - it works: every control is at least 24 by 24px, is the top element at its own center, takes focus and shows it;
  - it is on the contract: every part inside it carries the theme's values.
- **What it writes.** One JSON report, and one picture per theme and surface for a person to look at. It exits 1 when an assertion fails.
- **In the core,** `--plugin` is the `view-gallery` fixture, whose views carry awkward content: long words, a wide table, an empty list, an error. `--themes` is the fixture themes in the core's own runs and the five theme folders in the dev layout. That second run is acceptance 7 of `LINE-C-SPLIT.md`.
- **In a plugin repo,** `--plugin .` starts the plugin's real server and checks its real views. `docs/PLUGINS.md` says how. Knowledge and Prompt Lab run it against the five themes.

### 9.6 A theme repo's own validation

- `flow-daemon theme check . --strict`, the same checks as install.
- It keeps the `theme-contract.json` of the core version it targets, as a language repo keeps `en.json`, and passes it with `--contract`.
- `definitions/theme.schema.json`, a JSON Schema generated from the contract, gives completion and a structure check in an editor or in CI without the binary.
- The five first-party themes also pass the reach and integrity checks of §9.4 and the plugin view check of §9.5.

---

## 10. Task breakdown (question 8)

Proposed epic: **EPC-025 Themes**, branch `epic/EPC-025-themes`. The orchestrator gives the final ids and inserts the rows. 57 tasks in 12 features. All of it is current work (D-103).

### 10.1 Where it sits in Line C

- **A new session implements it.** It starts from `STATUS.md`, `docs/plan/RULES.md` and this file. The split contracts are on branch `task/LINEC-CONTRACTS` until they land on `dev`.
- **After LINEC-CONTRACTS lands.** THEMECONTRACT-01 builds on its pack types. The types both kinds share move to `crates/flow-contracts/src/packs.rs` (core range, compatibility, install record, the three sources, `replaces_version` and `unchanged` in a preview) while they are still unmerged and cheap to move.
- **After LANGUAGE is on `dev`, for every UI task.** LANGUAGE touched 408 files, among them the primitives and `packages/canvas/index.html`. The contract, engine and daemon tasks need only LINEC-CONTRACTS.
- **One task writes the strings.** THEMEPACK-04 puts every string of this work into `packages/ui/src/i18n/en.ts`. Later tasks only use the keys, so parallel tasks do not meet in that file.
- **Beside Line C step 2,** which builds language pack loading, the run API and the form and matrix renderers. The files do not overlap, and these pieces are shared, not built twice:

  | Shared piece | Built by | Used by |
  |---|---|---|
  | `crates/flow-engine/src/pack_common.rs`: version parsing, compatibility, manifest text checks, size checks, secret scan, notice hash | THEMECONTRACT-03, moved out of `language_pack.rs` | Languages, themes |
  | `crates/flow-daemon/src/pack_store.rs`: one folder per id, staged install with a rename, `install.json`, links refused, list, remove | Whichever of the language loading task and THEMEPACK-01 starts first | Languages, themes |
  | `packages/canvas/src/settings/PackNotice.tsx`: the locked notice with author, "not reviewed", what it does | APPEARANCE-02, or the language install dialog if it is first | Plugins, languages, themes |
  | `DiagnosticsExtensions` | LINEC-CONTRACTS; THEMECONTRACT-01 adds `theme_packs` | Diagnostics page |
  | The `check` subcommand shape and exit codes | Language step 2 | `language check`, `theme check` |
  | `scripts/dev/sync-extensions.mjs` | Line C step 2 for plugins and languages; THEMEKIT-03 adds themes (and creates the script if it comes first) | The dev start command |

- **What waits for step 2.** PLUGVIEW-01 and PLUGVIEW-02 need the form, matrix, stack, runs and proposals renderers and the plugin install routes on `dev`. The run of §9.5 against Knowledge and Prompt Lab needs step 3's plugin repos.
- **Not during the move** of the core repo into `prometheon/` (step 4): the two codemods run before it or after it.
- **Step 3's outside repos** gain the five theme repos under `themes/`.

### 10.2 Milestones

| Milestone | The user can | Tasks |
|---|---|---|
| **M1 Token themes** | Install, preview, apply and remove a theme that changes colors, type, radius, density, elevation, motion and fonts on every screen, with every safety rule of the data layers in force. Part styles work on the primitives. The lint is in the gate. | THEMECONTRACT-01 to 05, TOKENS-01 to 03, PARTS-01 to 07, THEMEPACK-01 to 04, APPEARANCE-01 to 04 (23) |
| **M2 Skins, structure and raw CSS** | Also change icons, pictures and the sound, pick the top bar and the banner node card, rearrange the shell, restyle the graph and the terminal, and turn on raw CSS behind the developer switch. The guide exists and the dev build installs sibling themes. | SKIN-01 to 06, ALTS-01 to 03, THEMECONTRACT-06, RAW-01 to 04, THEMEKIT-01 to 03 (17) |
| **M3 Every screen, five themes** | Restyle every surface and control of every screen, plugin views included. The lint is strict. The five themes exist, and every plugin view passes under each. | SWEEP-01 to 09, PLUGVIEW-01 to 03, THEME-01 to 05 (17) |

M3 is reached when SWEEP-09 has merged and the orchestrator has run the reach check, the integrity check and the plugin view check with the five theme folders, all green.

### 10.3 Order, three building agents at most

Tasks on one row touch different files and can run together. A task may sit in an earlier wave than its milestone when its dependencies are met. ALTS-01 runs early on purpose: it is a pure move of `AppSidebar.tsx`, and it is cheapest before the two codemods and the shell tasks touch that file.

| Wave | Tasks |
|---|---|
| 0 | THEMECONTRACT-01, then THEMECONTRACT-02 |
| 1 | THEMECONTRACT-03 · PARTS-01 · TOKENS-01 |
| 2 | THEMECONTRACT-04 · PARTS-02 · PARTS-03 |
| 3 | THEMECONTRACT-05 · PARTS-04 · THEMEPACK-04 |
| 4 | THEMEPACK-01 · TOKENS-03 · APPEARANCE-04 |
| 5 | ALTS-01 · THEMECONTRACT-06 · THEMEPACK-02 |
| 6 | TOKENS-02 alone on the four UI packages · THEMEPACK-03 · RAW-01 |
| 7 | PARTS-05 · PARTS-07 · THEMEKIT-02 |
| 8 | PARTS-06 · APPEARANCE-01 · SKIN-04 |
| 9 | APPEARANCE-02 · APPEARANCE-03 · RAW-02 (**M1**) |
| 10 | SKIN-01 · SKIN-02 · SKIN-03 |
| 11 | ALTS-02 · ALTS-03 · RAW-03 |
| 12 | SKIN-05 alone on the four UI packages · THEMEKIT-03 · PLUGVIEW-02 |
| 13 | SKIN-06 · THEMEKIT-01 · RAW-04 (**M2**) |
| 14 | PLUGVIEW-01 · SWEEP-01 · SWEEP-02 |
| 15 | PLUGVIEW-03 · SWEEP-03 · SWEEP-04 |
| 16 | THEME-01, the pilot · SWEEP-05 · SWEEP-06 |
| 17 | SWEEP-07 · SWEEP-08 · THEME-02 |
| 18 | SWEEP-09 · THEME-03 · THEME-04 |
| 19 | THEME-05, then the five-theme checks (**M3**) |

### 10.4 The rows

Columns as in `IMPLEMENTATION_PLAN.md` §6. Model `fable` marks contract work; `opus-xhigh` is the routing in force for building (`docs/plan/RULES.md`). `[size-ok]` in a row is the mark the gate reads for a diff over the line cap (D-040); the orchestrator confirms each with its reason in `STATUS.md`.

#### FTR-THEMECONTRACT Theme contract, checks and compiler — T1, missing, L — branch `feature/EPC-025-THEMECONTRACT`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **THEMECONTRACT-01** | Add theme pack wire types and share the pack types with language packs | contract | fable | `crates/flow-contracts/src/packs.rs (new)`, `crates/flow-contracts/src/themes.rs (new)`, `crates/flow-contracts/src/languages.rs`, `crates/flow-contracts/src/preferences.rs`, `crates/flow-contracts/src/diagnostics.rs`, `crates/flow-contracts/src/lib.rs`, `packages/contracts/src/bindings.ts` | LINEC-CONTRACTS on `dev` | `packs.rs` holds the core range, compatibility, install record and source kinds both pack kinds use; the language JSON shapes do not change. · `themes.rs` defines the id, manifest (with `raw_css`), authored theme, source, report, refusal (§6.6), notice and raw CSS notice, preview (with `replaces_version` and `unchanged`), install request, installed pack, list answer, compiled theme and runtime object. · `AppearancePreferences.theme_pack` and `raw_theme_css`, and `DiagnosticsExtensions.theme_packs`, are optional with serde defaults. · The Specta check passes. |
| **THEMECONTRACT-02** | Write the theme contract and the built-in default pack | config | fable | `definitions/theme-contract.json (new)`, `definitions/themes/default/prometheon-theme.json (new)`, `definitions/themes/default/theme.json (new)`, `scripts/export-theme-contract.mjs (new)`, `packages/contracts/src/themeContract.generated.ts (new)`, `packages/contracts/src/index.ts` | THEMECONTRACT-01 | The contract lists every token with its CSS variable and bounds, and every part, slot (with `nav.model` and `node.card`), icon name, asset slot, contrast pair and protected file of this spec, and the cascade layer order. · The default pack holds today's light and dark values; a test compares every custom property of each mode (63 light, 62 dark) with `packages/canvas/src/styles.css`. · The export writes the typed unions and `--check` exits 1 when stale. · The daemon embeds the contract as it embeds the other definitions. |
| **THEMECONTRACT-03** | Pure checks for theme packs | engine | opus-xhigh | `crates/flow-engine/src/pack_common.rs (new)`, `crates/flow-engine/src/language_pack.rs`, `crates/flow-engine/src/theme_values.rs (new)`, `crates/flow-engine/src/theme_pack.rs (new)`, `crates/flow-engine/src/lib.rs`, `tests/fixtures/themes/hostile/ (new)` | THEMECONTRACT-02 | The parsers for color, length, shadow, gradient, font, picture and path data accept only the forms of §6.3 and return typed values; none returns its input text. · Manifest, id, size, asset (first bytes, animated picture, link, path outside the pack), secret, bounds and `touches` checks answer the codes of §6.6 with the JSON path. · Unknown names are reported, not refused. · Every pack in `hostile/` is refused with its expected code. · The language checks pass unchanged through `pack_common`. |
| **THEMECONTRACT-04** | Pure compiler from a theme to a stylesheet and a runtime object | engine | opus-xhigh | `crates/flow-engine/src/theme_compile.rs (new)`, `crates/flow-engine/src/bin/compile-theme.rs (new)`, `crates/flow-engine/src/lib.rs`, `tests/fixtures/themes/sentinel/ (new)`, `tests/fixtures/themes/extreme/ (new)`, `tests/fixtures/compiled-themes/ (new)` | THEMECONTRACT-03 | Every selector is built from contract names; the output has no `url(` outside the theme's asset route, no `@import`, no `!important`, and no author text but an allowed font name. · Part rules go into the layer `pm-pack` and leave out protected subtrees; the focus rule is written after the theme's rules. · A scope argument compiles the same theme for the root, for a preview subtree, or as the built-in theme, whose rules also reset locked and guarded surfaces. · It declares one `--asset-<id>` variable per packaged picture and one `asset-<id>` font family per packaged font. · The runtime object gives the terminal its colors as `#rrggbb`. · The stylesheet starts with the app's layer order, so it can be placed before or after the app's own stylesheet. · The `compile-theme` program writes both outputs for a pack folder, as `export-types` does for the bindings. · Golden files pin the output of `default`, `sentinel` and `extreme`. |
| **THEMECONTRACT-05** | Contrast and distinctness floors | engine | opus-xhigh | `crates/flow-engine/src/theme_contrast.rs (new)`, `crates/flow-engine/src/theme_pack.rs`, `crates/flow-engine/src/lib.rs` | THEMECONTRACT-04 | The WCAG ratio is computed from OKLCH with alpha laid over the pair's surface and through a backdrop picture's worst case. · A pack under 4.5:1 on a text pair or 3:1 on a signal pair is refused with the mode, the pair and the ratio. · The four run signals, and destructive against success, keep a minimum OKLab distance. · The default pack passes, and the ratios of today's 15 pairs match `themeTokens.test.ts`. |
| **THEMECONTRACT-06** | Pure checks for a pack's raw CSS | engine | opus-xhigh | `crates/flow-engine/src/theme_raw_css.rs (new)`, `crates/flow-engine/src/theme_pack.rs`, `crates/flow-engine/src/lib.rs`, `tests/fixtures/themes/raw-hostile/ (new)` | THEMECONTRACT-05 | The file is read as CSS tokens with escapes resolved, by a tokenizer written to CSS Syntax Level 3 or by a crate the orchestrator approves. · It is refused as `raw_css_invalid`, with the line, for every construct that takes an address (§4.6), for an unclosed block, string or comment, and over 256 KiB; the escaped spellings in `raw-hostile/` are refused too. · The report gives its size, rule count and `!important` count, and says whether it is used. · The raw CSS notice and its hash are built by a pure function. · A pack with raw CSS passes or fails every other check exactly as without it. |

#### FTR-TOKENS Token foundation — T1, missing, M — branch `feature/EPC-025-TOKENS`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **TOKENS-01** | Make every token a run-time variable | ui | opus-xhigh | `packages/canvas/src/styles.css`, `packages/ui/src/themeTokens.test.ts` | THEMECONTRACT-02 | Radius and font tokens are outside `@theme inline`, so `rounded-*`, `font-sans` and `font-mono` compile to variables. · Every token of the contract exists with today's value: the steps `text-4xs`, `text-3xs`, `text-2xs` and `text-mid`, `radius-pill`, `control-height-*`, `font-heading`, the durations and easing, the `avatar-*` and `term-*` colors. · The port shadow and the four minimap literals become tokens. · Computed styles on Home, Settings, the flow editor and a session are the same before and after. |
| **TOKENS-02** | Replace pixel type sizes and literal radii with named steps `[size-ok]` | ui | opus-xhigh | `scripts/codemods/type-scale.mjs (new)`, every non-test file of `packages/ui/src`, `packages/nodes/src`, `packages/inspectors/src` and `packages/canvas/src` that holds such a class | TOKENS-01; LANGUAGE on `dev`; no other task open on those four packages | No `text-[<n>px]`, bare `rounded` or `rounded-[…]` remains (1,016 and 70 today). · 9, 10, 11 and 13px map exactly; the 34 half-pixel uses move by half a pixel and are listed in the commit. · Every UI test passes unchanged. |
| **TOKENS-03** | Generate the built-in values from the default pack and put the stylesheet in layers | ui | opus-xhigh | `packages/canvas/src/styles.css`, `packages/canvas/src/theme.generated.css (new)`, `packages/ui/src/theming/builtinRuntime.generated.ts (new)`, `scripts/sync-default-theme.mjs (new)`, `packages/ui/src/themeTokens.test.ts` | THEMECONTRACT-04, TOKENS-01 | The `:root` and `.dark` values of `styles.css` come from the generated file, which also resets locked and guarded surfaces. · `sync-default-theme.mjs` runs `compile-theme` on the default pack and writes both generated files; `--check` exits 1 when either is stale. · Layers are declared first, as `pm-guard, theme, base, components, utilities, vendor, host, pm-pack, pm-raw`; the xyflow and xterm stylesheets are in `vendor`; no rule of `styles.css` is left outside a layer, and the styles a library adds at run time are listed in the task's notes. · The `!important` guards (reduced motion, node chrome) are in `pm-guard`, which holds nothing else. · Computed styles on the same four screens are the same before and after. |

#### FTR-PARTS Component contract in the primitives — T1, missing, L — branch `feature/EPC-025-PARTS`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **PARTS-01** | Add `part()`, `<Protected>` and `<Icon>` to `@prometheon/ui` | ui | opus-xhigh | `packages/ui/src/theming/part.ts (new)`, `packages/ui/src/theming/Protected.tsx (new)`, `packages/ui/src/theming/Icon.tsx (new)`, `packages/ui/src/theming/index.ts (new)`, `packages/ui/src/theming/theming.test.tsx (new)`, `packages/ui/src/index.ts`, `packages/ui/package.json` | THEMECONTRACT-02; LANGUAGE on `dev` | `part()` is typed by the generated contract: an unknown part, variant, size or state does not compile. · `<Protected>` writes `data-protected` with its level. · `useArmedConfirm()` gives a locked dialog a confirm button that ignores clicks for its first 800 ms and does not take focus on open. · `<Icon name>` draws the built-in icon for every icon name of the contract. · `lucide-react` becomes a dependency of `packages/ui` (an outside library; the package graph of HC6 does not change; the orchestrator links it). |
| **PARTS-02** | Give the control primitives their parts | ui | opus-xhigh | `packages/ui/src/Button.tsx`, `packages/ui/src/Badge.tsx`, `packages/ui/src/ShadcnInputs.tsx`, `packages/ui/src/NativeSelect.tsx`, `packages/ui/src/PromptTextarea.tsx`, `packages/ui/src/classNames.ts`, `packages/ui/src/partsControls.test.tsx (new)` | PARTS-01, TOKENS-01 | `Button`, `Badge`, `Input`, `Textarea`, `Select`, `NativeSelect`, `ToggleGroup`, the field parts and `FIELD_CLASS` users carry their part, variant, size, tone and state. · Control heights read `control-height-*`. · Badges use `radius-pill`. · No class or test id changes otherwise. |
| **PARTS-03** | Give the layout and data primitives their parts | ui | opus-xhigh | `packages/ui/src/ShadcnLayout.tsx`, `packages/ui/src/Panel.tsx`, `packages/ui/src/PageLayout.tsx`, `packages/ui/src/StatusBadge.tsx`, `packages/ui/src/TokenChip.tsx`, `packages/ui/src/PortPill.tsx`, `packages/ui/src/IdenticonAvatar.tsx`, `packages/ui/src/partsLayout.test.tsx (new)` | PARTS-01, TOKENS-01 | `Card`, `Panel`, `Alert`, `Kbd`, `Empty`, `Skeleton`, `Separator`, the page scaffolding, the status badges and the chips carry their parts. · `IdenticonAvatar` reads the `avatar-*` tokens. · Status shapes are unchanged. |
| **PARTS-04** | Give the overlay primitives their parts and guard the decision surfaces | ui | opus-xhigh | `packages/ui/src/ShadcnOverlays.tsx`, `packages/ui/src/DrawerShell.tsx`, `packages/ui/src/FolderPickerModal.tsx`, `packages/ui/src/ErrorBanner.tsx`, `packages/ui/src/ErrorBoundary.tsx`, `packages/ui/src/FieldErrorText.tsx`, `packages/ui/src/partsOverlays.test.tsx (new)` | PARTS-01 | Tabs, dialog, popover, menus, command, tooltip, toast and drawer carry their parts and open state. · `AlertDialogContent`, `ErrorBanner`, `ErrorState` and `FieldErrorText` render guarded. · Focus trap and keyboard behaviour are unchanged. |
| **PARTS-05** | Add the theme runtime store | ui | opus-xhigh | `packages/ui/src/theming/runtime.ts (new)`, `packages/ui/src/theming/runtime.test.tsx (new)`, `packages/ui/src/theming/index.ts`, `packages/ui/src/theme.tsx` | PARTS-01, TOKENS-03 | The store holds the active compiled pack, puts its stylesheet and `data-theme-pack` on the page and takes them away. · `useThemeRuntime()` and `useThemeSlot()` answer the pack's values, or the built-in ones. · A preview provider gives a subtree another compiled theme. · A one-mode pack decides the resolved mode and leaves the saved mode alone. · `useTheme()` keeps its shape. · The store knows nothing of the daemon (HC6). |
| **PARTS-06** | Build the specimen | ui | opus-xhigh | `packages/canvas/src/settings/ThemeSpecimen.tsx (new)`, `packages/canvas/src/settings/themeSpecimen.test.tsx (new)` | PARTS-02 to 05 | One panel shows every part of the contract in every variant, size and state, with a node card, an edge of each kind and a terminal sample. · It renders under a preview scope with a given compiled theme and mode. · A test fails when a contract part has no specimen entry. |
| **PARTS-07** | Add the theme lint with a falling baseline | test | opus-xhigh | `scripts/theme-lint.mjs (new)`, `scripts/theme-lint-baseline/ (new)`, `packages/ui/src/themeContract.test.ts (new)` | TOKENS-02, PARTS-02 to 04, APPEARANCE-04 | Rules T1 to T7 of §5.5; T1, T4, T6 and T7 are at zero. · One baseline file per sweep area holds today's T2 and T3 counts per file; a count that rises fails, a new file starts at zero. · The script runs in under two seconds and names the file, the line and the rule. · The orchestrator adds it to the gate's static checks in place of the token grep. |

#### FTR-THEMEPACK Pack store, routes and command — T1, missing, M — branch `feature/EPC-025-THEMEPACK`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **THEMEPACK-01** | Store and serve theme packs | daemon | opus-xhigh | `crates/flow-daemon/src/pack_store.rs (new)`, `crates/flow-daemon/src/themes_routes.rs (new)`, `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/lib.rs`, `crates/flow-daemon/src/error.rs`, `crates/flow-daemon/tests/themes_integration.rs (new)` | THEMECONTRACT-05 | The routes of §6.5 answer, the raw CSS ones excepted. · An install is staged and renamed into `{FLOW_DATA_DIR}/themes/<id>/`; a link, a path outside the pack or an unconfirmed notice writes nothing. · A preview says `unchanged` and `replaces_version`, so a script can install with nothing but the preview's values (§6.9); installing content that is installed already changes nothing. · Installed packs are checked again on every read; one that no longer passes is listed with its reason. · Assets are served by hash with `nosniff`, `sandbox` and an immutable cache. · A GET changes nothing. · `pack_store` is the one the language packs use. |
| **THEMEPACK-02** | Add `theme check`, `pack` and `reset`, the diagnostics list and the setting | daemon | opus-xhigh | `crates/flow-daemon/src/cli.rs`, `crates/flow-daemon/src/main.rs`, `crates/flow-daemon/src/diagnostics.rs`, `crates/flow-daemon/src/preferences_routes.rs`, `crates/flow-daemon/tests/theme_cli_integration.rs (new)` | THEMEPACK-01 | The commands of §6.5 with their exit codes; `check` binds no port and never touches the data folder. · Diagnostics lists installed themes and the active one. · `appearance.theme_pack` is saved, and the values in force name the built-in theme when the pack is missing or unusable. |
| **THEMEPACK-03** | Keep the app page to its own origin | daemon | opus-xhigh | `crates/flow-daemon/src/routes.rs`, `crates/flow-tauri/tauri.conf.json`, `packages/canvas/vite.config.ts`, `crates/flow-daemon/tests/daemon_integration.rs` | THEMEPACK-01 | The app page is served with the policy of §4.6: pictures, fonts, media and stylesheets from its own origin, with `data:` and `blob:` where the app uses them today. · The Vite dev server sends the same policy with the dev daemon's address added; the desktop fallback page allows loopback only. · Every existing screen still loads its pictures, avatars and previews; anything the policy would newly block is listed for the orchestrator before it is turned on. · A test asserts the header. |
| **THEMEPACK-04** | Add the themes client, the store and the wording | ui | opus-xhigh | `packages/domain/src/themesApiClient.ts (new)`, `packages/domain/src/themePackStore.ts (new)`, `packages/domain/src/index.ts`, `packages/domain/src/themesApiClient.test.ts (new)`, `packages/ui/src/i18n/en.ts` | THEMECONTRACT-01; LANGUAGE on `dev` | Typed calls for every route. · The store holds the list, the preview in progress and the active compiled theme. · Every string of this spec is in the English catalog under `themes.*`: the notice of §6.8, the raw CSS wording of §4.6, one sentence per refusal, the Appearance labels, the keep bar, the trial dialog and the safe-theme banner. · While Spanish is still in the core, `es.ts` gets the same keys. |

#### FTR-APPEARANCE Apply, first paint and the way back — T1, missing, M — branch `feature/EPC-025-APPEARANCE`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **APPEARANCE-01** | Apply the saved pack before first paint and follow the setting | ui | opus-xhigh | `packages/canvas/index.html`, `packages/canvas/src/settings/applySettings.ts`, `packages/canvas/src/settings/applySettings.test.ts`, `packages/canvas/src/main.tsx`, `packages/canvas/src/themeBoot.test.ts (new)` | PARTS-05, THEMEPACK-04, THEMEPACK-02 | The boot steps of §6.7, with `?theme=safe` honoured and every error falling back to the built-in theme. · `appearance.theme_pack` follows the settings file as the mode does; the copy is rewritten when the pack's hash changes and cleared when the pack is gone. · The app asks for the active pack's hash at start and when its window gets the focus, so a pack reinstalled from outside shows its new look. · A one-mode pack decides the mode and leaves the saved mode alone. |
| **APPEARANCE-02** | Install, preview, apply and remove themes in Settings | ui | opus-xhigh | `packages/canvas/src/settings/AppearanceSection.tsx`, `packages/canvas/src/settings/ThemeInstallDialog.tsx (new)`, `packages/canvas/src/settings/PackNotice.tsx (new)`, `packages/canvas/src/settings/ThemeKeepBar.tsx (new)`, `packages/canvas/src/settings/appearanceSection.test.tsx` | APPEARANCE-01, PARTS-06, THEMEPACK-01 | The Theme row lists the built-in theme and the installed ones with author, version and modes; Mode stays a separate control. · Install shows the locked notice of §6.8, the report and the specimen, and writes nothing until confirmed; its confirm button arms late. · The first apply of a pack version shows the keep-or-revert bar and reverts after 15 seconds. · Remove asks first and falls back to the built-in theme. · `PackNotice` is the notice the plugin and language dialogs use. |
| **APPEARANCE-03** | Add the safe theme | ui | opus-xhigh | `packages/domain/src/keyboardShortcuts.ts`, `packages/canvas/src/settings/SafeThemeBanner.tsx (new)`, `packages/canvas/src/search/GlobalCommandPalette.tsx`, `packages/canvas/src/main.tsx`, `crates/flow-tauri/src/lib.rs`, `packages/canvas/src/safeTheme.test.tsx (new)` | APPEARANCE-01 | The key combination works while typing and while a dialog is open. · The command palette has "Use the built-in theme". · `--safe-theme` opens the window with `?theme=safe`. · The locked banner offers "Use my theme again" and "Remove the theme". · No setting changes until the user picks one. |
| **APPEARANCE-04** | Wrap the trust and decision surfaces | ui | opus-xhigh | `packages/canvas/src/settings/PluginTrustReview.tsx`, `packages/canvas/src/settings/PluginInstallDialog.tsx`, `packages/canvas/src/settings/PluginUpdateDialog.tsx`, `packages/canvas/src/settings/DeleteImpactDialog.tsx`, `packages/canvas/src/settings/ProjectRecordsChoice.tsx`, `packages/canvas/src/trust/ExecutionDisclaimerPanel.tsx`, `packages/canvas/src/session/AnswerGatePanel.tsx`, `packages/canvas/src/session/TurnGateBanner.tsx`, `packages/canvas/src/ConnectionStatusStrip.tsx`, `packages/canvas/src/RecoveryBannerStrip.tsx`, `packages/canvas/src/components/LimitHoldStrip.tsx`, `packages/canvas/src/NotificationPrompt.tsx`, `packages/canvas/src/protectedSurfaces.test.tsx (new)` | PARTS-01 | Every file the contract lists as locked or guarded renders `<Protected>` at that level. · The confirm buttons of the plugin install and update dialogs arm late. · The test reads the list from the contract, so a surface added to it later fails until it is wrapped. |

#### FTR-RAW Raw CSS behind the developer switch — T2, missing, L — branch `feature/EPC-025-RAW`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **RAW-01** | Serve a pack's raw CSS and record the two keys | daemon | opus-xhigh | `crates/flow-daemon/src/themes_routes.rs`, `crates/flow-daemon/src/preferences_routes.rs`, `crates/flow-daemon/src/diagnostics.rs`, `crates/flow-daemon/src/cli.rs`, `crates/flow-daemon/tests/themes_raw_integration.rs (new)` | THEMECONTRACT-06, THEMEPACK-02 | `appearance.raw_theme_css` is saved and is off when missing. · A pack with raw CSS previews and installs with the switch off, with the raw CSS reported as not used. · With the switch on, an install request may carry the consent to the raw CSS; without it the pack installs and its raw CSS stays unused. · `PUT /api/themes/{id}/raw-css` records or withdraws the consent by notice hash, per pack version, in `install.json`. · `GET /api/themes/{id}/raw/{hash}.css` answers the checked file as `text/css`, `nosniff`, immutable, and 404 unless the switch is on and the consent is recorded. · The compiled answer names the raw file only then. · Diagnostics says whether the switch is on and which pack uses raw CSS. · `theme reset` also turns the switch off. |
| **RAW-02** | Load raw CSS last, and never beside a trust surface | ui | opus-xhigh | `packages/ui/src/theming/runtime.ts`, `packages/ui/src/theming/Protected.tsx`, `packages/ui/src/ShadcnOverlays.tsx`, `packages/ui/src/theming/rawCss.test.tsx (new)` | PARTS-05, PARTS-04 | The store adds the raw file with `@import … layer(pm-raw)` only after the app has read its settings, and never when the safe theme is on. · `<Protected level="locked">` and `AlertDialogContent` put their content into the page only once the raw stylesheet is disabled, and it is enabled again when the last of them is gone. · A test asserts that no enabled raw stylesheet exists while a locked surface or an `AlertDialog` is in the page, through open, nested open and close. · While raw CSS is in use, the confirming button of an `AlertDialog` arms late. · The first-paint copy never holds raw CSS. |
| **RAW-03** | The developer switch, the raw CSS notice and the trial | ui | opus-xhigh | `packages/canvas/src/settings/AppearanceSection.tsx`, `packages/canvas/src/settings/RawCssWarningDialog.tsx (new)`, `packages/canvas/src/settings/PackNotice.tsx`, `packages/canvas/src/settings/ThemeKeepBar.tsx`, `packages/canvas/src/settings/SafeThemeBanner.tsx`, `packages/canvas/src/settings/builtinSections.ts`, `packages/canvas/src/settings/rawCss.test.tsx (new)` | RAW-01, RAW-02, APPEARANCE-02, APPEARANCE-03 | **Raw theme CSS (developer)** is a row of Appearance, off by default; turning it on shows the locked warning of §4.6. · A pack's notice shows the raw CSS block with "Show the CSS" and the tick box while the switch is on, and the one-line form while it is off; without the tick the pack installs and its raw CSS stays unused. · A pack installed while the switch was off offers "Use its raw CSS…". · The first use runs the 15-second trial and then asks on a page without raw CSS; no answer in 30 seconds goes back. · The safe-theme banner offers "Use my theme without its raw CSS". |
| **RAW-04** | Prove the raw CSS walls in a real browser | test | opus-xhigh | `scripts/orchestration/raw-css.driver.mjs (new)`, `tests/fixtures/themes/raw-hostile/`, `tests/fixtures/raw-css/ (new)` | RAW-03, THEMEPACK-03 | The checks named "The raw CSS walls" in §9.4 run through `capture.sh` at 1440x900 and write one JSON report. · No stylesheet of `raw-hostile/` causes a request outside the app's address, also when the driver puts it straight into the page. · Under each of them a locked dialog has the built-in theme's computed styles and its confirm button is the top element at its own center. · `?theme=safe` shows a page with no raw stylesheet, and the key works with the whole page hidden. |

#### FTR-SKIN Shell, graph, terminal, icons and assets — T2, missing, XL — branch `feature/EPC-025-SKIN`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **SKIN-01** | Build the shell on named regions and slots | ui | opus-xhigh | `packages/canvas/src/shell/ShellLayout.tsx (new)`, `packages/canvas/src/FlowWorkbench.tsx`, `packages/canvas/src/AppSidebar.tsx`, `packages/canvas/src/LazyInspectorHost.tsx`, `packages/canvas/src/flows/DedicatedFlowGraphView.tsx`, `packages/canvas/src/flows/FlowGraphPaletteSidebar.tsx`, `packages/ui/src/DrawerShell.tsx`, `packages/ui/src/ShadcnOverlays.tsx`, `packages/canvas/src/shellLayout.test.tsx (new)` | PARTS-04, PARTS-05, ALTS-01, RAW-02 | `ShellLayout` owns the one `h-screen` box and places navigation, main, inspector and the flow editor's palette by the mirror slots of §3.4; `FlowWorkbench.tsx` only hands it the regions. · The sidebar's border, resize handle and collapse follow `nav.side`; the under-1280px overlay follows the inspector's side. · Toasts and dialogs follow their slots. · The shell parts are tagged. · Under the default theme nothing moves. |
| **SKIN-02** | Draw edges, background and HUD from the theme runtime `[size-ok]` | ui | opus-xhigh | `packages/canvas/src/FlowCanvas.tsx`, `packages/canvas/src/flows/FlowEdgeRenderers.tsx`, `packages/canvas/src/workspace/BaseFlowCanvas.tsx`, `packages/canvas/src/session/SessionGraphView.tsx`, `packages/canvas/src/flows/MiniFlowGraphPreview.tsx`, `packages/canvas/src/graphSkin.test.tsx (new)` | PARTS-05 | Width, dash, path shape and arrow of every edge kind come from `useThemeRuntime().graph`; no such number is left in these files. · The background pattern and the HUD position follow the theme. · Running edges still animate only while Running. · Layout, hit targets and saved positions are unchanged. |
| **SKIN-03** | Make node cards, frames and ports parts | ui | opus-xhigh | `packages/nodes/src/NodeCardShell.tsx`, `packages/nodes/src/LoopPackageContainer.tsx`, `packages/nodes/src/TurnGroupContainer.tsx`, `packages/canvas/src/styles.css`, `packages/nodes/src/nodeParts.test.tsx (new)` | TOKENS-03, PARTS-01 | Node cards, Step frames, Loop frames and ports carry their part, kind and run state. · The port shape follows the theme inside the same 14px hit target. · Inside the canvas the spacing unit, control sizes and type sizes are the host's. · With the `extreme` fixture no node changes size by more than the overlap tolerance. |
| **SKIN-04** | Theme the terminal and the code wells | ui | opus-xhigh | `packages/inspectors/src/XtermLogViewer.tsx`, `packages/inspectors/src/codeHighlight.ts`, `packages/inspectors/src/inspectors.test.tsx` | PARTS-05 | `buildTerminalPalette` reads the runtime; no `rgb()` literal remains. · Font, size, line height, cursor and blink follow the theme; blink stops under reduced motion. · A theme change keeps the scrollback. |
| **SKIN-05** | Draw every icon through `<Icon>` `[size-ok]` | ui | opus-xhigh | `scripts/codemods/icons.mjs (new)`, `packages/ui/src/theming/Icon.tsx`, `definitions/theme-contract.json`, `packages/contracts/src/themeContract.generated.ts`, every file that imports `lucide-react` | PARTS-05, PARTS-07, ALTS-02, ALTS-03; no other task open on the four UI packages | The 128 importing files use `<Icon name>`; the contract's icon list is the names in use (136 today). · A theme's icon set replaces the built-in icon by name; a name it lacks keeps the built-in one. · Rule T5 is on. · Sizes, colors and `aria-hidden` are unchanged. |
| **SKIN-06** | Fill the asset slots | ui | opus-xhigh | `packages/canvas/src/shell/ShellLayout.tsx`, `packages/canvas/src/AppSidebar.tsx`, `packages/canvas/src/shell/nav/AppTopbar.tsx`, `packages/ui/src/ShadcnLayout.tsx`, `packages/domain/src/desktopNotifications.ts`, `packages/canvas/src/main.tsx`, `packages/canvas/src/assetSlots.test.tsx (new)` | SKIN-01, SKIN-05, ALTS-02 | The app, canvas and sidebar backdrops, the brand mark (in either navigation) and the empty-state picture show the theme's pictures. · The notification sound is the theme's when sound is on, and stops at 5 seconds; `canvas` hands its address to `domain`, which still knows nothing of themes. · With no theme asset, each slot shows what it shows today. |

#### FTR-ALTS Second navigation and second node card — T2, missing, L — branch `feature/EPC-025-ALTS`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **ALTS-01** | Split the sidebar into sections that do not know their layout `[size-ok]` | ui | opus-xhigh | `packages/canvas/src/AppSidebar.tsx`, `packages/canvas/src/shell/nav/navPageMeta.tsx (new)`, `packages/canvas/src/shell/nav/NavPrimaryItems.tsx (new)`, `packages/canvas/src/shell/nav/NavPluginPages.tsx (new)`, `packages/canvas/src/shell/nav/NavProjects.tsx (new)`, `packages/canvas/src/shell/nav/NavFlows.tsx (new)`, `packages/canvas/src/shell/nav/NavFooterActions.tsx (new)` | PARTS-01; LANGUAGE on `dev` | A move, not a rewrite: the sidebar's markup is the same but for `data-part` attributes, every `data-testid` is unchanged and every existing test passes unchanged. · Each section takes an orientation and a compact flag and holds no width, collapse or resize logic. · Stop everything and the plugin page dialog keep their state in hooks that any navigation can use. · `AppSidebar.tsx` keeps only the column: its width, collapse and resize. · The sections' controls and surfaces are tagged as they move. |
| **ALTS-02** | Add the top bar navigation | ui | opus-xhigh | `packages/canvas/src/shell/nav/AppTopbar.tsx (new)`, `packages/canvas/src/shell/nav/AppNav.tsx (new)`, `packages/canvas/src/shell/ShellLayout.tsx`, `packages/canvas/src/FlowWorkbench.tsx`, `packages/canvas/src/AppSidebar.tsx`, `packages/canvas/src/shell/appTopbar.test.tsx (new)` | SKIN-01 | With `nav.model: topbar` the navigation is one bar above the main area, as §3.4 describes; with `sidebar` nothing changes. · Every page of `APP_PAGES`, every plugin page, the project list with its search and Open folder, the saved flows, the plan meter and Stop everything (with its error announced) are reachable, under the same test ids as in the sidebar. · Tabs that do not fit move into More by measuring, at any width down to 1024px; no destination is ever out of reach. · Arrow keys move between tabs, and the sidebar shortcut moves focus to the bar. · The main area fills the height below the bar on every page. · `FlowWorkbench.tsx` changes only in which navigation component it names. |
| **ALTS-03** | Add the banner node card `[size-ok]` | ui | opus-xhigh | `packages/nodes/src/NodeCardShell.tsx`, `packages/nodes/src/nodeCard/StandardCardFrame.tsx (new)`, `packages/nodes/src/nodeCard/BannerCardFrame.tsx (new)`, `packages/nodes/src/nodeCard/nodeCardParts.tsx (new)`, `packages/nodes/src/nodeCardDesigns.test.tsx (new)` | SKIN-03, PARTS-05 | `NodeCardShell` picks its frame by `useThemeSlot('node.card')` and keeps its props, so the five node plugins, `packages/domain` and `FlowCanvas.tsx` are not edited. · The banner frame has the standard frame's width, its minimum height in each zoom tier and its port positions. · It shows everything AGENTS.md §6.3 requires, under the same test ids. · The design is the variant of the part `node-card`. · With `standard` the markup is today's but for the attributes SKIN-03 added. |

#### FTR-SWEEP Every screen on the contract — T2, missing, XL — branch `feature/EPC-025-SWEEP`

Each task tags, in place, every raw control and surface of its area with `part()` and adds the states a theme needs, changes no class and no test id, and brings that area's baseline to zero. Counts are files, files that need tags, raw controls and surface recipes, as measured today.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **SWEEP-01** | Tag the node package | ui | opus-xhigh | `packages/nodes/src/` (44, 31, 98, 99) | PARTS-07, SKIN-05, ALTS-03 | Baseline `nodes.json` is zero. · Node tests pass unchanged. |
| **SWEEP-02** | Tag the inspectors | ui | opus-xhigh | `packages/inspectors/src/` except `pluginViews/` (38, 29, 48, 92) | PARTS-07, SKIN-04, SKIN-05 | Baseline `inspectors.json` is zero. · Inspector tests pass unchanged. |
| **SWEEP-03** | Tag the session files A to R | ui | opus-xhigh | The files of `packages/canvas/src/session/` whose names start with A to R (38, 25, 93, 78) | PARTS-07, SKIN-05 | Baseline `session-a-r.json` is zero. · Session tests pass unchanged. |
| **SWEEP-04** | Tag the session files S to Z | ui | opus-xhigh | The files of `packages/canvas/src/session/` whose names start with S to Z (22, 14, 58, 73) | PARTS-07, SKIN-02, SKIN-05 | Baseline `session-s-z.json` is zero. · Session tests pass unchanged. |
| **SWEEP-05** | Tag the flows screens | ui | opus-xhigh | `packages/canvas/src/flows/` (28, 22, 75, 115) | PARTS-07, SKIN-01, SKIN-02, SKIN-05 | Baseline `flows.json` is zero. |
| **SWEEP-06** | Tag the canvas root files and the shell | ui | opus-xhigh | The files directly in `packages/canvas/src/` (18, 8, 60, 77) and `packages/canvas/src/shell/` | PARTS-07, SKIN-02, SKIN-06 | Baseline `canvas-root.json` is zero. |
| **SWEEP-07** | Tag the project screens | ui | opus-xhigh | `packages/canvas/src/workspace/` (27, 22, 73, 58) | PARTS-07, SKIN-02, SKIN-05 | Baseline `workspace.json` is zero. |
| **SWEEP-08** | Tag Settings, Home and the smaller areas | ui | opus-xhigh | `packages/canvas/src/` `settings/`, `home/`, `pages/`, `builder/`, `harness/`, `library/`, `versions/`, `dashboard/`, `plans/`, `search/`, `help/`, `trust/`, `platform/`, `components/` (80, 50, 68, 100) | PARTS-07, RAW-03, SKIN-05 | Baseline `canvas-other.json` is zero. |
| **SWEEP-09** | Finish `@prometheon/ui` and make the lint strict | ui | opus-xhigh | The files of `packages/ui/src/` not covered by PARTS-02 to 04 (19, 8, 6, 9), `scripts/theme-lint.mjs`, `scripts/theme-lint-baseline/` | SWEEP-01 to 08, PLUGVIEW-01 | The baselines are deleted and T2 and T3 allow nothing. · The reach check passes for every part of the contract on its real screen. |

#### FTR-PLUGVIEW Plugin views under every theme — T2, missing, M — branch `feature/EPC-025-PLUGVIEW`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **PLUGVIEW-01** | Put the declared-view renderers and the slot hosts on the contract | ui | opus-xhigh | `packages/inspectors/src/pluginViews/` (2 files today, and the renderers Line C step 2 adds), `packages/canvas/src/plugins/PluginSlotHost.tsx`, `packages/canvas/src/plugins/AgentPluginsSection.tsx` | PARTS-07, SKIN-05; Line C step 2's renderers on `dev` | Each of the 12 view kinds is drawn only with primitives and parts; a table, a matrix cell and a view heading are parts. · Each slot host is the part `plugin-surface` and carries its slot. · No view assumes a sidebar, a side or a width: it fills the slot it is given. · Baseline `plugin-views.json` is zero. |
| **PLUGVIEW-02** | Add the view gallery fixture plugin | plugin | opus-xhigh | `tests/fixtures/plugins/view-gallery/ (new)` | Line C step 2's declared views and install routes on `dev` | A plugin with one surface in each of the 5 slots; each surface shows all 12 view kinds. · Its server is a small fake that answers fixed data with awkward content: long words, a wide table, an empty list, an error. · It installs and turns on through the public routes, with no grant. |
| **PLUGVIEW-03** | Check plugin views under every theme in a real browser | test | opus-xhigh | `scripts/themed-views-check.mjs (new)`, `scripts/orchestration/themed-views.driver.mjs (new)`, `tests/fixtures/themed-views/ (new)`, `docs/PLUGINS.md` | PLUGVIEW-01, PLUGVIEW-02, THEMEKIT-01 | The script of §9.5 takes theme folders and one plugin folder, installs them through the public routes and asserts what §9.5 lists for every theme, slot and view at 1440x900. · `tests/fixtures/themed-views/` holds the project, session and agent that the five slots need. · It adds a run with the `extreme` fixture when no given theme picks the top bar or the banner card. · It writes one JSON report and one picture per theme and surface, and exits 1 on a failure. · The core's own run (fixture themes, the gallery) is green. · `docs/PLUGINS.md` tells a plugin repo how to run it on its own views. |

#### FTR-THEMEKIT Browser checks, guide and dev sync — T2, missing, M — branch `feature/EPC-025-THEMEKIT`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **THEMEKIT-01** | Check reach and integrity in a real browser | test | opus-xhigh | `scripts/orchestration/theme-reach.driver.mjs (new)`, `tests/fixtures/themes/sentinel/`, `tests/fixtures/themes/extreme/`, `tests/fixtures/theme-reach/ (new)` | APPEARANCE-02, SKIN-01 to 04, ALTS-02, ALTS-03 | The reach, integrity, same-boxes and no-change checks of §9.4 run through `capture.sh` at 1440x900 and write one JSON report and the screenshots. · A part the sentinel does not reach fails by name. · Integrity runs under each pairing of navigation and node card. · A locked surface under `sentinel` has the built-in theme's computed styles. · It takes theme folders as arguments, so a theme repo can run it. |
| **THEMEKIT-02** | Write the theme guide, the template and the schema | config | fable | `docs/THEMES.md (new)`, `docs/theme-template/ (new)`, `definitions/theme.schema.json (new)`, `scripts/export-theme-contract.mjs` | THEMEPACK-02, THEMECONTRACT-06 | `docs/THEMES.md` is the public interface: the pack, every token, part and slot, both navigations and both node cards, the value forms, the limits, what is checked, how to test a theme, and installing without a screen (§6.9). · Its raw CSS chapter gives the rules of §4.6 and the risk list in full. · The template passes `theme check --strict`. · The schema is generated from the contract and `--check` covers it. |
| **THEMEKIT-03** | Install sibling themes in the dev build | config | opus-xhigh | `scripts/dev/sync-extensions.mjs` (new, unless Line C step 2 made it first) | THEMEPACK-01 | For each `../themes/<id>/` the script previews, stops when the preview says `unchanged`, and otherwise installs with the preview's notice hash, replacing when the preview names an installed version. · It never applies a theme, never turns the developer switch on and never confirms raw CSS. · A refused pack is printed with its code and does not stop the others. · Run twice against an isolated daemon with the fixture themes, it installs each once and then skips them. · No file outside `scripts/dev/` names `../themes`. |

#### FTR-THEMES The five themes — T2, missing, L — outside the core, one repo each under `themes/`

Each task builds one pack from the user's description of it. The descriptions are open; the table of §7.2 says what each needs. What every one of the five must meet:

- It is its own Git repo with a README, the contract file it targets and a test that runs `theme check --strict`. Nothing is pushed.
- It uses the data layers only: no raw CSS.
- The reach and integrity checks (§9.4) and the plugin view check (§9.5) are green under it. The plugin view check runs with the gallery, and with Knowledge and Prompt Lab once their repos exist.
- `scripts/dev/sync-extensions.mjs` installs it, and the core reads it in no other way.
- Pictures of Home, Settings, the flow editor, a session and the specimen are saved for the user to approve.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **THEME-01** | Build the first theme, the pilot | config | opus-xhigh | `themes/<id>/` (outside the core) | SKIN-06, THEMEKIT-01 to 03, PLUGVIEW-03; the user's description | The list above. · Whatever it needs that the contract lacks is reported to the orchestrator as a contract change, not worked around. |
| **THEME-02** | Build the second theme | config | opus-xhigh | `themes/<id>/` (outside the core) | THEME-01; the user's description | The list above. |
| **THEME-03** | Build the third theme | config | opus-xhigh | `themes/<id>/` (outside the core) | THEME-01; the user's description | The list above. |
| **THEME-04** | Build the fourth theme | config | opus-xhigh | `themes/<id>/` (outside the core) | THEME-01; the user's description | The list above. |
| **THEME-05** | Build the fifth theme | config | opus-xhigh | `themes/<id>/` (outside the core) | THEME-01; the user's description | The list above. · With all five, each alternative of `nav.model` and `node.card` is picked by at least one theme, or the orchestrator records why not. |

If the user counts today's look as one of the five (§12), THEME-05 is dropped and the built-in default takes its place in the checks.

### 10.5 The hardest tasks

1. **THEMECONTRACT-04, the compiler.** It is the safety boundary of the data layers. Every guarantee of §4.2 is a property of its output.
2. **RAW-02 and RAW-04, the suspension and its proof.** One trust surface that reaches the page while raw CSS is on undoes D-104's promise.
3. **ALTS-01 and ALTS-02, the navigation.** `AppSidebar.tsx` is 905 lines of state and markup in one component. The split must change nothing, and the bar must lose nothing.
4. **SKIN-02, the graph.** `FlowCanvas.tsx` is 7,328 lines with edge styles spread through it, and nothing about layout may change. ALTS-03 stays out of that file on purpose.
5. **TOKENS-03, the stylesheet.** Moving unlayered rules into layers with zero visual change.
6. **PLUGVIEW-03, the plugin view check.** Measuring what is painted behind a run of text in a real page, without false alarms.
7. **PARTS-07, the lint.** Strict enough to hold the contract, quiet enough that nobody works around it.
8. **The sweep, by volume.** About 1,300 tags in some 210 files. It is not hard, but it is long.

---

## 11. Edits this needs elsewhere

Proposed only. The orchestrator makes them.

**`AGENTS.md`**

- §2, Frontend: "the **OKLCH Dual-Theme Design System**" becomes "the **theme contract** (`definitions/theme-contract.json`) and the built-in default theme (`DESIGN.md`)".
- §2, new bullet after Optional Plugins: "**Themes:** installable packs (`docs/THEMES.md`). A theme's layers are data that the host compiles: tokens, packaged assets, part styles and choices among host-made alternatives. Raw CSS is a separate layer, off unless the developer switch is on, and never on screen together with a trust dialog. Trust surfaces always wear the built-in theme."
- §3.4, "A GET never changes state and never starts a process": add "A theme's stylesheet can cause a GET, so this rule is also a security boundary."
- §4.4: add "No theme script is ever loaded. A theme's stylesheet is written by the host, except the raw CSS layer of D-104."
- §5, layout: add `definitions/themes/default/`, `definitions/theme-contract.json`, `docs/THEMES.md`, `scripts/theme-lint.mjs`, `scripts/themed-views-check.mjs` and `scripts/dev/sync-extensions.mjs`; the sibling folder `themes/`.
- §6: the title becomes "Theme contract and default theme". Rule 1 gains: every building block is a `part()`, icons go through `<Icon>`, and trust surfaces are `<Protected>`.
- §6.2, Flows: "a left drag-and-drop Agents & Nodes palette" becomes "a drag-and-drop Agents & Nodes palette"; the side comes from the theme. Where the text says sidebar, it says navigation.
- §6.3: what an Agent node must show holds for both node cards.
- §8, gate: "the `DESIGN.md` token check" becomes "the theme lint".

**`DESIGN.md`**

- Split into Part A (the contract) and Part B (the default theme), as in §8.
- Part A names what both navigations and both node cards must show.
- §3's token table is checked against `definitions/themes/default/theme.json`.
- §4 lists each primitive with its part name.
- §5.7: density and the graph rule are restated as "graph geometry is the host's under any theme".
- §6: the compliance command becomes `node scripts/theme-lint.mjs`.
- Front matter: add `contract: definitions/theme-contract.json` and `defaultTheme: definitions/themes/default`.

**`docs/plan/LINE-C-SPLIT.md`**

- D-091: four homes. The philosophy already names `themes/`; the decision row and acceptance 1 still name three.
- Philosophy, the notice: add the theme notice (data, lighter) and its raw CSS block (stronger).
- Acceptance 7: name the script, `scripts/themed-views-check.mjs`.
- Acceptance 8: add `docs/THEMES.md`.

**`IMPLEMENTATION_PLAN.md`**

- §5: D-095 to D-106, with the user's choices marked as decided on 2026-12-27.
- §6: the epic EPC-025 with the rows of §10.4.
- The sweep rows name folders; if `brief.py` needs file lists, it expands them from the baseline file of the area.

**`docs/plan/RULES.md`**

- HC4: add "The default theme carries the minimalist language; themes are the personalization (`docs/THEMES.md`)."
- Testing strategy: the theme lint and the hash check of the generated theme files join the fast static checks; compiling the default theme again joins the `--rust` gate.
- The gate needs `--rust` also when a diff touches `definitions/themes/` or `definitions/theme-contract.json`.
- The browser checks of §9.4 and §9.5 are milestone checks the orchestrator runs; they are not part of the per-task gate.

**`scripts/orchestration/gate.sh`**

- Replace the token grep with `node scripts/theme-lint.mjs`.
- Add `node scripts/export-theme-contract.mjs --check` and `node scripts/sync-default-theme.mjs --check` (hashes only); with `--rust`, `node scripts/sync-default-theme.mjs --check --compile`.

**`docs/PLUGINS.md`:** a section on checking a plugin's views under every theme (written by PLUGVIEW-03), and a line that a declared view fills the slot it is given and assumes no navigation.

**`docs/LANGUAGES.md`:** one line pointing to `docs/THEMES.md` as the sibling pack kind.

---

## 12. What is still needed from the user

The six questions of the first draft are answered (§2). Three things are open. All three come with the theme descriptions.

**1. The five descriptions.** One per theme, with what the table of §7.2 lists. The pilot can start as soon as one description is in and M2 is reached.

**2. Is today's look one of the five?**

- (a) **Yes (recommended).** Today's look stays the built-in default and is the first of the five. Four more are packs under `themes/`. This is how English and Spanish relate.
- (b) No, the five are all new. The built-in default then stays as a plain sixth look, the one trust dialogs and the safe theme wear, and the user names which of the five a fresh install starts with.

**3. How do the themes that are not built in reach a person's install?**

- (a) **Bundled (recommended).** The installer carries the packs. The first start installs them through the same checks as any pack, with no network. They are listed as included with Prometheon and can be removed.
- (b) Downloaded and installed by hand, like Knowledge, Prompt Lab and Spanish.

Nothing in the theme system changes with either answer. Answer 3 (a) needs one small task in the distribution work of EPC-019, not in this epic.

---

## 13. Summary of the approach

- **What a theme is.** A pack in its own repo, installed like a language pack from a folder or one file, after a short notice, by a person or by a script. Its layers are data: tokens, packaged fonts, icons, pictures and one sound, part styles, and choices among alternatives the core provides.
- **How it reaches the screen.** The daemon parses every value into a typed value, checks it, and writes the stylesheet and a runtime object itself. The app applies them, before first paint from a local copy.
- **How it stays safe.** The data layers can paint but can't hide, move or resize. Trust surfaces always wear the built-in theme, and their confirm buttons arm late. A pack under a contrast floor is refused. The first apply asks to be kept. The built-in theme is one key, one URL or one flag away.
- **Raw CSS.** Off unless the developer switch is on and the person has confirmed that pack's raw CSS. It loads last, after the app is up. It can load nothing from outside the app. It is switched off whenever a trust dialog or a confirmation is on screen, and the safe theme never loads it. Outside those dialogs it can make any control or message lie, and §4.6 says so.
- **How components join.** One contract file names every token, part, variant, state, slot and icon. Components tag themselves with a typed `part()`, draw icons through `<Icon>`, and ask the theme for structure through slots. A lint with a baseline that only falls brings every screen onto the contract, and is then strict.
- **Structure.** A theme can mirror the shell and can choose a top bar in place of the sidebar and a banner node card in place of the standard one. Both draw the same content under the same test ids, and the banner card keeps the standard card's box.
- **What ships.** One built-in theme in the core, written as a pack and compiled by the same compiler. Five first-party themes under `themes/`, data layers only, the first of them built as a pilot. One check draws every plugin view kind in every slot under each theme, and a plugin repo can run it on its own views.
- **The redesign.** It comes later, as a new default theme on an app that is already fully on the contract.
- **Size.** 57 tasks in three milestones, all current work: token themes (23); skins, structure and raw CSS (17); every screen and the five themes (17). The compiler, the raw CSS suspension, the navigation split, the graph and the stylesheet layering are the hard ones. The screen sweep is the long one.

## User answers, second round (2026-12-27)

These are not yet folded into the sections above. Where they differ from the spec, these answers win.
- **Six themes, not five.** Today's look ("Machined Titanium" light / "Carbon Graphite" dark) is a sixth theme, named **"bored"**. It is the built-in default, the look of the safe mode and of the level-1 trust surfaces. The user describes five more themes.
- **Three ship with the app, three are downloadable.** The app ships three of the six, chosen by the orchestrator once the five descriptions arrive. "bored" is always one of them. The bundled ones install on first start through the normal pack checks (THEMEPACK path, the recommended option). The other three are downloadable packs, installed by hand like Spanish and the plugins.
- **Every theme must be perfect.** Each of the six goes through the full contrast check, the themed-views check of every plugin view and slot, and the 1440x900 visual review of every screen in light and dark, before it ships or is offered for download.
- **Correction (user, 2026-12-27, later):** `ink` and `ink_2` are two separate themes, so there are seven themes in all (bored, ink, ink_2, faceplate, bitfire, galley, kiln). The designs are in `Documents/Prometheon/theme-proposals/`. **"bored" is not special.** It is a pack like any other (`themes/bored/`), swappable, and could be offered in a future marketplace. The default theme of a fresh install is configuration, and can be any bundled theme. The core keeps only a minimal plain base look (not a marketed theme) for safe mode, the level-1 trust surfaces and the case where no theme is installed.
- **Default (user, 2026-12-27):** tentatively **kiln**; the final pick comes later. kiln is bundled and is the pilot theme pack.
