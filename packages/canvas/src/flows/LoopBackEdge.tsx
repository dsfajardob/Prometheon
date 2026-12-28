/**
 * Loop-back edge renderer (GRAPH-06):
 * - When `graph.loop.route` is `'direct'` (default), renders today's short return rail.
 * - When `graph.loop.route` is `'under'`, routes the edge strictly below the lowest node of its
 *   loop via `routeLoopUnderNodes`, applies GRAPH-08 glow/casing/sketch/arrowhead layers, keeps the
 *   plain orthogonal path for hit testing, and renders any label as `part('edge-label')` on the
 *   long horizontal bottom stretch.
 */
import { memo, useMemo } from 'react';
import type { CSSProperties, NamedExoticComponent, ReactElement } from 'react';
import { BaseEdge, EdgeLabelRenderer, useStore } from '@xyflow/react';
import type { Edge, EdgeProps } from '@xyflow/react';
import { cn, part, useEffectsLevel, useThemeSlot } from '@prometheon/ui';
import { THEME_EDGE_STATE_ORDER } from '@prometheon/contracts';
import type { ThemeEdgeState } from '@prometheon/contracts';
import { sketchPath, sketchPressurePath } from './edgePaths';
import {
  EdgeArrowMarkerDef,
  EdgeCasingLayer,
  EdgeGlowLayer,
  EdgeInteractionLayer,
  EdgeSketchPressureLayer,
  edgeArrowMarkerId,
  edgeArrowMarkerUrl,
} from './EdgeDefs';
import { edgeArrowSize, marchRepeat, resolveEdgeStatePaint, useGraphSkin } from './graphSkin';
import type { GraphResolvedEdgePaint, GraphSkin } from './graphSkin';
import { directLoopBackPath, parseLoopNodeBoxes, routeLoopUnderNodes, serializeLoopNodeBoxes } from './loopRoute';

type LoopEdgeStyle = CSSProperties & { '--pm-edge-march-repeat'?: string; '--pm-edge-march-period'?: string };
type LoopEdgeKind = 'loop' | 'router-back' | 'next-round';

const VALID_STATES = new Map<string, ThemeEdgeState>(THEME_EDGE_STATE_ORDER.map((s) => [s, s]));

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

function readReturnRailY(data: unknown): number | undefined {
  if (!isRecord(data)) return undefined;
  const raw = data['returnRailY'];
  return typeof raw === 'number' && Number.isFinite(raw) ? raw : undefined;
}

function readLoopEdgeKind(edgeId: string, data: unknown, targetHandleId: string | null | undefined): LoopEdgeKind {
  if (isRecord(data)) {
    const raw = data['themeEdgeKind'];
    if (raw === 'loop' || raw === 'router-back' || raw === 'next-round') return raw;
  }
  if (targetHandleId === 'router-feedback') return 'router-back';
  if ((isRecord(data) && data['interaction'] === 'NextRound') || edgeId === 'edge-loop-next-round') return 'next-round';
  return 'loop';
}

function collectLoopStates(data: unknown, selected: boolean | undefined, isExecuting: boolean): readonly ThemeEdgeState[] {
  const states: ThemeEdgeState[] = [];
  if (isRecord(data) && Array.isArray(data['edgeStates'])) {
    for (const item of data['edgeStates']) {
      const valid = typeof item === 'string' ? VALID_STATES.get(item) : undefined;
      if (valid !== undefined) states.push(valid);
    }
  }
  if (selected === true && !states.includes('selected')) states.push('selected');
  if (isExecuting && !states.includes('running')) states.push('running');
  return states;
}

function buildLoopStyleAndClass(
  baseStyle: CSSProperties | undefined,
  skin: GraphSkin,
  kind: LoopEdgeKind,
  activeStates: readonly ThemeEdgeState[],
  isExecuting: boolean,
  effectsLevel: 'full' | 'reduced',
  forceResolvedPaint: boolean,
): { readonly style: LoopEdgeStyle; readonly className?: string; readonly resolved: GraphResolvedEdgePaint } {
  const resolved = resolveEdgeStatePaint(skin, kind, activeStates);
  const merged: LoopEdgeStyle = { ...(baseStyle ?? {}) };
  if (forceResolvedPaint || isExecuting || baseStyle?.stroke === undefined) {
    merged.stroke = resolved.color;
    merged.strokeWidth = resolved.width;
    if (resolved.opacity < 1) merged.strokeOpacity = resolved.opacity; else delete merged.strokeOpacity;
    if (resolved.dash !== undefined) merged.strokeDasharray = resolved.dash; else delete merged.strokeDasharray;
  }
  if (resolved.cap !== 'butt') merged.strokeLinecap = resolved.cap; else if (forceResolvedPaint || isExecuting) delete merged.strokeLinecap;
  if (resolved.crisp) merged.shapeRendering = 'crispEdges'; else if (forceResolvedPaint || isExecuting) delete merged.shapeRendering;
  const repeat = marchRepeat(resolved.dashNumbers);
  let className: string | undefined;
  if (resolved.march !== 'none' && repeat > 0 && effectsLevel !== 'reduced') {
    merged['--pm-edge-march-repeat'] = String(repeat);
    merged['--pm-edge-march-period'] = `${String(resolved.march)}ms`;
    className = 'prometheon-edge-marching';
  } else if (isExecuting) {
    className = 'prometheon-edge-still';
  }
  return { style: merged, ...(className !== undefined ? { className } : {}), resolved };
}

function resolveLoopArrow(
  edgeId: string,
  skin: GraphSkin,
  kind: LoopEdgeKind,
  resolved: GraphResolvedEdgePaint,
  finalStyle: LoopEdgeStyle,
  incomingMarkerEnd: string | undefined,
): { readonly markerEnd: string | undefined; readonly markerDef: ReactElement | null } {
  const shape = resolved.arrow.shape;
  if (shape === 'none') return { markerEnd: undefined, markerDef: null };
  if (shape === 'triangle') return { markerEnd: incomingMarkerEnd, markerDef: null };
  const markerId = edgeArrowMarkerId(edgeId, shape);
  const fallbackColor = typeof finalStyle.stroke === 'string' ? finalStyle.stroke : resolved.color;
  const color = resolved.arrow.color ?? fallbackColor;
  const size = edgeArrowSize(skin, kind);
  return {
    markerEnd: edgeArrowMarkerUrl(markerId),
    markerDef: <EdgeArrowMarkerDef id={markerId} edgeId={edgeId} shape={shape} color={color} size={size} />,
  };
}

export interface LoopBackEdgeData extends Record<string, unknown> {
  readonly edgeKind?: string | undefined;
  readonly interaction?: string | null | undefined;
  readonly themeEdgeKind?: string | undefined;
  readonly returnRailY?: number | undefined;
  readonly edgeStates?: readonly ThemeEdgeState[] | undefined;
}

export const LoopBackEdge: NamedExoticComponent<EdgeProps<Edge<LoopBackEdgeData>>> = memo(function LoopBackEdgeInner(props: EdgeProps<Edge<LoopBackEdgeData>>): ReactElement {
  const {
    id, source, target, sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition,
    targetHandleId, style, markerEnd, markerStart, interactionWidth, selected, label, data,
  } = props;
  const route = useThemeSlot('graph.loop.route');
  const skin = useGraphSkin();
  const effectsLevel = useEffectsLevel();
  const isExecuting = useStore((s) => s.edgeLookup.get(id)?.className?.includes('prometheon-edge-executing') === true);
  const nodeBoxesKey = useStore((s) => (route === 'under' ? serializeLoopNodeBoxes(s.nodeLookup, source, target) : ''));

  const returnRailY = readReturnRailY(data);
  const kind = readLoopEdgeKind(id, data, targetHandleId);
  const pathSpec = skin.edgeKinds[kind].path;
  const radius =
    route === 'direct' && skin.isBuiltin
      ? skin.corners.loopRail
      : pathSpec.kind === 'step'
        ? pathSpec.radius
        : skin.corners.loopRail;

  const routed = useMemo(() => {
    if (route === 'under') {
      const boxes = parseLoopNodeBoxes(nodeBoxesKey);
      return routeLoopUnderNodes({ sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, nodeBoxes: boxes, returnRailY, radius });
    }
    return null;
  }, [route, nodeBoxesKey, sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, returnRailY, radius]);

  const hitPath = useMemo(
    () => routed?.path ?? directLoopBackPath({ sourceX, sourceY, targetX, targetY, returnRailY, radius }),
    [routed, sourceX, sourceY, targetX, targetY, returnRailY, radius],
  );

  const visualPaths = useMemo(() => {
    if (pathSpec.kind === 'sketch') {
      return { visualPath: sketchPath(hitPath, id, pathSpec), pressurePath: sketchPressurePath(hitPath, id, pathSpec) };
    }
    return { visualPath: hitPath, pressurePath: undefined };
  }, [hitPath, id, pathSpec]);

  if (route === 'direct' && skin.isBuiltin) {
    return (
      <BaseEdge
        id={id}
        path={hitPath}
        {...(style !== undefined ? { style } : {})}
        {...(markerEnd !== undefined ? { markerEnd } : {})}
      />
    );
  }

  const { style: finalStyle, className, resolved } = buildLoopStyleAndClass(
    style, skin, kind, collectLoopStates(data, selected, isExecuting), isExecuting, effectsLevel, !skin.isBuiltin,
  );
  const arrow = resolveLoopArrow(id, skin, kind, resolved, finalStyle, markerEnd);
  const useCustomHitPath = visualPaths.visualPath !== hitPath;
  const strokeColor = typeof finalStyle.stroke === 'string' ? finalStyle.stroke : resolved.color;
  const pressure = pathSpec.kind === 'sketch' && resolved.dash === undefined ? pathSpec.pressure : 0;
  const baseInteractionProp = useCustomHitPath ? { interactionWidth: 0 } : interactionWidth !== undefined ? { interactionWidth } : {};
  const hasLabel = route === 'under' && routed !== null && label !== undefined && label !== null && label !== '';

  const labelText = typeof label === 'string' || typeof label === 'number' ? String(label) : null;
  const labelToneClass = kind === 'next-round'
    ? (selected === true ? 'border-edge-active text-foreground' : 'border-border-strong text-muted-foreground')
    : (selected === true ? 'border-status-warning text-status-warning' : 'border-status-warning/60 text-status-warning');

  return (
    <g data-loop-route={route}>
      {hasLabel && labelText !== null ? <title>{labelText}</title> : null}
      {arrow.markerDef}
      {resolved.glow !== undefined ? (
        <EdgeGlowLayer path={visualPaths.visualPath} width={resolved.width} glow={resolved.glow} cap={resolved.cap} reduced={effectsLevel === 'reduced'} />
      ) : null}
      {resolved.casing !== undefined ? (
        <EdgeCasingLayer path={visualPaths.visualPath} casing={resolved.casing} cap={resolved.cap} crisp={resolved.crisp} />
      ) : null}
      <BaseEdge
        id={id}
        path={visualPaths.visualPath}
        style={finalStyle}
        {...(className !== undefined ? { className } : {})}
        {...baseInteractionProp}
        {...(markerStart !== undefined ? { markerStart } : {})}
        {...(arrow.markerEnd !== undefined ? { markerEnd: arrow.markerEnd } : {})}
      />
      {visualPaths.pressurePath !== undefined && pressure > 0 ? (
        <EdgeSketchPressureLayer path={visualPaths.pressurePath} color={strokeColor} width={resolved.width} pressure={pressure} cap={resolved.cap} />
      ) : null}
      {useCustomHitPath ? <EdgeInteractionLayer path={hitPath} interactionWidth={interactionWidth} /> : null}
      {hasLabel ? (
        <EdgeLabelRenderer>
          <div
            style={{ position: 'absolute', transform: `translate(-50%, -50%) translate(${String(routed.labelX)}px, ${String(routed.labelY)}px)` }}
            className="nodrag nopan pointer-events-none"
          >
            <span
              {...part('edge-label', { kind, ...(selected === true ? { state: 'selected' } : {}) })}
              data-testid={`edge-loop-label-${id}`}
              data-loop-route="under"
              className={cn(
                'inline-flex items-center rounded-sm border bg-popover/95 px-1.5 py-0.5 font-mono text-2xs font-semibold leading-none whitespace-nowrap shadow-2xs backdrop-blur-sm',
                labelToneClass,
              )}
            >
              {label}
            </span>
          </div>
        </EdgeLabelRenderer>
      ) : null}
    </g>
  );
});
