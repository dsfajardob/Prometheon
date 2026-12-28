/**
 * The graph skin: every stroke, dash, arrowhead, corner radius, label chip, background, port shape
 * and toolbar value the graph canvases paint with (the flow editor, the session graph, a project's
 * flow and the flow previews), in one place. `BASE_GRAPH_SKIN` is today's look; `useGraphSkin()`
 * resolves the active (or previewed) theme runtime into a `GraphSkin` (GRAPH-02). The builders stay
 * pure: they take a skin and turn its paint into the props xyflow and SVG take.
 */
import { useMemo } from 'react';
import { BackgroundVariant, MarkerType } from '@xyflow/react';
import type { CSSProperties } from 'react';
import type { BackgroundProps, Edge, EdgeMarker, PanelPosition, SmoothStepPathOptions } from '@xyflow/react';
import { THEME_EDGE_ALL, THEME_EDGE_STATE_ORDER } from '@prometheon/contracts';
import type {
  ThemeCanvasPattern, ThemeChartFill, ThemeEdgeArrow, ThemeEdgeKind, ThemeEdgeState,
  ThemePortLit, ThemePortShape, Value,
} from '@prometheon/contracts';
import { BUILTIN_THEME_RUNTIME, useTheme, useThemeRuntime, useThemeSlot } from '@prometheon/ui';
import type { ResolvedTheme, ThemeRuntime } from '@prometheon/ui';

export type GraphToken =
  | 'edge-default' | 'edge-internal' | 'edge-active'
  | 'status-accent' | 'status-warning' | 'status-success'
  | 'border-strong' | 'foreground' | 'muted-foreground'
  | 'popover' | 'card' | 'canvas' | 'canvas-dots' | 'xy-minimap-mask-background-color';

export type GraphColor = `var(--${string})` | `color-mix(${string})` | 'transparent' | 'currentColor';
export type GraphLineCap = 'butt' | 'round' | 'square';

/** One line: its color, width in px, and optionally its opacity, dash, cap and crisp flag. */
export interface GraphStroke {
  readonly color: GraphColor;
  readonly width: number;
  readonly opacity?: number;
  readonly dash?: string;
  readonly cap?: GraphLineCap;
  readonly crisp?: boolean;
}

/** An arrowhead `size` px square, in `color` or else the stroke's color; `shape: 'none'` omits it. */
export interface GraphArrow {
  readonly size: number;
  readonly color?: GraphColor;
  readonly shape?: ThemeEdgeArrow;
}

export interface GraphEdgePaint { readonly stroke: GraphStroke; readonly arrow: GraphArrow }

/** The paint of one kind of edge at rest, and when the person has picked it. */
export interface GraphEdgeStates { readonly idle: GraphEdgePaint; readonly selected: GraphEdgePaint }

/** The text of an edge label and the chip behind it. */
export interface GraphEdgeLabel {
  readonly color: GraphColor;
  readonly size: number;
  readonly weight?: number;
  readonly font?: 'var(--font-mono)';
  readonly fill: GraphColor;
  readonly fillOpacity: number;
  readonly border?: { readonly color: GraphColor; readonly width: number };
  readonly padding?: readonly [number, number];
  readonly radius?: number;
}

/** Where the canvas toolbar (zoom buttons) sits: the slots `hud.position` and `hud.align`. */
export interface GraphToolbar { readonly position: 'bottom' | 'top'; readonly align: 'start' | 'center' | 'end' }

export type GraphEdgePathSpec =
  | { readonly kind: 'step'; readonly radius: number }
  | { readonly kind: 'smooth' } | { readonly kind: 'bezier' } | { readonly kind: 'straight' }
  | { readonly kind: 'cable'; readonly sag: number; readonly perDx: number }
  | { readonly kind: 'sketch'; readonly base: 'step' | 'bezier'; readonly wobble: number; readonly pressure: number };

export interface GraphResolvedArrow { readonly shape: ThemeEdgeArrow; readonly color?: GraphColor; readonly endColor?: GraphColor }
export interface GraphEdgeCasing { readonly width: number; readonly color: GraphColor }
export interface GraphEdgeGlow { readonly radius: number; readonly color: GraphColor }

export interface GraphResolvedEdgePaint {
  readonly color: GraphColor; readonly width: number; readonly opacity: number;
  readonly dash?: string; readonly dashNumbers: readonly number[]; readonly march: number | 'none';
  readonly cap: GraphLineCap; readonly arrow: GraphResolvedArrow; readonly crisp: boolean;
  readonly casing?: GraphEdgeCasing; readonly glow?: GraphEdgeGlow;
}

type EdgePaintPatch = Partial<{
  color: GraphColor; width: number; opacity: number; dash: string | undefined;
  dashNumbers: readonly number[]; march: number | 'none'; cap: GraphLineCap;
  arrow: GraphResolvedArrow; crisp: boolean; casing: GraphEdgeCasing | undefined; glow: GraphEdgeGlow | undefined;
}>;

/** Resolved contract path and all 6 states (`idle`, `ran`, `hover`, `selected`, `running`, `failed`) for one edge kind. */
export interface GraphEdgeKindSkin {
  readonly path: GraphEdgePathSpec;
  readonly states: Readonly<Record<ThemeEdgeState, GraphResolvedEdgePaint>>;
  readonly overrides: Readonly<Partial<Record<ThemeEdgeState, EdgePaintPatch>>>;
}

export interface GraphBackgroundMeta {
  readonly pattern: ThemeCanvasPattern; readonly gap: number; readonly size: number;
  readonly vector?: string; readonly tile?: number; readonly overlay?: { readonly vector: string; readonly tile: number };
}

export interface GraphPortsSkin { readonly shape: ThemePortShape; readonly lit: ThemePortLit }
export interface GraphChartsSkin { readonly series: readonly GraphColor[]; readonly fills: readonly ThemeChartFill[] }

export interface GraphSkin {
  readonly isBuiltin: boolean;
  readonly edgeKinds: Readonly<Record<ThemeEdgeKind, GraphEdgeKindSkin>>;
  /** The flow editor's edges by kind. */
  readonly edges: {
    /** An output handed on; `inLoop` is the idle paint inside a loop (`internal`). */
    readonly handoff: GraphEdgeStates & { readonly inLoop: GraphEdgePaint };
    /** A talk line (agents of a step that may talk). */
    readonly talk: GraphEdgeStates;
    /** From the last step of a round to the first step of the next one. */
    readonly nextRound: GraphEdgeStates;
    /** A loop's way back. */
    readonly loop: GraphEdgeStates;
    /** Through a loop's Router in the readable view: on into the loop, and back to the Router. */
    readonly routerOn: GraphEdgeStates;
    readonly routerBack: GraphEdgeStates;
    /** The step order line (Start, Inputs, each step), and its arrow into End. */
    readonly spine: GraphEdgePaint;
    readonly spineEnd: GraphEdgePaint;
    /** Start and End tied to the first and last step when every data wire is shown. */
    readonly anchor: GraphEdgePaint;
    readonly anchorEnd: GraphEdgePaint;
    /** Edges the flow draws itself (a branch with a condition, a talk line): width by state, color and dash by kind. */
    readonly drawn: {
      readonly width: { readonly idle: number; readonly selected: number };
      /** `warn`: a loop's way back, or the branch taken when no condition holds. */
      readonly color: { readonly idle: GraphColor; readonly selected: GraphColor; readonly talk: GraphColor; readonly warn: GraphColor };
      readonly dash: { readonly talk: string | undefined; readonly conditional: string | undefined };
      /** The second line under a fan-out edge. */
      readonly echo: { readonly width: number; readonly opacity: number };
    };
  };
  /** Label chips on the flow editor's edges. */
  readonly labels: {
    readonly talk: GraphEdgeLabel;
    readonly nextRound: { readonly idle: GraphEdgeLabel; readonly selected: GraphEdgeLabel };
    readonly loop: GraphEdgeLabel;
    readonly spine: GraphEdgeLabel;
  };
  /** Corner radii and path options. Step edges with none of their own take `edgeKinds[kind].path.radius`. */
  readonly corners: { readonly loopRail: number; readonly spine: SmoothStepPathOptions; readonly spineWrap: SmoothStepPathOptions };
  readonly background: BackgroundProps;
  readonly backgroundMeta: GraphBackgroundMeta;
  readonly ports: GraphPortsSkin;
  readonly charts: GraphChartsSkin;
  readonly toolbar: GraphToolbar;
  readonly minimap: { readonly nodeStrokeWidth: number; readonly maskColor: GraphColor };
  /** The session graph: its order line and End arrow are `edges.spine` and `edges.spineEnd`. */
  readonly session: {
    readonly talk: { readonly idle: GraphStroke; readonly active: GraphStroke };
    readonly nextRound: GraphEdgePaint;
    readonly nextRoundLabel: GraphEdgeLabel;
    /** The edges into and out of the picked step. */
    readonly slice: GraphStroke;
    /** The dotted links between the stages of a loop card. */
    readonly stageLink: GraphStroke;
    /** Dashed entry wire from a turn into a nested flow frame. */
    readonly nestedIn: GraphStroke;
    /** Handover exit arrow from a nested flow frame back to its parent. */
    readonly nestedOut: GraphEdgePaint;
  };
  /** A project's flow (the Flows tab of a project). */
  readonly project: {
    readonly handoff: GraphEdgePaint;
    readonly loop: GraphEdgePaint;
    readonly loopLabel: GraphEdgeLabel;
  };
  /** The small flow pictures of the Flows page. */
  readonly preview: {
    /** Start and End. */
    readonly anchor: GraphStroke;
    readonly step: GraphStroke;
    readonly loopStep: GraphStroke;
    /** The dashed box inside a step that holds a loop. */
    readonly loop: GraphStroke;
    readonly link: GraphStroke;
    readonly talk: GraphStroke;
    readonly talkOpacity: number;
  };
}

const V = {
  edge: 'var(--edge-default)',
  internal: 'var(--edge-internal)',
  active: 'var(--edge-active)',
  accent: 'var(--status-accent)',
  warning: 'var(--status-warning)',
  success: 'var(--status-success)',
  strong: 'var(--border-strong)',
  fg: 'var(--foreground)',
  muted: 'var(--muted-foreground)',
  popover: 'var(--popover)',
} as const satisfies Record<string, GraphColor>;

const UNSAFE_CSS_URL = /["'()\\\r\n]/u;
const DEFAULT_PATH: GraphEdgePathSpec = { kind: 'step', radius: 5 };
const DEFAULT_EDGE_PAINT: GraphResolvedEdgePaint = {
  color: V.edge, width: 1.75, opacity: 1, dashNumbers: [], march: 'none', cap: 'butt', arrow: { shape: 'triangle' }, crisp: false,
};
const DEFAULT_FILLS: readonly ThemeChartFill[] = ['solid', 'hatch', 'dots', 'cross', 'rows', 'outline'];

const isRecord = (value: unknown): value is Readonly<Record<string, Value>> => typeof value === 'object' && value !== null && !Array.isArray(value);
const clampNum = (v: unknown, min: number, max: number, fb: number): number => typeof v === 'number' && Number.isFinite(v) ? Math.min(max, Math.max(min, v)) : fb;
const safeCssUrl = (url: string | null): string | null => url !== null && url.length > 0 && !UNSAFE_CSS_URL.test(url) ? url : null;

function isGraphColor(value: unknown): value is GraphColor {
  if (typeof value !== 'string') return false;
  if (value === 'transparent' || value === 'currentColor') return true;
  if (value.startsWith('var(--') && value.endsWith(')')) return /^var\(--[a-z0-9-]+\)$/u.test(value);
  return value.startsWith('color-mix(') && value.endsWith(')') && !/[;{}]/u.test(value);
}

function parseArrow(value: unknown): GraphResolvedArrow | undefined {
  const shapeOf = (v: unknown): ThemeEdgeArrow | undefined => v === 'triangle' || v === 'block' || v === 'drawn' || v === 'none' ? v : undefined;
  const only = shapeOf(value);
  if (only !== undefined) return { shape: only };
  if (!isRecord(value)) return undefined;
  const shape = shapeOf(value['shape']);
  return shape === undefined ? undefined : {
    shape, ...(isGraphColor(value['color']) ? { color: value['color'] } : {}), ...(isGraphColor(value['end_color']) ? { endColor: value['end_color'] } : {}),
  };
}

function parsePath(value: unknown, fallback: GraphEdgePathSpec): GraphEdgePathSpec {
  if (value === 'step') return { kind: 'step', radius: 8 };
  if (value === 'smooth' || value === 'bezier' || value === 'straight') return { kind: value };
  if (value === 'cable') return { kind: 'cable', sag: 70, perDx: 0.2 };
  if (!isRecord(value) || typeof value['kind'] !== 'string') return fallback;
  switch (value['kind']) {
    case 'step': return { kind: 'step', radius: clampNum(value['radius'], 0, 16, 8) };
    case 'smooth': case 'bezier': case 'straight': return { kind: value['kind'] };
    case 'cable': return { kind: 'cable', sag: clampNum(value['sag'], 0, 120, 70), perDx: clampNum(value['per_dx'], 0, 0.4, 0.2) };
    case 'sketch': return { kind: 'sketch', base: value['base'] === 'bezier' ? 'bezier' : 'step', wobble: clampNum(value['wobble'], 0, 3, 1), pressure: clampNum(value['pressure'], 0, 1, 0.5) };
    default: return fallback;
  }
}

function parsePaintPatch(raw: Readonly<Record<string, Value>>): EdgePaintPatch {
  const p: EdgePaintPatch = {};
  if (isGraphColor(raw['color'])) p.color = raw['color'];
  if (typeof raw['width'] === 'number' && Number.isFinite(raw['width'])) p.width = clampNum(raw['width'], 1, 8, 1.75);
  if (typeof raw['opacity'] === 'number' && Number.isFinite(raw['opacity'])) p.opacity = clampNum(raw['opacity'], 0.25, 1, 1);
  if (Array.isArray(raw['dash'])) {
    const nums = raw['dash'].slice(0, 4).filter((x): x is number => typeof x === 'number' && Number.isFinite(x)).map((x) => Math.min(32, Math.max(0, x)));
    p.dash = nums.length > 0 ? nums.join(' ') : undefined;
    p.dashNumbers = nums;
  }
  if (raw['march'] === 'none') p.march = 'none';
  else if (typeof raw['march'] === 'number' && Number.isFinite(raw['march'])) p.march = clampNum(raw['march'], 200, 4000, 325);
  if (raw['cap'] === 'butt' || raw['cap'] === 'round' || raw['cap'] === 'square') p.cap = raw['cap'];
  const arrow = parseArrow(raw['arrow']);
  if (arrow !== undefined) p.arrow = arrow;
  if (typeof raw['crisp'] === 'boolean') p.crisp = raw['crisp'];
  if (isRecord(raw['casing']) && isGraphColor(raw['casing']['color'])) p.casing = { width: clampNum(raw['casing']['width'], 1, 12, 4), color: raw['casing']['color'] };
  if (isRecord(raw['glow']) && isGraphColor(raw['glow']['color'])) p.glow = { radius: clampNum(raw['glow']['radius'], 0, 16, 8), color: raw['glow']['color'] };
  return p;
}

function applyPaintPatch(base: GraphResolvedEdgePaint, patch: EdgePaintPatch | undefined): GraphResolvedEdgePaint {
  if (patch === undefined) return base;
  const dash = 'dash' in patch ? patch.dash : base.dash;
  const casing = 'casing' in patch ? patch.casing : base.casing;
  const glow = 'glow' in patch ? patch.glow : base.glow;
  return {
    color: patch.color ?? base.color, width: patch.width ?? base.width, opacity: patch.opacity ?? base.opacity,
    ...(dash !== undefined ? { dash } : {}), dashNumbers: patch.dashNumbers ?? base.dashNumbers,
    march: patch.march ?? base.march, cap: patch.cap ?? base.cap, arrow: patch.arrow ?? base.arrow, crisp: patch.crisp ?? base.crisp,
    ...(casing !== undefined ? { casing } : {}), ...(glow !== undefined ? { glow } : {}),
  };
}

function buildEdgeKindSkin(raw: Readonly<Record<string, Value>> | undefined, rawAll: Readonly<Record<string, Value>> | undefined): GraphEdgeKindSkin {
  const path = parsePath(raw?.['path'], parsePath(rawAll?.['path'], DEFAULT_PATH));
  const overrides: Partial<Record<ThemeEdgeState, EdgePaintPatch>> = {};
  for (const state of THEME_EDGE_STATE_ORDER) {
    const a = isRecord(rawAll?.[state]) ? parsePaintPatch(rawAll[state]) : undefined;
    const k = isRecord(raw?.[state]) ? parsePaintPatch(raw[state]) : undefined;
    if (a !== undefined || k !== undefined) overrides[state] = { ...a, ...k };
  }
  const idle = applyPaintPatch(
    applyPaintPatch(applyPaintPatch(DEFAULT_EDGE_PAINT, rawAll !== undefined ? parsePaintPatch(rawAll) : undefined), raw !== undefined ? parsePaintPatch(raw) : undefined),
    overrides.idle,
  );
  return {
    path, overrides,
    states: {
      idle, ran: applyPaintPatch(idle, overrides.ran), hover: applyPaintPatch(idle, overrides.hover),
      selected: applyPaintPatch(idle, overrides.selected), running: applyPaintPatch(idle, overrides.running), failed: applyPaintPatch(idle, overrides.failed),
    },
  };
}

function resolveAllEdgeKinds(rawGraph: Readonly<Record<string, Value>> | undefined): Readonly<Record<ThemeEdgeKind, GraphEdgeKindSkin>> {
  const rawEdges = isRecord(rawGraph?.['edges']) ? rawGraph['edges'] : undefined;
  const rawAll = isRecord(rawEdges?.[THEME_EDGE_ALL]) ? rawEdges[THEME_EDGE_ALL] : undefined;
  const pick = (k: ThemeEdgeKind): GraphEdgeKindSkin => buildEdgeKindSkin(isRecord(rawEdges?.[k]) ? rawEdges[k] : undefined, rawAll);
  return {
    handoff: pick('handoff'), talk: pick('talk'), loop: pick('loop'), conditional: pick('conditional'), data: pick('data'),
    'next-round': pick('next-round'), internal: pick('internal'), 'router-on': pick('router-on'), 'router-back': pick('router-back'),
    'step-order': pick('step-order'), 'conditional-default': pick('conditional-default'),
  };
}

/** Layers active edge states over `idle` in contract `THEME_EDGE_STATE_ORDER` (`idle < ran < hover < selected < running < failed`). */
export function resolveEdgeStatePaint(skin: GraphSkin, kind: ThemeEdgeKind, activeStates: readonly ThemeEdgeState[]): GraphResolvedEdgePaint {
  const kindSkin = skin.edgeKinds[kind];
  if (activeStates.length === 0) return kindSkin.states.idle;
  const active = new Set<ThemeEdgeState>(activeStates);
  let paint = kindSkin.states.idle;
  for (const state of THEME_EDGE_STATE_ORDER) if (state !== 'idle' && active.has(state)) paint = applyPaintPatch(paint, kindSkin.overrides[state]);
  return paint;
}

/** One full repeat of a dash pattern in SVG units (sum of entries, or twice that for an odd count). */
export function marchRepeat(dashNumbers: readonly number[]): number {
  if (dashNumbers.length === 0) return 0;
  const sum = dashNumbers.reduce((acc, value) => acc + value, 0);
  return dashNumbers.length % 2 === 1 ? sum * 2 : sum;
}

const toStroke = (p: GraphResolvedEdgePaint, ex: boolean): GraphStroke => ({
  color: p.color, width: p.width, ...(p.opacity < 1 ? { opacity: p.opacity } : {}), ...(p.dash !== undefined ? { dash: p.dash } : {}),
  ...(ex && p.cap !== 'butt' ? { cap: p.cap } : {}), ...(ex && p.crisp ? { crisp: true } : {}),
});

function toEdgePaint(p: GraphResolvedEdgePaint, size: number, ex: boolean, arrowKind: 'normal' | 'end' = 'normal'): GraphEdgePaint {
  const color = arrowKind === 'end' ? (p.arrow.endColor ?? p.arrow.color) : p.arrow.color;
  return { stroke: toStroke(p, ex), arrow: { size, ...(color !== undefined ? { color } : {}), ...(ex && p.arrow.shape !== 'triangle' ? { shape: p.arrow.shape } : {}) } };
}

const toEdgeStates = (k: GraphEdgeKindSkin, size: number, ex: boolean): GraphEdgeStates => ({ idle: toEdgePaint(k.states.idle, size, ex), selected: toEdgePaint(k.states.selected, size, ex) });
const parsePortShape = (v: unknown): ThemePortShape => (v === 'dot' || v === 'square' || v === 'ring' || v === 'socket' ? v : 'dot');
const parsePattern = (v: unknown): ThemeCanvasPattern =>
  v === 'dots' || v === 'grid' || v === 'lines' || v === 'cross' || v === 'none' || v === 'vector' || v === 'transparent' ? v : 'dots';

function parseCharts(rawGraph: Readonly<Record<string, Value>> | undefined): GraphChartsSkin {
  const c = isRecord(rawGraph?.['charts']) ? rawGraph['charts'] : undefined;
  const series = Array.isArray(c?.['series']) ? c['series'].filter(isGraphColor) : [];
  const fills = Array.isArray(c?.['fills']) ? c['fills'].filter((x): x is ThemeChartFill => x === 'solid' || x === 'hatch' || x === 'dots' || x === 'cross' || x === 'rows' || x === 'outline') : [];
  return { series: series.length > 0 ? series : ['var(--primary)'], fills: fills.length > 0 ? fills : DEFAULT_FILLS };
}

function parseBackgroundMeta(rawGraph: Readonly<Record<string, Value>> | undefined): GraphBackgroundMeta {
  const bg = isRecord(rawGraph?.['background']) ? rawGraph['background'] : undefined;
  const vector = typeof bg?.['vector'] === 'string' && bg['vector'].length > 0 ? bg['vector'] : undefined;
  const tile = typeof bg?.['tile'] === 'number' && Number.isFinite(bg['tile']) ? clampNum(bg['tile'], 16, 480, 48) : undefined;
  const ov = isRecord(bg?.['overlay']) ? bg['overlay'] : undefined;
  const overlay = ov !== undefined && typeof ov['vector'] === 'string' && ov['vector'].length > 0 ? { vector: ov['vector'], tile: clampNum(ov['tile'], 16, 480, 240) } : undefined;
  return { pattern: parsePattern(bg?.['pattern']), gap: clampNum(bg?.['gap'], 8, 48, 20), size: clampNum(bg?.['size'], 0.5, 4, 1.2), ...(vector !== undefined ? { vector } : {}), ...(tile !== undefined ? { tile } : {}), ...(overlay !== undefined ? { overlay } : {}) };
}

function buildBackgroundProps(
  meta: GraphBackgroundMeta,
  portShape: ThemePortShape,
  assetUrl: (id: string) => string | null,
  mode?: ResolvedTheme,
): BackgroundProps {
  const vectorUrl = (id: string): string | null => safeCssUrl(
    (mode !== undefined ? (assetUrl(`${id}_${mode}`) ?? assetUrl(`${id}-${mode}`)) : null)
      ?? assetUrl(id)
      ?? assetUrl(`${id}_dark`)
      ?? assetUrl(`${id}_light`),
  );
  const classes: string[] = portShape !== 'dot' ? [`prometheon-port-shape-${portShape}`] : [];
  const images: string[] = [], sizes: string[] = [], repeats: string[] = [];
  const pushLayer = (img: string, sz: string): void => { images.push(img); sizes.push(sz); repeats.push('repeat'); };
  if (meta.overlay !== undefined) {
    const url = vectorUrl(meta.overlay.vector);
    if (url !== null) pushLayer(`url("${url}")`, `${String(meta.overlay.tile)}px ${String(meta.overlay.tile)}px`);
  }
  let variant: BackgroundVariant = BackgroundVariant.Dots, color = 'var(--canvas-dots)', size = meta.size;
  let bgColor: string | undefined, lineWidth: number | undefined;
  switch (meta.pattern) {
    case 'dots': break;
    case 'grid': variant = BackgroundVariant.Lines; lineWidth = meta.size; break;
    case 'cross': variant = BackgroundVariant.Cross; size = Math.max(4, meta.size * 4); lineWidth = meta.size; break;
    case 'lines':
      variant = BackgroundVariant.Lines; color = 'transparent'; classes.push('prometheon-bg-lines');
      pushLayer(`repeating-linear-gradient(to bottom, var(--canvas-dots) 0, var(--canvas-dots) ${String(meta.size)}px, transparent ${String(meta.size)}px, transparent ${String(meta.gap)}px)`, `100% ${String(meta.gap)}px`);
      break;
    case 'none': color = 'transparent'; classes.push('prometheon-bg-none'); break;
    case 'transparent': color = 'transparent'; bgColor = 'transparent'; classes.push('prometheon-bg-transparent'); break;
    case 'vector': {
      color = 'transparent'; classes.push('prometheon-bg-vector');
      const url = meta.vector !== undefined ? vectorUrl(meta.vector) : null;
      if (url !== null) pushLayer(`url("${url}")`, `${String(meta.tile ?? 48)}px ${String(meta.tile ?? 48)}px`);
      break;
    }
    default: meta.pattern satisfies never;
  }
  const style: CSSProperties | undefined = images.length > 0 ? { backgroundImage: images.join(', '), backgroundSize: sizes.join(', '), backgroundRepeat: repeats.join(', ') } : undefined;
  return {
    variant, gap: meta.gap, size, color,
    ...(lineWidth !== undefined ? { lineWidth } : {}), ...(bgColor !== undefined ? { bgColor } : {}),
    ...(style !== undefined ? { style } : {}), ...(classes.length > 0 ? { className: classes.join(' ') } : {}),
  };
}

/** A label chip as the flow editor draws them: mono 10 px semibold on the popover color. */
function chip(color: GraphColor, border: GraphColor): GraphEdgeLabel {
  return { color, size: 10, weight: 600, font: 'var(--font-mono)', fill: V.popover, fillOpacity: 0.94, border: { color: border, width: 1 }, padding: [6, 3], radius: 4 };
}

const BASE_EDGE_KINDS: Readonly<Record<ThemeEdgeKind, GraphEdgeKindSkin>> = resolveAllEdgeKinds(BUILTIN_THEME_RUNTIME.graph);

/** Today's look. */
export const BASE_GRAPH_SKIN: GraphSkin = {
  isBuiltin: true,
  edgeKinds: BASE_EDGE_KINDS,
  edges: {
    handoff: {
      idle: { stroke: { color: V.edge, width: 1.75 }, arrow: { size: 15 } },
      selected: { stroke: { color: V.active, width: 2.25 }, arrow: { size: 15 } },
      inLoop: { stroke: { color: V.internal, width: 1.75 }, arrow: { size: 15 } },
    },
    talk: {
      idle: { stroke: { color: V.accent, opacity: 0.72, width: 1.5, dash: '3 4' }, arrow: { size: 13 } },
      selected: { stroke: { color: V.accent, opacity: 1, width: 2, dash: '3 4' }, arrow: { size: 13 } },
    },
    nextRound: {
      idle: { stroke: { color: V.internal, width: 1.6, dash: '6 4' }, arrow: { size: 14 } },
      selected: { stroke: { color: V.active, width: 2, dash: '6 4' }, arrow: { size: 14 } },
    },
    loop: {
      idle: { stroke: { color: V.warning, opacity: 0.72, width: 1.75, dash: '5 4' }, arrow: { size: 15 } },
      selected: { stroke: { color: V.warning, opacity: 1, width: 2.25, dash: '5 4' }, arrow: { size: 15 } },
    },
    routerOn: {
      idle: { stroke: { color: V.internal, width: 1.5, dash: '4 3' }, arrow: { size: 13 } },
      selected: { stroke: { color: V.active, width: 2.2, dash: '4 3' }, arrow: { size: 13 } },
    },
    routerBack: {
      idle: { stroke: { color: V.warning, opacity: 0.5, width: 1.5, dash: '4 4' }, arrow: { size: 13 } },
      selected: { stroke: { color: V.warning, opacity: 1, width: 2.2, dash: '4 4' }, arrow: { size: 13 } },
    },
    spine: { stroke: { color: V.edge, width: 1.75 }, arrow: { size: 14, color: V.internal } },
    spineEnd: { stroke: { color: V.edge, width: 1.75 }, arrow: { size: 14, color: V.success } },
    anchor: { stroke: { color: V.edge, width: 1.75, dash: '5 4' }, arrow: { size: 14, color: V.internal } },
    anchorEnd: { stroke: { color: V.edge, width: 1.75, dash: '5 4' }, arrow: { size: 14, color: V.success } },
    drawn: {
      width: { idle: 1.75, selected: 2.25 },
      color: { idle: V.edge, selected: V.active, talk: V.accent, warn: V.warning },
      dash: { talk: '3 4', conditional: '6 4' },
      echo: { width: 1.25, opacity: 0.45 },
    },
  },
  labels: {
    talk: chip(V.accent, V.accent),
    nextRound: { idle: chip(V.muted, V.strong), selected: chip(V.fg, V.active) },
    loop: chip(V.warning, V.warning),
    spine: {
      color: V.muted, size: 9.5, weight: 500, font: 'var(--font-mono)',
      fill: 'var(--canvas)', fillOpacity: 0.92, border: { color: 'transparent', width: 0 }, padding: [4, 1.5], radius: 3,
    },
  },
  corners: { loopRail: 8, spine: { borderRadius: 8, offset: 20 }, spineWrap: { borderRadius: 12, offset: 28 } },
  background: { variant: BackgroundVariant.Dots, gap: 20, size: 1.2, color: 'var(--canvas-dots)' },
  backgroundMeta: { pattern: 'dots', gap: 20, size: 1.2 },
  ports: { shape: 'dot', lit: 'none' },
  charts: parseCharts(BUILTIN_THEME_RUNTIME.graph),
  toolbar: { position: 'bottom', align: 'start' },
  minimap: { nodeStrokeWidth: 2, maskColor: 'var(--xy-minimap-mask-background-color)' },
  session: {
    talk: {
      idle: { color: V.accent, opacity: 0.55, width: 1.4, dash: '4 4' },
      active: { color: V.accent, opacity: 0.95, width: 2.2, dash: '5 4' },
    },
    nextRound: { stroke: { color: V.internal, width: 1.5, dash: '5 5' }, arrow: { size: 14 } },
    nextRoundLabel: { color: V.muted, size: 10, fill: V.popover, fillOpacity: 0.92 },
    slice: { color: V.active, width: 2.25 },
    stageLink: { color: 'currentColor', width: 1.25, dash: '2.5 2.5' },
    nestedIn: { color: V.internal, width: 1.5, dash: '5 5' },
    nestedOut: { stroke: { color: V.edge, width: 1.75 }, arrow: { size: 14 } },
  },
  project: {
    handoff: { stroke: { color: V.edge, width: 2 }, arrow: { size: 16 } },
    loop: { stroke: { color: V.warning, width: 2, dash: '6 4' }, arrow: { size: 16 } },
    loopLabel: { ...chip(V.fg, V.warning), fill: 'var(--card)' },
  },
  preview: {
    anchor: { color: V.strong, width: 1 },
    step: { color: V.strong, opacity: 1, width: 1 },
    loopStep: { color: V.warning, opacity: 0.55, width: 1 },
    loop: { color: V.warning, width: 1, dash: '3 2' },
    link: { color: V.edge, width: 1.2 },
    talk: { color: V.accent, width: 1, dash: '2 3' },
    talkOpacity: 0.6,
  },
};

/** Pure builder turning a resolved `ThemeRuntime` into a `GraphSkin`. */
export function resolveGraphSkin(
  runtime: ThemeRuntime,
  toolbarOverride?: GraphToolbar,
  mode?: ResolvedTheme,
): GraphSkin {
  if (runtime.isBuiltin && toolbarOverride === undefined) return BASE_GRAPH_SKIN;
  const edgeKinds = resolveAllEdgeKinds(runtime.graph);
  const rawPorts = isRecord(runtime.graph['ports']) ? runtime.graph['ports'] : undefined;
  const ports: GraphPortsSkin = { shape: parsePortShape(rawPorts?.['shape']), lit: rawPorts?.['lit'] === 'edge' ? 'edge' : 'none' };
  const backgroundMeta = parseBackgroundMeta(runtime.graph);
  const { handoff, internal, talk, loop, conditional } = edgeKinds;
  const nextRound = edgeKinds['next-round'], stepOrder = edgeKinds['step-order'];
  const spine = toEdgePaint(stepOrder.states.idle, 14, true, 'normal');
  const spineEnd = toEdgePaint(stepOrder.states.idle, 14, true, 'end');
  const anchorStroke: GraphStroke = { ...spine.stroke, dash: '5 4' };
  const spineRadius = stepOrder.path.kind === 'step' ? stepOrder.path.radius : 8;
  const talkIdle = talk.states.idle, loopIdle = loop.states.idle, internalIdle = internal.states.idle, handoffIdle = handoff.states.idle;

  return {
    isBuiltin: runtime.isBuiltin, edgeKinds,
    edges: {
      handoff: { ...toEdgeStates(handoff, 15, true), inLoop: toEdgePaint(internalIdle, 15, true) },
      talk: toEdgeStates(talk, 13, true), nextRound: toEdgeStates(nextRound, 14, true), loop: toEdgeStates(loop, 15, true),
      routerOn: toEdgeStates(edgeKinds['router-on'], 13, true), routerBack: toEdgeStates(edgeKinds['router-back'], 13, true),
      spine, spineEnd, anchor: { stroke: anchorStroke, arrow: spine.arrow }, anchorEnd: { stroke: anchorStroke, arrow: spineEnd.arrow },
      drawn: {
        width: { idle: conditional.states.idle.width, selected: conditional.states.selected.width },
        color: { idle: conditional.states.idle.color, selected: conditional.states.selected.color, talk: talkIdle.color, warn: edgeKinds['conditional-default'].states.idle.color },
        dash: { talk: talkIdle.dash, conditional: conditional.states.idle.dash }, echo: BASE_GRAPH_SKIN.edges.drawn.echo,
      },
    },
    labels: {
      talk: chip(talkIdle.color, talkIdle.color),
      nextRound: { idle: chip(V.muted, V.strong), selected: chip(V.fg, nextRound.states.selected.color) },
      loop: chip(loopIdle.color, loopIdle.color), spine: BASE_GRAPH_SKIN.labels.spine,
    },
    corners: {
      loopRail: loop.path.kind === 'step' ? loop.path.radius : 8,
      spine: { borderRadius: spineRadius, offset: 20 },
      spineWrap: { borderRadius: spineRadius === 0 ? 0 : Math.min(16, Math.round(spineRadius * 1.5)), offset: 28 },
    },
    background: buildBackgroundProps(backgroundMeta, ports.shape, runtime.assetUrl, mode), backgroundMeta, ports,
    charts: parseCharts(runtime.graph),
    toolbar: toolbarOverride ?? { position: runtime.slots['hud.position'], align: runtime.slots['hud.align'] },
    minimap: BASE_GRAPH_SKIN.minimap,
    session: {
      talk: {
        idle: { ...toStroke(talkIdle, true), opacity: Math.min(talkIdle.opacity, 0.72) },
        active: { ...toStroke(talk.states.selected, true), opacity: Math.min(1, Math.max(talk.states.selected.opacity, 0.95)) },
      },
      nextRound: toEdgePaint(nextRound.states.idle, 14, true), nextRoundLabel: BASE_GRAPH_SKIN.session.nextRoundLabel,
      slice: toStroke(stepOrder.states.selected, true), stageLink: BASE_GRAPH_SKIN.session.stageLink,
      nestedIn: { ...toStroke(internalIdle, true), dash: internalIdle.dash ?? '5 5' }, nestedOut: toEdgePaint(handoffIdle, 14, true),
    },
    project: { handoff: toEdgePaint(handoffIdle, 16, true), loop: toEdgePaint(loopIdle, 16, true), loopLabel: { ...chip(V.fg, loopIdle.color), fill: 'var(--card)' } },
    preview: {
      anchor: BASE_GRAPH_SKIN.preview.anchor, step: BASE_GRAPH_SKIN.preview.step,
      loopStep: { color: loopIdle.color, opacity: 0.55, width: 1 },
      loop: { color: loopIdle.color, width: 1, ...(loopIdle.dash !== undefined ? { dash: loopIdle.dash } : {}) },
      link: { color: handoffIdle.color, width: 1.2 },
      talk: { color: talkIdle.color, width: 1, ...(talkIdle.dash !== undefined ? { dash: talkIdle.dash } : {}) },
      talkOpacity: 0.6,
    },
  };
}

/** The skin the graph canvases paint with, derived from `useThemeRuntime()` and the `hud.*` slots. */
export function useGraphSkin(): GraphSkin {
  const runtime = useThemeRuntime(), position = useThemeSlot('hud.position'), align = useThemeSlot('hud.align');
  const { resolvedTheme } = useTheme();
  const activeMode: ResolvedTheme = runtime.modes.length === 1 ? (runtime.modes[0] ?? resolvedTheme) : resolvedTheme;
  return useMemo((): GraphSkin => (runtime.isBuiltin ? BASE_GRAPH_SKIN : resolveGraphSkin(runtime, { position, align }, activeMode)), [runtime, position, align, activeMode]);
}

/** A stroke as SVG attributes or a style object (`stroke`, `strokeOpacity`, `strokeWidth`, `strokeDasharray`). */
export interface GraphStrokeProps {
  readonly stroke: string; readonly strokeOpacity?: number; readonly strokeWidth: number;
  readonly strokeDasharray?: string; readonly strokeLinecap?: GraphLineCap; readonly shapeRendering?: 'crispEdges';
}

export function strokeProps(stroke: GraphStroke): GraphStrokeProps {
  return {
    stroke: stroke.color,
    ...(stroke.opacity !== undefined ? { strokeOpacity: stroke.opacity } : {}),
    strokeWidth: stroke.width,
    ...(stroke.dash !== undefined ? { strokeDasharray: stroke.dash } : {}),
    ...(stroke.cap !== undefined ? { strokeLinecap: stroke.cap } : {}),
    ...(stroke.crisp === true ? { shapeRendering: 'crispEdges' } : {}),
  };
}

export function arrowMarker(paint: GraphEdgePaint): EdgeMarker | undefined {
  if (paint.arrow.shape === 'none') return undefined;
  const { size } = paint.arrow;
  return { type: MarkerType.ArrowClosed, color: paint.arrow.color ?? paint.stroke.color, width: size, height: size };
}

/** Host arrowhead size in px for a contract edge kind (used by custom `block`/`drawn` markers). */
export function edgeArrowSize(skin: GraphSkin, kind: ThemeEdgeKind): number {
  switch (kind) {
    case 'handoff': return skin.edges.handoff.idle.arrow.size;
    case 'internal': return skin.edges.handoff.inLoop.arrow.size;
    case 'talk': return skin.edges.talk.idle.arrow.size;
    case 'next-round': return skin.edges.nextRound.idle.arrow.size;
    case 'loop': return skin.edges.loop.idle.arrow.size;
    case 'router-on': return skin.edges.routerOn.idle.arrow.size;
    case 'router-back': return skin.edges.routerBack.idle.arrow.size;
    case 'step-order': return skin.edges.spine.arrow.size;
    case 'conditional':
    case 'conditional-default':
    case 'data':
      return skin.edges.handoff.idle.arrow.size;
    default: return kind satisfies never;
  }
}

/** The `style` and `markerEnd` of an xyflow edge (`markerEnd` omitted when `arrow.shape === 'none'`). */
export function edgePaint(paint: GraphEdgePaint): { readonly style: CSSProperties; readonly markerEnd?: EdgeMarker } {
  const markerEnd = arrowMarker(paint);
  return { style: strokeProps(paint.stroke), ...(markerEnd !== undefined ? { markerEnd } : {}) };
}

/** Turns a resolved contract edge paint into xyflow `style` and `markerEnd` (for SessionGraphView step-order states). */
export function resolvedEdgePaintProps(paint: GraphResolvedEdgePaint, arrowSize: number, arrowKind: 'normal' | 'end' = 'normal'): { readonly style: CSSProperties; readonly markerEnd?: EdgeMarker } {
  return edgePaint(toEdgePaint(paint, arrowSize, true, arrowKind));
}

export type GraphEdgeLabelProps = Pick<Edge, 'labelStyle' | 'labelBgStyle' | 'labelBgPadding' | 'labelBgBorderRadius'>;

/** The label props of an xyflow edge; the edge's `label` text is the caller's. */
export function edgeLabelProps(label: GraphEdgeLabel): GraphEdgeLabelProps {
  return {
    labelStyle: {
      fill: label.color,
      fontSize: label.size,
      ...(label.weight !== undefined ? { fontWeight: label.weight } : {}),
      ...(label.font !== undefined ? { fontFamily: label.font } : {}),
    },
    labelBgStyle: {
      fill: label.fill,
      fillOpacity: label.fillOpacity,
      ...(label.border !== undefined ? { stroke: label.border.color, strokeWidth: label.border.width } : {}),
    },
    ...(label.padding !== undefined ? { labelBgPadding: [label.padding[0], label.padding[1]] } : {}),
    ...(label.radius !== undefined ? { labelBgBorderRadius: label.radius } : {}),
  };
}

const PANEL_ALIGN = { start: 'left', center: 'center', end: 'right' } as const satisfies Record<GraphToolbar['align'], string>;

/** The xyflow panel position of the toolbar. */
export function toolbarPanelPosition(toolbar: GraphToolbar): PanelPosition {
  return `${toolbar.position}-${PANEL_ALIGN[toolbar.align]}`;
}
