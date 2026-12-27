# Line C, main priority: installable themes

Proposed 2026-12-27. This is a spec, not code. Nothing in it is decided until the user answers §12 and the orchestrator records the decisions in the plan.

The user, 2026-12-27: *"I want to add the capability of supporting themes, where themes can totally change and mutate the UI, again this will be downloaded and installed by the user... the components need to be suitable for the themes and be able to mutate with them. I think this is hard to achieve... this work relies mostly on the UI front part, could be hard to implement but will be awesome to have the chance of ultra personalizing the product!"*

**The recommendation in five lines.**

1. A theme is a **data pack**, a fourth kind of extension beside plugins and language packs. It holds no CSS, no selector, no URL and no code.
2. It changes the app in six layers: tokens, assets, part styles, host-made alternatives, shell layout, and the graph and terminal. The host parses every value and writes the stylesheet itself.
3. Components join through one **theme contract** (`definitions/theme-contract.json`): named tokens, parts, variants, states, slots and icons. A lint keeps every component on it.
4. Trust surfaces always wear the built-in look, readability is checked before install, and the built-in theme is always one key press away.
5. The contract is built before the UI redesign, so the redesign becomes the new default theme and converts the screens once.

Sections 3 to 10 answer the nine questions of the brief in order. Section 11 lists the edits this needs in `AGENTS.md`, `DESIGN.md` and the plan. Section 13 is the summary.

---

## 1. What binds this design

### 1.1 The Line C rules (`docs/plan/LINE-C-SPLIT.md`, D-091 to D-094)

- The community builds extensions. We own the core and its interfaces.
- An extension installs from a folder or a file the user picks. There is no marketplace and nothing updates by itself.
- A third-party notice is confirmed before anything is installed.
- No extension code ever runs in the app.
- The folder layout with sibling repos is for development only. The core finds extensions through its install path alone.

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

---

## 2. Decisions proposed

The orchestrator records these in the plan's §5 once the user agrees. The numbers follow D-094.

| ID | Decision | Touches |
|---|---|---|
| D-095 | **Themes are a fourth home.** A theme is an installable data pack in its own repo, `themes/<id>/`, beside `plugins/<id>/` and `languages/<lang>/`. It installs into `FLOW_DATA_DIR/themes/<id>/`. | Amends D-091. |
| D-096 | **A theme is data only.** Tokens, packaged assets, part styles and choices among host-made alternatives. No CSS, no selector, no URL, no script. The host parses every value into a typed value and writes the stylesheet. | New. |
| D-097 | **The theme contract is the public interface.** `definitions/theme-contract.json` names every token, part, variant, state, slot, icon and asset slot, with bounds. It is versioned, read by the daemon and the UI, and documented in `docs/THEMES.md`. | `DESIGN.md`, AGENTS.md §6. |
| D-098 | **The theme paints; the host lays out.** A theme changes sizes only through bounded scales and by choosing host-made alternatives. Graph geometry does not change with a theme. | `DESIGN.md` §5. |
| D-099 | **Protected surfaces, two levels.** *Locked* surfaces always wear the built-in theme. *Guarded* surfaces take the theme's colors and radius but not its fonts, part styles, decorations or alternatives. | New. |
| D-100 | **Readability is enforced, and there is always a way back.** Contrast and status distinctness are checked at install. The first apply asks "keep it?" and reverts on no answer. The built-in theme is reachable by a key, a URL and a launch flag. | New. |
| D-101 | **The built-in look is a pack.** The two current themes become `definitions/themes/default/`, compiled by the same compiler as any theme. The core ships that one theme and no other. | `packages/canvas/src/styles.css`. |
| D-102 | **The setting is a pack id beside the mode.** `appearance.theme` keeps meaning light, dark or system. `appearance.theme_pack` names the pack. | `crates/flow-contracts/src/preferences.rs`. |
| D-103 | **Conversion by ratchet.** A lint counts what is not on the contract, per file, against a committed baseline that can only fall. New files start at zero. The redesign is written on the contract. | Gate. |

---

## 3. What a theme can change, in layers (question 1)

Each layer is optional. A theme that sets only a few colors is a valid theme.

| # | Layer | What the theme sets | How the host applies it |
|---|---|---|---|
| 1 | Tokens | Color, type, radius, density, control sizes, elevation, motion, effects | CSS variables on `:root[data-theme-pack="<id>"]` |
| 2 | Assets | Fonts, an icon set, pictures, one sound | Files the daemon serves; icons the host draws |
| 3 | Part styles | The paint of each named part, per variant and state, plus decorations | Rules the host writes for `[data-part="…"]` |
| 4 | Alternatives | Which host-made alternative fills a slot | React picks the component by slot |
| 5 | Layout | The shell arrangement | Slots and data attributes on the shell |
| 6 | Graph and terminal | Edges, background pattern, port shape, terminal palette and cursor | A typed runtime object read by xyflow and xterm code |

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
- **Pictures.** PNG, JPEG, WebP and AVIF, still images only. They fill named slots: `backdrop.app`, `backdrop.canvas`, `backdrop.sidebar`, `brand.mark`, `empty.default`. A part style may also use a packaged picture as its fill or as a decoration.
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

First cut (they mirror and reposition what exists):

| Slot | Alternatives |
|---|---|
| `nav.side` | `left`, `right` |
| `inspector.side` | `right`, `left` |
| `palette.side` (flow editor) | `left`, `right` |
| `hud.position` | `bottom`, `top` |
| `toast.corner` | the four corners |
| `dialog.placement` | `center`, `top` |
| `page.align` | `center`, `left` |

Tabs as pills or underlines, status as a dot or a shape, and similar looks need no alternative: part styles cover them.

Larger alternatives fit the same mechanism and are left for the redesign to supply (question 5 of §12): a top navigation bar, a dock, floating panels, a second node card design, vertical session tabs.

### 3.5 Graph canvas and terminal

- **Graph.** Background pattern (`dots`, `lines`, `cross`, `none`) with gap and size. Per edge kind (hand-off, loop back, talk line, conditional, next round, running): width, dash pattern, path shape (`bezier`, `smoothstep`, `step`, `straight`) and arrow. Port shape (`circle`, `square`, `diamond`). Node cards, Step frames, Loop frames, edge labels, the minimap and the controls are parts and take part styles.
- **Graph geometry stays the host's.** Card widths, estimated heights, paddings and gaps come from `packages/domain` and from saved positions. Inside the canvas the spacing unit, control sizes and type sizes are reset to the host's values. Font family and all paint still apply.
- **Terminal.** The palette comes from the `term-*` tokens; the host hands them to xterm as `#rrggbb`, the form it reads without a canvas. The theme also sets the font, font size (10 to 16px), line height, cursor style (`block`, `bar`, `underline`) and blink.

### 3.6 The ceiling, stated plainly

This design lets a theme change every color, typeface, corner, border, shadow, texture, icon, picture and motion in the app, rearrange the shell among host-made arrangements, and restyle the graph and the terminal. A theme can't move one button to a new place, invent a widget, or resize one part alone. That ceiling rises when the core adds an alternative or a contract property, which is a minor version change. It is the price of rule 3: components that can be tested once and still work under any theme.

---

## 4. Safety model (question 2)

### 4.1 The choice

| Option | Expressive | Safe | Survives a core update | Verdict |
|---|---|---|---|---|
| A. Tokens only | Low | Yes | Yes | Too little for "totally change" |
| B. The author's CSS, checked | Highest | No: selectors reach everything, and a checker and a browser never parse alike | No: the DOM and Tailwind class names become the interface | Rejected |
| C. **A data manifest the host compiles** | High | Yes, by construction | Yes: names are the interface | **Recommended** |

The rule that makes C safe: **every value is parsed into a typed value and written back by the host.** A color is read into numbers and written from numbers. A length is a number with a bound. A selector is built by the host from contract names. A URL is built by the host from an asset's hash. The only text of the author's that reaches a stylesheet is the name of a locally installed font, limited to letters, digits, spaces, `-` and `_`, and always quoted. The pack's name, author and description are drawn as text.

### 4.2 What each threat meets

| Threat | Answer |
|---|---|
| Loading a remote URL (a privacy leak) | A theme can't write a URL. Assets are packaged and served by hash from `/api/themes/<id>/assets/`. As a second wall, the app page gets a Content-Security-Policy that allows pictures, fonts and media from its own origin only. |
| Hiding or covering a control | No property that hides, moves or stacks exists in the style language. Decorations sit behind content and ignore the pointer. |
| Spoofing a trust surface | Locked surfaces ignore the theme (§4.3). |
| A font that draws other words (glyph substitution) | Locked and guarded surfaces use the host's fonts. |
| Unreadable text | Contrast floors at install (§4.4). Type sizes have a lower bound. |
| Making danger look safe | The status signals must stay distinct (§4.4). Status shapes (`StatusIndicator`) are the host's and stay. |
| Losing the focus ring | The host writes the focus rule itself, after the theme's rules. The theme sets only its color, which must reach 3:1. |
| Motion that can't be stopped | Animations come from a fixed list, pictures are still images, and the reduced-motion rules are `!important` rules of the host. The compiler never writes `!important`. |
| A script in an asset | No SVG files. Icons are path data checked against the path grammar. Every asset is checked by its first bytes and served with `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`. |
| A picture of a fake dialog | A picture can show anything but takes no input and no click. The app never asks for a credential, so there is nothing to ask for. The notice says a theme changes pictures. |
| A huge or deeply nested pack | Size caps on every file, on counts and on the compiled stylesheet (§6.5). |
| A secret in a pack | The same scan as every imported definition (`definitions/secret-patterns.json`). |
| The app made unusable | Keep-or-revert on first apply, and the safe theme (§4.5). |

### 4.3 Protected surfaces

A component marks a protected subtree with `<Protected level="locked">` or `level="guarded"` from `@prometheon/ui`. The compiled rules of every theme leave those subtrees out.

**Locked: always the built-in theme, in the current light or dark mode.**

- The third-party notices: plugin (`packages/canvas/src/settings/PluginTrustReview.tsx`, `PluginInstallDialog.tsx`, `PluginUpdateDialog.tsx`), language pack and theme pack.
- Plugin grant prompts and definition change proposals (Line C step 2).
- The execution disclaimer (`packages/canvas/src/trust/ExecutionDisclaimerPanel.tsx`).
- The theme's own keep-or-revert bar and the safe-theme banner.

**Guarded: the theme's colors and radius, the host's fonts, no part styles, decorations or alternatives.**

- Destructive confirmations: `AlertDialog` in `packages/ui/src/ShadcnOverlays.tsx`, `settings/DeleteImpactDialog.tsx`, `settings/ProjectRecordsChoice.tsx`.
- Errors and refusals: `ErrorBanner`, `ErrorBoundary`, `FieldErrorText` (where a refused secret is named).
- Human decisions: `session/AnswerGatePanel.tsx`, `session/TurnGateBanner.tsx`, emergency stop.
- State strips: `ConnectionStatusStrip.tsx`, `RecoveryBannerStrip.tsx`, `components/LimitHoldStrip.tsx`, `NotificationPrompt.tsx`.

The contract lists these files with their level. The lint fails when a listed file stops rendering `<Protected>`.

Why two levels: the app has about 90 dialogs and drawers (31 `Dialog`, 29 `AlertDialog`, 31 `DrawerShell`). If every confirmation looked built-in, a themed app would look half themed. If the install notice looked themed, a theme could dress it up.

### 4.4 Readability floors, checked at install

The checks are pure functions in `flow-engine`, the same ones the `theme check` command runs. They run per mode, with translucent colors laid over the surface they sit on.

- **Text pairs, 4.5:1.** The 15 pairs of `packages/ui/src/themeTokens.test.ts` (foreground on background, on canvas, on card; muted text on its four surfaces; each filled control's label), plus terminal text on the terminal background.
- **Signals, 3:1.** Each status signal and the focus ring on background, card and popover. Terminal colors 1 to 7 and 9 to 15 on the terminal background.
- **Distinct signals.** Running, success, warning and error must differ from each other by a minimum OKLab distance, and so must destructive and success.
- **Pictures behind text.** A backdrop picture has an opacity cap of 0.5. Contrast is computed against the darkest and the lightest the backdrop could be at that opacity.

The exact pair list and distances are fixed in task THEMECONTRACT-05 so that the built-in theme passes with today's values. A pack under a floor is **refused**, with the mode, the pair and the ratio named (question 2 of §12).

### 4.5 Preview, keep-or-revert, and the safe theme

1. **Preview before install.** The install dialog shows the notice, the report and a **specimen**: one panel with every part in every variant, drawn with the theme in a scoped subtree, in light and in dark. Nothing is written.
2. **Keep or revert.** The first time a pack version is applied, a locked bar asks "Keep this theme?" and counts down 15 seconds. No answer puts the previous theme back.
3. **The safe theme.** Any of these shows the built-in theme at once and changes no setting:
   - a key combination that works even while typing (proposed `Mod+Alt+Shift+0`; checked against browsers and the three systems when built);
   - `?theme=safe` in the address, read by the boot script before first paint;
   - `--safe-theme` on the desktop app, which opens the window with that address;
   - `flow-daemon theme reset`, which clears `appearance.theme_pack`.

   A locked banner says the safe theme is on and offers "Use my theme again" and "Remove the theme".
4. **A pack that stops passing** after a core update is listed with its reason and not applied. The app shows the built-in theme.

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
      "kinds": ["agent", "input", "loop", "gate", "start", "end", "subflow"],
      "states": ["selected", "running", "succeeded", "failed", "disabled"],
      "scope": "graph",
      "decorable": true
    }
  },
  "slots": { "nav.side": { "alternatives": ["left", "right"], "default": "left" } },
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
- **Data:** `badge`, `pill`, `kbd`, `stat`, `separator`, `skeleton`, `empty`, `alert`, `progress`, `avatar`, `status`, `token-chip`, `port-pill`, `code`.
- **Graph:** `graph-canvas`, `node-card`, `node-header`, `node-footer`, `step-frame`, `loop-frame`, `port`, `edge-label`, `minimap`, `graph-controls`, `step-rail`, `step-rail-node`.
- **Session:** `turn-line`, `turn-node`, `board-column`, `board-card`, `timeline-item`, `chat-bubble`, `diff-line`.
- **Terminal:** `terminal`.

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
| C7 | **No component assumes a side.** The side of the navigation, inspector and palette is read from the shell. |
| C8 | **A decorable part leaves `::before` and `::after` free** and is `relative isolate`. |
| C9 | **Text containers bend.** They truncate or wrap at any font and at type sizes up to 1.25 times the default. Fixed heights around text are for the graph only. |
| C10 | **Trust and decision surfaces are wrapped in `<Protected>`.** |
| C11 | **Script-drawn visuals read the theme runtime.** xterm, xyflow props and SVG drawn from script use `useThemeRuntime()`, `currentColor` or `var(--token)`. |
| C12 | **Every primitive has a specimen entry** that shows each variant and state. |

The API, all in `@prometheon/ui` (`packages/ui/src/theming/`):

```tsx
// Typed against the generated contract: an unknown part or variant is a compile error.
part('button', { variant: 'primary', size: 'md' })
// -> { 'data-part': 'button', 'data-variant': 'primary', 'data-size': 'md' }

<Icon name="trash-2" className="size-3.5" />      // the built-in icon, or the theme's
const side = useThemeSlot('nav.side');            // 'left' | 'right'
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
3. **Layers are declared in order:** `theme, base, components, utilities, vendor, host, pm-pack`. The `@xyflow/react` and xterm stylesheets go into `vendor`. Today's host rules (`.react-flow__*`, `.prometheon-*`) go into `host`. A theme's rules arrive in `pm-pack` and so beat utilities and host rules.
4. **Guards stay above everything.** The reduced-motion rules and the node chrome resets are `!important` already. The compiler never writes `!important`, so no theme rule can beat them.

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
| Screens: tag controls and surfaces | About 210 files; about 580 raw controls and 700 surface recipes | By hand, by area (SWEEP-01 to 09) |

Of the 356 source files, 240 need tags placed by hand. 17 of them are primitives (PARTS-02 to 04). 14 leave the core with the two plugins under D-094 (`packages/canvas/src/plugins/knowledge` and `prompt_lab`, `packages/inspectors/src/pluginViews/`) and are not converted. The other 209 are the sweep. 28 more files change by codemod alone and 88 are not touched.

**Tag, don't rewrite.** The sweep adds `part()` to the element that exists. It does not replace hand-written markup with primitives. That keeps every pixel and every `data-testid`, and it leaves the rewriting to the redesign, which will rebuild these screens anyway.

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
└── assets/
    ├── fonts/PhosphorMono.woff2
    ├── images/grid.webp
    └── sounds/blip.ogg
```

The same pack can be passed around as one file, `<id>.prometheon-theme-pack.json`, which holds the manifest, the theme, the icon set and each asset as base64. That is the only archive form. There is no zip, as for language packs: no archive library and none of the bugs that come with unpacking. `flow-daemon theme pack <folder>` writes the file.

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
  "slots": { "nav.side": "right", "hud.position": "top" },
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

### 6.4 Lifecycle

1. **Pick.** In **Settings → Appearance**, "Install a theme…" opens the host folder picker, or takes a single-file pack.
2. **Preview.** The app shows the notice, the report (what applies, what is unknown to this core and ignored, the contrast results, the assets and their sizes) and the specimen. Nothing is written.
3. **Confirm.** The pack is copied to `{FLOW_DATA_DIR}/themes/<id>/`: the manifest, the theme, the icon set, the assets and `install.json` (when it was installed, the hash of the notice the user confirmed, the hash of the pack). The compiled stylesheet is not stored: it is derived on read and cached in memory.
4. **List.** The theme appears in the picker with its name, author, version and modes.
5. **Apply.** Picking it saves `appearance.theme_pack` and switches the app at once. The first apply of a pack version asks keep-or-revert (§4.5).
6. **Update.** Installing a pack whose id is installed replaces it, after the notice, when the request says `replace`. The notice names what changed: the version, the author if it differs, and anything new in `touches`. Nothing updates by itself.
7. **Uninstall.** Removing a pack deletes its folder. If it was the active theme, the app shows the built-in theme.

Diagnostics lists the installed themes (id, name, version, author, what each touches, which is active, whether the safe theme is on), so a problem report shows when the look on screen is not Prometheon's.

### 6.5 Routes, command and limits

| Route | Body → answer |
|---|---|
| `GET /api/themes` | → the core version, the contract version, the built-in theme, the installed packs with compatibility and report. A read. |
| `POST /api/themes/preview` | A source → the manifest, compatibility, report, notice, and the compiled theme for the specimen. Nothing is written. |
| `POST /api/themes` | The source, `confirmed_notice_hash`, `replace` → `201` the installed pack. |
| `GET /api/themes/{id}` | → the installed pack. |
| `GET /api/themes/{id}/compiled` | → the stylesheet, its hash, the fonts to preload and the runtime object. |
| `GET /api/themes/{id}/assets/{hash}.{ext}` | → the asset's bytes, immutable, `nosniff`, `Content-Security-Policy: sandbox`. |
| `DELETE /api/themes/{id}` | → `204`. |

A source is `{ "kind": "folder", "path" }`, `{ "kind": "file", "path" }` or `{ "kind": "inline", "pack" }`, as for language packs. Applying a theme is the settings PATCH that exists; it has no route of its own.

```sh
flow-daemon theme check ./phosphor                    # the checks of install against this core's contract
flow-daemon theme check ./phosphor --strict           # also fail on any unknown or ignored entry
flow-daemon theme check ./phosphor --contract ./theme-contract.json   # against another core's contract
flow-daemon theme check ./phosphor --emit ./out       # also write the compiled stylesheet and runtime, to read
flow-daemon theme pack ./phosphor -o phosphor.prometheon-theme-pack.json
flow-daemon theme reset                               # back to the built-in theme
```

`check` reads only the files named, binds no port and never touches `FLOW_DATA_DIR`. Exit codes as for `language check`: `0` passes, `1` refused, `2` bad usage.

Limits: manifest 16 KiB; `theme.json` 512 KiB; `icons.json` 1 MiB; a font 2 MiB; a picture 4 MiB; a sound 512 KiB (and playback stops at 5 seconds); 64 assets; 16 MiB a pack; 256 KiB of compiled stylesheet; 64 themes installed.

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
| `nothing_to_use` | Nothing in the pack is something this core can apply. |
| `notice_not_confirmed`, `already_installed`, `not_installed`, `too_many_packs` | As for language packs. |

Reported, and the pack installs: names this core does not know (ignored), names reached through an alias, and how many entries of each layer apply. Compatibility comes from `core` exactly as for language packs (`compatible`, `outdated`, `needs_newer_core`).

### 6.7 The setting and a first paint with no flash

- `localStorage['prometheon.theme.v1']` and `appearance.theme` keep their meaning: the **mode**, `light`, `dark` or `system`. Nothing that reads them changes.
- New: `appearance.theme_pack` in `AppearancePreferences` (`crates/flow-contracts/src/preferences.rs`), optional. Missing or null means the built-in theme. The settings file wins, as for every setting (D-067).
- New first-paint copy: `localStorage['prometheon.themepack.v1']`, the same pattern as `prometheon.prefs.v1`. It holds the pack id, its modes, the hash and text of the compiled stylesheet, the fonts to preload and the runtime object.
- A pack with one mode decides the mode while it is active. The mode toggle shows the other choices as unavailable. The saved mode is not changed, so going back to a two-mode theme restores it.
- `appearance.theme_pack` naming a pack that is not installed or not usable shows the built-in theme, and Appearance says why. The setting is kept.

The boot script in `packages/canvas/index.html` (it already sets the mode, density and motion before first paint) gains these steps:

1. If the address has `?theme=safe`, skip the rest.
2. Read the copy. Work out the mode: the pack's own if it has one mode, else the saved mode.
3. Set `data-theme-pack="<id>"` on the root element and put the stylesheet text into a `<style>` in `<head>`.
4. On any error, remove both and carry on with the built-in theme.

Once the app is up it asks the daemon for the active pack's hash. A different hash replaces the copy and the style. A pack that is gone clears them. Fonts load from the HTTP cache after the first visit; on the very first load the fallback font shows until the font arrives.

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

An update shows the same notice with what changed: "Update from 1.0.0 to 1.1.0. New in this version: sounds." and, when it applies, "The author changed from {a} to {b}."

---

## 7. What the core ships (question 5)

- **One theme, built in.** The two current looks, Machined Titanium and Carbon Graphite, become the light and dark modes of the pack `definitions/themes/default/` (`prometheon-theme.json` and `theme.json`). Its id is `default`. It can't be removed or replaced.
- **Written against the same contract.** The default pack goes through the same checks and the same compiler as any theme. `scripts/sync-default-theme.mjs` runs the compiler (the `compile-theme` program of `flow-engine`, as `scripts/verify-types.mjs` runs `export-types`) and writes `packages/canvas/src/theme.generated.css` and `packages/ui/src/theming/builtinRuntime.generated.ts` (the terminal palette, edge styles and slot defaults). Both are committed. Each carries a hash of its inputs and of its own body, so `--check` catches a stale or hand-edited file in the fast gate without Rust; with `--rust` it compiles again and compares.
- **What dogfooding means here.** The default pack holds every token value. The default *recipes* (which tokens a button uses) stay in the components' classes. Moving all paint out of the components would mean rewriting about 30,000 utility classes for no gain a theme author would see: part styles already override any recipe.
- **A test keeps it honest.** Compiling the default pack must give exactly the committed file, and the token table of `DESIGN.md` §3 is checked against `theme.json`.
- **A starting point in the core repo:** `docs/theme-template/`, a small pack that passes `theme check`, as `docs/plugin-template/` is for plugins.
- **Two reference repos outside the core,** each a pack like anyone else's, as Spanish is for languages:
  - `themes/high-contrast/`: tokens only, both modes, every text pair at 7:1 or better. It proves the readability checks and is useful by itself.
  - `themes/phosphor/` (the name and the look are the user's call, question 6 of §12): one expressive theme that uses every layer. A packaged font, an icon set, part styles with decorations, the navigation on the other side, stepped edges, a terminal palette, a backdrop picture and a sound. It proves the contract reaches far enough.

The core's gate tests the core and its fixture themes only. Each theme repo tests itself with `theme check --strict`.

---

## 8. Themes and the planned redesign (question 6)

**Build the contract first, then redesign on it.**

1. **Now:** the contract, the token foundation, the primitives, the pack plumbing, the shell, the graph and the terminal (milestones M1 and M2 of §10). After that, a theme reaches every screen through tokens and reaches the shell, the primitives, the graph and the terminal through parts.
2. **The redesign is the new default theme.** Its visual language is written as `definitions/themes/default/` version 2, plus new primitives and new host-made alternatives where the structure changes. It is designed inside the contract, so everything it does a third-party theme can do too.
3. **The redesign is the sweep.** Each screen it rebuilds is rebuilt on primitives and parts, and the lint's baseline for that area falls to zero. Screens are converted once, not twice.
4. **`DESIGN.md` splits in two.**
   - **Part A, the theme contract:** what holds under any theme. Tokens only, parts and states, protected surfaces, the readability floors, the layout rules (one primary action per view, one visible action per row, progressive disclosure, keyboard discipline), `tabular-nums` on live numbers, graph geometry.
   - **Part B, the default theme:** Machined Titanium and Carbon Graphite as values and taste. The token table, the calm-surface rules, "no neon gradients", sentence-case headings. These bind the default theme and the core's own screens; they do not bind a third-party theme.
5. **The redesign may raise `contract_version`.** If it renames or removes parts, themes written for version 1 still load through aliases and lose only what no longer exists.

If the redesign is far off, the sweep (M3) can run now by tagging in place, at the cost of touching those 210 files a second time later. That is question 1 of §12.

---

## 9. Testing (question 7)

The core tests the contract with fixture themes. It does not test real themes.

**Fixture themes** in `tests/fixtures/themes/`:

| Fixture | What it is | What it proves |
|---|---|---|
| `default` | The built-in pack | The compiler reproduces today's look |
| `sentinel` | Every token and every part set to a value seen nowhere else | Each token and part reaches the screen |
| `extreme` | Every bounded value at its limit, the largest fonts, every slot on its other alternative | Layout holds at the edges of the bounds |
| `hostile/` | About 40 packs that each try one attack: a URL in every string position, a broken-out declaration, `@import`, an escape sequence, a path outside the pack, a picture that is really SVG, an animated picture, a wrong font, a pack over each cap | Each is refused with the expected code |

**Rust, pure (`flow-engine`):**

- Table tests for every parser and every refusal.
- Golden files: each fixture's compiled stylesheet and runtime object, as `tests/fixtures/compiled-flows/` does for flows.
- An output check over every accepted fixture: no `url(` outside the theme's asset route, no `@import`, no `!important`, no `<`, every selector built from contract names.
- The contrast numbers match `packages/ui/src/themeTokens.test.ts` for today's pairs.

**Daemon:** install, list, preview, replace and remove through the routes; the notice hash; links refused; the asset headers; diagnostics; `theme check` exit codes.

**Vitest (jsdom, 1440x900):**

- The lint (`themeContract.test.ts`).
- `part()` and the generated types.
- The runtime store: apply, keep, revert on timeout (fake timers), the safe theme, a one-mode pack.
- The boot script, run against a fake `localStorage`.
- The Appearance section with a fake client: preview, notice, install, apply, remove.
- Protected surfaces render `<Protected>`.

**Visual checks, one viewport, 1440x900,** through `scripts/orchestration/capture.sh` (headless browser, isolated daemon, fake CLIs). jsdom can't compute Tailwind styles, so these run in a real browser:

- **Reach.** With `sentinel` applied, the driver reads `getComputedStyle` of every part on the specimen and compares it with the sentinel values. This is a comparison of values, not of pixels.
- **Integrity.** With `extreme` applied, on Home, Settings, the flow editor and a session: nothing overflows the window, every interactive part is at least 24 by 24px, the focus ring shows, and a locked surface has the same computed styles as under the default theme.
- **No change.** The four screens under `default` match the values captured before TOKENS-01.
- Screenshots of the three fixtures are saved for a person to look at. They are not compared pixel by pixel.

**A theme repo's own validation:**

- `flow-daemon theme check . --strict`, the same checks as install.
- It keeps the `theme-contract.json` of the core version it targets, as a language repo keeps `en.json`, and passes it with `--contract`.
- `definitions/theme.schema.json`, a JSON Schema generated from the contract, gives completion and a structure check in an editor or in CI without the binary.

---

## 10. Task breakdown (question 8)

Proposed epic: **EPC-025 Themes**, branch `epic/EPC-025-themes`. The orchestrator gives the final ids and inserts the rows. 41 tasks in 8 features.

### 10.1 Where it sits in Line C

- **After LINEC-CONTRACTS lands.** THEMECONTRACT-01 builds on its pack types. The types both kinds share move to `crates/flow-contracts/src/packs.rs` (core range, compatibility, install record, the three sources) while they are still unmerged and cheap to move.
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

- **The form and matrix renderers of D-094** are new components. They should be written with primitives and `part()`. If they land before PARTS-01, SWEEP-08 covers them.
- **Not during the move** of the core repo into `prometheon/` (step 4): the two codemods run before it or after it.
- **Step 3's outside repos** gain `themes/high-contrast` and `themes/phosphor` beside `languages/es`, `plugins/knowledge` and `plugins/prompt-lab`.

### 10.2 Milestones

| Milestone | The user can | Tasks |
|---|---|---|
| **M1 Token themes** | Install, preview, apply and remove a theme that changes colors, type, radius, density, elevation, motion and fonts on every screen, with every safety rule in force. Part styles work on the primitives. The lint is in the gate. | THEMECONTRACT-01 to 05, TOKENS-01 to 03, PARTS-01 to 07, THEMEPACK-01 to 04, APPEARANCE-01 to 04 (23) |
| **M2 Skins** | Also change icons, pictures and the sound, rearrange the shell, and restyle the graph and the terminal. The guide and the two reference themes exist. | SKIN-01 to 06, THEMEKIT-01 to 03 (9) |
| **M3 Every screen** | Restyle every surface and control of every screen. The lint is strict. | SWEEP-01 to 09 (9) |

### 10.3 Order, three building agents at most

Tasks on one row touch different files and can run together.

| Wave | Tasks |
|---|---|
| 0 | THEMECONTRACT-01, then THEMECONTRACT-02 |
| 1 | THEMECONTRACT-03 · PARTS-01 · TOKENS-01 |
| 2 | THEMECONTRACT-04 · PARTS-02 · PARTS-03 |
| 3 | THEMECONTRACT-05 · PARTS-04 · THEMEPACK-04 |
| 4 | THEMEPACK-01 · TOKENS-03 · APPEARANCE-04 |
| 5 | TOKENS-02 alone on the UI packages · THEMEPACK-02 · THEMEPACK-03 |
| 6 | PARTS-05 · PARTS-07 · THEMEKIT-02 |
| 7 | PARTS-06 · APPEARANCE-01 · SKIN-04 |
| 8 | APPEARANCE-02 · APPEARANCE-03 · SKIN-03 (**M1**) |
| 9 | SKIN-01 · SKIN-02 |
| 10 | SKIN-05 alone on the UI packages; then SKIN-06 · THEMEKIT-01; then THEMEKIT-03 (**M2**) |
| 11 to 13 | SWEEP-01 to 08, three at a time; then SWEEP-09 (**M3**) |

### 10.4 The rows

Columns as in `IMPLEMENTATION_PLAN.md` §6. Model `fable` marks contract work; `opus-xhigh` is the routing in force for building (`docs/plan/RULES.md`). `[size-ok]` in a row is the mark the gate reads for a diff over the line cap (D-040); the orchestrator confirms each with its reason in `STATUS.md`.

#### FTR-THEMECONTRACT Theme contract, checks and compiler — T1, missing, L — branch `feature/EPC-025-THEMECONTRACT`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **THEMECONTRACT-01** | Add theme pack wire types and share the pack types with language packs | contract | fable | `crates/flow-contracts/src/packs.rs (new)`, `crates/flow-contracts/src/themes.rs (new)`, `crates/flow-contracts/src/languages.rs`, `crates/flow-contracts/src/preferences.rs`, `crates/flow-contracts/src/diagnostics.rs`, `crates/flow-contracts/src/lib.rs`, `packages/contracts/src/bindings.ts` | LINEC-CONTRACTS on `dev` | `packs.rs` holds the core range, compatibility, install record and source kinds both pack kinds use; the language JSON shapes do not change. · `themes.rs` defines the id, manifest, authored theme, source, report, refusal (§6.6), notice, preview, install request, installed pack, list answer, compiled theme and runtime object. · `AppearancePreferences.theme_pack` and `DiagnosticsExtensions.theme_packs` are optional with serde defaults. · The Specta check passes. |
| **THEMECONTRACT-02** | Write the theme contract and the built-in default pack | config | fable | `definitions/theme-contract.json (new)`, `definitions/themes/default/prometheon-theme.json (new)`, `definitions/themes/default/theme.json (new)`, `scripts/export-theme-contract.mjs (new)`, `packages/contracts/src/themeContract.generated.ts (new)`, `packages/contracts/src/index.ts` | THEMECONTRACT-01 | The contract lists every token with its CSS variable and bounds, and every part, slot, icon name, asset slot, contrast pair and protected file of this spec. · The default pack holds today's light and dark values; a test compares every custom property of each mode (63 light, 62 dark) with `packages/canvas/src/styles.css`. · The export writes the typed unions and `--check` exits 1 when stale. · The daemon embeds the contract as it embeds the other definitions. |
| **THEMECONTRACT-03** | Pure checks for theme packs | engine | opus-xhigh | `crates/flow-engine/src/pack_common.rs (new)`, `crates/flow-engine/src/language_pack.rs`, `crates/flow-engine/src/theme_values.rs (new)`, `crates/flow-engine/src/theme_pack.rs (new)`, `crates/flow-engine/src/lib.rs`, `tests/fixtures/themes/hostile/ (new)` | THEMECONTRACT-02 | The parsers for color, length, shadow, gradient, font, picture and path data accept only the forms of §6.3 and return typed values; none returns its input text. · Manifest, id, size, asset (first bytes, animated picture, link, path outside the pack), secret, bounds and `touches` checks answer the codes of §6.6 with the JSON path. · Unknown names are reported, not refused. · Every pack in `hostile/` is refused with its expected code. · The language checks pass unchanged through `pack_common`. |
| **THEMECONTRACT-04** | Pure compiler from a theme to a stylesheet and a runtime object | engine | opus-xhigh | `crates/flow-engine/src/theme_compile.rs (new)`, `crates/flow-engine/src/bin/compile-theme.rs (new)`, `crates/flow-engine/src/lib.rs`, `tests/fixtures/themes/sentinel/ (new)`, `tests/fixtures/themes/extreme/ (new)`, `tests/fixtures/compiled-themes/ (new)` | THEMECONTRACT-03 | Every selector is built from contract names; the output has no `url(` outside the theme's asset route, no `@import`, no `!important`, and no author text but an allowed font name. · Part rules leave out protected subtrees; the focus rule is written after the theme's rules. · A scope argument compiles the same theme for the root, for a preview subtree, or as the built-in theme, whose rules also reset locked and guarded surfaces. · The runtime object gives the terminal its colors as `#rrggbb`. · The `compile-theme` program writes both outputs for a pack folder, as `export-types` does for the bindings. · Golden files pin the output of `default`, `sentinel` and `extreme`. |
| **THEMECONTRACT-05** | Contrast and distinctness floors | engine | opus-xhigh | `crates/flow-engine/src/theme_contrast.rs (new)`, `crates/flow-engine/src/theme_pack.rs`, `crates/flow-engine/src/lib.rs` | THEMECONTRACT-04 | The WCAG ratio is computed from OKLCH with alpha laid over the pair's surface and through a backdrop picture's worst case. · A pack under 4.5:1 on a text pair or 3:1 on a signal pair is refused with the mode, the pair and the ratio. · The four run signals, and destructive against success, keep a minimum OKLab distance. · The default pack passes, and the ratios of today's 15 pairs match `themeTokens.test.ts`. |

#### FTR-TOKENS Token foundation — T1, missing, M — branch `feature/EPC-025-TOKENS`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **TOKENS-01** | Make every token a run-time variable | ui | opus-xhigh | `packages/canvas/src/styles.css`, `packages/ui/src/themeTokens.test.ts` | THEMECONTRACT-02 | Radius and font tokens are outside `@theme inline`, so `rounded-*`, `font-sans` and `font-mono` compile to variables. · Every token of the contract exists with today's value: the steps `text-4xs`, `text-3xs`, `text-2xs` and `text-mid`, `radius-pill`, `control-height-*`, `font-heading`, the durations and easing, the `avatar-*` and `term-*` colors. · The port shadow and the four minimap literals become tokens. · Computed styles on Home, Settings, the flow editor and a session are the same before and after. |
| **TOKENS-02** | Replace pixel type sizes and literal radii with named steps `[size-ok]` | ui | opus-xhigh | `scripts/codemods/type-scale.mjs (new)`, every non-test file of `packages/ui/src`, `packages/nodes/src`, `packages/inspectors/src` and `packages/canvas/src` that holds such a class | TOKENS-01; LANGUAGE on `dev`; no other task open on those four packages | No `text-[<n>px]`, bare `rounded` or `rounded-[…]` remains (1,016 and 70 today). · 9, 10, 11 and 13px map exactly; the 34 half-pixel uses move by half a pixel and are listed in the commit. · Every UI test passes unchanged. |
| **TOKENS-03** | Generate the built-in values from the default pack and put the stylesheet in layers | ui | opus-xhigh | `packages/canvas/src/styles.css`, `packages/canvas/src/theme.generated.css (new)`, `packages/ui/src/theming/builtinRuntime.generated.ts (new)`, `scripts/sync-default-theme.mjs (new)`, `packages/ui/src/themeTokens.test.ts` | THEMECONTRACT-04, TOKENS-01 | The `:root` and `.dark` values of `styles.css` come from the generated file, which also resets locked and guarded surfaces. · `sync-default-theme.mjs` runs `compile-theme` on the default pack and writes both generated files; `--check` exits 1 when either is stale. · Layers are `theme, base, components, utilities, vendor, host, pm-pack`; the xyflow and xterm stylesheets are in `vendor`; no host rule is left unlayered except the `!important` guards. · Computed styles on the same four screens are the same before and after. |

#### FTR-PARTS Component contract in the primitives — T1, missing, L — branch `feature/EPC-025-PARTS`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **PARTS-01** | Add `part()`, `<Protected>` and `<Icon>` to `@prometheon/ui` | ui | opus-xhigh | `packages/ui/src/theming/part.ts (new)`, `packages/ui/src/theming/Protected.tsx (new)`, `packages/ui/src/theming/Icon.tsx (new)`, `packages/ui/src/theming/index.ts (new)`, `packages/ui/src/theming/theming.test.tsx (new)`, `packages/ui/src/index.ts`, `packages/ui/package.json` | THEMECONTRACT-02; LANGUAGE on `dev` | `part()` is typed by the generated contract: an unknown part, variant, size or state does not compile. · `<Protected>` writes `data-protected` with its level. · `<Icon name>` draws the built-in icon for every icon name of the contract. · `lucide-react` becomes a dependency of `packages/ui` (an outside library; the package graph of HC6 does not change; the orchestrator links it). |
| **PARTS-02** | Give the control primitives their parts | ui | opus-xhigh | `packages/ui/src/Button.tsx`, `packages/ui/src/Badge.tsx`, `packages/ui/src/ShadcnInputs.tsx`, `packages/ui/src/NativeSelect.tsx`, `packages/ui/src/PromptTextarea.tsx`, `packages/ui/src/classNames.ts`, `packages/ui/src/partsControls.test.tsx (new)` | PARTS-01, TOKENS-01 | `Button`, `Badge`, `Input`, `Textarea`, `Select`, `NativeSelect`, `ToggleGroup`, the field parts and `FIELD_CLASS` users carry their part, variant, size, tone and state. · Control heights read `control-height-*`. · Badges use `radius-pill`. · No class or test id changes otherwise. |
| **PARTS-03** | Give the layout and data primitives their parts | ui | opus-xhigh | `packages/ui/src/ShadcnLayout.tsx`, `packages/ui/src/Panel.tsx`, `packages/ui/src/PageLayout.tsx`, `packages/ui/src/StatusBadge.tsx`, `packages/ui/src/TokenChip.tsx`, `packages/ui/src/PortPill.tsx`, `packages/ui/src/IdenticonAvatar.tsx`, `packages/ui/src/partsLayout.test.tsx (new)` | PARTS-01, TOKENS-01 | `Card`, `Panel`, `Alert`, `Kbd`, `Empty`, `Skeleton`, `Separator`, the page scaffolding, the status badges and the chips carry their parts. · `IdenticonAvatar` reads the `avatar-*` tokens. · Status shapes are unchanged. |
| **PARTS-04** | Give the overlay primitives their parts and guard the decision surfaces | ui | opus-xhigh | `packages/ui/src/ShadcnOverlays.tsx`, `packages/ui/src/DrawerShell.tsx`, `packages/ui/src/FolderPickerModal.tsx`, `packages/ui/src/ErrorBanner.tsx`, `packages/ui/src/ErrorBoundary.tsx`, `packages/ui/src/FieldErrorText.tsx`, `packages/ui/src/partsOverlays.test.tsx (new)` | PARTS-01 | Tabs, dialog, popover, menus, command, tooltip, toast and drawer carry their parts and open state. · `AlertDialogContent`, `ErrorBanner`, `ErrorState` and `FieldErrorText` render guarded. · Focus trap and keyboard behaviour are unchanged. |
| **PARTS-05** | Add the theme runtime store | ui | opus-xhigh | `packages/ui/src/theming/runtime.ts (new)`, `packages/ui/src/theming/runtime.test.tsx (new)`, `packages/ui/src/theming/index.ts`, `packages/ui/src/theme.tsx` | PARTS-01, TOKENS-03 | The store holds the active compiled pack, puts its stylesheet and `data-theme-pack` on the page and takes them away. · `useThemeRuntime()` and `useThemeSlot()` answer the pack's values, or the built-in ones. · A preview provider gives a subtree another compiled theme. · A one-mode pack decides the resolved mode and leaves the saved mode alone. · `useTheme()` keeps its shape. · The store knows nothing of the daemon (HC6). |
| **PARTS-06** | Build the specimen | ui | opus-xhigh | `packages/canvas/src/settings/ThemeSpecimen.tsx (new)`, `packages/canvas/src/settings/themeSpecimen.test.tsx (new)` | PARTS-02 to 05 | One panel shows every part of the contract in every variant, size and state, with a node card, an edge of each kind and a terminal sample. · It renders under a preview scope with a given compiled theme and mode. · A test fails when a contract part has no specimen entry. |
| **PARTS-07** | Add the theme lint with a falling baseline | test | opus-xhigh | `scripts/theme-lint.mjs (new)`, `scripts/theme-lint-baseline/ (new)`, `packages/ui/src/themeContract.test.ts (new)` | TOKENS-02, PARTS-02 to 04, APPEARANCE-04 | Rules T1 to T7 of §5.5; T1, T4, T6 and T7 are at zero. · One baseline file per sweep area holds today's T2 and T3 counts per file; a count that rises fails, a new file starts at zero. · The script runs in under two seconds and names the file, the line and the rule. · The orchestrator adds it to the gate's static checks in place of the token grep. |

#### FTR-THEMEPACK Pack store, routes and command — T1, missing, M — branch `feature/EPC-025-THEMEPACK`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **THEMEPACK-01** | Store and serve theme packs | daemon | opus-xhigh | `crates/flow-daemon/src/pack_store.rs (new)`, `crates/flow-daemon/src/themes_routes.rs (new)`, `crates/flow-daemon/src/routes.rs`, `crates/flow-daemon/src/lib.rs`, `crates/flow-daemon/src/error.rs`, `crates/flow-daemon/tests/themes_integration.rs (new)` | THEMECONTRACT-05 | The routes of §6.5 answer. · An install is staged and renamed into `{FLOW_DATA_DIR}/themes/<id>/`; a link, a path outside the pack or an unconfirmed notice writes nothing. · Installed packs are checked again on every read; one that no longer passes is listed with its reason. · Assets are served by hash with `nosniff`, `sandbox` and an immutable cache. · A GET changes nothing. · `pack_store` is the one the language packs use. |
| **THEMEPACK-02** | Add `theme check`, `pack` and `reset`, the diagnostics list and the setting | daemon | opus-xhigh | `crates/flow-daemon/src/cli.rs`, `crates/flow-daemon/src/main.rs`, `crates/flow-daemon/src/diagnostics.rs`, `crates/flow-daemon/src/preferences_routes.rs`, `crates/flow-daemon/tests/theme_cli_integration.rs (new)` | THEMEPACK-01 | The commands of §6.5 with their exit codes; `check` binds no port and never touches the data folder. · Diagnostics lists installed themes and the active one. · `appearance.theme_pack` is saved, and the values in force name the built-in theme when the pack is missing or unusable. |
| **THEMEPACK-03** | Keep the app page to its own origin | daemon | opus-xhigh | `crates/flow-daemon/src/routes.rs`, `crates/flow-tauri/tauri.conf.json`, `crates/flow-daemon/tests/daemon_integration.rs` | THEMEPACK-01 | The app page is served with a policy that allows pictures, fonts and media from its own origin (and `data:` and `blob:` where the app uses them today). · Every existing screen still loads its pictures, avatars and previews. · A test asserts the header. |
| **THEMEPACK-04** | Add the themes client, the store and the wording | ui | opus-xhigh | `packages/domain/src/themesApiClient.ts (new)`, `packages/domain/src/themePackStore.ts (new)`, `packages/domain/src/index.ts`, `packages/domain/src/themesApiClient.test.ts (new)`, `packages/ui/src/i18n/en.ts` | THEMECONTRACT-01; LANGUAGE on `dev` | Typed calls for every route. · The store holds the list, the preview in progress and the active compiled theme. · Every string of this spec is in the English catalog under `themes.*`: the notice of §6.8, one sentence per refusal, the Appearance labels, the keep bar and the safe-theme banner. · While Spanish is still in the core, `es.ts` gets the same keys. |

#### FTR-APPEARANCE Apply, first paint and the way back — T1, missing, M — branch `feature/EPC-025-APPEARANCE`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **APPEARANCE-01** | Apply the saved pack before first paint and follow the setting | ui | opus-xhigh | `packages/canvas/index.html`, `packages/canvas/src/settings/applySettings.ts`, `packages/canvas/src/settings/applySettings.test.ts`, `packages/canvas/src/main.tsx`, `packages/canvas/src/themeBoot.test.ts (new)` | PARTS-05, THEMEPACK-04, THEMEPACK-02 | The boot steps of §6.7, with `?theme=safe` honoured and every error falling back to the built-in theme. · `appearance.theme_pack` follows the settings file as the mode does; the copy is rewritten when the pack's hash changes and cleared when the pack is gone. · A one-mode pack decides the mode and leaves the saved mode alone. |
| **APPEARANCE-02** | Install, preview, apply and remove themes in Settings | ui | opus-xhigh | `packages/canvas/src/settings/AppearanceSection.tsx`, `packages/canvas/src/settings/ThemeInstallDialog.tsx (new)`, `packages/canvas/src/settings/PackNotice.tsx (new)`, `packages/canvas/src/settings/ThemeKeepBar.tsx (new)`, `packages/canvas/src/settings/appearanceSection.test.tsx` | APPEARANCE-01, PARTS-06, THEMEPACK-01 | The Theme row lists the built-in theme and the installed ones with author, version and modes; Mode stays a separate control. · Install shows the locked notice of §6.8, the report and the specimen, and writes nothing until confirmed. · The first apply of a pack version shows the keep-or-revert bar and reverts after 15 seconds. · Remove asks first and falls back to the built-in theme. · `PackNotice` is the notice the plugin and language dialogs use. |
| **APPEARANCE-03** | Add the safe theme | ui | opus-xhigh | `packages/domain/src/keyboardShortcuts.ts`, `packages/canvas/src/settings/SafeThemeBanner.tsx (new)`, `packages/canvas/src/search/GlobalCommandPalette.tsx`, `packages/canvas/src/main.tsx`, `crates/flow-tauri/src/lib.rs`, `packages/canvas/src/safeTheme.test.tsx (new)` | APPEARANCE-01 | The key combination works while typing and while a dialog is open. · The command palette has "Use the built-in theme". · `--safe-theme` opens the window with `?theme=safe`. · The locked banner offers "Use my theme again" and "Remove the theme". · No setting changes until the user picks one. |
| **APPEARANCE-04** | Wrap the trust and decision surfaces | ui | opus-xhigh | `packages/canvas/src/settings/PluginTrustReview.tsx`, `packages/canvas/src/settings/PluginInstallDialog.tsx`, `packages/canvas/src/settings/PluginUpdateDialog.tsx`, `packages/canvas/src/settings/DeleteImpactDialog.tsx`, `packages/canvas/src/settings/ProjectRecordsChoice.tsx`, `packages/canvas/src/trust/ExecutionDisclaimerPanel.tsx`, `packages/canvas/src/session/AnswerGatePanel.tsx`, `packages/canvas/src/session/TurnGateBanner.tsx`, `packages/canvas/src/ConnectionStatusStrip.tsx`, `packages/canvas/src/RecoveryBannerStrip.tsx`, `packages/canvas/src/components/LimitHoldStrip.tsx`, `packages/canvas/src/NotificationPrompt.tsx`, `packages/canvas/src/protectedSurfaces.test.tsx (new)` | PARTS-01 | Every file the contract lists as locked or guarded renders `<Protected>` at that level. · The test reads the list from the contract, so a surface added to it later fails until it is wrapped. |

#### FTR-SKIN Shell, graph, terminal, icons and assets — T2, missing, XL — branch `feature/EPC-025-SKIN`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **SKIN-01** | Build the shell on named regions and slots | ui | opus-xhigh | `packages/canvas/src/shell/ShellLayout.tsx (new)`, `packages/canvas/src/FlowWorkbench.tsx`, `packages/canvas/src/AppSidebar.tsx`, `packages/canvas/src/LazyInspectorHost.tsx`, `packages/canvas/src/flows/DedicatedFlowGraphView.tsx`, `packages/canvas/src/flows/FlowGraphPaletteSidebar.tsx`, `packages/ui/src/DrawerShell.tsx`, `packages/ui/src/ShadcnOverlays.tsx`, `packages/canvas/src/shellLayout.test.tsx (new)` | PARTS-04, PARTS-05 | The shell places navigation, main, inspector and the flow editor's palette by the slots of §3.4; resize handles and the under-1280px overlay follow the side. · Toasts and dialogs follow their slots. · The shell parts are tagged. · Under the default theme nothing moves. |
| **SKIN-02** | Draw edges, background and HUD from the theme runtime `[size-ok]` | ui | opus-xhigh | `packages/canvas/src/FlowCanvas.tsx`, `packages/canvas/src/flows/FlowEdgeRenderers.tsx`, `packages/canvas/src/workspace/BaseFlowCanvas.tsx`, `packages/canvas/src/session/SessionGraphView.tsx`, `packages/canvas/src/flows/MiniFlowGraphPreview.tsx`, `packages/canvas/src/graphSkin.test.tsx (new)` | PARTS-05 | Width, dash, path shape and arrow of every edge kind come from `useThemeRuntime().graph`; no such number is left in these files. · The background pattern and the HUD position follow the theme. · Running edges still animate only while Running. · Layout, hit targets and saved positions are unchanged. |
| **SKIN-03** | Make node cards, frames and ports parts | ui | opus-xhigh | `packages/nodes/src/NodeCardShell.tsx`, `packages/nodes/src/LoopPackageContainer.tsx`, `packages/nodes/src/TurnGroupContainer.tsx`, `packages/canvas/src/styles.css`, `packages/nodes/src/nodeParts.test.tsx (new)` | TOKENS-03, PARTS-01 | Node cards, Step frames, Loop frames and ports carry their part, kind and run state. · The port shape follows the theme inside the same 14px hit target. · Inside the canvas the spacing unit, control sizes and type sizes are the host's. · With the `extreme` fixture no node changes size by more than the overlap tolerance. |
| **SKIN-04** | Theme the terminal and the code wells | ui | opus-xhigh | `packages/inspectors/src/XtermLogViewer.tsx`, `packages/inspectors/src/codeHighlight.ts`, `packages/inspectors/src/inspectors.test.tsx` | PARTS-05 | `buildTerminalPalette` reads the runtime; no `rgb()` literal remains. · Font, size, line height, cursor and blink follow the theme; blink stops under reduced motion. · A theme change keeps the scrollback. |
| **SKIN-05** | Draw every icon through `<Icon>` `[size-ok]` | ui | opus-xhigh | `scripts/codemods/icons.mjs (new)`, `packages/ui/src/theming/Icon.tsx`, `definitions/theme-contract.json`, `packages/contracts/src/themeContract.generated.ts`, every file that imports `lucide-react` | PARTS-05, PARTS-07; no other task open on the four UI packages | The 128 importing files use `<Icon name>`; the contract's icon list is the names in use (136 today). · A theme's icon set replaces the built-in icon by name; a name it lacks keeps the built-in one. · Rule T5 is on. · Sizes, colors and `aria-hidden` are unchanged. |
| **SKIN-06** | Fill the asset slots | ui | opus-xhigh | `packages/canvas/src/shell/ShellLayout.tsx`, `packages/canvas/src/AppSidebar.tsx`, `packages/ui/src/ShadcnLayout.tsx`, `packages/domain/src/desktopNotifications.ts`, `packages/canvas/src/main.tsx`, `packages/canvas/src/assetSlots.test.tsx (new)` | SKIN-01, SKIN-05 | The app, canvas and sidebar backdrops, the brand mark and the empty-state picture show the theme's pictures. · The notification sound is the theme's when sound is on, and stops at 5 seconds; `canvas` hands its address to `domain`, which still knows nothing of themes. · With no theme asset, each slot shows what it shows today. |

#### FTR-SWEEP Every screen on the contract — T2, missing, XL — branch `feature/EPC-025-SWEEP`

Each task tags, in place, every raw control and surface of its area with `part()` and adds the states a theme needs, changes no class and no test id, and brings that area's baseline to zero. Counts are files, files that need tags, raw controls and surface recipes.

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **SWEEP-01** | Tag the node package | ui | opus-xhigh | `packages/nodes/src/` (44, 31, 98, 99) | PARTS-07, SKIN-03, SKIN-05 | Baseline `nodes.json` is zero. · Node tests pass unchanged. |
| **SWEEP-02** | Tag the inspectors | ui | opus-xhigh | `packages/inspectors/src/` except `pluginViews/` (38, 29, 48, 92) | PARTS-07, SKIN-04, SKIN-05 | Baseline `inspectors.json` is zero. · Inspector tests pass unchanged. |
| **SWEEP-03** | Tag the session files A to R | ui | opus-xhigh | The files of `packages/canvas/src/session/` whose names start with A to R (38, 25, 93, 78) | PARTS-07, SKIN-05 | Baseline `session-a-r.json` is zero. · Session tests pass unchanged. |
| **SWEEP-04** | Tag the session files S to Z | ui | opus-xhigh | The files of `packages/canvas/src/session/` whose names start with S to Z (22, 14, 58, 73) | PARTS-07, SKIN-02, SKIN-05 | Baseline `session-s-z.json` is zero. · Session tests pass unchanged. |
| **SWEEP-05** | Tag the flows screens | ui | opus-xhigh | `packages/canvas/src/flows/` (28, 22, 75, 115) | PARTS-07, SKIN-01, SKIN-02, SKIN-05 | Baseline `flows.json` is zero. |
| **SWEEP-06** | Tag the canvas root files | ui | opus-xhigh | The files directly in `packages/canvas/src/` (18, 8, 60, 77) | PARTS-07, SKIN-02, SKIN-06 | Baseline `canvas-root.json` is zero. |
| **SWEEP-07** | Tag the project screens | ui | opus-xhigh | `packages/canvas/src/workspace/` (27, 22, 73, 58) | PARTS-07, SKIN-02, SKIN-05 | Baseline `workspace.json` is zero. |
| **SWEEP-08** | Tag Settings, Home and the smaller areas | ui | opus-xhigh | `packages/canvas/src/` `settings/`, `home/`, `pages/`, `builder/`, `harness/`, `library/`, `versions/`, `dashboard/`, `plans/`, `search/`, `help/`, `trust/`, `platform/`, `components/`, and what D-094 leaves in `plugins/` (83, 50, 68, 100) | PARTS-07, APPEARANCE-02, APPEARANCE-03, SKIN-05 | Baseline `canvas-other.json` is zero. |
| **SWEEP-09** | Finish `@prometheon/ui` and make the lint strict | ui | opus-xhigh | The files of `packages/ui/src/` not covered by PARTS-02 to 04 (19, 8, 6, 9), `scripts/theme-lint.mjs`, `scripts/theme-lint-baseline/` | SWEEP-01 to 08 | The baselines are deleted and T2 and T3 allow nothing. · The reach check passes for every part of the contract on its real screen. |

#### FTR-THEMEKIT Fixtures, guide and reference themes — T2, missing, M — branch `feature/EPC-025-THEMEKIT`

| Task | Title | Kind | Model | Files | Depends on | Acceptance |
|---|---|---|---|---|---|---|
| **THEMEKIT-01** | Check reach and integrity in a real browser | test | opus-xhigh | `scripts/orchestration/theme-reach.driver.mjs (new)`, `tests/fixtures/themes/sentinel/`, `tests/fixtures/themes/extreme/`, `tests/fixtures/theme-reach/ (new)` | APPEARANCE-02, SKIN-01 to 04 | The three checks of §9 run through `capture.sh` at 1440x900 and write one JSON report and the screenshots. · A part the sentinel does not reach fails by name. · A locked surface under `sentinel` has the built-in theme's computed styles. |
| **THEMEKIT-02** | Write the theme guide, the template and the schema | config | fable | `docs/THEMES.md (new)`, `docs/theme-template/ (new)`, `definitions/theme.schema.json (new)`, `scripts/export-theme-contract.mjs` | THEMEPACK-02 | `docs/THEMES.md` is the public interface: the pack, every token, part and slot, the value forms, the limits, what is checked, how to test a theme. · The template passes `theme check --strict`. · The schema is generated from the contract and `--check` covers it. |
| **THEMEKIT-03** | Build the two reference themes in their own repos | plugin | opus-xhigh | `themes/high-contrast/` (outside the core), `themes/phosphor/` (outside the core) | SKIN-06, THEMEKIT-01, THEMEKIT-02 | Each is its own Git repo with a README, the contract file it targets and a test that runs `theme check --strict`. · `high-contrast` reaches 7:1 on every text pair in both modes. · `phosphor` uses every layer. · Neither is read by the core except through install. · Nothing is pushed. |

### 10.5 The hardest tasks

1. **THEMECONTRACT-04, the compiler.** It is the safety boundary. Every guarantee of §4 is a property of its output.
2. **SKIN-02, the graph.** `FlowCanvas.tsx` is 7,328 lines with edge styles spread through it, and nothing about layout may change.
3. **TOKENS-03, the stylesheet.** Moving unlayered rules into layers with zero visual change.
4. **SKIN-01, the shell.** `FlowWorkbench.tsx` (1,571 lines) and `AppSidebar.tsx` (905 lines) assume left and right today.
5. **PARTS-07, the lint.** Strict enough to hold the contract, quiet enough that nobody works around it.
6. **The sweep, by volume.** About 1,300 tags in some 210 files. It is not hard, but it is long, and it is the part the redesign could absorb.

---

## 11. Edits this needs elsewhere

Proposed only. The orchestrator makes them.

**`AGENTS.md`**

- §2, Frontend: "the **OKLCH Dual-Theme Design System**" becomes "the **theme contract** (`definitions/theme-contract.json`) and the built-in default theme (`DESIGN.md`)".
- §2, new bullet after Optional Plugins: "**Themes:** installable data packs (`docs/THEMES.md`). A theme holds tokens, packaged assets, part styles and choices among host-made alternatives; never CSS, a selector, a URL or code. The host compiles it. Trust surfaces always wear the built-in theme."
- §4.4: add "No theme stylesheet or script is loaded as the author wrote it."
- §5, layout: add `definitions/themes/default/`, `definitions/theme-contract.json`, `docs/THEMES.md`, `scripts/theme-lint.mjs`.
- §6: the title becomes "Theme contract and default theme". Rule 1 gains: every building block is a `part()`, icons go through `<Icon>`, and trust surfaces are `<Protected>`.
- §8, gate: "the `DESIGN.md` token check" becomes "the theme lint".

**`DESIGN.md`**

- Split into Part A (the contract) and Part B (the default theme), as in §8.
- §3's token table is checked against `definitions/themes/default/theme.json`.
- §4 lists each primitive with its part name.
- §5.7: density and the graph rule are restated as "graph geometry is the host's under any theme".
- §6: the compliance command becomes `node scripts/theme-lint.mjs`.
- Front matter: add `contract: definitions/theme-contract.json` and `defaultTheme: definitions/themes/default`.

**`docs/plan/LINE-C-SPLIT.md`**

- D-091: four homes, adding `themes/<id>/`.
- Philosophy, the notice: add the theme notice (data only, lighter).
- Acceptance 1, 5, 6 and 7: add the theme repos, the theme notice, "nothing reads `../themes`" and `docs/THEMES.md`.

**`IMPLEMENTATION_PLAN.md`**

- §5: D-095 to D-103.
- §6: the epic EPC-025 with the rows of §10.4.
- The sweep rows name folders; if `brief.py` needs file lists, it expands them from the baseline file of the area.

**`docs/plan/RULES.md`**

- HC4: add "The default theme carries the minimalist language; themes are the personalization (`docs/THEMES.md`)."
- Testing strategy: the theme lint and the hash check of the generated theme files join the fast static checks; compiling the default theme again joins the `--rust` gate.
- The gate needs `--rust` also when a diff touches `definitions/themes/` or `definitions/theme-contract.json`.

**`scripts/orchestration/gate.sh`**

- Replace the token grep with `node scripts/theme-lint.mjs`.
- Add `node scripts/export-theme-contract.mjs --check` and `node scripts/sync-default-theme.mjs --check` (hashes only); with `--rust`, `node scripts/sync-default-theme.mjs --check --compile`.

**`docs/LANGUAGES.md`** (on the contracts branch): one line pointing to `docs/THEMES.md` as the sibling pack kind.

---

## 12. Open questions for the user

Each is a taste or scope call. Everything else in this spec is a recommendation the orchestrator can take as written.

**1. When do the screens get converted?**

- (a) Now, by tagging in place (M3 right after M2). Themes are complete sooner. The redesign touches the same 210 files again.
- (b) **With the redesign (recommended).** Build M1 and M2 now. Until the redesign, a theme changes all color, type, radius, density, fonts, icons, the shell, the graph and the terminal on every screen, and part styles on the primitives; hand-written surfaces on feature screens keep the default borders and shadows.
- (c) Wait: build nothing until the redesign is done.

**2. A theme below the contrast floor: refuse it, or let the user install it anyway?**

- (a) **Refuse (recommended).** Every installable theme is readable, and the author sees exactly which pair failed.
- (b) Warn in the notice and install. More freedom; a low-contrast theme can be chosen knowingly.

**3. How should trust and confirmation surfaces look under a theme?**

- (a) **Two levels (recommended):** install notices, grants and the disclaimer always built-in; delete confirmations and errors themed in color only.
- (b) All of them always built-in. Safest, and a themed app shows many plain dialogs.
- (c) All of them themed in color, with stricter checks. Most coherent, and a theme dresses the notice that judges it.

**4. Should there be a raw-CSS mode for theme authors who want more?**

- (a) **No (recommended).** It would become the real interface, break at every release and undo the safety model.
- (b) Yes, behind a developer switch, with a stronger notice, for local use only.

**5. How far should structural change go in the first cut?**

- (a) **Mirror and reposition (recommended):** sides of navigation, inspector and palette; HUD, toast and dialog placement. Small and testable.
- (b) Also one new navigation model (a top bar or a dock) and a second node card design, built now.
- (c) Leave all structure to the redesign, which then supplies at least two shell arrangements.

**6. Which reference themes, and under which names?**

- **Recommended:** `high-contrast` (useful by itself, proves readability) and one expressive theme that uses every layer. `phosphor`, a green terminal look, is a suggestion; the look and the name are yours.
- Should the app later let a person tweak a theme in Settings (accent color, font, corner size) and export the result as a pack? Recommended after the first cut: the contract makes it cheap, and it is not needed to prove the system.

---

## 13. Summary of the recommended approach

- **What a theme is.** A data pack in its own repo, installed like a language pack from a folder or one file, after a short notice. It holds tokens, packaged fonts, icons, pictures and one sound, part styles, and choices among alternatives the core provides. It holds no CSS, no selector, no URL and no code.
- **How it reaches the screen.** The daemon parses every value into a typed value, checks it, and writes the stylesheet and a runtime object itself. The app applies them, before first paint from a local copy.
- **How it stays safe.** The style language can paint but can't hide, move or resize. Trust surfaces always wear the built-in theme. Contrast and status distinctness are checked at install. The first apply asks to be kept. The built-in theme is one key, one URL or one flag away.
- **How components join.** One contract file names every token, part, variant, state, slot and icon. Components tag themselves with a typed `part()`, draw icons through `<Icon>`, and ask the theme for structure through slots. A lint with a baseline that only falls keeps old code moving toward the contract and new code on it.
- **What the core ships.** One built-in theme, written as a pack and compiled by the same compiler. A high-contrast theme and one expressive theme live outside as reference repos.
- **How it meets the redesign.** Contract first. The redesign is then written as the new default theme and converts the screens once. `DESIGN.md` becomes the contract plus the default theme.
- **Size.** 41 tasks in three milestones: token themes (23), skins (9), every screen (9). The compiler, the graph, the stylesheet layering and the shell are the hard ones; the screen sweep is the long one.

## User answers (2026-12-27), not yet folded into the sections above

The user answered the six open questions on 2026-12-27. Where they differ from this spec, they win.
1. **Conversion:** build ALL THREE milestones now (M1, M2 and M3). Don't wait for the redesign; it later becomes a new default theme on a fully converted app.
2. **Contrast floor:** refuse the theme.
3. **Trust surfaces:** two levels, as recommended.
4. **Raw CSS:** YES, behind a developer switch, against the recommendation.
   - It is off by default, with a strong warning, and the install notice says the theme carries raw CSS.
   - Remote loads stay blocked by CSP.
   - Level-1 trust surfaces must stay unspoofable.
   - Safe mode always boots without raw CSS.
   - The contrast check still runs on the token layer.
   - The residual risk must be documented.
5. **Structure in the first cut:** ALSO a second navigation model (for example top tabs) and a second node-card design that themes can choose.
6. **Examples:** high-contrast plus one bold theme. The tweak editor comes later.

A new session takes over Line C (themes first). The split contracts drafted so far are on branch `task/LINEC-CONTRACTS` (a88289f9, not reviewed, full gate not finished).
