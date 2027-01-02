import { useMemo } from 'react';
import { THEME_EDGE_ALL } from '@prometheon/contracts';
import type { Value } from '@prometheon/contracts';
import { useThemeRuntime } from '@prometheon/ui';
import type { ThemeRuntime } from '@prometheon/ui';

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

/** A stroke as SVG attributes or a style object (`stroke`, `strokeOpacity`, `strokeWidth`, `strokeDasharray`). */
export interface GraphStrokeProps {
  readonly stroke: string;
  readonly strokeOpacity?: number;
  readonly strokeWidth: number;
  readonly strokeDasharray?: string;
  readonly strokeLinecap?: GraphLineCap;
  readonly shapeRendering?: 'crispEdges';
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

export interface GraphPreviewSkin {
  readonly anchor: GraphStroke;
  readonly step: GraphStroke;
  readonly loopStep: GraphStroke;
  readonly loop: GraphStroke;
  readonly link: GraphStroke;
  readonly talk: GraphStroke;
  readonly talkOpacity: number;
}

const DEFAULT_EDGE_COLOR: GraphColor = 'var(--edge-default)';
const DEFAULT_STRONG_COLOR: GraphColor = 'var(--border-strong)';
const DEFAULT_WARNING_COLOR: GraphColor = 'var(--status-warning)';
const DEFAULT_ACCENT_COLOR: GraphColor = 'var(--status-accent)';

export const BASE_PREVIEW_SKIN: GraphPreviewSkin = {
  anchor: { color: DEFAULT_STRONG_COLOR, width: 1 },
  step: { color: DEFAULT_STRONG_COLOR, opacity: 1, width: 1 },
  loopStep: { color: DEFAULT_WARNING_COLOR, opacity: 0.55, width: 1 },
  loop: { color: DEFAULT_WARNING_COLOR, width: 1, dash: '3 2' },
  link: { color: DEFAULT_EDGE_COLOR, width: 1.2 },
  talk: { color: DEFAULT_ACCENT_COLOR, width: 1, dash: '2 3' },
  talkOpacity: 0.6,
};

const isRecord = (value: unknown): value is Readonly<Record<string, Value>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

function isGraphColor(value: unknown): value is GraphColor {
  if (typeof value !== 'string') return false;
  if (value === 'transparent' || value === 'currentColor') return true;
  if (value.startsWith('var(--') && value.endsWith(')')) return /^var\(--[a-z0-9-]+\)$/u.test(value);
  return value.startsWith('color-mix(') && value.endsWith(')') && !/[;{}]/u.test(value);
}

interface PreviewEdgeStyle {
  readonly color: GraphColor;
  readonly dash?: string;
}

function patchPreviewEdge(base: PreviewEdgeStyle, raw: Readonly<Record<string, Value>> | undefined): PreviewEdgeStyle {
  if (raw === undefined) return base;
  const color = isGraphColor(raw['color']) ? raw['color'] : base.color;
  let dash = base.dash;
  if (Array.isArray(raw['dash'])) {
    const nums = raw['dash']
      .slice(0, 4)
      .filter((x): x is number => typeof x === 'number' && Number.isFinite(x))
      .map((x) => Math.min(32, Math.max(0, x)));
    dash = nums.length > 0 ? nums.join(' ') : undefined;
  }
  return { color, ...(dash !== undefined ? { dash } : {}) };
}

function resolvePreviewEdgeIdle(
  rawEdges: Readonly<Record<string, Value>> | undefined,
  kind: 'handoff' | 'talk' | 'loop',
): PreviewEdgeStyle {
  const rawAll = isRecord(rawEdges?.[THEME_EDGE_ALL]) ? rawEdges[THEME_EDGE_ALL] : undefined;
  const rawKind = isRecord(rawEdges?.[kind]) ? rawEdges[kind] : undefined;
  const idleAll = isRecord(rawAll?.['idle']) ? rawAll['idle'] : undefined;
  const idleKind = isRecord(rawKind?.['idle']) ? rawKind['idle'] : undefined;
  let style: PreviewEdgeStyle = { color: DEFAULT_EDGE_COLOR };
  style = patchPreviewEdge(style, rawAll);
  style = patchPreviewEdge(style, rawKind);
  style = patchPreviewEdge(style, idleAll);
  style = patchPreviewEdge(style, idleKind);
  return style;
}

/** Pure builder resolving only the SVG mini-preview strokes without pulling `@xyflow/react`. */
export function resolvePreviewSkin(runtime: ThemeRuntime): GraphPreviewSkin {
  if (runtime.isBuiltin) return BASE_PREVIEW_SKIN;
  const rawEdges = isRecord(runtime.graph['edges']) ? runtime.graph['edges'] : undefined;
  const handoffIdle = resolvePreviewEdgeIdle(rawEdges, 'handoff');
  const loopIdle = resolvePreviewEdgeIdle(rawEdges, 'loop');
  const talkIdle = resolvePreviewEdgeIdle(rawEdges, 'talk');
  return {
    anchor: BASE_PREVIEW_SKIN.anchor,
    step: BASE_PREVIEW_SKIN.step,
    loopStep: { color: loopIdle.color, opacity: 0.55, width: 1 },
    loop: { color: loopIdle.color, width: 1, ...(loopIdle.dash !== undefined ? { dash: loopIdle.dash } : {}) },
    link: { color: handoffIdle.color, width: 1.2 },
    talk: { color: talkIdle.color, width: 1, ...(talkIdle.dash !== undefined ? { dash: talkIdle.dash } : {}) },
    talkOpacity: 0.6,
  };
}

export function usePreviewGraphSkin(): GraphPreviewSkin {
  const runtime = useThemeRuntime();
  return useMemo<GraphPreviewSkin>(() => resolvePreviewSkin(runtime), [runtime]);
}
