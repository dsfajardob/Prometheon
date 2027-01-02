import { describeNodeAgent } from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  EdgeInteraction,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowRoundDef,
  NodeId,
  NodePosition,
  PluginRegistry,
} from '@prometheon/contracts';
import {
  getNodeCardDimensions,
  projectPipelineLayout,
  resolveFlowStepOutputSpec,
} from '@prometheon/domain';
import type {
  FlowStepOutputSpec,
  LoopExecutionGroup,
  TurnContainerLayout,
} from '@prometheon/domain';
import type { ZoomDetailTier } from '@prometheon/nodes';
import { cn } from '@prometheon/ui';
import type { BuiltInEdge, Edge } from '@xyflow/react';
import { BASE_GRAPH_SKIN, edgeLabelProps, edgePaint } from '../graphSkin';
import type { GraphSkin } from '../graphSkin';
import type {
  CardPopoverKind,
  FlowCanvasHeatMode,
  PrometheonFlowNode,
  PrometheonInputsGroupFlowNode,
  PrometheonLoopPackageFlowNode,
  PrometheonStandardFlowNode,
  PrometheonStandardNodeData,
  PrometheonTurnGroupFlowNode,
  PrometheonVisualLoopRouterFlowNode,
} from '../flowCanvasTypes';
import {
  TURN_BG_PREFIX,
  VISUAL_END_EDGE_ID,
  VISUAL_INPUTS_GROUP_ID,
  VISUAL_LOOP_ROUTER_PREFIX,
  VISUAL_ROUTER_HEIGHT,
  VISUAL_ROUTER_WRAPPER_STYLE,
  VISUAL_SPINE_PREFIX,
  num,
  say,
} from './flowCanvasConstants';
import * as consultAndWireless from './flowCanvasConsultAndWireless';
import type {
  NodeConsultDataResult,
  NodeWirelessDataResult,
} from './flowCanvasConsultAndWireless';
import { toReactFlowEdge } from './flowCanvasEdges';

export interface FlowCanvasStructuralTopologyInput {
  readonly graph: FlowGraph;
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly endTerminationTurnId: string | null;
  readonly loopGroups: readonly LoopExecutionGroup[];
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly internalLoopEdgeIds: ReadonlySet<string>;
  readonly availableAgents: readonly AgentProfile[];
  readonly showAllDataWires?: boolean | undefined;
  readonly registry: PluginRegistry;
  /** The paint; `BASE_GRAPH_SKIN` when not given. */
  readonly skin?: GraphSkin | undefined;
}

export interface FlowCanvasVisualStateInput {
  readonly liveTurnPositions: ReadonlyMap<string, NodePosition>;
  readonly selectedNodeId: NodeId | null;
  readonly selectedNodeIds?: ReadonlySet<NodeId> | undefined;
  readonly runningNodeIds?: ReadonlySet<NodeId> | undefined;
  readonly selectedEdgeId: string | null;
  readonly highlightedAgentId: AgentId | null;
  readonly highlightedConsultNameLower?: string | null | undefined;
  readonly openCardPopover?:
    | { readonly nodeId: NodeId; readonly kind: CardPopoverKind }
    | null
    | undefined;
  readonly openStepOutputTurnId?: string | null | undefined;
  readonly activeEdgeInteraction?: EdgeInteraction | undefined;
  readonly activeTurnFilter?: string | null | undefined;
  readonly selectedStepId?: string | null | undefined;
  readonly activeRound: FlowRoundDef | null;
  readonly roundTurnSet: ReadonlySet<string>;
  readonly hideTalkLines: boolean;
  readonly heatMode: FlowCanvasHeatMode;
  readonly isReadOnly?: boolean | undefined;
  readonly zoomTier?: ZoomDetailTier | undefined;
  readonly dropTargetTurnId?: string | null | undefined;
  readonly hoveredLogicalNodeId?: NodeId | null | undefined;
  readonly hoveredAgentId?: AgentId | null | undefined;
  readonly liveInstancePositions?:
    | ReadonlyMap<string, NodePosition>
    | undefined;
  readonly onAddStepInsideLoop?: ((loopNodeId: NodeId) => void) | undefined;
  readonly onSelectTurn?: ((turnId: string) => void) | undefined;
  readonly onAddAgentToTurn?: ((turnId: string) => void) | undefined;
  readonly onRenameTurn?:
    | ((turnId: string, nextTitle: string) => string | null)
    | undefined;
  readonly onStepOutputPopoverOpenChange?:
    | ((turnId: string, open: boolean) => void)
    | undefined;
  readonly onCardPopoverOpenChange?:
    | ((nodeId: NodeId, kind: CardPopoverKind, open: boolean) => void)
    | undefined;
  readonly onFocusDataNode?:
    | ((targetNodeId: NodeId, summaryLabel: string) => void)
    | undefined;
  readonly onFocusConsultPartner?:
    | ((
        sourceNodeId: NodeId,
        agentId: AgentId | null,
        agentName: string,
        targetNodeIds: readonly NodeId[],
        turnAppearanceCount: number,
      ) => void)
    | undefined;
}

export interface FlowCanvasTopologyInput
  extends FlowCanvasStructuralTopologyInput,
    FlowCanvasVisualStateInput {}

interface ProjectedLoopPackageItem {
  readonly flowNode: FlowNode;
  readonly loopGroup: LoopExecutionGroup;
  readonly subflowMemberCount: number;
}

interface ProjectedStandardInstanceItem {
  readonly flowNode: FlowNode;
  readonly displayNode: FlowNode;
  readonly instanceId: string;
  readonly logicalNodeId: NodeId;
  readonly instanceTurnId: string | null;
  readonly alsoInStepTitles: readonly string[];
  readonly nodeAgentId: string;
  readonly nodeAgentNameLower: string;
  readonly isBoundaryAnchor: boolean;
  readonly parentGroup: LoopExecutionGroup | undefined;
  readonly basePosition: NodePosition;
  /** The round cap of the loop the node sits in; null outside a loop. */
  readonly loopMaxRounds: number | null;
}

interface ProjectedVisualRouterItem {
  readonly id: string;
  readonly loopNodeId: NodeId;
  readonly loopTurnId: string | null | undefined;
  readonly memberNodeIds: readonly NodeId[];
  readonly position: NodePosition;
}

interface ClassifiedRawEdge {
  readonly edge: FlowEdge;
  readonly isInternal: boolean;
  readonly isConversation: boolean;
  readonly isNextRound: boolean;
  readonly isLoopBack: boolean;
  readonly isStartForwardInTurnFlow: boolean;
  readonly isWirelessInReadableMode: boolean;
}

export interface FlowCanvasStructuralTopology {
  readonly graph: FlowGraph;
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly endTerminationTurnId: string | null;
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly availableAgents: readonly AgentProfile[];
  readonly showAllDataWires: boolean;
  readonly registry: PluginRegistry;
  readonly skin: GraphSkin;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly entryInputsFrame: EntryInputsFrameBounds | null;
  readonly stepOutputByTurnId: ReadonlyMap<string, FlowStepOutputSpec>;
  readonly conversationBadgeByTurnId: ReadonlyMap<string, string>;
  readonly consultData: NodeConsultDataResult;
  readonly wirelessData: NodeWirelessDataResult;
  readonly projectedLoopPackages: readonly ProjectedLoopPackageItem[];
  readonly projectedStandardInstances: readonly ProjectedStandardInstanceItem[];
  readonly projectedVisualRouters: readonly ProjectedVisualRouterItem[];
  readonly visualRouterLoopIds: ReadonlySet<NodeId>;
  readonly classifiedEdges: readonly ClassifiedRawEdge[];
  readonly baseMacroSpineEdges: readonly Edge[];
  readonly rawAnchorEdges: readonly Edge[];
}

const EMPTY_LIVE_TURN_POSITIONS: ReadonlyMap<string, NodePosition> = new Map();

export interface FlowCanvasTopologyResult {
  readonly rfNodes: readonly PrometheonFlowNode[];
  readonly rfEdges: readonly Edge[];
  readonly appearancesByAgentId: ReadonlyMap<AgentId, ReadonlySet<string>>;
}

interface MacroPipelineBlock {
  readonly rfId: string;
  readonly blockKind: 'turn' | 'gate' | 'inputs';
  readonly turnId: string | null;
  readonly gateNodeId: NodeId | null;
  readonly entryHandle: string;
  readonly exitHandle: string;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly centerY: number;
}

interface EntryInputsFrameBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly nodeIds: readonly NodeId[];
}

/** The round cap of `group`'s loop (its controller's `max_iterations`); null without a loop. */
function loopCapOf(group: LoopExecutionGroup | undefined, nodeById: ReadonlyMap<NodeId, FlowNode>): number | null {
  if (group === undefined) return null;
  const controller = nodeById.get(group.loopNodeId);
  return controller !== undefined && 'LoopController' in controller.kind ? controller.kind.LoopController.policy.max_iterations : null;
}

function computeEntryInputsFrameBounds(
  nodes: readonly FlowNode[],
  effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>,
  knownTurnIds: ReadonlySet<string>,
): EntryInputsFrameBounds | null {
  const entryInputs = nodes.filter((node) => {
    if (!('Input' in node.kind)) {
      return false;
    }
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    return turnId === null || !knownTurnIds.has(turnId);
  });
  if (entryInputs.length === 0) {
    return null;
  }

  let minX = Number.POSITIVE_INFINITY;
  let minY = Number.POSITIVE_INFINITY;
  let maxRight = Number.NEGATIVE_INFINITY;
  let maxBottom = Number.NEGATIVE_INFINITY;

  for (const inputNode of entryInputs) {
    const dims = getNodeCardDimensions(inputNode);
    minX = Math.min(minX, inputNode.position.x);
    minY = Math.min(minY, inputNode.position.y);
    maxRight = Math.max(maxRight, inputNode.position.x + dims.width);
    maxBottom = Math.max(maxBottom, inputNode.position.y + dims.height);
  }

  const padX = 18;
  const padTop = 38;
  const padBottom = 18;
  return {
    x: minX - padX,
    y: minY - padTop,
    width: maxRight - minX + padX * 2,
    height: maxBottom - minY + padTop + padBottom,
    nodeIds: entryInputs.map((n) => n.id),
  };
}

function buildMacroSpineEdges(params: {
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly turnContainers: readonly TurnContainerLayout[];
  readonly stepOutputByTurnId: ReadonlyMap<string, FlowStepOutputSpec>;
  readonly entryInputsFrame: EntryInputsFrameBounds | null;
  readonly effectiveTurnByNodeId: ReadonlyMap<NodeId, string | null>;
  readonly loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly loopParentMap: ReadonlyMap<NodeId, LoopExecutionGroup>;
  readonly liveTurnPositions: ReadonlyMap<string, NodePosition>;
  readonly availableAgents: readonly AgentProfile[];
  readonly skin: GraphSkin;
}): readonly Edge[] {
  const {
    nodes,
    edges,
    turnContainers,
    stepOutputByTurnId,
    entryInputsFrame,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    loopParentMap,
    liveTurnPositions,
    availableAgents,
    skin,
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
    if (
      consultAndWireless.isExternalAutoDecisionGate(
        node,
        turnId,
        loopParentMap.has(node.id),
      )
    ) {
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
          if (
            idx !== undefined &&
            (bestInTurnIndex === null || idx > bestInTurnIndex)
          ) {
            bestInTurnIndex = idx;
          }
        }
      }
      if (edge.source_node === gate.id) {
        const tgtTurnId = effectiveTurnByNodeId.get(edge.target_node) ?? null;
        if (tgtTurnId !== null) {
          const idx = turnIndexById.get(tgtTurnId);
          if (
            idx !== undefined &&
            (bestOutTurnIndex === null || idx < bestOutTurnIndex)
          ) {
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

  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const macroBlocks: MacroPipelineBlock[] = [];
  if (entryInputsFrame !== null) {
    macroBlocks.push({
      rfId: VISUAL_INPUTS_GROUP_ID,
      blockKind: 'inputs',
      turnId: null,
      gateNodeId: null,
      entryHandle: 'inputs-entry',
      exitHandle: 'inputs-exit',
      x: entryInputsFrame.x,
      y: entryInputsFrame.y,
      width: entryInputsFrame.width,
      height: entryInputsFrame.height,
      centerY: entryInputsFrame.y + entryInputsFrame.height / 2,
    });
  }
  const pushGateBlock = (gate: FlowNode): void => {
    macroBlocks.push({
      rfId: gate.id,
      blockKind: 'gate',
      turnId: null,
      gateNodeId: gate.id,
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
      blockKind: 'turn',
      turnId: layout.turn.id,
      gateNodeId: null,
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

  const blockIndexByNodeId = new Map<NodeId, number>();
  macroBlocks.forEach((block, blockIdx) => {
    if (block.blockKind === 'inputs' && entryInputsFrame !== null) {
      for (const inputId of entryInputsFrame.nodeIds) {
        blockIndexByNodeId.set(inputId, blockIdx);
      }
      return;
    }
    if (block.blockKind === 'gate' && block.gateNodeId !== null) {
      blockIndexByNodeId.set(block.gateNodeId, blockIdx);
      return;
    }
    if (block.blockKind === 'turn' && block.turnId !== null) {
      for (const node of nodes) {
        if ((effectiveTurnByNodeId.get(node.id) ?? null) === block.turnId) {
          blockIndexByNodeId.set(node.id, blockIdx);
        }
      }
    }
  });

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
      ...edgePaint(skin.edges.spine),
    });
  }

  for (let idx = 0; idx < macroBlocks.length - 1; idx += 1) {
    const curr = macroBlocks[idx];
    const next = macroBlocks[idx + 1];
    if (curr === undefined || next === undefined) {
      continue;
    }
    const currStepOutput =
      curr.blockKind === 'turn' && curr.turnId !== null
        ? stepOutputByTurnId.get(curr.turnId)
        : undefined;
    let payloadLabel: string | undefined;
    if (currStepOutput !== undefined) {
      payloadLabel = currStepOutput.kind;
    } else if (curr.blockKind !== 'inputs') {
      const crossingPayloadKinds: string[] = [];
      for (const edge of edges) {
        if (
          edge.kind !== 'Forward' ||
          edge.interaction === 'Conversation' ||
          edge.interaction === 'NextRound'
        ) {
          continue;
        }
        const srcBlockIdx = blockIndexByNodeId.get(edge.source_node);
        const tgtBlockIdx = blockIndexByNodeId.get(edge.target_node);
        if (srcBlockIdx !== idx || tgtBlockIdx !== idx + 1) {
          continue;
        }
        const sourceNode = nodeById.get(edge.source_node);
        if (
          sourceNode === undefined ||
          consultAndWireless.isWorkspaceInputNode(sourceNode)
        ) {
          continue;
        }
        crossingPayloadKinds.push(
          consultAndWireless.resolveNodeDataPayloadKind(
            sourceNode,
            nodeById,
            loopGroupByControllerId,
            availableAgents,
          ),
        );
      }
      payloadLabel =
        consultAndWireless.formatMacroSpinePayloadLabel(crossingPayloadKinds);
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
      pathOptions: { ...(isRowWrap ? skin.corners.spineWrap : skin.corners.spine) },
      selectable: false,
      deletable: false,
      focusable: false,
      zIndex: 4,
      ...(payloadLabel !== undefined
        ? { label: payloadLabel, ...edgeLabelProps(skin.labels.spine) }
        : {}),
      ...edgePaint(skin.edges.spine),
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
      ...edgePaint(skin.edges.spineEnd),
    });
  }

  return spineEdges;
}

/**
 * Stage 1 (`PERF-003`): computes heavy structural graph projection, consult/wireless
 * relationships, pipeline instance layout, and resting macro-spine edges ONCE per
 * structural graph change (never on hover, selection, popover, zoom, or drag).
 */
export function buildFlowCanvasStructuralTopology(
  input: FlowCanvasStructuralTopologyInput,
): FlowCanvasStructuralTopology {
  const {
    graph,
    turnContainers,
    endTerminationTurnId,
    loopGroups,
    loopGroupByControllerId,
    loopParentMap,
    internalLoopEdgeIds,
    availableAgents,
    showAllDataWires = false,
    registry,
    skin = BASE_GRAPH_SKIN,
  } = input;

  const { nodes, edges } = graph;
  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    nodeById.set(node.id, node);
  }

  const effectiveTurnByNodeId = consultAndWireless.buildEffectiveTurnByNodeId(
    nodes,
    loopParentMap,
  );
  const knownTurnIds = new Set<string>(turnContainers.map((c) => c.turn.id));
  const entryInputsFrame = computeEntryInputsFrameBounds(
    nodes,
    effectiveTurnByNodeId,
    knownTurnIds,
  );

  // Single O(E) pass for both intra-step talk turns and workspace fan-out targets
  // (replaces O(T * E) edges.some inside the turnContainers loop).
  const intraStepTalkTurnIds = new Set<string>();
  const workspaceFanOutTargets = new Map<NodeId, Set<NodeId>>();
  for (const edge of edges) {
    if (edge.kind === 'Forward' && edge.interaction === 'Conversation') {
      const srcTurnId = effectiveTurnByNodeId.get(edge.source_node) ?? null;
      if (
        srcTurnId !== null &&
        srcTurnId === (effectiveTurnByNodeId.get(edge.target_node) ?? null)
      ) {
        intraStepTalkTurnIds.add(srcTurnId);
      }
    }
    const sourceNode = nodeById.get(edge.source_node);
    if (
      sourceNode !== undefined &&
      consultAndWireless.isWorkspaceInputNode(sourceNode)
    ) {
      let targets = workspaceFanOutTargets.get(sourceNode.id);
      if (targets === undefined) {
        targets = new Set<NodeId>();
        workspaceFanOutTargets.set(sourceNode.id, targets);
      }
      targets.add(edge.target_node);
    }
  }

  const stepOutputByTurnId = new Map<string, FlowStepOutputSpec>();
  const conversationBadgeByTurnId = new Map<string, string>();
  for (const layout of turnContainers) {
    const memberNodes = layout.memberNodeIds
      .map((id) => nodeById.get(id))
      .filter((n): n is FlowNode => n !== undefined);
    stepOutputByTurnId.set(
      layout.turn.id,
      resolveFlowStepOutputSpec(layout.turn, memberNodes, availableAgents),
    );
    const explicitTurns = layout.turn.conversation_turns ?? null;
    if (explicitTurns !== null && explicitTurns >= 1) {
      conversationBadgeByTurnId.set(
        layout.turn.id,
        say(
          explicitTurns === 1
            ? 'flowCanvas.conversation.one'
            : 'flowCanvas.conversation.other',
          { n: num(explicitTurns) },
        ),
      );
    } else {
      const hasLoop = memberNodes.some((n) => 'LoopController' in n.kind);
      if (!hasLoop && intraStepTalkTurnIds.has(layout.turn.id)) {
        conversationBadgeByTurnId.set(layout.turn.id, 'Conversation');
      }
    }
  }

  const externalAutoGateIds = new Set<NodeId>();
  for (const node of nodes) {
    const turnId = effectiveTurnByNodeId.get(node.id) ?? null;
    if (
      consultAndWireless.isExternalAutoDecisionGate(
        node,
        turnId,
        loopParentMap.has(node.id),
      )
    ) {
      externalAutoGateIds.add(node.id);
    }
  }

  const consultData = consultAndWireless.buildNodeConsultData({
    nodes,
    edges,
    turnContainers,
    effectiveTurnByNodeId,
    availableAgents,
  });

  const wirelessData = consultAndWireless.buildNodeWirelessData({
    nodes,
    edges,
    turnContainers,
    stepOutputByTurnId,
    effectiveTurnByNodeId,
    loopGroupByControllerId,
    internalLoopEdgeIds,
    workspaceFanOutTargets,
    externalAutoGateIds,
    availableAgents,
  });

  const pipelineProjection = projectPipelineLayout(graph);
  const turnTitleById = new Map<string, string>(
    (graph.ui_meta?.turns ?? []).map((t) => [t.id, t.title]),
  );
  const turnContainerById = new Map<string, TurnContainerLayout>(
    turnContainers.map((c) => [c.turn.id, c]),
  );
  const secondaryCursorByTurnId = new Map<string, number>();

  const projectedLoopPackages: ProjectedLoopPackageItem[] = [];
  const projectedStandardInstances: ProjectedStandardInstanceItem[] = [];
  const subflowNodeIds = new Set<NodeId>();
  for (const node of nodes) {
    if ('SubFlow' in node.kind) {
      subflowNodeIds.add(node.id);
    }
  }

  for (const flowNode of nodes) {
    const loopGroup = loopGroupByControllerId.get(flowNode.id);
    if (loopGroup !== undefined) {
      let subflowMemberCount = 0;
      for (const memberId of loopGroup.memberNodeIds) {
        if (subflowNodeIds.has(memberId)) {
          subflowMemberCount += 1;
        }
      }
      projectedLoopPackages.push({
        flowNode,
        loopGroup,
        subflowMemberCount,
      });
      continue;
    }

    const flowNodeAgentInfo = describeNodeAgent(flowNode, availableAgents);
    const nodeAgentId = flowNodeAgentInfo.agentId ?? '';
    const nodeAgentNameLower = (
      flowNodeAgentInfo.state === 'resolved'
        ? flowNodeAgentInfo.agentName
        : flowNodeAgentInfo.title
    ).toLowerCase();
    const isBoundaryAnchor =
      'Start' in flowNode.kind || 'End' in flowNode.kind;

    const projectedInstances =
      pipelineProjection.instancesByLogicalNodeId.get(flowNode.id) ?? [];
    const instanceEntries: readonly {
      readonly instanceId: string;
      readonly logicalNodeId: NodeId;
      readonly turnId: string | null;
      readonly isPrimary: boolean;
      readonly siblingTurnIds: readonly string[];
      readonly taskOverride: string | null;
      readonly relativePosition: NodePosition;
    }[] =
      projectedInstances.length >= 2
        ? projectedInstances
        : [
            {
              instanceId: flowNode.id,
              logicalNodeId: flowNode.id,
              turnId: effectiveTurnByNodeId.get(flowNode.id) ?? null,
              isPrimary: true,
              siblingTurnIds: [],
              taskOverride: null,
              relativePosition: { x: 28, y: 54 },
            },
          ];

    for (const inst of instanceEntries) {
      const instanceTurnId = inst.turnId;
      const alsoInStepTitles = inst.siblingTurnIds.map(
        (tid) => turnTitleById.get(tid) ?? tid,
      );
      const displayNode = buildInstanceDisplayNode(
        flowNode,
        instanceTurnId,
        inst.isPrimary,
        inst.taskOverride,
      );
      const parentGroup = inst.isPrimary
        ? loopParentMap.get(flowNode.id)
        : undefined;
      let basePosition: NodePosition;
      if (parentGroup !== undefined) {
        basePosition = {
          x: flowNode.position.x - parentGroup.bounds.x,
          y: flowNode.position.y - parentGroup.bounds.y,
        };
      } else {
        const targetBox =
          instanceTurnId !== null
            ? turnContainerById.get(instanceTurnId)
            : undefined;
        if (!inst.isPrimary && targetBox !== undefined) {
          const idx = secondaryCursorByTurnId.get(instanceTurnId ?? '') ?? 0;
          secondaryCursorByTurnId.set(instanceTurnId ?? '', idx + 1);
          const hasTaskPos =
            flowNode.ui_meta?.turn_tasks?.some(
              (t) => t.turn_id === instanceTurnId && t.position != null,
            ) === true;
          basePosition = hasTaskPos
            ? {
                x: targetBox.x + inst.relativePosition.x,
                y: targetBox.y + inst.relativePosition.y,
              }
            : {
                x:
                  (targetBox.memberNodeIds.length > 0
                    ? targetBox.x + targetBox.width - 28
                    : targetBox.x + 28) +
                  idx * 244,
                y: targetBox.y + 54,
              };
        } else {
          basePosition = { x: flowNode.position.x, y: flowNode.position.y };
        }
      }

      projectedStandardInstances.push({
        flowNode,
        displayNode,
        instanceId: inst.instanceId,
        logicalNodeId: flowNode.id,
        instanceTurnId,
        alsoInStepTitles,
        nodeAgentId,
        nodeAgentNameLower,
        isBoundaryAnchor,
        parentGroup,
        basePosition,
        loopMaxRounds: loopCapOf(loopParentMap.get(flowNode.id), nodeById),
      });
    }
  }

  const projectedVisualRouters: ProjectedVisualRouterItem[] = [];
  const visualRouterLoopIds = new Set<NodeId>();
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
    projectedVisualRouters.push({
      id: `${VISUAL_LOOP_ROUTER_PREFIX}${group.loopNodeId}`,
      loopNodeId: group.loopNodeId,
      loopTurnId: nodeById.get(group.loopNodeId)?.ui_meta?.turn_id,
      memberNodeIds: group.memberNodeIds,
      position: {
        x: 16,
        y: Math.max(
          48,
          Math.round(group.bounds.height / 2) - VISUAL_ROUTER_HEIGHT / 2,
        ),
      },
    });
  }

  const hasTurns = turnContainers.length > 0;
  const classifiedEdges: ClassifiedRawEdge[] = edges.map((edge) => {
    const isInternal = internalLoopEdgeIds.has(edge.id);
    const isConversation =
      edge.kind === 'Forward' && edge.interaction === 'Conversation';
    const isNextRound =
      edge.kind === 'Forward' && edge.interaction === 'NextRound';
    const isLoopBack = edge.kind === 'LoopBack';
    const sourceNode = nodeById.get(edge.source_node);
    const isStartForwardInTurnFlow =
      hasTurns &&
      sourceNode !== undefined &&
      'Start' in sourceNode.kind &&
      edge.kind === 'Forward';
    const isWirelessInReadableMode =
      !isConversation &&
      !isLoopBack &&
      !isInternal &&
      !isNextRound &&
      !isStartForwardInTurnFlow &&
      consultAndWireless.isDataEdgeWirelessInReadableMode({
        edge,
        hasTurns,
        nodeById,
        effectiveTurnByNodeId,
        internalLoopEdgeIds,
        workspaceFanOutTargets,
        externalAutoGateIds,
      });
    return {
      edge,
      isInternal,
      isConversation,
      isNextRound,
      isLoopBack,
      isStartForwardInTurnFlow,
      isWirelessInReadableMode,
    };
  });

  let baseMacroSpineEdges: readonly Edge[] = [];
  const rawAnchorEdges: Edge[] = [];
  if (!showAllDataWires) {
    baseMacroSpineEdges = buildMacroSpineEdges({
      nodes,
      edges,
      turnContainers,
      stepOutputByTurnId,
      entryInputsFrame,
      effectiveTurnByNodeId,
      loopGroupByControllerId,
      loopParentMap,
      liveTurnPositions: EMPTY_LIVE_TURN_POSITIONS,
      availableAgents,
      skin,
    });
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
      rawAnchorEdges.push({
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
        ...edgePaint(skin.edges.anchor),
      });
    }

    if (endNode !== undefined && finalTurnContainer !== undefined) {
      rawAnchorEdges.push({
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
        ...edgePaint(skin.edges.anchorEnd),
      });
    }
  }

  return {
    graph,
    turnContainers,
    endTerminationTurnId,
    loopGroupByControllerId,
    loopParentMap,
    availableAgents,
    showAllDataWires,
    registry,
    skin,
    effectiveTurnByNodeId,
    entryInputsFrame,
    stepOutputByTurnId,
    conversationBadgeByTurnId,
    consultData,
    wirelessData,
    projectedLoopPackages,
    projectedStandardInstances,
    projectedVisualRouters,
    visualRouterLoopIds,
    classifiedEdges,
    baseMacroSpineEdges,
    rawAnchorEdges,
  };
}

/**
 * Stage 2 (`PERF-003`): applies transient UI state (hover, selection, popovers,
 * live drag positions, zoom tier, focus filters) onto a cached structural topology
 * without re-running consult/wireless/pipeline/spine calculations.
 */
export function applyFlowCanvasVisualState(
  structural: FlowCanvasStructuralTopology,
  visual: FlowCanvasVisualStateInput,
): FlowCanvasTopologyResult {
  const {
    graph,
    turnContainers,
    loopGroupByControllerId,
    loopParentMap,
    availableAgents,
    showAllDataWires,
    registry,
    skin,
    effectiveTurnByNodeId,
    entryInputsFrame,
    stepOutputByTurnId,
    conversationBadgeByTurnId,
    consultData,
    wirelessData,
    projectedLoopPackages,
    projectedStandardInstances,
    projectedVisualRouters,
    visualRouterLoopIds,
    classifiedEdges,
    baseMacroSpineEdges,
    rawAnchorEdges,
  } = structural;

  const {
    liveTurnPositions,
    selectedNodeId,
    selectedNodeIds,
    runningNodeIds,
    selectedEdgeId,
    highlightedAgentId,
    highlightedConsultNameLower,
    openCardPopover = null,
    openStepOutputTurnId = null,
    activeEdgeInteraction,
    activeTurnFilter,
    selectedStepId = null,
    activeRound,
    roundTurnSet,
    hideTalkLines,
    heatMode,
    isReadOnly = false,
    zoomTier = 'near',
    dropTargetTurnId = null,
    hoveredLogicalNodeId = null,
    hoveredAgentId = null,
    liveInstancePositions,
    onAddStepInsideLoop,
    onSelectTurn,
    onAddAgentToTurn,
    onRenameTurn,
    onStepOutputPopoverOpenChange,
    onCardPopoverOpenChange,
    onFocusDataNode,
    onFocusConsultPartner,
  } = visual;

  // Lazy O(N) popover candidate calculation — O(0) when no feed/input popover is open.
  const openFeedCandidates =
    openCardPopover !== null && openCardPopover.kind === 'data-feeds'
      ? consultAndWireless.computeDataFeedCandidatesForInput(
          wirelessData.index,
          openCardPopover.nodeId,
        )
      : undefined;
  const openInputCandidates =
    openCardPopover !== null && openCardPopover.kind === 'data-in'
      ? consultAndWireless.computeDataInputCandidatesForAgent(
          wirelessData.index,
          openCardPopover.nodeId,
        )
      : undefined;

  const elevatedLoopId =
    openCardPopover !== null
      ? (loopParentMap.get(openCardPopover.nodeId)?.loopNodeId ?? null)
      : null;

  const hasTurnFilter =
    activeTurnFilter !== undefined && activeTurnFilter !== null;
  const hasRoundFilter = activeRound !== null;
  const hasActiveTurnFocus = hasTurnFilter || hasRoundFilter;
  const matchesFocusTurn = (turnId: string | null | undefined): boolean => {
    if (hasTurnFilter) {
      return turnId === activeTurnFilter;
    }
    if (hasRoundFilter) {
      return turnId !== undefined && turnId !== null && roundTurnSet.has(turnId);
    }
    return true;
  };

  const isNodeSelected = (flowNode: FlowNode): boolean => {
    if ('Start' in flowNode.kind || 'End' in flowNode.kind) {
      return false;
    }
    if (flowNode.id === selectedNodeId) {
      return true;
    }
    return selectedNodeIds?.has(flowNode.id) === true;
  };

  const inputsGroupNodes: PrometheonInputsGroupFlowNode[] =
    entryInputsFrame !== null
      ? [
          {
            id: VISUAL_INPUTS_GROUP_ID,
            type: 'prometheon-inputs-group',
            position: { x: entryInputsFrame.x, y: entryInputsFrame.y },
            zIndex: -1,
            selectable: false,
            draggable: false,
            focusable: false,
            className: hasActiveTurnFocus
              ? 'opacity-25 transition-opacity'
              : 'transition-opacity',
            data: {
              width: entryInputsFrame.width,
              height: entryInputsFrame.height,
              inputCount: entryInputsFrame.nodeIds.length,
              isTurnFaded: hasActiveTurnFocus,
            },
          },
        ]
      : [];

  const turnGroupNodes: PrometheonTurnGroupFlowNode[] = turnContainers.map(
    (layout) => {
      const livePosition = liveTurnPositions.get(layout.turn.id);
      const matchesTurn = matchesFocusTurn(layout.turn.id);
      const mergedConsultNames =
        consultData.consultNamesByTurnId.get(layout.turn.id) ??
        layout.consultAgentNames;
      const isOutputPopoverOpen = openStepOutputTurnId === layout.turn.id;
      return {
        id: `${TURN_BG_PREFIX}${layout.turn.id}`,
        type: 'prometheon-turn-group',
        position: livePosition ?? { x: layout.x, y: layout.y },
        zIndex: isOutputPopoverOpen ? 1000 : -1,
        selectable: false,
        draggable: !isReadOnly,
        dragHandle: '.turn-group-drag-handle',
        focusable: false,
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-25 transition-opacity',
        data: {
          layout,
          active:
            activeTurnFilter === layout.turn.id ||
            selectedStepId === layout.turn.id ||
            roundTurnSet.has(layout.turn.id),
          isTurnFaded: !matchesTurn,
          isDropTarget: dropTargetTurnId === layout.turn.id,
          stepOutputSpec: stepOutputByTurnId.get(layout.turn.id),
          conversationBadgeLabel: conversationBadgeByTurnId.get(layout.turn.id),
          isOutputPopoverOpen,
          onOutputPopoverOpenChange: onStepOutputPopoverOpenChange,
          consultAgentNames: mergedConsultNames,
          onSelectTurn,
          onAddAgentToTurn,
          addAgentDisabled: availableAgents.length === 0,
          onRenameTurn,
        },
      };
    },
  );

  const noopAddStep = (_loopNodeId: NodeId): void => undefined;
  const loopPackageNodes: PrometheonLoopPackageFlowNode[] =
    projectedLoopPackages.map((item) => {
      const { flowNode, loopGroup, subflowMemberCount } = item;
      const matchesTurn =
        matchesFocusTurn(flowNode.ui_meta?.turn_id) ||
        loopGroup.memberNodeIds.some((memberId) =>
          matchesFocusTurn(effectiveTurnByNodeId.get(memberId)),
        );
      return {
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
          : 'opacity-25 transition-opacity',
        zIndex: elevatedLoopId === flowNode.id ? 999 : 0,
        selected: isNodeSelected(flowNode),
        data: {
          flowNode,
          packagedStepCount: loopGroup.memberNodeIds.length,
          subflowMemberCount,
          isTurnFaded: !matchesTurn,
          onAddStepInsideLoop: onAddStepInsideLoop ?? noopAddStep,
        },
      };
    });

  const topLevelNodes: PrometheonStandardFlowNode[] = [];
  const packagedChildNodes: (
    | PrometheonStandardFlowNode
    | PrometheonVisualLoopRouterFlowNode
  )[] = [];

  for (const item of projectedStandardInstances) {
    const {
      flowNode,
      displayNode,
      instanceId,
      logicalNodeId,
      instanceTurnId,
      alsoInStepTitles,
      nodeAgentId,
      nodeAgentNameLower,
      isBoundaryAnchor,
      parentGroup,
      basePosition,
      loopMaxRounds,
    } = item;

    const isSameAgentHighlighted =
      (hoveredLogicalNodeId !== null &&
        hoveredLogicalNodeId === logicalNodeId) ||
      (hoveredAgentId !== null &&
        hoveredAgentId.length > 0 &&
        nodeAgentId === hoveredAgentId) ||
      (highlightedAgentId !== null &&
        highlightedAgentId.length > 0 &&
        nodeAgentId === highlightedAgentId) ||
      (highlightedConsultNameLower !== undefined &&
        highlightedConsultNameLower !== null &&
        highlightedConsultNameLower.length > 0 &&
        nodeAgentNameLower === highlightedConsultNameLower);

    const activePopoverKind: CardPopoverKind | null =
      openCardPopover !== null && openCardPopover.nodeId === logicalNodeId
        ? openCardPopover.kind
        : null;
    const isPopoverOpen = activePopoverKind !== null;

    const nodeConsultPartners = consultAndWireless.applyConsultPartnerHighlight(
      consultData.partnersByNodeId.get(logicalNodeId),
      highlightedAgentId,
      highlightedConsultNameLower,
    );
    const nodeConsultCandidates =
      consultData.candidatesByNodeId.get(logicalNodeId);
    const nodeWirelessInputs =
      wirelessData.wirelessInputsByNodeId.get(logicalNodeId);
    const nodeDataInputCandidates =
      activePopoverKind === 'data-in' ? openInputCandidates : undefined;
    const nodeDataFeeds = wirelessData.dataFeedsByInputId.get(logicalNodeId);
    const nodeDataFeedCandidates =
      activePopoverKind === 'data-feeds' ? openFeedCandidates : undefined;

    const matchesTurn = matchesFocusTurn(instanceTurnId);
    const nodeData: PrometheonStandardNodeData = {
      flowNode: displayNode,
      instanceId,
      logicalNodeId,
      instanceTurnId,
      alsoInStepTitles,
      zoomTier,
      registry,
      rosterAgents: availableAgents,
      heatMode,
      isSameAgentHighlighted,
      consultPartners: nodeConsultPartners,
      consultCandidates: nodeConsultCandidates,
      wirelessDataInputs: nodeWirelessInputs,
      dataInputCandidates: nodeDataInputCandidates,
      dataFeeds: nodeDataFeeds,
      dataFeedCandidates: nodeDataFeedCandidates,
      showAllDataWires,
      hideTalkLines,
      isTurnFaded: !matchesTurn,
      openPopoverKind: activePopoverKind,
      onCardPopoverOpenChange,
      onFocusDataNode,
      onFocusConsultPartner,
      loopMaxRounds,
    };
    const isSelectedInst =
      isNodeSelected(flowNode) || selectedNodeIds?.has(instanceId) === true;

    if (parentGroup !== undefined) {
      packagedChildNodes.push({
        id: instanceId,
        type: 'prometheon-node',
        parentId: parentGroup.loopNodeId,
        position: basePosition,
        className: matchesTurn
          ? 'transition-opacity'
          : 'opacity-25 transition-opacity',
        zIndex: isPopoverOpen ? 1000 : 10,
        selectable: !isBoundaryAnchor,
        selected: isSelectedInst,
        data: nodeData,
      });
      continue;
    }

    const livePos = liveInstancePositions?.get(instanceId);
    topLevelNodes.push({
      id: instanceId,
      type: 'prometheon-node',
      position: livePos ?? basePosition,
      className: matchesTurn
        ? 'transition-opacity'
        : 'opacity-25 transition-opacity',
      zIndex: isPopoverOpen ? 1000 : 5,
      selectable: !isBoundaryAnchor,
      selected: isSelectedInst,
      data: nodeData,
    });
  }

  for (const router of projectedVisualRouters) {
    const matchesLoopTurn =
      matchesFocusTurn(router.loopTurnId) ||
      router.memberNodeIds.some((memberId) =>
        matchesFocusTurn(effectiveTurnByNodeId.get(memberId)),
      );
    packagedChildNodes.push({
      id: router.id,
      type: 'prometheon-visual-loop-router',
      parentId: router.loopNodeId,
      position: router.position,
      selectable: false,
      draggable: false,
      focusable: false,
      zIndex: 10,
      className: matchesLoopTurn
        ? 'transition-opacity'
        : 'opacity-25 transition-opacity',
      style: VISUAL_ROUTER_WRAPPER_STYLE,
      data: {
        loopNodeId: router.loopNodeId,
        isTurnFaded: !matchesLoopTurn,
      },
    });
  }

  const rfEdges: Edge[] = [];
  for (const item of classifiedEdges) {
    const {
      edge,
      isInternal,
      isConversation,
      isNextRound,
      isLoopBack,
      isStartForwardInTurnFlow,
      isWirelessInReadableMode,
    } = item;
    const isSelected = edge.id === selectedEdgeId;
    let isVisible = isSelected;
    if (!isVisible) {
      if (isConversation) {
        isVisible =
          !hideTalkLines &&
          (showAllDataWires || activeEdgeInteraction === 'Conversation');
      } else if (
        showAllDataWires ||
        isLoopBack ||
        isInternal ||
        isNextRound
      ) {
        isVisible = true;
      } else if (!isStartForwardInTurnFlow && !isWirelessInReadableMode) {
        isVisible = true;
      }
    }
    if (!isVisible) {
      continue;
    }

    const isExecuting =
      runningNodeIds?.has(edge.source_node) === true ||
      runningNodeIds?.has(edge.target_node) === true;
    const base = toReactFlowEdge(edge, {
      isInternalLoopEdge: isInternal,
      selected: isSelected,
      executing: isExecuting,
      skin,
    });

    if (!showAllDataWires) {
      if (
        edge.kind === 'Forward' &&
        edge.source_port === 'continue' &&
        visualRouterLoopIds.has(edge.source_node)
      ) {
        rfEdges.push({
          ...base,
          source: `${VISUAL_LOOP_ROUTER_PREFIX}${edge.source_node}`,
          sourceHandle: 'router-out',
          type: 'smoothstep',
          ...edgePaint(
            isSelected ? skin.edges.routerOn.selected : skin.edges.routerOn.idle,
          ),
        });
        continue;
      }

      if (
        edge.kind === 'LoopBack' &&
        visualRouterLoopIds.has(edge.target_node)
      ) {
        const targetGroup = loopGroupByControllerId.get(edge.target_node);
        const returnRailY =
          targetGroup !== undefined
            ? targetGroup.bounds.y + targetGroup.bounds.height - 10
            : undefined;
        rfEdges.push({
          ...base,
          target: `${VISUAL_LOOP_ROUTER_PREFIX}${edge.target_node}`,
          targetHandle: 'router-feedback',
          type: 'prometheon-loop-back',
          animated: false,
          data: {
            ...(base.data ?? {}),
            ...(returnRailY !== undefined ? { returnRailY } : {}),
          },
          ...edgePaint(
            isSelected
              ? skin.edges.routerBack.selected
              : skin.edges.routerBack.idle,
          ),
        });
        continue;
      }
    }

    rfEdges.push(base);
  }

  // Macro Pipeline Spine vs raw-wire Start/End visual anchors
  if (!showAllDataWires) {
    if (liveTurnPositions.size === 0) {
      rfEdges.push(...baseMacroSpineEdges);
    } else {
      const spineEdges = buildMacroSpineEdges({
        nodes: graph.nodes,
        edges: graph.edges,
        turnContainers,
        stepOutputByTurnId,
        entryInputsFrame,
        effectiveTurnByNodeId,
        loopGroupByControllerId,
        loopParentMap,
        liveTurnPositions,
        availableAgents,
        skin,
      });
      rfEdges.push(...spineEdges);
    }
  } else {
    rfEdges.push(...rawAnchorEdges);
  }

  const resolvedEdges: Edge[] = hasActiveTurnFocus
    ? rfEdges.map((edge) => {
        const resolveEndpointTurnId = (rfNodeId: string): string | null => {
          if (rfNodeId.startsWith(TURN_BG_PREFIX)) {
            return rfNodeId.slice(TURN_BG_PREFIX.length);
          }
          if (rfNodeId === VISUAL_INPUTS_GROUP_ID) {
            return null;
          }
          if (rfNodeId.startsWith(VISUAL_LOOP_ROUTER_PREFIX)) {
            return (
              effectiveTurnByNodeId.get(
                rfNodeId.slice(VISUAL_LOOP_ROUTER_PREFIX.length),
              ) ?? null
            );
          }
          const parsed = parseProjectedInstanceIdentity(rfNodeId);
          return (
            parsed.turnId ??
            effectiveTurnByNodeId.get(parsed.logicalNodeId) ??
            null
          );
        };
        const srcMatches = matchesFocusTurn(resolveEndpointTurnId(edge.source));
        const tgtMatches = matchesFocusTurn(resolveEndpointTurnId(edge.target));
        if (srcMatches && tgtMatches) {
          return edge;
        }
        return {
          ...edge,
          className: cn(edge.className, 'opacity-25 transition-opacity'),
          style: {
            ...(edge.style ?? {}),
            opacity: 0.25,
          },
          data: {
            ...(edge.data ?? {}),
            turnFaded: true,
          },
        };
      })
    : rfEdges;

  return {
    rfNodes: [
      ...inputsGroupNodes,
      ...turnGroupNodes,
      ...loopPackageNodes,
      ...topLevelNodes,
      ...packagedChildNodes,
    ],
    rfEdges: resolvedEdges,
    appearancesByAgentId: consultData.appearancesByAgentId,
  };
}

export function buildFlowCanvasTopology(
  input: FlowCanvasTopologyInput,
): FlowCanvasTopologyResult {
  return applyFlowCanvasVisualState(
    buildFlowCanvasStructuralTopology(input),
    input,
  );
}

export function parseProjectedInstanceIdentity(rfNodeId: string): { readonly logicalNodeId: NodeId; readonly turnId: string | null } {
  const idx = rfNodeId.indexOf('::turn::');
  return idx > 0 ? { logicalNodeId: rfNodeId.slice(0, idx), turnId: rfNodeId.slice(idx + 8) } : { logicalNodeId: rfNodeId, turnId: null };
}

export function getActiveTurnIdsForNode(node: FlowNode, validTurnIds: ReadonlySet<string>): string[] {
  const seen = new Set<string>();
  const primary = node.ui_meta?.turn_id?.trim() ?? '';
  if (primary.length > 0 && validTurnIds.has(primary)) seen.add(primary);
  for (const task of node.ui_meta?.turn_tasks ?? []) {
    const tId = task.turn_id.trim();
    if (tId.length > 0 && validTurnIds.has(tId)) seen.add(tId);
  }
  return [...seen];
}

export function findContainingLoopGroup(groups: readonly LoopExecutionGroup[], point: NodePosition, excludeId: NodeId): LoopExecutionGroup | null {
  return groups.find((g) => g.loopNodeId !== excludeId && point.x >= g.bounds.x && point.x <= g.bounds.x + g.bounds.width && point.y >= g.bounds.y && point.y <= g.bounds.y + g.bounds.height) ?? null;
}

export function buildInstanceDisplayNode(flowNode: FlowNode, turnId: string | null, isPrimary: boolean, taskOverride: string | null): FlowNode {
  if (isPrimary) return flowNode;
  const ui_meta = { ...(flowNode.ui_meta ?? {}), turn_id: turnId };
  if (taskOverride !== null && 'Agent' in flowNode.kind) {
    return { ...flowNode, kind: { Agent: { ...flowNode.kind.Agent, overrides: { ...(flowNode.kind.Agent.overrides ?? {}), main_prompt: taskOverride } } }, ui_meta };
  }
  return { ...flowNode, ui_meta };
}
