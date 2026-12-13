import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type {
  ComponentType,
  DragEvent,
  MouseEvent as ReactMouseEvent,
  ReactElement,
} from 'react';
import { getNodeKindTag } from '@prometheon/contracts';
import type {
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
};

export type PrometheonLoopPackageNodeData = {
  readonly flowNode: FlowNode;
  readonly packagedStepCount: number;
  readonly onAddStepInsideLoop: (loopNodeId: NodeId) => void;
};

export type PrometheonTurnGroupNodeData = {
  readonly layout: TurnContainerLayout;
  readonly active: boolean;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly onRenameTurn?: ((turnId: string, nextTitle: string) => void) | undefined;
};

export type PrometheonNodeData =
  | PrometheonStandardNodeData
  | PrometheonLoopPackageNodeData
  | PrometheonTurnGroupNodeData;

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

export type PrometheonFlowNode =
  | PrometheonStandardFlowNode
  | PrometheonLoopPackageFlowNode
  | PrometheonTurnGroupFlowNode;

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

  if (heatMode === 'none') {
    return (
      <CardComponent
        node={data.flowNode}
        selected={selected}
        runtime={runtime}
      />
    );
  }

  return (
    <div
      data-heat-active={heatRingClass.length > 0 ? 'true' : 'false'}
      className={heatRingClass}
    >
      <CardComponent
        node={data.flowNode}
        selected={selected}
        runtime={runtime}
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
  const { layout, active, onSelectTurn, onAddAgentToTurn, onRenameTurn } = data;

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
        consultAgentNames={layout.consultAgentNames}
        active={active}
        onSelectTurn={onSelectTurn}
        onAddAgentToTurn={onAddAgentToTurn}
        onRenameTurn={onRenameTurn}
      />
      <Handle
        type="source"
        position={Position.Right}
        id="turn-exit"
        className="!h-2 !w-2 !border-0 !bg-transparent !opacity-0 !pointer-events-none"
      />
    </div>
  );
});

const NODE_TYPES: NodeTypes = {
  'prometheon-node': PrometheonCanvasNode,
  'prometheon-loop-package': PrometheonLoopPackageNode,
  'prometheon-turn-group': PrometheonTurnGroupNode,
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
            stroke: '#eab308',
            strokeWidth: 1,
          },
          labelBgPadding: [6, 3],
          labelBgBorderRadius: 4,
          style: {
            stroke: '#eab308',
            strokeWidth: 1.75,
            strokeDasharray: '3 4',
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: '#eab308',
            width: 15,
            height: 15,
          },
          data: { edgeKind: 'Forward', interaction: 'Conversation' },
        };
      }
      if (edge.interaction === 'NextRound') {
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
            fill: '#cbd5e1',
            fontSize: 10,
            fontWeight: 600,
            fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
          },
          labelBgStyle: {
            fill: '#0b0b0d',
            fillOpacity: 0.92,
            stroke: '#94a3b8',
            strokeWidth: 1,
          },
          labelBgPadding: [6, 3],
          labelBgBorderRadius: 4,
          style: {
            stroke: '#94a3b8',
            strokeWidth: 1.75,
            strokeDasharray: '6 4',
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: '#94a3b8',
            width: 15,
            height: 15,
          },
          data: { edgeKind: 'Forward', interaction: 'NextRound' },
        };
      }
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
          stroke: '#38bdf8',
          strokeWidth: 2,
        },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#38bdf8',
          width: 16,
          height: 16,
        },
        data: { edgeKind: 'Forward' },
      };
    case 'LoopBack':
      return {
        id: edge.id,
        type: 'smoothstep',
        source: edge.source_node,
        sourceHandle: edge.source_port,
        target: edge.target_node,
        targetHandle: edge.target_port,
        animated: true,
        selected: isSelected,
        interactionWidth: 24,
        zIndex: 20,
        className: 'prometheon-edge-loopback',
        style: {
          stroke: '#f59e0b',
          strokeWidth: 2,
          strokeDasharray: '6 4',
        },
        label: 'LoopBack',
        labelStyle: {
          fill: '#fcd34d',
          fontSize: 10,
          fontWeight: 600,
          fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
        },
        labelBgStyle: {
          fill: '#0f172a',
          fillOpacity: 0.92,
          stroke: '#f59e0b',
          strokeWidth: 1,
        },
        labelBgPadding: [6, 3],
        labelBgBorderRadius: 4,
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#f59e0b',
          width: 16,
          height: 16,
        },
        data: { edgeKind: 'LoopBack' },
      };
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
  if (node.id.startsWith(TURN_BG_PREFIX)) {
    return 'transparent';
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
        candidateX = rightmost.position.x + 360;
        candidateY = rightmost.position.y;
      }
      let guard = 0;
      while (
        guard < 24 &&
        storeState.nodes.some(
          (node) =>
            Math.abs(node.position.x - candidateX) < 280 &&
            Math.abs(node.position.y - candidateY) < 200,
        )
      ) {
        candidateY += 260;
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

  // React Flow v12 subflows require every parent node to precede its children in the nodes array.
  const rfNodes = useMemo<PrometheonFlowNode[]>(() => {
    const hasTurnFilter =
      activeTurnFilter !== undefined && activeTurnFilter !== null;
    const hasRoundFilter = activeRound !== null;
    const matchesFocusTurn = (turnId: string | null | undefined): boolean => {
      if (hasTurnFilter) {
        return turnId === activeTurnFilter;
      }
      if (hasRoundFilter) {
        return (
          turnId !== undefined && turnId !== null && roundTurnSet.has(turnId)
        );
      }
      return true;
    };

    const turnGroupNodes: PrometheonTurnGroupFlowNode[] = turnContainers.map(
      (layout) => {
        const livePosition = liveTurnPositions.get(layout.turn.id);
        const matchesTurn = matchesFocusTurn(layout.turn.id);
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
            onSelectTurn: handleSelectTurn,
            onAddAgentToTurn: handleAddAgentToTurn,
            onRenameTurn: handleRenameTurn,
          },
        };
      },
    );

    const loopPackageNodes: PrometheonLoopPackageFlowNode[] = [];
    const topLevelNodes: PrometheonStandardFlowNode[] = [];
    const packagedChildNodes: PrometheonStandardFlowNode[] = [];
    const nodeTurnById = new Map<NodeId, string | null>();
    if (hasTurnFilter || hasRoundFilter) {
      for (const node of nodes) {
        nodeTurnById.set(node.id, node.ui_meta?.turn_id ?? null);
      }
    }

    for (const flowNode of nodes) {
      const loopGroup = loopGroupByControllerId.get(flowNode.id);
      if (loopGroup !== undefined) {
        const matchesTurn =
          matchesFocusTurn(flowNode.ui_meta?.turn_id) ||
          loopGroup.memberNodeIds.some((memberId) =>
            matchesFocusTurn(nodeTurnById.get(memberId)),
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
            onAddStepInsideLoop: handleAddStepInsideLoop,
          },
        });
        continue;
      }

      const matchesTurn = matchesFocusTurn(flowNode.ui_meta?.turn_id);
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
        },
      });
    }

    return [
      ...turnGroupNodes,
      ...loopPackageNodes,
      ...topLevelNodes,
      ...packagedChildNodes,
    ];
  }, [
    turnContainers,
    liveTurnPositions,
    nodes,
    selectedNodeId,
    registry,
    heatMode,
    loopGroupByControllerId,
    loopParentMap,
    handleAddStepInsideLoop,
    handleSelectTurn,
    handleAddAgentToTurn,
    handleRenameTurn,
    activeTurnFilter,
    activeRound,
    roundTurnSet,
  ]);

  const rfEdges = useMemo<Edge[]>(() => {
    const mappedEdges = edges
      .filter(
        (edge) =>
          !(
            hideTalkLines &&
            edge.kind === 'Forward' &&
            edge.interaction === 'Conversation'
          ),
      )
      .map((edge) =>
        toReactFlowEdge(edge, {
          isInternalLoopEdge: internalLoopEdgeIds.has(edge.id),
          selected: edge.id === selectedEdgeId,
        }),
      );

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
      mappedEdges.push({
        id: '__visual_start_to_initial_turn__',
        source: startNode.id,
        sourceHandle: 'out',
        target: `${TURN_BG_PREFIX}${initialTurnContainer.turn.id}`,
        targetHandle: 'turn-entry',
        type: 'smoothstep',
        selectable: false,
        deletable: false,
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
      mappedEdges.push({
        id: '__visual_turn_to_end__',
        source: `${TURN_BG_PREFIX}${finalTurnContainer.turn.id}`,
        sourceHandle: 'turn-exit',
        target: endNode.id,
        targetHandle: 'visual-end-in',
        type: 'smoothstep',
        selectable: false,
        deletable: false,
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

    return mappedEdges;
  }, [
    edges,
    nodes,
    turnContainers,
    endTerminationTurnId,
    hideTalkLines,
    internalLoopEdgeIds,
    selectedEdgeId,
  ]);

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
          change.id.startsWith(TURN_BG_PREFIX)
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
          !change.id.startsWith(TURN_BG_PREFIX)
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
      if (
        node.type === 'prometheon-node' &&
        ('Start' in node.data.flowNode.kind ||
          'End' in node.data.flowNode.kind)
      ) {
        selectNode(null);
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
    ],
  );

  const onEdgeClick = useCallback(
    (_event: unknown, edge: Edge): void => {
      if (edge.id.startsWith('__visual_')) {
        return;
      }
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

  const selectedFlowNode = useMemo<FlowNode | null>(
    () =>
      selectedNodeId !== null
        ? (nodes.find((node) => node.id === selectedNodeId) ?? null)
        : null,
    [nodes, selectedNodeId],
  );

  const nodeLabelById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    for (const node of nodes) {
      map.set(node.id, node.label);
    }
    return map;
  }, [nodes]);

  const hasVisualEndEdge = useMemo<boolean>(
    () => rfEdges.some((edge) => edge.id === '__visual_turn_to_end__'),
    [rfEdges],
  );

  return (
    <div
      ref={canvasContainerRef}
      data-testid="flow-canvas"
      data-edge-mode={edgeMode}
      data-edge-interaction={edgeInteraction ?? 'OutputHandoff'}
      data-hide-talk-lines={hideTalkLines ? 'true' : 'false'}
      data-heat-mode={heatMode}
      data-visual-end-edge-id={hasVisualEndEdge ? '__visual_turn_to_end__' : ''}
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
