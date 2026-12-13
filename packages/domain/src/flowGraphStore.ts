import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import { CANONICAL_PORTS, isPortCompatible } from '@prometheon/contracts';
import type {
  EdgeKind,
  FlowEdge,
  FlowGraph,
  FlowId,
  FlowNode,
  NodeId,
  NodePosition,
  PortId,
  ValidationError,
} from '@prometheon/contracts';
import {
  detectLoopExecutionGroups,
  ESTIMATED_NODE_CARD_WIDTH,
  LOOP_PACKAGE_HEADER_HEIGHT,
  LOOP_PACKAGE_PADDING_X,
} from './loopGroups';
import { createParallelFanOutFlow } from './templates';
import {
  formatValidationError,
  validateFlowGraph,
  validateProposedEdge,
} from './validation';

export interface ConnectEdgeParams {
  readonly sourceNode: NodeId;
  readonly sourcePort: PortId;
  readonly targetNode: NodeId;
  readonly targetPort: PortId;
  readonly kind: EdgeKind;
}

export interface ConnectEdgeResult {
  readonly ok: boolean;
  readonly errors: readonly ValidationError[];
}

export interface NodePositionUpdate {
  readonly nodeId: NodeId;
  readonly position: NodePosition;
}

export interface FlowGraphStoreState {
  readonly flowId: FlowId;
  readonly name: string;
  readonly description: string;
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly selectedNodeId: NodeId | null;
  readonly validationErrors: readonly ValidationError[];
  readonly lastConnectionError: string | null;
  readonly isDirty: boolean;
  readonly loadFlow: (graph: FlowGraph) => void;
  readonly setMetadata: (name: string, description: string) => void;
  readonly addNode: (node: FlowNode) => void;
  readonly updateNode: (updated: FlowNode) => void;
  readonly updateNodePosition: (nodeId: NodeId, position: NodePosition) => void;
  readonly updateNodePositions: (
    updates: readonly NodePositionUpdate[],
  ) => void;
  readonly removeNode: (nodeId: NodeId) => void;
  readonly connectEdge: (params: ConnectEdgeParams) => ConnectEdgeResult;
  readonly removeEdge: (edgeId: string) => void;
  readonly addStepInsideLoop: (
    loopControllerId: NodeId,
    newNode: FlowNode,
  ) => ConnectEdgeResult;
  readonly applyProjectRepoPath: (repoPath: string) => number;
  readonly selectNode: (nodeId: NodeId | null) => void;
  readonly clearConnectionError: () => void;
  readonly toFlowGraph: () => FlowGraph;
}

const GRID_SNAP_PX = 20;
const LOOP_STEP_HORIZONTAL_GAP = 50;
const LOOP_FIRST_STEP_OFFSET_X = LOOP_PACKAGE_PADDING_X + 12;
const LOOP_FIRST_STEP_OFFSET_Y = LOOP_PACKAGE_HEADER_HEIGHT + 32;

function snapToGrid(value: number): number {
  return Math.round(value / GRID_SNAP_PX) * GRID_SNAP_PX;
}

function isValidationErrorForStep(
  error: ValidationError,
  nodeId: NodeId,
  edgeIds: ReadonlySet<string>,
): boolean {
  if ('DuplicateNodeId' in error) {
    return error.DuplicateNodeId.node_id === nodeId;
  }
  if ('DuplicateEdgeId' in error) {
    return edgeIds.has(error.DuplicateEdgeId.edge_id);
  }
  if ('MissingNode' in error) {
    return (
      error.MissingNode.node_id === nodeId ||
      edgeIds.has(error.MissingNode.edge_id)
    );
  }
  if ('MissingPort' in error) {
    return (
      error.MissingPort.node_id === nodeId ||
      edgeIds.has(error.MissingPort.edge_id)
    );
  }
  if ('IncompatiblePortTypes' in error) {
    return edgeIds.has(error.IncompatiblePortTypes.edge_id);
  }
  if ('InvalidLoopBackTarget' in error) {
    return (
      error.InvalidLoopBackTarget.target_node === nodeId ||
      edgeIds.has(error.InvalidLoopBackTarget.edge_id)
    );
  }
  if ('UnguardedCycle' in error) {
    return error.UnguardedCycle.nodes.includes(nodeId);
  }
  return error satisfies never;
}

function buildFlowGraph(fields: {
  readonly flowId: FlowId;
  readonly name: string;
  readonly description: string;
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
}): FlowGraph {
  return {
    id: fields.flowId,
    name: fields.name,
    description: fields.description,
    nodes: [...fields.nodes],
    edges: [...fields.edges],
  };
}

function generateEdgeId(
  existingEdges: readonly FlowEdge[],
  params: ConnectEdgeParams,
): string {
  const base = `edge:${params.sourceNode}.${params.sourcePort}->${params.targetNode}.${params.targetPort}:${params.kind}`;
  const existingIds = new Set<string>(existingEdges.map((edge) => edge.id));
  if (!existingIds.has(base)) {
    return base;
  }
  let suffix = 2;
  while (existingIds.has(`${base}#${String(suffix)}`)) {
    suffix += 1;
  }
  return `${base}#${String(suffix)}`;
}

const initialFlow: FlowGraph = createParallelFanOutFlow();

export const useFlowGraphStore: UseBoundStore<StoreApi<FlowGraphStoreState>> =
  create<FlowGraphStoreState>((set, get) => ({
    flowId: initialFlow.id,
    name: initialFlow.name,
    description: initialFlow.description,
    nodes: [...initialFlow.nodes],
    edges: [...initialFlow.edges],
    selectedNodeId: null,
    validationErrors: validateFlowGraph(initialFlow),
    lastConnectionError: null,
    isDirty: false,

    loadFlow(graph: FlowGraph): void {
      const nodes = [...graph.nodes];
      const edges = [...graph.edges];
      set({
        flowId: graph.id,
        name: graph.name,
        description: graph.description,
        nodes,
        edges,
        selectedNodeId: null,
        validationErrors: validateFlowGraph({
          id: graph.id,
          name: graph.name,
          description: graph.description,
          nodes,
          edges,
        }),
        lastConnectionError: null,
        isDirty: false,
      });
    },

    setMetadata(name: string, description: string): void {
      set({
        name,
        description,
        isDirty: true,
      });
    },

    addNode(node: FlowNode): void {
      set((state) => {
        const nextNodes = [...state.nodes, node];
        const nextGraph = buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          nodes: nextNodes,
          edges: state.edges,
        });
        return {
          nodes: nextNodes,
          validationErrors: validateFlowGraph(nextGraph),
          isDirty: true,
        };
      });
    },

    updateNode(updated: FlowNode): void {
      set((state) => {
        const exists = state.nodes.some((node) => node.id === updated.id);
        if (!exists) {
          return state;
        }
        const nextNodes = state.nodes.map((node) =>
          node.id === updated.id ? updated : node,
        );
        const nextGraph = buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          nodes: nextNodes,
          edges: state.edges,
        });
        return {
          nodes: nextNodes,
          validationErrors: validateFlowGraph(nextGraph),
          isDirty: true,
        };
      });
    },

    updateNodePosition(nodeId: NodeId, position: NodePosition): void {
      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (
          target === undefined ||
          (target.position.x === position.x && target.position.y === position.y)
        ) {
          return state;
        }
        const nextNodes = state.nodes.map((node) =>
          node.id === nodeId
            ? {
                ...node,
                position: { x: position.x, y: position.y },
              }
            : node,
        );
        return {
          nodes: nextNodes,
          isDirty: true,
        };
      });
    },

    updateNodePositions(updates: readonly NodePositionUpdate[]): void {
      if (updates.length === 0) {
        return;
      }
      set((state) => {
        const updatesById = new Map<NodeId, NodePosition>();
        for (const update of updates) {
          updatesById.set(update.nodeId, {
            x: update.position.x,
            y: update.position.y,
          });
        }

        let changed = false;
        const nextNodes = state.nodes.map((node) => {
          const nextPosition = updatesById.get(node.id);
          if (
            nextPosition === undefined ||
            (node.position.x === nextPosition.x &&
              node.position.y === nextPosition.y)
          ) {
            return node;
          }
          changed = true;
          return {
            ...node,
            position: nextPosition,
          };
        });

        if (!changed) {
          return state;
        }

        return {
          nodes: nextNodes,
          isDirty: true,
        };
      });
    },

    removeNode(nodeId: NodeId): void {
      set((state) => {
        const nextNodes = state.nodes.filter((node) => node.id !== nodeId);
        if (nextNodes.length === state.nodes.length) {
          return state;
        }
        const nextEdges = state.edges.filter(
          (edge) => edge.source_node !== nodeId && edge.target_node !== nodeId,
        );
        const nextGraph = buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          nodes: nextNodes,
          edges: nextEdges,
        });
        return {
          nodes: nextNodes,
          edges: nextEdges,
          selectedNodeId:
            state.selectedNodeId === nodeId ? null : state.selectedNodeId,
          validationErrors: validateFlowGraph(nextGraph),
          isDirty: true,
        };
      });
    },

    connectEdge(params: ConnectEdgeParams): ConnectEdgeResult {
      const state = get();
      const currentGraph = buildFlowGraph(state);
      const proposedEdge: FlowEdge = {
        id: generateEdgeId(state.edges, params),
        source_node: params.sourceNode,
        source_port: params.sourcePort,
        target_node: params.targetNode,
        target_port: params.targetPort,
        kind: params.kind,
      };
      const errors = validateProposedEdge(currentGraph, proposedEdge);
      if (errors.length > 0) {
        const message = errors.map(formatValidationError).join(' ');
        set({ lastConnectionError: message });
        return { ok: false, errors };
      }

      const nextEdges = [...state.edges, proposedEdge];
      const nextGraph = buildFlowGraph({
        flowId: state.flowId,
        name: state.name,
        description: state.description,
        nodes: state.nodes,
        edges: nextEdges,
      });
      set({
        edges: nextEdges,
        validationErrors: validateFlowGraph(nextGraph),
        lastConnectionError: null,
        isDirty: true,
      });
      return { ok: true, errors: [] };
    },

    removeEdge(edgeId: string): void {
      set((state) => {
        const nextEdges = state.edges.filter((edge) => edge.id !== edgeId);
        if (nextEdges.length === state.edges.length) {
          return state;
        }
        const nextGraph = buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          nodes: state.nodes,
          edges: nextEdges,
        });
        return {
          edges: nextEdges,
          validationErrors: validateFlowGraph(nextGraph),
          isDirty: true,
        };
      });
    },

    addStepInsideLoop(
      loopControllerId: NodeId,
      newNode: FlowNode,
    ): ConnectEdgeResult {
      const state = get();
      const loopNode = state.nodes.find((node) => node.id === loopControllerId);
      if (loopNode === undefined || !('LoopController' in loopNode.kind)) {
        const missingError: ValidationError = {
          MissingNode: {
            edge_id: `loop-step:${loopControllerId}->${newNode.id}`,
            node_id: loopControllerId,
          },
        };
        set({ lastConnectionError: formatValidationError(missingError) });
        return { ok: false, errors: [missingError] };
      }

      if (state.nodes.some((node) => node.id === newNode.id)) {
        const duplicateError: ValidationError = {
          DuplicateNodeId: { node_id: newNode.id },
        };
        set({ lastConnectionError: formatValidationError(duplicateError) });
        return { ok: false, errors: [duplicateError] };
      }

      const groups = detectLoopExecutionGroups(state.nodes, state.edges);
      const loopGroup = groups.find(
        (group) => group.loopNodeId === loopControllerId,
      );
      const memberNodes: FlowNode[] = [];
      if (loopGroup !== undefined) {
        for (const memberId of loopGroup.memberNodeIds) {
          const member = state.nodes.find((node) => node.id === memberId);
          if (member !== undefined) {
            memberNodes.push(member);
          }
        }
      }

      let placedPosition: NodePosition;
      if (memberNodes.length === 0) {
        placedPosition = {
          x: snapToGrid(loopNode.position.x + LOOP_FIRST_STEP_OFFSET_X),
          y: snapToGrid(loopNode.position.y + LOOP_FIRST_STEP_OFFSET_Y),
        };
      } else {
        let maxMemberX = Number.NEGATIVE_INFINITY;
        let minMemberY = Number.POSITIVE_INFINITY;
        for (const member of memberNodes) {
          if (member.position.x > maxMemberX) {
            maxMemberX = member.position.x;
          }
          if (member.position.y < minMemberY) {
            minMemberY = member.position.y;
          }
        }
        const minContentY = snapToGrid(
          loopNode.position.y + LOOP_FIRST_STEP_OFFSET_Y,
        );
        placedPosition = {
          x: snapToGrid(
            maxMemberX + ESTIMATED_NODE_CARD_WIDTH + LOOP_STEP_HORIZONTAL_GAP,
          ),
          y: snapToGrid(Math.max(minContentY, minMemberY)),
        };
      }

      const placedNode: FlowNode = {
        ...newNode,
        position: placedPosition,
      };

      const accumulatedEdges: FlowEdge[] = [...state.edges];
      const createdEdgeIds = new Set<string>();

      const pushEdge = (params: ConnectEdgeParams): void => {
        const edge: FlowEdge = {
          id: generateEdgeId(accumulatedEdges, params),
          source_node: params.sourceNode,
          source_port: params.sourcePort,
          target_node: params.targetNode,
          target_port: params.targetPort,
          kind: params.kind,
        };
        accumulatedEdges.push(edge);
        createdEdgeIds.add(edge.id);
      };

      // 1. Forward edge: loopController.continue -> newNode.feedback (or first Any input port)
      const continuePort = loopNode.outputs.find(
        (port) => port.id === CANONICAL_PORTS.LOOP_CONTINUE,
      );
      const continueTargetPort =
        placedNode.inputs.find(
          (port) => port.id === CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        ) ?? placedNode.inputs.find((port) => port.data_type === 'Any');
      if (
        continuePort !== undefined &&
        continueTargetPort !== undefined &&
        isPortCompatible(continuePort.data_type, continueTargetPort.data_type)
      ) {
        pushEdge({
          sourceNode: loopNode.id,
          sourcePort: continuePort.id,
          targetNode: placedNode.id,
          targetPort: continueTargetPort.id,
          kind: 'Forward',
        });
      }

      // 2. LoopBack edge: newNode.result -> loopController.feedback
      const resultPort = placedNode.outputs.find(
        (port) => port.id === CANONICAL_PORTS.HARNESS_OUT_RESULT,
      );
      const feedbackPort =
        loopNode.inputs.find(
          (port) =>
            port.id === CANONICAL_PORTS.LOOP_FEEDBACK && port.is_loop_feedback,
        ) ?? loopNode.inputs.find((port) => port.is_loop_feedback);
      const hasExistingLoopBackFromNode = accumulatedEdges.some(
        (edge) =>
          edge.kind === 'LoopBack' && edge.source_node === placedNode.id,
      );
      if (
        resultPort !== undefined &&
        feedbackPort !== undefined &&
        !hasExistingLoopBackFromNode &&
        isPortCompatible(resultPort.data_type, feedbackPort.data_type)
      ) {
        pushEdge({
          sourceNode: placedNode.id,
          sourcePort: resultPort.id,
          targetNode: loopNode.id,
          targetPort: feedbackPort.id,
          kind: 'LoopBack',
        });
      }

      // 3. Upstream Workspace Input feeding loopController.in -> newNode.workspace
      const workspaceInPort = placedNode.inputs.find(
        (port) => port.id === CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
      );
      if (workspaceInPort !== undefined) {
        for (const edge of state.edges) {
          if (
            edge.kind !== 'Forward' ||
            edge.target_node !== loopNode.id ||
            edge.target_port !== CANONICAL_PORTS.LOOP_IN
          ) {
            continue;
          }
          const upstreamNode = state.nodes.find(
            (node) => node.id === edge.source_node,
          );
          if (
            upstreamNode === undefined ||
            !('Input' in upstreamNode.kind) ||
            upstreamNode.kind.Input.value === 'Skip' ||
            !('Workspace' in upstreamNode.kind.Input.value)
          ) {
            continue;
          }
          const upstreamOutPort =
            upstreamNode.outputs.find((port) => port.id === edge.source_port) ??
            upstreamNode.outputs.find(
              (port) => port.id === CANONICAL_PORTS.INPUT_OUT,
            );
          if (
            upstreamOutPort !== undefined &&
            isPortCompatible(
              upstreamOutPort.data_type,
              workspaceInPort.data_type,
            )
          ) {
            pushEdge({
              sourceNode: upstreamNode.id,
              sourcePort: upstreamOutPort.id,
              targetNode: placedNode.id,
              targetPort: workspaceInPort.id,
              kind: 'Forward',
            });
            break;
          }
        }
      }

      const nextNodes = [...state.nodes, placedNode];
      const nextGraph = buildFlowGraph({
        flowId: state.flowId,
        name: state.name,
        description: state.description,
        nodes: nextNodes,
        edges: accumulatedEdges,
      });
      const allValidationErrors = validateFlowGraph(nextGraph);
      const stepErrors = allValidationErrors.filter((error) =>
        isValidationErrorForStep(error, placedNode.id, createdEdgeIds),
      );
      if (stepErrors.length > 0) {
        const message = stepErrors.map(formatValidationError).join(' ');
        set({ lastConnectionError: message });
        return { ok: false, errors: stepErrors };
      }

      set({
        nodes: nextNodes,
        edges: accumulatedEdges,
        selectedNodeId: placedNode.id,
        validationErrors: allValidationErrors,
        lastConnectionError: null,
        isDirty: true,
      });
      return { ok: true, errors: [] };
    },

    applyProjectRepoPath(repoPath: string): number {
      const trimmedPath = repoPath.trim();
      if (trimmedPath.length === 0) {
        return 0;
      }

      const state = get();
      let updatedCount = 0;

      const nextNodes = state.nodes.map((node) => {
        if (!('Input' in node.kind)) {
          return node;
        }
        const inputValue = node.kind.Input.value;
        if (inputValue === 'Skip' || !('Workspace' in inputValue)) {
          return node;
        }
        if (inputValue.Workspace.repo_root === trimmedPath) {
          return node;
        }
        updatedCount += 1;
        return {
          ...node,
          kind: {
            Input: {
              value: {
                Workspace: {
                  ...inputValue.Workspace,
                  repo_root: trimmedPath,
                },
              },
            },
          },
        };
      });

      if (updatedCount === 0) {
        return 0;
      }

      const nextGraph = buildFlowGraph({
        flowId: state.flowId,
        name: state.name,
        description: state.description,
        nodes: nextNodes,
        edges: state.edges,
      });

      set({
        nodes: nextNodes,
        validationErrors: validateFlowGraph(nextGraph),
        isDirty: true,
      });
      return updatedCount;
    },

    selectNode(nodeId: NodeId | null): void {
      set({ selectedNodeId: nodeId });
    },

    clearConnectionError(): void {
      set({ lastConnectionError: null });
    },

    toFlowGraph(): FlowGraph {
      return buildFlowGraph(get());
    },
  }));
