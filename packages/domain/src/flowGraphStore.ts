import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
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
  readonly removeNode: (nodeId: NodeId) => void;
  readonly connectEdge: (params: ConnectEdgeParams) => ConnectEdgeResult;
  readonly removeEdge: (edgeId: string) => void;
  readonly selectNode: (nodeId: NodeId | null) => void;
  readonly clearConnectionError: () => void;
  readonly toFlowGraph: () => FlowGraph;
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
