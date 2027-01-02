# Prometheon Theme Packs

How to write, check, preview, test, and install a theme pack for Prometheon. The core keeps one plain, high-contrast built-in look (`base`). Every other look — including the bundled packs (`kiln`, `ink`, `bitfire`) and downloadable packs (`bored`, `galley`, `faceplate`, `ink_2`) — is a **theme pack** installed through the same contract and checks.

> **Source of truth.** The machine-readable contract is [`definitions/theme-contract.json`](../definitions/theme-contract.json) (version `1`). The TypeScript unions (`packages/contracts/src/themeContract.generated.ts`) and JSON Schema ([`definitions/theme.schema.json`](../definitions/theme.schema.json)) are generated from it by `node scripts/export-theme-contract.mjs`. For a token-only starting point derived from `kiln`, copy [`docs/theme-template/`](theme-template/).

---

## Who owns what

- **Prometheon's core owns the contract, the compiler, the host-made alternatives, and every word shown in the app.** A theme never carries UI code and never supplies display copy (D-111).
- **Nobody at Prometheon reviews third-party packs.** Before install, the app shows the author, what the pack changes (`touches`), and that Prometheon did not review it. The user confirms and can remove the pack at any time.
- **There is no marketplace and no automatic update.** A pack installs from a folder or a single JSON file (`<id>.prometheon-theme-pack.json`). Zip and tar archives are not read.
- **The core never reads sibling folders (`../themes/`).** Only the dev-only script `scripts/dev/sync-extensions.mjs` does, installing through the public preview and install routes (§15).
- **Layers 1–6 are data.** Every value is parsed into a typed Rust struct, bounds-checked, contrast-checked, and written back as CSS/SVG by the host. Layer 7 (`raw.css`) is optional, off behind a developer switch, and carries explicit risks (§11).
- **No new runtime libraries (D-113).** Everything a theme picks is rendered by core primitives, CSS, and host SVG/Canvas code.

---

## 1. What a pack is

A folder with a manifest and a theme file, plus optional icon, vector, raw CSS, and asset files:

```text
my-theme/
├── prometheon-theme.json      # manifest: metadata, core range, contract version, touches, assets
├── theme.json                 # data layers: tokens, parts, slots, graph, terminal, art, sprites, annotations, sounds
├── icons.json                 # optional: path-data icon set (contexts: default, nav)
├── vectors.json               # optional: path-data drawings (frames, tiles, art, marks, brand mark)
├── raw.css                    # optional: raw CSS layer (§11, off unless developer switch + consent)
└── assets/
    ├── fonts/MySans.woff2     # woff2 only, up to 8 font files
    ├── images/backdrop.png    # png, jpeg, webp, avif (still images or sprite sheets)
    └── sounds/notify.ogg      # ogg or wav (max 5 s playback)
```

The single-file distribution format is `<id>.prometheon-theme-pack.json`: one JSON object holding the manifest, parsed JSON for `theme`/`icons`/`vectors`, raw CSS as text, and each asset base64-encoded. `flow-daemon theme pack` writes it.

### 1.1 Built-in look and bundled packs

- **`base`** (`definitions/themes/base/`): achromatic, high-contrast, system font stacks, bottom dock, standard node card, no pictures or effects. Safe mode, locked surfaces, and installs with no usable pack wear `base`.
- **`definitions/bundled-themes.json`**: `{ "bundled": ["kiln", "ink", "bitfire"], "default": "kiln" }`. At first start the daemon installs any missing bundled pack through the normal checks with `origin: "bundled"`. Removing a bundled pack is remembered. While `appearance.theme_pack` is unset, the app uses `default` if installed and usable, otherwise `base`.

### 1.2 The manifest: `prometheon-theme.json`

| Field | Required | Rules |
| --- | --- | --- |
| `schema_version` | Yes | `1` (pack format version, distinct from `contract`). |
| `id` | Yes | Matches `^[a-z][a-z0-9_-]{1,39}$` (2–40 chars). Also the install folder name. Windows device names (`con`, `prn`, `aux`, `nul`, `com0`–`9`, `lpt0`–`9`) and reserved IDs (`base`, `default`, `safe`, `system`, `light`, `dark`) are refused (except `base` for the built-in pack). |
| `name` | Yes | Shown as plain text; non-blank, ≤ 200 chars, no control chars, no secrets. |
| `description` | No | Shown as plain text; ≤ 500 chars. |
| `version` | Yes | `MAJOR.MINOR.PATCH`. |
| `author` | Yes | Shown in the notice as text (unverified). ≤ 200 chars. |
| `homepage` | No | Shown as text only; the app never opens or fetches it. ≤ 200 chars. |
| `license` | No | SPDX identifier, ≤ 200 chars. |
| `core.min` / `core.max` | Yes / No | `MAJOR.MINOR.PATCH`. Older than `core.min` refuses install (`needs_newer_core`); newer than `core.max` installs as `outdated`. |
| `contract` | Yes | Contract version targeted (`1`). |
| `modes` | Yes | `["light"]`, `["dark"]`, or `["light", "dark"]`. A single-mode pack forces that mode while active without overwriting the saved preference. |
| `theme` | Yes | Plain file name beside the manifest (e.g., `theme.json`). |
| `icons` | No | Plain file name beside the manifest (`icons.json`). |
| `vectors` | No | Plain file name beside the manifest (`vectors.json`). |
| `raw_css` | No | Plain file name beside the manifest (`raw.css`). |
| `touches` | Yes | Set of what the pack changes (order does not matter). The host derives the real set and refuses mismatches (`touches_mismatch`). |
| `assets` | No | List of `{ id, kind, file, axes? }` (max 64). `id` matches `^[a-z][a-z0-9_-]*$` (≤ 64 bytes). Variable fonts declare `axes` from `wdth`, `wght`, `slnt`, `opsz`, `ital`. |
| `preview` | No | Asset `id` of an image shown in the theme picker. |

The ten `touches` names (presence counts, not whether a value differs from `base`):

| Touch | Triggered when |
| --- | --- |
| `tokens` | Any token under `tokens.<block>.<group>.<key>` or `tokens.<block>.custom.<group>.<name>` is set. |
| `fonts` | `tokens.<block>.font.*` is set, `terminal.font` is set, or the manifest lists a `font` asset. |
| `icons` | Manifest sets `icons`. |
| `parts` | `parts` holds at least one entry. |
| `layout` | `slots` holds at least one entry, or `annotations.anchors` is set (even `[]`). |
| `graph` | `graph` holds at least one field. |
| `terminal` | `terminal` holds at least one field (`terminal.scheme` and `term-*` colors alone count as `tokens`). |
| `images` | Manifest lists an `image` asset or sets `vectors`. |
| `sounds` | Manifest lists a `sound` asset. |
| `raw_css` | Manifest sets `raw_css`. |

Reserved file names cannot be used inside a pack folder in any case: `install.json` and anything starting with `prometheon-`.

---

## 2. `theme.json` structure and editor schema

All nine top-level keys are optional. Anything omitted keeps the built-in `base` value. Unknown keys are reported and ignored unless `--strict` is passed.

```json
{
  "tokens": { "shared": {}, "light": {}, "dark": {} },
  "parts": {},
  "slots": {},
  "graph": {},
  "terminal": {},
  "art": {},
  "sprites": {},
  "annotations": { "anchors": [] },
  "sounds": {}
}
```

Use [`definitions/theme.schema.json`](../definitions/theme.schema.json) (JSON Schema draft 2020-12) for editor completion and CI checks without the daemon binary. It is generated from `definitions/theme-contract.json` and checked by `node scripts/export-theme-contract.mjs --check`.

---

## 3. Value forms and safety rules

Every non-path scalar value is at most **128 bytes** and cannot contain disallowed function calls (`url`, `var`, `expression`), at-rules, comments, backslashes, semicolons, stray braces outside a single whole token reference, quotes, `!`, angle brackets, control characters, or non-ASCII characters. The host writes CSS solely from parsed typed values.

| Type | Form and bounds |
| --- | --- |
| `number` | Number or numeric string; up to 4 decimals, `|v| ≤ 1,000,000`; no exponent, `NaN`, or infinity. Or `{custom.<name>}` for a custom number token (where allowed). |
| `integer` | Whole number. |
| `boolean` | `true` or `false`. |
| `choice` | One of the property's enum strings. |
| `length` | Number or string ending in the property's single unit (`px`, `rem`, or `%`). Or `{custom.<name>}` for custom length tokens in `px` fields. |
| `time` | Number or string ending in `ms`. |
| `corners` | Single length for all four corners, or `[top-left, top-right, bottom-right, bottom-left]`. |
| `color` | `oklch(L C H [/ A])` (L `0..1`, C `0..0.5`, H `0..360`, A `0..1`), `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(R G B [/ A])`, `rgba(R, G, B, A)`, `transparent`, `{color.<token>} [/ A]`, or `{custom.<name>} [/ A]`. Stored as OKLCH + alpha. |
| `token-color` | Reference only: `{color.<token>}` or `{custom.<name>}`, optional `/ A`. Never a literal color. Used in effects, edges, and chart series so generated SVG follows mode and tone. |
| `vector-color` | Bare name only in `vectors.json`: color token key (e.g. `foreground`), `custom.<name>`, `current`, or `none`. No braces or alpha (use `fill_opacity` / `stroke_opacity`). |
| `easing` | `linear`, `ease`, `ease-in`, `ease-out`, `ease-in-out`, `cubic-bezier(x1, y1, x2, y2)` (`x ∈ [0,1]`, `y ∈ [-1,2]`), or `steps(n)` (`n ∈ 1..32`). |
| `animation` | Name string or `{ name, period?, steps? }`. Names: `pulse` (1000–4000 ms, default 2000), `shimmer` (1000–4000, 1500), `scan` (1000–8000, 3000), `spin` (600–4000, 1000), `breathe` (2000–8000, 4000), `shift` (500–8000, 2000), `blink` (500–2000, 1000), `draw-in` (100–600, 200), `sprite`. Optional `steps`: integer `2..32`. |
| `shadow` | List of 0–6 layers: `{ x (-32..32 px), y (-32..32 px), blur (0..96 px), spread (-32..32 px), color, inset? }`. |
| `gradient` | `{ kind: "linear"|"radial"|"conic", ..., stops: [{ color, at (0..100%) }] }` (2–8 stops). `linear`: `angle` (0–360°, default 180). `radial`: `shape` (`ellipse`/`circle`), `size` (`[w%, h%]`, ellipse only, 1–200%), `at` (`[x%, y%]`, -50–150%). `conic`: `angle` (0–360°), `at` (`[x%, y%]`, 0–100%). |
| `font` | Either `"{font.<role>}"` or `{ faces?, local?, fallback }`. `faces`: 1–6 entries `{ asset, weight (100..900 or [min, max]), style ("normal"|"italic") }`. `local`: up to 4 font-family strings (`^[A-Za-z0-9-]+( [A-Za-z0-9-]+)*$`, ≤ 64 bytes). `fallback`: `system-sans`, `system-serif`, `system-mono`, or `system-rounded`. Role families compile to `theme-<role>`; terminal compiles to `theme-terminal`. |
| `font-axes` | Object mapping declared manifest axes to numbers: `wdth` `75..125`, `wght` `100..900`, `slnt` `-12..0`, `opsz` `8..144`, `ital` `0..1` (integer). |
| `view-box` | `[min_x (-4096..4096), min_y (-4096..4096), width (1..4096), height (1..4096)]`. |
| `path` | SVG path grammar (`M L H V C S Q T A Z`, upper/lower case), ≤ **8,192 bytes** both as written and as canonicalized. Points, mirrored `S`/`T` control points, and arc extrema (slack `0.001`) must stay inside the view box; arc radii ≤ larger box side; arc rotation `-360..360`. |
| `asset` / `vector` / `sprite` | Identifier matching `^[a-z][a-z0-9_-]*$`, ≤ 64 bytes. Never a path or URL. |

---

## 4. Tokens (layer 1)

Tokens live under `tokens.shared`, `tokens.light`, and `tokens.dark`; mode blocks override `shared`. Every token compiles to a CSS custom property on `:root[data-theme-pack="<id>"]`.

| Group | Count | Keys and bounds |
| --- | --- | --- |
| `color` | 86 | Surfaces & inks: `canvas`, `canvas-dots`, `canvas-foreground`, `canvas-muted-foreground`, `background`, `foreground`, `card`, `card-foreground`, `popover`, `popover-foreground`, `sidebar`, `sidebar-foreground`, `sidebar-border`, `sidebar-accent`, `sidebar-accent-foreground`, `secondary`, `secondary-foreground`, `muted`, `muted-foreground`, `accent`, `accent-foreground`, `border`, `border-strong`, `input`, `field`, `scrim`, `primary`, `primary-foreground`, `primary-solid`, `primary-solid-foreground`, `ring`. Signals: `status-idle`, `status-running`, `status-success`, `status-warning`, `status-error`, `status-accent`, `destructive`, `destructive-foreground`. Status words: `status-idle-text`, `status-running-text`, `status-success-text`, `status-warning-text`, `status-error-text`, `status-accent-text` (the labels, chip and badge text and banner headlines drawn in a status color; each follows its status color unless set, while dots, strokes, bars and edges keep the status color; required at 3:1 and advised at 4.5:1 on `background`, `card` and `popover`). Graph: `edge-default`, `edge-hover`, `edge-active`, `edge-internal`, `port-bg`, `port-border`, `selection`, `scrollbar`, `minimap-mask`, `minimap-node`. Avatars: `avatar-0`..`avatar-9`, `avatar-foreground`. Terminal: `term-background`, `term-foreground`, `term-cursor`, `term-selection`, `term-ansi-0`..`term-ansi-15`. |
| `font` | 5 | `sans`, `mono`, `heading`, `display`, `note` (`heading`, `display`, `note` follow `sans` when omitted). |
| `font-weight` | 20 | `<role>-normal`, `<role>-medium`, `<role>-semibold`, `<role>-bold` for each of the 5 roles (`100..900`). |
| `font-variation` | 5 | `sans`, `mono`, `heading`, `display`, `note` (`font-axes`; only axes declared on that role's font assets in the manifest). |
| `font-tracking` | 5 | `sans`, `mono`, `heading`, `display`, `note` (`-0.05..0.12 em`). |
| `font-min` | 2 | `heading`, `note` (`0..28 px`, `--font-<role>-min-px`). Below this size the host uses `font-sans`. |
| `text` | 19 | `4xs` (ref 9 px), `3xs`, `2xs`, `xs`, `mid`, `sm`, `base`, `lg`, `xl`, `2xl`, `3xl` (`0.85x..1.25x` ref, ≥ 9 px); `display-1`..`display-4` (`28..200 px`, only on parts flagged `display`); `heading-1`..`heading-3`; `note`. |
| `radius` | 7 | `xs`, `sm`, `md`, `lg`, `xl`, `2xl`, `pill` (`0..32 px`, single or 4-corner). |
| `density` | 2 | `comfortable`, `compact` (`0.2..0.3 rem`, written to `--spacing`). |
| `control` | 3 | `height-xs`, `height-sm`, `height-md` (`20..44 px`). |
| `elevation` | 11 | `2xs`, `xs`, `sm`, `md`, `card`, `raised`, `pop`, `primary`, `node`, `node-selected`, `port` (`shadow`, up to 6 layers). |
| `motion` | 7 | `fast`, `slow`, `enter`, `exit` (`0..400/800/600/600 ms`); `ease`, `ease-emphasized`, `ease-exit` (`easing`). |
| `effect` | 5 | `blur-xs`, `blur-sm`, `blur-md` (`0..40 px`); `saturate-glass` (`1..1.6`); `ambient` (gradient or `none`). |
| `shell` | 4 | `nav-rail-width` (`72..128 px`), `nav-bar-height` (`40..72 px`), `dock-clearance` (`64..112 px`), `command-line-height` (`32..48 px`). Shell only; ignored by the graph. |
| `terminal` | 1 | `scheme`: `follow` or `dark` (keeps the terminal dark in both modes). |

**Custom tokens** (`tokens.<block>.custom.<group>.<name>`, max 64 unique names): groups are `color`, `number`, and `length` (`px`). Compiled to `--x-<name>` and referenced as `{custom.<name>}`. Checked against the bounds of every property that references them.

Inside the flow canvas, spacing unit, control sizes, and text sizes stay the host's (D-098). Font family and paint still apply.

---

## 5. Parts, part styles, and effects (layer 3)

A part style entry under `parts.<part>` may contain `base`, any state listed for that part, and facet maps `variant`, `size`, `tone`, `kind`, and `status` (each mapping to `{ base, <state> }`). Specificity order (lowest to highest): `base` → `size` → `kind` → `variant` → `tone` → `status` → `state`. The host writes the `:focus-visible` ring **after** all theme rules.

### 5.1 Style-block properties

| Property | Flag | Bounds / notes |
| --- | --- | --- |
| `background` | `surface` | Color, gradient, picture (`{ image, fit, position, opacity }`), or `pattern` effect. |
| `color` | `text` | Color. |
| `icon_color` | — | Color. |
| `border` | `surface` | `{ width (0..4 px), style (solid|dashed|dotted|double|none), color }`, per-side supported. |
| `radius` | `surface` | Radius token key or `corners`. |
| `shadow` | `surface` | Elevation token key or `shadow` list (up to 6 layers). |
| `text` | `text` | `font` role, `size` (display steps require `display` flag), `weight` (100–900), `style`, `transform`, `tracking`, `decoration`, `shadow`. |
| `opacity` | — | `0.35..1`, **`disabled` state only**. |
| `transition` | — | `{ duration (token or 0..800 ms), easing }`. |

Layout properties (`display`, `visibility`, `position`, `z-index`, `width`, `height`, `margin`, `padding`, `gap`, `overflow`, `pointer-events`, `content`, `filter`), arbitrary selectors, at-rules, `!important`, and URLs are not part of the style language.

### 5.2 Host effects (§B.2 as built)

All effects are compiled to safe CSS or generated SVG documents by the host:

| Effect | Flag | Bounds & behaviour | Under `reduced` effects |
| --- | --- | --- | --- |
| `frame` | `surface` | Exactly one of `vector` or `sketch { kind: box|dashed-box, wobble 0..3 px, width 1..3 px, seeds 1..4 }`; `slice` 8–32, `width` 8–32 px, `outset` 0–8 px, `color` (`token-color`). Emits one `border-image` SVG per tone and mode. | Unchanged (still picture). |
| `mark` | `markable` | `kind`: `underline`, `double-underline`, `squiggle`, `ring`, `brush-ring`, `arrow`; `color` (`token-color`); optional `sketch { wobble, width, pressure 0..1, grain: hand|pixel, cell 1..8 }`; optional `when` (`current`, `running`, `attention`, `danger`, `selected`); `draw_in`; `seeds` 1–4. Drawn on `::after` with `pointer-events: none`. | Shown at once, no draw-in. |
| `corner` | `surface` | `bevel`: `corners` (`0..12 px`). Host draws the focus ring outside the cut shape. | Unchanged. |
| `pattern` | `surface` | `kind`: `dots`, `grid`, `lines`, `weave`, `hatch`, `checker`, `dither`, `stripes`, `vector`; `size` 2–48 px (or `vector` + `tile` 16–480 px); `color` (required) and optional `color_2`; `level` 25/50/75/100 (dither); `angle` 0–180° (lines/hatch/stripes); `animate`: `none`/`shift`. | `shift` stops. |
| `marker` | `text` | `kind`: `underline`/`block`; `color` (`token-color`); `cover` 0.2–1. | Unchanged. |
| `glass` | `glass` | `blur` 0–40 px, `saturate` 1–1.6, `fill` (translucent `token-color`), `fallback` (opaque `token-color`, required). Nested glass is flattened; at most `glass.max` (1–8, default 6) surfaces blur per screen (`GlassBudget` marks the rest `data-glass="off"`). Node cards, terminal, and protected surfaces are never glass. | Fallback opaque fill, no blur. |
| `glow` | `glow` | `color` (`token-color`), `radius` 0–16 px, `strength` 0–1. | Off. |
| `decoration` | `decorable` | Only keys `before` and `after`. Each takes one of three kinds: a plain layer (no `kind`: fill/picture/border/radius/inset/opacity/blend/animation), `corner-marks { kind: screw|bracket|cross, corners, size 6..14 px, inset 4..16 px, color }`, or `rule { kind: double, color }`. Drawn behind content with `pointer-events: none`. (When a `mark` also uses `::after`, only `before` is drawn.) | Animations stop; marks unchanged. |
| `tape` | `label` | `color` (`token-color`), `tilt` -2..2°, `edge`: `torn`/`straight`. Drawn on `::before` behind text (`pointer-events: none`), reaching `0.2em` past the text at each side so a tilt or torn edge never leaves a glyph half off the tape. Text contrast is checked against the tape color. | Unchanged. |
| `lift` | `control` | `states`: `hover`, `active`, `pressed`. `translate` -2..2 px (Y), `brightness` 0.9–1.15, `scale` 0.96–1.04. | Unchanged. |
| `tilt` | `label` | `-3..3°`. Also allowed without `label` on `card`, `board-card`, and `node-card` in state `dragging`. | Unchanged. |
| `leader` | `text` | `kv-row` only: `none` or `dots`. | Unchanged. |
| `animation` | `animated` | Any animation from §3. | Stopped at resting frame. |

**Generated pictures.** Every frame, mark, tile, and torn tape edge is written by the Rust compiler from checked path data and resolved token colors into an SVG holding only `<path>` elements (no text, script, link, style, or external reference). The daemon serves them by BLAKE3 hash with `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`.

### 5.3 Part catalog (112 parts)

Exact facet lists live in `definitions/theme-contract.json` and `themeContract.generated.ts`.

- **Shell & navigation:** `app-backdrop`, `nav` (`sidebar|topbar`), `rail`, `dock`, `context-bar`, `command-line`, `nav-header`, `nav-item` (`sidebar|rail|topbar|dock`), `nav-section-label`, `page`, `page-header`, `page-title` (`display_max: 128`), `section-heading`, `legend`, `toolbar`, `hud`.
- **Surfaces & overlays:** `card`, `card-header`, `panel`, `well`, `popover`, `menu`, `menu-item`, `menu-label`, `command`, `command-input`, `dialog`, `dialog-header`, `drawer` (`inline|overlay`), `resize-handle` (`horizontal|vertical`), `tooltip`, `toast`, `scrim`.
- **Controls:** `button` (`primary|secondary|outline|danger|ghost|link`; `xs|sm|md|icon|icon-sm`), `field` (`xs|sm|md`), `field-label`, `toggle-group`, `toggle-item`, `tabs`, `tab`, `checkbox`, `radio`, `switch`, `switch-thumb`, `link`, `row`, `chip`.
- **Data, meters & status:** `badge`, `pill`, `kbd`, `stat`, `stat-value` (`display_max: 96`), `separator` (`horizontal|vertical`), `skeleton`, `empty`, `alert`, `progress`, `meter` (`bar|gauge|ring|numeral`), `meter-fill`, `meter-numeral` (`display_max: 128`), `meter-unit` (`display_max: 64`), `meter-zone` (`low|critical|good`), `meter-needle`, `meter-scale`, `meter-note`, `segments`, `segment`, `avatar` (`identicon|monogram`), `status`, `status-glyph` (`dot|mark|lamp|block`), `token-chip`, `port-pill`, `code`, `table`, `table-row`, `table-cell`, `kv-row`.
- **Home hero:** `hero`, `hero-value` (`display_max: 200`), `hero-numeral` (`display_max: 200`), `hero-word` (`display_max: 200`), `hero-line` (`display_max: 200`), `session-tile`, `session-tile-title`.
- **Graph:** `graph-canvas`, `node-card` (`standard|banner`, `in_canvas`), `node-header`, `node-footer`, `step-frame`, `step-title` (`display_max: 54`), `loop-frame`, `port` (`dot|square|ring|socket`), `edge-label`, `minimap`, `graph-controls`, `step-rail`, `step-rail-node`.
- **Session & decisions:** `turn-line`, `turn-node`, `board-column`, `board-column-title`, `board-card`, `timeline-item`, `chat-bubble`, `diff-line`, `question-title` (`protected`, `display_max: 128`), `answer-key` (`protected`, `display_max: 64`), `annotation`.
- **Plugin views & terminal:** `plugin-surface`, `view-heading`, `matrix-cell`, `terminal`.

---

## 6. Effects levels (`data-effects`)

Before first paint, the host sets `html[data-effects="full" | "reduced"]` from:

1. **`appearance.effects`** (`auto`, `full`, `reduced`), selectable in **Settings → Appearance → Effects**.
2. System `prefers-reduced-motion: reduce` and `prefers-reduced-transparency: reduce`.
3. Under `auto`, a one-time 20-frame probe after first paint: if median frame time exceeds **24 ms**, the level drops to `reduced` and is cached in `localStorage['prometheon.effects.probe.v1']`.
4. Safe theme (`?theme=safe`, `Mod+Alt+Shift+0`, `--safe-theme`) always forces `reduced`.

`reduced` disables backdrop blur (substituting each glass part's `fallback` fill), glow, backdrop drift (and caps backdrop opacity at `0.5`), sprite playback (shows frame 1), terminal cursor blink, and every CSS animation (`shift`, `spin`, `draw-in`, `pulse`, etc.).

---

## 7. Slots and host alternatives (layers 4–5)

The first value listed is the built-in default. Slots marked *(guarded)* are inert inside guarded surfaces unless listed in `guarded.slots` of the contract (empty today per D-099).

| Slot | Values / bounds | Notes |
| --- | --- | --- |
| `nav.model` | `dock` \| `sidebar` \| `rail` \| `topbar` | Primary navigation shell. |
| `nav.side` | `left` \| `right` | Param of `nav.model` (`sidebar`, `rail`). |
| `dock.labels` | `always` \| `current` \| `none` | Param of `nav.model` (`dock`). |
| `node.card` | `standard` \| `banner` | D-105 node frame (same width, min heights, ports). |
| `node.ports` | `sides` \| `foot` | Handle placement (same 14 px target). |
| `graph.loop.route` | `direct` \| `under` | Route loop-back edge below lowest node of its loop. |
| `palette.model` | `column` \| `drawer` \| `floating` | Flow editor agents/nodes palette. |
| `palette.side` | `left` \| `right` | Param of `palette.model` (`column`, `floating`). |
| `hud.position` | `bottom` \| `top` | Flow canvas toolbar position. |
| `hud.align` | `center` \| `start` \| `end` | Param of `hud.position`. |
| `toast.corner` | `bottom-center` \| `bottom-right` \| `bottom-left` \| `top-right` \| `top-left` | With `dock`, `bottom-center` stacks above it. |
| `inspector.side` | `right` \| `left` | Inspector drawer side. |
| `dialog.placement` | `center` \| `top` | Dialog vertical anchor. |
| `page.width` | `column` \| `wide` \| `full` | Main page content width. |
| `home.layout` | `sections` \| `hero` | Today's Home vs state hero line above sections. |
| `hero.art` | `none` \| `picture` \| `sprite` | Param of `home.layout` (`hero`). |
| `home.sessions` | `rows` \| `table` \| `tiles` | Running session presentation on Home. |
| `tiles.columns` | `2` \| `3` \| `4` | Param of `home.sessions` (`tiles`). |
| `meter.quota` | `bar` \| `gauge` \| `ring` \| `numeral` | Plan/quota meter style. |
| `meter.low-zone` | number `0.05..0.5` (default `0.2`) | Param of `meter.quota`. |
| `meter.critical-zone` | number `0..0.3` (default `0.05`) | Param of `meter.quota` (`≤ meter.low-zone`). |
| `meter.good-zone` | number `0.2..1` (default `1`) | Param of `meter.quota` (`≥ meter.low-zone`). |
| `meter.turns` | `bar` \| `segments` | Turn progress meter (max 24 cells, else bar). |
| `status.glyph` | `dot` \| `mark` \| `lamp` \| `block` | Five distinct shapes per family without color. |
| `status.label` | `auto` \| `always` | Status word alongside the glyph. |
| `group.header` | `inside` \| `legend` | Panel/Step title inside or set into top border. |
| `command.model` | `palette` \| `line` | Centered modal vs footer command line. |
| `kbd.hints` | `off` \| `actions` | Shortcut badges on primary actions. |
| `list.hotkeys` | `off` \| `numbered` | Number keys 1–9 on choice lists (guarded by editable focus check). |
| `question.layout` | `form` \| `spotlight` *(guarded)* | Pending question layout. |
| `question.art` | `none` \| `picture` *(guarded)* | Param of `question.layout` (`spotlight`). |
| `avatar.model` | `identicon` \| `monogram` | Identicon vs 1–2 letter tile. |
| `brand.model` | `mark` \| `wordmark` | Logo mark vs display-face product name. |
| `stop.model` | `button` \| `round` *(guarded)* | Labelled Stop everything button vs round destructive button. |
| `voice.hero` | `count` \| `sentence` \| `count-sentence` | Catalog key set for Home hero (§9). |
| `voice.output` | `label` \| `sentence` | Catalog key set for Step output text (§9). |
| `annotations` | `off` \| `on` | Host margin notes (§9). |
| `annotations.max-per-view` | integer `1..3` (default `2`) | Param of `annotations` (`on`). |
| `glass.max` | integer `1..8` (default `6`) | Max concurrently blurred glass panels per screen. |

### 7.1 The four navigations and both node cards (D-105)

- **`sidebar`**: resizable, collapsible column (`nav.side`).
- **`rail`**: fixed column of icon-over-label keys (`nav-rail-width`); overflow moves into **More**; context bar sits on top.
- **`topbar`**: single bar above `<main>` (`nav-bar-height`); tabs that do not fit move into **More** by measurement; context keys sit at the end.
- **`dock`**: floating bottom-center bar (`dock-clearance` padding on scrolling pages); plugin pages under **More**; collapses to full width under 1100 px; context bar sits on top.

All four reuse the same sections, reach every page, plugin page, project, saved flow, plan meter, and **Stop everything**, and keep identical `data-testid` values.

- **`node.card: standard`** and **`banner`**: identical widths per node kind, identical minimum heights across all three zoom tiers, and identical port positions (D-098). `banner` draws the title row as a filled strip across the top of the card (`node-header`) with a 2 px run-status rule under it. Both display Step, output type, status dot, `In`/`Feeds` chips, and `Can talk` chip.

---

## 8. Assets, graph, and terminal (layers 2 and 6)

### 8.1 Assets

- **Fonts:** `woff2` only, ≤ 2 MiB each, **max 8** files. Variable fonts declare `axes` in the manifest.
- **Images:** `png`, `jpeg`, `webp`, `avif` (still only; metadata stripped on install), ≤ 4 MiB, ≤ 4096 px per side. `rendering: "pixelated"` scales by whole numbers only.
- **Sounds:** `ogg`, `wav`, ≤ 512 KiB, max 5 s playback. Single slot: `sounds.notify`.
- **`vectors.json`:** `{ drawings: { <id>: { view_box, paths: [...] } } }`. Max 64 drawings, 1–32 paths each, ≤ 8 KiB path data, `vector-color` only.
- **`sprites`:** `{ <id>: { image (png/webp, per-mode), frames (2..32), axis (x|y), fps (1..24), rendering } }`. `fps ≤ 3 × frames` (no more than 3 loops/sec). Pauses off-screen and when window is hidden; frame 1 under `reduced`.
- **Art slots (`art.<slot>`):** `backdrop.app` (picture), `backdrop.canvas` (picture), `backdrop.nav` (picture), `brand.mark` (picture/vector), `empty.default` (picture/vector/sprite), `empty.sessions` (picture/vector/sprite), `hero.home` (picture/sprite), `page.banner` (picture/sprite), `question.art` (picture, *guarded*), `nav.footer` (picture/vector). Backdrops add `opacity` (`0..1`, per-mode), `dim` (`0..0.6`, black veil, per-mode), `drift` (`none|slow`), `drift_image` (per-mode), and `drift_seconds` (`40..120 s`).
- **`icons.json`:** path data per contract icon name (never SVG files), with contexts `default` and `nav`. Missing icon names fall back to the built-in `lucide-react` icon.

### 8.2 Graph (`graph`)

- **Background:** `pattern` (`dots`, `grid`, `lines`, `cross`, `none`, `vector`, `transparent`), `gap` (`8..48 px`), `size` (`0.5..4 px`), `vector` + `tile` (`16..480 px`), optional `overlay: { vector, tile }`. `transparent` shows `backdrop.canvas`.
- **Edge kinds:** `all` (base across kinds), `handoff`, `talk`, `loop`, `conditional`, `data`, `next-round`, `internal`, `router-on`, `router-back`, `step-order`, `conditional-default`.
- **Edge states** (lowest to highest): `idle`, `ran`, `hover`, `selected`, `running`, `failed` (`running` always overrides `selected`; see `THEME_EDGE_STATE_ORDER` in `themeContract.generated.ts`).
- **Edge path:** `step` (`radius 0..16 px`), `smooth`, `bezier`, `straight`, `cable { sag 0..120 px, per_dx 0..0.4 }`, `sketch { base: step|bezier, wobble 0..3 px, pressure 0..1 }` (seeded by edge id). Hit testing stays on the plain path.
- **Edge paint:** `width`, `dash`, `march`, `cap`, `color` (`token-color`), `opacity`, `casing`, `glow`, `arrow` (`triangle|block|drawn|none` or `{ shape, color?, end_color? }`), `crisp`.
- **Ports:** `shape` (`dot`, `square`, `ring`, `socket`), `lit` (`none`, `edge`). Always inside the 14 px target.
- **Charts:** `series` (1–6 `token-color` entries), `fills` (`solid`, `hatch`, `dots`, `cross`, `rows`, `outline`).

### 8.3 Terminal (`terminal`)

Colors come from `term-*` tokens and are handed to xterm as `#rrggbb`. `terminal` fields: `font` (follows `mono`), `font_size` (`10..16 px`), `line_height` (`1..1.8`), `cursor` (`block|bar|underline`), `blink` (boolean, off under `reduced`). `tokens.<block>.terminal.scheme: "dark"` keeps the terminal dark in light mode.

---

## 9. Wording and annotations (D-111)

Themes never contain display strings. Voice slots select English catalog keys that language packs translate:

- **`voice.hero`:** `count` (`home.hero.count`, `home.hero.waitingCount`, `home.hero.failedCount`), `sentence` (`home.hero.running`, `home.hero.waiting`, `home.hero.failed`), `count-sentence` (`home.hero.count`, `home.hero.waiting`, `home.hero.failed`). Plural suffixes: `.none`, `.one`, `.other`.
- **`voice.output`:** `label` (default), `sentence` (`flow.output.sentence`).
- **`annotations.anchors`:** optional allow-list from the 15 fixed anchors (omitted = all; `[]` = none). Notes use `font-note` with a drawn arrow, never cover controls, drop when they do not fit, and hide from assistive tech when repeating visible text: `home.live`, `quota.lowest`, `quota.halfway`, `question.recommended` *(guarded)*, `live.streaming`, `turns.started`, `turns.halfway`, `turns.nearly-done`, `flow.loop`, `empty.needs-you`, `empty.sessions`, `empty.flows`, `empty.agents`, `empty.board`, `empty.outputs`.

---

## 10. Safety model (data layers)

1. **Protected surfaces (`<Protected>`):**
   - **Locked** (always `base`, current light/dark mode; confirm button arms **800 ms late** with focus on Cancel): plugin/language/theme install and update notices, raw CSS warning/use/trial-end dialogs, execution disclaimer, keep-or-revert bar, safe-theme banner.
   - **Guarded** (theme `color` and `radius` only; host fonts, no part styles, decorations, or unapproved slots): `AlertDialog`/`Dialog` destructive confirmations, `DeleteImpactDialog`, `ProjectRecordsChoice`, `ErrorBanner`, `ErrorBoundary`, `FieldErrorText`, `AnswerGatePanel`, `TurnGateBanner`, Stop everything (`NavFooterActions`), `ConnectionStatusStrip`, `RecoveryBannerStrip`, `LimitHoldStrip`, `NotificationPrompt`.
2. **Readability floors (refused on failure, `low_contrast`):**
   - Text pairs: **4.5:1** WCAG ratio (`display` text at a display step: **3:1**); signals and focus ring: **3:1**.
   - Translucent colors are composited over their surface; backdrops are checked against the lightest and darkest extremes at each mode's `opacity` and `dim`; patterns against both colors; tape labels against the tape color.
   - Advisories (terminal ANSI 0–15 on `term-background`, edge colors on `canvas`) warn without refusing.
   - Run statuses are distinguished by **glyph shape or label**, not color alone (`color_may_repeat: true`).
3. **Keep-or-revert and safe theme:**
   - First apply of a pack version shows a locked 15 s bar; no answer reverts.
   - **Safe theme** leaves settings untouched and immediately wears `base` with `data-effects="reduced"` and no raw CSS via:
     - shortcut **`Mod+Alt+Shift+0`** (works while typing and over dialogs),
     - URL query **`?theme=safe`** (read before first paint),
     - desktop launch flag **`--safe-theme`**.
   - CLI recovery: **`flow-daemon theme reset`** sets `appearance.theme_pack = "base"` and `appearance.raw_theme_css = false`.
4. **First paint without flash:** `localStorage['prometheon.themepack.v1']` caches the compiled stylesheet, hash, fonts to preload, and runtime object (never raw CSS). The boot script skips it when `?theme=safe` is present and refreshes on startup and window focus when the daemon's hash changes.

---

## 11. Raw CSS (layer 7, developer switch)

A pack may include one `raw.css` file written by its author. It is **off by default** and never used by first-party themes. It cannot be fully checked by the host, so every protection below relies on browser/runtime mechanisms the CSS text cannot override.

### 11.1 Two keys

1. **Developer switch:** `appearance.raw_theme_css` (**Settings → Appearance → Raw theme CSS (developer)**), off by default. Enabling opens a locked warning dialog (800 ms late arming). Turning it off drops raw CSS from every pack immediately.
2. **Per-pack-version consent:** `PUT /api/themes/{id}/raw-css` records consent bound to the BLAKE3 notice hash of `{ id, version, css }`. A pack installed with the switch off keeps raw CSS unused; enabling the switch later does not activate it until the user confirms via **Use its raw CSS…**. A new version asks again.

### 11.2 Loading and cascade order

- Never in the boot script or `localStorage`. Loaded only after settings are read, and never in safe theme.
- Loaded as `@import url("<daemon>/api/themes/<id>/raw/<hash>.css") layer(pm-raw);` — never wrapped or rewritten.
- Declared cascade order (lowest to highest):
  `pm-guard, theme, base, components, utilities, vendor, host, pm-pack, pm-raw`.
- `pm-guard` holds only `!important` host guards (reduced motion and node chrome resets). Because an earlier layer's `!important` beats a later layer's `!important`, **reduced motion still wins**.
- Raw CSS reaches packaged assets without URLs via `--asset-<id>` (images) and `font-family: "asset-<id>"` (fonts).

### 11.3 Trust-surface suspension and the 15-second trial

- **Raw CSS and a locked surface (or `AlertDialog`) are never in the DOM at the same time.** `<Protected level="locked">` and `AlertDialogContent` disable the raw stylesheet before mounting, then re-enable it when the last one closes. While raw CSS is active, `AlertDialog` confirming buttons also arm 800 ms late.
- **First use is a trial, not a bar:** raw CSS runs for **15 seconds** with no host bar, then is suspended while a locked dialog asks **Keep it**, **Use it without its raw CSS**, or **Go back** (auto-reverts after **30 seconds** with no answer). Safe theme ends the trial immediately.

### 11.4 Content-Security-Policy and static check

- **The wall is CSP:** `flow-daemon` serves the app page with `default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; connect-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-src 'none'; frame-ancestors 'none'`. Tauri fallback and Vite dev add only loopback daemon origins.
- **The static check is a courtesy:** tokenized to CSS Syntax Level 3 with escapes resolved, refusing > **256 KiB**, secret pattern matches (`secret_found`), address-taking constructs (`url()`, `src()`, strings inside `image-set()`/`image()`, `@import`, `@font-face`, `@namespace`), and unclosed/mismatched blocks, strings, or comments (`raw_css_invalid` with 1-based line).

### 11.5 Residual risks (stated plainly)

1. **Everything outside a locked surface or `AlertDialog` can lie.** Raw CSS can restyle, hide, move, cover, or replace wording on ordinary controls, error banners, status dots, and review gates. Actions without a confirmation dialog have no honest re-check.
2. **It can draw a fake.** It can imitate notices or banners visually, though a real notice/confirmation always drops raw CSS and arms late. A user can still be tricked into a first click on an ordinary control.
3. **Readability is no longer guaranteed.** Contrast floors, minimum type sizes, focus rings, and status separation are checked only on the data tokens. Only reduced motion still holds.
4. **One wall against remote loads.** If CSP is misconfigured or bypassed in a WebView, CSS can exfiltrate data via requests; loopback-allowing CSP (dev server / Tauri fallback) also allows local GETs. `RAW-04` verifies the wall in the capture browser, not in WebKit.
5. **Suspension depends on `<Protected>`.** Any new trust surface that omits `<Protected>` is exposed until caught by lint, tests, or review.
6. **It can make the app unusable or slow.** Recovery uses `Mod+Alt+Shift+0`, `?theme=safe`, `--safe-theme`, or `flow-daemon theme reset`.
7. **It breaks without warning.** Compatibility reports cover the data layers only.
8. **The two keys are settings, not OS locks.** A local process running as the user can flip the settings file or call the local API (the same privilege that can install a plugin).

---

## 12. Routes, CLI, limits, and refusal codes

### 12.1 HTTP routes

| Route | Description |
| --- | --- |
| `GET /api/themes` | Core version, contract version, `base`, and installed packs with compatibility and report. Read-only. |
| `POST /api/themes/preview` | Preview `{ kind: "folder"|"file"|"inline", ... }`: returns manifest, compatibility, report, notice, `replaces_version`, `unchanged`, and compiled theme (`data:` asset URLs). Writes nothing. |
| `POST /api/themes` | Install with `source`, `confirmed_notice_hash`, `replace`, optional raw CSS consent → `201 InstalledThemePack`. |
| `GET /api/themes/{id}` | Installed pack details. |
| `GET /api/themes/{id}/compiled` | Compiled stylesheet, hash, fonts, runtime object, asset paths, optional raw CSS URL. |
| `GET /api/themes/{id}/assets/{hash}.{ext}` | Asset or generated SVG bytes (`immutable`, `nosniff`, `CSP: sandbox`). |
| `PUT /api/themes/{id}/raw-css` | Record or withdraw consent for this version's raw CSS (refused if switch is off). |
| `GET /api/themes/{id}/raw/{hash}.css` | Checked raw CSS (`immutable`, `nosniff`); `404` unless switch on and consent recorded. |
| `DELETE /api/themes/{id}` | Remove pack (`204`). |

Applying a theme uses the existing settings PATCH (`appearance.theme_pack`). Diagnostics lists installed packs, active pack, safe-theme state, and raw CSS state.

### 12.2 CLI commands (`flow-daemon theme`)

```sh
flow-daemon theme check ./my-theme                         # check offline (no port, no FLOW_DATA_DIR)
flow-daemon theme check ./my-theme --strict                # also fail on any unknown or ignored entry
flow-daemon theme check ./my-theme --contract ./other.json # check against another contract file
flow-daemon theme check ./my-theme --emit ./out            # write theme.css, runtime.json, generated/*.svg
flow-daemon theme pack ./my-theme -o my-theme.prometheon-theme-pack.json
flow-daemon theme reset                                    # reset to base and turn raw CSS off
```

Exit codes: `0` pass, `1` refused (or unknown/ignored under `--strict`), `2` bad usage.

### 12.3 Caps and refusal codes

**Limits:** manifest `16 KiB` · `theme.json` `512 KiB` · `icons.json` `1 MiB` · `vectors.json` `1 MiB` · `raw.css` `256 KiB` · font `2 MiB` (max 8) · image `4 MiB` (max 4096 px) · sound `512 KiB` (max 5 s) · 64 assets · `16 MiB` total pack files (`24 MiB` POST/single-file body limit for base64) · `256 KiB` compiled stylesheet · 64 installed themes.

**Refusal codes** (returned in `theme_refusal`): `unreadable`, `unsafe_id`, `builtin_theme`, `unsupported_schema_version`, `invalid_manifest`, `needs_newer_core`, `too_large`, `invalid_value`, `out_of_bounds`, `bad_asset`, `low_contrast`, `touches_mismatch`, `secret_found`, `raw_css_invalid`, `raw_css_off`, `nothing_to_use`, `notice_not_confirmed`, `already_installed`, `not_installed`, `too_many_packs`.

---

## 13. Authoring tools (`scripts/theme-tools/`, KIT-05)

Plain Node scripts with zero dependencies (tested by `node --test scripts/theme-tools/theme-tools.test.mjs`):

```sh
# Convert SVG icons (folder, sprite, or lucide-react dir) to icons.json path data
node scripts/theme-tools/icons-from-svg.mjs <source>... [--map map.json] [--context default|nav] [--grid 24] [--style stroke|fill] [--stroke-width 2] [--out icons.json]

# Convert frame, tile, and logo SVGs to vectors.json (exact token color matching only)
node scripts/theme-tools/vectors-from-svg.mjs <svg>... [--css theme.css] [--colors colors.json] [--out vectors.json]

# Add seeded hand-drawn wobble to stroke icons (optionally filling gaps --onto a drawn set)
node scripts/theme-tools/roughen-icons.mjs <icons.json> [--onto drawn.json] [--seed text] [--context default|nav] [--wobble 0.45] [--step 1.47] [--out icons.json]

# Extract draft OKLCH token table from a proposal's css/theme.css
node scripts/theme-tools/tokens-from-css.mjs <theme.css> [--map map.json] [--out draft.json]
```

Each tool validates its output against the contract bounds and exits `1` on refused/missing items or `2` on bad usage.

---

## 14. Testing and visual comparison

1. **Offline & schema checks:**
   - `flow-daemon theme check . --strict`
   - Editor / CI validation against `definitions/theme.schema.json`.
2. **Ten-screen capture (`KIT-01`):** captures 10 screens (`01 home`, `02 agents`, `03 harness`, `04 flow`, `05 live`, `06 graph`, `07 question`, `08 board`, `09 summary`, `10 settings`) in dark and light at 1440×900 (plus `-full.png` twins) using isolated ports and fake CLIs only:
   ```sh
   THEME_DIRS=/abs/path/to/my-theme THEME_PACK=my-theme THEME_EFFECTS=full \
     scripts/orchestration/capture.sh <core checkout> <out> scripts/orchestration/theme-screens.driver.mjs
   ```
3. **Comparison sheet & determinism check (`scripts/theme-compare.mjs`):**
   ```sh
   node scripts/theme-compare.mjs <out>/my-theme <proposal-folder> <out>/my-theme/compare.html
   node scripts/theme-compare.mjs --same <captures-a> <captures-b> [--levels 4] [--pixels 100]
   ```
   The HTML sheet places each proposal image beside its capture with coarse 16 px block difference hints (never pass/fail). `--same` compares two PNG folders pixel by pixel (exit `0` if within tolerance, `1` if different).
4. **Reach & integrity browser check (`KIT-02`):**
   ```sh
   THEME_DIRS=/abs/path/to/my-theme \
     scripts/orchestration/capture.sh <core checkout> <out> scripts/orchestration/theme-reach.driver.mjs
   ```
   Writes `theme-reach-report.json` checking reach, locked immunity, integrity across navigation/node-card pairings, same node boxes, port drag/reconnect, and 200-edge pan benchmark.

---

## 15. Installing without a screen (§6.9)

Scripts and `scripts/dev/sync-extensions.mjs` use the same preview/install routes as Settings:

1. `POST /api/themes/preview` with `{ "kind": "folder", "path": "<absolute path>" }`.
2. If `preview.unchanged` is `true`, stop.
3. `POST /api/themes` with `{ source, confirmed_notice_hash: preview.notice.notice_hash, replace: Boolean(preview.replaces_version) }`.

```sh
node scripts/dev/sync-extensions.mjs [--daemon http://127.0.0.1:8421] [--themes-dir ../themes]
```

`sync-extensions.mjs` never applies a theme (`appearance.theme_pack`), never enables `appearance.raw_theme_css`, and never confirms raw CSS consent.

---

## 16. What a theme cannot do

- **No code or scripts.** A pack cannot run JavaScript, WASM, or shell commands, and cannot load runtime UI libraries (D-113).
- **No wording.** Apart from manifest metadata, every word comes from the host catalog and language packs (D-111).
- **No remote network loads.** Data layers cannot express URLs; assets are bundled and served locally under CSP.
- **No arbitrary layout or node resizing.** A theme cannot move an individual button, invent widgets, or resize graph nodes, Step frames, grid snaps, or saved positions (D-098).
- **No hiding required chrome.** The Step timeline, canvas toolbar with zoom, mini map toggle, labelled Stop everything button, status labels where shown today, and focus ring are always drawn.
- **No overriding locked surfaces.** Install notices, raw CSS warnings, disclaimers, keep/revert bar, and safe-theme banner always wear `base`.
- **No animated images, inline SVG files, or unverified fonts.** Images must be still (motion uses sprites or CSS drift); icons/vectors are checked path data only; fonts are `woff2`.
- **No guaranteed readability/integrity under raw CSS.** Layer 7 trades those guarantees for full stylesheet control (§11.5).
