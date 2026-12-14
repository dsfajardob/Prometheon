import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type {
  ComponentType,
  DragEvent,
  MouseEvent as ReactMouseEvent,
  ReactElement,
} from 'react';
import { getNodeKindTag } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowRoundDef,
  FlowTurnDef,
  NodeId,
  NodePosition,
  NodeRuntimeState,
  PluginRegistry,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  deriveEndTerminationTurnId,
  detectLoopExecutionGroups,
  getLoopParentMap,
  selectNodeRuntime,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type {
  ConnectEdgeResult,
  LoopExecutionGroup,
  NodePositionUpdate,
  TurnContainerLayout,
} from '@prometheon/domain';
import { LoopPackageContainer, TurnGroupContainer } from '@prometheon/nodes';
import {
  Background,
  BackgroundVariant,
  Controls,
  Handle,
  MarkerType,
  MiniMap,
  Position,
  ReactFlow,
  ReactFlowProvider,
} from '@xyflow/react';
import type {
  BuiltInEdge,
  Connection,
  Edge,
  Node,
  NodeProps,
  NodeTypes,
  OnEdgesChange,
  OnNodesChange,
  ReactFlowInstance,
} from '@xyflow/react';
import {
  AlertTriangle,
  ArrowRight,
  CornerDownRight,
  Diamond,
  FileInput,
  Flame,
  LayoutGrid,
  List,
  Maximize2,
  MessageSquare,
  Network,
  Plus,
  Repeat,
  Search,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import { FLOW_PALETTE_MIME_TYPE } from './flows/FlowGraphPaletteSidebar';
import type { FlowPaletteNodeKind } from './flows/FlowGraphPaletteSidebar';
import {
  allocateNextPalettePosition,
  createPaletteFlowNode,
  parseFlowPaletteDropPayload,
} from './flows/paletteHelpers';

export type FlowCanvasHeatMode = 'none' | 'tokens' | 'iterations';

export type PrometheonStandardNodeData = {
  readonly flowNode: FlowNode;
  readonly registry: PluginRegistry;
  readonly heatMode?: FlowCanvasHeatMode | undefined;
  readonly isSameAgentHighlighted?: boolean | undefined;
};

export type PrometheonLoopPackageNodeData = {
  readonly flowNode: FlowNode;
  readonly packagedStepCount: number;
  readonly onAddStepInsideLoop: (loopNodeId: NodeId) => void;
};

export type PrometheonTurnGroupNodeData = {
  readonly layout: TurnContainerLayout;
  readonly active: boolean;
  readonly consultAgentNames?: readonly string[] | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly onRenameTurn?: ((turnId: string, nextTitle: string) => void) | undefined;
};

export type PrometheonVisualLoopRouterNodeData = {
  readonly loopNodeId: NodeId;
};

export type PrometheonVisualConsultChipNodeData = {
  readonly turnId: string;
  readonly slug: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly dotColor: string;
  readonly highlighted: boolean;
  readonly maxWidthPx: number;
};

export type PrometheonNodeData =
  | PrometheonStandardNodeData
  | PrometheonLoopPackageNodeData
  | PrometheonTurnGroupNodeData
  | PrometheonVisualLoopRouterNodeData
  | PrometheonVisualConsultChipNodeData;

export type PrometheonStandardFlowNode = Node<
  PrometheonStandardNodeData,
  'prometheon-node'
>;

export type PrometheonLoopPackageFlowNode = Node<
  PrometheonLoopPackageNodeData,
  'prometheon-loop-package'
>;

export type PrometheonTurnGroupFlowNode = Node<
  PrometheonTurnGroupNodeData,
  'prometheon-turn-group'
>;

export type PrometheonVisualLoopRouterFlowNode = Node<
  PrometheonVisualLoopRouterNodeData,
  'prometheon-visual-loop-router'
>;

export type PrometheonVisualConsultChipFlowNode = Node<
  PrometheonVisualConsultChipNodeData,
  'prometheon-visual-consult-chip'
>;

export type PrometheonFlowNode =
  | PrometheonStandardFlowNode
  | PrometheonLoopPackageFlowNode
  | PrometheonTurnGroupFlowNode
  | PrometheonVisualLoopRouterFlowNode
  | PrometheonVisualConsultChipFlowNode;

export interface FlowCanvasProps {
  readonly registry: PluginRegistry;
  readonly edgeMode: EdgeKind;
  readonly edgeInteraction?: EdgeInteraction | undefined;
  readonly activeTurnFilter?: string | null | undefined;
  readonly activeRoundFilter?: string | null | undefined;
  readonly hideTalkLines?: boolean | undefined;
  readonly paletteAgents?: readonly AgentProfile[] | undefined;
  readonly onChangeTurnFilter?: ((turnId: string | null) => void) | undefined;
  readonly viewMode?: 'graph' | 'list' | undefined;
  readonly onChangeViewMode?: ((mode: 'graph' | 'list') => void) | undefined;
}

export interface ToReactFlowEdgeOptions {
  readonly isInternalLoopEdge?: boolean;
  readonly selected?: boolean;
}

interface QuickAddState {
  readonly left: number;
  readonly top: number;
  readonly flowPosition: NodePosition;
}

type QuickAddItem =
  | {
      readonly kind: 'node';
      readonly id: string;
      readonly nodeKind: FlowPaletteNodeKind;
      readonly label: string;
      readonly subtitle: string;
      readonly testId: string;
    }
  | {
      readonly kind: 'agent';
      readonly id: string;
      readonly agent: AgentProfile;
      readonly label: string;
      readonly subtitle: string;
      readonly testId: string;
    };

const PRO_OPTIONS = { hideAttribution: true } as const;
const SNAP_GRID: [number, number] = [20, 20];
const TURN_BG_PREFIX = 'turn-bg-';
const VISUAL_PREFIX = '__visual_';
const VISUAL_LOOP_ROUTER_PREFIX = '__visual_loop_router__';
const VISUAL_CONSULT_CHIP_PREFIX = '__visual_consult_chip__';
const VISUAL_CONSULT_EDGE_PREFIX = '__visual_consult_edge__';
const VISUAL_SPINE_PREFIX = '__visual_spine__';
const VISUAL_END_EDGE_ID = '__visual_turn_to_end__';
const VISUAL_ROUTER_WIDTH = 104;
const VISUAL_ROUTER_HEIGHT = 34;

const VISUAL_ROUTER_WRAPPER_STYLE = {
  background: 'transparent',
  border: 'none',
  padding: 0,
  boxShadow: 'none',
  width: VISUAL_ROUTER_WIDTH,
  height: VISUAL_ROUTER_HEIGHT,
} as const;

const VISUAL_CHIP_WRAPPER_STYLE = {
  background: 'transparent',
  border: 'none',
  padding: 0,
  boxShadow: 'none',
} as const;

const FALLBACK_CONSULT_DOT_COLORS: readonly string[] = [
  '#8b5cf6',
  '#38bdf8',
  '#f59e0b',
  '#10b981',
  '#6366f1',
];

function joinClassNames(
  ...parts: readonly (string | false | null | undefined)[]
): string {
  return parts.filter((part): part is string => Boolean(part)).join(' ');
}

function resolveAgentDotColor(
  iconColor: string | null | undefined,
  fallbackIndex: number,
): string {
  if (
    iconColor !== undefined &&
    iconColor !== null &&
    iconColor.trim().length > 0
  ) {
    const trimmed = iconColor.trim();
    if (trimmed.startsWith('#')) {
      return trimmed;
    }
    switch (trimmed.toLowerCase()) {
      case 'rose':
        return '#f43f5e';
      case 'emerald':
        return '#10b981';
      case 'sky':
        return '#0ea5e9';
      case 'indigo':
        return '#6366f1';
      case 'violet':
        return '#8b5cf6';
      case 'amber':
        return '#f59e0b';
      case 'cyan':
        return '#06b6d4';
      case 'teal':
        return '#14b8a6';
      case 'orange':
        return '#f97316';
      case 'pink':
        return '#ec4899';
      case 'purple':
        return '#a855f7';
      case 'blue':
        return '#3b82f6';
      case 'green':
        return '#22c55e';
      case 'yellow':
        return '#eab308';
      default:
        return '#94a3b8';
    }
  }
  const len = FALLBACK_CONSULT_DOT_COLORS.length;
  const idx = ((fallbackIndex % len) + len) % len;
  return FALLBACK_CONSULT_DOT_COLORS[idx] ?? '#94a3b8';
}

function slugifyConsultPartner(name: string): string {
  const slug = name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  return slug.length > 0 ? slug : 'partner';
}

const QUICK_ADD_NODE_OPTIONS: readonly QuickAddItem[] = [
  {
    kind: 'node',
    id: 'quick-node-input',
    nodeKind: 'Input',
    label: 'Input',
    subtitle: 'Workspace / Text / Code / Image / Video',
    testId: 'quick-add-node-input',
  },
  {
    kind: 'node',
    id: 'quick-node-loop',
    nodeKind: 'LoopController',
    label: '⇄ Loop',
    subtitle: 'Bounded cycle package',
    testId: 'quick-add-node-loop',
  },
  {
    kind: 'node',
    id: 'quick-node-gate',
    nodeKind: 'AutoGate',
    label: '◇ Auto Gate',
    subtitle: 'select · auto decision gate',
    testId: 'quick-add-node-gate',
  },
];

function isFlowCanvasHeatMode(value: string): value is FlowCanvasHeatMode {
  return value === 'none' || value === 'tokens' || value === 'iterations';
}

function resolveHeatRingClass(
  heatMode: FlowCanvasHeatMode,
  runtime: NodeRuntimeState | undefined,
): string {
  switch (heatMode) {
    case 'none':
      return '';
    case 'tokens': {
      const totalTokens =
        runtime !== undefined
          ? runtime.tokenUsage.input_tokens + runtime.tokenUsage.output_tokens
          : 0;
      if (totalTokens >= 10_000) {
        return 'rounded-xl ring-2 ring-amber-400/75 shadow-[0_0_20px_rgba(245,158,11,0.22)]';
      }
      if (totalTokens > 0) {
        return 'rounded-xl ring-1 ring-sky-400/55';
      }
      return '';
    }
    case 'iterations': {
      const iteration = runtime?.iteration ?? 0;
      if (iteration >= 3) {
        return 'rounded-xl ring-2 ring-amber-400/75 shadow-[0_0_20px_rgba(245,158,11,0.22)]';
      }
      if (iteration >= 1) {
        return 'rounded-xl ring-1 ring-sky-400/55';
      }
      return '';
    }
    default:
      return heatMode satisfies never;
  }
}

const PrometheonCanvasNode: ComponentType<
  NodeProps<PrometheonStandardFlowNode>
> = memo(function PrometheonCanvasNodeInner(
  props: NodeProps<PrometheonStandardFlowNode>,
): ReactElement {
  const { data, selected } = props;
  const runtime = useRunTelemetryStore(selectNodeRuntime(data.flowNode.id));
  const plugin = data.registry.getNodePlugin(data.flowNode.kind);
  const CardComponent = plugin.CardComponent;
  const heatMode = data.heatMode ?? 'none';
  const heatRingClass = resolveHeatRingClass(heatMode, runtime);
  const isSameAgentHighlighted = data.isSameAgentHighlighted === true;
  const sameAgentClass = isSameAgentHighlighted
    ? 'rounded-xl ring-1 ring-amber-400/60'
    : '';
  const wrapperClass = joinClassNames('relative', heatRingClass, sameAgentClass);

  return (
    <div
      data-heat-active={
        heatMode !== 'none'
          ? heatRingClass.length > 0
            ? 'true'
            : 'false'
          : undefined
      }
      data-same-agent-highlight={isSameAgentHighlighted ? 'true' : 'false'}
      className={wrapperClass}
    >
      <Handle
        type="target"
        position={Position.Left}
        id="__visual_macro_in__"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <CardComponent
        node={data.flowNode}
        selected={selected}
        runtime={runtime}
      />
      <Handle
        type="source"
        position={Position.Bottom}
        id="__visual_consult_out__"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <Handle
        type="source"
        position={Position.Right}
        id="__visual_macro_out__"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonLoopPackageNode: ComponentType<
  NodeProps<PrometheonLoopPackageFlowNode>
> = memo(function PrometheonLoopPackageNodeInner(
  props: NodeProps<PrometheonLoopPackageFlowNode>,
): ReactElement {
  const { data, selected } = props;
  const runtime = useRunTelemetryStore(selectNodeRuntime(data.flowNode.id));

  return (
    <LoopPackageContainer
      node={data.flowNode}
      selected={selected}
      runtime={runtime}
      packagedStepCount={data.packagedStepCount}
      onAddStepInsideLoop={data.onAddStepInsideLoop}
    />
  );
});

const PrometheonTurnGroupNode: ComponentType<
  NodeProps<PrometheonTurnGroupFlowNode>
> = memo(function PrometheonTurnGroupNodeInner(
  props: NodeProps<PrometheonTurnGroupFlowNode>,
): ReactElement {
  const { data } = props;
  const {
    layout,
    active,
    consultAgentNames,
    onSelectTurn,
    onAddAgentToTurn,
    onRenameTurn,
  } = data;
  const resolvedConsultNames = consultAgentNames ?? layout.consultAgentNames;

  return (
    <div
      className="relative"
      style={{
        width: `${String(layout.width)}px`,
        height: `${String(layout.height)}px`,
      }}
    >
      <Handle
        type="target"
        position={Position.Left}
        id="turn-entry"
        className="!h-2 !w-2 !border-0 !bg-transparent !opacity-0 !pointer-events-none"
      />
      <TurnGroupContainer
        turn={layout.turn}
        tone={layout.tone}
        width={layout.width}
        height={layout.height}
        memberCount={layout.memberNodeIds.length}
        consultAgentNames={[]}
        active={active}
        onSelectTurn={onSelectTurn}
        onAddAgentToTurn={onAddAgentToTurn}
        onRenameTurn={onRenameTurn}
      />
      {resolvedConsultNames.length > 0 ? (
        <div
          data-testid={`turn-group-consults-${layout.turn.id}`}
          className="sr-only"
        >
          {resolvedConsultNames.join(', ')}
        </div>
      ) : null}
      <Handle
        type="source"
        position={Position.Right}
        id="turn-exit"
        className="!h-2 !w-2 !border-0 !bg-transparent !opacity-0 !pointer-events-none"
      />
    </div>
  );
});

const PrometheonVisualLoopRouterNode: ComponentType<
  NodeProps<PrometheonVisualLoopRouterFlowNode>
> = memo(function PrometheonVisualLoopRouterNodeInner(
  props: NodeProps<PrometheonVisualLoopRouterFlowNode>,
): ReactElement {
  const { data } = props;

  return (
    <div
      data-testid={`visual-loop-router-${data.loopNodeId}`}
      className="relative flex h-[34px] w-[104px] cursor-pointer items-center justify-center rounded-lg border border-zinc-700/90 bg-[#15161b] px-2.5 py-1 text-[11px] font-medium whitespace-nowrap text-zinc-200 shadow-sm transition-colors hover:border-zinc-500"
    >
      <Handle
        type="target"
        position={Position.Left}
        id="router-in"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <span>⇄ ▷ Router</span>
      <Handle
        type="target"
        position={Position.Bottom}
        id="router-feedback"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <Handle
        type="source"
        position={Position.Right}
        id="router-out"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
    </div>
  );
});

const PrometheonVisualConsultChipNode: ComponentType<
  NodeProps<PrometheonVisualConsultChipFlowNode>
> = memo(function PrometheonVisualConsultChipNodeInner(
  props: NodeProps<PrometheonVisualConsultChipFlowNode>,
): ReactElement {
  const { data } = props;

  return (
    <div
      data-testid={`visual-consult-chip-${data.turnId}-${data.slug}`}
      data-agent-id={data.agentId ?? ''}
      data-same-agent-highlight={data.highlighted ? 'true' : 'false'}
      style={{ maxWidth: `${String(data.maxWidthPx)}px` }}
      title={data.agentName}
      className={joinClassNames(
        'relative inline-flex h-[24px] cursor-pointer items-center gap-1.5 border bg-[#0e0f13]/95 px-2 text-[10px] font-medium text-zinc-300 shadow-xs transition-colors hover:border-zinc-600 hover:text-zinc-100',
        data.highlighted
          ? 'rounded-xl border-amber-400/60 ring-1 ring-amber-400/60'
          : 'rounded-md border-zinc-800/95',
      )}
    >
      <Handle
        type="target"
        position={Position.Top}
        id="consult-in"
        isConnectable={false}
        className="!pointer-events-none !h-1 !w-1 !border-0 !bg-transparent !opacity-0"
      />
      <span
        aria-hidden="true"
        style={{ backgroundColor: data.dotColor }}
        className="h-1.5 w-1.5 shrink-0 rounded-full"
      />
      <span className="min-w-0 truncate">{data.agentName}</span>
    </div>
  );
});

const NODE_TYPES: NodeTypes = {
  'prometheon-node': PrometheonCanvasNode,
  'prometheon-loop-package': PrometheonLoopPackageNode,
  'prometheon-turn-group': PrometheonTurnGroupNode,
  'prometheon-visual-loop-router': PrometheonVisualLoopRouterNode,
  'prometheon-visual-consult-chip': PrometheonVisualConsultChipNode,
};

function allocateLoopStepNodeId(existingNodes: readonly FlowNode[]): NodeId {
  const existingIds = new Set<string>(existingNodes.map((node) => node.id));
  let index = existingNodes.length + 1;
  while (existingIds.has(`harness-step-${String(index)}`)) {
    index += 1;
  }
  return `harness-step-${String(index)}`;
}

export function toReactFlowEdge(
  edge: FlowEdge,
  options?: ToReactFlowEdgeOptions,
): Edge {
  const isInternalLoopEdge = options?.isInternalLoopEdge === true;
  const isSelected = options?.selected === true;

  switch (edge.kind) {
    case 'Forward':
      if (edge.interaction === 'Conversation') {
        const stroke = isSelected ? '#f59e0b' : '#d97706';
        return {
          id: edge.id,
          type: 'default',
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
          selected: isSelected,
          interactionWidth: 24,
          zIndex: isInternalLoopEdge ? 20 : 15,
          className: 'prometheon-edge-conversation',
          ...(isSelected
            ? {
                label: 'Talk',
                labelStyle: {
                  fill: '#fde047',
                  fontSize: 10,
                  fontWeight: 600,
                  fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
                },
                labelBgStyle: {
                  fill: '#0b0b0d',
                  fillOpacity: 0.92,
                  stroke: '#f59e0b',
                  strokeWidth: 1,
                },
                labelBgPadding: [6, 3] as [number, number],
                labelBgBorderRadius: 4,
              }
            : {}),
          style: {
            stroke,
            strokeOpacity: isSelected ? 1 : 0.72,
            strokeWidth: isSelected ? 2 : 1.5,
            strokeDasharray: '3 4',
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: stroke,
            width: 13,
            height: 13,
          },
          data: { edgeKind: 'Forward', interaction: 'Conversation' },
        };
      }
      if (edge.interaction === 'NextRound') {
        const stroke = isSelected ? '#cbd5e1' : '#71717a';
        return {
          id: edge.id,
          type: 'smoothstep',
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
          selected: isSelected,
          interactionWidth: 24,
          zIndex: isInternalLoopEdge ? 20 : 15,
          className: 'prometheon-edge-next-round',
          label: 'next round',
          labelStyle: {
            fill: isSelected ? '#f4f4f5' : '#a1a1aa',
            fontSize: 10,
            fontWeight: 600,
            fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
          },
          labelBgStyle: {
            fill: '#0b0b0d',
            fillOpacity: 0.92,
            stroke: isSelected ? '#cbd5e1' : '#52525b',
            strokeWidth: 1,
          },
          labelBgPadding: [6, 3],
          labelBgBorderRadius: 4,
          style: {
            stroke,
            strokeWidth: isSelected ? 2 : 1.6,
            strokeDasharray: '6 4',
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: stroke,
            width: 14,
            height: 14,
          },
          data: { edgeKind: 'Forward', interaction: 'NextRound' },
        };
      }
      {
        const stroke = isSelected
          ? '#38bdf8'
          : isInternalLoopEdge
            ? '#94a3b8'
            : '#64748b';
        return {
          id: edge.id,
          type: 'smoothstep',
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
          selected: isSelected,
          interactionWidth: 24,
          zIndex: isInternalLoopEdge ? 20 : 15,
          className: 'prometheon-edge-forward',
          style: {
            stroke,
            strokeWidth: isSelected ? 2.25 : 1.75,
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: stroke,
            width: 15,
            height: 15,
          },
          data: { edgeKind: 'Forward' },
        };
      }
    case 'LoopBack': {
      const stroke = isSelected ? '#f59e0b' : '#d97706';
      return {
        id: edge.id,
        type: 'smoothstep',
        source: edge.source_node,
        sourceHandle: edge.source_port,
        target: edge.target_node,
        targetHandle: edge.target_port,
        animated: false,
        selected: isSelected,
        interactionWidth: 24,
        zIndex: 20,
        className: 'prometheon-edge-loopback',
        style: {
          stroke,
          strokeOpacity: isSelected ? 1 : 0.72,
          strokeWidth: isSelected ? 2.25 : 1.75,
          strokeDasharray: '5 4',
        },
        ...(isSelected
          ? {
              label: 'LoopBack',
              labelStyle: {
                fill: '#fcd34d',
                fontSize: 10,
                fontWeight: 600,
                fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
              },
              labelBgStyle: {
                fill: '#0b0b0d',
                fillOpacity: 0.92,
                stroke: '#f59e0b',
                strokeWidth: 1,
              },
              labelBgPadding: [6, 3] as [number, number],
              labelBgBorderRadius: 4,
            }
          : {}),
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: stroke,
          width: 15,
          height: 15,
        },
        data: { edgeKind: 'LoopBack' },
      };
    }
    default:
      return edge.kind satisfies never;
  }
}

export function resolveConnectionEdgeKind(
  nodes: readonly FlowNode[],
  connection: Connection,
  edgeMode: EdgeKind,
): EdgeKind {
  if (edgeMode === 'LoopBack') {
    return 'LoopBack';
  }
  const targetNode = nodes.find((node) => node.id === connection.target);
  if (targetNode === undefined) {
    return 'Forward';
  }
  const targetPortId = connection.targetHandle ?? targetNode.inputs[0]?.id;
  if (targetPortId === undefined) {
    return 'Forward';
  }
  const targetPort = targetNode.inputs.find((port) => port.id === targetPortId);
  if (targetPort !== undefined && targetPort.is_loop_feedback) {
    return 'LoopBack';
  }
  return 'Forward';
}

export function handleCanvasConnection(
  connection: Connection,
  edgeMode: EdgeKind,
  interaction?: EdgeInteraction,
): ConnectEdgeResult | null {
  const state = useFlowGraphStore.getState();
  const sourceNode = state.nodes.find((node) => node.id === connection.source);
  const targetNode = state.nodes.find((node) => node.id === connection.target);
  const sourcePort = connection.sourceHandle ?? sourceNode?.outputs[0]?.id;
  const targetPort = connection.targetHandle ?? targetNode?.inputs[0]?.id;

  if (
    connection.source.length === 0 ||
    connection.target.length === 0 ||
    sourcePort === undefined ||
    targetPort === undefined
  ) {
    return null;
  }

  const kind = resolveConnectionEdgeKind(state.nodes, connection, edgeMode);
  return state.connectEdge({
    sourceNode: connection.source,
    sourcePort,
    targetNode: connection.target,
    targetPort,
    kind,
    ...(kind === 'Forward' && interaction !== undefined ? { interaction } : {}),
  });
}

function getMiniMapNodeColor(node: Node): string {
  if (
    node.id.startsWith(TURN_BG_PREFIX) ||
    node.id.startsWith(VISUAL_CONSULT_CHIP_PREFIX)
  ) {
    return 'transparent';
  }
  if (node.id.startsWith(VISUAL_LOOP_ROUTER_PREFIX)) {
    return '#52525b';
  }
  const flowNode = useFlowGraphStore
    .getState()
    .nodes.find((entry) => entry.id === node.id);
  if (flowNode === undefined) {
    return '#64748b';
  }
  const kindTag = getNodeKindTag(flowNode.kind);
  switch (kindTag) {
    case 'Start':
      return '#a1a1aa';
    case 'End':
      return '#10b981';
    case 'Input':
      return '#38bdf8';
    case 'Harness':
      return '#22d3ee';
    case 'LoopController':
      return '#a78bfa';
    default:
      return kindTag satisfies never;
  }
}

function findContainingTurnId(
  containers: readonly TurnContainerLayout[],
  position: NodePosition,
): string | null {
  for (const container of containers) {
    if (
      position.x >= container.x &&
      position.x <= container.x + container.width &&
      position.y >= container.y &&
      position.y <= container.y + container.height
    ) {
      return container.turn.id;
    }
  }
  return null;
}

export interface FlowCanvasTopologyInput {
  readonly graph: FlowGraph;
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly endTerminationTurnId: string | null;
  readonly loopGroups: readonly LoopExecutionGroup[];
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly internalLoopEdgeIds: ReadonlySet<string>;
  readonly availableAgents: readonly AgentProfile[];
  readonly liveTurnPositions: ReadonlyMap<string, NodePosition>;
  readonly selectedNodeId: NodeId | null;
  readonly selectedEdgeId: string | null;
  readonly highlightedAgentId: AgentId | null;
  readonly highlightedConsultNameLower?: string | null | undefined;
  readonly activeTurnFilter?: string | null | undefined;
  readonly activeRound: FlowRoundDef | null;
  readonly roundTurnSet: ReadonlySet<string>;
  readonly hideTalkLines: boolean;
  readonly showAllDataWires: boolean;
  readonly heatMode: FlowCanvasHeatMode;
  readonly registry: PluginRegistry;
  readonly onAddStepInsideLoop?: ((loopNodeId: NodeId) => void) | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly onRenameTurn?: ((turnId: string, nextTitle: string) => void) | undefined;
}

export interface FlowCanvasTopologyResult {
  readonly rfNodes: readonly PrometheonFlowNode[];
  readonly rfEdges: readonly Edge[];
  readonly appearancesByAgentId: ReadonlyMap<AgentId, ReadonlySet<string>>;
}

interface ResolvedConsultPartner {
  readonly key: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly dotColor: string;
}

interface TurnConsultChipEntry {
  readonly chipId: string;
  readonly turnId: string;
  readonly slug: string;
  readonly agentId: AgentId | null;
  readonly agentName: string;
  readonly dotColor: string;
  readonly maxWidthPx: number;
  readonly x: number;
  readonly y: number;
}

interface ConsultEdgeLink {
  readonly id: string;
  readonly sourceNodeId: NodeId;
  readonly chipId: string;
}

interface MacroPipelineBlock {
  readonly rfId: string;
  readonly entryHandle: string;
  readonly exitHandle: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly centerY: number;
}

function isWorkspaceInputNode(node: FlowNode): boolean {
  if (!('Input' in node.kind)) {
    return false;
  }
  const value = node.kind.Input.value;
  if (value !== 'Skip' && 'Workspace' in value) {
    return true;
  }
  return node.ui_meta?.input_media_kind === 'Workspace';
}

function isExternalAutoDecisionGate(
  node: FlowNode,
  effectiveTurnId: string | null,
  isInsideLoop: boolean,
): boolean {
  return (
    'Harness' in node.kind &&
    node.ui_meta?.gate_role === 'AutoDecision' &&
    effectiveTurnId === null &&
    !isInsideLoop
  );
}

function buildEffectiveTurnByNodeId(
  nodes: readonly FlowNode[],
  loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>,
): ReadonlyMap<NodeId, string | null> {
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }
  const result = new Map<NodeId, string | null>();
  for (const node of nodes) {
    if ('Start' in node.kind || 'End' in node.kind) {
      result.set(node.id, null);
      continue;
    }
    const directTurn = node.ui_meta?.turn_id?.trim() ?? '';
    if (directTurn.length > 0) {
      result.set(node.id, directTurn);
      continue;
    }
    const parentLoop = loopParentMap.get(node.id);
    if (parentLoop !== undefined) {
      const loopTurn =
        nodeById.get(parentLoop.loopNodeId)?.ui_meta?.turn_id?.trim() ?? '';
      result.set(node.id, loopTurn.length > 0 ? loopTurn : null);
      continue;
    }
    result.set(node.id, null);
  }
  return result;
}

function resolveConsultPartnerProfile(
  rawRef: string,
  agentById: ReadonlyMap<AgentId, AgentProfile>,
  agentByNameLower: ReadonlyMap<string, AgentProfile>,
  fallbackIndex: number,
  explicitAgentId?: AgentId | null,
): ResolvedConsultPartner | null {
  const trimmed = rawRef.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const explicitTrimmed = explicitAgentId?.trim() ?? '';
  const matched =
    (explicitTrimmed.length > 0 ? agentById.get(explicitTrimmed) : undefined) ??
    agentById.get(trimmed) ??
    agentByNameLower.get(trimmed.toLowerCase());

  if (matched !== undefined) {
    return {
      key: `id:${matched.id}`,
      agentId: matched.id,
      agentName: matched.name,
      dotColor: resolveAgentDotColor(matched.ui_meta?.icon_color, fallbackIndex),
    };
  }

  const fallbackId = explicitTrimmed.length > 0 ? explicitTrimmed : null;
  return {
    key: fallbackId !== null ? `id:${fallbackId}` : `name:${trimmed.toLowerCase()}`,
    agentId: fallbackId,
    agentName: trimmed,
    dotColor: resolveAgentDotColor(null, fallbackIndex),
  };
}

function buildTurnConsultData(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly availableAgents: readonly AgentProfile[];
  readonly liveTurnPositions: ReadonlyMap<string, NodePosition>;
}): {
  readonly chipsByTurnId: ReadonlyMap<string, readonly TurnConsultChipEntry[]>;
  readonly consultNamesByTurnId: ReadonlyMap<string, readonly string[]>;
  readonly consultLinks: readonly ConsultEdgeLink[];
  readonly appearancesByAgentId: ReadonlyMap<AgentId, ReadonlySet<string>>;
} {
  const {
    nodes,
    edges,
    turnContainers,
    effectiveTurnByNodeId,
    availableAgents,
    liveTurnPositions,
  } = params;

  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const agentById = new Map<AgentId, AgentProfile>();
  const agentByNameLower = new Map<string, AgentProfile>();
  for (const agent of availableAgents) {
    agentById.set(agent.id, agent);
    agentByNameLower.set(agent.name.trim().toLowerCase(), agent);
  }

  const chipsByTurnId = new Map<string, TurnConsultChipEntry[]>();
  const consultNamesByTurnId = new Map<string, readonly string[]>();
  const consultLinks: ConsultEdgeLink[] = [];
  const appearancesByAgentId = new Map<AgentId, Set<string>>();

  const recordAppearance = (agentId: AgentId | null, turnKey: string): void => {
    if (agentId === null || agentId.trim().length === 0) {
      return;
    }
    let set = appearancesByAgentId.get(agentId);
    if (set === undefined) {
      set = new Set<string>();
      appearancesByAgentId.set(agentId, set);
    }
    set.add(turnKey);
  };

  for (const node of nodes) {
    if ('Start' in node.kind || 'End' in node.kind) {
      continue;
    }
    const agentId = node.ui_meta?.agent_id?.trim() ?? '';
    if (agentId.length === 0) {
      continue;
    }
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    recordAppearance(
      agentId,
      turnId !== null ? turnId : `__unassigned__:${node.id}`,
    );
  }

  for (const layout of turnContainers) {
    const turnId = layout.turn.id;
    const partnerOrder: ResolvedConsultPartner[] = [];
    const partnerByKey = new Map<string, ResolvedConsultPartner>();
    const linkTargets = new Map<string, Set<NodeId>>();
    let fallbackIndex = 0;

    const registerPartner = (
      workingNodeId: NodeId,
      partner: ResolvedConsultPartner | null,
    ): void => {
      if (partner === null) {
        return;
      }
      if (!partnerByKey.has(partner.key)) {
        partnerByKey.set(partner.key, partner);
        partnerOrder.push(partner);
        fallbackIndex += 1;
      }
      let sources = linkTargets.get(partner.key);
      if (sources === undefined) {
        sources = new Set<NodeId>();
        linkTargets.set(partner.key, sources);
      }
      sources.add(workingNodeId);
    };

    // 1. Working nodes in this turn declaring consult_agent_names
    for (const node of nodes) {
      if (
        'Start' in node.kind ||
        'End' in node.kind ||
        'LoopController' in node.kind
      ) {
        continue;
      }
      if ((effectiveTurnByNodeId.get(node.id) ?? null) !== turnId) {
        continue;
      }
      const consultNames = node.ui_meta?.consult_agent_names ?? [];
      for (const rawName of consultNames) {
        const partner = resolveConsultPartnerProfile(
          rawName,
          agentById,
          agentByNameLower,
          fallbackIndex,
        );
        registerPartner(node.id, partner);
      }
    }

    // 2. Cross-turn Conversation edges where one node belongs to this turn and the other to a different turn
    for (const edge of edges) {
      if (edge.kind !== 'Forward' || edge.interaction !== 'Conversation') {
        continue;
      }
      const srcTurn = effectiveTurnByNodeId.get(edge.source_node) ?? null;
      const tgtTurn = effectiveTurnByNodeId.get(edge.target_node) ?? null;
      if (srcTurn === null || tgtTurn === null || srcTurn === tgtTurn) {
        continue;
      }
      let workingNodeId: NodeId | null = null;
      let partnerNode: FlowNode | undefined;
      if (srcTurn === turnId) {
        workingNodeId = edge.source_node;
        partnerNode = nodeById.get(edge.target_node);
      } else if (tgtTurn === turnId) {
        workingNodeId = edge.target_node;
        partnerNode = nodeById.get(edge.source_node);
      }
      if (workingNodeId === null || partnerNode === undefined) {
        continue;
      }
      const displayRef =
        partnerNode.ui_meta?.agent_name?.trim() || partnerNode.label.trim();
      const partner = resolveConsultPartnerProfile(
        displayRef,
        agentById,
        agentByNameLower,
        fallbackIndex,
        partnerNode.ui_meta?.agent_id ?? null,
      );
      registerPartner(workingNodeId, partner);
    }

    if (partnerOrder.length === 0) {
      continue;
    }

    const effectiveTurnPos = liveTurnPositions.get(turnId) ?? {
      x: layout.x,
      y: layout.y,
    };
    const horizontalPad = 16;
    const chipGap = 8;
    const chipCount = partnerOrder.length;
    const usableWidth = Math.max(96, layout.width - horizontalPad * 2);
    const slotWidth = Math.floor(
      (usableWidth - chipGap * Math.max(0, chipCount - 1)) /
        Math.max(1, chipCount),
    );
    const chipMaxWidth = Math.max(64, Math.min(120, slotWidth));
    const chipY = effectiveTurnPos.y + layout.height - 34;

    const usedSlugs = new Set<string>();
    const entries: TurnConsultChipEntry[] = [];
    const names: string[] = [];

    for (let idx = 0; idx < partnerOrder.length; idx += 1) {
      const partner = partnerOrder[idx];
      if (partner === undefined) {
        continue;
      }
      const baseSlug = slugifyConsultPartner(partner.agentName);
      let slug = baseSlug;
      let suffix = 2;
      while (usedSlugs.has(slug)) {
        slug = `${baseSlug}-${String(suffix)}`;
        suffix += 1;
      }
      usedSlugs.add(slug);

      const chipId = `${VISUAL_CONSULT_CHIP_PREFIX}${turnId}__${slug}`;
      const chipX =
        effectiveTurnPos.x + horizontalPad + idx * (chipMaxWidth + chipGap);

      entries.push({
        chipId,
        turnId,
        slug,
        agentId: partner.agentId,
        agentName: partner.agentName,
        dotColor: partner.dotColor,
        maxWidthPx: chipMaxWidth,
        x: chipX,
        y: chipY,
      });
      names.push(partner.agentName);
      recordAppearance(partner.agentId, turnId);

      const sources = linkTargets.get(partner.key);
      if (sources !== undefined) {
        for (const sourceNodeId of sources) {
          consultLinks.push({
            id: `${VISUAL_CONSULT_EDGE_PREFIX}${turnId}__${sourceNodeId}__${slug}`,
            sourceNodeId,
            chipId,
          });
        }
      }
    }

    chipsByTurnId.set(turnId, entries);
    consultNamesByTurnId.set(turnId, names);
  }

  return {
    chipsByTurnId,
    consultNamesByTurnId,
    consultLinks,
    appearancesByAgentId,
  };
}

function buildMacroSpineEdges(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly liveTurnPositions: ReadonlyMap<string, NodePosition>;
}): readonly Edge[] {
  const {
    nodes,
    edges,
    turnContainers,
    effectiveTurnByNodeId,
    loopParentMap,
    liveTurnPositions,
  } = params;

  if (turnContainers.length === 0) {
    return [];
  }

  const startNode = nodes.find((node) => 'Start' in node.kind);
  const endNode = nodes.find((node) => 'End' in node.kind);

  const turnIndexById = new Map<string, number>();
  for (let idx = 0; idx < turnContainers.length; idx += 1) {
    const layout = turnContainers[idx];
    if (layout !== undefined) {
      turnIndexById.set(layout.turn.id, idx);
    }
  }

  const externalGates: FlowNode[] = [];
  for (const node of nodes) {
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    if (isExternalAutoDecisionGate(node, turnId, loopParentMap.has(node.id))) {
      externalGates.push(node);
    }
  }

  const gatesByAfterTurnIndex = new Map<number, FlowNode[]>();
  for (const gate of externalGates) {
    let bestInTurnIndex: number | null = null;
    let bestOutTurnIndex: number | null = null;

    for (const edge of edges) {
      if (edge.kind !== 'Forward' || edge.interaction === 'NextRound') {
        continue;
      }
      if (edge.target_node === gate.id) {
        const srcTurnId = effectiveTurnByNodeId.get(edge.source_node) ?? null;
        if (srcTurnId !== null) {
          const idx = turnIndexById.get(srcTurnId);
          if (idx !== undefined && (bestInTurnIndex === null || idx > bestInTurnIndex)) {
            bestInTurnIndex = idx;
          }
        }
      }
      if (edge.source_node === gate.id) {
        const tgtTurnId = effectiveTurnByNodeId.get(edge.target_node) ?? null;
        if (tgtTurnId !== null) {
          const idx = turnIndexById.get(tgtTurnId);
          if (idx !== undefined && (bestOutTurnIndex === null || idx < bestOutTurnIndex)) {
            bestOutTurnIndex = idx;
          }
        }
      }
    }

    let afterTurnIndex: number;
    if (bestInTurnIndex !== null) {
      afterTurnIndex = bestInTurnIndex;
    } else if (bestOutTurnIndex !== null) {
      afterTurnIndex = bestOutTurnIndex - 1;
    } else {
      afterTurnIndex = -1;
      for (let idx = 0; idx < turnContainers.length; idx += 1) {
        const layout = turnContainers[idx];
        if (layout === undefined) {
          continue;
        }
        const pos = liveTurnPositions.get(layout.turn.id) ?? {
          x: layout.x,
          y: layout.y,
        };
        if (gate.position.x > pos.x + layout.width * 0.5) {
          afterTurnIndex = idx;
        }
      }
    }

    const bucket = gatesByAfterTurnIndex.get(afterTurnIndex);
    if (bucket === undefined) {
      gatesByAfterTurnIndex.set(afterTurnIndex, [gate]);
    } else {
      bucket.push(gate);
    }
  }

  for (const bucket of gatesByAfterTurnIndex.values()) {
    bucket.sort((a, b) =>
      Math.abs(a.position.y - b.position.y) >= 120
        ? a.position.y - b.position.y
        : a.position.x - b.position.x,
    );
  }

  const macroBlocks: MacroPipelineBlock[] = [];
  const pushGateBlock = (gate: FlowNode): void => {
    macroBlocks.push({
      rfId: gate.id,
      entryHandle: '__visual_macro_in__',
      exitHandle: '__visual_macro_out__',
      x: gate.position.x,
      y: gate.position.y,
      width: 224,
      height: 112,
      centerY: gate.position.y + 56,
    });
  };

  for (const gate of gatesByAfterTurnIndex.get(-1) ?? []) {
    pushGateBlock(gate);
  }

  for (let idx = 0; idx < turnContainers.length; idx += 1) {
    const layout = turnContainers[idx];
    if (layout === undefined) {
      continue;
    }
    const pos = liveTurnPositions.get(layout.turn.id) ?? {
      x: layout.x,
      y: layout.y,
    };
    macroBlocks.push({
      rfId: `${TURN_BG_PREFIX}${layout.turn.id}`,
      entryHandle: 'turn-entry',
      exitHandle: 'turn-exit',
      x: pos.x,
      y: pos.y,
      width: layout.width,
      height: layout.height,
      centerY: pos.y + layout.height / 2,
    });
    for (const gate of gatesByAfterTurnIndex.get(idx) ?? []) {
      pushGateBlock(gate);
    }
  }

  const spineEdges: Edge[] = [];
  const firstBlock = macroBlocks[0];
  const lastBlock = macroBlocks[macroBlocks.length - 1];

  if (startNode !== undefined && firstBlock !== undefined) {
    spineEdges.push({
      id: `${VISUAL_SPINE_PREFIX}start__${firstBlock.rfId}`,
      source: startNode.id,
      sourceHandle: 'out',
      target: firstBlock.rfId,
      targetHandle: firstBlock.entryHandle,
      type: 'smoothstep',
      selectable: false,
      deletable: false,
      focusable: false,
      zIndex: 4,
      style: {
        stroke: '#52525b',
        strokeWidth: 1.75,
      },
      markerEnd: {
        type: MarkerType.ArrowClosed,
        color: '#71717a',
        width: 14,
        height: 14,
      },
    });
  }

  for (let idx = 0; idx < macroBlocks.length - 1; idx += 1) {
    const curr = macroBlocks[idx];
    const next = macroBlocks[idx + 1];
    if (curr === undefined || next === undefined) {
      continue;
    }
    const isRowWrap = next.x < curr.x && next.centerY - curr.centerY >= 140;
    const stepEdge: BuiltInEdge = {
      id: isRowWrap
        ? `${VISUAL_SPINE_PREFIX}wrap__${curr.rfId}__${next.rfId}`
        : `${VISUAL_SPINE_PREFIX}${String(idx)}__${curr.rfId}__${next.rfId}`,
      source: curr.rfId,
      sourceHandle: curr.exitHandle,
      target: next.rfId,
      targetHandle: next.entryHandle,
      type: 'smoothstep',
      pathOptions: isRowWrap
        ? { borderRadius: 12, offset: 28 }
        : { borderRadius: 8, offset: 20 },
      selectable: false,
      deletable: false,
      focusable: false,
      zIndex: 4,
      style: {
        stroke: '#52525b',
        strokeWidth: 1.75,
      },
      markerEnd: {
        type: MarkerType.ArrowClosed,
        color: '#71717a',
        width: 14,
        height: 14,
      },
    };
    spineEdges.push(stepEdge);
  }

  if (endNode !== undefined && lastBlock !== undefined) {
    spineEdges.push({
      id: VISUAL_END_EDGE_ID,
      source: lastBlock.rfId,
      sourceHandle: lastBlock.exitHandle,
      target: endNode.id,
      targetHandle: 'visual-end-in',
      type: 'smoothstep',
      selectable: false,
      deletable: false,
      focusable: false,
      zIndex: 4,
      style: {
        stroke: '#52525b',
        strokeWidth: 1.75,
      },
      markerEnd: {
        type: MarkerType.ArrowClosed,
        color: '#10b981',
        width: 14,
        height: 14,
      },
    });
  }

  return spineEdges;
}

export function buildFlowCanvasTopology(
  input: FlowCanvasTopologyInput,
): FlowCanvasTopologyResult {
  const {
    graph,
    turnContainers,
    endTerminationTurnId,
    loopGroups,
    loopGroupByControllerId,
    loopParentMap,
    internalLoopEdgeIds,
    availableAgents,
    liveTurnPositions,
    selectedNodeId,
    selectedEdgeId,
    highlightedAgentId,
    highlightedConsultNameLower,
    activeTurnFilter,
    activeRound,
    roundTurnSet,
    hideTalkLines,
    showAllDataWires,
    heatMode,
    registry,
    onAddStepInsideLoop,
    onSelectTurn,
    onAddAgentToTurn,
    onRenameTurn,
  } = input;

  const { nodes, edges } = graph;
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const effectiveTurnByNodeId = buildEffectiveTurnByNodeId(nodes, loopParentMap);
  const consultData = buildTurnConsultData({
    nodes,
    edges,
    turnContainers,
    effectiveTurnByNodeId,
    availableAgents,
    liveTurnPositions,
  });

  const hasTurnFilter =
    activeTurnFilter !== undefined && activeTurnFilter !== null;
  const hasRoundFilter = activeRound !== null;
  const matchesFocusTurn = (turnId: string | null | undefined): boolean => {
    if (hasTurnFilter) {
      return turnId === activeTurnFilter;
    }
    if (hasRoundFilter) {
      return turnId !== undefined && turnId !== null && roundTurnSet.has(turnId);
    }
    return true;
  };

  const turnGroupNodes: PrometheonTurnGroupFlowNode[] = turnContainers.map(
    (layout) => {
      const livePosition = liveTurnPositions.get(layout.turn.id);
      const matchesTurn = matchesFocusTurn(layout.turn.id);
      const mergedConsultNames =
        consultData.consultNamesByTurnId.get(layout.turn.id) ??
        layout.consultAgentNames;
      return {
        id: `${TURN_BG_PREFIX}${layout.turn.id}`,
        type: 'prometheon-turn-group',
        position: livePosition ?? { x: layout.x, y: layout.y },
        zIndex: -1,
        selectable: false,
        draggable: true,
        dragHandle: '.turn-group-drag-handle',
        focusable: false,
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-35 transition-opacity',
        data: {
          layout,
          active:
            activeTurnFilter === layout.turn.id ||
            roundTurnSet.has(layout.turn.id),
          consultAgentNames: mergedConsultNames,
          onSelectTurn,
          onAddAgentToTurn,
          onRenameTurn,
        },
      };
    },
  );

  const loopPackageNodes: PrometheonLoopPackageFlowNode[] = [];
  const topLevelNodes: PrometheonStandardFlowNode[] = [];
  const packagedChildNodes: (
    | PrometheonStandardFlowNode
    | PrometheonVisualLoopRouterFlowNode
  )[] = [];
  const visualConsultChipNodes: PrometheonVisualConsultChipFlowNode[] = [];
  const visualRouterLoopIds = new Set<NodeId>();

  const noopAddStep = (_loopNodeId: NodeId): void => undefined;

  for (const flowNode of nodes) {
    const loopGroup = loopGroupByControllerId.get(flowNode.id);
    if (loopGroup !== undefined) {
      const matchesTurn =
        matchesFocusTurn(flowNode.ui_meta?.turn_id) ||
        loopGroup.memberNodeIds.some((memberId) =>
          matchesFocusTurn(effectiveTurnByNodeId.get(memberId)),
        );
      loopPackageNodes.push({
        id: flowNode.id,
        type: 'prometheon-loop-package',
        position: {
          x: loopGroup.bounds.x,
          y: loopGroup.bounds.y,
        },
        style: {
          width: loopGroup.bounds.width,
          height: loopGroup.bounds.height,
        },
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-35 transition-opacity',
        zIndex: 0,
        selected: flowNode.id === selectedNodeId,
        data: {
          flowNode,
          packagedStepCount: loopGroup.memberNodeIds.length,
          onAddStepInsideLoop: onAddStepInsideLoop ?? noopAddStep,
        },
      });
      continue;
    }

    const matchesTurn = matchesFocusTurn(effectiveTurnByNodeId.get(flowNode.id));
    const nodeAgentId = flowNode.ui_meta?.agent_id?.trim() ?? '';
    const isSameAgentHighlighted =
      highlightedAgentId !== null &&
      highlightedAgentId.length > 0 &&
      nodeAgentId === highlightedAgentId;

    const parentGroup = loopParentMap.get(flowNode.id);
    if (parentGroup !== undefined) {
      packagedChildNodes.push({
        id: flowNode.id,
        type: 'prometheon-node',
        parentId: parentGroup.loopNodeId,
        position: {
          x: flowNode.position.x - parentGroup.bounds.x,
          y: flowNode.position.y - parentGroup.bounds.y,
        },
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-35 transition-opacity',
        zIndex: 10,
        selected: flowNode.id === selectedNodeId,
        data: {
          flowNode,
          registry,
          heatMode,
          isSameAgentHighlighted,
        },
      });
      continue;
    }

    topLevelNodes.push({
      id: flowNode.id,
      type: 'prometheon-node',
      position: {
        x: flowNode.position.x,
        y: flowNode.position.y,
      },
      className: matchesTurn
        ? 'transition-opacity'
        : 'opacity-35 transition-opacity',
      zIndex: 5,
      selected: flowNode.id === selectedNodeId,
      data: {
        flowNode,
        registry,
        heatMode,
        isSameAgentHighlighted,
      },
    });
  }

  for (const group of loopGroups) {
    if (group.memberNodeIds.length === 0) {
      continue;
    }
    const hasExplicitLoopRouter = group.memberNodeIds.some(
      (memberId) => nodeById.get(memberId)?.ui_meta?.gate_role === 'LoopRouter',
    );
    if (hasExplicitLoopRouter) {
      continue;
    }
    visualRouterLoopIds.add(group.loopNodeId);
    const matchesLoopTurn =
      matchesFocusTurn(nodeById.get(group.loopNodeId)?.ui_meta?.turn_id) ||
      group.memberNodeIds.some((memberId) =>
        matchesFocusTurn(effectiveTurnByNodeId.get(memberId)),
      );
    packagedChildNodes.push({
      id: `${VISUAL_LOOP_ROUTER_PREFIX}${group.loopNodeId}`,
      type: 'prometheon-visual-loop-router',
      parentId: group.loopNodeId,
      position: {
        x: 16,
        y: Math.max(
          48,
          Math.round(group.bounds.height / 2) - VISUAL_ROUTER_HEIGHT / 2,
        ),
      },
      selectable: false,
      draggable: false,
      focusable: false,
      zIndex: 10,
      className: matchesLoopTurn
        ? 'transition-opacity'
        : 'opacity-35 transition-opacity',
      style: VISUAL_ROUTER_WRAPPER_STYLE,
      data: {
        loopNodeId: group.loopNodeId,
      },
    });
  }

  for (const layout of turnContainers) {
    const turnChips = consultData.chipsByTurnId.get(layout.turn.id);
    if (turnChips === undefined) {
      continue;
    }
    const matchesTurn = matchesFocusTurn(layout.turn.id);
    for (const chip of turnChips) {
      const highlightedByAgentId =
        highlightedAgentId !== null &&
        highlightedAgentId.length > 0 &&
        chip.agentId === highlightedAgentId;
      const highlightedByName =
        highlightedConsultNameLower !== undefined &&
        highlightedConsultNameLower !== null &&
        highlightedConsultNameLower.length > 0 &&
        chip.agentName.trim().toLowerCase() === highlightedConsultNameLower;
      visualConsultChipNodes.push({
        id: chip.chipId,
        type: 'prometheon-visual-consult-chip',
        position: { x: chip.x, y: chip.y },
        selectable: false,
        draggable: false,
        focusable: false,
        zIndex: 12,
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-35 transition-opacity',
        style: VISUAL_CHIP_WRAPPER_STYLE,
        data: {
          turnId: chip.turnId,
          slug: chip.slug,
          agentId: chip.agentId,
          agentName: chip.agentName,
          dotColor: chip.dotColor,
          highlighted: highlightedByAgentId || highlightedByName,
          maxWidthPx: chip.maxWidthPx,
        },
      });
    }
  }

  const workspaceFanOutTargets = new Map<NodeId, Set<NodeId>>();
  for (const edge of edges) {
    const sourceNode = nodeById.get(edge.source_node);
    if (sourceNode !== undefined && isWorkspaceInputNode(sourceNode)) {
      let targets = workspaceFanOutTargets.get(sourceNode.id);
      if (targets === undefined) {
        targets = new Set<NodeId>();
        workspaceFanOutTargets.set(sourceNode.id, targets);
      }
      targets.add(edge.target_node);
    }
  }

  const externalAutoGateIds = new Set<NodeId>();
  for (const node of nodes) {
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    if (isExternalAutoDecisionGate(node, turnId, loopParentMap.has(node.id))) {
      externalAutoGateIds.add(node.id);
    }
  }

  const hasTurns = turnContainers.length > 0;

  const visibleRawEdges = edges.filter((edge) => {
    if (edge.id === selectedEdgeId) {
      return true;
    }
    if (
      hideTalkLines &&
      edge.kind === 'Forward' &&
      edge.interaction === 'Conversation'
    ) {
      return false;
    }
    if (showAllDataWires) {
      return true;
    }
    if (edge.kind === 'LoopBack' || internalLoopEdgeIds.has(edge.id)) {
      return true;
    }
    if (edge.kind === 'Forward' && edge.interaction === 'NextRound') {
      return true;
    }

    const sourceNode = nodeById.get(edge.source_node);
    const srcTurn = effectiveTurnByNodeId.get(edge.source_node) ?? null;
    const tgtTurn = effectiveTurnByNodeId.get(edge.target_node) ?? null;

    // 1. Hide Input broadcast wires crossing turns or Workspace Input fan-out >= 2 targets
    if (sourceNode !== undefined && 'Input' in sourceNode.kind) {
      if (hasTurns && (srcTurn !== null || tgtTurn !== null) && srcTurn !== tgtTurn) {
        return false;
      }
      if (
        isWorkspaceInputNode(sourceNode) &&
        (workspaceFanOutTargets.get(sourceNode.id)?.size ?? 0) >= 2
      ) {
        return false;
      }
    }

    // 2. Hide cross-turn Conversation wires (represented by Consult Chips)
    if (edge.kind === 'Forward' && edge.interaction === 'Conversation') {
      if (srcTurn !== null && tgtTurn !== null && srcTurn !== tgtTurn) {
        return false;
      }
    }

    // 3. Hide cross-turn OutputHandoff wires between different turns or external AutoDecision gates
    if (
      edge.kind === 'Forward' &&
      (edge.interaction === undefined ||
        edge.interaction === null ||
        edge.interaction === 'OutputHandoff')
    ) {
      if (srcTurn !== null && tgtTurn !== null && srcTurn !== tgtTurn) {
        return false;
      }
      if (
        (srcTurn !== null && externalAutoGateIds.has(edge.target_node)) ||
        (tgtTurn !== null && externalAutoGateIds.has(edge.source_node))
      ) {
        return false;
      }
      if (hasTurns && sourceNode !== undefined && 'Start' in sourceNode.kind) {
        return false;
      }
    }

    return true;
  });

  const rfEdges: Edge[] = visibleRawEdges.map((edge) => {
    const isSelected = edge.id === selectedEdgeId;
    const isInternal = internalLoopEdgeIds.has(edge.id);
    const base = toReactFlowEdge(edge, {
      isInternalLoopEdge: isInternal,
      selected: isSelected,
    });

    if (!showAllDataWires) {
      if (
        edge.kind === 'Forward' &&
        edge.source_port === 'continue' &&
        visualRouterLoopIds.has(edge.source_node)
      ) {
        const stroke = isSelected ? '#38bdf8' : '#71717a';
        return {
          ...base,
          source: `${VISUAL_LOOP_ROUTER_PREFIX}${edge.source_node}`,
          sourceHandle: 'router-out',
          type: 'smoothstep',
          style: {
            stroke,
            strokeWidth: isSelected ? 2.2 : 1.5,
            strokeDasharray: '4 3',
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: stroke,
            width: 13,
            height: 13,
          },
        };
      }

      if (
        edge.kind === 'LoopBack' &&
        visualRouterLoopIds.has(edge.target_node)
      ) {
        const stroke = isSelected ? '#f59e0b' : '#d97706';
        return {
          ...base,
          target: `${VISUAL_LOOP_ROUTER_PREFIX}${edge.target_node}`,
          targetHandle: 'router-feedback',
          type: 'smoothstep',
          animated: false,
          style: {
            stroke,
            strokeOpacity: isSelected ? 1 : 0.5,
            strokeWidth: isSelected ? 2.2 : 1.5,
            strokeDasharray: '4 4',
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: stroke,
            width: 13,
            height: 13,
          },
        };
      }
    }

    return base;
  });

  // Consult Chip dotted amber talk-lines
  if (!hideTalkLines) {
    for (const link of consultData.consultLinks) {
      rfEdges.push({
        id: link.id,
        type: 'default',
        source: link.sourceNodeId,
        sourceHandle: '__visual_consult_out__',
        target: link.chipId,
        targetHandle: 'consult-in',
        selectable: false,
        deletable: false,
        focusable: false,
        zIndex: 15,
        style: {
          stroke: '#d97706',
          strokeOpacity: 0.62,
          strokeWidth: 1.35,
          strokeDasharray: '3 4',
        },
      });
    }
  }

  // Macro Pipeline Spine vs raw-wire Start/End visual anchors
  if (!showAllDataWires) {
    const spineEdges = buildMacroSpineEdges({
      nodes,
      edges,
      turnContainers,
      effectiveTurnByNodeId,
      loopParentMap,
      liveTurnPositions,
    });
    rfEdges.push(...spineEdges);
  } else {
    const startNode = nodes.find((node) => 'Start' in node.kind);
    const endNode = nodes.find((node) => 'End' in node.kind);
    const initialTurnContainer = turnContainers[0];
    const finalTurnContainer =
      (endTerminationTurnId !== null
        ? turnContainers.find(
            (container) => container.turn.id === endTerminationTurnId,
          )
        : undefined) ?? turnContainers[turnContainers.length - 1];

    if (
      startNode !== undefined &&
      initialTurnContainer !== undefined &&
      !edges.some((edge) => edge.source_node === startNode.id)
    ) {
      rfEdges.push({
        id: '__visual_start_to_initial_turn__',
        source: startNode.id,
        sourceHandle: 'out',
        target: `${TURN_BG_PREFIX}${initialTurnContainer.turn.id}`,
        targetHandle: 'turn-entry',
        type: 'smoothstep',
        selectable: false,
        deletable: false,
        focusable: false,
        zIndex: 4,
        style: {
          stroke: '#52525b',
          strokeWidth: 1.75,
          strokeDasharray: '5 4',
        },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#71717a',
          width: 14,
          height: 14,
        },
      });
    }

    if (endNode !== undefined && finalTurnContainer !== undefined) {
      rfEdges.push({
        id: VISUAL_END_EDGE_ID,
        source: `${TURN_BG_PREFIX}${finalTurnContainer.turn.id}`,
        sourceHandle: 'turn-exit',
        target: endNode.id,
        targetHandle: 'visual-end-in',
        type: 'smoothstep',
        selectable: false,
        deletable: false,
        focusable: false,
        zIndex: 4,
        style: {
          stroke: '#52525b',
          strokeWidth: 1.75,
          strokeDasharray: '5 4',
        },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#10b981',
          width: 14,
          height: 14,
        },
      });
    }
  }

  return {
    rfNodes: [
      ...turnGroupNodes,
      ...loopPackageNodes,
      ...topLevelNodes,
      ...packagedChildNodes,
      ...visualConsultChipNodes,
    ],
    rfEdges,
    appearancesByAgentId: consultData.appearancesByAgentId,
  };
}

function FlowCanvasInner(props: FlowCanvasProps): ReactElement {
  const {
    registry,
    edgeMode,
    edgeInteraction,
    activeTurnFilter,
    activeRoundFilter,
    hideTalkLines = false,
    paletteAgents,
    onChangeTurnFilter,
    viewMode = 'graph',
    onChangeViewMode,
  } = props;

  // CRITICAL DECOUPLED STATE (SPEC-001 Section 3.5):
  // FlowCanvas subscribes strictly to useFlowGraphStore and NEVER to useRunTelemetryStore.
  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowDescription = useFlowGraphStore((state) => state.description);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);
  const updateNodePosition = useFlowGraphStore(
    (state) => state.updateNodePosition,
  );
  const updateNodePositions = useFlowGraphStore(
    (state) => state.updateNodePositions,
  );
  const removeNode = useFlowGraphStore((state) => state.removeNode);
  const removeEdge = useFlowGraphStore((state) => state.removeEdge);
  const selectNode = useFlowGraphStore((state) => state.selectNode);
  const storeAgents = useAgentRosterStore((state) => state.agents);

  const [rfInstance, setRfInstance] =
    useState<ReactFlowInstance<PrometheonFlowNode> | null>(null);
  const [selectedEdgeSelection, setSelectedEdgeSelection] = useState<{
    readonly flowId: FlowNode['id'];
    readonly edgeId: string;
  } | null>(null);
  const [heatMode, setHeatMode] = useState<FlowCanvasHeatMode>('none');
  const [showAllDataWires, setShowAllDataWires] = useState<boolean>(false);
  const [focusedConsultTarget, setFocusedConsultTarget] = useState<{
    readonly flowId: FlowNode['id'];
    readonly agentId: AgentId | null;
    readonly agentName: string;
  } | null>(null);
  const [quickAddOverlay, setQuickAddOverlay] = useState<{
    readonly flowId: FlowNode['id'];
    readonly state: QuickAddState;
  } | null>(null);
  const [quickAddQuery, setQuickAddQuery] = useState<string>('');
  const [liveTurnDrag, setLiveTurnDrag] = useState<{
    readonly flowId: FlowNode['id'];
    readonly positions: ReadonlyMap<string, NodePosition>;
  }>(() => ({ flowId: '', positions: new Map() }));
  const [flowCheckNotice, setFlowCheckNotice] = useState<{
    readonly flowId: FlowNode['id'];
    readonly label: string;
  } | null>(null);

  const activeFlowCheckLabel =
    flowCheckNotice !== null && flowCheckNotice.flowId === flowId
      ? flowCheckNotice.label
      : null;

  const selectedEdgeId =
    selectedEdgeSelection !== null && selectedEdgeSelection.flowId === flowId
      ? selectedEdgeSelection.edgeId
      : null;

  const setSelectedEdgeId = useCallback(
    (edgeId: string | null): void => {
      setSelectedEdgeSelection(
        edgeId === null ? null : { flowId, edgeId },
      );
    },
    [flowId],
  );

  const quickAddState =
    quickAddOverlay !== null && quickAddOverlay.flowId === flowId
      ? quickAddOverlay.state
      : null;

  const setQuickAddState = useCallback(
    (nextState: QuickAddState | null): void => {
      setQuickAddOverlay(
        nextState === null ? null : { flowId, state: nextState },
      );
    },
    [flowId],
  );

  const liveTurnPositions = useMemo<ReadonlyMap<string, NodePosition>>(
    () =>
      liveTurnDrag.flowId === flowId ? liveTurnDrag.positions : new Map(),
    [liveTurnDrag, flowId],
  );

  const canvasContainerRef = useRef<HTMLDivElement | null>(null);
  const prevTurnFilterRef = useRef<string | null | undefined>(activeTurnFilter);
  const prevRoundFilterRef = useRef<string | null | undefined>(
    activeRoundFilter,
  );

  const currentGraph = useMemo<FlowGraph>(
    () => ({
      id: flowId,
      name: flowName,
      description: flowDescription,
      nodes: [...nodes],
      edges: [...edges],
      ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
    }),
    [flowId, flowName, flowDescription, nodes, edges, flowUiMeta],
  );

  const hasOverlap = useMemo<boolean>(
    () => turnRoundFlowEngine.hasNodeCardOverlap(currentGraph),
    [currentGraph],
  );

  const turnContainers = useMemo<readonly TurnContainerLayout[]>(
    () => turnRoundFlowEngine.computeTurnGroupContainers(currentGraph),
    [currentGraph],
  );

  const endTerminationTurnId = useMemo<string | null>(
    () => deriveEndTerminationTurnId(currentGraph),
    [currentGraph],
  );

  const orderedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const activeRound = useMemo<FlowRoundDef | null>(() => {
    if (activeRoundFilter === undefined || activeRoundFilter === null) {
      return null;
    }
    return (
      flowUiMeta?.rounds?.find((round) => round.id === activeRoundFilter) ??
      null
    );
  }, [activeRoundFilter, flowUiMeta]);

  const roundTurnSet = useMemo<ReadonlySet<string>>(
    () => new Set(activeRound?.turn_ids ?? []),
    [activeRound],
  );

  const availableAgents = useMemo<readonly AgentProfile[]>(() => {
    if (paletteAgents !== undefined && paletteAgents.length > 0) {
      return paletteAgents;
    }
    if (storeAgents.length > 0) {
      return storeAgents;
    }
    return createStarterAgents();
  }, [paletteAgents, storeAgents]);

  // Auto-frame viewport on flow load or instance initialization
  useEffect(() => {
    if (
      flowId.length === 0 ||
      rfInstance === null ||
      typeof rfInstance.fitView !== 'function'
    ) {
      return;
    }
    void rfInstance.fitView({ padding: 0.16, duration: 220 });
  }, [rfInstance, flowId]);

  // Auto-frame viewport when activeTurnFilter changes
  useEffect(() => {
    const previous = prevTurnFilterRef.current;
    prevTurnFilterRef.current = activeTurnFilter;

    if (rfInstance === null || typeof rfInstance.fitView !== 'function') {
      return;
    }

    if (activeTurnFilter !== undefined && activeTurnFilter !== null) {
      void rfInstance.fitView({
        nodes: [{ id: `${TURN_BG_PREFIX}${activeTurnFilter}` }],
        padding: 0.25,
        duration: 240,
      });
    } else if (
      previous !== undefined &&
      previous !== null &&
      activeRound === null
    ) {
      void rfInstance.fitView({ padding: 0.16, duration: 220 });
    }
  }, [rfInstance, activeTurnFilter, activeRound]);

  // Auto-frame viewport when activeRoundFilter changes
  useEffect(() => {
    const previous = prevRoundFilterRef.current;
    prevRoundFilterRef.current = activeRoundFilter;

    if (rfInstance === null || typeof rfInstance.fitView !== 'function') {
      return;
    }

    if (
      activeRoundFilter !== undefined &&
      activeRoundFilter !== null &&
      activeRound !== null
    ) {
      const targetNodes = activeRound.turn_ids.map((turnId) => ({
        id: `${TURN_BG_PREFIX}${turnId}`,
      }));
      if (targetNodes.length > 0) {
        void rfInstance.fitView({
          nodes: targetNodes,
          padding: 0.24,
          duration: 240,
        });
      }
    } else if (
      previous !== undefined &&
      previous !== null &&
      (activeTurnFilter === undefined || activeTurnFilter === null)
    ) {
      void rfInstance.fitView({ padding: 0.16, duration: 220 });
    }
  }, [rfInstance, activeRoundFilter, activeRound, activeTurnFilter]);

  const loopGroups = useMemo<readonly LoopExecutionGroup[]>(
    () => detectLoopExecutionGroups(nodes, edges),
    [nodes, edges],
  );

  const loopGroupByControllerId = useMemo<
    ReadonlyMap<NodeId, LoopExecutionGroup>
  >(() => {
    const map = new Map<NodeId, LoopExecutionGroup>();
    for (const group of loopGroups) {
      map.set(group.loopNodeId, group);
    }
    return map;
  }, [loopGroups]);

  const loopParentMap = useMemo<ReadonlyMap<NodeId, LoopExecutionGroup>>(
    () => getLoopParentMap(loopGroups),
    [loopGroups],
  );

  const internalLoopEdgeIds = useMemo<ReadonlySet<string>>(() => {
    const set = new Set<string>();
    for (const group of loopGroups) {
      for (const edgeId of group.internalEdgeIds) {
        set.add(edgeId);
      }
    }
    return set;
  }, [loopGroups]);

  const handleAddStepInsideLoop = useCallback(
    (loopNodeId: NodeId): void => {
      const state = useFlowGraphStore.getState();
      const nextId = allocateLoopStepNodeId(state.nodes);
      const groups = detectLoopExecutionGroups(state.nodes, state.edges);
      const targetGroup = groups.find(
        (group) => group.loopNodeId === loopNodeId,
      );
      const nextStepNumber = (targetGroup?.memberNodeIds.length ?? 0) + 1;
      const created = registry.nodes.Harness.createDefaultNode(nextId, {
        x: 0,
        y: 0,
      });
      const stepNode: FlowNode = {
        ...created,
        label: `Loop Step ${String(nextStepNumber)}`,
      };
      state.addStepInsideLoop(loopNodeId, stepNode);
    },
    [registry],
  );

  const handleSelectTurn = useCallback(
    (turnId: string): void => {
      if (onChangeTurnFilter !== undefined) {
        onChangeTurnFilter(activeTurnFilter === turnId ? null : turnId);
        return;
      }
      if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
        void rfInstance.fitView({
          nodes: [{ id: `${TURN_BG_PREFIX}${turnId}` }],
          padding: 0.25,
          duration: 240,
        });
      }
    },
    [onChangeTurnFilter, activeTurnFilter, rfInstance],
  );

  const handleRenameTurn = useCallback(
    (turnId: string, nextTitle: string): void => {
      useFlowGraphStore.getState().renameFlowTurn(turnId, nextTitle);
    },
    [],
  );

  const handleAddAgentToTurn = useCallback(
    (turnId: string): void => {
      const storeState = useFlowGraphStore.getState();
      const agent = availableAgents[0];
      if (agent === undefined) {
        return;
      }
      const turnMembers = storeState.nodes.filter(
        (node) => node.ui_meta?.turn_id === turnId,
      );
      const layout = turnContainers.find((entry) => entry.turn.id === turnId);
      let candidateX = layout !== undefined ? layout.x + 36 : 160;
      let candidateY = layout !== undefined ? layout.y + 64 : 160;
      if (turnMembers.length > 0) {
        const rightmost = turnMembers.reduce((best, node) =>
          node.position.x > best.position.x ? node : best,
        );
        candidateX = rightmost.position.x + 252;
        candidateY = rightmost.position.y;
      }
      let guard = 0;
      while (
        guard < 24 &&
        storeState.nodes.some(
          (node) =>
            Math.abs(node.position.x - candidateX) < 232 &&
            Math.abs(node.position.y - candidateY) < 120,
        )
      ) {
        candidateY += 136;
        guard += 1;
      }

      const created = storeState.addAgentProfileNode(
        agent,
        { x: candidateX, y: candidateY },
        turnId,
      );
      storeState.selectNode(created.id);
      setSelectedEdgeId(null);
    },
    [availableAgents, turnContainers, setSelectedEdgeId],
  );

  const selectedFlowNode = useMemo<FlowNode | null>(
    () =>
      selectedNodeId !== null
        ? (nodes.find((node) => node.id === selectedNodeId) ?? null)
        : null,
    [nodes, selectedNodeId],
  );

  const activeConsultTarget =
    focusedConsultTarget !== null && focusedConsultTarget.flowId === flowId
      ? focusedConsultTarget
      : null;

  const highlightedAgentId = useMemo<AgentId | null>(() => {
    const selectedAgentId = selectedFlowNode?.ui_meta?.agent_id?.trim() ?? '';
    if (selectedAgentId.length > 0) {
      return selectedAgentId;
    }
    return activeConsultTarget?.agentId ?? null;
  }, [selectedFlowNode, activeConsultTarget]);

  const highlightedConsultNameLower = useMemo<string | null>(() => {
    if (
      selectedFlowNode !== null &&
      (selectedFlowNode.ui_meta?.agent_id?.trim() ?? '').length > 0
    ) {
      return null;
    }
    if (
      activeConsultTarget !== null &&
      activeConsultTarget.agentId === null &&
      activeConsultTarget.agentName.trim().length > 0
    ) {
      return activeConsultTarget.agentName.trim().toLowerCase();
    }
    return null;
  }, [selectedFlowNode, activeConsultTarget]);

  const topology = useMemo<FlowCanvasTopologyResult>(
    () =>
      buildFlowCanvasTopology({
        graph: currentGraph,
        turnContainers,
        endTerminationTurnId,
        loopGroups,
        loopGroupByControllerId,
        loopParentMap,
        internalLoopEdgeIds,
        availableAgents,
        liveTurnPositions,
        selectedNodeId,
        selectedEdgeId,
        highlightedAgentId,
        highlightedConsultNameLower,
        activeTurnFilter,
        activeRound,
        roundTurnSet,
        hideTalkLines,
        showAllDataWires,
        heatMode,
        registry,
        onAddStepInsideLoop: handleAddStepInsideLoop,
        onSelectTurn: handleSelectTurn,
        onAddAgentToTurn: handleAddAgentToTurn,
        onRenameTurn: handleRenameTurn,
      }),
    [
      currentGraph,
      turnContainers,
      endTerminationTurnId,
      loopGroups,
      loopGroupByControllerId,
      loopParentMap,
      internalLoopEdgeIds,
      availableAgents,
      liveTurnPositions,
      selectedNodeId,
      selectedEdgeId,
      highlightedAgentId,
      highlightedConsultNameLower,
      activeTurnFilter,
      activeRound,
      roundTurnSet,
      hideTalkLines,
      showAllDataWires,
      heatMode,
      registry,
      handleAddStepInsideLoop,
      handleSelectTurn,
      handleAddAgentToTurn,
      handleRenameTurn,
    ],
  );

  const rfNodes = useMemo<PrometheonFlowNode[]>(
    () => [...topology.rfNodes],
    [topology],
  );

  const rfEdges = useMemo<Edge[]>(
    () => [...topology.rfEdges],
    [topology],
  );

  const appearancesByAgentId = topology.appearancesByAgentId;

  const onNodesChange = useCallback<OnNodesChange<PrometheonFlowNode>>(
    (changes) => {
      const movedLoopIds = new Set<NodeId>();
      const batchUpdates = new Map<
        NodeId,
        { readonly x: number; readonly y: number }
      >();

      // Pass 0: handle draggable TurnGroupContainer drags
      for (const change of changes) {
        if (
          change.type !== 'position' ||
          change.position === undefined ||
          !change.id.startsWith(TURN_BG_PREFIX)
        ) {
          continue;
        }
        const turnId = change.id.slice(TURN_BG_PREFIX.length);
        const layout = turnContainers.find((item) => item.turn.id === turnId);
        if (layout === undefined) {
          continue;
        }
        const nextPos = change.position;
        const dx = nextPos.x - layout.x;
        const dy = nextPos.y - layout.y;
        if (Math.abs(dx) >= 20 || Math.abs(dy) >= 20) {
          useFlowGraphStore.getState().moveTurnNodes(turnId, dx, dy);
          setLiveTurnDrag((prev) => {
            if (prev.flowId !== flowId || !prev.positions.has(turnId)) {
              return prev;
            }
            const next = new Map(prev.positions);
            next.delete(turnId);
            return { flowId, positions: next };
          });
        } else if (change.dragging === true) {
          setLiveTurnDrag((prev) => {
            const base =
              prev.flowId === flowId ? prev.positions : new Map<string, NodePosition>();
            const next = new Map(base);
            next.set(turnId, { x: nextPos.x, y: nextPos.y });
            return { flowId, positions: next };
          });
        } else {
          if (dx !== 0 || dy !== 0) {
            useFlowGraphStore.getState().moveTurnNodes(turnId, dx, dy);
          }
          setLiveTurnDrag((prev) => {
            if (prev.flowId !== flowId || !prev.positions.has(turnId)) {
              return prev;
            }
            const next = new Map(prev.positions);
            next.delete(turnId);
            return { flowId, positions: next };
          });
        }
      }

      // Pass 1: move LoopController packages and all packaged members atomically
      for (const change of changes) {
        if (
          change.type !== 'position' ||
          change.position === undefined ||
          change.id.startsWith(TURN_BG_PREFIX) ||
          change.id.startsWith(VISUAL_PREFIX)
        ) {
          continue;
        }
        const loopGroup = loopGroupByControllerId.get(change.id);
        if (loopGroup === undefined) {
          continue;
        }
        const dx = change.position.x - loopGroup.bounds.x;
        const dy = change.position.y - loopGroup.bounds.y;
        if (dx !== 0 || dy !== 0) {
          movedLoopIds.add(loopGroup.loopNodeId);
          const currentNodes = useFlowGraphStore.getState().nodes;
          const affectedIds = new Set<NodeId>([
            loopGroup.loopNodeId,
            ...loopGroup.memberNodeIds,
          ]);
          for (const node of currentNodes) {
            if (affectedIds.has(node.id)) {
              batchUpdates.set(node.id, {
                x: node.position.x + dx,
                y: node.position.y + dy,
              });
            }
          }
        }
      }

      // Pass 2: handle packaged child drags, top-level drags, and node removals
      for (const change of changes) {
        if (change.type === 'position' && change.position !== undefined) {
          if (
            change.id.startsWith(TURN_BG_PREFIX) ||
            change.id.startsWith(VISUAL_PREFIX) ||
            loopGroupByControllerId.has(change.id)
          ) {
            continue;
          }
          const parentGroup = loopParentMap.get(change.id);
          if (parentGroup !== undefined) {
            if (movedLoopIds.has(parentGroup.loopNodeId)) {
              continue;
            }
            batchUpdates.set(change.id, {
              x: parentGroup.bounds.x + change.position.x,
              y: parentGroup.bounds.y + change.position.y,
            });
            continue;
          }
          batchUpdates.set(change.id, {
            x: change.position.x,
            y: change.position.y,
          });
        } else if (
          change.type === 'remove' &&
          !change.id.startsWith(TURN_BG_PREFIX) &&
          !change.id.startsWith(VISUAL_PREFIX)
        ) {
          removeNode(change.id);
        }
      }

      if (batchUpdates.size === 1) {
        const first = batchUpdates.entries().next();
        if (!first.done) {
          updateNodePosition(first.value[0], first.value[1]);
        }
      } else if (batchUpdates.size > 1) {
        const updates: NodePositionUpdate[] = [];
        for (const [nodeId, position] of batchUpdates) {
          updates.push({ nodeId, position });
        }
        updateNodePositions(updates);
      }
    },
    [
      flowId,
      turnContainers,
      loopGroupByControllerId,
      loopParentMap,
      updateNodePosition,
      updateNodePositions,
      removeNode,
    ],
  );

  const onEdgesChange = useCallback<OnEdgesChange>(
    (changes) => {
      for (const change of changes) {
        if (change.type === 'remove') {
          removeEdge(change.id);
          if (selectedEdgeId === change.id) {
            setSelectedEdgeId(null);
          }
        }
      }
    },
    [removeEdge, selectedEdgeId, setSelectedEdgeId],
  );

  const onConnect = useCallback(
    (connection: Connection): void => {
      handleCanvasConnection(connection, edgeMode, edgeInteraction);
    },
    [edgeMode, edgeInteraction],
  );

  const onNodeClick = useCallback(
    (_event: unknown, node: PrometheonFlowNode): void => {
      if (node.type === 'prometheon-turn-group') {
        return;
      }
      if (node.type === 'prometheon-visual-loop-router') {
        setFlowCheckNotice(null);
        setFocusedConsultTarget(null);
        setSelectedEdgeId(null);
        setQuickAddState(null);
        selectNode(node.data.loopNodeId);
        return;
      }
      if (node.type === 'prometheon-visual-consult-chip') {
        const { agentId, agentName } = node.data;
        const turnCount =
          agentId !== null
            ? (appearancesByAgentId.get(agentId)?.size ?? 1)
            : 1;
        const noticeLabel =
          agentId !== null
            ? turnCount === 1
              ? `Same agent: ${agentName} · active in 1 turn`
              : `Same agent: ${agentName} · active across ${String(turnCount)} turns`
            : `Consult partner: ${agentName}`;

        setSelectedEdgeId(null);
        setQuickAddState(null);
        selectNode(null);
        setFocusedConsultTarget({
          flowId,
          agentId,
          agentName,
        });
        setFlowCheckNotice({
          flowId,
          label: noticeLabel,
        });

        if (
          agentId !== null &&
          rfInstance !== null &&
          typeof rfInstance.fitView === 'function'
        ) {
          const matchingWorkingNodes = nodes.filter(
            (entry) => entry.ui_meta?.agent_id === agentId,
          );
          if (matchingWorkingNodes.length > 0) {
            void rfInstance.fitView({
              nodes: [
                ...matchingWorkingNodes.map((entry) => ({ id: entry.id })),
                { id: node.id },
              ],
              padding: 0.25,
              duration: 240,
            });
          }
        }
        return;
      }
      if (
        node.type === 'prometheon-node' &&
        ('Start' in node.data.flowNode.kind ||
          'End' in node.data.flowNode.kind)
      ) {
        selectNode(null);
        setFocusedConsultTarget(null);
        setSelectedEdgeId(null);
        setQuickAddState(null);
        const initialTurnContainer = turnContainers[0];
        if (initialTurnContainer !== undefined) {
          onChangeTurnFilter?.(initialTurnContainer.turn.id);
          if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
            void rfInstance.fitView({
              nodes: [
                { id: node.id },
                { id: `${TURN_BG_PREFIX}${initialTurnContainer.turn.id}` },
              ],
              padding: 0.24,
              duration: 260,
            });
          }
          setFlowCheckNotice({
            flowId,
            label: `Checking flow from ${initialTurnContainer.turn.title}`,
          });
        }
        return;
      }
      setFlowCheckNotice(null);
      setFocusedConsultTarget(null);
      setSelectedEdgeId(null);
      setQuickAddState(null);
      selectNode(node.id);
    },
    [
      selectNode,
      setSelectedEdgeId,
      setQuickAddState,
      turnContainers,
      onChangeTurnFilter,
      rfInstance,
      flowId,
      appearancesByAgentId,
      nodes,
    ],
  );

  const onEdgeClick = useCallback(
    (_event: unknown, edge: Edge): void => {
      if (edge.id.startsWith(VISUAL_PREFIX)) {
        return;
      }
      setFocusedConsultTarget(null);
      setSelectedEdgeId(edge.id);
      setQuickAddState(null);
      selectNode(null);
    },
    [selectNode, setSelectedEdgeId, setQuickAddState],
  );

  const onPaneClick = useCallback((): void => {
    selectNode(null);
    setSelectedEdgeId(null);
    setQuickAddState(null);
    setFlowCheckNotice(null);
    setFocusedConsultTarget(null);
  }, [selectNode, setSelectedEdgeId, setQuickAddState]);

  const handleDragOver = useCallback(
    (event: DragEvent<HTMLDivElement>): void => {
      event.preventDefault();
      if (event.dataTransfer !== null) {
        event.dataTransfer.dropEffect = 'copy';
      }
    },
    [],
  );

  const handleDrop = useCallback(
    (event: DragEvent<HTMLDivElement>): void => {
      event.preventDefault();
      const rawPayload = event.dataTransfer?.getData(FLOW_PALETTE_MIME_TYPE) ?? '';
      const payload = parseFlowPaletteDropPayload(rawPayload);
      if (payload === null) {
        return;
      }

      let dropPosition: NodePosition = {
        x: event.clientX > 0 ? event.clientX : 260,
        y: event.clientY > 0 ? event.clientY : 220,
      };
      if (
        rfInstance !== null &&
        typeof rfInstance.screenToFlowPosition === 'function'
      ) {
        const converted = rfInstance.screenToFlowPosition({
          x: event.clientX,
          y: event.clientY,
        });
        if (Number.isFinite(converted.x) && Number.isFinite(converted.y)) {
          dropPosition = converted;
        }
      }

      const storeState = useFlowGraphStore.getState();
      const containingTurnId = findContainingTurnId(
        turnContainers,
        dropPosition,
      );
      const resolvedTurnId =
        containingTurnId ??
        activeTurnFilter ??
        storeState.flowUiMeta?.turns[0]?.id ??
        null;

      if (payload.type === 'agent') {
        const agent = availableAgents.find((item) => item.id === payload.agentId);
        if (agent !== undefined) {
          storeState.addAgentProfileNode(agent, dropPosition, resolvedTurnId);
        }
        return;
      }

      const createdNode = createPaletteFlowNode({
        registry,
        existingNodes: storeState.nodes,
        kind: payload.kind,
        position: dropPosition,
        turnId: resolvedTurnId,
        roundId: storeState.flowUiMeta?.active_round_id ?? null,
      });
      storeState.addNode(createdNode);
      storeState.selectNode(createdNode.id);
    },
    [rfInstance, turnContainers, activeTurnFilter, availableAgents, registry],
  );

  const handleTidyLayout = useCallback((): void => {
    useFlowGraphStore.getState().autoLayoutGraph();
    if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
      void rfInstance.fitView({ padding: 0.16, duration: 240 });
    }
  }, [rfInstance]);

  const handleFitView = useCallback((): void => {
    if (rfInstance !== null && typeof rfInstance.fitView === 'function') {
      void rfInstance.fitView({ padding: 0.16, duration: 240 });
    }
  }, [rfInstance]);

  const openQuickAddAt = useCallback(
    (clientX: number, clientY: number, useAllocatedFallback: boolean): void => {
      const rect = canvasContainerRef.current?.getBoundingClientRect();
      const rawLeft = rect !== undefined ? clientX - rect.left : 16;
      const rawTop = rect !== undefined ? clientY - rect.top : 52;
      const maxLeft = rect !== undefined && rect.width > 300 ? rect.width - 280 : 320;
      const maxTop = rect !== undefined && rect.height > 320 ? rect.height - 280 : 280;
      const left = Math.max(12, Math.min(rawLeft, maxLeft));
      const top = Math.max(12, Math.min(rawTop, maxTop));

      let flowPosition: NodePosition = useAllocatedFallback
        ? allocateNextPalettePosition(useFlowGraphStore.getState().nodes.length)
        : {
            x: clientX > 0 ? clientX : 260,
            y: clientY > 0 ? clientY : 220,
          };

      if (
        !useAllocatedFallback &&
        rfInstance !== null &&
        typeof rfInstance.screenToFlowPosition === 'function'
      ) {
        const converted = rfInstance.screenToFlowPosition({
          x: clientX,
          y: clientY,
        });
        if (Number.isFinite(converted.x) && Number.isFinite(converted.y)) {
          flowPosition = converted;
        }
      }

      setQuickAddQuery('');
      setQuickAddState({ left, top, flowPosition });
    },
    [rfInstance, setQuickAddState],
  );

  const handleCanvasDoubleClick = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>): void => {
      const target = event.target;
      if (!(target instanceof Element)) {
        return;
      }
      if (
        target.closest('.react-flow__pane') === null ||
        target.closest('.react-flow__node') !== null ||
        target.closest('.react-flow__edge') !== null
      ) {
        return;
      }
      openQuickAddAt(event.clientX, event.clientY, false);
    },
    [openQuickAddAt],
  );

  const quickAddItems = useMemo<readonly QuickAddItem[]>(() => {
    const agentItems: QuickAddItem[] = availableAgents.map((agent) => {
      const runtimeSubtitle =
        agent.runtime.runtime_kind === 'cli_harness'
          ? `${agent.runtime.provider} · ${agent.runtime.model}`
          : agent.runtime.source_path;
      return {
        kind: 'agent',
        id: `quick-agent-${agent.id}`,
        agent,
        label: agent.name,
        subtitle: `${agent.role} · ${runtimeSubtitle}`,
        testId: `quick-add-agent-${agent.id}`,
      };
    });
    const combined = [...QUICK_ADD_NODE_OPTIONS, ...agentItems];
    const query = quickAddQuery.trim().toLowerCase();
    if (query.length === 0) {
      return combined;
    }
    return combined.filter(
      (item) =>
        item.label.toLowerCase().includes(query) ||
        item.subtitle.toLowerCase().includes(query),
    );
  }, [availableAgents, quickAddQuery]);

  const insertQuickAddItem = useCallback(
    (item: QuickAddItem): void => {
      if (quickAddState === null) {
        return;
      }
      const storeState = useFlowGraphStore.getState();
      const containingTurnId = findContainingTurnId(
        turnContainers,
        quickAddState.flowPosition,
      );
      const resolvedTurnId =
        containingTurnId ??
        activeTurnFilter ??
        storeState.flowUiMeta?.turns[0]?.id ??
        null;

      if (item.kind === 'agent') {
        const created = storeState.addAgentProfileNode(
          item.agent,
          quickAddState.flowPosition,
          resolvedTurnId,
        );
        storeState.selectNode(created.id);
      } else {
        const createdNode = createPaletteFlowNode({
          registry,
          existingNodes: storeState.nodes,
          kind: item.nodeKind,
          position: quickAddState.flowPosition,
          turnId: resolvedTurnId,
          roundId: storeState.flowUiMeta?.active_round_id ?? null,
        });
        storeState.addNode(createdNode);
        storeState.selectNode(createdNode.id);
      }

      setSelectedEdgeId(null);
      setQuickAddState(null);
    },
    [
      quickAddState,
      turnContainers,
      activeTurnFilter,
      registry,
      setSelectedEdgeId,
      setQuickAddState,
    ],
  );

  const selectedEdge = useMemo<FlowEdge | null>(
    () =>
      selectedEdgeId !== null
        ? (edges.find((edge) => edge.id === selectedEdgeId) ?? null)
        : null,
    [edges, selectedEdgeId],
  );

  const selectedAgentTurnCount = useMemo<number>(() => {
    const agentId = selectedFlowNode?.ui_meta?.agent_id?.trim() ?? '';
    if (agentId.length === 0) {
      return 0;
    }
    return appearancesByAgentId.get(agentId)?.size ?? 0;
  }, [selectedFlowNode, appearancesByAgentId]);

  const nodeLabelById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    for (const node of nodes) {
      map.set(node.id, node.label);
    }
    return map;
  }, [nodes]);

  const hasVisualEndEdge = useMemo<boolean>(
    () => rfEdges.some((edge) => edge.id === VISUAL_END_EDGE_ID),
    [rfEdges],
  );

  return (
    <div
      ref={canvasContainerRef}
      data-testid="flow-canvas"
      data-edge-mode={edgeMode}
      data-edge-interaction={edgeInteraction ?? 'OutputHandoff'}
      data-hide-talk-lines={hideTalkLines ? 'true' : 'false'}
      data-show-data-wires={showAllDataWires ? 'true' : 'false'}
      data-heat-mode={heatMode}
      data-visual-end-edge-id={hasVisualEndEdge ? VISUAL_END_EDGE_ID : ''}
      onDragOver={handleDragOver}
      onDrop={handleDrop}
      onDoubleClick={handleCanvasDoubleClick}
      className="relative h-full w-full bg-[#0b0b0d]"
    >
      {/* Top-Left + Quick Add Trigger */}
      <div className="absolute left-3 top-3 z-20 flex items-center gap-1.5">
        <button
          type="button"
          data-testid="flow-canvas-quick-add-trigger"
          onClick={(): void => {
            if (quickAddState !== null) {
              setQuickAddState(null);
              return;
            }
            openQuickAddAt(16, 52, true);
          }}
          className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#121215]/90 px-2.5 text-xs font-medium text-zinc-200 shadow-lg backdrop-blur-md transition-colors hover:border-zinc-600 hover:bg-zinc-900 hover:text-zinc-100"
        >
          <Plus className="h-3.5 w-3.5 text-sky-400" aria-hidden="true" />
          <span>Quick add</span>
        </button>

        {activeFlowCheckLabel !== null ? (
          <div
            data-testid="flow-canvas-check-chip"
            className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-emerald-500/35 bg-emerald-500/10 px-2.5 text-[11px] font-medium text-emerald-200 shadow-lg backdrop-blur-md"
          >
            <span>{activeFlowCheckLabel}</span>
            <button
              type="button"
              aria-label="Clear flow check focus"
              onClick={(): void => {
                setFlowCheckNotice(null);
                setFocusedConsultTarget(null);
                onChangeTurnFilter?.(null);
              }}
              className="inline-flex h-4 w-4 cursor-pointer items-center justify-center rounded text-emerald-300/80 hover:bg-emerald-500/20 hover:text-emerald-100"
            >
              <X className="h-2.5 w-2.5" aria-hidden="true" />
            </button>
          </div>
        ) : null}
      </div>

      {/* Top-Right Floating Canvas HUD Toolbar */}
      <div
        data-testid="flow-canvas-hud"
        className="absolute right-3 top-3 z-20 flex flex-wrap items-center gap-1.5 rounded-xl border border-zinc-800/90 bg-[#121215]/90 p-1.5 shadow-xl backdrop-blur-md"
      >
        {hasOverlap ? (
          <button
            type="button"
            data-testid="flow-canvas-fix-overlap"
            onClick={handleTidyLayout}
            className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-lg border border-amber-500/40 bg-amber-500/15 px-2.5 text-[11px] font-medium text-amber-200 transition-colors hover:bg-amber-500/25"
          >
            <AlertTriangle className="h-3 w-3" aria-hidden="true" />
            <span>Overlap detected · Tidy</span>
          </button>
        ) : null}

        <button
          type="button"
          data-testid="flow-canvas-auto-layout"
          onClick={handleTidyLayout}
          className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#0b0b0d]/90 px-2.5 text-[11px] font-medium text-zinc-200 transition-colors hover:border-zinc-600 hover:bg-zinc-900"
        >
          <Sparkles className="h-3 w-3 text-sky-400" aria-hidden="true" />
          <span>Tidy layout</span>
        </button>

        <button
          type="button"
          data-testid="flow-canvas-fit-view"
          onClick={handleFitView}
          className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-lg border border-zinc-800 bg-[#0b0b0d]/90 px-2 text-[11px] font-medium text-zinc-300 transition-colors hover:border-zinc-600 hover:bg-zinc-900 hover:text-zinc-100"
        >
          <Maximize2 className="h-3 w-3" aria-hidden="true" />
          <span>Fit</span>
        </button>

        <button
          type="button"
          data-testid="flow-canvas-toggle-data-wires"
          aria-pressed={showAllDataWires}
          title={
            showAllDataWires
              ? 'Hide cross-turn broadcast data wires'
              : 'Show all raw port-to-port data wires'
          }
          onClick={(): void => {
            setShowAllDataWires((prev) => !prev);
          }}
          className={
            showAllDataWires
              ? 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-lg border border-sky-500/45 bg-sky-500/15 px-2.5 text-[11px] font-medium text-sky-200 transition-colors hover:bg-sky-500/25'
              : 'inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#0b0b0d]/90 px-2.5 text-[11px] font-medium text-zinc-300 transition-colors hover:border-zinc-600 hover:bg-zinc-900 hover:text-zinc-100'
          }
        >
          <Network className="h-3 w-3" aria-hidden="true" />
          <span>Data wires</span>
        </button>

        <div className="inline-flex h-7 items-center gap-1 rounded-lg border border-zinc-800 bg-[#0b0b0d]/90 px-2 text-[11px] text-zinc-300">
          <Flame className="h-3 w-3 text-amber-400" aria-hidden="true" />
          <select
            aria-label="Flow heat overlay"
            data-testid="flow-canvas-heat-select"
            value={heatMode}
            onChange={(event): void => {
              const raw = event.currentTarget.value;
              if (isFlowCanvasHeatMode(raw)) {
                setHeatMode(raw);
              }
            }}
            className="cursor-pointer bg-transparent text-[11px] text-zinc-200 focus:outline-none"
          >
            <option value="none" className="bg-[#121215]">
              No heat
            </option>
            <option value="tokens" className="bg-[#121215]">
              Token heat
            </option>
            <option value="iterations" className="bg-[#121215]">
              Iteration heat
            </option>
          </select>
        </div>

        {onChangeViewMode !== undefined ? (
          <div
            role="group"
            aria-label="Flow view mode"
            className="inline-flex items-center rounded-lg border border-zinc-800 bg-[#0b0b0d]/90 p-0.5"
          >
            <button
              type="button"
              data-testid="flow-view-mode-graph"
              aria-pressed={viewMode === 'graph'}
              onClick={(): void => {
                onChangeViewMode('graph');
              }}
              className={
                viewMode === 'graph'
                  ? 'inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-zinc-800 px-2 text-[11px] font-semibold text-zinc-100'
                  : 'inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-zinc-400 hover:text-zinc-200'
              }
            >
              <LayoutGrid className="h-3 w-3" aria-hidden="true" />
              <span>Graph</span>
            </button>
            <button
              type="button"
              data-testid="flow-view-mode-list"
              aria-pressed={viewMode === 'list'}
              onClick={(): void => {
                onChangeViewMode('list');
              }}
              className={
                viewMode === 'list'
                  ? 'inline-flex h-6 cursor-pointer items-center gap-1 rounded-md bg-zinc-800 px-2 text-[11px] font-semibold text-zinc-100'
                  : 'inline-flex h-6 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-zinc-400 hover:text-zinc-200'
              }
            >
              <List className="h-3 w-3" aria-hidden="true" />
              <span>List</span>
            </button>
          </div>
        ) : null}
      </div>

      {/* Double-Click / Quick-Add Floating Popover */}
      {quickAddState !== null ? (
        <div
          data-testid="flow-canvas-quick-add-popover"
          style={{
            left: `${String(quickAddState.left)}px`,
            top: `${String(quickAddState.top)}px`,
          }}
          className="absolute z-30 w-72 overflow-hidden rounded-xl border border-zinc-700/90 bg-[#121215]/95 shadow-2xl backdrop-blur-md"
        >
          <div className="flex items-center gap-2 border-b border-zinc-800 px-2.5 py-2">
            <Search
              className="h-3.5 w-3.5 shrink-0 text-zinc-500"
              aria-hidden="true"
            />
            <input
              type="text"
              autoFocus
              aria-label="Quick add search"
              data-testid="flow-quick-add-search"
              value={quickAddQuery}
              onChange={(event): void => {
                setQuickAddQuery(event.currentTarget.value);
              }}
              onKeyDown={(event): void => {
                if (event.key === 'Escape') {
                  event.preventDefault();
                  setQuickAddState(null);
                } else if (event.key === 'Enter') {
                  event.preventDefault();
                  const firstMatch = quickAddItems[0];
                  if (firstMatch !== undefined) {
                    insertQuickAddItem(firstMatch);
                  }
                }
              }}
              placeholder="Search agents or nodes..."
              className="min-w-0 flex-1 bg-transparent text-xs text-zinc-100 placeholder:text-zinc-500 focus:outline-none"
            />
            <button
              type="button"
              aria-label="Close quick add"
              data-testid="flow-quick-add-close"
              onClick={(): void => {
                setQuickAddState(null);
              }}
              className="inline-flex h-5 w-5 cursor-pointer items-center justify-center rounded text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100"
            >
              <X className="h-3 w-3" aria-hidden="true" />
            </button>
          </div>
          <div className="prometheon-sidebar-scroll max-h-64 space-y-1 overflow-y-auto p-1.5">
            {quickAddItems.length === 0 ? (
              <div className="px-2 py-4 text-center text-xs text-zinc-500">
                No matching nodes or agents.
              </div>
            ) : (
              quickAddItems.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  data-testid={item.testId}
                  onClick={(): void => {
                    insertQuickAddItem(item);
                  }}
                  className="flex w-full cursor-pointer items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition-colors hover:bg-zinc-800/80"
                >
                  {item.kind === 'node' ? (
                    item.nodeKind === 'Input' ? (
                      <FileInput
                        className="h-3.5 w-3.5 shrink-0 text-sky-400"
                        aria-hidden="true"
                      />
                    ) : item.nodeKind === 'LoopController' ? (
                      <Repeat
                        className="h-3.5 w-3.5 shrink-0 text-amber-400"
                        aria-hidden="true"
                      />
                    ) : (
                      <Diamond
                        className="h-3.5 w-3.5 shrink-0 text-zinc-300"
                        aria-hidden="true"
                      />
                    )
                  ) : (
                    <span
                      aria-hidden="true"
                      className="h-2 w-2 shrink-0 rounded-full bg-cyan-400"
                    />
                  )}
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-xs font-medium text-zinc-100">
                      {item.label}
                    </div>
                    <div className="truncate text-[10px] text-zinc-400">
                      {item.subtitle}
                    </div>
                  </div>
                </button>
              ))
            )}
          </div>
        </div>
      ) : null}

      {/* Floating Edge Quick-Action Bar */}
      {selectedEdge !== null ? (
        <div
          data-testid="flow-edge-quick-bar"
          className="absolute bottom-4 left-1/2 z-20 flex -translate-x-1/2 flex-wrap items-center gap-1.5 rounded-xl border border-zinc-700/90 bg-[#121215]/95 px-3 py-2 shadow-2xl backdrop-blur-md"
        >
          <span className="mr-1 text-xs font-medium text-zinc-300">
            {`${nodeLabelById.get(selectedEdge.source_node) ?? selectedEdge.source_node} → ${nodeLabelById.get(selectedEdge.target_node) ?? selectedEdge.target_node}`}
          </span>

          <button
            type="button"
            data-testid="edge-quick-mode-handoff"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(
                  selectedEdge.id,
                  'Forward',
                  'OutputHandoff',
                );
            }}
            className={
              selectedEdge.kind === 'Forward' &&
              (selectedEdge.interaction === undefined ||
                selectedEdge.interaction === null ||
                selectedEdge.interaction === 'OutputHandoff')
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-sky-500/20 px-2 text-[11px] font-semibold text-sky-200'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100'
            }
          >
            <ArrowRight className="h-3 w-3" aria-hidden="true" />
            <span>Output</span>
          </button>

          <button
            type="button"
            data-testid="edge-quick-mode-talk"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(
                  selectedEdge.id,
                  'Forward',
                  'Conversation',
                );
            }}
            className={
              selectedEdge.kind === 'Forward' &&
              selectedEdge.interaction === 'Conversation'
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-amber-500/20 px-2 text-[11px] font-semibold text-amber-200'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100'
            }
          >
            <MessageSquare className="h-3 w-3" aria-hidden="true" />
            <span>Talk line</span>
          </button>

          <button
            type="button"
            data-testid="edge-quick-mode-next-round"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(
                  selectedEdge.id,
                  'Forward',
                  'NextRound',
                );
            }}
            className={
              selectedEdge.kind === 'Forward' &&
              selectedEdge.interaction === 'NextRound'
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-slate-500/25 px-2 text-[11px] font-semibold text-slate-200'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100'
            }
          >
            <CornerDownRight className="h-3 w-3" aria-hidden="true" />
            <span>Next round</span>
          </button>

          <button
            type="button"
            data-testid="edge-quick-mode-loopback"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .updateEdgeModeAndInteraction(selectedEdge.id, 'LoopBack');
            }}
            className={
              selectedEdge.kind === 'LoopBack'
                ? 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-amber-500/20 px-2 text-[11px] font-semibold text-amber-200'
                : 'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-zinc-400 hover:bg-zinc-800 hover:text-zinc-100'
            }
          >
            <Repeat className="h-3 w-3" aria-hidden="true" />
            <span>Loop back</span>
          </button>

          <button
            type="button"
            data-testid="edge-quick-delete"
            onClick={(): void => {
              removeEdge(selectedEdge.id);
              setSelectedEdgeId(null);
            }}
            className="ml-1 inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-[11px] font-medium text-rose-300 transition-colors hover:border-rose-500/40 hover:bg-rose-500/15"
          >
            <Trash2 className="h-3 w-3" aria-hidden="true" />
            <span>Delete edge</span>
          </button>
        </div>
      ) : null}

      {/* Floating Selected Node Quick-Actions Bar */}
      {selectedFlowNode !== null &&
      selectedEdge === null &&
      !('Start' in selectedFlowNode.kind) &&
      !('End' in selectedFlowNode.kind) ? (
        <div
          data-testid="flow-node-quick-bar"
          className="absolute bottom-4 left-1/2 z-20 flex -translate-x-1/2 flex-wrap items-center gap-2 rounded-xl border border-zinc-700/90 bg-[#121215]/95 px-3 py-2 shadow-2xl backdrop-blur-md"
        >
          <span className="max-w-44 truncate text-xs font-semibold text-zinc-100">
            {selectedFlowNode.label}
          </span>

          {selectedAgentTurnCount >= 2 ? (
            <span
              data-testid="same-agent-multi-turn-badge"
              className="inline-flex h-6 items-center rounded-full border border-amber-500/35 bg-amber-500/10 px-2 text-[10px] font-medium text-amber-200"
            >
              {`Same agent · ${String(selectedAgentTurnCount)} turns`}
            </span>
          ) : null}

          <button
            type="button"
            data-testid="node-quick-connect-agent"
            onClick={(): void => {
              useFlowGraphStore
                .getState()
                .quickConnectNewAgent(
                  selectedFlowNode.id,
                  availableAgents[0],
                );
            }}
            className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-700 bg-[#0b0b0d] px-2.5 text-[11px] font-medium text-zinc-100 transition-colors hover:border-sky-500/50 hover:bg-zinc-900"
          >
            <Plus className="h-3 w-3 text-sky-400" aria-hidden="true" />
            <span>Add connected agent</span>
          </button>

          <select
            aria-label={`Quick turn for ${selectedFlowNode.label}`}
            data-testid="node-quick-turn-select"
            value={selectedFlowNode.ui_meta?.turn_id ?? ''}
            onChange={(event): void => {
              const nextTurnId = event.currentTarget.value;
              useFlowGraphStore
                .getState()
                .assignNodeToTurn(
                  selectedFlowNode.id,
                  nextTurnId.length > 0 ? nextTurnId : null,
                );
            }}
            className="h-7 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-[11px] text-zinc-200 focus:border-zinc-600 focus:outline-none"
          >
            <option value="">Unassigned turn</option>
            {orderedTurns.map((turn) => (
              <option key={turn.id} value={turn.id}>
                {turn.title}
              </option>
            ))}
          </select>

          <button
            type="button"
            data-testid="node-quick-delete"
            onClick={(): void => {
              removeNode(selectedFlowNode.id);
            }}
            className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-[11px] font-medium text-rose-300 transition-colors hover:border-rose-500/40 hover:bg-rose-500/15"
          >
            <Trash2 className="h-3 w-3" aria-hidden="true" />
            <span>Delete node</span>
          </button>
        </div>
      ) : null}

      <ReactFlow<PrometheonFlowNode>
        nodes={rfNodes}
        edges={rfEdges}
        nodeTypes={NODE_TYPES}
        onInit={setRfInstance}
        onNodesChange={onNodesChange}
        onEdgesChange={onEdgesChange}
        onConnect={onConnect}
        onNodeClick={onNodeClick}
        onEdgeClick={onEdgeClick}
        onPaneClick={onPaneClick}
        zoomOnDoubleClick={false}
        snapToGrid
        snapGrid={SNAP_GRID}
        colorMode="dark"
        fitView
        deleteKeyCode={['Backspace', 'Delete']}
        proOptions={PRO_OPTIONS}
      >
        <Background
          variant={BackgroundVariant.Dots}
          gap={20}
          size={1.2}
          color="#27272a"
        />
        <Controls showInteractive={false} />
        <MiniMap
          pannable
          zoomable
          nodeColor={getMiniMapNodeColor}
          maskColor="rgba(11, 11, 13, 0.75)"
        />
      </ReactFlow>
    </div>
  );
}

export function FlowCanvas(props: FlowCanvasProps): ReactElement {
  return (
    <ReactFlowProvider>
      <FlowCanvasInner
        registry={props.registry}
        edgeMode={props.edgeMode}
        edgeInteraction={props.edgeInteraction}
        activeTurnFilter={props.activeTurnFilter}
        activeRoundFilter={props.activeRoundFilter}
        hideTalkLines={props.hideTalkLines}
        paletteAgents={props.paletteAgents}
        onChangeTurnFilter={props.onChangeTurnFilter}
        viewMode={props.viewMode}
        onChangeViewMode={props.onChangeViewMode}
      />
    </ReactFlowProvider>
  );
}
