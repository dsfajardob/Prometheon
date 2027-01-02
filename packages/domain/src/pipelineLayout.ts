import type {
  FlowGraph, FlowNode, FlowNodeTurnTask, FlowTurnDef, NodeId, NodePosition, OutputKind, StepId,
} from '@prometheon/contracts';
import {
  getTurnContainerTone, TURN_GROUP_MIN_HEIGHT, TURN_GROUP_MIN_WIDTH,
  TURN_GROUP_PAD_BOTTOM, TURN_GROUP_PAD_TOP, TURN_GROUP_PAD_X,
} from './flowEngineClass';
import type { TurnContainerTone } from './flowEngineClass';
import {
  detectLoopExecutionGroups, ESTIMATED_NODE_CARD_HEIGHT, ESTIMATED_NODE_CARD_WIDTH,
  LOOP_PACKAGE_HEADER_HEIGHT, LOOP_PACKAGE_MIN_HEIGHT, LOOP_PACKAGE_MIN_WIDTH,
  LOOP_PACKAGE_PADDING_BOTTOM, LOOP_PACKAGE_PADDING_X, LOOP_PACKAGE_ROUTER_LANE_WIDTH,
} from './loopGroups';
import type { LoopExecutionGroup, LoopGroupBounds } from './loopGroups';

export const DEFAULT_PIPELINE_WRAP_WIDTH: number = 1440;

const MARGIN_X = 32;
const MARGIN_Y = 36;
/** The space `projectPipelineLayout` leaves right of and below a pipeline, for measuring one again. */
export const PIPELINE_LAYOUT_MARGIN: { readonly x: number; readonly y: number } = { x: MARGIN_X, y: MARGIN_Y };
const TURN_GAP_X = 48;
const ROW_GAP_Y = 56;
const CARD_GAP_X = 32;
const CARD_GAP_Y = 24;
const STRIP_PAD_X = 24;
const STRIP_PAD_TOP = 48;
const STRIP_PAD_BOTTOM = 24;

export interface PipelineLayoutOptions { readonly wrapWidth?: number | undefined; }
export type ProjectedNodeRole = 'anchor' | 'entry_input' | 'turn_member' | 'unassigned';

export interface ProjectedNodeInstance {
  readonly instanceId: string;
  readonly logicalNodeId: NodeId;
  readonly node: FlowNode;
  readonly turnId: StepId | null;
  readonly isPrimary: boolean;
  readonly siblingTurnIds: readonly StepId[];
  readonly taskOverride: string | null;
  readonly outputKindOverride: OutputKind | null;
  readonly parentLoopId: NodeId | null;
  readonly position: NodePosition;
  readonly relativePosition: NodePosition;
  readonly width: number;
  readonly height: number;
  readonly role: ProjectedNodeRole;
}

export interface TurnBoxLayout {
  readonly turn: FlowTurnDef;
  readonly stepIndex: number;
  readonly tone: TurnContainerTone;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly rowIndex: number;
  readonly colIndex: number;
  readonly instanceIds: readonly string[];
  readonly memberLogicalNodeIds: readonly NodeId[];
  readonly loopGroups: readonly LoopExecutionGroup[];
}

export interface UnassignedStripLayout {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly nodeIds: readonly NodeId[];
  readonly instanceIds: readonly string[];
}

export interface PipelineLayoutProjection {
  readonly wrapWidth: number;
  readonly totalWidth: number;
  readonly totalHeight: number;
  readonly instances: readonly ProjectedNodeInstance[];
  readonly instancesById: ReadonlyMap<string, ProjectedNodeInstance>;
  readonly instancesByLogicalNodeId: ReadonlyMap<NodeId, readonly ProjectedNodeInstance[]>;
  readonly turnBoxes: readonly TurnBoxLayout[];
  readonly unassignedNodeIds: readonly NodeId[];
  readonly unassignedStripBox: UnassignedStripLayout | null;
}

interface LocalMemberDraft {
  readonly base: ProjectedNodeInstance;
  readonly explicitTaskPos: NodePosition | null;
  relativeX: number;
  relativeY: number;
}

interface TurnBoxDraft {
  readonly turn: FlowTurnDef;
  readonly stepIndex: number;
  readonly tone: TurnContainerTone;
  readonly members: LocalMemberDraft[];
  readonly loopGroups: LoopExecutionGroup[];
  readonly width: number;
  readonly height: number;
}

function getCardDimensions(node: FlowNode): { readonly width: number; readonly height: number } {
  if ('Start' in node.kind || 'End' in node.kind) return { width: 120, height: 48 };
  if ('Input' in node.kind) return { width: 204, height: 84 };
  if ('LoopController' in node.kind) return { width: 240, height: 112 };
  if ('Router' in node.kind) {
    if (node.ui_meta?.gate_role === 'AutoDecision') return { width: 132, height: 64 };
    if (node.ui_meta?.gate_role === 'HumanReview') return { width: 184, height: 76 };
    return { width: 176, height: 76 };
  }
  return { width: ESTIMATED_NODE_CARD_WIDTH, height: ESTIMATED_NODE_CARD_HEIGHT };
}

export function formatProjectedInstanceId(logicalNodeId: NodeId, turnId: StepId, isPrimary: boolean): string {
  return isPrimary ? logicalNodeId : `${logicalNodeId}::turn::${turnId}`;
}

function resolveActiveTurnIds(node: FlowNode, validTurnOrder: ReadonlyMap<StepId, number>): readonly StepId[] {
  const collected = new Set<StepId>();
  const primary = node.ui_meta?.turn_id?.trim() ?? '';
  if (primary.length > 0 && validTurnOrder.has(primary)) collected.add(primary);
  for (const task of node.ui_meta?.turn_tasks ?? []) {
    const id = task.turn_id.trim();
    if (id.length > 0 && validTurnOrder.has(id)) collected.add(id);
  }
  return [...collected].sort((a, b) => (validTurnOrder.get(a) ?? 0) - (validTurnOrder.get(b) ?? 0));
}

function findTurnTask(node: FlowNode, turnId: StepId): FlowNodeTurnTask | undefined {
  return (node.ui_meta?.turn_tasks ?? []).find((t) => t.turn_id.trim() === turnId);
}

function resolveLocalCollisions(members: LocalMemberDraft[]): void {
  const placed: LocalMemberDraft[] = [];
  for (const m of members) {
    let x = Math.max(TURN_GROUP_PAD_X, m.relativeX);
    const y = Math.max(TURN_GROUP_PAD_TOP, m.relativeY);
    let moved = true;
    while (moved) {
      moved = false;
      for (const o of placed) {
        const overlapX = x + m.base.width + CARD_GAP_X > o.relativeX && o.relativeX + o.base.width + CARD_GAP_X > x;
        const overlapY = y + m.base.height + CARD_GAP_Y > o.relativeY && o.relativeY + o.base.height + CARD_GAP_Y > y;
        if (overlapX && overlapY) {
          x = o.relativeX + o.base.width + CARD_GAP_X;
          moved = true;
        }
      }
    }
    m.relativeX = x;
    m.relativeY = y;
    placed.push(m);
  }
}

function computeLocalLoopBounds(loopMember: LocalMemberDraft, body: readonly LocalMemberDraft[]): LoopGroupBounds {
  if (body.length === 0) {
    return { x: loopMember.relativeX, y: loopMember.relativeY, width: LOOP_PACKAGE_MIN_WIDTH, height: LOOP_PACKAGE_MIN_HEIGHT };
  }
  const minX = Math.min(...body.map((b) => b.relativeX));
  const maxRight = Math.max(...body.map((b) => b.relativeX + b.base.width));
  const minY = Math.min(...body.map((b) => b.relativeY));
  const maxBottom = Math.max(...body.map((b) => b.relativeY + b.base.height));
  const x = Math.min(loopMember.relativeX, minX - LOOP_PACKAGE_ROUTER_LANE_WIDTH);
  const y = Math.min(loopMember.relativeY, minY - LOOP_PACKAGE_HEADER_HEIGHT - 20);
  return {
    x, y,
    width: Math.max(x + LOOP_PACKAGE_MIN_WIDTH, maxRight + LOOP_PACKAGE_PADDING_X) - x,
    height: Math.max(y + LOOP_PACKAGE_MIN_HEIGHT, maxBottom + LOOP_PACKAGE_PADDING_BOTTOM) - y,
  };
}

function buildTurnBoxDraft(turn: FlowTurnDef, stepIndex: number, members: LocalMemberDraft[], rawLoopGroups: readonly LoopExecutionGroup[]): TurnBoxDraft {
  const tone = getTurnContainerTone(stepIndex);
  if (members.length === 0) return { turn, stepIndex, tone, members, loopGroups: [], width: TURN_GROUP_MIN_WIDTH, height: TURN_GROUP_MIN_HEIGHT };
  const primaryUnpinned = members.filter((m) => m.base.isPrimary && m.explicitTaskPos === null);
  if (primaryUnpinned.length > 0) {
    const minRawX = Math.min(...primaryUnpinned.map((m) => m.base.node.position.x));
    const minRawY = Math.min(...primaryUnpinned.map((m) => m.base.node.position.y));
    for (const m of primaryUnpinned) {
      m.relativeX = TURN_GROUP_PAD_X + (m.base.node.position.x - minRawX);
      m.relativeY = TURN_GROUP_PAD_TOP + (m.base.node.position.y - minRawY);
    }
  }
  let autoCursorX = TURN_GROUP_PAD_X;
  for (const m of members) {
    if (m.explicitTaskPos !== null) { m.relativeX = Math.max(TURN_GROUP_PAD_X, m.explicitTaskPos.x); m.relativeY = Math.max(TURN_GROUP_PAD_TOP, m.explicitTaskPos.y); }
    if (m.base.isPrimary || m.explicitTaskPos !== null) autoCursorX = Math.max(autoCursorX, m.relativeX + m.base.width + CARD_GAP_X);
  }
  for (const m of members) {
    if (!m.base.isPrimary && m.explicitTaskPos === null) { m.relativeX = autoCursorX; m.relativeY = TURN_GROUP_PAD_TOP; autoCursorX += m.base.width + CARD_GAP_X; }
  }
  resolveLocalCollisions(members);

  const byLogicalId = new Map<NodeId, LocalMemberDraft>(members.map((m) => [m.base.logicalNodeId, m]));
  const loopGroups: LoopExecutionGroup[] = [];
  for (const group of rawLoopGroups) {
    const loopMember = byLogicalId.get(group.loopNodeId);
    if (loopMember === undefined) continue;
    const body = group.memberNodeIds.map((id) => byLogicalId.get(id)).filter((d): d is LocalMemberDraft => d !== undefined);
    loopGroups.push({ loopNodeId: group.loopNodeId, memberNodeIds: body.map((b) => b.base.logicalNodeId), internalEdgeIds: group.internalEdgeIds, bounds: computeLocalLoopBounds(loopMember, body) });
  }

  let minLeft = TURN_GROUP_PAD_X; let minTop = TURN_GROUP_PAD_TOP; let maxRight = 0; let maxBottom = 0;
  for (const m of members) { minLeft = Math.min(minLeft, m.relativeX); minTop = Math.min(minTop, m.relativeY); maxRight = Math.max(maxRight, m.relativeX + m.base.width); maxBottom = Math.max(maxBottom, m.relativeY + m.base.height); }
  for (const lg of loopGroups) { minLeft = Math.min(minLeft, lg.bounds.x); minTop = Math.min(minTop, lg.bounds.y); maxRight = Math.max(maxRight, lg.bounds.x + lg.bounds.width); maxBottom = Math.max(maxBottom, lg.bounds.y + lg.bounds.height); }
  const shiftX = TURN_GROUP_PAD_X - minLeft; const shiftY = TURN_GROUP_PAD_TOP - minTop;
  if (shiftX !== 0 || shiftY !== 0) {
    for (const m of members) { m.relativeX += shiftX; m.relativeY += shiftY; }
    for (let i = 0; i < loopGroups.length; i += 1) {
      const lg = loopGroups[i];
      if (lg !== undefined) loopGroups[i] = { ...lg, bounds: { ...lg.bounds, x: lg.bounds.x + shiftX, y: lg.bounds.y + shiftY } };
    }
    maxRight += shiftX; maxBottom += shiftY;
  }
  return { turn, stepIndex, tone, members, loopGroups, width: Math.max(TURN_GROUP_MIN_WIDTH, maxRight + TURN_GROUP_PAD_X), height: Math.max(TURN_GROUP_MIN_HEIGHT, maxBottom + TURN_GROUP_PAD_BOTTOM) };
}

function makeSimpleInstance(node: FlowNode, pos: NodePosition, relPos: NodePosition, dims: { readonly width: number; readonly height: number }, role: ProjectedNodeRole): ProjectedNodeInstance {
  return {
    instanceId: node.id, logicalNodeId: node.id, node, turnId: null, isPrimary: true, siblingTurnIds: [],
    taskOverride: null, outputKindOverride: null, parentLoopId: role === 'unassigned' ? (node.ui_meta?.parent_loop_id ?? null) : null,
    position: pos, relativePosition: relPos, width: dims.width, height: dims.height, role,
  };
}

function layoutUnassignedStrip(
  unassignedNodes: readonly FlowNode[],
  stripY: number,
  wrapWidth: number,
  instances: ProjectedNodeInstance[],
): UnassignedStripLayout | null {
  if (unassignedNodes.length === 0) return null;
  const stripX = MARGIN_X;
  const maxRight = Math.max(360, wrapWidth - MARGIN_X);
  let itemX = stripX + STRIP_PAD_X;
  let itemY = stripY + STRIP_PAD_TOP;
  let stripBottom = itemY;
  let stripMaxRight = itemX;
  const stripInstanceIds: string[] = [];
  for (let i = 0; i < unassignedNodes.length; i += 1) {
    const orphan = unassignedNodes[i];
    if (orphan === undefined) continue;
    const dims = getCardDimensions(orphan);
    if (i > 0 && itemX + dims.width + STRIP_PAD_X > maxRight) {
      itemX = stripX + STRIP_PAD_X;
      itemY = stripBottom + CARD_GAP_Y;
    }
    instances.push(makeSimpleInstance(orphan, { x: itemX, y: itemY }, { x: itemX - stripX, y: itemY - stripY }, dims, 'unassigned'));
    stripInstanceIds.push(orphan.id);
    stripMaxRight = Math.max(stripMaxRight, itemX + dims.width);
    stripBottom = Math.max(stripBottom, itemY + dims.height);
    itemX += dims.width + CARD_GAP_X;
  }
  return {
    x: stripX, y: stripY,
    width: Math.max(TURN_GROUP_MIN_WIDTH, stripMaxRight - stripX + STRIP_PAD_X),
    height: stripBottom - stripY + STRIP_PAD_BOTTOM,
    nodeIds: unassignedNodes.map((n) => n.id), instanceIds: stripInstanceIds,
  };
}

export function projectPipelineLayout(graph: FlowGraph, options?: PipelineLayoutOptions): PipelineLayoutProjection {
  const wrapWidth = Math.max(360, options?.wrapWidth ?? DEFAULT_PIPELINE_WRAP_WIDTH);
  const sortedTurns = [...(graph.ui_meta?.turns ?? [])].sort((a, b) => a.order_index - b.order_index);
  const validTurnOrder = new Map<StepId, number>(sortedTurns.map((t, i) => [t.id, i]));

  const startNodes: FlowNode[] = []; const endNodes: FlowNode[] = []; const entryInputs: FlowNode[] = []; const unassignedNodes: FlowNode[] = [];
  const turnMembersMap = new Map<StepId, LocalMemberDraft[]>(sortedTurns.map((t) => [t.id, []]));

  for (const node of graph.nodes) {
    if ('Start' in node.kind) { startNodes.push(node); continue; }
    if ('End' in node.kind) { endNodes.push(node); continue; }
    const activeTurnIds = resolveActiveTurnIds(node, validTurnOrder);
    if ('Input' in node.kind && activeTurnIds.length === 0) { entryInputs.push(node); continue; }
    if (activeTurnIds.length === 0) { unassignedNodes.push(node); continue; }

    const declaredPrimary = node.ui_meta?.turn_id?.trim() ?? '';
    const primaryTurnId = declaredPrimary.length > 0 && activeTurnIds.includes(declaredPrimary) ? declaredPrimary : (activeTurnIds[0] ?? null);
    const dims = getCardDimensions(node);
    for (const turnId of activeTurnIds) {
      const isPrimary = turnId === primaryTurnId;
      const task = findTurnTask(node, turnId);
      turnMembersMap.get(turnId)?.push({
        base: {
          instanceId: formatProjectedInstanceId(node.id, turnId, isPrimary), logicalNodeId: node.id, node, turnId, isPrimary,
          siblingTurnIds: activeTurnIds.filter((id) => id !== turnId), taskOverride: task?.task_prompt ?? null,
          outputKindOverride: task?.output_kind ?? null,
          parentLoopId: task?.parent_loop_id ?? (isPrimary ? (node.ui_meta?.parent_loop_id ?? null) : null),
          position: { x: 0, y: 0 }, relativePosition: { x: TURN_GROUP_PAD_X, y: TURN_GROUP_PAD_TOP },
          width: dims.width, height: dims.height, role: 'turn_member',
        },
        explicitTaskPos: task?.position ?? null, relativeX: TURN_GROUP_PAD_X, relativeY: TURN_GROUP_PAD_TOP,
      });
    }
  }

  const rawLoops = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const turnDrafts = sortedTurns.map((t, i) => buildTurnBoxDraft(t, i, turnMembersMap.get(t.id) ?? [], rawLoops));
  const instances: ProjectedNodeInstance[] = [];
  const entryStack = [...startNodes, ...entryInputs];
  let entryWidth = 0; let entryY = MARGIN_Y;
  for (const node of entryStack) {
    const dims = getCardDimensions(node);
    entryWidth = Math.max(entryWidth, dims.width);
    const pos: NodePosition = { x: MARGIN_X, y: entryY };
    instances.push(makeSimpleInstance(node, pos, pos, dims, 'Start' in node.kind ? 'anchor' : 'entry_input'));
    entryY += dims.height + CARD_GAP_Y;
  }

  const row0StartX = entryStack.length > 0 ? MARGIN_X + entryWidth + TURN_GAP_X : MARGIN_X;
  const turnBoxes: TurnBoxLayout[] = [];
  let rowIndex = 0; let colIndex = 0; let currentX = row0StartX; let currentY = MARGIN_Y;
  let rowMaxBottom = entryStack.length > 0 ? entryY - CARD_GAP_Y : MARGIN_Y;
  let lastRight = row0StartX; let lastY = MARGIN_Y;

  for (const draft of turnDrafts) {
    if (colIndex > 0 && currentX + draft.width > wrapWidth - MARGIN_X) {
      rowIndex += 1; colIndex = 0; currentX = MARGIN_X; currentY = rowMaxBottom + ROW_GAP_Y; rowMaxBottom = currentY;
    }
    const boxX = currentX; const boxY = currentY;
    turnBoxes.push({
      turn: draft.turn, stepIndex: draft.stepIndex, tone: draft.tone, x: boxX, y: boxY, width: draft.width, height: draft.height,
      rowIndex, colIndex, instanceIds: draft.members.map((m) => m.base.instanceId), memberLogicalNodeIds: draft.members.map((m) => m.base.logicalNodeId),
      loopGroups: draft.loopGroups.map((lg) => ({ ...lg, bounds: { ...lg.bounds, x: boxX + lg.bounds.x, y: boxY + lg.bounds.y } })),
    });
    for (const m of draft.members) {
      instances.push({ ...m.base, position: { x: boxX + m.relativeX, y: boxY + m.relativeY }, relativePosition: { x: m.relativeX, y: m.relativeY } });
    }
    lastRight = boxX + draft.width; lastY = boxY;
    rowMaxBottom = Math.max(rowMaxBottom, boxY + draft.height);
    currentX = lastRight + TURN_GAP_X; colIndex += 1;
  }

  let pipelineBottom = rowMaxBottom;
  for (const endNode of endNodes) {
    const dims = getCardDimensions(endNode);
    const fits = turnBoxes.length === 0 || lastRight + TURN_GAP_X + dims.width <= wrapWidth - MARGIN_X;
    const endX = fits ? (turnBoxes.length > 0 ? lastRight + TURN_GAP_X : row0StartX) : MARGIN_X;
    const endY = fits ? lastY : pipelineBottom + ROW_GAP_Y;
    const pos: NodePosition = { x: endX, y: endY };
    instances.push(makeSimpleInstance(endNode, pos, pos, dims, 'anchor'));
    lastRight = endX + dims.width; lastY = endY;
    pipelineBottom = Math.max(pipelineBottom, endY + dims.height);
  }

  const stripY = instances.length > 0 || turnBoxes.length > 0 ? pipelineBottom + ROW_GAP_Y : MARGIN_Y;
  const unassignedStripBox = layoutUnassignedStrip(unassignedNodes, stripY, wrapWidth, instances);

  const instancesById = new Map<string, ProjectedNodeInstance>();
  const instancesByLogicalNodeId = new Map<NodeId, ProjectedNodeInstance[]>();
  const boxesToMeasure = [
    ...instances.map((inst) => ({ right: inst.position.x + inst.width, bottom: inst.position.y + inst.height })),
    ...turnBoxes.map((b) => ({ right: b.x + b.width, bottom: b.y + b.height })),
    ...(unassignedStripBox !== null ? [{ right: unassignedStripBox.x + unassignedStripBox.width, bottom: unassignedStripBox.y + unassignedStripBox.height }] : []),
  ];
  for (const inst of instances) {
    instancesById.set(inst.instanceId, inst);
    const list = instancesByLogicalNodeId.get(inst.logicalNodeId);
    if (list === undefined) instancesByLogicalNodeId.set(inst.logicalNodeId, [inst]);
    else list.push(inst);
  }
  const totalRight = boxesToMeasure.reduce((acc, b) => Math.max(acc, b.right), 0);
  const totalBottom = boxesToMeasure.reduce((acc, b) => Math.max(acc, b.bottom), 0);

  return {
    wrapWidth, totalWidth: totalRight + MARGIN_X, totalHeight: totalBottom + MARGIN_Y,
    instances, instancesById, instancesByLogicalNodeId, turnBoxes,
    unassignedNodeIds: unassignedNodes.map((n) => n.id), unassignedStripBox,
  };
}
