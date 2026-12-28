---
name: Prometheon Design System
themes:
  light: Machined Titanium (:root default)
  dark: Carbon Graphite (.dark)
style: nova
colorSpace: oklch
iconLibrary: lucide-react
typography:
  sans: '"Geist", "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif'
  mono: '"Geist Mono", "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace'
radii:
  xs: 3px
  sm: 4px
  md: 6px
  lg: 8px
  xl: 12px
  2xl: 16px
storageKey: prometheon.theme.v1
---

# DESIGN.md — Prometheon Design System ("Machined Titanium" & "Carbon Graphite")

Canonical visual, token, component, and interaction specification for **Prometheon** across desktop (Tauri v2) and modern web browsers. Every UI package (`@prometheon/ui`, `@prometheon/nodes`, `@prometheon/inspectors`, `@prometheon/canvas`) MUST conform strictly to this document.

---

## 1. Visual Identity & Core Rules

Prometheon is a host-native **AI Agents Flow Orchestrator**. Its aesthetic projects **futuristic clinical precision** inspired by the Vercel Geist, Linear, and Radix Zinc lineage.

1. **Zero "AI-Slop" Chrome:** Never use neon purple-to-cyan gradients, glowing cyberpunk borders, heavy pastel card washes, decorative eyebrow kickers, or unstyled generic templates.
2. **Strict Semantic OKLCH Token Discipline:**
   - **Zero** hardcoded hex values (`#0b0b0d`, `#121215`, `#ffffff`, `#000000`) or raw Tailwind neutral/gray palette utilities (`bg-zinc-*`, `bg-slate-*`, `bg-gray-*`, `bg-neutral-*`, `bg-black`, `bg-white`, `text-zinc-*`, `border-slate-*`) inside component JSX.
   - Every surface, ink tier, hairline border, port handle, graph wire, and execution status indicator MUST reference semantic `OKLCH` CSS variables registered in the layered runtime stylesheet (`packages/canvas/src/theme.generated.css` in `@layer theme`, declared to Tailwind via `@theme reference` and color-only `@theme inline` mappings in `packages/canvas/src/styles.css`).
   - Never write manual `dark:` color overrides in JSX; semantic tokens resolve light and dark themes automatically.
3. **Dual-Theme Architecture (Light Default + First-Class Dark Mode):**
   - **Machined Titanium (`:root` default):** Recessed low-glare cool-gray infinite graph viewport (`--canvas`) paired with pure white (`--card`) elevated node cards, translucent `1px` `--border` hairlines, deep charcoal ink (`--foreground`), and subtle multi-layered ambient node shadows. Never place white cards on a pure `#FFFFFF` canvas.
   - **Carbon Graphite (`.dark`):** Ink-violet carbon luminance ladder (`--canvas` -> `--sidebar` -> `--background` -> `--card` -> `--popover` -> `--secondary` -> `--accent`) with clearly separated steps, so surfaces read by **fill and elevation** (`shadow-card` / `shadow-raised` / `shadow-pop` top-edge inner highlight + deep soft shadow) while hairlines stay nearly invisible. Never use pure `#000000` (prevents text halation on dense ports and streaming terminal logs).
   - **Signal, not decoration:** Electric Indigo is the single brand signal. `--primary` (luminous on carbon) is for ink, focus rings, selection and `bg-primary/14` active tints; `--primary-solid` (deeper, saturated, white label) is for the one filled primary control per view. A single soft single-hue **ambient wash** (`.prometheon-ambient`, `--ambient`) sits behind page content on the non-scrolling page frame; it is never a multi-color gradient and never applied to cards or borders.
4. **Zero-Flash Persisted Theme Control:**
   - User theme preference (`'light' | 'dark' | 'system'`, default `'light'`) is persisted under `localStorage['prometheon.theme.v1']`.
   - `packages/canvas/index.html` executes a synchronous blocking inline script in `<head>` before first paint to set `.dark`, `data-theme`, `data-theme-preference`, and `color-scheme`.
   - `@prometheon/ui` `useTheme()` and `<ThemeToggle />` synchronize DOM classes, `@xyflow/react` `colorMode`, and `@xterm/xterm` terminal palettes (`buildTerminalPalette`) instantaneously.

---

## 2. Typography & Spatial Geometry

### 2.1 Two-Font Discipline
- **UI Sans-Serif (`--font-sans`):** `Geist`, `Inter`, or clean system sans.
  - Tight display/heading tracking (`-0.02em`), sentence-case UI labels and section headers, and crisp `12px–13px` dense legibility inside node cards, toolbars, and inspector forms.
  - Apply `tabular-nums` (`font-variant-numeric: tabular-nums`) on **all** counters, token readouts, costs, durations, iterations, zoom percentages, diff stats, and coordinates so live 30 Hz telemetry never jitters horizontally.
- **Technical Monospace (`--font-mono`):** `Geist Mono` or `JetBrains Mono`.
  - Reserved strictly for CLI harness identifiers, model slugs, port data types, file/worktree paths, BLAKE3 hashes, keyboard shortcut `<Kbd>` pills, and streaming terminal logs.

### 2.2 Machined Radius & Hairline Scale
- **Borders:** `1px` translucent hairlines (`border-border`, `hover:border-border-strong`, `focus:border-ring`). `--border` is an alpha ink/light value, so the same hairline recedes on every surface tier. `border-dashed` is reserved for iterative `Loop` containers, `Round` groupings, and empty drop zones.
- **Calm-surface rules (fewer lines, fewer boxes):**
  - **One outline per surface.** A card or panel gets one hairline; nothing inside it gets another box. Group inner content with spacing, a `bg-muted/50` recess, or a single `border-t` separator at most.
  - **Fills over outlines for small things.** Badges, pills, chips, counts, secondary buttons, and icon buttons are borderless tinted fills (`bg-secondary`, `bg-status-*/14`) or ghost (`hover:bg-accent`). Only inputs, cards, overlays, and `outline` buttons keep a hairline.
  - **No header rules.** Page titles, panel titles and toolbar rows separate from content by spacing, not by a `border-b` under every heading. Stacked toolbar rows share one surface without rules between them.
  - **Empty states are a quiet line of text**, not a bordered box, unless they are a real drop zone.
  - **Paths, IDs and counts are plain text** (`font-mono text-muted-foreground`), not boxed pills.
- **Radii (layered runtime tokens via `theme.generated.css` and `@theme reference` in `styles.css`):**
  - The built-in `base` pack (`definitions/themes/base/theme.json`, plain achromatic high-contrast fallback) sets every radius step (`--radius-xs` through `--radius-2xl` and `--radius-pill`) to `6px`, uses system font stacks, emits zero shadows/blur/ambient effects, and keeps every text contrast pair >= 7:1 and every signal pair >= 3:1 in both modes. Theme packs (such as `bored`, the former Machined Titanium / Carbon Graphite look) override these tokens at runtime in `@layer pm-pack` without changing component classes.
  - Token roles for theme packs:
    - `--radius-xs`: Micro port-type tags.
    - `--radius-sm`: Technical badges, `<Kbd>` shortcut pills, segmented toggle items.
    - `--radius-md`: Buttons, text inputs, selects, menu items, compact controls.
    - `--radius-lg`: Flow node cards (`NodeCardShell`), panels (`Card`, `Panel`), minimap, React Flow controls.
    - `--radius-xl`: Modal dialogs, floating Quick-Add command palette, floating canvas HUD bars.
    - `--radius-2xl`: Visual `Turn` group containers framing multiple nodes on the canvas.
    - `--radius-pill`: Pill badges and rounded chips.
- **Stylesheet layer order (`styles.css`):** `@layer pm-guard, theme, base, components, utilities, vendor, host, pm-pack, pm-raw;` — runtime tokens from `theme.generated.css` live in `theme`, Tailwind emits color utilities from `@theme inline` (`--color-<token>: var(--<token>)`) and non-color utilities from `@theme reference` (referencing `--font-*`, `--text-*`, `--radius-*`, `--ease-*`, and `--elevation-*` as `var(...)`), `@theme` binds Tailwind's two transition defaults, vendor sheets (`@xyflow/react`, `@xterm/xterm`) load in `vendor`, and active theme packs apply in `pm-pack` (with optional developer-enabled raw CSS in `pm-raw`). Locked and guarded surfaces reset tokens back to `base`.

---

## 3. Semantic OKLCH Token Reference (`definitions/themes/base/theme.json` & `themes/bored`)

> **Note (`BASE-02`):** The table below records the **Machined Titanium / Carbon Graphite** token palette moving into `themes/bored/DESIGN.md` at epic merge. The core's built-in `base` pack (`definitions/themes/base/theme.json` → `packages/canvas/src/theme.generated.css`) now uses the plain achromatic, system-font, `6px`-radius, zero-effect, high-contrast (`>= 7:1` text, `>= 3:1` signals) fallback palette.

| Token | Machined Titanium (`:root`) | Carbon Graphite (`.dark`) | Role |
| :--- | :--- | :--- | :--- |
| `--canvas` | `oklch(0.962 0.005 268)` | `oklch(0.128 0.012 274)` | Recessed infinite React Flow viewport (deepest tier) |
| `--canvas-dots` | `oklch(0.850 0.010 268)` | `oklch(0.262 0.018 274)` | Spatial 20px background dot grid |
| `--sidebar` | `oklch(0.968 0.005 268)` | `oklch(0.143 0.013 274)` | Navigation & palette rails, one step below the page |
| `--background` | `oklch(0.985 0.003 268)` | `oklch(0.160 0.014 274)` | App page, top toolbars, inspector body |
| `--foreground` | `oklch(0.190 0.012 270)` | `oklch(0.966 0.005 274)` | Primary charcoal / crisp off-white ink |
| `--card` | `oklch(1.000 0 0)` | `oklch(0.198 0.017 274)` | Elevated node cards & panels |
| `--popover` | `oklch(1.000 0 0)` | `oklch(0.228 0.020 274)` | Highest-tier floating HUDs, menus, modals |
| `--secondary` | `oklch(0.948 0.006 268)` | `oklch(0.256 0.020 274)` | Borderless pills & quiet buttons |
| `--accent` | `oklch(0.928 0.008 268)` | `oklch(0.288 0.024 274)` | Interactive hover & active item fill |
| `--muted` | `oklch(0.958 0.005 268)` | `oklch(0.142 0.012 274)` | Recessed code, diff, & terminal log wells |
| `--muted-foreground` | `oklch(0.490 0.016 268)` | `oklch(0.690 0.020 274)` | Secondary metadata, subtitles, port types |
| `--field` | `oklch(1.000 0 0)` | `oklch(0 0 0 / 0.26)` | Text inputs, selects, textareas (recess below their surface in dark) |
| `--border` | `oklch(0.250 0.020 270 / 0.10)` | `oklch(1 0 0 / 0.075)` | Default translucent `1px` hairline |
| `--border-strong` | `oklch(0.250 0.020 270 / 0.22)` | `oklch(1 0 0 / 0.16)` | Hovered card / input / dashed loop border |
| `--input` | `oklch(0.250 0.020 270 / 0.14)` | `oklch(1 0 0 / 0.10)` | Form control hairline |
| `--scrim` | `oklch(0.250 0.030 270 / 0.32)` | `oklch(0.080 0.015 274 / 0.68)` | Modal backdrop veil (`bg-scrim`, always darkens) |
| `--primary` / `--ring` | `oklch(0.520 0.230 274)` | `oklch(0.730 0.150 278)` | Electric Indigo ink, focus ring, selection & `/14` tints |
| `--primary-solid` | `oklch(0.520 0.230 274)` | `oklch(0.560 0.215 277)` | Filled primary control (`--primary-solid-foreground` label) |
| `--status-idle` | `oklch(0.620 0.012 260)` | `oklch(0.560 0.016 274)` | Queued, Pending, Paused, Skipped |
| `--status-running` | `oklch(0.585 0.145 238)` | `oklch(0.765 0.135 232)` | Active execution signal & Text/Code badges |
| `--status-success` | `oklch(0.600 0.145 162)` | `oklch(0.790 0.155 162)` | Valid, Succeeded, Quota Healthy, Verdict |
| `--status-warning` | `oklch(0.660 0.165 68)` | `oklch(0.830 0.150 80)` | LoopBack, Needs You, Workspace, Nano Banana |
| `--status-error` / `--destructive` | `oklch(0.575 0.215 27)` | `oklch(0.715 0.185 24)` | Failed, Quota Exhausted, validation errors |
| `--status-accent` | `oklch(0.525 0.210 292)` | `oklch(0.765 0.150 300)` | `"Can talk"` Consult chips & Structured Data |
| `--edge-default` | `oklch(0.760 0.012 268)` | `oklch(0.400 0.024 274)` | Unselected forward handoff wire stroke |
| `--edge-hover` | `oklch(0.480 0.016 268)` | `oklch(0.660 0.020 274)` | Hovered wire stroke |
| `--edge-active` | `oklch(0.520 0.230 274)` | `oklch(0.730 0.150 278)` | Selected wire & live connection line |
| `--edge-internal` | `oklch(0.620 0.014 268)` | `oklch(0.520 0.022 274)` | Intra-loop & Next-Round wire stroke |
| `--port-bg` / `--port-border` | `oklch(1 0 0)` / `oklch(0.700 0.014 268)` | `oklch(0.198 0.017 274)` / `oklch(0.540 0.022 274)` | Visible `8px` port handle fill & stroke |

**Elevation utilities** (theme-aware; defined as `--elevation-*` and exposed as Tailwind `shadow-*`): `shadow-card` (cards, panels, stat tiles), `shadow-raised` (hovered / lifted cards), `shadow-pop` (menus, popovers, modals, drawers, floating HUD), `shadow-primary` (the filled primary button only). In dark they carry the top-edge inner highlight that replaces a visible border.

All native `@xyflow/react` CSS variables (`--xy-background-color`, `--xy-background-pattern-dots-color`, `--xy-edge-stroke-default`, `--xy-edge-stroke-selected`, `--xy-connectionline-stroke-default`, `--xy-minimap-*`, `--xy-controls-button-*`) are bound directly to these tokens in `styles.css`.

---

## 4. Standardized `shadcn/ui` Component Primitives (`@prometheon/ui`)

Configured via root `components.json` (`style: "nova"`, Tailwind CSS v4 layered runtime tokens in `styles.css`, `lucide-react` icons) and implemented in `packages/ui/src` with strict TypeScript 7 types (`isolatedDeclarations: true`, `exactOptionalPropertyTypes: true`, zero `any` or unsafe `as`):

- **Theme & Focus Utilities:** `ThemeProvider`, `useTheme`, `ThemeToggle` (`Light / Dark / System` full segmented pill or `compact` icon button), `cn()`, `isEditableElementFocused()`, `FIELD_CLASS` (the one shared recipe for raw `input` / `select` / `textarea` elements: hairline on `bg-field` with the standard focus ring).
- **Actions & Telemetry:** `Button` (`primary | default | secondary | outline | danger | destructive | ghost | link`, sizes `xs | sm | md | icon | icon-sm`), `Badge` (`neutral | info | success | warning | danger | accent`), `ToggleGroup` + `ToggleGroupItem`, `Kbd`, `RunStatusBadge`, `NodeStatusBadge`, `QuotaStatusBadge`, `TokenChip`, `PortPill`.
- **Forms & Inputs:** `Input`, `Textarea`, `PromptTextarea` (with cursor-preserving variable insertion & token estimation), `Select` (`SelectGroup`, `SelectItem`), `NativeSelect`, `FieldGroup`, `Field`, `FieldLabel`, `FieldDescription`, `FieldErrorText`.
- **Page Scaffolding:** `PageContainer` (one shared centered gutter: `default | wide | full`), `PageHeader` (title + optional `meta`, `description`, `actions`, `eyebrow`; no icon tile, no divider rule), `SectionHeading` (sentence-case title + quiet inline `count` + trailing `actions`), `StatTile` (quiet label, large sans `tabular-nums` value, one-line hint).
- **Layout & Feedback:** `Card` (`CardHeader`, `CardTitle`, `CardDescription`, `CardContent`, `CardFooter`), `Panel`, `Separator`, `ScrollArea`, `ResizablePanelGroup` (`ResizablePanel`, `ResizableHandle`), `Skeleton`, `Empty` (`EmptyHeader`, `EmptyMedia`, `EmptyTitle`, `EmptyDescription`, `EmptyContent`), `Alert` (`AlertTitle`, `AlertDescription`), `ErrorBanner`, `Toaster` + `toast` (supports 1-click `Undo` actions).
- **Overlays & Drawers:** `Tabs` (`TabsList`, `TabsTrigger`, `TabsContent` with `ArrowLeft`/`ArrowRight` roving focus), `Dialog`, `AlertDialog` (destructive confirmations), `Popover` (`PopoverTrigger variant="secondary | ghost"`), `DropdownMenu`, `ActionMenu` (quiet `···` overflow for secondary and destructive row/card actions), `Command` + `CommandDialog`, `Tooltip` (`TooltipProvider`, `TooltipTrigger`, `TooltipContent`), `DrawerShell` (drag-resizable `320px–560px` + `Escape` dismiss; with a `storageKey` it remembers its width and may set a wider maximum, never wider than the window: the card diff drawer goes to `960px`), `FolderPickerModal`.

---

## 5. Agent & Flow Graph Craft Specification

1. **Progressive Disclosure Node Cards (`@prometheon/nodes`):**
   - **Header Bar:** Backing harness/category icon + truncated node title (`title` tooltip) + `8px` (`size-2`) status indicator dot (`--status-*`, pulse ring **only** when `Running`).
   - **Visible Domain Metadata:** Every Agent node visibly surfaces its declared **Output Type** (`Output: <Kind>`) and assigned **Turn** (`Turn: <turnId>`) in compact monospace micro-pills, followed by a 1–2 line summary and `tabular-nums` runtime footer. Deep forms stay inside `LazyInspectorHost`.
   - **Accessible Port Handles (`.prometheon-port-handle`):** Every interactive React Flow `<Handle>` exposes a `>= 14×14px` pointer hit target around a crisp `8px` `--port-bg` / `--port-border` center dot (`End` `□ End` remains a strict visual-only termination anchor with zero connectable ports).
   - **Drag-Time Port Compatibility:** During wire drag (`data-connecting="true"`), compatible target ports highlight in `--status-success` (`data-port-compatible="valid"`) while incompatible types and self-loops dim (`data-port-compatible="invalid"`).
   - **Step-Output-Aware Wireless Data Portals (`⇢ Feeds` & `⇥ In`) + 1-Click `Popover` Checklists:** Flow Entry `Input` nodes (`Workspace`, `Product Brief`, etc.) are framed in an explicit **`Inputs`** stage right after `▷ Start` (never orphaned inside Step 1) and surface **`⇢ Feeds N`** (`node-data-feeds-bar-*`) with a 1-click consumer checklist (`node-data-feeds-popover-*`). Every **Step** container declares an editable **Named & Typed Step Output** (`Out: <output_name> · <OutputKind>` via `step-output-trigger-*` / `step-output-popover-*`, plus optional `Conversation · N turns` for multi-agent collaborative conversation steps), while consumer `Agent` cards surface **`⇥ In`** pills referencing that upstream Step output (`spec · Text`, `cards · Cards`, `review_verdict · Verdict` via `node-data-in-bar-*`) with a 1-click upstream source checklist (`node-data-in-popover-*`).
   - **On-Card `"Can talk"` Footer & 1-Click `Popover` Checklist:** Consultation permissions (`consult_agent_names` / `Conversation` peers) render directly inside each Agent card's `footerSlot` (`node-can-talk-bar-*` on `FlowCanvas`, `graph-agent-can-talk-*` on `SessionGraphView`) in conversational violet (`--status-accent`)—never as detached floor orphan chips or synthetic hover links. Users edit peers in 1 click via an inline `Popover` checklist (`node-can-talk-popover-*`, elevating React Flow `zIndex` so popovers never clip behind sibling nodes or Step frames).
2. **Edges, Step-DAG Spine & Inner-Step Loop `Rounds`:**
   - **Pure Step-DAG Spine + Named Step Output Pills:** The outer Flow executes as a pure DAG of **Steps** (`▷ Start` → `Inputs` → `Step 1` → `Step 2` → … → `□ End`, with no redundant outer `TurnRound` or `Data wires` toggle). Step-to-Step spine arrows carry compact monospace payload pills (`spec · Text`, `cards · Cards`, `implementation · Code`, `review_verdict · Verdict`) matching each Step's declared output, while bounded iterative **Loops** live strictly inside Steps and express iterations as **`Rounds`** (`5 rounds`, `round 2 / 5`) wired with local `OutputHandoff` and `LoopBack` edges.
   - Directional dash animation (`.prometheon-edge-executing`) activates **exclusively** on edges attached to currently `Running` nodes.
3. **Floating Matte HUD & Responsive Split-Screen Stability (`1024px–1440px`):**
   - **Chrome budget:** a graph screen shows at most two rows above its canvas and every control exactly once. The flow editor is `toolbar` (back, flow name, run state, one primary `Run`, secondary `Save`, the rest in an `ActionMenu`) + the **Step DAG rail**, which is the single step navigator. The session workspace is `header` (title, quiet progress, a `Delivery` popover, one primary) + turn line + the nine tabs.
   - **Step DAG rail (`FlowUpperTimelineHeader`):** an `All steps` chip, then one connected rail read left to right: a round **Start** cap, one numbered **circle node per Step**, a dashed **add-step** node, and a square **End** cap, joined by hairline connectors with arrowheads.
     - **Circles are Steps, squares are outputs.** Each node's tint comes from `getTurnContainerTone(stepIndex)`, the same tint as that Step's frame on the canvas, so the rail doubles as the canvas legend. A small square under the title marks the Step's named & typed output (`spec · Text`). Loop and Conversation Steps carry one small glyph (`--status-warning` repeat, `--status-accent` talk).
     - **States:** selected = `bg-primary-solid` node on a `bg-primary/10` unit; a Step with no agents = dashed ring; while a run is active the node follows its agents: a pulsing `--status-running` ring **only** while Running, a solid `--status-success` check once they all finished (its outgoing connector turns green, so the rail reads as progress), solid `--status-error` on failure.
     - **Interaction:** pointing at or focusing a node shows a small preview card (agents, how it runs, what it hands off) and lights that Step's frame on the canvas (`useStepHoverStore`, so only that one frame re-renders); click focuses the Step; `←` / `→` / `Home` / `End` walk the rail. Long rails scroll sideways with an edge fade on the side that hides more Steps.
   - Everything that acts on the canvas lives in **one** floating HUD bar (`bg-popover/90 backdrop-blur-md border border-border shadow-pop`): validity with node/edge counts, `Undo`, `Tidy`, `Fit`, live `tabular-nums` zoom `%`, the `Connect with` segment (`Output` / `Talk line` / `Loop back`), a `View` popover (Heat overlay, talk-line visibility), and the `Graph / List` toggle. Rarely used toggles go in the `View` popover rather than widening the bar.
   - The canvas is fully controlled from the flow store, so measured node sizes reported by React Flow are fed back into the node list; the MiniMap depends on them.
   - Validation/connection alerts float cleanly over the top canvas edge (`workbench-error-banner`) without shifting canvas layout vertically.
   - On `< 1280px` (`1024px` split-screen) viewports, `LazyInspectorHost` overlays the right edge (`max-xl:absolute max-xl:right-0 max-xl:inset-y-0 max-xl:z-30`) so opening or resizing the inspector never crushes the React Flow viewport.
4. **Smart Streaming Terminal Logs (`XtermLogViewer`):**
   - Auto-scrolls incoming lines only while pinned to the bottom; scrolling up pauses auto-scroll and surfaces a floating `"Jump to live tail"` pill (`xterm-jump-live-tail`).
5. **Focus-Guarded Power-User Shortcuts:**
   - All canvas shortcuts (`/`, `Cmd/Ctrl+K` Quick Add, `F` Fit View, `Cmd/Ctrl+D` Duplicate, `Cmd/Ctrl+Z` Undo, `Cmd/Ctrl+S` Save, `Backspace`/`Delete`, `Escape` LIFO dismiss) MUST check `isEditableElementFocused(event.target)` first so typing inside inputs or prompt textareas never mutates the canvas.
6. **Settings Screen (`packages/canvas/src/settings/`):**
   - **One quiet section list, one open section.** A left list of sentence-case section names (each registered as a `SettingsSectionPlugin`, ordered by `order`) and the open section beside it; no tabs inside a section, no second list, no card per row. Search across every setting sits above the list and opens the section of the row it finds, focusing that row.
   - **Rows save on change.** A new row writes as soon as its value changes (text rows on blur or Enter) and shows no Save button; only the older panels gathered under Runtime and limits keep their own Save.
   - **Source only when it matters.** A row names where its value comes from (`From your settings`, `Set for this project`) only when the value is not the app default; a row at the app default shows no source and no reset.
7. **Density & Motion Preferences:**
   - The root element carries `data-density="comfortable | compact"` and `data-motion="system | reduced"`. `compact` lowers the spacing unit inside `PageContainer` only: text sizes never change, and the flow canvas (nodes, Step frames, the Step DAG rail and the HUD) never changes with density.
   - `reduced` stops decorative motion (pulses, dash animation, slide-ins). The system's `prefers-reduced-motion: reduce` request is always honoured, whatever the setting says.

---

## 6. Hard Do's & Don'ts + Automated Compliance Check

- **DO** use semantic tokens (`bg-card`, `bg-canvas`, `text-muted-foreground`, `border-border`, `text-status-running`, `var(--edge-default)`).
- **DO** specify explicit CSS transition properties (`transition-colors`, `transition-[border-color,box-shadow]`) and honor `@media (prefers-reduced-motion: reduce)`.
- **DON'T** introduce `bg-zinc-*`, `bg-slate-*`, `bg-gray-*`, `bg-neutral-*`, `bg-black`, `bg-white`, `#hex` literals, `dark:` overrides, or `transition-all` in UI/node/inspector/canvas components.
- **DON'T** add redundant `<Plus />` icons inside buttons whose label already begins with `"+ "`.
- **DO** keep **one filled primary action per view** (`Button variant="primary"`); everything else is `secondary` (borderless fill), `ghost`, or lives in an `ActionMenu`.
- **DO** keep **one visible action per card or row** and move secondary / destructive ones (`Duplicate`, `Export`, `Delete`, …) into an `ActionMenu`; destructive actions never sit as a red button on every card.
- **DO** use sentence-case headings (`SectionHeading`, `PageHeader`); no uppercase tracked labels and no decorative icon tiles beside titles.
- **DO** render metrics with `StatTile`: sans `tabular-nums` numerals. Monospace stays reserved for the technical identifiers listed in §2.1.
- **DON'T** nest bordered boxes, box empty states, box file paths or counts, or put a `border-b` under headings (see §2.2 calm-surface rules).
- **DON'T** show the same control twice on one screen (e.g. two "add step" affordances, or a filter strip that repeats a timeline).
- **DON'T** use `bg-foreground/*` as a modal backdrop (it turns into a light haze in dark mode); use `bg-scrim`.
- **DON'T** fill buttons with `bg-primary`; filled controls use `bg-primary-solid text-primary-solid-foreground`.

### Mandatory Token Compliance Command
```bash
grep -rnE "(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all" \
  packages/ui/src packages/nodes/src packages/inspectors/src packages/canvas/src \
  --exclude="*.test.ts" --exclude="*.test.tsx" --exclude="styles.css"
```
*(Must exit with **0 matches** before merging any UI branch.)*
