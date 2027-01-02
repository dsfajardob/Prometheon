import { getNodeKindTag, isPortCompatible } from '@prometheon/contracts';
import type {
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowNode,
  NodeId,
  NodePosition,
} from '@prometheon/contracts';
import { useFlowGraphStore } from '@prometheon/domain';
import type { ConnectEdgeResult, TurnContainerLayout } from '@prometheon/domain';
import { cn } from '@prometheon/ui';
import type { Connection, Edge, Node } from '@xyflow/react';
import { buildFlowEdgeRenderData } from '../FlowEdgeRenderers';
import { BASE_GRAPH_SKIN, edgeLabelProps, edgePaint } from '../graphSkin';
import type { GraphSkin } from '../graphSkin';
import {
  TURN_BG_PREFIX,
  VISUAL_INPUTS_GROUP_ID,
  VISUAL_LOOP_ROUTER_PREFIX,
  say,
} from './flowCanvasConstants';

export interface ToReactFlowEdgeOptions {
  readonly isInternalLoopEdge?: boolean;
  readonly selected?: boolean;
  readonly executing?: boolean;
  /** The paint; `BASE_GRAPH_SKIN` when not given. */
  readonly skin?: GraphSkin;
}


export function allocateLoopStepNodeId(existingNodes: readonly FlowNode[]): NodeId {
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
  const isExecuting = options?.executing === true;
  const { edges: paint, labels } = options?.skin ?? BASE_GRAPH_SKIN;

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
          className: cn(
            'prometheon-edge-conversation',
            isExecuting && 'prometheon-edge-executing',
          ),
          ...(isSelected
            ? { label: say('flowCanvas.talkEdge'), ...edgeLabelProps(labels.talk) }
            : {}),
          ...edgePaint(isSelected ? paint.talk.selected : paint.talk.idle),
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
          className: cn(
            'prometheon-edge-next-round',
            isExecuting && 'prometheon-edge-executing',
          ),
          label: 'next round',
          ...edgeLabelProps(isSelected ? labels.nextRound.selected : labels.nextRound.idle),
          ...edgePaint(isSelected ? paint.nextRound.selected : paint.nextRound.idle),
          data: { edgeKind: 'Forward', interaction: 'NextRound' },
        };
      }
      {
        const hasCondition =
          (edge.when !== undefined &&
            edge.when !== null &&
            edge.when.trim().length > 0) ||
          edge.is_default === true ||
          edge.fan_out === true;
        return {
          id: edge.id,
          type: hasCondition ? 'prometheon-conditional' : 'smoothstep',
          source: edge.source_node,
          sourceHandle: edge.source_port,
          target: edge.target_node,
          targetHandle: edge.target_port,
          animated: false,
          selected: isSelected,
          interactionWidth: 24,
          zIndex: isInternalLoopEdge ? 20 : 15,
          className: cn(
            'prometheon-edge-forward',
            isExecuting && 'prometheon-edge-executing',
          ),
          ...edgePaint(
            isSelected
              ? paint.handoff.selected
              : isInternalLoopEdge
                ? paint.handoff.inLoop
                : paint.handoff.idle,
          ),
          data: hasCondition
            ? buildFlowEdgeRenderData(edge)
            : { edgeKind: 'Forward' },
        };
      }
    case 'LoopBack': {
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
        className: cn(
          'prometheon-edge-loopback',
          isExecuting && 'prometheon-edge-executing',
        ),
        ...edgePaint(isSelected ? paint.loop.selected : paint.loop.idle),
        ...(isSelected ? { label: 'LoopBack', ...edgeLabelProps(labels.loop) } : {}),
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

export interface PortHandleCompatibilityCheck {
  readonly nodes: readonly FlowNode[];
  readonly originNodeId: string;
  readonly originPortId: string | null;
  readonly originHandleType: 'source' | 'target';
  readonly candidateNodeId: string;
  readonly candidatePortId: string;
  readonly candidateHandleType: 'source' | 'target';
  readonly edgeMode: EdgeKind;
}

export function isHandleCompatibleWithDragSource(
  check: PortHandleCompatibilityCheck,
): boolean {
  const {
    nodes,
    originNodeId,
    originPortId,
    originHandleType,
    candidateNodeId,
    candidatePortId,
    candidateHandleType,
    edgeMode,
  } = check;

  if (
    originNodeId === candidateNodeId ||
    originHandleType === candidateHandleType
  ) {
    return false;
  }

  const originNode = nodes.find((node) => node.id === originNodeId);
  const candidateNode = nodes.find((node) => node.id === candidateNodeId);
  if (
    originNode === undefined ||
    candidateNode === undefined ||
    'End' in originNode.kind ||
    'End' in candidateNode.kind
  ) {
    return false;
  }

  const sourceNode = originHandleType === 'source' ? originNode : candidateNode;
  const targetNode = originHandleType === 'source' ? candidateNode : originNode;
  const sourcePortId =
    originHandleType === 'source' ? originPortId : candidatePortId;
  const targetPortId =
    originHandleType === 'source' ? candidatePortId : originPortId;

  const sourcePort =
    sourcePortId !== null
      ? sourceNode.outputs.find((port) => port.id === sourcePortId)
      : sourceNode.outputs[0];
  const targetPort =
    targetPortId !== null
      ? targetNode.inputs.find((port) => port.id === targetPortId)
      : targetNode.inputs[0];

  if (sourcePort === undefined || targetPort === undefined) {
    return false;
  }

  const effectiveKind: EdgeKind =
    edgeMode === 'LoopBack' || targetPort.is_loop_feedback
      ? 'LoopBack'
      : 'Forward';

  if (effectiveKind === 'LoopBack') {
    return (
      'LoopController' in targetNode.kind &&
      targetPort.is_loop_feedback &&
      isPortCompatible(sourcePort.data_type, targetPort.data_type)
    );
  }

  return isPortCompatible(sourcePort.data_type, targetPort.data_type);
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

export function getMiniMapNodeColor(node: Node): string {
  if (
    node.id.startsWith(TURN_BG_PREFIX) ||
    node.id === VISUAL_INPUTS_GROUP_ID
  ) {
    return 'var(--secondary)';
  }
  if (node.id.startsWith(VISUAL_LOOP_ROUTER_PREFIX)) {
    return 'var(--edge-default)';
  }
  if (node.selected === true) {
    return 'var(--primary)';
  }
  const flowNode = useFlowGraphStore
    .getState()
    .nodes.find((entry) => entry.id === node.id);
  if (flowNode === undefined) {
    return 'var(--muted-foreground)';
  }
  const kindTag = getNodeKindTag(flowNode.kind);
  switch (kindTag) {
    case 'Start':
    case 'End':
      return 'var(--muted-foreground)';
    case 'Input':
    case 'Agent':
    case 'Code':
    case 'SubFlow':
      return 'var(--edge-internal)';
    case 'LoopController':
      return 'color-mix(in oklab, var(--muted-foreground) 18%, transparent)';
    case 'Router':
      return 'var(--status-accent)';
    default:
      return kindTag satisfies never;
  }
}

export function findContainingTurnId(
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

export function isInternalVisualHandleId(portId: string): boolean {
  return (
    portId.startsWith('__visual_') ||
    portId === 'turn-entry' ||
    portId === 'turn-exit' ||
    portId === 'inputs-entry' ||
    portId === 'inputs-exit' ||
    portId === 'visual-end-in' ||
    portId.startsWith('router-') ||
    portId === 'consult-in'
  );
}
