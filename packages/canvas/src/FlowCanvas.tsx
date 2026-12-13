import { memo, useCallback, useMemo } from 'react';
import type { ComponentType, ReactElement } from 'react';
import { getNodeKindTag } from '@prometheon/contracts';
import type {
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowNode,
  NodeId,
  PluginRegistry,
} from '@prometheon/contracts';
import {
  detectLoopExecutionGroups,
  getLoopParentMap,
  selectNodeRuntime,
  useFlowGraphStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type {
  ConnectEdgeResult,
  LoopExecutionGroup,
  NodePositionUpdate,
} from '@prometheon/domain';
import { LoopPackageContainer } from '@prometheon/nodes';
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
} from '@xyflow/react';

export type PrometheonStandardNodeData = {
  readonly flowNode: FlowNode;
  readonly registry: PluginRegistry;
};

export type PrometheonLoopPackageNodeData = {
  readonly flowNode: FlowNode;
  readonly packagedStepCount: number;
  readonly onAddStepInsideLoop: (loopNodeId: NodeId) => void;
};

export type PrometheonNodeData =
  | PrometheonStandardNodeData
  | PrometheonLoopPackageNodeData;

export type PrometheonStandardFlowNode = Node<
  PrometheonStandardNodeData,
  'prometheon-node'
>;

export type PrometheonLoopPackageFlowNode = Node<
  PrometheonLoopPackageNodeData,
  'prometheon-loop-package'
>;

export type PrometheonFlowNode =
  | PrometheonStandardFlowNode
  | PrometheonLoopPackageFlowNode;

export interface FlowCanvasProps {
  readonly registry: PluginRegistry;
  readonly edgeMode: EdgeKind;
  readonly edgeInteraction?: EdgeInteraction | undefined;
  readonly activeTurnFilter?: string | null | undefined;
}

export interface ToReactFlowEdgeOptions {
  readonly isInternalLoopEdge?: boolean;
}

const PRO_OPTIONS = { hideAttribution: true } as const;
const SNAP_GRID: [number, number] = [20, 20];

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

const NODE_TYPES: NodeTypes = {
  'prometheon-node': PrometheonCanvasNode,
  'prometheon-loop-package': PrometheonLoopPackageNode,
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
            fill: '#ddd6fe',
            fontSize: 10,
            fontWeight: 600,
            fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
          },
          labelBgStyle: {
            fill: '#0f172a',
            fillOpacity: 0.92,
            stroke: '#a78bfa',
            strokeWidth: 1,
          },
          labelBgPadding: [6, 3],
          labelBgBorderRadius: 4,
          style: {
            stroke: '#a78bfa',
            strokeWidth: 1.75,
            strokeDasharray: '3 3',
          },
          markerEnd: {
            type: MarkerType.ArrowClosed,
            color: '#a78bfa',
            width: 15,
            height: 15,
          },
          data: { edgeKind: 'Forward', interaction: 'Conversation' },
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

function FlowCanvasInner(props: FlowCanvasProps): ReactElement {
  const { registry, edgeMode, edgeInteraction, activeTurnFilter } = props;

  // CRITICAL DECOUPLED STATE (SPEC-001 Section 3.5):
  // FlowCanvas subscribes strictly to useFlowGraphStore and NEVER to useRunTelemetryStore.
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
    const loopPackageNodes: PrometheonLoopPackageFlowNode[] = [];
    const topLevelNodes: PrometheonStandardFlowNode[] = [];
    const packagedChildNodes: PrometheonStandardFlowNode[] = [];
    const hasTurnFilter =
      activeTurnFilter !== undefined && activeTurnFilter !== null;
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
          className: matchesTurn ? 'transition-opacity' : 'opacity-40 transition-opacity',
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
          className: matchesTurn ? 'transition-opacity' : 'opacity-40 transition-opacity',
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
        className: matchesTurn ? 'transition-opacity' : 'opacity-40 transition-opacity',
        zIndex: 5,
        selected: flowNode.id === selectedNodeId,
        data: {
          flowNode,
          registry,
        },
      });
    }

    return [...loopPackageNodes, ...topLevelNodes, ...packagedChildNodes];
  }, [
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
      edges.map((edge) =>
        toReactFlowEdge(edge, {
          isInternalLoopEdge: internalLoopEdgeIds.has(edge.id),
        }),
      ),
    [edges, internalLoopEdgeIds],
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
        if (change.type !== 'position' || change.position === undefined) {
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
          if (loopGroupByControllerId.has(change.id)) {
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
        } else if (change.type === 'remove') {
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
      selectNode(node.id);
    },
    [selectNode],
  );

  const onPaneClick = useCallback((): void => {
    selectNode(null);
  }, [selectNode]);

  return (
    <div
      data-testid="flow-canvas"
      data-edge-mode={edgeMode}
      data-edge-interaction={edgeInteraction ?? 'OutputHandoff'}
      className="relative h-full w-full bg-slate-950"
    >
      <ReactFlow<PrometheonFlowNode>
        nodes={rfNodes}
        edges={rfEdges}
        nodeTypes={NODE_TYPES}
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
          color="#1e293b"
        />
        <Controls showInteractive={false} />
        <MiniMap
          pannable
          zoomable
          nodeColor={getMiniMapNodeColor}
          maskColor="rgba(2, 6, 23, 0.72)"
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
      />
    </ReactFlowProvider>
  );
}
