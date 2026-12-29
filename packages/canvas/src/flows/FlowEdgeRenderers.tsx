import { memo, useMemo } from 'react';
import type { ComponentType, CSSProperties, ReactElement } from 'react';
import { THEME_EDGE_STATE_ORDER, THEME_PART_KINDS } from '@prometheon/contracts';
import type {
  EdgeInteraction, EdgeKind, FlowEdge, FlowTalkLineDef, TalkDirection, ThemeEdgeKind, ThemeEdgeState,
} from '@prometheon/contracts';
import {
  BaseEdge, EdgeLabelRenderer, getBezierPath, getSimpleBezierPath, getSmoothStepPath, getStraightPath, useStore,
} from '@xyflow/react';
import type { Edge, EdgeProps, EdgeTypes, Position } from '@xyflow/react';
import { Icon, part, useEffectsLevel, useThemeSlot } from '@prometheon/ui';
import { cablePath, sketchPath, sketchPressurePath } from './edgePaths';
import {
  EdgeArrowMarkerDef, EdgeCasingLayer, EdgeGlowLayer, EdgeInteractionLayer, EdgeSketchPressureLayer, edgeArrowMarkerId, edgeArrowMarkerUrl,
} from './EdgeDefs';
import { BASE_GRAPH_SKIN, edgeArrowSize, marchRepeat, resolveEdgeStatePaint, useGraphSkin } from './graphSkin';
import type { GraphEdgePathSpec, GraphResolvedEdgePaint, GraphSkin } from './graphSkin';
import { LoopBackEdge } from './LoopBackEdge';

export interface FlowEdgeRenderData extends Record<string, unknown> {
  readonly edgeKind?: EdgeKind | undefined;
  readonly interaction?: EdgeInteraction | null | undefined;
  readonly when?: string | null | undefined;
  readonly isDefault?: boolean | undefined;
  readonly fanOut?: boolean | undefined;
  readonly talkDirection?: TalkDirection | null | undefined;
  readonly isTalkLine?: boolean | undefined;
  readonly consultActive?: boolean | undefined;
  readonly themeEdgeKind?: ThemeEdgeKind | undefined;
  readonly edgeStates?: readonly ThemeEdgeState[] | undefined;
}

export interface FlowEdgePresentation {
  readonly isConditional: boolean;
  readonly conditionLabel: string | null;
  readonly isDefault: boolean;
  readonly isFanOut: boolean;
  readonly isTalkLine: boolean;
  readonly talkDirection: TalkDirection;
  readonly talkIndicator: '→' | '↔' | null;
  readonly strokeColor: string;
  readonly strokeDasharray: string | undefined;
}

export interface FlowEdgeLabelPillProps {
  readonly edgeId: string;
  readonly presentation: FlowEdgePresentation;
}

type EdgeCssStyle = CSSProperties & { '--pm-edge-march-repeat'?: string; '--pm-edge-march-period'?: string };

interface SkinnedPathInput {
  readonly sourceX: number; readonly sourceY: number; readonly sourcePosition: Position;
  readonly targetX: number; readonly targetY: number; readonly targetPosition: Position;
  readonly borderRadius?: number | undefined; readonly offset?: number | undefined;
  readonly stepPosition?: number | undefined; readonly curvature?: number | undefined;
}

const VALID_EDGE_KINDS = new Map<string, ThemeEdgeKind>(THEME_PART_KINDS['edge-label'].map((k) => [k, k]));
const VALID_EDGE_STATES = new Map<string, ThemeEdgeState>(THEME_EDGE_STATE_ORDER.map((s) => [s, s]));

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

function readEdgeStates(value: unknown): readonly ThemeEdgeState[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => {
    const valid = typeof item === 'string' ? VALID_EDGE_STATES.get(item) : undefined;
    return valid !== undefined ? [valid] : [];
  });
}

function readPathOptions(raw: unknown): { readonly borderRadius?: number; readonly offset?: number; readonly stepPosition?: number; readonly curvature?: number } {
  if (!isRecord(raw)) return {};
  return {
    ...(typeof raw['borderRadius'] === 'number' ? { borderRadius: raw['borderRadius'] } : {}),
    ...(typeof raw['offset'] === 'number' ? { offset: raw['offset'] } : {}),
    ...(typeof raw['stepPosition'] === 'number' ? { stepPosition: raw['stepPosition'] } : {}),
    ...(typeof raw['curvature'] === 'number' ? { curvature: raw['curvature'] } : {}),
  };
}

export function extractFlowEdgeRenderData(data: unknown): FlowEdgeRenderData {
  if (!isRecord(data)) return {};
  const rawKind = data['edgeKind'];
  const rawInt = data['interaction'];
  const rawDir = data['talkDirection'];
  const themeEdgeKind = typeof data['themeEdgeKind'] === 'string' ? VALID_EDGE_KINDS.get(data['themeEdgeKind']) : undefined;
  const edgeStates = readEdgeStates(data['edgeStates']);
  return {
    edgeKind: rawKind === 'Forward' || rawKind === 'LoopBack' ? rawKind : undefined,
    interaction:
      rawInt === null || rawInt === 'OutputHandoff' || rawInt === 'Conversation' || rawInt === 'NextRound'
        ? rawInt
        : undefined,
    when: typeof data['when'] === 'string' ? data['when'] : null,
    isDefault: data['isDefault'] === true,
    fanOut: data['fanOut'] === true,
    talkDirection: rawDir === null || rawDir === 'one_way' || rawDir === 'two_way' ? rawDir : undefined,
    isTalkLine: data['isTalkLine'] === true,
    consultActive: data['consultActive'] === true,
    themeEdgeKind,
    ...(edgeStates.length > 0 ? { edgeStates } : {}),
  };
}

/** Maps an xyflow edge's metadata onto one of the 11 contract edge kinds. */
export function resolveEdgeKindForRender(
  params: {
    readonly id: string; readonly data?: unknown; readonly sourceHandleId?: string | null | undefined;
    readonly targetHandleId?: string | null | undefined; readonly isInternalLoopZ?: boolean | undefined;
  },
  fallback: ThemeEdgeKind = 'handoff',
): ThemeEdgeKind {
  const rd = extractFlowEdgeRenderData(params.data);
  if (rd.themeEdgeKind !== undefined) return rd.themeEdgeKind;
  if (params.sourceHandleId === 'router-out') return 'router-on';
  if (params.targetHandleId === 'router-feedback') return 'router-back';
  if (rd.isTalkLine === true || rd.interaction === 'Conversation') return 'talk';
  if (rd.interaction === 'NextRound' || params.id === 'edge-loop-next-round') return 'next-round';
  if (rd.edgeKind === 'LoopBack') return 'loop';
  if (rd.isDefault === true) return 'conditional-default';
  if (rd.when !== undefined && rd.when !== null && rd.when.trim().length > 0) return 'conditional';
  if (params.id.startsWith('nested-in-')) return 'internal';
  if (params.id.startsWith('nested-out-')) return 'handoff';
  if (params.id.startsWith('__visual_') || params.id.startsWith('edge-graph-')) return 'step-order';
  if (rd.edgeKind === 'Forward') return params.isInternalLoopZ === true ? 'internal' : 'handoff';
  return fallback;
}

/** Computes the plain SVG path and label midpoint (hit-test path; cable/sketch visuals use edgePaths.ts). */
export function buildSkinnedEdgePath(
  pathSpec: GraphEdgePathSpec,
  input: SkinnedPathInput,
): readonly [string, number, number] {
  const { sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, borderRadius, offset, stepPosition, curvature } = input;
  const base = { sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition };
  const bezier = (): readonly [string, number, number] => {
    const [p, x, y] = getBezierPath({ ...base, ...(curvature !== undefined ? { curvature } : {}) });
    return [p, x, y];
  };
  const step = (r?: number): readonly [string, number, number] => {
    const [p, x, y] = getSmoothStepPath({
      ...base, ...(r !== undefined ? { borderRadius: r } : {}),
      ...(offset !== undefined ? { offset } : {}), ...(stepPosition !== undefined ? { stepPosition } : {}),
    });
    return [p, x, y];
  };
  switch (pathSpec.kind) {
    case 'step': return step(borderRadius ?? pathSpec.radius);
    case 'smooth': { const [p, x, y] = getSimpleBezierPath(base); return [p, x, y]; }
    case 'bezier':
    case 'cable': return bezier();
    case 'straight': { const [p, x, y] = getStraightPath({ sourceX, sourceY, targetX, targetY }); return [p, x, y]; }
    case 'sketch': return pathSpec.base === 'bezier' ? bezier() : step(borderRadius);
    default: return pathSpec satisfies never;
  }
}

export interface ResolvedVisualPaths {
  readonly visualPath: string;
  readonly hitPath: string;
  readonly labelX: number;
  readonly labelY: number;
  readonly pressurePath?: string;
}

/** Builds plain hit-test path plus themed visual path (`cable` sag or seeded `sketch` wobble). */
export function buildVisualEdgePaths(
  pathSpec: GraphEdgePathSpec,
  input: SkinnedPathInput,
  edgeId: string,
): ResolvedVisualPaths {
  const [hitPath, plainLabelX, plainLabelY] = buildSkinnedEdgePath(pathSpec, input);
  if (pathSpec.kind === 'cable') {
    const [visualPath, labelX, labelY] = cablePath(input, { sag: pathSpec.sag, perDx: pathSpec.perDx });
    return { visualPath, hitPath, labelX, labelY };
  }
  if (pathSpec.kind === 'sketch') {
    const visualPath = sketchPath(hitPath, edgeId, pathSpec);
    const pressurePath = sketchPressurePath(hitPath, edgeId, pathSpec);
    return {
      visualPath, hitPath, labelX: plainLabelX, labelY: plainLabelY,
      ...(pressurePath !== undefined ? { pressurePath } : {}),
    };
  }
  return { visualPath: hitPath, hitPath, labelX: plainLabelX, labelY: plainLabelY };
}

export function resolveFlowEdgePresentation(
  edge: Pick<FlowEdge, 'kind' | 'interaction' | 'when' | 'is_default' | 'fan_out'> & {
    readonly talkDirection?: TalkDirection | null;
    readonly selected?: boolean;
  },
  skin: GraphSkin = BASE_GRAPH_SKIN,
): FlowEdgePresentation {
  const { color, dash } = skin.edges.drawn;
  const trimmedWhen = edge.when?.trim() ?? '';
  const isDefault = edge.is_default === true;
  const isConditional = trimmedWhen.length > 0 || isDefault;
  const conditionLabel = trimmedWhen.length > 0 ? trimmedWhen : isDefault ? 'default' : null;
  const isFanOut = edge.fan_out === true;
  const isTalkLine = edge.interaction === 'Conversation';
  const talkDirection: TalkDirection = edge.talkDirection ?? 'one_way';
  const talkIndicator: '→' | '↔' | null = isTalkLine ? (talkDirection === 'two_way' ? '↔' : '→') : null;
  const strokeColor = isTalkLine
    ? color.talk
    : edge.kind === 'LoopBack' || isDefault
      ? color.warn
      : edge.selected === true
        ? color.selected
        : color.idle;
  const strokeDasharray = isTalkLine ? dash.talk : isConditional || edge.kind === 'LoopBack' ? dash.conditional : undefined;
  return {
    isConditional,
    conditionLabel,
    isDefault,
    isFanOut,
    isTalkLine,
    talkDirection,
    talkIndicator,
    strokeColor,
    strokeDasharray,
  };
}

export function resolveTalkLinePresentation(
  talkLine: FlowTalkLineDef,
  skin: GraphSkin = BASE_GRAPH_SKIN,
): FlowEdgePresentation {
  const talkDirection: TalkDirection = talkLine.direction ?? 'one_way';
  return {
    isConditional: false,
    conditionLabel: null,
    isDefault: false,
    isFanOut: false,
    isTalkLine: true,
    talkDirection,
    talkIndicator: talkDirection === 'two_way' ? '↔' : '→',
    strokeColor: skin.edges.drawn.color.talk,
    strokeDasharray: skin.edges.drawn.dash.talk,
  };
}

export function buildFlowEdgeRenderData(
  edge: FlowEdge,
  talkDirection?: TalkDirection | null,
): FlowEdgeRenderData {
  return {
    edgeKind: edge.kind,
    interaction: edge.interaction ?? null,
    when: edge.when ?? null,
    isDefault: edge.is_default === true,
    fanOut: edge.fan_out === true,
    talkDirection: talkDirection ?? null,
  };
}

export function FlowEdgeLabelPills(props: FlowEdgeLabelPillProps): ReactElement | null {
  const { edgeId, presentation } = props;
  if (presentation.conditionLabel === null && !presentation.isFanOut && presentation.talkIndicator === null) {
    return null;
  }
  return (
    <div data-testid={`edge-pills-${edgeId}`} className="pointer-events-none flex items-center gap-1">
      {presentation.conditionLabel !== null ? (
        <span
          {...part('edge-label', { kind: 'conditional' })}
          data-testid={`edge-condition-pill-${edgeId}`}
          className="inline-flex items-center rounded-md border border-border bg-popover/95 px-1.5 py-0.5 font-mono text-2xs font-medium leading-none text-foreground shadow-xs backdrop-blur-sm"
        >
          {presentation.conditionLabel}
        </span>
      ) : null}
      {presentation.isFanOut ? (
        <span
          {...part('edge-label', { kind: 'handoff' })}
          data-testid={`edge-fan-out-pill-${edgeId}`}
          className="inline-flex items-center gap-1 rounded-md border border-border bg-popover/95 px-1.5 py-0.5 text-2xs font-medium leading-none text-foreground shadow-xs backdrop-blur-sm"
        >
          <Icon name="layers" className="h-3 w-3 shrink-0 text-status-accent" aria-hidden="true" />
          <span>Fan-out · Cards</span>
        </span>
      ) : null}
      {presentation.talkIndicator !== null ? (
        <span
          {...part('edge-label', { kind: 'talk' })}
          data-testid={`edge-talk-pill-${edgeId}`}
          data-talk-direction={presentation.talkDirection}
          className="inline-flex items-center gap-1 rounded-md border border-status-accent/45 bg-popover/95 px-1.5 py-0.5 font-mono text-2xs font-semibold leading-none text-status-accent shadow-xs backdrop-blur-sm"
        >
          <span>{presentation.talkIndicator}</span>
          <span>Talk</span>
        </span>
      ) : null}
    </div>
  );
}

function collectActiveStates(dataStates: readonly ThemeEdgeState[] | undefined, selected: boolean | undefined, isExecuting: boolean): readonly ThemeEdgeState[] {
  const states: ThemeEdgeState[] = dataStates !== undefined ? [...dataStates] : [];
  if (selected === true && !states.includes('selected')) states.push('selected');
  if (isExecuting && !states.includes('running')) states.push('running');
  return states;
}

function buildEdgeStyleAndClass(
  baseStyle: CSSProperties | undefined, skin: GraphSkin, kind: ThemeEdgeKind,
  activeStates: readonly ThemeEdgeState[], isExecuting: boolean, effectsLevel: 'full' | 'reduced', forceResolvedPaint: boolean,
): { readonly style: EdgeCssStyle; readonly className?: string; readonly resolved: GraphResolvedEdgePaint } {
  const resolved = resolveEdgeStatePaint(skin, kind, activeStates);
  const merged: EdgeCssStyle = { ...(baseStyle ?? {}) };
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

function isEndTargetEdge(id: string, targetHandleId: string | null | undefined): boolean {
  return targetHandleId === 'visual-end-in' || id.endsWith('-graph-end');
}

function resolveArrowEnd(
  edgeId: string,
  targetHandleId: string | null | undefined,
  skin: GraphSkin,
  kind: ThemeEdgeKind,
  resolved: GraphResolvedEdgePaint,
  finalStyle: EdgeCssStyle,
  incomingMarkerEnd: string | undefined,
): { readonly markerEnd: string | undefined; readonly markerDef: ReactElement | null } {
  const shape = resolved.arrow.shape;
  if (shape === 'none') return { markerEnd: undefined, markerDef: null };
  if (shape === 'triangle') return { markerEnd: incomingMarkerEnd, markerDef: null };
  const markerId = edgeArrowMarkerId(edgeId, shape);
  const endColor = isEndTargetEdge(edgeId, targetHandleId) ? resolved.arrow.endColor : undefined;
  const fallbackColor = typeof finalStyle.stroke === 'string' ? finalStyle.stroke : resolved.color;
  const color = endColor ?? resolved.arrow.color ?? fallbackColor;
  const size = edgeArrowSize(skin, kind);
  return {
    markerEnd: edgeArrowMarkerUrl(markerId),
    markerDef: <EdgeArrowMarkerDef id={markerId} edgeId={edgeId} shape={shape} color={color} size={size} />,
  };
}

function useMemoizedVisualPaths(
  pathSpec: GraphEdgePathSpec,
  input: SkinnedPathInput,
  edgeId: string,
  enabled: boolean = true,
): ResolvedVisualPaths | null {
  const { sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, borderRadius, offset, stepPosition, curvature } = input;
  return useMemo(
    () => (enabled ? buildVisualEdgePaths(pathSpec, { sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, borderRadius, offset, stepPosition, curvature }, edgeId) : null),
    [enabled, pathSpec, sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, borderRadius, offset, stepPosition, curvature, edgeId],
  );
}

function useEdgeStoreFlags(id: string): { readonly isExecuting: boolean; readonly isInternalLoopZ: boolean } {
  const isExecuting = useStore((s) => s.edgeLookup.get(id)?.className?.includes('prometheon-edge-executing') === true);
  const isInternalLoopZ = useStore((s) => s.edgeLookup.get(id)?.zIndex === 20);
  return { isExecuting, isInternalLoopZ };
}

function useSemanticFlowEdge(
  props: EdgeProps<Edge<FlowEdgeRenderData>>,
  mode: 'conditional' | 'talk',
): ReactElement {
  const skin = useGraphSkin();
  const effectsLevel = useEffectsLevel();
  const { isExecuting } = useEdgeStoreFlags(props.id);
  const { drawn } = skin.edges;
  const { id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, style, markerEnd, markerStart, selected, data, interactionWidth, targetHandleId } = props;
  const renderData = extractFlowEdgeRenderData(data);
  const presentation = resolveFlowEdgePresentation({
    kind: renderData.edgeKind ?? 'Forward',
    interaction: mode === 'talk' ? 'Conversation' : (renderData.interaction ?? null),
    when: mode === 'talk' ? null : (renderData.when ?? null),
    is_default: mode === 'talk' ? false : (renderData.isDefault ?? false),
    fan_out: mode === 'talk' ? false : (renderData.fanOut ?? false),
    talkDirection: renderData.talkDirection ?? (mode === 'talk' ? 'one_way' : null),
    ...(selected !== undefined ? { selected } : {}),
  }, skin);
  const kind: ThemeEdgeKind = mode === 'talk' ? 'talk' : presentation.isDefault ? 'conditional-default' : 'conditional';
  const pathSpec: GraphEdgePathSpec = skin.isBuiltin && mode === 'talk' ? { kind: 'bezier' } : skin.edgeKinds[kind].path;
  const opts = readPathOptions(props.pathOptions);
  const paths = useMemoizedVisualPaths(pathSpec, { sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, ...opts }, id);
  const fanOutPaths = useMemoizedVisualPaths(
    pathSpec,
    { sourceX, sourceY: sourceY + 4, sourcePosition, targetX, targetY: targetY + 4, targetPosition, ...opts },
    `${id}:echo`,
    presentation.isFanOut,
  );
  if (paths === null) return <></>;
  const mergedStyle: CSSProperties = {
    ...(style ?? {}),
    stroke: presentation.strokeColor,
    strokeWidth: selected === true ? drawn.width.selected : drawn.width.idle,
    ...(presentation.strokeDasharray !== undefined ? { strokeDasharray: presentation.strokeDasharray } : {}),
  };
  const { style: finalStyle, className, resolved } = buildEdgeStyleAndClass(
    mergedStyle, skin, kind, collectActiveStates(renderData.edgeStates, selected, isExecuting), isExecuting, effectsLevel, !skin.isBuiltin,
  );
  const arrow = resolveArrowEnd(id, targetHandleId, skin, kind, resolved, finalStyle, markerEnd);
  const useCustomHitPath = paths.visualPath !== paths.hitPath;
  const strokeColor = typeof finalStyle.stroke === 'string' ? finalStyle.stroke : presentation.strokeColor;
  const pressure = pathSpec.kind === 'sketch' && resolved.dash === undefined ? pathSpec.pressure : 0;
  const baseInteractionProp = useCustomHitPath ? { interactionWidth: 0 } : interactionWidth !== undefined ? { interactionWidth } : {};

  return (
    <>
      {arrow.markerDef}
      {resolved.glow !== undefined ? (
        <EdgeGlowLayer path={paths.visualPath} width={resolved.width} glow={resolved.glow} cap={resolved.cap} reduced={effectsLevel === 'reduced'} />
      ) : null}
      {resolved.casing !== undefined ? (
        <EdgeCasingLayer path={paths.visualPath} casing={resolved.casing} cap={resolved.cap} crisp={resolved.crisp} />
      ) : null}
      {presentation.isFanOut && fanOutPaths !== null && fanOutPaths.visualPath.length > 0 ? (
        <path
          d={fanOutPaths.visualPath}
          fill="none"
          stroke={strokeColor}
          strokeWidth={drawn.echo.width}
          strokeOpacity={drawn.echo.opacity}
          {...(typeof finalStyle.strokeDasharray === 'string' ? { strokeDasharray: finalStyle.strokeDasharray } : {})}
          className="react-flow__edge-path pointer-events-none"
        />
      ) : null}
      <BaseEdge
        id={id}
        path={paths.visualPath}
        style={finalStyle}
        {...(className !== undefined ? { className } : {})}
        {...baseInteractionProp}
        {...(markerStart !== undefined ? { markerStart } : {})}
        {...(arrow.markerEnd !== undefined ? { markerEnd: arrow.markerEnd } : {})}
      />
      {paths.pressurePath !== undefined && pressure > 0 ? (
        <EdgeSketchPressureLayer path={paths.pressurePath} color={strokeColor} width={resolved.width} pressure={pressure} cap={resolved.cap} />
      ) : null}
      {useCustomHitPath ? <EdgeInteractionLayer path={paths.hitPath} interactionWidth={interactionWidth} /> : null}
      <EdgeLabelRenderer>
        <div
          style={{ position: 'absolute', transform: `translate(-50%, -50%) translate(${String(paths.labelX)}px, ${String(paths.labelY)}px)` }}
          className="nodrag nopan pointer-events-none"
        >
          <FlowEdgeLabelPills edgeId={id} presentation={presentation} />
        </div>
      </EdgeLabelRenderer>
    </>
  );
}

function useSkinnedStandardEdge(props: EdgeProps<Edge<FlowEdgeRenderData>>, variant: 'smoothstep' | 'default'): ReactElement {
  const skin = useGraphSkin();
  const effectsLevel = useEffectsLevel();
  const { isExecuting, isInternalLoopZ } = useEdgeStoreFlags(props.id);
  const { id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, label, labelStyle, labelShowBg, labelBgStyle, labelBgPadding, labelBgBorderRadius, style, markerEnd, markerStart, interactionWidth, selected, data, sourceHandleId, targetHandleId } = props;
  const kind = resolveEdgeKindForRender({ id, data, sourceHandleId, targetHandleId, isInternalLoopZ }, 'handoff');
  const pathSpec: GraphEdgePathSpec = variant === 'default' && skin.isBuiltin ? { kind: 'bezier' } : skin.edgeKinds[kind].path;
  const paths = useMemoizedVisualPaths(pathSpec, { sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition, ...readPathOptions(props.pathOptions) }, id);
  if (paths === null) return <></>;
  const rd = extractFlowEdgeRenderData(data);
  const { style: finalStyle, className, resolved } = buildEdgeStyleAndClass(
    style, skin, kind, collectActiveStates(rd.edgeStates, selected === true || rd.consultActive === true, isExecuting), isExecuting, effectsLevel, false,
  );
  const arrow = resolveArrowEnd(id, targetHandleId, skin, kind, resolved, finalStyle, markerEnd);
  const useCustomHitPath = paths.visualPath !== paths.hitPath;
  const hasLayers = resolved.glow !== undefined || resolved.casing !== undefined || paths.pressurePath !== undefined || arrow.markerDef !== null || useCustomHitPath;
  const strokeColor = typeof finalStyle.stroke === 'string' ? finalStyle.stroke : resolved.color;
  const pressure = pathSpec.kind === 'sketch' && resolved.dash === undefined ? pathSpec.pressure : 0;
  const baseInteractionProp = useCustomHitPath ? { interactionWidth: 0 } : interactionWidth !== undefined ? { interactionWidth } : {};

  const baseEdge = (
    <BaseEdge
      id={id} path={paths.visualPath} labelX={paths.labelX} labelY={paths.labelY} label={label} style={finalStyle}
      {...(labelStyle !== undefined ? { labelStyle } : {})} {...(labelShowBg !== undefined ? { labelShowBg } : {})}
      {...(labelBgStyle !== undefined ? { labelBgStyle } : {})} {...(labelBgPadding !== undefined ? { labelBgPadding } : {})}
      {...(labelBgBorderRadius !== undefined ? { labelBgBorderRadius } : {})} {...(className !== undefined ? { className } : {})}
      {...baseInteractionProp} {...(markerStart !== undefined ? { markerStart } : {})}
      {...(arrow.markerEnd !== undefined ? { markerEnd: arrow.markerEnd } : {})}
    />
  );

  if (!hasLayers) return baseEdge;

  return (
    <>
      {arrow.markerDef}
      {resolved.glow !== undefined ? (
        <EdgeGlowLayer path={paths.visualPath} width={resolved.width} glow={resolved.glow} cap={resolved.cap} reduced={effectsLevel === 'reduced'} />
      ) : null}
      {resolved.casing !== undefined ? (
        <EdgeCasingLayer path={paths.visualPath} casing={resolved.casing} cap={resolved.cap} crisp={resolved.crisp} />
      ) : null}
      {baseEdge}
      {paths.pressurePath !== undefined && pressure > 0 ? (
        <EdgeSketchPressureLayer path={paths.pressurePath} color={strokeColor} width={resolved.width} pressure={pressure} cap={resolved.cap} />
      ) : null}
      {useCustomHitPath ? <EdgeInteractionLayer path={paths.hitPath} interactionWidth={interactionWidth} /> : null}
    </>
  );
}

export const ConditionalFlowEdge: ComponentType<EdgeProps<Edge<FlowEdgeRenderData>>> = memo(
  function ConditionalFlowEdgeInner(props: EdgeProps<Edge<FlowEdgeRenderData>>): ReactElement {
    return useSemanticFlowEdge(props, 'conditional');
  },
);

export const TalkLineFlowEdge: ComponentType<EdgeProps<Edge<FlowEdgeRenderData>>> = memo(
  function TalkLineFlowEdgeInner(props: EdgeProps<Edge<FlowEdgeRenderData>>): ReactElement {
    return useSemanticFlowEdge(props, 'talk');
  },
);

function isLoopBackEdgeProps(props: EdgeProps<Edge<FlowEdgeRenderData>>): boolean {
  const kind = resolveEdgeKindForRender(
    { id: props.id, data: props.data, sourceHandleId: props.sourceHandleId, targetHandleId: props.targetHandleId },
    'handoff',
  );
  return kind === 'loop' || kind === 'router-back' || kind === 'next-round';
}

function SkinnedSmoothStepEdgeBody(props: EdgeProps<Edge<FlowEdgeRenderData>>): ReactElement {
  return useSkinnedStandardEdge(props, 'smoothstep');
}

export const SkinnedSmoothStepEdge: ComponentType<EdgeProps<Edge<FlowEdgeRenderData>>> = memo(
  function SkinnedSmoothStepEdgeInner(props: EdgeProps<Edge<FlowEdgeRenderData>>): ReactElement {
    const loopRoute = useThemeSlot('graph.loop.route');
    if (loopRoute === 'under' && isLoopBackEdgeProps(props)) {
      return <LoopBackEdge {...props} />;
    }
    return <SkinnedSmoothStepEdgeBody {...props} />;
  },
);

export const SkinnedDefaultEdge: ComponentType<EdgeProps<Edge<FlowEdgeRenderData>>> = memo(
  function SkinnedDefaultEdgeInner(props: EdgeProps<Edge<FlowEdgeRenderData>>): ReactElement {
    return useSkinnedStandardEdge(props, 'default');
  },
);

export const FLOW_EDGE_RENDERERS: EdgeTypes = {
  'prometheon-loop-back': LoopBackEdge,
  'prometheon-conditional': ConditionalFlowEdge,
  'prometheon-talk-line': TalkLineFlowEdge,
  smoothstep: SkinnedSmoothStepEdge,
  default: SkinnedDefaultEdge,
};
