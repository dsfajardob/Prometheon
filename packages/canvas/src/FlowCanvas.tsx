import { memo, useCallback, useMemo, useState } from 'react';
import type { ComponentType, DragEvent, ReactElement } from 'react';
import { getNodeKindTag } from '@prometheon/contracts';
import type {
  AgentProfile,
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowGraph,
  FlowNode,
  NodeId,
  NodePosition,
  PluginRegistry,
} from '@prometheon/contracts';
import {
  createStarterAgents,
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
  MarkerType,
  MiniMap,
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
import { FLOW_PALETTE_MIME_TYPE } from './flows/FlowGraphPaletteSidebar';
import {
  createPaletteFlowNode,
  parseFlowPaletteDropPayload,
} from './flows/paletteHelpers';

export type PrometheonStandardNodeData = {
  readonly flowNode: FlowNode;
  readonly registry: PluginRegistry;
};

export type PrometheonLoopPackageNodeData = {
  readonly flowNode: FlowNode;
  readonly packagedStepCount: number;
  readonly onAddStepInsideLoop: (loopNodeId: NodeId) => void;
};

export type PrometheonTurnGroupNodeData = {
  readonly layout: TurnContainerLayout;
  readonly active: boolean;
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
  readonly hideTalkLines?: boolean | undefined;
  readonly paletteAgents?: readonly AgentProfile[] | undefined;
}

export interface ToReactFlowEdgeOptions {
  readonly isInternalLoopEdge?: boolean;
}

const PRO_OPTIONS = { hideAttribution: true } as const;
const SNAP_GRID: [number, number] = [20, 20];
const TURN_BG_PREFIX = 'turn-bg-';

const PrometheonCanvasNode: ComponentType<
  NodeProps<PrometheonStandardFlowNode>
> = memo(function PrometheonCanvasNodeInner(
  props: NodeProps<PrometheonStandardFlowNode>,
): ReactElement {
  const { data, selected } = props;
  const runtime = useRunTelemetryStore(selectNodeRuntime(data.flowNode.id));
  const plugin = data.registry.getNodePlugin(data.flowNode.kind);
  const CardComponent = plugin.CardComponent;

  return (
    <CardComponent
      node={data.flowNode}
      selected={selected}
      runtime={runtime}
    />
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
  const { layout, active } = data;

  return (
    <TurnGroupContainer
      turn={layout.turn}
      tone={layout.tone}
      width={layout.width}
      height={layout.height}
      memberCount={layout.memberNodeIds.length}
      consultAgentNames={layout.consultAgentNames}
      active={active}
    />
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

  switch (edge.kind) {
    case 'Forward':
      if (edge.interaction === 'Conversation') {
        return {
          id: edge.id,
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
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
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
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
        source: edge.source_node,
        sourceHandle: edge.source_port,
        target: edge.target_node,
        targetHandle: edge.target_port,
        animated: false,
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
        source: edge.source_node,
        sourceHandle: edge.source_port,
        target: edge.target_node,
        targetHandle: edge.target_port,
        animated: true,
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
    hideTalkLines = false,
    paletteAgents,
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

  const [rfInstance, setRfInstance] =
    useState<ReactFlowInstance<PrometheonFlowNode> | null>(null);

  const turnContainers = useMemo<readonly TurnContainerLayout[]>(() => {
    const graph: FlowGraph = {
      id: flowId,
      name: flowName,
      description: flowDescription,
      nodes: [...nodes],
      edges: [...edges],
      ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
    };
    return turnRoundFlowEngine.computeTurnGroupContainers(graph);
  }, [flowId, flowName, flowDescription, nodes, edges, flowUiMeta]);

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

  // React Flow v12 subflows require every parent node to precede its children in the nodes array.
  const rfNodes = useMemo<PrometheonFlowNode[]>(() => {
    const hasTurnFilter =
      activeTurnFilter !== undefined && activeTurnFilter !== null;

    const turnGroupNodes: PrometheonTurnGroupFlowNode[] = turnContainers.map(
      (layout) => ({
        id: `${TURN_BG_PREFIX}${layout.turn.id}`,
        type: 'prometheon-turn-group',
        position: { x: layout.x, y: layout.y },
        zIndex: -5,
        selectable: false,
        draggable: false,
        focusable: false,
        style: { pointerEvents: 'none' },
        className:
          !hasTurnFilter || activeTurnFilter === layout.turn.id
            ? 'transition-opacity'
            : 'opacity-40 transition-opacity',
        data: {
          layout,
          active: activeTurnFilter === layout.turn.id,
        },
      }),
    );

    const loopPackageNodes: PrometheonLoopPackageFlowNode[] = [];
    const topLevelNodes: PrometheonStandardFlowNode[] = [];
    const packagedChildNodes: PrometheonStandardFlowNode[] = [];
    const nodeTurnById = new Map<NodeId, string | null>();
    if (hasTurnFilter) {
      for (const node of nodes) {
        nodeTurnById.set(node.id, node.ui_meta?.turn_id ?? null);
      }
    }

    for (const flowNode of nodes) {
      const loopGroup = loopGroupByControllerId.get(flowNode.id);
      if (loopGroup !== undefined) {
        const matchesTurn =
          !hasTurnFilter ||
          flowNode.ui_meta?.turn_id === activeTurnFilter ||
          loopGroup.memberNodeIds.some(
            (memberId) => nodeTurnById.get(memberId) === activeTurnFilter,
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
            : 'opacity-40 transition-opacity',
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

      const matchesTurn =
        !hasTurnFilter || flowNode.ui_meta?.turn_id === activeTurnFilter;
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
            : 'opacity-40 transition-opacity',
          zIndex: 10,
          selected: flowNode.id === selectedNodeId,
          data: {
            flowNode,
            registry,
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
          : 'opacity-40 transition-opacity',
        zIndex: 5,
        selected: flowNode.id === selectedNodeId,
        data: {
          flowNode,
          registry,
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
    nodes,
    selectedNodeId,
    registry,
    loopGroupByControllerId,
    loopParentMap,
    handleAddStepInsideLoop,
    activeTurnFilter,
  ]);

  const rfEdges = useMemo<Edge[]>(
    () =>
      edges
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
          }),
        ),
    [edges, hideTalkLines, internalLoopEdgeIds],
  );

  const onNodesChange = useCallback<OnNodesChange<PrometheonFlowNode>>(
    (changes) => {
      const movedLoopIds = new Set<NodeId>();
      const batchUpdates = new Map<
        NodeId,
        { readonly x: number; readonly y: number }
      >();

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
        }
      }
    },
    [removeEdge],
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
      selectNode(node.id);
    },
    [selectNode],
  );

  const onPaneClick = useCallback((): void => {
    selectNode(null);
  }, [selectNode]);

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
        const storeRoster = useAgentRosterStore.getState().agents;
        const candidates =
          paletteAgents !== undefined && paletteAgents.length > 0
            ? paletteAgents
            : storeRoster.length > 0
              ? storeRoster
              : createStarterAgents();
        const agent = candidates.find((item) => item.id === payload.agentId);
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
    [rfInstance, turnContainers, activeTurnFilter, paletteAgents, registry],
  );

  return (
    <div
      data-testid="flow-canvas"
      data-edge-mode={edgeMode}
      data-edge-interaction={edgeInteraction ?? 'OutputHandoff'}
      data-hide-talk-lines={hideTalkLines ? 'true' : 'false'}
      onDragOver={handleDragOver}
      onDrop={handleDrop}
      className="relative h-full w-full bg-[#0b0b0d]"
    >
      <ReactFlow<PrometheonFlowNode>
        nodes={rfNodes}
        edges={rfEdges}
        nodeTypes={NODE_TYPES}
        onInit={setRfInstance}
        onNodesChange={onNodesChange}
        onEdgesChange={onEdgesChange}
        onConnect={onConnect}
        onNodeClick={onNodeClick}
        onPaneClick={onPaneClick}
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
        hideTalkLines={props.hideTalkLines}
        paletteAgents={props.paletteAgents}
      />
    </ReactFlowProvider>
  );
}
