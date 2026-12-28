/**
 * Stateless SVG definitions and underlay/overlay layers for themed graph edges (GRAPH-08):
 * custom `block`/`drawn` arrowheads, filterless concentric glow underlay (zero SVG `<filter>`
 * cost while panning), outer casing stroke, sketch pressure over-stroke, and plain hit path.
 */
import { memo } from 'react';
import type { ComponentType, ReactElement, ReactNode } from 'react';
import { hashEdgeSeed, resolveDrawnArrowPath, round2 } from './edgePaths';
import type { GraphEdgeCasing, GraphEdgeGlow, GraphLineCap } from './graphSkin';

export const DEFAULT_EDGE_INTERACTION_WIDTH = 20;
const BLOCK_ARROW_PATH = 'M 1,1 H 3 V 2 H 5 V 3 H 7 V 4 H 9 V 6 H 7 V 7 H 5 V 8 H 3 V 9 H 1 Z';

/** Produces an SVG-safe, collision-resistant marker id for an edge's custom arrowhead. */
export function edgeArrowMarkerId(edgeId: string, shape: 'block' | 'drawn'): string {
  const safe = edgeId.replace(/[^A-Za-z0-9_-]/gu, '_').slice(0, 32);
  return `pm-arrow-${shape}-${safe}-${hashEdgeSeed(edgeId).toString(16).padStart(8, '0')}`;
}

/** Formats an SVG `marker-end` reference for a custom arrowhead marker id. */
export const edgeArrowMarkerUrl = (markerId: string): string => `url(#${markerId})`;

export interface EdgeArrowMarkerDefProps {
  readonly id: string; readonly edgeId: string; readonly shape: 'block' | 'drawn';
  readonly color: string; readonly size: number;
}
export interface EdgeDefsProps { readonly children: ReactNode }
export interface EdgeGlowLayerProps {
  readonly path: string; readonly width: number; readonly glow: GraphEdgeGlow;
  readonly cap: GraphLineCap; readonly reduced: boolean;
}
export interface EdgeCasingLayerProps {
  readonly path: string; readonly casing: GraphEdgeCasing; readonly cap: GraphLineCap; readonly crisp: boolean;
}
export interface EdgeSketchPressureLayerProps {
  readonly path: string; readonly color: string; readonly width: number;
  readonly pressure: number; readonly cap: GraphLineCap;
}
export interface EdgeInteractionLayerProps { readonly path: string; readonly interactionWidth: number | undefined }

/** `<defs><marker>` for `block` (pixel-stepped) and `drawn` (seeded pencil chevron) arrowheads. */
export const EdgeArrowMarkerDef: ComponentType<EdgeArrowMarkerDefProps> = memo(function EdgeArrowMarkerDefInner(
  { id, edgeId, shape, color, size }: EdgeArrowMarkerDefProps,
): ReactElement {
  return (
    <defs>
      {shape === 'block' ? (
        <marker id={id} viewBox="0 0 10 10" refX={9} refY={5} markerWidth={size} markerHeight={size} orient="auto-start-reverse" markerUnits="userSpaceOnUse">
          <path d={BLOCK_ARROW_PATH} fill={color} shapeRendering="crispEdges" data-arrow-shape="block" />
        </marker>
      ) : (
        <marker id={id} viewBox="0 0 12 12" refX={10} refY={6} markerWidth={size} markerHeight={size} orient="auto-start-reverse" markerUnits="userSpaceOnUse">
          <path d={resolveDrawnArrowPath(edgeId)} fill="none" stroke={color} strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" data-arrow-shape="drawn" />
        </marker>
      )}
    </defs>
  );
});

/** Lightweight wrapper for grouping custom edge marker `<defs>`. */
export function EdgeDefs(props: EdgeDefsProps): ReactElement {
  return <defs data-testid="graph-edge-defs">{props.children}</defs>;
}

/** Two concentric translucent underlay strokes producing a glow without SVG `<filter>` overhead. */
export const EdgeGlowLayer: ComponentType<EdgeGlowLayerProps> = memo(function EdgeGlowLayerInner(
  { path, width, glow, cap, reduced }: EdgeGlowLayerProps,
): ReactElement | null {
  if (reduced || glow.radius <= 0) return null;
  return (
    <g data-edge-layer="glow" className="pointer-events-none" aria-hidden="true">
      <path d={path} fill="none" stroke={glow.color} strokeWidth={round2(width + glow.radius * 1.25)} strokeOpacity={0.22} strokeLinecap={cap} strokeLinejoin="round" />
      <path d={path} fill="none" stroke={glow.color} strokeWidth={round2(width + glow.radius * 0.55)} strokeOpacity={0.4} strokeLinecap={cap} strokeLinejoin="round" />
    </g>
  );
});

/** Outer casing path rendered directly behind the main edge stroke (e.g. faceplate cables). */
export const EdgeCasingLayer: ComponentType<EdgeCasingLayerProps> = memo(function EdgeCasingLayerInner(
  { path, casing, cap, crisp }: EdgeCasingLayerProps,
): ReactElement | null {
  if (casing.width <= 0) return null;
  return (
    <path
      d={path} fill="none" stroke={casing.color} strokeWidth={casing.width} strokeLinecap={cap} strokeLinejoin="round"
      {...(crisp ? { shapeRendering: 'crispEdges' as const } : {})} data-edge-layer="casing" className="pointer-events-none" aria-hidden="true"
    />
  );
});

/** Subtle seeded graphite over-stroke for `sketch` edges when `pressure > 0`. */
export const EdgeSketchPressureLayer: ComponentType<EdgeSketchPressureLayerProps> = memo(function EdgeSketchPressureLayerInner(
  { path, color, width, pressure, cap }: EdgeSketchPressureLayerProps,
): ReactElement | null {
  if (pressure <= 0) return null;
  const clamped = Math.min(1, Math.max(0, pressure));
  return (
    <path
      d={path} fill="none" stroke={color} strokeWidth={round2(Math.max(0.6, width * (0.35 + clamped * 0.35)))}
      strokeOpacity={round2(Math.min(0.42, 0.14 + clamped * 0.24))} strokeLinecap={cap} strokeLinejoin="round"
      data-edge-layer="sketch-pressure" className="pointer-events-none" aria-hidden="true"
    />
  );
});

/** Plain hit-testing path so selecting and reconnecting behave identically for curved/sketched edges. */
export const EdgeInteractionLayer: ComponentType<EdgeInteractionLayerProps> = memo(function EdgeInteractionLayerInner(
  { path, interactionWidth }: EdgeInteractionLayerProps,
): ReactElement | null {
  const width = interactionWidth ?? DEFAULT_EDGE_INTERACTION_WIDTH;
  if (width <= 0) return null;
  return <path d={path} fill="none" strokeOpacity={0} strokeWidth={width} data-edge-layer="interaction" className="react-flow__edge-interaction" />;
});
