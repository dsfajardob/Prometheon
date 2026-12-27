# Line C themes: the build plan (EPC-025)

Written 2026-12-27 from `docs/plan/LINE-C-THEMES.md` (the spec, with its user-answer appendices), `docs/plan/LINE-C-SPLIT.md`, the seven designs in `theme-proposals/`, and the UI code on `dev` at `09f7d58d`. It replaces the spec's §10 (57 tasks) as the list to dispatch from. Where this file and the spec differ, this file says so and gives the reason.

**Paths.** The core repo is `/Users/davsatu313/Documents/Prometheon/prometheon/`; every path below without a leading folder is relative to it. Theme packs are their own repos at `/Users/davsatu313/Documents/Prometheon/themes/<id>/` (written `themes/<id>/` below). The designs are in `/Users/davsatu313/Documents/Prometheon/theme-proposals/<id>/` (read-only).

**In one page.**

- **Seven packs:** `kiln` (pilot, the fresh-install default), `ink`, `bitfire`, `bored` (today's look), `galley`, `faceplate`, `ink_2`. Bundled with the app: **kiln, ink, bitfire**. Downloadable: bored, galley, faceplate, ink_2 (§E).
- **The core keeps one plain look, `base`.** It is what safe mode, locked trust surfaces and an install with no pack wear. It is not "bored" and not marketed. Today's values move to `themes/bored/` (§0.2).
- **The designs need more than the spec's six layers can say.** Each such need becomes a host-made alternative or effect that the theme chooses by data (§A, §B). The spec's two structural alternatives (top bar, banner card, D-105) stay and are joined by a rail, a dock and about twenty smaller choices.
- **No new run-time library.** Everything the designs take from Base UI, Motion, Paper Shaders, dnd-kit, Recharts, Sonner, cmdk and the rest is covered by our primitives, CSS and about 600 lines of host code (§C).
- **A theme never carries words.** Headlines and notes are host catalog keys that language packs translate; the theme picks the voice (§B.6).
- **86 tasks in 18 waves** of at most five, plus one closing check by the orchestrator. Wave 1 starts now: `CONTRACT-01`, `ENGINE-01`, `TOKENS-01`, `NAV-01`, `KIT-01` (§F.3 has their briefs).
- **Six open questions** for the user in §G. None blocks a wave; each has a default the build follows.

---

## 0. What changes against the spec

### 0.1 Preconditions (orchestrator steps, not tasks)

| # | Step | Needed before |
|---|---|---|
| P0 | Land `task/LINEC-CONTRACTS` (tip `1f18318a`, full gate green) on `dev`. Its pack store, notice hash, source enum and diagnostics shapes are reused. | `CONTRACT-02` (wave 2). Wave 1 does not need it. |
| P1 | Cut `epic/EPC-025-themes` from `dev`; one feature branch per feature of §F.4. | Wave 1 |
| P2 | Line C step 2 (language loading, run API, form and matrix renderers) on `dev`. | `PLUGVIEW-01` to `-03` only |
| P3 | Allow the theme tasks to fetch two MIT icon sets (Phosphor, pixelarticons) and the fonts' licence texts (§G, Q6). | `THEME-01` (wave 14) |

The folder move is done: `themes/` exists with its guide files.

### 0.2 Decisions this plan adds or changes (proposed numbers; the orchestrator records them)

| ID | Decision | Why |
|---|---|---|
| D-101 (changed) | **The built-in look is `base`, a plain pack in `definitions/themes/base/`.** Achromatic, system fonts, no pictures, sidebar, standard card. Locked surfaces, safe mode and "no pack installed" wear it. Reserved ids: `base`, `default`, `safe`, `system`, `light`, `dark`. | User, 2026-12-27: "bored" is an ordinary swappable pack. |
| D-107 | **`bored` is `themes/bored/`.** It is built by copying the built-in pack before `BASE-02` replaces its values, so it reproduces today's look exactly. `DESIGN.md` Part B (the values and taste) moves there with it. | Same. |
| D-108 | **Bundled packs and the default are configuration:** `definitions/bundled-themes.json` = `{ "bundled": ["kiln","ink","bitfire"], "default": "kiln" }`. With `appearance.theme_pack` never set, the app uses `default` when that pack is installed, else `base`. | User: the default can be any bundled theme; kiln for now. |
| D-109 | **The alternative catalog, version 1** (§B.1): `nav.model` gains `rail` and `dock`; new slots for the palette, Home, meters, status glyphs, group headers, the command line, the question, ports, avatars and the loop route. All are core code, tested by the core. | The seven designs (§A). D-105 is kept whole. |
| D-110 | **Host effects** (§B.2): frames and marks drawn from path data, seeded hand-drawn strokes, pattern fills, glass with a budget and a solid fallback, glow, sprite animation, a drifting backdrop. Each is typed, bounded and written by the host. | A pack carries no code and no CSS. |
| D-111 | **A theme never supplies wording.** Voice variants are English catalog keys with fallbacks; the theme picks among them (§B.6). | Language packs must keep working under every theme; text in a pack could misstate state. |
| D-112 | **Type roles.** Two more font roles (`font-display`, `font-note`), font variation axes, weights 100 to 900, and a display scale that only parts marked `display` may use (§B.3). | Headlines of 84 to 190 px; Mona Sans width axis; Doto 900. |
| D-113 | **No new run-time dependency** for themes (§C). | AGENTS.md §2, HC6, WebView cost. |
| D-098 (kept) | Graph geometry stays the host's. The flow pictures of galley, faceplate and kiln are matched in style, not in node size (§G, Q2). | Saved node positions; `packages/domain` layout is pure code. |
| D-099 (kept, one question) | Two protected levels as decided. Whether a guarded surface may take a known font and checked part styles is Q1 in §G; the mechanism is built, the data defaults to the decision as taken. | The question screen and the warning strip are guarded, and both are in the reference pictures. |

### 0.3 What stays exactly as the spec has it

The pack format and lifecycle (§6), the safety model for the data layers (§4.1 to §4.5), raw CSS behind the developer switch (§4.6), the lint (§5.5), the fixtures and checks (§9), the stylesheet layers (§5.3), and "tag, don't rewrite" for the sweep (§5.4).

---

## A. What each design needs from the host

The spec's layers: **1** tokens, **2** assets, **3** part styles, **4** alternatives, **5** shell layout, **6** graph and terminal. "Spec" in the tables means the spec as written can express it. Everything else names the host capability of §B that carries it.

Common to faceplate, bitfire, galley and kiln (their `docs/screens.md`, "What changed from today's app"): no wide sidebar; project, saved flows and agent library open from buttons in the top row; Home shows each running session once under a large state line; the step strip, mini map and zoom buttons are not drawn. The first three are alternatives (§B.1). The last is an accepted difference: AGENTS.md §6.2 requires the Step timeline, and the designs say "keep them in the canvas toolbar if people use them".

### A.1 kiln (pilot, default): smoked glass, a dock, one glowing line

| Layer | Needs | Carried by |
|---|---|---|
| 1 | 16 colors per mode, six of them translucent; radius 16 to 26 and pills; blur 26 px with saturate 1.35; shadows with an inset top light and a negative spread; 140/240/150 ms | Spec, plus `inset` and spread -32..32 in shadows, `saturate` token |
| 1 | Mona Sans on its width axis (103 and 115), weights 400 to 620; titles of 40, 46 and 84 px | `font variation`, `display scale` |
| 2 | 2 fonts, 2 smoke stills and 1 robot per mode, Phosphor icons (light in the dock, regular elsewhere) | Spec; the icon context `nav`; art slots `hero.home`, `question.art` |
| 3 | Glass on panels, dock, toolbar; flat tiles; solid cards and nodes; the primary button is the only one that glows; a running node has a halo | `glass` (with budget and fallback), `glow`; the rest spec |
| 4, 5 | Dock at the bottom; title, project, flows, library and stop in the top row; palette and agent list float over the canvas; toolbar as a pill on top; toasts above the dock; 80 px clearance at the foot | `nav.model: dock`, `palette.model: floating`, `hud.position: top`, `toast.corner: bottom-center` |
| 4 | Home: "4 running" over art, sessions as four tiles; quota as rings; one segment per turn; the question as one large panel | `home.layout: hero`, `home.sessions: tiles`, `meter.quota: ring`, `meter.turns: segments`, `question.layout: spotlight` |
| 6 | Bezier edges with a 2 px hand wobble and a glow under them; the loop as one ember line below the nodes; transparent canvas over the smoke; terminal solid black in both modes | edge path `sketch`, edge `glow`, `graph.loop.route: under`, background `transparent`, `term-scheme: dark` |
| effect | Smoke that drifts; panels solid under reduced transparency; ring turns once per 2.6 s | backdrop `drift: slow`, the effects level (`data-effects`), animation `spin` |

### A.2 ink: graphite on carbon, drawn frames and icons

| Layer | Needs | Carried by |
|---|---|---|
| 1 | 12 colors; radius 0; no shadows; 100 ms; JetBrains Mono as the reading face, Chakra Petch 600 for headings, Caveat for asides | Spec, plus `font-note` |
| 2 | 4 fonts; 8 frame drawings, 2 tiles, a logo, a skyline and a sleeping robot as SVG; 61 hand-drawn icons | `vectors.json` (path data, never an SVG file); icons are spec, with the names ink does not draw (75 of the spec's 136) made by `roughen-icons` (`KIT-05`) |
| 3 | Frames by `border-image` (plain, dashed, running, problem); a 7 px clipped bottom-right corner; carbon weave in the sidebar; 24 px dot grid with registration crosses; an ember stroke under the current place; hatched quota bars; tags with uneven corners; a card in the hand tilts 2° with a hard 5 px offset | `frame`, `corner: bevel` on one corner, `pattern` (weave, dots, hatch), vector tile, `marker: underline`, per-corner radius, state `dragging` |
| 4 | Sidebar and Home as today; status as drawn marks; agents as letters; the loop under the nodes | `status.glyph: mark`, `avatar.model: monogram`, `graph.loop.route: under` |
| 6 | Square-cornered step edges 1.6 px; green where the flow has run; loop dashed 6 6 with a handwritten label | Spec, plus edge paint by state `ran` |

### A.3 ink_2: the notebook variant (a separate pack)

Same mechanisms as ink (its live pages use the same `border-image` frames and tiles). What differs:

| Layer | Needs | Carried by |
|---|---|---|
| 1 | Caveat Bold for page, section and lane headings, never under 22 px; body 14 px; 180 ms | `font-heading` with `min_px` (below it the host uses `font-sans`) |
| 3 | 2 px organic frames with no clipped corner; 24 px lined grid with crosshair tile; a flat highlighter over the lower two thirds of the current item; hover fills with the highlight; a hazard-stripe rule around "what it may never do" | `frame`, `pattern: grid`, `marker: block`, `pattern: stripes` on `separator` tone `danger` |
| 4 | One or two handwritten margin notes per view with a curved arrow ("4 live", "halfway", "recommended", "streaming") | `annotations: on` (host anchors, host words, §B.6) |

Build note in §D.

### A.4 faceplate: a machined control desk

| Layer | Needs | Carried by |
|---|---|---|
| 1 | Displays dark in both modes; key gradient pair; radius 3 to 7; up to five shadows with insets; a needle easing that overshoots | Spec (`custom` tokens), shadow list of 6, cubic-bezier y up to 2 |
| 1 | Host Grotesk; Doto 900 for readouts (190, 58, 30 px); Covered By Your Grace on tape | `font-display`, `font-note`, weights to 900, `display scale` |
| 2 | 4 fonts, brushed metal per mode, a robot on paper, Phosphor fill icons | Spec |
| 3 | Keys that stand up and travel 2 px; displays and wells that sink; modules with a bevel, metal texture and two screws; tape labels with a torn edge, tilted 0.7°; index cards with ruled lines | Spec (gradient, shadows, lift, picture fill), `corner-marks: screw`, `tape`, `pattern: lines`, `lift` with brightness |
| 4, 5 | A 112 px rack of keys (icon over label), stop as a large round button at its foot; a display across the top with the title and the context keys; nodes and agents in a drawer below the canvas | `nav.model: rail`, `stop.model: round`, `palette.model: drawer` |
| 4 | Home: a large readout, sessions as channel strips; quota as needle gauges with a red zone; a turn ladder; lamps for state; the question as a printed slip with four large keys | `home.layout: hero`, `home.sessions: tiles`, `meter.quota: gauge`, `meter.turns: segments`, `status.glyph: lamp`, `question.layout: spotlight` |
| 6 | Sockets at the foot of each module; cables that sag between them, 6 px with a casing; green has run, grey has not, ember loops back with a tape label; a rail across the dark rack | `node.ports: foot`, port shape `socket`, edge path `cable` with a casing, edge label as tape, a vector tile as canvas background |

### A.5 bitfire: a one-bit terminal with a fire

| Layer | Needs | Carried by |
|---|---|---|
| 1 | 12 colors; radius 0; motion in steps, never eased; Geist Pixel at five exact sizes (19.75 to 158 px); Geist Mono for reading | `ease: steps(n)`, `display scale` set to those sizes, `font-display` |
| 2 | 2 fonts; a fire sprite of 16 stacked frames, a city and a robot per mode; pixelarticons | `sprite`, `rendering: pixelated` with whole-number scale; icons are spec |
| 3 | Panes with a 1 px border and the title set into it; a 2 px button border made of four shadows; selection inverts; state as a dither pattern (25, 50 moving, 50 still, 100); dotted leaders; cards as small windows; hard 3 and 8 px offsets; a pixel brush ring around the thing to look at | `group.header: legend`, spec shadows, `pattern: dither` with animation `shift`, `leader: dots`, a `mark` of kind `brush-ring` |
| 4, 5 | A 44 px menu bar; a 42 px command line fixed at the foot with key hints; shortcuts shown on main actions; rows numbered 1 to 4 that answer to keys | `nav.model: topbar`, `command.model: line`, `kbd.hints: actions`, `list.hotkeys: numbered` |
| 4 | Home: fire banner with "4 running", sessions as a table; quota as bars that dissolve through patterns; one cell per turn; glyph and word for state; a city banner on Agents and Settings | `home.layout: hero`, `home.sessions: table`, `meter.turns: segments`, `status.glyph: block`, art slot `page.banner` |
| 6 | Dotted canvas; square nodes with the title in the border; right-angled 4 px wires with crisp edges and block arrowheads; dashed ember loop | `node.card: banner` (D-105), arrow `block`, `crisp` edges; the rest spec |

### A.6 galley: a newspaper page marked in pencil

| Layer | Needs | Carried by |
|---|---|---|
| 1 | 10 colors (the accent differs per mode); radius 0; rules of 4 px, 1 px and a hairline; Libre Caslon Condensed with its italic at 22 to 124 px; Schibsted Grotesk; a handwriting face from 19 px | Spec, `font-display`, `font-note`, `display scale`, italic font asset |
| 2 | 5 fonts, paper texture, an engraved robot and a torch per mode, Phosphor regular icons | Spec; art slots |
| 3 | No boxes: a rule above each group, vertical rules between columns; a masthead closed by a thick and a thin rule; fields as a line to write on; underlined quiet buttons; engraved hatching in bars; a clipping in the hand | Spec (borders per side, text decoration, decoration gradient), `pattern: hatch` |
| 3 | Pencil marks with one meaning each: ember underline (you are here), green ring (running), ember ring (look here), arrow (goes to), red double underline (hold on); each draws itself once in 200 ms | `mark` by state (underline, ring, arrow, double underline) with `draw_in` |
| 4 | The state of Home as a sentence ("Four sessions are running. Nothing is waiting on you."); sessions as stories in columns; quota as 128 px numerals with a bar and a note; the question as the headline with answers at 48 px in two columns; "gives idea, Text" under each step; the wordmark set in type | `home.layout: hero` with `voice.hero: sentence`, `home.sessions: tiles`, `meter.quota: numeral`, `question.layout: spotlight`, `voice.output: sentence`, `brand.model: wordmark` |
| 6 | A step is a word; agent, role and output sit under it; pencil arrows between steps; the loop as one long ember stroke with a note | `step-title` on the display scale (inside the 54 px header band), edge path `sketch` with pressure, arrow `drawn`, `graph.loop.route: under` |

### A.7 bored: today's look

Tokens only: the 63 light and 62 dark custom properties of `packages/canvas/src/styles.css`, the ambient wash and the HUD blur. Sidebar, standard card, built-in icons. The spec's layer 1 covers all of it.

### A.8 What the spec as written cannot express (the union)

1. Navigation as a rail or a dock; context keys and global actions outside a sidebar.
2. Per-screen compositions: the Home hero and its three session presentations, the spotlight question, palette as a drawer or as floating panels, the command line.
3. Meters as segments, gauge, ring or numeral; status glyph families; group titles set into the border.
4. Frames and marks drawn by hand (`border-image` is not a style-block property, and SVG files are refused as assets).
5. Pattern fills (dots, grid, weave, hatch, checker, dither, stripes), torn tape, screws.
6. Glass on arbitrary parts with a budget and a solid fallback; glow (`filter` is refused); inset shadows.
7. Display sizes, extra font roles, variation axes, weight 900, a minimum size for a heading face.
8. Step easing, sprite animation, pixelated pictures, a drifting backdrop.
9. Edges as cables, pencil strokes or glowing lines; block arrowheads; the loop routed under the nodes; ports at the foot.
10. Wording that changes with the theme.

---

## B. The capability catalog (what the host offers, what a theme picks)

Everything here is core code, typed in `definitions/theme-contract.json`, tested by the core, and chosen by a theme with plain data. A theme that names something the catalog lacks gets a report line, not an error (spec §6.6). `CONTRACT-01` writes this section into the contract; where this section and the spec's §3 differ, this section is the newer one.

### B.1 Alternatives (the `slots` object of `theme.json`)

The first value is the built-in one. "Used by" lists the packs that pick a non-default value.

| Slot | Values | What the host draws | Parameters | Used by |
|---|---|---|---|---|
| `nav.model` | `sidebar`, `rail`, `topbar`, `dock` | See below | `nav.side: left, right` (sidebar, rail); `dock.labels: always, current, none` | rail: faceplate. topbar: bitfire, galley. dock: kiln |
| `node.card` | `standard`, `banner` | D-105: the banner frame has the standard frame's width, minimum height and port positions | none | bitfire, the `extreme` fixture |
| `node.ports` | `sides`, `foot` | Handles on the left and right edges, or inputs at the bottom left and outputs at the bottom right. Node size does not change | none | faceplate |
| `graph.loop.route` | `direct`, `under` | The loop-back edge takes the short way, or runs below the lowest node of the loop with its label on the long stretch | none | kiln, ink, ink_2, galley |
| `palette.model` | `column`, `drawer`, `floating` | The flow editor's agents and nodes: a column beside the canvas, a drawer below it, or two floating panels over it | `palette.side` (column, floating) | drawer: faceplate. floating: kiln |
| `hud.position` | `bottom`, `top` | Where the canvas toolbar sits | `hud.align: start, center, end` | kiln (top, center) |
| `toast.corner` | `bottom-right`, `bottom-left`, `top-right`, `top-left`, `bottom-center` | Where toasts stack. With the dock, `bottom-center` stacks above it | none | kiln |
| `inspector.side` | `right`, `left` | As in the spec | none | none |
| `home.layout` | `sections`, `hero` | Today's Home, or one state line with optional art above the same sections, each running session shown once | `hero.art: none, picture, sprite` | kiln, bitfire, galley, faceplate |
| `home.sessions` | `rows`, `table`, `tiles` | Running sessions as today's rows, as one dense table, or as up to four tiles | `tiles.columns: 2, 3, 4` | table: bitfire. tiles: kiln, galley, faceplate |
| `meter.quota` | `bar`, `gauge`, `ring`, `numeral` | One primitive, `Meter`. The gauge has a needle and a marked low zone; the numeral is a display-size number over a thin bar | `low_zone: 0.05 to 0.3` | gauge: faceplate. ring: kiln. numeral: galley |
| `meter.turns` | `bar`, `segments` | One fill, or one cell per turn (at most 24 cells, then it falls back to the bar) | none | kiln, bitfire, faceplate |
| `status.glyph` | `dot`, `mark`, `lamp`, `block` | Host-drawn families, each with five distinct shapes for the run states. A theme's icon set cannot replace them | none | mark: ink, ink_2, galley. lamp: faceplate. block: bitfire |
| `status.label` | `auto`, `always` | The status word beside the glyph where space allows today, or always | none | ink, ink_2, bitfire, galley |
| `group.header` | `inside`, `legend` | The title of a panel or a Step frame inside it, or set into its top border | none | bitfire |
| `command.model` | `palette`, `line` | Today's centred palette, or the same commands in a line fixed at the foot of the window | none | bitfire |
| `kbd.hints` | `off`, `actions` | Shows the shortcut on main actions that have one | none | bitfire |
| `list.hotkeys` | `off`, `numbered` | Numbers the first nine rows of a choice list and lets the number keys pick, guarded by `isEditableElementFocused` | none | bitfire |
| `question.layout` | `form`, `spotlight` | The pending question as today's form, or as one large panel with the answers as large buttons in two columns. Same controls, same test ids | `question.art: none, picture` | kiln, galley, faceplate (see §G, Q1) |
| `avatar.model` | `identicon`, `monogram` | Agent avatars as today, or as one or two letters on a tile | none | ink, ink_2, galley |
| `brand.model` | `mark`, `wordmark` | The logo picture, or the product name set in the display face | none | galley |
| `stop.model` | `button`, `round` | "Stop everything" as a labelled button, or as a large round one with the label under it. Always the destructive color, always labelled | none | faceplate |
| `voice.hero` | `count`, `sentence` | §B.6 | none | galley |
| `voice.output` | `label`, `sentence` | §B.6 | none | galley |
| `annotations` | `off`, `on` | §B.6 | `annotations.max_per_view: 1 to 3` | ink_2, galley |

**The four navigations.** All four are built from the same sections that `NAV-01` cuts out of `AppSidebar.tsx`, and each reaches every destination under the same test ids: every page of `APP_PAGES`, every plugin page, the projects with their search and "Open folder", the saved flows, the plan meter, and "Stop everything" with its error announced.

- `sidebar`: today's column, resizable and collapsible.
- `rail`: a fixed column of keys (icon over label), width token `nav-rail-width` (72 to 128 px). Projects, saved flows and the agent library open from the context bar.
- `topbar`: one bar above the main area (D-105). Places are tabs; those that do not fit move into "More" by measuring. The context keys sit at its end.
- `dock`: a floating bar at the bottom centre holding the places. The main area keeps a clearance (`dock-clearance` token). Under 1100 px of width it becomes a full-width bar.
- The **context bar** (rail and dock): screen title, project, saved flows, agent library, plan meter, Stop everything. In `topbar` the same keys are part of the bar.

**D-105 stands.** The top bar and the banner card are built exactly as decided. The rail and the dock are two more values of the same slot, on the same sections and the same context bar. The integrity check (spec §9.4) runs under each navigation with each node card (eight pairings) and under every other non-default value once, with the `extreme` fixture extended to pick them.

**Always drawn, whatever the theme:** the Step timeline above the flow canvas, the canvas toolbar with zoom, the mini map toggle, "Stop everything" with its label, the status word wherever it is shown today, and the focus ring.

### B.2 Effects (part-style properties the compiler writes)

A theme sets these inside a part's style block. The compiler writes all CSS; no value of the theme reaches the stylesheet as text.

| Property | Type and bounds | Allowed on | Under reduced effects |
|---|---|---|---|
| `frame` | Source `vector:<id>` or `sketch { kind: box, dashed-box; wobble 0 to 3 px; width 1 to 3 px; seeds 1 to 4 }`; `slice` 8 to 32; `width` 8 to 32 px; `outset` 0 to 8 px; color by token; one picture per tone and mode | Any surface part outside protected subtrees | Unchanged (a still picture) |
| `mark` | `kind: underline, double-underline, squiggle, ring, brush-ring, arrow`; color by token; `when`: a state or variant (`current`, `running`, `attention`, `danger`, `selected`); `draw_in: true, false`; seeds 1 to 4 | Parts flagged `markable` (nav item, list row, card, tab, heading, meter, badge) | Shown at once, no draw-in |
| `corner` | `bevel` per corner, 0 to 12 px | Surface parts | Unchanged |
| `pattern` | `kind: dots, grid, lines, weave, hatch, checker, dither, stripes`; `size` 2 to 48 px; one or two token colors; `level: 25, 50, 75, 100` (dither); `angle: 0, 45, 90, 135`; `animate: none, shift` | Fills of surface parts, meter fills, the canvas background | `shift` stops |
| `marker` | `kind: underline, block`; color by token; `cover` 0.2 to 1 | Text parts (nav label, heading, list title) | Unchanged |
| `glass` | `blur` 0 to 40 px; `saturate` 1 to 1.6; `fill` (a translucent token); `fallback` (an opaque token, required) | Parts flagged `glass`: nav, context bar, dock, panel, toolbar, popover, menu, toast | The fallback fill, no blur |
| `glow` | Color by token; `radius` 0 to 16 px; `strength` 0 to 1 | Parts flagged `glow`: primary button, status glyph, running node card, meter fill, edges | Off |
| `decoration` | Adds `corner-marks { kind: screw, bracket, cross; size 6 to 14 px; inset 4 to 16 px }`, `tape { color; tilt -2 to 2 deg; edge: torn, straight }` and `rule { kind: double }` to the spec's kinds | `tape` only on label parts that take no pointer input | Unchanged |
| `lift` | `translate` -2 to 2 px and `brightness` 0.9 to 1.15, per state `hover`, `active` | Controls | Unchanged (not motion over time) |
| `tilt` | -3 to 3 deg | Label parts; any card in state `dragging` | Unchanged |
| `leader` | `none`, `dots` | `kv-row` | Unchanged |
| `animation` | The spec's list plus `spin`, `breathe`, `shift`, `blink`, `draw-in`, `sprite` | Per the contract's flag on each part | All stop; the element shows its resting frame |

Rules the host enforces, not the theme:

- **Generated pictures.** A frame, a mark, a tile or a torn edge becomes a small SVG document that the compiler writes from checked path data and resolved token colors. The daemon stores it with the compiled theme and serves it on the theme's asset route with `nosniff` and a sandboxing policy. A pack still cannot ship an SVG file, and the stylesheet still holds no `url(` outside that route.
- **Glass.** A glass part inside a glass part is drawn flat. At most `glass.max` glass panels (1 to 8, default 6) are blurred per screen, in document order; the rest take the fallback fill. Node cards, the terminal and every protected surface are never glass.
- **Contrast.** Each text pair is checked on the fallback fill and on the worst case of the picture behind the glass; on a pattern, against both of its colors; on a marker, against the marker color. A pack that fails is refused (D-100).
- **Effects level.** `html[data-effects="full" | "reduced"]` is set before first paint from the setting `appearance.effects` (`auto`, `full`, `reduced`), the system's reduced-motion and reduced-transparency requests, and, on `auto`, a one-time frame-time probe that drops to `reduced` on a slow compositor. `reduced` turns off blur, glow, drift, sprite play and every animation above. `?theme=safe` implies it.
- **Pointer safety.** Marks, decorations and frames are drawn on pseudo-elements with no pointer events. Nothing in this table changes an element's box, so hit targets stay where the base look puts them.

### B.3 Tokens added to the spec's list

| Token | Type | Bounds | Note |
|---|---|---|---|
| `font-display`, `font-note` | Font family | A packaged font or a system stack | Join `font-sans`, `font-mono`, `font-heading` |
| `font-<role>-variation` | Axis list | `wdth` 75 to 125, `wght` 100 to 900, `slnt` -12 to 0, `opsz` 8 to 144, `ital` 0 or 1 | Only axes the manifest declares for that font |
| `font-<role>-weight-*` | Number | 100 to 900 | Was 300 to 700 |
| `font-heading-min-px`, `font-note-min-px` | Length | 0 to 28 px | Under it, the host uses `font-sans` for that text |
| `text-display-1` to `text-display-4` | Length | 28 to 200 px | Usable only by parts flagged `display`: `page-title`, `hero-value`, `stat-value`, `question-title`, `meter-numeral`, `step-title` (clamped to the 54 px Step header) |
| `ease-*` | Easing | Also `steps(n)`, n 1 to 32; cubic-bezier y from -1 to 2 | |
| `duration-enter`, `duration-exit` | Time | 0 to 600 ms | |
| `shadow-*` | Shadow list | Up to 6 layers; `inset` allowed; spread -32 to 32 px; blur up to 96 px | |
| `blur-*`, `saturate-glass` | Length, number | 0 to 40 px; 1 to 1.6 | |
| `nav-rail-width`, `nav-bar-height`, `dock-clearance`, `command-line-height` | Length | 72 to 128; 40 to 72; 64 to 112; 32 to 48 px | Shell only; the graph does not read them |
| `radius-*` per corner | Length | As the spec | For tags with uneven corners |
| `term-scheme` | `follow`, `dark` | | The terminal stays dark in both modes |

Inside the flow canvas the spacing unit, control sizes and type sizes stay the host's (D-098, spec §3.5).

### B.4 Assets added to the spec's list

- **`vectors.json`** (optional file of a pack): up to 64 drawings, each `{ viewBox, paths: [{ d, fill?, stroke?, width? }] }`, up to 32 paths, 8 KiB of path data each, colors by token name only. A drawing can be a frame source, a tile, slot art, a mark or the brand mark. This is how ink's hand-drawn frames, tiles, logo and skyline travel.
- **Sprites:** a still PNG or WebP sheet with `{ frames 2 to 32, axis, fps 1 to 24 }`. The host steps through it, pauses it off screen and when the window is hidden, and shows frame 1 under reduced effects.
- **Picture options:** one file per mode; `rendering: auto, pixelated` (pixelated pictures scale by whole numbers only).
- **Art slots:** `backdrop.app`, `backdrop.canvas`, `backdrop.nav`, `brand.mark`, `empty.default` (spec) plus `hero.home`, `page.banner`, `question.art`, `nav.footer`, `empty.sessions`. An empty slot shows what the base look shows.
- **Backdrop options:** `fit`, `dim` 0 to 0.6, `drift: none, slow` (two packaged stills moved by `transform` only, one loop of 40 to 120 s).
- **Icons:** `icons.json` as in the spec, with two contexts, `default` and `nav`, so one pack can carry a lighter weight for navigation. A name the pack lacks keeps the built-in icon.
- **Fonts:** up to 8 files (galley has 5). Variable fonts declare their axes in the manifest.

### B.5 Graph and terminal (runtime values, read through `useThemeRuntime()`)

| Value | Options | Used by |
|---|---|---|
| Edge path | `step` (corner radius 0 to 16), `smooth`, `bezier`, `straight`, `cable { sag 0 to 120 px, per_dx 0 to 0.4 }`, `sketch { base: step, bezier; wobble 0 to 3 px; pressure 0 to 1 }` seeded by the edge id | cable: faceplate. sketch: kiln, galley |
| Edge paint, per kind (handoff, talk, loop, conditional, data) and state (idle, ran, running, failed) | Width 1 to 8 px; dash; cap; `casing { width, color }`; `glow { radius, color }`; arrow `triangle, block, drawn, none`; `crisp` | All |
| Edge label | Part `edge-label`; may use `font-note` | ink, ink_2, galley, faceplate (tape) |
| Port | `dot`, `square`, `ring`, `socket`, always inside the 14 px target | faceplate, bitfire |
| Canvas background | `dots`, `grid`, `lines`, `cross`, `none`, a vector tile, or `transparent` (shows `backdrop.canvas`); gap 8 to 48 px | All |
| Mini map, selection, connection line | Colors by token | All |
| Terminal | 16 colors, foreground, background, cursor, selection; font, size, line height, cursor shape, blink; `term-scheme` | All |
| Charts | Series colors and the four fill patterns the charts already have | All |

Node sizes, Step frame padding, the grid snap and saved positions are untouched.

### B.6 Wording: the host owns every word (D-111)

A pack holds no text that the app displays, apart from its own name, author and description in the manifest. The designs that speak differently pick a **voice**; the words are ordinary English catalog keys in `packages/ui/src/i18n/en.ts`, written by `PACK-04`, exported to language packs like every other key, and falling back to English when a pack lacks them.

| Choice | Keys (plural forms as `.none`, `.one`, `.other`, the catalog's existing pattern) | Example |
|---|---|---|
| `voice.hero: count` | `home.hero.count.*` | "4 running" |
| `voice.hero: sentence` | `home.hero.running.*`, `home.hero.waiting.*`, `home.hero.failed.*`, `number.word.0` to `number.word.12` | "Four sessions are running. Nothing is waiting on you." |
| `voice.output: sentence` | `flow.output.sentence` | "gives idea, Text" |
| `annotations: on` | `note.home.live.*`, `note.quota.lowest`, `note.question.recommended`, `note.live.streaming`, `note.turns.started`, `note.turns.halfway`, `note.turns.nearlyDone`, `note.flow.loop.*`, `note.empty.*` | "4 live", "halfway", "recommended" |

An annotation is a host component at one of twelve fixed anchors. It shows host words in `font-note` with a drawn arrow, never covers a control, is hidden from the accessibility tree when it repeats visible text, and is left out when it would not fit. A theme turns the set on and may list which anchors it wants; it cannot add an anchor or a word.

Galley's own risk note ("headlines need real writing for none, one, many, waiting and failed, including translations") is met by the plural keys above; a language pack that has not translated them shows the English sentence.

---

## C. Libraries

**Decision (D-113): the core adopts no new run-time dependency for themes, and upgrades none.** The stack stays as AGENTS.md §2 lists it: React 19, `@xyflow/react` 12, `@xterm/xterm` 5.5, Zustand, Tailwind 4, `lucide-react`, and the in-house primitives of `@prometheon/ui`. A pack cannot bring a library, so anything a design needs is host code or it does not exist.

Why, in order of weight:

1. **Seven looks must run on one component set.** The designs name three different primitive libraries (Base UI, React Aria, shadcn on Base UI). Themes work only if every pack styles the same parts, so the component set is ours and the designs become data on top of it.
2. **HC6 and the WebView.** Each added library is parsed at start in every WebView, whether the active theme uses it or not. An animation library, a chart library and a drag library would be loaded for effects that CSS and about 600 lines of host code cover.
3. **Risk.** Replacing the overlay primitives means proving focus traps and keyboard behaviour again on every screen, while the same files are being tagged.
4. **Rule.** "No new third-party dependency without an orchestrator decision" (RULES). None is requested.

| Proposed by the designs | Licence | Wanted for | Decision | How the need is met |
|---|---|---|---|---|
| Base UI 1.10; React Aria Components 1.23; shadcn on Base UI | MIT; Apache 2.0 | Dialogs, menus, tabs, selects | No | `packages/ui/src/ShadcnOverlays.tsx` and `ShadcnInputs.tsx` stay; `PARTS-02` to `PARTS-04` put them on the contract |
| Motion 15 | MIT | Springs, the gauge needle, draw-in | No | CSS transitions and the fixed animation list; a cubic-bezier with overshoot for the needle |
| Paper Shaders 0.0.84 | Apache 2.0 | Live smoke (kiln), live fire (bitfire) | No | Still pictures with a CSS drift; a sprite sheet. Both designs call the still or the sprite their default. A WebGL context per window is a WebView cost AGENTS.md §4.4 already warns about |
| dnd-kit 0.5 | MIT | Board cards, palette drag | No | Native HTML5 drag stays (`BoardView`, `PlanView`, `FlowCanvas`, the palette). The "card in the hand" look is the state `dragging` plus a host drag-image helper |
| Recharts 3; visx 4; uPlot 1.6; Observable Plot 0.6 | MIT; MIT; MIT; ISC | Charts, gauges, rings | No | The SVG charts in `dashboard/DashboardChartsAndKpis.tsx` (they already have four fill patterns) and the new `Meter` primitive |
| Sonner | MIT | Toasts | No | `toast` and `Toaster` exist; `toast.corner` places them |
| cmdk 1.1 | MIT | The command line | No | The `Command*` primitives and `GlobalCommandPalette`; `command.model: line` is a second presentation of the same list |
| TanStack Table 9; React Resizable Panels 4 | MIT | The sessions table; split panes | No | A static table of six columns; the sidebar and drawer resize that exist |
| NumberFlow 0.6; Pretext 1.0 | MIT | Rolling digits; headline fitting | No | `tabular-nums`; `text-wrap: balance` and clamped display sizes |
| perfect-freehand 1.2 | MIT | Pencil strokes | No | Frames and marks are generated once, at compile time, in Rust (`ENGINE-04`), where a JavaScript library cannot run. Edges get a seeded wobble from about 120 lines of TypeScript (`GRAPH-08`) |
| Phosphor 2.1; pixelarticons 2.4; Lucide | MIT; MIT; ISC | Icon sets | As data only | Each pack carries its set as path data in `icons.json`, converted in the theme repo by `scripts/theme-tools/` (`KIT-05`). The app keeps `lucide-react` as the built-in set |
| `geist`, Fontsource packages | OFL | Fonts | As files only | woff2 files in the pack, each with its licence text |
| `@xyflow/react` 13; `@xterm/xterm` 6; Tailwind 4.3 | MIT | Named as current versions | No upgrade in this epic | Nothing in §A needs them: custom edge paths, bottom handles and the terminal theme exist in the versions installed |

**What the designs assume that the app does not have** (each is now a row of §B, or a recorded "no"):

1. A navigation other than a sidebar; project, flows and library pickers outside it (§B.1).
2. Home that shows each running session once under a state line (`home.layout: hero`).
3. Gauges, rings, numerals and per-turn segments (`Meter`).
4. A sessions table, a command line, shortcut hints and number-key answers (bitfire).
5. A palette below or over the canvas (`palette.model`).
6. Ports at the foot of a node and cables between them (faceplate).
7. Sentences and handwritten notes as live text (§B.6).
8. Variable-font axes, display sizes up to 190 px, weight 900 (§B.3).
9. Reduced-transparency handling (`data-effects`).
10. **Not adopted:** removing the Step timeline, the mini map and the zoom buttons (AGENTS.md §6.2 requires them); live shaders; resizable split panes; rolling digits; a different node size per theme (D-098).
11. **Missing from the proposal folders:** font licence texts, and the 75 icon names that ink does not draw. Each theme task adds them (precondition P3).

Tools that run only in a theme repo or in `scripts/` (never in the app) need no decision: the icon and vector converters of `KIT-05` are plain Node scripts with no dependency.

---

## D. ink and ink_2

They are two themes and two packs (user, 2026-12-27). `THEME-02` builds `themes/ink/`, `THEME-07` builds `themes/ink_2/`; neither depends on the other's repo.

One build note for `THEME-07`. In `theme-proposals/ink_2/` the pictures and the live pages do not show the same thing: the pictures are 1440x960 or 1440x810, carry tags and margin notes ("4 live", "halfway", "recommended", "streaming") and a filled highlight on the current place that the `html/` pages do not contain, one heading in them is misspelt, and the docs name a `css/tokens.css` that is not in the folder. The task therefore takes its rules from `ink_2/DESIGN.md`, its measurements from `ink_2/css/` and `ink_2/html/`, and its composition from the pictures, with the margin notes drawn by the host's annotations (§B.6). See §G, Q3.

---

## E. Which themes ship with the app

**Bundled: `kiln` (the default), `ink`, `bitfire`. Downloadable: `bored`, `galley`, `faceplate`, `ink_2`.**

| Pack | Why bundled or not |
|---|---|
| **kiln** | The user's tentative default. The most finished first impression of the six. It is also the most expensive to draw, which is why the other two are cheap |
| **ink** | The design the proposals call approved. Flat: no blur, no shadow, no picture backdrop, 228 KB of assets. Keeps the sidebar, so a user who wants today's layout has it in one click |
| **bitfire** | The third navigation (top bar and command line) and the banner node card, so the three bundled packs between them show the dock, the sidebar and the top bar. Flat and cheap. Its keyboard-first chrome suits people who live in a terminal |
| bored | Today's look, kept and installable, but it adds no new navigation and the user asked for it to be an ordinary pack |
| galley | Its headlines need writing in every language the user installs; better as a pack a user chooses than as a default-set member |
| faceplate | The largest amount of custom drawing (cables, gauges, lamps); last to be finished |
| ink_2 | Close to ink in mechanism; two of three bundled packs should not share a look |

The three bundled packs add about 1.4 MB of assets to the installer (kiln 840 KB, ink 228 KB, bitfire 308 KB) plus their icon data.

**How "bundled" works (D-108, `PACK-02` and `PACK-05`).**

- `definitions/bundled-themes.json` holds `{ "bundled": ["kiln","ink","bitfire"], "default": "kiln" }`. Changing the default is a one-line edit.
- A release step packs each named theme with `flow-daemon theme pack` and puts the pack files into the app's resources. The script takes the pack files as arguments; nothing in the core names `../themes` except `scripts/dev/sync-extensions.mjs`.
- At start the daemon installs each bundled pack that is not installed, through the same checks as any pack. There is no shortcut for first-party packs (D-093). A bundled pack is recorded with `origin: bundled`; the user can remove it, and removing it is remembered.
- While `appearance.theme_pack` has never been set, the app uses the default if that pack is installed and usable, else `base`.
- In the dev build `scripts/dev/sync-extensions.mjs` installs the sibling theme folders, and the same rule picks kiln.

**The base look** (`definitions/themes/base/`, D-101 as changed). Achromatic OKLCH ramp, system font stacks, radius 6 px, 1 px borders, no pictures, no decorations, no effects, sidebar, standard card, built-in icons. Text pairs aim at 7:1, so it also serves as the high-contrast look the user asked for. Until `BASE-02` the folder holds today's values so that `TOKENS-01` and `TOKENS-03` can prove they change nothing; `THEME-04` copies those values into `themes/bored/` before `BASE-02` replaces them.

**Kiln as the default: what it costs and how it degrades.**

| Level | When | What is drawn |
|---|---|---|
| `full` | The default on macOS and Windows; kept only while the probe passes | Blur on at most six surfaces (dock, context bar, up to four panels), never nested; glow on the primary button, the running node and the edges; two smoke stills drifting slowly by `transform` only |
| `reduced` | The setting; the system's reduced-motion or reduced-transparency request; a failed probe; the first launch on Linux until the probe passes; safe mode | Solid panels from kiln's own `solid` token, no blur, no glow, no drift, no spinning ring; one still picture per mode |
| No picture | The asset fails to load | The flat surface color; nothing else changes |

- The probe runs once after first paint on `auto`: if the median of twenty frames with the blur on is over 24 ms, the level becomes `reduced` and is remembered for the next start (`localStorage`, beside the theme key), so the next first paint is already cheap.
- The live shader smoke is not built. Kiln's own notes say to keep the still as the default.
- `THEME-01` has a measured acceptance: in `reduced` no computed style on the ten screens has a `backdrop-filter`; in `full`, panning the flow editor with thirty nodes stays above 50 frames per second on the capture machine, reported by the driver.

---

## F. The task list

**86 tasks, 18 waves, at most five tasks per wave, no file shared inside a wave.** 78 tasks are in the core, in 16 features; 8 are in theme repos. The spec's 57 rows are all here, three of them split in two, and 29 rows are new (§F.7).

### F.1 Rules that hold for every task

- **Brief and worktree:** as AGENTS.md §8. One task, one worktree, one fast gate (`scripts/orchestration/gate.sh <worktree> --fast --task <id>`, with `--rust` when the row says `rust` or the diff touches `crates/` or `bindings.ts`, as `APPEARANCE-03` does). No `pnpm` inside a worktree.
- **Files:** a task edits only the files its row names. Where a row names a function in a file over 800 lines, only that function is edited.
- **Size:** rows marked `[size-ok]` are expected to pass the gate's 650-line cap for a stated reason (a move, a codemod, generated or data files); no task is planned over about 1,500 changed lines.
- **Placeholders, so parallel tasks never meet in a barrel file.** `ENGINE-01` and `ENGINE-03` declare the Rust modules that later tasks fill (`theme_sketch`, `theme_raw_css`, `theme_effects`, `theme_frames`, `theme_contrast`), each as a one-line file with the signatures the compiler calls. `PARTS-01` creates the empty barrels `packages/ui/src/meters/index.ts` and `packages/ui/src/effects/index.ts` and exports them. `NAV-03` creates `AppRail.tsx` and `AppDock.tsx` as files that render the top bar until `NAV-05` and `NAV-04` fill them.
- **Strings:** only `PACK-04` edits `packages/ui/src/i18n/en.ts` (and `es.ts` while it is in the core). It writes every key of the spec and of §B.6. A later task that needs one more key asks the orchestrator, who adds it between waves.
- **Codemods:** `TOKENS-02` and `ICONS-01` are each the only task of their wave that touches `packages/ui`, `packages/nodes`, `packages/inspectors` or `packages/canvas`. The tasks listed beside them touch only `crates/`, `scripts/`, `definitions/` and `docs/`; the orchestrator may hold those back if it wants the codemod fully alone.
- **Icons:** from `ICONS-01` on, new code draws icons with `<Icon name>` only (lint rule T5).
- **Visual tasks** (marked `[visual]`) attach pictures taken with `capture.sh` (§F.6). A task that must change nothing attaches before and after pictures that match.
- **Load:** three waves have three Rust tasks (5, 6, 8). If the five-minute load passes 12, run the wave in two halves in the order listed; the order inside a wave is by priority.
- **Contract changes after wave 1** go through the orchestrator: a theme task that finds a gap reports it; the orchestrator edits `definitions/theme-contract.json`, regenerates, and dispatches a fix sized like any task.

### F.2 The waves

| Wave | Tasks | Reached |
|---|---|---|
| 1 | `CONTRACT-01` · `ENGINE-01` · `TOKENS-01` · `NAV-01` · `KIT-01` | Startable now |
| 2 | `CONTRACT-02` · `PARTS-01` · `PARTS-08` · `GRAPH-01` · `ALTS-01` | P0 landed |
| 3 | `ENGINE-02` · `PARTS-02` · `PARTS-03` · `PARTS-04` · `APPEARANCE-04` | |
| 4 | **`TOKENS-02`** (codemod) beside `ENGINE-03` · `ENGINE-04` · `BASE-01` · `KIT-05` | |
| 5 | `ENGINE-06` · `ENGINE-08` · `PACK-01` · `TOKENS-03` · `PACK-04` | |
| 6 | `ENGINE-05` · `ENGINE-07` · `PACK-02` · `PARTS-05` · `GRAPH-03` | Engine complete |
| 7 | `APPEARANCE-01` · `PARTS-06` · `PARTS-07` · `NAV-02` · `PACK-03` | Lint in the gate |
| 8 | **`ICONS-01`** (codemod) beside `PACK-05` · `RAW-01` · `KIT-04` | |
| 9 | `APPEARANCE-02` · `APPEARANCE-03` · `NAV-03` · `GRAPH-02` · `FX-01` | **M1**: a token theme installs, previews, applies and reverts |
| 10 | `THEME-00` (kiln starter) · `NAV-04` · `GRAPH-08` · `ALTS-03` · `SWEEP-03` | First real design on screen |
| 11 | `ALTS-02` · `ALTS-05` · `ALTS-07` · `FX-02` · `GRAPH-06` | |
| 12 | `GRAPH-04` · `GRAPH-07` · `SWEEP-04` · `SWEEP-05` · `SWEEP-07` | |
| 13 | `KIT-02` · `SWEEP-01` · `SWEEP-02` · `SWEEP-06` · `SWEEP-08` | Every screen tagged |
| 14 | **`THEME-01` kiln, the pilot** · `ALTS-04` · `ALTS-06` · `ALTS-08` · `NAV-05` | **M2**: the default theme is whole |
| 15 | `THEME-02` ink · `THEME-03` bitfire · `THEME-04` bored · `GRAPH-05` · `FX-03` | The bundled set is whole |
| 16 | `THEME-05` galley · `THEME-06` faceplate · `THEME-07` ink_2 · `BASE-02` · `RAW-02` | Seven themes; the core wears `base` |
| 17 | `RAW-03` · `KIT-03` · `PLUGVIEW-01` · `PLUGVIEW-02` | P2 needed for the two PLUGVIEW tasks |
| 18 | `RAW-04` · `PLUGVIEW-03` · `SWEEP-09` | Lint strict |
| Close | Orchestrator: reach, integrity and plugin-view checks with `base` and the seven theme folders; seven contact sheets | **M3** |

Why this order:

- **Wave 1 needs nothing that is not on `dev` today.** It does not need `task/LINEC-CONTRACTS`; landing that (P0) first is still better, because it also touches `crates/flow-engine/src/lib.rs`.
- **The engine is the long pole to M1** (waves 1 to 6), so one engine task is in every early wave and the UI work beside it is what does not need the compiler: the splits, the primitives, the type codemod.
- **Both codemods run when UI work is waiting anyway:** the type scale while the compiler is being written, the icons right after the lint exists and before most new components are written.
- **Kiln's needs come first** (dock, glass, hero, rings, floating palette, pencil edges, backdrops), then ink's and bitfire's, then the rest. Everything a pack needs is merged at least one wave before its task.
- **The sweep sits before the pilot.** A theme can only match its pictures on screens whose surfaces are tagged, so the eight area sweeps run in waves 10 to 13 and `THEME-01` starts in 14. `THEME-00` puts kiln's colors, type and glass on screen four waves earlier, to find contract gaps while they are cheap.
- **A theme task touches no core file**, so a free slot may start one early: its data can be complete (`theme check --strict` green) as soon as `PACK-02` has merged. Its pictures wait for its wave.

### F.3 Wave 1 briefs

Each can be handed to an agent as written, with the two files it should read.

#### `CONTRACT-01` Theme contract v1 and its generator (config, fable) `[size-ok]`

- **Read:** spec §3, §4.3, §5.1, §6.3; this file §B (it wins where they differ).
- **Owns:** `definitions/theme-contract.json` (new), `scripts/export-theme-contract.mjs` (new), `packages/contracts/src/themeContract.generated.ts` (new), `packages/contracts/src/themeContract.test.ts` (new), `packages/contracts/src/index.ts` (one export line).
- **Write** one JSON file, `version: 1`, with these sections:
  - `layers`: `pm-guard, theme, base, components, utilities, vendor, host, pm-pack, pm-raw`.
  - `tokens`: every token of spec §3.1 and §B.3, each with its CSS variable, type and bounds. The names of today's custom properties come from `packages/canvas/src/styles.css` (`:root` at line 11, `.dark` at 99, `@theme inline` at 187).
  - `parts`: the spec's parts plus those §B names (`context-bar`, `dock`, `rail`, `command-line`, `hero`, `hero-value`, `stat-value`, `session-tile`, `meter`, `meter-numeral`, `segments`, `status-glyph`, `question-title`, `answer-key`, `annotation`, `edge-label`, `kv-row`, `legend`), each with variants, sizes, tones, states (add `dragging`, `drop-target`, `current`, `ran`) and flags: `display`, `glass`, `glow`, `markable`, `label`, `in_canvas`, `protected`.
  - `slots`: §B.1, default first, with parameters and bounds.
  - `effects`: §B.2, with bounds and the flag each needs.
  - `icons`: the names in use, produced by `node scripts/export-theme-contract.mjs --scan-icons`, which reads the `lucide-react` imports of `packages/*/src` (the spec counted 136 names in 128 files; record what the scan finds), plus the contexts `default` and `nav`.
  - `assets`: slots and caps of §B.4. `graph` and `terminal`: §B.5. `voice` and `annotations`: §B.6, with the twelve anchors.
  - `contrast_pairs` (the 15 pairs of `packages/ui/src/themeTokens.test.ts` plus one per new text part), `protected` (file and level, spec §4.3), `guarded` (`slots: []`, `fonts: []`, `part_styles: false`, which is D-099 as decided; see §G, Q1), `reserved_ids`: `base, default, safe, system, light, dark`.
- **The generator** writes typed unions and const maps (part names, variants per part, slot values, icon names, token names) with explicit types (`isolatedDeclarations`), no `any`. `--check` exits 1 when the generated file is stale.
- **Done when:** the test proves every slot has a default, names are unique and kebab-case, every effect names an existing flag, every protected file exists; `--check` passes; the fast gate is green. No Rust, no UI file.

#### `ENGINE-01` Pure typed value parsers (engine) `rust` `[size-ok]`

- **Read:** spec §4.2, §6.3; this file §B.2 to §B.5 for the bounds.
- **Owns:** `crates/flow-engine/src/theme_values.rs` (new); `crates/flow-engine/src/lib.rs` (three `pub mod` lines); `crates/flow-engine/src/theme_sketch.rs` and `theme_raw_css.rs` (new, one doc line each: placeholders for `ENGINE-04` and `ENGINE-07`).
- **Write** parsers from `&str` or JSON to typed values, each with a writer back to CSS text. None may return or embed its input text.
  - Color: `oklch()`, hex, `rgb()`, with alpha; stored as OKLCH plus alpha. A token reference (`{color.primary}`) is its own variant.
  - Length (px, rem, %), time (ms), number, each with caller-given bounds.
  - Easing: `linear`, `cubic-bezier` (y from -1 to 2), `steps(n)` (1 to 32).
  - Shadow list: up to 6, `inset`, offsets, blur up to 96 px, spread -32 to 32 px.
  - Gradient: linear, radial, conic; up to 8 stops; colors or token references.
  - Font family (letters, digits, space, hyphen), weight 100 to 900, variation axes with the bounds of §B.3.
  - Path data: the SVG path grammar (M L H V C S Q T A Z, both cases), at most 8 KiB, coordinates inside a caller-given box.
  - Asset reference: an id, never a path or an address.
- **Done when:** for every type, writing a parsed value and parsing it again gives the same value; a table of hostile inputs (`url(`, `expression(`, `;`, `}`, `/*`, `\` escapes, `@import`, `var(`, a 1 MB string, NaN, an exponent) is refused with a typed error; the crate keeps `#![forbid(unsafe_code)]` and its clippy denials; `gate.sh --rust` is green. No wire type and no contract file is needed.

#### `TOKENS-01` Make every token a run-time variable (ui) `[visual]`

- **Read:** spec §3.1, §5.3; this file §B.3.
- **Owns:** `packages/canvas/src/styles.css`, `packages/ui/src/themeTokens.test.ts`.
- **Do:** move the radius, font, shadow and type-size tokens out of `@theme inline` (lines 187 to 249) so that `rounded-*`, `font-sans`, `font-mono`, `shadow-*` and the text steps compile to `var(...)`. Add, with values that change nothing: the steps `text-4xs`, `text-3xs`, `text-2xs`, `text-mid`; `radius-pill`; `control-height-*`; `font-heading`, `font-display`, `font-note` (all equal to today's sans stack); `text-display-1` to `-4`; the durations and easings; the `avatar-*` and `term-*` colors; the port shadow and the four mini map literals as tokens; the shell lengths of §B.3.
- **Done when:** the computed styles of every element with a test id on Home, Settings, the flow editor and a session are identical before and after in both modes (dump them with a throwaway driver under `capture.sh`, attach the two dumps); `themeTokens.test.ts` lists the new tokens; the fast gate is green.

#### `NAV-01` Split the sidebar into sections that do not know their layout (ui) `[size-ok]`

- **Read:** spec §3.4; this file §B.1 ("The four navigations").
- **Owns:** `packages/canvas/src/AppSidebar.tsx` and new files under `packages/canvas/src/shell/nav/`: `navPageMeta.tsx` (`getNavPageMeta`), `NavPrimaryItems.tsx`, `NavPluginPages.tsx`, `NavProjects.tsx` (with `ProjectRowDetail`, `PinToggle`), `NavFlows.tsx`, `NavFooterActions.tsx`, `NavBrand.tsx`, `useStopEverything.ts`, `usePluginPageDialog.ts`.
- **Do:** a move, not a rewrite. Today the file is 909 lines with one component, `AppSidebar` (line 306). Each section takes `orientation: 'vertical' | 'horizontal'` and `compact: boolean`, and holds no width, collapse or resize logic. Stop everything and the plugin page dialog keep their state in the two hooks, so any navigation can use them.
- **Done when:** the markup the sidebar renders is unchanged; all 29 `data-testid` values are unchanged; `AppSidebarProps`, `SIDEBAR_TOGGLE_ID` and `toggleSidebarFromKeyboard` keep their names and module; every existing test passes without an edit; `AppSidebar.tsx` is under 350 lines; the fast gate is green.

#### `KIT-01` The ten-screen capture driver and the comparison sheet (test) `[visual]`

- **Read:** `scripts/orchestration/capture.sh` (its header); `theme-proposals/kiln/docs/screens.md`; the untracked driver `.worktrees/_orchestration/captures/E00/drive.mjs` as a model for the DevTools client and the seeding (its `OUT` path predates the folder move).
- **Owns:** `scripts/orchestration/theme-screens.driver.mjs` (new), `scripts/theme-compare.mjs` (new), `tests/fixtures/theme-screens/` (new).
- **Do:**
  - The fixture seeds, through the public API and fake CLIs only, the content the proposal pictures show: projects "Site" and "Hop"; sessions "Sound effects", "Level two art" with a title long enough to wrap, "Hop physics", "Title screen art" (four running, at different turns); flows "Ask first", "Code it", "Paint and write", "Trading desk", "Deploy check"; one pending question with four answers; a board with cards in four columns; harness quotas at three levels with one under 15 percent. No personal data, no real CLI.
  - The driver visits ten screens in dark and in light at 1440x900: 01 Home, 02 Agents, 03 a harness screen, 04 the flow editor, 05 a live session (Turn), 06 the session Graph, 07 the pending question, 08 Board, 09 Summary, 10 Settings. It writes `<out>/<pack>/<nn>-<name>-<mode>.png` and a full-page twin, pins the page clock so relative times do not change, and waits for fonts and pictures.
  - Environment: `THEME_DIRS` (folders to install through the public routes) and `THEME_PACK` (the pack to apply). Until those routes exist it captures the built-in look and says so.
  - `scripts/theme-compare.mjs <captures> <proposal folder> <out.html>` writes one page with each proposal picture beside its capture at the same width, per screen and mode, with a coarse difference number as a hint for where to look. It never decides pass or fail.
- **Done when:** one run on `dev` writes 40 pictures of today's look and a sheet against `theme-proposals/kiln`; it uses only the ports `capture.sh` gives it; a second run gives the same pictures; the fast gate is green.

### F.4 The rows

Columns as in `IMPLEMENTATION_PLAN.md` §6, with the kind and the flags in one column. The model is `opus-xhigh` unless the row says `fable` (contract work). Flags: `rust` (gate with `--rust`), `[visual]` (pictures required, §F.6), `[size-ok]` (over the gate's line cap for the stated reason), `alone` (codemod). "Spec" names the row of `LINE-C-THEMES.md` §10.4 whose acceptance still applies in full; what follows it is added or changed.

#### FTR-CONTRACT Contract and wire types, `feature/EPC-025-CONTRACT`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **CONTRACT-01** | Theme contract v1 and its generator | config, fable, `[size-ok]` (one data file) | §F.3 | none | §F.3 |
| **CONTRACT-02** | Theme pack wire types; pack types shared with language packs | contract, fable, `rust` | `crates/flow-contracts/src/packs.rs` (new), `themes.rs` (new), `languages.rs`, `preferences.rs`, `diagnostics.rs`, `export.rs`, `lib.rs`, `packages/contracts/src/bindings.ts` | P0, CONTRACT-01 | Spec THEMECONTRACT-01. · The pack store shapes of LINEC-CONTRACTS (source enum, notice with hash, install record, compatibility, `replaces_version`, `unchanged`) move to `packs.rs` and are reused; the language JSON shapes do not change. · `AppearancePreferences` gains `theme_pack`, `effects` (`auto`, `full`, `reduced`) and `raw_theme_css`, all optional. · The authored theme has `slots`, `voice`, `annotations`, `vectors`, `sprites` and effect blocks as open maps that the engine checks against the contract. · The compiled theme carries its generated pictures (id, hash, media type). · An installed pack has `origin`: `user`, `bundled`, `dev`. · `DiagnosticsExtensions` gains `theme_packs`. · `types:verify` is green. |

#### FTR-ENGINE Checks and compiler, `feature/EPC-025-ENGINE` (all `rust`)

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **ENGINE-01** | Pure typed value parsers | engine, `[size-ok]` (tests) | §F.3 | none | §F.3 |
| **ENGINE-02** | Pack checks and the typed contract model | engine, `[size-ok]` (moved code) | `crates/flow-engine/src/pack_common.rs` (new, moved out of `language_pack.rs`), `language_pack.rs`, `theme_contract.rs` (new), `theme_pack.rs` (new), `lib.rs`, `tests/fixtures/themes/hostile/` (new) | CONTRACT-01, CONTRACT-02, ENGINE-01 | Spec THEMECONTRACT-03 without the parsers. · `theme_contract.rs` reads `theme-contract.json` into a typed model; the engine takes it as an argument and embeds nothing. · Every bound of §B.2 to §B.5 is checked, and every flag: glass only on `glass` parts, display sizes only on `display` parts, tape only on `label` parts, a mark only on `markable` parts. · Vectors, sprites, font count (8) and the reserved ids are checked. · Each pack in `hostile/` is refused with its expected code and JSON path. · The language checks pass unchanged through `pack_common`. |
| **ENGINE-03** | Compiler: tokens and part styles to a stylesheet and a runtime object | engine, `[size-ok]` (golden files) | `crates/flow-engine/src/theme_compile.rs` (new), `src/bin/compile_theme.rs` (new), `Cargo.toml`, `lib.rs`, `theme_effects.rs`, `theme_frames.rs`, `theme_contrast.rs` (new, signatures only), `tests/fixtures/themes/sentinel/`, `tests/fixtures/themes/extreme/`, `tests/fixtures/compiled-themes/` (new) | ENGINE-02 | Spec THEMECONTRACT-04. · Slots, voice, annotation anchors, graph, terminal and chart values go into the runtime object. · Display sizes are written only for `display` parts; under `font-*-min-px` the rule uses `font-sans`. · The compiler calls the three placeholder modules at fixed points; they return nothing yet. · The built-in scope also resets locked and guarded subtrees. · A guarded subtree gets the theme's colors and radius, plus only what the contract's `guarded` block allows. |
| **ENGINE-04** | Seeded stroke generator | engine | `crates/flow-engine/src/theme_sketch.rs` | ENGINE-01 | Pure functions from kind, box, seed, wobble, width and pressure to path data for: box, dashed box, underline, double underline, squiggle, ring, brush ring, arrow; and a pixel-stepped mode for bitfire's ring. · The same input gives the same text on every platform (integer generator, coordinates rounded to 0.01). · Every output passes `ENGINE-01`'s path parser and stays inside its box plus the stated overshoot. · Twelve golden cases. |
| **ENGINE-05** | Effects that are plain CSS | engine | `crates/flow-engine/src/theme_effects.rs` | ENGINE-03 | Pattern fills (eight kinds) as gradients. · Glass with the un-nesting rule, the fallback under `[data-effects="reduced"]`, under `prefers-reduced-transparency` and for `[data-glass="off"]`. · Glow as a box shadow, or as a host-written drop shadow on edges and glyphs. · Corner bevel, marker, lift, tilt, leader, `rendering: pixelated`. · The animation list with one reduced-motion block that stops all of it. · A part without the needed flag is reported and skipped. · Golden outputs; no author text in any of them. |
| **ENGINE-06** | Contrast and distinctness floors, effects included | engine | `crates/flow-engine/src/theme_contrast.rs`, `theme_pack.rs` | ENGINE-03 | Spec THEMECONTRACT-05. · Pairs are also derived from part styles: the effective text and fill of each part, variant and state. · Glass is checked on its fallback and on the worst case of the backdrop picture; a pattern on both of its colors; a marker on its color. · Text on `display` parts may pass at 3:1. · Today's values pass with the ratios of `themeTokens.test.ts`. |
| **ENGINE-07** | Pure checks for a pack's raw CSS | engine | `crates/flow-engine/src/theme_raw_css.rs`, `theme_pack.rs` (the call), `tests/fixtures/themes/raw-hostile/` (new) | ENGINE-01, ENGINE-06 (file order) | Spec THEMECONTRACT-06. |
| **ENGINE-08** | Frames, marks and decorations from path data | engine, `[size-ok]` (golden files) | `crates/flow-engine/src/theme_frames.rs` | ENGINE-03, ENGINE-04 | A `frame` from a vector or a sketch becomes generated SVG documents, one per tone and mode, and `border-image` rules. · A `mark` becomes an `::after` rule; seeds cycle by `:nth-child`; `draw-in` is a clip reveal that runs once and is off under reduced motion. · `corner-marks`, `tape`, `rule: double` and vector tiles. · A generated document holds only `path` elements with resolved colors: no text, link, script, style or external reference; a test parses each and asserts it. · Each is addressed by its hash. · Every pseudo-element has `pointer-events: none`, and no rule changes a box size. |

#### FTR-TOKENS and FTR-BASE Tokens and the built-in look, `feature/EPC-025-TOKENS`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **TOKENS-01** | Make every token a run-time variable | ui, `[visual]` | §F.3 | none | §F.3 |
| **TOKENS-02** | Replace pixel type sizes and literal radii with named steps | ui, `alone`, `[size-ok]` (codemod), `[visual]` | `scripts/codemods/type-scale.mjs` (new); every non-test file of `packages/{ui,nodes,inspectors,canvas}/src` that holds such a class | TOKENS-01 and every task of waves 1 to 3 merged | Spec TOKENS-02. · Before and after pictures of the ten screens match, but for the 34 half-pixel uses, which are listed. |
| **BASE-01** | Write the built-in pack with today's values | config | `definitions/themes/base/prometheon-theme.json` (new), `definitions/themes/base/theme.json` (new), `scripts/sync-builtin-theme.mjs` (new) | CONTRACT-01, TOKENS-01 | The pack (id `base`) holds every token of the contract in both modes with today's values, all slots at their defaults, no asset. · `node scripts/sync-builtin-theme.mjs --verify-css` compares each custom property of `:root` and `.dark` in `styles.css` (63 and 62) with the pack and exits 1 on a difference. · The file says in its description that these are today's values until `BASE-02`. |
| **TOKENS-03** | Generate the built-in values from the pack and put the stylesheet in layers | ui, `[size-ok]` (generated files), `[visual]` | `packages/canvas/src/styles.css`, `packages/canvas/src/theme.generated.css` (new), `packages/ui/src/theming/builtinRuntime.generated.ts` (new), `scripts/sync-builtin-theme.mjs`, `packages/ui/src/themeTokens.test.ts` | ENGINE-03, BASE-01, TOKENS-02 | Spec TOKENS-03, with the script named `sync-builtin-theme.mjs` and the pack in `definitions/themes/base/`. · Before and after pictures of the ten screens match in both modes. |
| **BASE-02** | Give the core its plain base look | ui, `[visual]` | `definitions/themes/base/theme.json`, the two generated files, `packages/ui/src/themeTokens.test.ts`, the tests that assert token values | THEME-04, PACK-05, KIT-04 | The values are the base look of §E; every text pair is at least 7:1 and every signal pair at least 3:1 in both modes. · The ten screens are captured under `base` in both modes and have no clipped or overlapping control. · With `themes/bored` applied, Home and Settings match the pictures taken before this task, which proves that bored is today's look. · The dev build and `capture.sh` start on the configured default pack. · The orchestrator moves `DESIGN.md` Part B into `themes/bored/DESIGN.md` in the same merge. |

#### FTR-PARTS Component contract in the primitives, `feature/EPC-025-PARTS`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **PARTS-01** | Add `part()`, `<Protected>` and `<Icon>` | ui | `packages/ui/src/theming/part.ts`, `Protected.tsx`, `Icon.tsx`, `index.ts`, `theming.test.tsx` (all new), `packages/ui/src/meters/index.ts`, `packages/ui/src/effects/index.ts` (new, empty), `packages/ui/src/index.ts`, `packages/ui/package.json` | CONTRACT-01 | Spec PARTS-01. · The two empty barrels are exported from `index.ts`. |
| **PARTS-08** | Split `ShadcnOverlays.tsx` into one file per primitive | ui, `[size-ok]` (a move) | `packages/ui/src/ShadcnOverlays.tsx`, `packages/ui/src/overlays/{Tabs,Dialog,AlertDialog,Popover,DropdownMenu,Command,Tooltip,Toast}.tsx` (new) | none | The file is 1,292 lines today. · Every export keeps its name and is still exported from `ShadcnOverlays.tsx`, so no importing file changes. · No new file is over 400 lines. · Every test passes without an edit. |
| **PARTS-02** | Give the control primitives their parts | ui | Spec PARTS-02 | PARTS-01, TOKENS-01 | Spec PARTS-02. |
| **PARTS-03** | Give the layout and data primitives their parts | ui | Spec PARTS-03 | PARTS-01, TOKENS-01 | Spec PARTS-03. · `PageLayout` titles are the part `page-title`. |
| **PARTS-04** | Give the overlay primitives their parts and guard the decision surfaces | ui | `packages/ui/src/overlays/*.tsx`, `DrawerShell.tsx`, `FolderPickerModal.tsx`, `ErrorBanner.tsx`, `ErrorBoundary.tsx`, `FieldErrorText.tsx`, `partsOverlays.test.tsx` (new) | PARTS-01, PARTS-08 | Spec PARTS-04. |
| **PARTS-05** | Add the theme runtime store | ui | `packages/ui/src/theming/runtime.ts`, `runtime.test.tsx` (new), `theming/index.ts`, `packages/ui/src/theme.tsx` | PARTS-01, TOKENS-03, CONTRACT-02 | Spec PARTS-05. · `useThemeSlot()` is typed by the contract and answers the default for a value the pack does not set. · `useThemeVoice()` and `useEffectsLevel()` exist. · The store hands out the addresses of the pack's pictures, generated ones included, so `ui` never builds a daemon address itself (HC6). |
| **PARTS-06** | Build the specimen | ui, `[visual]` | `packages/canvas/src/settings/ThemeSpecimen.tsx`, `settings/specimen/*.tsx`, `settings/themeSpecimen.test.tsx` (all new) | PARTS-02 to 05 | Spec PARTS-06. · Entries are one file per part group, collected with `import.meta.glob`, so later tasks add a file and never edit a shared one. · The test requires an entry for every part of the primitives; `SWEEP-09` makes it require one for every part. |
| **PARTS-07** | Add the theme lint with a falling baseline | test | Spec PARTS-07 | TOKENS-02, PARTS-02 to 04, APPEARANCE-04 | Spec PARTS-07. |

#### FTR-PACK Store, routes, command and bundling, `feature/EPC-025-PACK`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **PACK-01** | Store and serve theme packs | daemon, `rust` | Spec THEMEPACK-01 | ENGINE-03 | Spec THEMEPACK-01. · It calls the engine's check and compile functions, so the effects and floors of `ENGINE-05`, `-06` and `-08` take effect when those merge. · Generated pictures are stored with the compiled theme and served by hash as `image/svg+xml` with `nosniff` and a `sandbox` policy. · The contract is embedded as the definitions are, with `FLOW_DEFINITIONS_DIR` honoured. |
| **PACK-02** | Add `theme check`, `pack` and `reset`, the diagnostics list, the settings and the default | daemon, `rust` | Spec THEMEPACK-02, plus `definitions/bundled-themes.json` (new) | PACK-01 | Spec THEMEPACK-02. · `appearance.effects` is saved. · `bundled-themes.json` is `{ "bundled": ["kiln","ink","bitfire"], "default": "kiln" }`. · While `appearance.theme_pack` was never set, the values in force name the default pack if it is installed and usable, else `base`; the answer says which layer decided. · A GET changes nothing. |
| **PACK-03** | Keep the app page to its own origin | daemon, `rust` | Spec THEMEPACK-03 | PACK-01 | Spec THEMEPACK-03. |
| **PACK-04** | Add the themes client, the store and every string | ui | `packages/domain/src/themesApiClient.ts`, `themePackStore.ts`, `themesApiClient.test.ts` (new), `packages/domain/src/index.ts`, `packages/ui/src/i18n/en.ts`, `packages/ui/src/i18n/es.ts` | CONTRACT-02 | Spec THEMEPACK-04. · Also every key of §B.6 with its plural forms, the number words 0 to 12, the labels of the context bar, the dock, the command line and the Effects setting. · `catalogParity.test.ts` stays green. |
| **PACK-05** | Install the bundled packs at first start | daemon, `rust` | `crates/flow-daemon/src/bundled_themes.rs` (new), `crates/flow-daemon/src/lib.rs`, `crates/flow-tauri/tauri.conf.json`, `scripts/release/bundle-themes.mjs` (new), `crates/flow-daemon/tests/bundled_themes_integration.rs` (new) | PACK-02, PACK-03 (file order) | At start, each pack named in `bundled-themes.json` that is found in the bundled folder and is not installed is installed through the normal checks, with `origin: bundled`. · A pack the user removed is not installed again. · A refused bundled pack is listed in diagnostics with its reason and the app starts on `base`. · Nothing is installed on a GET. · The release script takes pack files as arguments, checks each id against the list and copies them into the app's resources. · No file under `crates/` or `scripts/release/` names `../themes`. |

#### FTR-APPEARANCE Apply, first paint and the way back, `feature/EPC-025-APPEARANCE`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **APPEARANCE-04** | Wrap the trust and decision surfaces | ui | Spec APPEARANCE-04 | PARTS-01 | Spec APPEARANCE-04. |
| **APPEARANCE-01** | Apply the saved pack and the effects level before first paint | ui | Spec APPEARANCE-01 | PARTS-05, PACK-04, PACK-02 | Spec APPEARANCE-01. · `data-effects` is on the root before first paint, from the setting, the system's two requests and the remembered probe result; `?theme=safe` forces `reduced`. · On a fresh install the first paint already wears the default pack once its copy exists, and `base` before that, with no flash between the two on later starts. |
| **APPEARANCE-02** | Install, preview, apply and remove themes in Settings | ui, `[visual]` | Spec APPEARANCE-02 | APPEARANCE-01, PARTS-06, PACK-01 | Spec APPEARANCE-02. · Bundled packs are marked "Included"; the configured default is marked. · An **Effects** row offers Auto, Full and Reduced and says what Reduced turns off. |
| **APPEARANCE-03** | Add the safe theme | ui | Spec APPEARANCE-03 | APPEARANCE-01 | Spec APPEARANCE-03; "the built-in theme" is `base`. |

#### FTR-RAW Raw CSS behind the developer switch, `feature/EPC-025-RAW`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **RAW-01** | Serve a pack's raw CSS and record the two keys | daemon, `rust` | Spec RAW-01 | ENGINE-07, PACK-02 | Spec RAW-01. |
| **RAW-02** | Load raw CSS last, and never beside a trust surface | ui | `packages/ui/src/theming/runtime.ts`, `theming/Protected.tsx`, `packages/ui/src/overlays/AlertDialog.tsx`, `theming/rawCss.test.tsx` (new) | PARTS-05, PARTS-04 | Spec RAW-02. |
| **RAW-03** | The developer switch, the raw CSS notice and the trial | ui | Spec RAW-03 | RAW-01, RAW-02, APPEARANCE-02, APPEARANCE-03, SWEEP-08 (file order) | Spec RAW-03. |
| **RAW-04** | Prove the raw CSS walls in a real browser | test | Spec RAW-04 | RAW-03, PACK-03 | Spec RAW-04. |

#### FTR-NAV Shell and the four navigations, `feature/EPC-025-NAV`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **NAV-01** | Split the sidebar into sections that do not know their layout | ui, `[size-ok]` (a move) | §F.3 | none | §F.3 |
| **NAV-02** | Build the shell on named regions and slots | ui, `[visual]` | `packages/canvas/src/shell/ShellLayout.tsx` (new), `packages/canvas/src/FlowWorkbench.tsx` (function `FlowWorkbench`: only the shell markup it returns, from the `h-screen` box at line 1404 to `<Toaster />`), `AppSidebar.tsx`, `LazyInspectorHost.tsx`, `flows/DedicatedFlowGraphView.tsx` (function `DedicatedFlowGraphView`: only the placement of the timeline and the palette, lines 879 to 907), `flows/FlowGraphPaletteSidebar.tsx`, `packages/ui/src/DrawerShell.tsx`, `packages/ui/src/overlays/Toast.tsx`, `overlays/Dialog.tsx`, `packages/canvas/src/shellLayout.test.tsx` (new) | PARTS-04, PARTS-05, NAV-01 | Spec SKIN-01. · `ShellLayout` has the regions `top`, `nav`, `main`, `inspector`, `footer` and `float-bottom`, so later navigations only fill a region. · With the defaults, before and after pictures of the ten screens match. |
| **NAV-03** | Add the top bar, the context bar and the navigation switch | ui, `[visual]` | `packages/canvas/src/shell/nav/AppTopbar.tsx`, `AppContextBar.tsx`, `AppNav.tsx`, `AppRail.tsx`, `AppDock.tsx` (all new; the last two render the top bar for now), `shell/ShellLayout.tsx`, `FlowWorkbench.tsx` (the `<AppSidebar` call at line 1408 only), `shell/appTopbar.test.tsx` (new) | NAV-02 | Spec ALTS-02. · `AppContextBar` holds the screen title, project, saved flows, agent library, plan meter and Stop everything, each opening the section `NAV-01` made, and is what `rail` and `dock` show on top. · `AppNav` picks by `useThemeSlot('nav.model')`; `ShellLayout` places all four models, including the dock's clearance. · With `sidebar` nothing changes. |
| **NAV-04** | Add the dock | ui, `[visual]` | `packages/canvas/src/shell/nav/AppDock.tsx`, `shell/appDock.test.tsx` (new), `settings/specimen/dock.tsx` (new) | NAV-03 | A floating bar at the bottom centre holds every page of `APP_PAGES`, with plugin pages under "More", labels by `dock.labels`. · Same test ids as the sidebar's places. · Arrow keys move between places; the sidebar shortcut moves focus to it. · The main area and every scrolling page keep `dock-clearance`, so the last row of any screen can be scrolled clear of the dock. · Drawers and dialogs lie over it; toasts at `bottom-center` stack above it. · Under 1100 px of width it is a full-width bar. · The integrity check passes at 1440x900 and at 1024 wide. |
| **NAV-05** | Add the rail | ui, `[visual]` | `packages/canvas/src/shell/nav/AppRail.tsx`, `shell/appRail.test.tsx` (new), `settings/specimen/rail.tsx` (new) | NAV-03 | A fixed column of keys, icon over label, at `nav-rail-width`, on the side `nav.side` names. · Places that do not fit the height move into "More". · Stop everything sits at its foot and follows `stop.model`. · Same test ids, same keyboard behaviour as the top bar. |

#### FTR-GRAPH Graph and terminal, `feature/EPC-025-GRAPH`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **GRAPH-01** | Move edge, background and toolbar paint into one module | ui, `[visual]` | `packages/canvas/src/flows/graphSkin.ts`, `flows/graphSkin.test.ts` (new); `FlowCanvas.tsx` (functions `toReactFlowEdge` and `buildMacroSpineEdges`, and the other literal stroke, dash and marker values: 15, 7 and 12 of them); `session/SessionGraphView.tsx` (10, 7, 4); `workspace/BaseFlowCanvas.tsx` (3, 1, 3); `flows/MiniFlowGraphPreview.tsx` (8, 2); `flows/FlowEdgeRenderers.tsx` (2, 6) | none | `useGraphSkin()` answers today's numbers for every edge kind and state (width, dash, marker, corner radius, colors by token), the background and the toolbar position. · None of the five files keeps such a literal. · The edge objects built for the shipped flows are the same before and after (a test over `tests/fixtures/compiled-flows/`). · Before and after pictures of the flow editor and the session graph match. · No layout code is touched. |
| **GRAPH-02** | Draw edges, background and toolbar from the theme runtime | ui, `[visual]` | `packages/canvas/src/flows/graphSkin.ts`, `flows/FlowEdgeRenderers.tsx`, `workspace/BaseFlowCanvas.tsx`, `packages/canvas/src/graphSkin.test.tsx` (new) | GRAPH-01, PARTS-05 | Spec SKIN-02, through `useGraphSkin()`, so `FlowCanvas.tsx` is not edited. · Paint is per kind and state, with the state `ran`. · The background kinds of §B.5, `transparent` included. · Under `base` the pictures of `GRAPH-01` still match. |
| **GRAPH-03** | Make node cards, frames and ports parts | ui | Spec SKIN-03 | TOKENS-03, PARTS-01 | Spec SKIN-03. |
| **GRAPH-08** | Add cables, pencil strokes, glow and arrowheads | ui, `[visual]` | `packages/canvas/src/flows/edgePaths.ts`, `flows/edgePaths.test.ts`, `flows/EdgeDefs.tsx` (all new), `flows/FlowEdgeRenderers.tsx`, `flows/graphSkin.ts` | GRAPH-02 | `cablePath` sags by `sag + per_dx * dx` between any two handle positions. · `sketchPath` wobbles a step or bezier line by at most the bound, seeded by the edge id: the same edge draws the same line on every render and while panning, and is recomputed only when an end moves. · Casing, a glow underlay (off under reduced effects), block and drawn arrowheads, `crisp`. · The path xyflow uses for hit testing stays the plain one, so selecting and reconnecting behave as today. · Panning 200 edges costs no more frame time than under `base` by more than 10 percent (the driver reports it). |
| **GRAPH-06** | Route the loop under its nodes | ui, `[visual]` | `packages/canvas/src/flows/loopRoute.ts`, `flows/loopRoute.test.ts`, `flows/LoopBackEdge.tsx` (all new), `flows/FlowEdgeRenderers.tsx` | GRAPH-08 | With `graph.loop.route: under` a loop-back edge runs below the lowest node of its loop, by a pure function over the node boxes; it crosses no node of that loop in any shipped flow. · Its label is the part `edge-label`, on the long stretch. · `direct` is today's route. · Rounds still read as today inside the Step. |
| **GRAPH-07** | Theme the terminal and the code wells | ui | Spec SKIN-04 | PARTS-05 | Spec SKIN-04. · `term-scheme: dark` keeps the terminal dark in light mode. |
| **GRAPH-04** | Add the banner node card | ui, `[size-ok]`, `[visual]` | Spec ALTS-03 | GRAPH-03, PARTS-05 | Spec ALTS-03. |
| **GRAPH-05** | Add ports at the foot and the port shapes | ui, `[visual]` | `packages/nodes/src/NodeCardShell.tsx`, `packages/nodes/src/nodeCard/ports.tsx`, `nodeCard/ports.test.tsx` (new), `packages/canvas/src/flows/edgePaths.ts` | GRAPH-04, GRAPH-08, SWEEP-01 | With `node.ports: foot`, inputs sit along the bottom left and outputs along the bottom right, in both card designs. · Every handle keeps its 14 px target and the `data-port-compatible` feedback. · Edges leave and arrive downwards. · Node sizes and saved positions do not change. · A driver test connects, reconnects and deletes an edge by pointer in both port models. · The shapes `dot`, `square`, `ring`, `socket`. |

#### FTR-FX Host effects in the page, `feature/EPC-025-FX`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **FX-01** | Backdrop, sprite, slot art and the effects level | ui, `[visual]` | `packages/ui/src/effects/Backdrop.tsx`, `Sprite.tsx`, `SlotArt.tsx`, `GlassBudget.tsx`, `effectsLevel.ts`, `effects.test.tsx` (all new), `effects/index.ts` | PARTS-05 | `Backdrop` draws a slot's picture for the mode with its fit and dim; at `full` with `drift: slow` it moves two layers by `transform` only. · `Sprite` steps a sheet with `steps()`, stops off screen and when the window is hidden, shows frame 1 at `reduced`, and scales pixelated art by whole numbers. · `SlotArt` shows a picture, a vector or a sprite, or nothing. · `GlassBudget` marks panels past `glass.max` with `data-glass="off"`. · On `auto` the probe measures twenty frames once, sets the level and remembers it. · `useDragLook()` gives a native drag source the state `dragging` and a drag image cloned from it in the theme's `dragging` style; under `base` the drag image is the browser's own. · Nothing here imports `@prometheon/domain`. |
| **FX-02** | Fill the asset slots | ui, `[visual]` | `packages/canvas/src/shell/ShellLayout.tsx`, `shell/nav/NavBrand.tsx`, `packages/ui/src/ShadcnLayout.tsx` (function `Empty`), `packages/domain/src/desktopNotifications.ts`, `packages/canvas/src/main.tsx`, `packages/canvas/src/assetSlots.test.tsx` (new) | NAV-03, FX-01, ICONS-01 | Spec SKIN-06. · Also `page.banner`, `nav.footer` and `empty.sessions`. · With no theme asset every slot shows what it shows today. |
| **FX-03** | Add the host's margin notes | ui, `[visual]` | `packages/ui/src/effects/Annotation.tsx` (new), `effects/index.ts`, `packages/canvas/src/home/HomeHero.tsx`, `home/RunningNowSection.tsx`, `session/QuestionSpotlight.tsx`, `session/AnswerGatePanel.tsx`, `session/TurnView.tsx` (the turn header only), `packages/ui/src/ShadcnLayout.tsx` (function `Empty`), `packages/canvas/src/annotations.test.tsx` (new) | PARTS-05, PACK-04, ALTS-02, ALTS-05, ALTS-08 (file order) | With `annotations: on`, each of the twelve anchors shows its catalog words in `font-note` with a drawn arrow, at most `max_per_view` on a screen. · A note never overlaps a control (integrity check), is left out when it does not fit, and is hidden from assistive technology when it repeats visible text. · With `off` the page is unchanged. · Under `es` the notes are translated or fall back to English. |

#### FTR-ICONS Icons, `feature/EPC-025-ICONS`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **ICONS-01** | Draw every icon through `<Icon>` | ui, `alone`, `[size-ok]` (codemod), `[visual]` | `scripts/codemods/icons.mjs` (new), `packages/ui/src/theming/Icon.tsx`, `definitions/theme-contract.json`, `packages/contracts/src/themeContract.generated.ts`, every file that imports `lucide-react` | PARTS-05, PARTS-07, NAV-02; no other task open on the four UI packages | Spec SKIN-05. · `<Icon>` takes its set from the nearest context, `default` or `nav`. · Before and after pictures of the ten screens match. |

#### FTR-ALTS Screen alternatives, `feature/EPC-025-ALTS`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **ALTS-01** | Split `HomeOverviewPage.tsx` into its sections | ui, `[size-ok]` (a move) | `packages/canvas/src/home/HomeOverviewPage.tsx`; new files in `home/` for the data hook (`useHomeOverview.ts`), `HomeStrip.tsx`, the Continue, last-30-days and Projects sections, and `homeFormat.ts` | none | The file is 1,440 lines with one 1,160-line component, `HomeOverviewPage` (line 280). · After the move it is under 400 lines and only composes sections. · Markup, test ids and exports are unchanged; every test passes without an edit. |
| **ALTS-03** | Add the `Meter` and `Segments` primitives and use them | ui, `[visual]` | `packages/ui/src/meters/Meter.tsx`, `Segments.tsx`, `meters.test.tsx` (new), `meters/index.ts`, `packages/canvas/src/home/RunningNowSection.tsx` (the meter at line 120), `plans/PlansPage.tsx` (line 49), `harness/DefaultHarnessScreen.tsx` (line 68), `packages/nodes/src/LoopPackageContainer.tsx` (the rounds meter), `packages/canvas/src/settings/specimen/meters.tsx` (new) | PARTS-05, GRAPH-03 (file order) | `Meter` draws `bar`, `gauge`, `ring` and `numeral` from one value, label and low zone, with `role="meter"` and the value as text. · The low zone is told by shape as well as color. · `Segments` shows up to 24 cells and falls back to the bar. · Fills take a `pattern`. · Numbers are tabular. · With the defaults the four places look as today. |
| **ALTS-02** | Add the Home hero and the three session presentations | ui, `[visual]` | `packages/canvas/src/home/HomeOverviewPage.tsx`, `home/HomeHero.tsx`, `home/SessionTiles.tsx`, `home/SessionsTable.tsx`, `home/heroWords.ts`, `home/homeHero.test.tsx` (all new), `home/RunningNowSection.tsx` | ALTS-01, ALTS-03, FX-01, PACK-04 | With `home.layout: hero`, Home opens with one state line, a count or a sentence by `voice.hero`, with optional `hero.home` art, and shows each running session once. · "Needs you", "Continue", "The last 30 days" and "Projects" all remain (AGENTS.md §6.2). · `heroWords.ts` is pure: it picks the plural key and the number word for none, one and many running, waiting and failed. · `rows`, `table` and `tiles` carry the same session test ids and open the same session. · With `sections` Home is unchanged. |
| **ALTS-05** | Add the spotlight question | ui, `[visual]` | `packages/canvas/src/session/AnswerGatePanel.tsx`, `session/QuestionSpotlight.tsx`, `session/questionSpotlight.test.tsx` (new) | APPEARANCE-04, PARTS-05, FX-01, SWEEP-03 (file order) | With `question.layout: spotlight` the pending question is one panel: the question as `question-title`, each answer as an `answer-key` in two columns, the free-text answer and the other actions as today. · Same handlers, same test ids, same guarded wrapper. · The slot is honoured only when the contract's `guarded.slots` lists it (§G, Q1); the list ships empty. · With `form` nothing changes. |
| **ALTS-07** | Add the palette models, the toolbar position and the centred toasts | ui, `[visual]` | `packages/canvas/src/flows/FlowPaletteHost.tsx` (new), `flows/FlowGraphPaletteSidebar.tsx`, `flows/DedicatedFlowGraphView.tsx` (function `DedicatedFlowGraphView`: the palette placement near line 907 only), `workspace/BaseFlowCanvas.tsx` (the toolbar placement), `packages/ui/src/overlays/Toast.tsx`, `packages/canvas/src/flowPalette.test.tsx` (new) | NAV-02, GRAPH-02 | `drawer`: nodes and agents in a strip below the canvas that can be closed. · `floating`: two panels over the canvas that never cover the Step timeline. · Dragging from either onto the canvas works (a driver test). · "Fit view" keeps every node clear of the floating panels. · `hud.position` and `hud.align`. · `toast.corner: bottom-center`. · With the defaults nothing changes. |
| **ALTS-04** | Add the status glyph families | ui, `[visual]` | `packages/ui/src/StatusBadge.tsx`, `packages/ui/src/statusGlyphs.tsx`, `statusGlyphs.test.tsx` (new), `packages/canvas/src/settings/specimen/status.tsx` (new) | PARTS-03, PARTS-05 | Four families, each with five shapes that differ without color. · `dot` is today's 8 px dot and pulses only while Running. · The lamp's glow is off under reduced effects. · `status.label: always` shows the word wherever the badge has one to show. · `StatusShape`, `StatusIndicator` and the three badges keep their props. |
| **ALTS-06** | Add the command line, the shortcut hints and number-key rows | ui, `[visual]` | `packages/canvas/src/search/CommandLine.tsx` (new), `search/GlobalCommandPalette.tsx`, `packages/ui/src/Button.tsx` (a `shortcut` prop), `packages/ui/src/theming/useListHotkeys.ts` (new), `theming/index.ts`, `packages/canvas/src/shell/ShellLayout.tsx` (the `footer` region), `session/AnswerGatePanel.tsx`, `session/QuestionSpotlight.tsx`, `packages/domain/src/keyboardShortcuts.ts`, `packages/canvas/src/commandLine.test.tsx` (new) | PARTS-02, PARTS-05, NAV-03, ALTS-05, APPEARANCE-03 (file order) | With `command.model: line` the commands of the palette run from a line fixed at the foot, opened by the same shortcut and by `/`; the palette is not shown. · `kbd.hints: actions` shows the shortcut on buttons that have one. · `list.hotkeys: numbered` numbers up to nine rows and lets the digit keys pick, never while an editable element has the focus. · With the defaults nothing changes. |
| **ALTS-08** | Add the legend header, monogram avatars, the wordmark and the round stop | ui, `[visual]` | `packages/ui/src/Panel.tsx`, `packages/ui/src/ShadcnLayout.tsx` (function `Card` and its header), `packages/ui/src/IdenticonAvatar.tsx`, `packages/nodes/src/TurnGroupContainer.tsx` (the header), `packages/canvas/src/shell/nav/NavBrand.tsx`, `shell/nav/NavFooterActions.tsx`, `packages/canvas/src/smallModels.test.tsx` (new) | PARTS-03, PARTS-05, NAV-03, FX-02, SWEEP-01 (file order) | `group.header: legend` sets the title of a panel, a card and a Step frame into the top border; the Step header keeps its 54 px. · `avatar.model: monogram` draws one or two letters on a tile whose color pair comes from the contract by a stable hash of the id. · `brand.model: wordmark` sets the product name in `font-display`. · `stop.model: round` is a round button in the destructive color with its label under it, the same test id and the same announcements. |

#### FTR-SWEEP Every screen on the contract, `feature/EPC-025-SWEEP`

As in the spec: each task tags, in place, every raw control and surface of its area with `part()`, changes no class and no test id, and brings that area's baseline to zero. In files over 800 lines the edits are attributes only, in the components the lint output names.

| Task | Area | Depends on (besides PARTS-07 and ICONS-01) | Acceptance |
|---|---|---|---|
| **SWEEP-03** | `packages/canvas/src/session/`, names A to R | FX-01 | Spec SWEEP-03. · The drag-start handlers of the board and the plan call `useDragLook()`. |
| **SWEEP-04** | `packages/canvas/src/session/`, names S to Z | GRAPH-02 | Spec SWEEP-04 |
| **SWEEP-05** | `packages/canvas/src/flows/` | NAV-02, GRAPH-06, GRAPH-08, ALTS-07, FX-01 | Spec SWEEP-05. · The palette's drag-start handler calls `useDragLook()`. |
| **SWEEP-07** | `packages/canvas/src/workspace/` | GRAPH-02 | Spec SWEEP-07 |
| **SWEEP-01** | `packages/nodes/src/` | GRAPH-04, ALTS-03 | Spec SWEEP-01 |
| **SWEEP-02** | `packages/inspectors/src/` except `pluginViews/` | GRAPH-07 | Spec SWEEP-02 |
| **SWEEP-06** | The files directly in `packages/canvas/src/`, and `shell/` | NAV-04, FX-02 | Spec SWEEP-06 |
| **SWEEP-08** | `packages/canvas/src/` `settings/`, `home/`, `pages/`, `builder/`, `harness/`, `library/`, `versions/`, `dashboard/`, `plans/`, `search/`, `help/`, `trust/`, `platform/`, `components/` | APPEARANCE-02, APPEARANCE-03, ALTS-02, ALTS-03 | Spec SWEEP-08 |
| **SWEEP-09** | What is left of `packages/ui/src/`; `scripts/theme-lint.mjs`; the baselines | SWEEP-01 to 08, PLUGVIEW-01, and every NAV, ALTS and FX task | Spec SWEEP-09. · The specimen test requires an entry for every part. |

#### FTR-PLUGVIEW Plugin views under every theme, `feature/EPC-025-PLUGVIEW`

| Task | Title | Depends on | Acceptance |
|---|---|---|---|
| **PLUGVIEW-01** | Put the declared-view renderers and the slot hosts on the contract | PARTS-07, ICONS-01, P2 | Spec PLUGVIEW-01. · No view assumes a sidebar, a dock clearance or a side: it fills the slot it is given under all four navigations. |
| **PLUGVIEW-02** | Add the view gallery fixture plugin | P2 | Spec PLUGVIEW-02 |
| **PLUGVIEW-03** | Check plugin views under every theme in a real browser | PLUGVIEW-01, PLUGVIEW-02, KIT-02 | Spec PLUGVIEW-03, run with `base`, the three `extreme` fixtures and any theme folders given. |

#### FTR-KIT Checks, tools, guide and dev sync, `feature/EPC-025-KIT`

| Task | Title | Kind, flags | Files | Depends on | Acceptance |
|---|---|---|---|---|---|
| **KIT-01** | The ten-screen capture driver and the comparison sheet | test, `[visual]` | §F.3 | none | §F.3 |
| **KIT-05** | Authoring tools for theme repos | config | `scripts/theme-tools/icons-from-svg.mjs`, `vectors-from-svg.mjs`, `roughen-icons.mjs`, `tokens-from-css.mjs`, `theme-tools.test.mjs` (all new) | CONTRACT-01 | Plain Node, no dependency. · `icons-from-svg` turns a folder of icon SVGs (paths, lines, circles, rects, polylines) into `icons.json` path data keyed by contract names through a mapping file, and lists the names it could not fill. · `vectors-from-svg` turns the proposals' frame, tile and logo SVGs into `vectors.json`, colors mapped to token names. · `roughen-icons` gives path data a seeded hand-drawn wobble, so ink's missing names match its drawn ones. · `tokens-from-css` reads a proposal's `css/theme.css` custom properties into a draft token table in OKLCH. · Each output passes the bounds of §B.4; the tests run on `theme-proposals/ink/assets/`. |
| **KIT-04** | Install sibling themes in the dev build | config | Spec THEMEKIT-03 | PACK-01 | Spec THEMEKIT-03. · It never changes `appearance.theme_pack`; the default rule of `PACK-02` picks the pack. |
| **KIT-02** | Check reach and integrity in a real browser | test, `[visual]` | `scripts/orchestration/theme-reach.driver.mjs` (new), `tests/fixtures/themes/sentinel/`, `tests/fixtures/themes/extreme/` (becomes `extreme-topbar/`, `extreme-dock/`, `extreme-rail/`), `tests/fixtures/theme-reach/` (new) | APPEARANCE-02, NAV-04, GRAPH-04, ALTS-02, ALTS-05, ALTS-07, FX-02 | Spec THEMEKIT-01. · The three `extreme` packs between them pick every non-default value of §B.1, including those whose code lands later, so later tasks never edit a fixture. · Integrity (no overlap, no clipped control, every control reachable, focus ring visible) runs under each navigation with each node card, at `full` and at `reduced`. · It takes theme folders as arguments. |
| **KIT-03** | Write the theme guide, the template and the schema | config, fable | Spec THEMEKIT-02 | PACK-02, ENGINE-07, THEME-01 | Spec THEMEKIT-02. · `docs/THEMES.md` documents §B as built, the tools of `KIT-05`, the ten-screen comparison, the effects levels and what a theme cannot do. · The template is a copy of kiln reduced to tokens. |

#### FTR-THEME The seven packs, outside the core, one repo each under `themes/`

| Task | Pack | Depends on | Acceptance |
|---|---|---|---|
| **THEME-00** | kiln, starter: tokens, fonts, pictures, glass | APPEARANCE-02, KIT-04, KIT-05 | The repo exists (§F.5, points 1 to 3). · It installs, previews, applies and reverts through Settings. · Home and Settings in both modes show kiln's colors, type, radii, glass panels and the still backdrop. · A list of every value of `theme-proposals/kiln` that the contract could not take goes to the orchestrator. |
| **THEME-01** | **kiln**, complete: the pilot `[visual]` | THEME-00, KIT-02, NAV-04, ALTS-02, ALTS-03, ALTS-05, ALTS-07, FX-02, GRAPH-06, GRAPH-07, SWEEP-01 to 08 | §F.5, common list and kiln's checklist. |
| **THEME-02** | **ink** `[visual]` | THEME-01, ALTS-04, ALTS-08 | §F.5 |
| **THEME-03** | **bitfire** `[visual]` | THEME-01, GRAPH-04, ALTS-04, ALTS-06, ALTS-08 | §F.5 |
| **THEME-04** | **bored** `[visual]` | THEME-01, BASE-01 | §F.5 |
| **THEME-05** | **galley** `[visual]` | THEME-01, ALTS-08, FX-03 | §F.5 |
| **THEME-06** | **faceplate** `[visual]` | THEME-01, NAV-05, GRAPH-05, ALTS-04, ALTS-08 | §F.5 |
| **THEME-07** | **ink_2** `[visual]` | THEME-01, FX-03, ALTS-04, ALTS-08 | §F.5 and §D |

Each of the seven packs has one task that completes it. `THEME-00` is the early first part of kiln's work, in the same repo, so that contract gaps show four waves before the pilot.

### F.5 What every theme task must meet, and each pack's checklist

**Common to all seven:**

1. **Its own Git repo** at `themes/<id>/`, on a branch `dev`, never pushed: `prometheon-theme.json`, `theme.json`, optional `icons.json` and `vectors.json`, `assets/`, `LICENSES/` (one text per font and icon set), `tools/` (the scripts that built the data, not part of the pack), `README.md`, a five-line `AGENTS.md`, and `test.sh`, which runs `theme check --strict` with the daemon binary named by `PROMETHEON_BIN`.
2. **Data layers only.** No `raw.css`, no text for the app to show.
3. **`theme check --strict` is green** in both modes: no unknown name, no contrast refusal, every size under its cap.
4. **Reach and integrity (`KIT-02`) are green** with the pack's folder as argument, at `full` and at `reduced`, and with the long-string catalog. The plugin view check runs in the closing step.
5. **Twenty pictures.** The ten screens in dark and light at 1440x900, taken with `KIT-01`, laid beside `theme-proposals/<id>/screens/` by `scripts/theme-compare.mjs`. The implementer goes through the pack's checklist on every pair and fixes what the pack can fix; the reviewer signs the sheet. Accepted differences are only those of §F.6.
6. **Gaps are reported, never worked around.** If a picture needs something §B lacks, the task says so and stops on that point; the orchestrator decides between a contract change and an accepted difference.
7. **It reads the core only through its public interface:** the contract file, the daemon binary, the tools in `scripts/theme-tools/` and the capture scripts.

**Checklists** (what the reviewer looks for beside the proposal pictures):

| Pack | Slots it picks | Must be visible |
|---|---|---|
| **kiln** | `nav.model: dock`, `palette.model: floating`, `hud.position: top`, `toast.corner: bottom-center`, `home.layout: hero`, `home.sessions: tiles`, `meter.quota: ring`, `meter.turns: segments`, `question.layout: spotlight`, `graph.loop.route: under` | Home: "4 running" at display size over the robot, four tiles with segments, quota rings, the dock with eight places, no sidebar. · Panels are glass over the smoke, tiles flat, cards and nodes solid, at most six blurred surfaces, the primary button the only control that glows. · Flow: floating palette and agent list, toolbar pill on top, glowing pencil edges, one ember loop under the nodes, a green halo on the running node. · Live: the terminal solid black in both modes. · Mona Sans wide titles; radii 16 to 26. · At `reduced`: solid panels and a still backdrop, and no `backdrop-filter` in any computed style. · At `full`: the frame rate of §E. |
| **ink** | `status.glyph: mark`, `status.label: always`, `avatar.model: monogram`, `graph.loop.route: under` | Sidebar with carbon weave and the skyline at its foot; an ember stroke under the current place. · Hand-drawn frames: plain, dashed, green on running, red on a problem; the clipped bottom-right corner. · Dot grid with registration crosses. · Chakra Petch headings, JetBrains Mono for reading, Caveat only in empty states and canvas notes. · Drawn status marks with their word; hatched quota bars. · All icon names drawn by hand (61 from the proposal, the rest by `roughen-icons`), with no visible break in style. · Flow: square step edges, green where the flow has run, a dashed loop under the nodes with a handwritten label. · A board card in the hand tilts 2 degrees with a hard offset. |
| **bitfire** | `nav.model: topbar`, `node.card: banner`, `command.model: line`, `kbd.hints: actions`, `list.hotkeys: numbered`, `group.header: legend`, `home.layout: hero`, `home.sessions: table`, `meter.turns: segments`, `status.glyph: block`, `status.label: always` | A 44 px menu bar, no sidebar, the command line at the foot with its hints. · Panes with the title in the border; selection inverts; state shown by dither pattern; dotted leaders. · Home: the fire banner playing in steps with "4 running" in Geist Pixel, the sessions table, numbered rows. · Flow: dotted canvas, banner cards as small windows, 4 px right-angled wires with block arrowheads, a dashed ember loop. · No eased motion anywhere; pixel art at whole-number scale; the city banner on Agents and Settings. |
| **bored** | none | Built by copying `definitions/themes/base/` as it is before `BASE-02`, with the id `bored`. · The ten screens in both modes match today's app (the pictures `KIT-01` took on `dev`) outside animated regions. · `themes/bored/DESIGN.md` holds what is Part B of the core's `DESIGN.md` today. |
| **galley** | `nav.model: topbar`, `brand.model: wordmark`, `home.layout: hero`, `home.sessions: tiles`, `voice.hero: sentence`, `voice.output: sentence`, `meter.quota: numeral`, `question.layout: spotlight`, `status.glyph: mark`, `status.label: always`, `avatar.model: monogram`, `annotations: on`, `graph.loop.route: under` | The masthead closed by a thick and a thin rule, the name set in type. · No boxes: rules above groups, column rules between columns; paper texture. · Home's headline sentence, correct for none, one and many. · Pencil marks with their five fixed meanings, each drawn in once. · Quota as large numerals with a hatched bar, the lowest ringed. · Flow: step titles in the serif at the largest size the 54 px header takes, pencil arrows, "gives idea, Text", one long ember loop stroke. · The question as a headline with the answers at display size in two columns. |
| **faceplate** | `nav.model: rail`, `stop.model: round`, `palette.model: drawer`, `node.ports: foot`, `home.layout: hero`, `home.sessions: tiles`, `meter.quota: gauge`, `meter.turns: segments`, `status.glyph: lamp`, `question.layout: spotlight` | The rack of keys with the round red Stop at its foot; the dark display across the top with the title in Doto. · Modules with two screws and brushed metal; keys that stand up and travel 2 px; sunken wells; tape labels; lamps that glow. · Needle gauges with a marked low zone; the turn ladder. · Flow: the dark rack, sockets at the foot of each module, sagging cables (green ran, grey not yet, ember loop with a tape label), nodes and agents in the drawer. · The question as a slip with four large keys; the board as trays of index cards. |
| **ink_2** | `status.glyph: mark`, `status.label: always`, `avatar.model: monogram`, `annotations: on`, `graph.loop.route: under` | Caveat Bold headings, never under 22 px; mono body at 14 px. · 2 px organic frames with no clipped corner; lined grid with crosshairs. · The highlighter block on the one focal item of each view; hover fills with the highlight. · One or two margin notes per view, from the host's set. · The hazard-stripe rule in Settings; uppercase mono tags. · Reference order as §D says. |

### F.6 Visual verification

```bash
# From the core repo. Ports 3917 / 5917 / 9317 by default; never 3000, 5173 or /tmp/prometheon-data.
THEME_DIRS=/Users/davsatu313/Documents/Prometheon/themes/kiln THEME_PACK=kiln \
  scripts/orchestration/capture.sh <core checkout> <out dir> scripts/orchestration/theme-screens.driver.mjs
node scripts/theme-compare.mjs <out dir>/kiln /Users/davsatu313/Documents/Prometheon/theme-proposals/kiln <out dir>/kiln/compare.html
```

- **One port set per running capture.** With five agents, give each visual task its own `CAPTURE_PORTS`: `3917 5917 9317`, `3937 5937 9337`, `3947 5947 9347`, `3957 5957 9357`, `3967 5967 9367` (`3927 ...` is Line B's).
- **Fake CLIs only**, the isolated data folder, a scratch workspace. Nothing about the user goes into a fixture.
- **Two kinds of visual task.** "Must match": the before and after pictures are the same (TOKENS-01, -02, -03, GRAPH-01, -02, NAV-02, ICONS-01, and every alternative at its default). "Must look like the proposal": the theme tasks, judged by a reviewer on the contact sheet with the checklist of §F.5.
- **Who signs.** The implementer attaches the sheet; the reviewer (the orchestrator's review step, AGENTS.md §8) signs it. The user sees kiln's sheet after wave 14 and the other six after waves 15 and 16; no wave waits for that.
- **Accepted differences from the proposal pictures**, the same for every pack:
  1. The Step timeline, the mini map toggle and the zoom controls are present (AGENTS.md §6.2).
  2. Node sizes and Step frame geometry are the host's (D-098). Galley's word-sized steps, faceplate's modules and kiln's nodes keep the standard node size.
  3. Words and data are the app's real ones.
  4. Locked surfaces wear `base`; guarded surfaces follow D-099 until Q1 is answered, so screen 07 is captured both ways for the user.
  5. A proposal picture taller than 900 px is compared with the full-page capture.
  6. For ink_2, §D.

### F.7 What became of the spec's 57 rows

| Spec row | Here | Spec row | Here |
|---|---|---|---|
| THEMECONTRACT-01 | CONTRACT-02 | SKIN-01 | NAV-02 |
| THEMECONTRACT-02 | CONTRACT-01 and BASE-01 | SKIN-02 | GRAPH-01 and GRAPH-02 |
| THEMECONTRACT-03 | ENGINE-01 and ENGINE-02 | SKIN-03 | GRAPH-03 |
| THEMECONTRACT-04 | ENGINE-03 | SKIN-04 | GRAPH-07 |
| THEMECONTRACT-05 | ENGINE-06 | SKIN-05 | ICONS-01 |
| THEMECONTRACT-06 | ENGINE-07 | SKIN-06 | FX-02 |
| TOKENS-01 to 03 | Same ids | ALTS-01 | NAV-01 (no `data-part` yet; SWEEP-06 tags it) |
| PARTS-01 to 07 | Same ids | ALTS-02 | NAV-03 |
| THEMEPACK-01 to 04 | PACK-01 to 04 | ALTS-03 | GRAPH-04 |
| APPEARANCE-01 to 04 | Same ids | SWEEP-01 to 09 | Same ids |
| RAW-01 to 04 | Same ids | PLUGVIEW-01 to 03 | Same ids |
| THEMEKIT-01 | KIT-02 | THEME-01 to 05 | THEME-01 to 07 (seven named packs) |
| THEMEKIT-02 | KIT-03 | THEMEKIT-03 | KIT-04 |

New rows (29): ENGINE-04, ENGINE-05, ENGINE-08; BASE-01 (cut from THEMECONTRACT-02), ENGINE-01 (cut from THEMECONTRACT-03), GRAPH-01 (cut from SKIN-02); PARTS-08; PACK-05; BASE-02; NAV-04, NAV-05; GRAPH-05, GRAPH-06, GRAPH-08; FX-01, FX-03; ALTS-01 to ALTS-08; KIT-01, KIT-05; THEME-00, THEME-06, THEME-07.

The spec's hardest-task list (§10.5) still holds. Three join it: `ENGINE-08` (it writes SVG, so it is part of the safety boundary), `NAV-03` (four navigations that must each lose nothing) and `THEME-01` (the first proof that data alone reaches a real design).

### F.8 Steps that are the orchestrator's

1. **Before wave 1:** cut the epic and feature branches (P1). Land `task/LINEC-CONTRACTS` (P0) as soon as possible, at the latest before wave 2. Insert these rows into `IMPLEMENTATION_PLAN.md` so `brief.py` can read them. Record D-101 (changed) and D-107 to D-113.
2. **After wave 7:** put `scripts/theme-lint.mjs` into the gate's static checks in place of the token grep.
3. **After wave 9 (M1):** install the `sentinel` fixture by hand through Settings once, as the first end-to-end proof.
4. **After wave 10:** read `THEME-00`'s gap list; change the contract if needed and dispatch the fix before wave 14.
5. **After wave 14:** show the user kiln's contact sheet with Q1 to Q4 if they are still open.
6. **With `BASE-02`:** move `DESIGN.md` Part B into `themes/bored/DESIGN.md`; make the edits of spec §11 to `AGENTS.md` §6 and `DESIGN.md` (the rules stay, the values go).
7. **Closing:** run reach, integrity and the plugin view check with `base` and the seven theme folders; pack the three bundled themes with `scripts/release/bundle-themes.mjs`; present the five gate results of AGENTS.md §8.

---

## G. Open questions and risks

### G.1 Questions for the user

None of these stops a wave. Each row says what the build does until it is answered.

| # | Question | Recommendation | Until answered | Needed by |
|---|---|---|---|---|
| **Q1** | **May a theme style the question screen and the warning strips?** Every design draws the pending question (screen 07) and the strips in its own fonts and frames, and three give the question its own layout. D-099, as you decided it, lets a guarded surface take only the theme's colors and radius. | **Yes, within limits.** A guarded surface may also take: fonts whose file hash is on a public list of known fonts; part styles that pass the contrast check, with no picture, mark or tape; and the spotlight layout, which is host code. Locked surfaces (install notices, plugin trust, delete impact, the run disclaimer) stay on `base` with no exception. | Built as D-099 says. The contract's `guarded` block (`slots`, `fonts`, `part_styles`) ships empty; turning it on is a data change. Screen 07 is captured both ways. | Wave 14, for kiln's sheet |
| **Q2** | **May a theme change the size of nodes and steps?** Galley, faceplate and kiln draw them at their own sizes. | **Not in this epic.** Keep D-098: node positions are saved in flows and the layout is pure code. The flow screens match in style, not in size. Size profiles (two or three host-made size sets) can be a later epic. | D-098. | Wave 16 |
| **Q3** | **Which is the reference for ink_2?** Its pictures and its live pages differ (§D). | Its `DESIGN.md` for rules, its pages for measurements, its pictures for composition, with the margin notes from the host's set. | As recommended. | Wave 16 |
| **Q4** | **Do the Step timeline, the mini map and the zoom buttons stay?** Four designs leave them out. | **Yes, in every theme,** styled by the theme. AGENTS.md §6.2 requires the timeline. | Kept. | Wave 14 |
| **Q5** | **Is kiln the default on every machine?** At `full` it blurs up to six surfaces. | **Yes.** At `reduced` it is still kiln, with solid panels. Start at `reduced` on Linux until the probe passes. The other bundled packs are ink and bitfire. | As recommended. | Wave 8 (`PACK-02` writes the list; it is one line to change) |
| **Q6** | **May theme tasks fetch two icon packages and the font licence texts?** Phosphor and pixelarticons (both MIT) are not in the proposal folders, nor are the fonts' licence files. | **Yes:** one `npm pack` per icon package and one download per licence text, with a generic client and nothing about you or the project in the request. Otherwise drop them into a folder beside `theme-proposals/`. | Theme data other than icons goes ahead; a pack without its set shows the built-in icons. | Wave 14 |

### G.2 Risks the orchestrator should watch

1. **The pilot is late by nature** (wave 14), because a theme can match its pictures only on tagged screens. `THEME-00` in wave 10 and the fix slot after it are the early warning. A free agent may start kiln's data any time after wave 6.
2. **The compiler is the safety boundary, and it grows.** `ENGINE-05` and `ENGINE-08` write CSS and SVG from theme data. Review `ENGINE-03`, `-05` and `-08` at the highest level; the generated SVG is parsed again in a test; no value of a pack may appear in the output as text.
3. **Two "change nothing" tasks in very large files:** `GRAPH-01` (`FlowCanvas.tsx`, 7,338 lines) and `NAV-02` (`FlowWorkbench.tsx`, 1,590). Both name their functions and need matching before and after pictures.
4. **P2 gates the end.** `PLUGVIEW-01` to `-03` and the last step of `SWEEP-09` need Line C step 2. If it is late, waves 17 and 18 slip; the seven themes do not.
5. **Load.** RULES caps building agents at three by default; this plan uses up to five, and waves 5, 6 and 8 hold three Rust tasks. Each wave is ordered by priority and can run in two halves.
6. **One writer for the catalog.** Strings found missing after `PACK-04` go through the orchestrator between waves.
7. **Blur on WebKitGTK and old GPUs.** The effects level covers it, but it cannot be measured on this Mac; check once on Linux before a release.
8. **The flow screen of galley and faceplate** will differ most from its picture because of Q2. Expect it to be noticed.
9. **Font licences.** Geist Pixel, Doto and Mona Sans are taken to be under the OFL; each theme task confirms it and reports a font it may not redistribute.
10. **The gate's line cap.** Twelve rows carry `[size-ok]`; each needs its reason confirmed in `STATUS.md` (D-040).
