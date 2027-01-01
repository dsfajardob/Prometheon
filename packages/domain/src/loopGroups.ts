import { CANONICAL_PORTS } from '@prometheon/contracts';
import type {
  FlowEdge,
  FlowNode,
  NodeId,
  PortId,
} from '@prometheon/contracts';

export interface LoopGroupBounds {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface LoopExecutionGroup {
  readonly loopNodeId: NodeId;
  readonly memberNodeIds: readonly NodeId[];
  readonly internalEdgeIds: readonly string[];
  readonly bounds: LoopGroupBounds;
}

export const LOOP_PACKAGE_HEADER_HEIGHT: number = 44;
export const LOOP_PACKAGE_ROUTER_LANE_WIDTH: number = 136;
export const LOOP_PACKAGE_PADDING_X: number = 28;
export const LOOP_PACKAGE_PADDING_BOTTOM: number = 44;
export const LOOP_PACKAGE_MIN_WIDTH: number = 380;
export const LOOP_PACKAGE_MIN_HEIGHT: number = 176;
export const ESTIMATED_NODE_CARD_WIDTH: number = 212;
/** An agent card at its tallest in the editor: with a footer (input chips, or selected) it
 * measures 117-118 px in every look, so a step frame keeps its "Out:" line clear of it. */
export const ESTIMATED_NODE_CARD_HEIGHT: number = 120;

const LOOP_PACKAGE_HEADER_GAP = 20;

export function isLoopMemberEligible(node: FlowNode): boolean {
  return 'Agent' in node.kind || 'Harness' in node.kind || 'Router' in node.kind || 'SubFlow' in node.kind || 'Code' in node.kind;
}

function isLoopControllerNode(node: FlowNode): boolean {
  return 'LoopController' in node.kind;
}

function collectForwardReachable(
  loopNodeId: NodeId,
  startPorts: ReadonlySet<PortId>,
  edges: readonly FlowEdge[],
  forwardAdj: ReadonlyMap<NodeId, readonly NodeId[]>,
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
): Set<NodeId> {
  const visited = new Set<NodeId>();
  const queue: NodeId[] = [];

  for (const edge of edges) {
    if (
      edge.kind === 'Forward' &&
      edge.source_node === loopNodeId &&
      startPorts.has(edge.source_port) &&
      edge.target_node !== loopNodeId &&
      nodeMap.has(edge.target_node) &&
      !visited.has(edge.target_node)
    ) {
      visited.add(edge.target_node);
      queue.push(edge.target_node);
    }
  }

  let head = 0;
  while (head < queue.length) {
    const current = queue[head];
    head += 1;
    if (current === undefined) {
      continue;
    }
    const neighbors = forwardAdj.get(current) ?? [];
    for (const next of neighbors) {
      if (next !== loopNodeId && nodeMap.has(next) && !visited.has(next)) {
        visited.add(next);
        queue.push(next);
      }
    }
  }

  return visited;
}

function collectReverseReachable(
  loopNode: FlowNode,
  edges: readonly FlowEdge[],
  reverseForwardAdj: ReadonlyMap<NodeId, readonly NodeId[]>,
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
): Set<NodeId> {
  const feedbackPorts = new Set<PortId>([CANONICAL_PORTS.LOOP_FEEDBACK]);
  for (const inputPort of loopNode.inputs) {
    if (inputPort.is_loop_feedback) {
      feedbackPorts.add(inputPort.id);
    }
  }

  const visited = new Set<NodeId>();
  const queue: NodeId[] = [];

  for (const edge of edges) {
    if (
      edge.kind === 'LoopBack' &&
      edge.target_node === loopNode.id &&
      feedbackPorts.has(edge.target_port) &&
      edge.source_node !== loopNode.id &&
      nodeMap.has(edge.source_node) &&
      !visited.has(edge.source_node)
    ) {
      visited.add(edge.source_node);
      queue.push(edge.source_node);
    }
  }

  let head = 0;
  while (head < queue.length) {
    const current = queue[head];
    head += 1;
    if (current === undefined) {
      continue;
    }
    const predecessors = reverseForwardAdj.get(current) ?? [];
    for (const prev of predecessors) {
      if (prev !== loopNode.id && nodeMap.has(prev) && !visited.has(prev)) {
        visited.add(prev);
        queue.push(prev);
      }
    }
  }

  return visited;
}

function computeGroupBounds(
  loopNode: FlowNode,
  memberNodeIds: readonly NodeId[],
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
): LoopGroupBounds {
  if (memberNodeIds.length === 0) {
    return {
      x: loopNode.position.x,
      y: loopNode.position.y,
      width: LOOP_PACKAGE_MIN_WIDTH,
      height: LOOP_PACKAGE_MIN_HEIGHT,
    };
  }

  let minMemberX = Number.POSITIVE_INFINITY;
  let maxMemberX = Number.NEGATIVE_INFINITY;
  let minMemberY = Number.POSITIVE_INFINITY;
  let maxMemberY = Number.NEGATIVE_INFINITY;
  let foundMember = false;

  for (const memberId of memberNodeIds) {
    const member = nodeMap.get(memberId);
    if (member === undefined) {
      continue;
    }
    foundMember = true;
    if (member.position.x < minMemberX) {
      minMemberX = member.position.x;
    }
    if (member.position.x > maxMemberX) {
      maxMemberX = member.position.x;
    }
    if (member.position.y < minMemberY) {
      minMemberY = member.position.y;
    }
    if (member.position.y > maxMemberY) {
      maxMemberY = member.position.y;
    }
  }

  if (!foundMember) {
    return {
      x: loopNode.position.x,
      y: loopNode.position.y,
      width: LOOP_PACKAGE_MIN_WIDTH,
      height: LOOP_PACKAGE_MIN_HEIGHT,
    };
  }

  const x = Math.min(
    loopNode.position.x,
    minMemberX - LOOP_PACKAGE_ROUTER_LANE_WIDTH,
  );
  const y = Math.min(
    loopNode.position.y,
    minMemberY - LOOP_PACKAGE_HEADER_HEIGHT - LOOP_PACKAGE_HEADER_GAP,
  );
  const right = Math.max(
    x + LOOP_PACKAGE_MIN_WIDTH,
    maxMemberX + ESTIMATED_NODE_CARD_WIDTH + LOOP_PACKAGE_PADDING_X,
  );
  const bottom = Math.max(
    y + LOOP_PACKAGE_MIN_HEIGHT,
    maxMemberY + ESTIMATED_NODE_CARD_HEIGHT + LOOP_PACKAGE_PADDING_BOTTOM,
  );

  return {
    x,
    y,
    width: right - x,
    height: bottom - y,
  };
}

export function detectLoopExecutionGroups(
  nodes: readonly FlowNode[],
  edges: readonly FlowEdge[],
): readonly LoopExecutionGroup[] {
  const nodeMap = new Map<NodeId, FlowNode>();
  for (const node of nodes) {
    if (!nodeMap.has(node.id)) {
      nodeMap.set(node.id, node);
    }
  }

  const forwardAdj = new Map<NodeId, NodeId[]>();
  const reverseForwardAdj = new Map<NodeId, NodeId[]>();

  for (const edge of edges) {
    if (edge.kind !== 'Forward') {
      continue;
    }
    if (!nodeMap.has(edge.source_node) || !nodeMap.has(edge.target_node)) {
      continue;
    }

    const forwardNeighbors = forwardAdj.get(edge.source_node);
    if (forwardNeighbors === undefined) {
      forwardAdj.set(edge.source_node, [edge.target_node]);
    } else {
      forwardNeighbors.push(edge.target_node);
    }

    const reverseNeighbors = reverseForwardAdj.get(edge.target_node);
    if (reverseNeighbors === undefined) {
      reverseForwardAdj.set(edge.target_node, [edge.source_node]);
    } else {
      reverseNeighbors.push(edge.source_node);
    }
  }

  const continueStartPorts = new Set<PortId>([CANONICAL_PORTS.LOOP_CONTINUE]);
  const exitStartPorts = new Set<PortId>([
    CANONICAL_PORTS.LOOP_EXIT,
    CANONICAL_PORTS.LOOP_BREAK_REASON,
  ]);

  const claimedMemberIds = new Set<NodeId>();
  const groups: LoopExecutionGroup[] = [];

  for (const loopNode of nodes) {
    if (!isLoopControllerNode(loopNode)) {
      continue;
    }

    const forwardReachable = collectForwardReachable(
      loopNode.id,
      continueStartPorts,
      edges,
      forwardAdj,
      nodeMap,
    );
    const reverseReachable = collectReverseReachable(
      loopNode,
      edges,
      reverseForwardAdj,
      nodeMap,
    );

    let candidateMemberIds: ReadonlySet<NodeId>;
    if (reverseReachable.size > 0) {
      const intersection = new Set<NodeId>();
      for (const nodeId of forwardReachable) {
        if (reverseReachable.has(nodeId)) {
          intersection.add(nodeId);
        }
      }
      candidateMemberIds = intersection;
    } else {
      const exitReachable = collectForwardReachable(
        loopNode.id,
        exitStartPorts,
        edges,
        forwardAdj,
        nodeMap,
      );
      const authoringBody = new Set<NodeId>();
      for (const nodeId of forwardReachable) {
        if (!exitReachable.has(nodeId)) {
          authoringBody.add(nodeId);
        }
      }
      candidateMemberIds = authoringBody;
    }

    const loopTurnId = loopNode.ui_meta?.turn_id ?? null;
    const declaredMemberIds = new Set<NodeId>(
      loopNode.ui_meta?.loop_member_ids ?? [],
    );

    const memberNodeIds: NodeId[] = [];
    for (const node of nodes) {
      const isEdgeMember = candidateMemberIds.has(node.id);
      const isDeclaredMember =
        isLoopMemberEligible(node) &&
        (node.ui_meta?.turn_id ?? null) === loopTurnId &&
        (declaredMemberIds.has(node.id) ||
          node.ui_meta?.parent_loop_id === loopNode.id);
      if (
        node.id !== loopNode.id &&
        !isLoopControllerNode(node) &&
        !claimedMemberIds.has(node.id) &&
        (isEdgeMember || isDeclaredMember)
      ) {
        memberNodeIds.push(node.id);
        claimedMemberIds.add(node.id);
      }
    }

    const packageNodeSet = new Set<NodeId>([loopNode.id, ...memberNodeIds]);
    const internalEdgeIds: string[] = [];
    for (const edge of edges) {
      if (
        !packageNodeSet.has(edge.source_node) ||
        !packageNodeSet.has(edge.target_node)
      ) {
        continue;
      }
      if (
        edge.source_node === loopNode.id &&
        (edge.source_port === CANONICAL_PORTS.LOOP_EXIT ||
          edge.source_port === CANONICAL_PORTS.LOOP_BREAK_REASON)
      ) {
        continue;
      }
      if (
        edge.target_node === loopNode.id &&
        edge.target_port === CANONICAL_PORTS.LOOP_IN
      ) {
        continue;
      }
      internalEdgeIds.push(edge.id);
    }

    groups.push({
      loopNodeId: loopNode.id,
      memberNodeIds,
      internalEdgeIds,
      bounds: computeGroupBounds(loopNode, memberNodeIds, nodeMap),
    });
  }

  return groups;
}

export function getLoopParentMap(
  groups: readonly LoopExecutionGroup[],
): ReadonlyMap<NodeId, LoopExecutionGroup> {
  const parentMap = new Map<NodeId, LoopExecutionGroup>();
  for (const group of groups) {
    for (const memberId of group.memberNodeIds) {
      parentMap.set(memberId, group);
    }
  }
  return parentMap;
}

/** What a Code node's screens want from the loops of a flow (`codeLoopFacts`). */
export interface CodeLoopFacts {
  /** The round cap of the loop the node sits in; null outside a loop. */
  readonly maxRounds: number | null;
  /**
   * For a loop: the fields of the Code node whose result comes back to the loop (its `LoopBack`
   * edge), which `output.<field>` of the stop condition reads: the condition's chips.
   */
  readonly fields: readonly string[];
  /**
   * For a loop whose only member is a Code node declaring fields: those fields. The save check
   * warns on a stop condition reading any other (`loop_field_unknown`); null when it does not check.
   */
  readonly checkedFields: readonly string[] | null;
}

const declaredNames = (node: FlowNode | undefined): readonly string[] =>
  node !== undefined && 'Code' in node.kind ? (node.kind.Code.data_fields ?? []).map((field) => field.name) : [];

/**
 * The loop `nodeId` sits in (its round cap) and, when `nodeId` is a loop, the fields its stop
 * condition can read and those the save check holds it to. The members the check counts are the
 * ones the validator counts: the loop's `loop_member_ids` and the nodes naming it `parent_loop_id`.
 */
export function codeLoopFacts(nodes: readonly FlowNode[], edges: readonly FlowEdge[], nodeId: NodeId): CodeLoopFacts {
  const groups = detectLoopExecutionGroups(nodes, edges);
  const byId = new Map<NodeId, FlowNode>(nodes.map((node) => [node.id, node]));
  const self = byId.get(nodeId);
  const capOf = (loopId: NodeId): number | null => {
    const loop = byId.get(loopId);
    return loop !== undefined && 'LoopController' in loop.kind ? loop.kind.LoopController.policy.max_iterations : null;
  };
  const around = groups.find((group) => group.memberNodeIds.includes(nodeId));
  const maxRounds = around === undefined ? null : capOf(around.loopNodeId);
  if (self === undefined || !('LoopController' in self.kind)) return { maxRounds, fields: [], checkedFields: null };
  const fields: string[] = [];
  for (const edge of edges) {
    if (edge.kind !== 'LoopBack' || edge.target_node !== nodeId || edge.source_node === nodeId) continue;
    for (const field of declaredNames(byId.get(edge.source_node))) if (!fields.includes(field)) fields.push(field);
  }
  const members = new Set<NodeId>((self.ui_meta?.loop_member_ids ?? []).filter((id) => id !== nodeId));
  for (const node of nodes) if (node.id !== nodeId && node.ui_meta?.parent_loop_id === nodeId) members.add(node.id);
  const [only] = members;
  const checked = members.size === 1 && only !== undefined ? declaredNames(byId.get(only)) : [];
  return { maxRounds, fields, checkedFields: checked.length > 0 ? checked : null };
}
