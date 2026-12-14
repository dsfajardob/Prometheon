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
   - Every surface, ink tier, hairline border, port handle, graph wire, and execution status indicator MUST reference semantic `OKLCH` CSS variables registered in `packages/canvas/src/styles.css` (`@theme inline`).
   - Never write manual `dark:` color overrides in JSX; semantic tokens resolve light and dark themes automatically.
3. **Dual-Theme Architecture (Light Default + First-Class Dark Mode):**
   - **Machined Titanium (`:root` default):** Recessed low-glare cool-gray infinite graph viewport (`--canvas`) paired with pure white (`--card`) elevated node cards, crisp `1px` `--border` hairlines, deep charcoal ink (`--foreground`), and subtle multi-layered ambient node shadows. Never place white cards on a pure `#FFFFFF` canvas.
   - **Carbon Graphite (`.dark`):** 4-tier cool-carbon luminance ladder (`--canvas` -> `--background` -> `--card` -> `--popover`) where depth comes from progressive surface elevation and top-edge inner highlights (`inset 0 1px 0 rgba(255, 255, 255, 0.05)`). Never use pure `#000000` (prevents text halation on dense ports and streaming terminal logs).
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
- **Borders:** `1px` solid hairlines (`border-border`, `hover:border-border-strong`, `focus:border-ring`) across all panels, cards, inputs, and floating HUD chrome; `border-dashed` reserved for iterative `Loop` containers, `Round` groupings, and empty drop zones.
- **Radii (`@theme inline`):**
  - `--radius-xs` (`3px`): Micro port-type tags.
  - `--radius-sm` (`4px`): Technical badges, `<Kbd>` shortcut pills, segmented toggle items.
  - `--radius-md` (`6px`): Buttons, text inputs, selects, menu items, compact controls.
  - `--radius-lg` (`8px`): Flow node cards (`NodeCardShell`), panels (`Card`, `Panel`), minimap, React Flow controls.
  - `--radius-xl` (`12px`): Modal dialogs, floating Quick-Add command palette, floating canvas HUD bars.
  - `--radius-2xl` (`16px`): Visual `Turn` group containers framing multiple nodes on the canvas.

---

## 3. Semantic OKLCH Token Reference (`packages/canvas/src/styles.css`)

| Token | Machined Titanium (`:root`) | Carbon Graphite (`.dark`) | Role |
| :--- | :--- | :--- | :--- |
| `--canvas` | `oklch(0.968 0.004 260)` | `oklch(0.142 0.008 265)` | Recessed infinite React Flow viewport |
| `--canvas-dots` | `oklch(0.855 0.008 260)` | `oklch(0.275 0.013 265)` | Spatial 20px background dot grid |
| `--background` | `oklch(0.982 0.003 260)` | `oklch(0.172 0.009 265)` | App shell, top toolbars, inspector body |
| `--foreground` | `oklch(0.185 0.008 265)` | `oklch(0.962 0.005 260)` | Primary charcoal / crisp off-white ink |
| `--card` | `oklch(1.000 0 0)` | `oklch(0.208 0.011 265)` | Elevated node cards, panels, form inputs |
| `--popover` | `oklch(1.000 0 0)` | `oklch(0.245 0.013 265)` | Highest-tier floating HUDs, menus, modals |
| `--sidebar` | `oklch(0.982 0.003 260)` | `oklch(0.172 0.009 265)` | Navigation & drag-and-drop palette rails |
| `--secondary` | `oklch(0.948 0.005 260)` | `oklch(0.240 0.012 265)` | Technical pills & secondary buttons |
| `--muted` | `oklch(0.955 0.004 260)` | `oklch(0.158 0.009 265)` | Recessed code, diff, & terminal log wells |
| `--muted-foreground` | `oklch(0.505 0.012 260)` | `oklch(0.665 0.014 260)` | Secondary metadata, subtitles, port types |
| `--accent` | `oklch(0.942 0.006 260)` | `oklch(0.255 0.014 265)` | Interactive hover & active item fill |
| `--border` | `oklch(0.915 0.006 260)` | `oklch(0.285 0.013 265)` | Default `1px` structural hairline |
| `--border-strong` | `oklch(0.835 0.010 260)` | `oklch(0.385 0.016 265)` | Hovered card / input / dashed loop border |
| `--primary` / `--ring` | `oklch(0.520 0.230 272)` | `oklch(0.675 0.175 272)` | Precision Electric Indigo focus & selection |
| `--status-idle` | `oklch(0.620 0.012 260)` | `oklch(0.550 0.012 260)` | Queued, Pending, Paused, Skipped |
| `--status-running` | `oklch(0.585 0.145 238)` | `oklch(0.755 0.138 235)` | Active execution signal & Text/Code badges |
| `--status-success` | `oklch(0.600 0.145 162)` | `oklch(0.775 0.150 162)` | Valid, Succeeded, Quota Healthy, Verdict |
| `--status-warning` | `oklch(0.660 0.165 68)` | `oklch(0.825 0.155 80)` | LoopBack, Needs You, Workspace, Nano Banana |
| `--status-error` / `--destructive` | `oklch(0.575 0.215 27)` | `oklch(0.705 0.185 25)` | Failed, Quota Exhausted, validation errors |
| `--status-accent` | `oklch(0.525 0.210 292)` | `oklch(0.755 0.155 292)` | `"Can talk"` Consult chips & Structured Data |
| `--edge-default` | `oklch(0.760 0.010 260)` | `oklch(0.370 0.014 265)` | Unselected forward handoff wire stroke |
| `--edge-hover` | `oklch(0.480 0.015 260)` | `oklch(0.650 0.015 260)` | Hovered wire stroke |
| `--edge-active` | `oklch(0.520 0.230 272)` | `oklch(0.675 0.175 272)` | Selected wire & live connection line |
| `--edge-internal` | `oklch(0.620 0.014 260)` | `oklch(0.520 0.015 265)` | Intra-loop & Next-Round wire stroke |
| `--port-bg` / `--port-border` | `oklch(1 0 0)` / `oklch(0.700 0.014 260)` | `oklch(0.208 0.011 265)` / `oklch(0.520 0.015 265)` | Visible `8px` port handle fill & stroke |

All native `@xyflow/react` CSS variables (`--xy-background-color`, `--xy-background-pattern-dots-color`, `--xy-edge-stroke-default`, `--xy-edge-stroke-selected`, `--xy-connectionline-stroke-default`, `--xy-minimap-*`, `--xy-controls-button-*`) are bound directly to these tokens in `styles.css`.

---

## 4. Standardized `shadcn/ui` Component Primitives (`@prometheon/ui`)

Configured via root `components.json` (`style: "nova"`, Tailwind CSS v4 `@theme inline`, `lucide-react` icons) and implemented in `packages/ui/src` with strict TypeScript 7 types (`isolatedDeclarations: true`, `exactOptionalPropertyTypes: true`, zero `any` or unsafe `as`):

- **Theme & Focus Utilities:** `ThemeProvider`, `useTheme`, `ThemeToggle` (`Light / Dark / System` full segmented pill or `compact` icon button), `cn()`, `isEditableElementFocused()`.
- **Actions & Telemetry:** `Button` (`primary | default | secondary | outline | danger | destructive | ghost | link`, sizes `xs | sm | md | icon | icon-sm`), `Badge` (`neutral | info | success | warning | danger | accent`), `ToggleGroup` + `ToggleGroupItem`, `Kbd`, `RunStatusBadge`, `NodeStatusBadge`, `QuotaStatusBadge`, `TokenChip`, `PortPill`.
- **Forms & Inputs:** `Input`, `Textarea`, `PromptTextarea` (with cursor-preserving variable insertion & token estimation), `Select` (`SelectGroup`, `SelectItem`), `NativeSelect`, `FieldGroup`, `Field`, `FieldLabel`, `FieldDescription`, `FieldErrorText`.
- **Layout & Feedback:** `Card` (`CardHeader`, `CardTitle`, `CardDescription`, `CardContent`, `CardFooter`), `Panel`, `Separator`, `ScrollArea`, `ResizablePanelGroup` (`ResizablePanel`, `ResizableHandle`), `Skeleton`, `Empty` (`EmptyHeader`, `EmptyMedia`, `EmptyTitle`, `EmptyDescription`, `EmptyContent`), `Alert` (`AlertTitle`, `AlertDescription`), `ErrorBanner`, `Toaster` + `toast` (supports 1-click `Undo` actions).
- **Overlays & Drawers:** `Tabs` (`TabsList`, `TabsTrigger`, `TabsContent` with `ArrowLeft`/`ArrowRight` roving focus), `Dialog`, `AlertDialog` (destructive confirmations), `Popover`, `DropdownMenu`, `Command` + `CommandDialog`, `Tooltip` (`TooltipProvider`, `TooltipTrigger`, `TooltipContent`), `DrawerShell` (drag-resizable `320px–560px` + `Escape` dismiss), `FolderPickerModal`.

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
   - Floating canvas HUD toolbars use `bg-popover/90 backdrop-blur-md border border-border shadow-sm` with live `tabular-nums` zoom `%` reset, `Fit`, `Tidy`, `Undo`, Heat overlay, and `Graph / List` toggle.
   - Validation/connection alerts float cleanly over the top canvas edge (`workbench-error-banner`) without shifting canvas layout vertically.
   - On `< 1280px` (`1024px` split-screen) viewports, `LazyInspectorHost` overlays the right edge (`max-xl:absolute max-xl:right-0 max-xl:inset-y-0 max-xl:z-30`) so opening or resizing the inspector never crushes the React Flow viewport.
4. **Smart Streaming Terminal Logs (`XtermLogViewer`):**
   - Auto-scrolls incoming lines only while pinned to the bottom; scrolling up pauses auto-scroll and surfaces a floating `"Jump to live tail"` pill (`xterm-jump-live-tail`).
5. **Focus-Guarded Power-User Shortcuts:**
   - All canvas shortcuts (`/`, `Cmd/Ctrl+K` Quick Add, `F` Fit View, `Cmd/Ctrl+D` Duplicate, `Cmd/Ctrl+Z` Undo, `Cmd/Ctrl+S` Save, `Backspace`/`Delete`, `Escape` LIFO dismiss) MUST check `isEditableElementFocused(event.target)` first so typing inside inputs or prompt textareas never mutates the canvas.

---

## 6. Hard Do's & Don'ts + Automated Compliance Check

- **DO** use semantic tokens (`bg-card`, `bg-canvas`, `text-muted-foreground`, `border-border`, `text-status-running`, `var(--edge-default)`).
- **DO** specify explicit CSS transition properties (`transition-colors`, `transition-[border-color,box-shadow]`) and honor `@media (prefers-reduced-motion: reduce)`.
- **DON'T** introduce `bg-zinc-*`, `bg-slate-*`, `bg-gray-*`, `bg-neutral-*`, `bg-black`, `bg-white`, `#hex` literals, `dark:` overrides, or `transition-all` in UI/node/inspector/canvas components.
- **DON'T** add redundant `<Plus />` icons inside buttons whose label already begins with `"+ "`.

### Mandatory Token Compliance Command
```bash
grep -rnE "(bg|text|border|ring|from|to|via)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all" \
  packages/ui/src packages/nodes/src packages/inspectors/src packages/canvas/src \
  --exclude="*.test.ts" --exclude="*.test.tsx" --exclude="styles.css"
```
*(Must exit with **0 matches** before merging any UI branch.)*
