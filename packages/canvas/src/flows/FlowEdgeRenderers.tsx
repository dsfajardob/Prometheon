import { memo } from 'react';
import type { ComponentType, CSSProperties, ReactElement } from 'react';
import type {
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowTalkLineDef,
  TalkDirection,
} from '@prometheon/contracts';
import { BaseEdge, EdgeLabelRenderer, getBezierPath, getSmoothStepPath } from '@xyflow/react';
import type { Edge, EdgeProps, EdgeTypes } from '@xyflow/react';
import { Icon } from '@prometheon/ui';
import { BASE_GRAPH_SKIN, useGraphSkin } from './graphSkin';
import type { GraphSkin } from './graphSkin';

export interface FlowEdgeRenderData extends Record<string, unknown> {
  readonly edgeKind?: EdgeKind | undefined;
  readonly interaction?: EdgeInteraction | null | undefined;
  readonly when?: string | null | undefined;
  readonly isDefault?: boolean | undefined;
  readonly fanOut?: boolean | undefined;
  readonly talkDirection?: TalkDirection | null | undefined;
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function extractFlowEdgeRenderData(data: unknown): FlowEdgeRenderData {
  if (!isRecord(data)) return {};
  const rawKind = data['edgeKind'];
  const rawInt = data['interaction'];
  const rawDir = data['talkDirection'];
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
  };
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
          data-testid={`edge-condition-pill-${edgeId}`}
          className="inline-flex items-center rounded-md border border-border bg-popover/95 px-1.5 py-0.5 font-mono text-2xs font-medium leading-none text-foreground shadow-xs backdrop-blur-sm"
        >
          {presentation.conditionLabel}
        </span>
      ) : null}
      {presentation.isFanOut ? (
        <span
          data-testid={`edge-fan-out-pill-${edgeId}`}
          className="inline-flex items-center gap-1 rounded-md border border-border bg-popover/95 px-1.5 py-0.5 text-2xs font-medium leading-none text-foreground shadow-xs backdrop-blur-sm"
        >
          <Icon name="layers" className="h-3 w-3 shrink-0 text-status-accent" aria-hidden="true" />
          <span>Fan-out · Cards</span>
        </span>
      ) : null}
      {presentation.talkIndicator !== null ? (
        <span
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

function renderSemanticFlowEdge(
  props: EdgeProps<Edge<FlowEdgeRenderData>>,
  mode: 'conditional' | 'talk',
  skin: GraphSkin,
): ReactElement {
  const { drawn } = skin.edges;
  const { id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, style, markerEnd, markerStart, selected, data } = props;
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
  const pathBuilder = mode === 'talk' ? getBezierPath : getSmoothStepPath;
  const [edgePath, labelX, labelY] = pathBuilder({ sourceX, sourceY, sourcePosition, targetX, targetY, targetPosition });
  const [fanOutEchoPath] = presentation.isFanOut
    ? getSmoothStepPath({ sourceX, sourceY: sourceY + 4, sourcePosition, targetX, targetY: targetY + 4, targetPosition })
    : [''];
  const mergedStyle: CSSProperties = {
    ...(style ?? {}),
    stroke: presentation.strokeColor,
    strokeWidth: selected === true ? drawn.width.selected : drawn.width.idle,
    ...(presentation.strokeDasharray !== undefined ? { strokeDasharray: presentation.strokeDasharray } : {}),
  };

  return (
    <>
      {presentation.isFanOut && fanOutEchoPath.length > 0 ? (
        <path
          d={fanOutEchoPath}
          fill="none"
          stroke={presentation.strokeColor}
          strokeWidth={drawn.echo.width}
          strokeOpacity={drawn.echo.opacity}
          {...(presentation.strokeDasharray !== undefined ? { strokeDasharray: presentation.strokeDasharray } : {})}
          className="react-flow__edge-path pointer-events-none"
        />
      ) : null}
      <BaseEdge
        id={id}
        path={edgePath}
        style={mergedStyle}
        {...(markerStart !== undefined ? { markerStart } : {})}
        {...(markerEnd !== undefined ? { markerEnd } : {})}
      />
      <EdgeLabelRenderer>
        <div
          style={{ position: 'absolute', transform: `translate(-50%, -50%) translate(${String(labelX)}px, ${String(labelY)}px)` }}
          className="nodrag nopan pointer-events-none"
        >
          <FlowEdgeLabelPills edgeId={id} presentation={presentation} />
        </div>
      </EdgeLabelRenderer>
    </>
  );
}

export const ConditionalFlowEdge: ComponentType<EdgeProps<Edge<FlowEdgeRenderData>>> = memo(
  function ConditionalFlowEdgeInner(props: EdgeProps<Edge<FlowEdgeRenderData>>): ReactElement {
    const skin = useGraphSkin();
    return renderSemanticFlowEdge(props, 'conditional', skin);
  },
);

export const TalkLineFlowEdge: ComponentType<EdgeProps<Edge<FlowEdgeRenderData>>> = memo(
  function TalkLineFlowEdgeInner(props: EdgeProps<Edge<FlowEdgeRenderData>>): ReactElement {
    const skin = useGraphSkin();
    return renderSemanticFlowEdge(props, 'talk', skin);
  },
);

export const FLOW_EDGE_RENDERERS: EdgeTypes = {
  'prometheon-conditional': ConditionalFlowEdge,
  'prometheon-talk-line': TalkLineFlowEdge,
};
