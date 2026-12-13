import { createDefaultPortsForKind } from '@prometheon/contracts';
import type {
  EdgeInteraction,
  FlowAgentBindingDef,
  FlowConfigFile,
  FlowConfigFileDocument,
  FlowConnectionDef,
  FlowEdge,
  FlowEndpointNodeDef,
  FlowGraph,
  FlowGraphUiMeta,
  FlowInputBindingDef,
  FlowInputMediaKind,
  FlowLoopBindingDef,
  FlowNode,
  FlowNodeUiMeta,
  FlowRoundDef,
  FlowTurnDef,
  FlowValue,
  LoopPolicy,
  NodeId,
  NodeKind,
  OutputKind,
  ValidationError,
  Value,
} from '@prometheon/contracts';
import { validateFlowGraph } from './validation';
import {
  detectLoopExecutionGroups,
  ESTIMATED_NODE_CARD_WIDTH,
  LOOP_PACKAGE_MIN_HEIGHT,
  LOOP_PACKAGE_MIN_WIDTH,
  LOOP_PACKAGE_PADDING_BOTTOM,
  LOOP_PACKAGE_PADDING_X,
} from './loopGroups';
import type { LoopExecutionGroup } from './loopGroups';

export type TurnContainerTone =
  | 'slate'
  | 'violet'
  | 'emerald'
  | 'amber'
  | 'sky';

export interface NodeCardDimensions {
  readonly width: number;
  readonly height: number;
}

export interface TurnContainerLayout {
  readonly turn: FlowTurnDef;
  readonly tone: TurnContainerTone;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly memberNodeIds: readonly NodeId[];
  readonly consultAgentNames: readonly string[];
}

export interface FlowEngineBackendInterface {
  readonly className: string;
  ensureStartAndEndNodes(graph: FlowGraph): FlowGraph;
  extractConfigFile(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFile;
  buildConfigFileDocument(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFileDocument;
  compileConfigToGraph(config: FlowConfigFile): FlowGraph;
  validateConfigFile(config: FlowConfigFile): readonly ValidationError[];
  computeTurnGroupContainers(graph: FlowGraph): readonly TurnContainerLayout[];
  hasNodeCardOverlap(graph: FlowGraph): boolean;
  autoLayoutFlowGraph(graph: FlowGraph): FlowGraph;
  duplicateFlowGraph(
    source: FlowGraph,
    options?: {
      readonly asTemplate?: boolean | undefined;
      readonly customName?: string | undefined;
    },
  ): FlowGraph;
}

const TURN_CONTAINER_TONES: readonly TurnContainerTone[] = [
  'slate',
  'violet',
  'emerald',
  'amber',
  'sky',
];

const CONTAINER_PADDING_X = 44;
const CONTAINER_HEADER_HEIGHT = 72;
const CONTAINER_PADDING_BOTTOM = 40;
const CONTAINER_FOOTER_CONSULT_HEIGHT = 40;
const EMPTY_TURN_WIDTH = 280;
const EMPTY_TURN_HEIGHT = 200;
const EMPTY_TURN_GAP_X = 100;
const EMPTY_TURN_DEFAULT_X = 240;
const EMPTY_TURN_DEFAULT_Y = 180;
const EMPTY_TURN_MIN_CLEARANCE_X = 36;
const LOOP_CONTAINER_MARGIN_X = 8;
const LOOP_CONTAINER_MARGIN_TOP = 8;
const LOOP_CONTAINER_MARGIN_BOTTOM = 12;
const ENDPOINT_WIDTH = 128;
const ENDPOINT_HEIGHT = 48;
const INPUT_CARD_WIDTH = 280;
const INPUT_CARD_HEIGHT = 176;
const LOOP_CARD_WIDTH = 288;
const LOOP_CARD_HEIGHT = 210;
const GATE_CARD_WIDTH = 224;
const GATE_CARD_HEIGHT = 112;
const AGENT_CARD_WIDTH = 288;
const AGENT_CARD_HEIGHT = 224;
const CARD_OVERLAP_TOLERANCE_PX = 16;
const LAYOUT_GRID_PX = 20;
const LAYOUT_MID_Y = 280;
const LAYOUT_MIN_TOP_Y = 140;
const LAYOUT_LOOP_MIN_TOP_Y = 100;
const LAYOUT_COL_GAP_X = 72;
const LAYOUT_TURN_GAP_X = 140;
const LAYOUT_CORRIDOR_GAP_X = 100;
const LAYOUT_LOOP_INNER_OFFSET_X = 60;
const LAYOUT_LOOP_INNER_GAP_X = 80;
const LAYOUT_LOOP_HEADER_CLEARANCE = 120;
const LAYOUT_VERTICAL_GAP_Y = 64;
const LAYOUT_INPUT_GAP_Y = 48;

let duplicateCounter = 0;

function nextDuplicateFlowId(isTemplate: boolean): string {
  duplicateCounter += 1;
  const prefix = isTemplate ? 'tpl' : 'flow';
  return `${prefix}-${Date.now().toString(36)}-${String(duplicateCounter)}`;
}

function cloneJsonValue(value: Value): Value {
  if (
    value === null ||
    typeof value === 'boolean' ||
    typeof value === 'number' ||
    typeof value === 'string'
  ) {
    return value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => cloneJsonValue(item));
  }
  const cloned: Record<string, Value> = {};
  for (const [key, entry] of Object.entries(value)) {
    if (entry !== undefined) {
      cloned[key] = cloneJsonValue(entry);
    }
  }
  return cloned;
}

function cloneFlowValue(value: FlowValue): FlowValue {
  if (value === 'Skip') {
    return 'Skip';
  }
  if ('Text' in value) {
    return { Text: value.Text };
  }
  if ('Json' in value) {
    return { Json: cloneJsonValue(value.Json) };
  }
  if ('Asset' in value) {
    return { Asset: { ...value.Asset } };
  }
  if ('Workspace' in value) {
    return {
      Workspace: {
        ...value.Workspace,
        diff_asset:
          value.Workspace.diff_asset !== undefined &&
          value.Workspace.diff_asset !== null
            ? { ...value.Workspace.diff_asset }
            : null,
      },
    };
  }
  return value satisfies never;
}

function cloneLoopPolicy(policy: LoopPolicy): LoopPolicy {
  return {
    max_iterations: policy.max_iterations,
    max_duration_ms: policy.max_duration_ms ?? null,
    max_loop_tokens: policy.max_loop_tokens ?? null,
    max_run_tokens: policy.max_run_tokens ?? null,
    break_on_quota_warning: policy.break_on_quota_warning,
    until_data: policy.until_data.map((predicate) => {
      if ('Equals' in predicate) {
        return {
          Equals: {
            port: predicate.Equals.port,
            expected: cloneJsonValue(predicate.Equals.expected),
          },
        };
      }
      if ('JsonPointerTruthy' in predicate) {
        return {
          JsonPointerTruthy: {
            port: predicate.JsonPointerTruthy.port,
            pointer: predicate.JsonPointerTruthy.pointer,
          },
        };
      }
      if ('NumberAtLeast' in predicate) {
        return {
          NumberAtLeast: {
            port: predicate.NumberAtLeast.port,
            pointer: predicate.NumberAtLeast.pointer,
            min: predicate.NumberAtLeast.min,
          },
        };
      }
      return predicate satisfies never;
    }),
  };
}

function inferInputMediaKind(
  node: FlowNode,
  value: FlowValue,
): FlowInputMediaKind {
  if (
    node.ui_meta?.input_media_kind !== undefined &&
    node.ui_meta.input_media_kind !== null
  ) {
    return node.ui_meta.input_media_kind;
  }
  if (value === 'Skip') {
    return 'Text';
  }
  if ('Workspace' in value) {
    return 'Workspace';
  }
  if ('Asset' in value) {
    return value.Asset.kind === 'Video' ? 'Video' : 'Image';
  }
  if ('Text' in value || 'Json' in value) {
    return 'Text';
  }
  return value satisfies never;
}

function generateUniqueEndpointId(
  preferredId: NodeId,
  existingNodes: readonly FlowNode[],
): NodeId {
  const existingIds = new Set<NodeId>(existingNodes.map((node) => node.id));
  if (!existingIds.has(preferredId)) {
    return preferredId;
  }
  let suffix = 2;
  while (existingIds.has(`${preferredId}-${String(suffix)}`)) {
    suffix += 1;
  }
  return `${preferredId}-${String(suffix)}`;
}

function makeEmptyNodeUiMeta(): FlowNodeUiMeta {
  return {
    turn_id: null,
    round_id: null,
    parent_loop_id: null,
    gate_role: null,
    consult_agent_names: null,
    agent_id: null,
    agent_name: null,
    agent_role: null,
    agent_output_kind: null,
    input_media_kind: null,
    loop_member_ids: null,
  };
}

function createEndpointNode(
  id: NodeId,
  label: string,
  x: number,
  y: number,
  kind: NodeKind,
): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return {
    id,
    label,
    position: { x, y },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: makeEmptyNodeUiMeta(),
  };
}

export function deriveEndTerminationTurnId(graph: FlowGraph): string | null {
  const turns = graph.ui_meta?.turns ?? [];
  if (turns.length === 0) {
    return null;
  }
  const sortedTurns = [...turns].sort(
    (a, b) => a.order_index - b.order_index,
  );
  return sortedTurns[sortedTurns.length - 1]?.id ?? null;
}

export function getNodeCardDimensions(node: FlowNode): NodeCardDimensions {
  if ('Start' in node.kind || 'End' in node.kind) {
    return { width: ENDPOINT_WIDTH, height: ENDPOINT_HEIGHT };
  }
  if ('Input' in node.kind) {
    return { width: INPUT_CARD_WIDTH, height: INPUT_CARD_HEIGHT };
  }
  if ('LoopController' in node.kind) {
    return { width: LOOP_CARD_WIDTH, height: LOOP_CARD_HEIGHT };
  }
  if ('Harness' in node.kind) {
    if (
      node.ui_meta?.gate_role !== undefined &&
      node.ui_meta.gate_role !== null
    ) {
      return { width: GATE_CARD_WIDTH, height: GATE_CARD_HEIGHT };
    }
    return { width: AGENT_CARD_WIDTH, height: AGENT_CARD_HEIGHT };
  }
  return node.kind satisfies never;
}

function snapLayoutGrid(value: number): number {
  return Math.round(value / LAYOUT_GRID_PX) * LAYOUT_GRID_PX;
}

function ceilLayoutGrid(value: number): number {
  return Math.ceil(value / LAYOUT_GRID_PX) * LAYOUT_GRID_PX;
}

export function hasNodeCardOverlap(graph: FlowGraph): boolean {
  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const nonEmptyLoopIds = new Set<NodeId>();
  for (const group of loopGroups) {
    if (group.memberNodeIds.length > 0) {
      nonEmptyLoopIds.add(group.loopNodeId);
    }
  }

  const checkNodes = graph.nodes.filter(
    (node) => !nonEmptyLoopIds.has(node.id),
  );

  for (let i = 0; i < checkNodes.length; i += 1) {
    const a = checkNodes[i];
    if (a === undefined) {
      continue;
    }
    const dimsA = getNodeCardDimensions(a);
    const ax1 = a.position.x;
    const ay1 = a.position.y;
    const ax2 = ax1 + dimsA.width;
    const ay2 = ay1 + dimsA.height;

    for (let j = i + 1; j < checkNodes.length; j += 1) {
      const b = checkNodes[j];
      if (b === undefined) {
        continue;
      }
      const dimsB = getNodeCardDimensions(b);
      const bx1 = b.position.x;
      const by1 = b.position.y;
      const bx2 = bx1 + dimsB.width;
      const by2 = by1 + dimsB.height;

      const overlapX = Math.min(ax2, bx2) - Math.max(ax1, bx1);
      const overlapY = Math.min(ay2, by2) - Math.max(ay1, by1);
      if (
        overlapX > CARD_OVERLAP_TOLERANCE_PX &&
        overlapY > CARD_OVERLAP_TOLERANCE_PX
      ) {
        return true;
      }
    }
  }

  return false;
}

function computeTopologicalSubColumns(
  nodeIds: readonly NodeId[],
  forwardEdges: readonly FlowEdge[],
): NodeId[][] {
  if (nodeIds.length === 0) {
    return [];
  }

  const subset = new Set<NodeId>(nodeIds);
  const inDegree = new Map<NodeId, number>();
  const adj = new Map<NodeId, NodeId[]>();
  const level = new Map<NodeId, number>();

  for (const id of nodeIds) {
    inDegree.set(id, 0);
    adj.set(id, []);
    level.set(id, 0);
  }

  for (const edge of forwardEdges) {
    if (!subset.has(edge.source_node) || !subset.has(edge.target_node)) {
      continue;
    }
    if (edge.source_node === edge.target_node) {
      continue;
    }
    const neighbors = adj.get(edge.source_node);
    if (neighbors !== undefined) {
      neighbors.push(edge.target_node);
      inDegree.set(edge.target_node, (inDegree.get(edge.target_node) ?? 0) + 1);
    }
  }

  const queue: NodeId[] = [];
  for (const id of nodeIds) {
    if ((inDegree.get(id) ?? 0) === 0) {
      queue.push(id);
    }
  }

  const visited = new Set<NodeId>();
  let head = 0;
  while (head < queue.length) {
    const current = queue[head];
    head += 1;
    if (current === undefined) {
      continue;
    }
    visited.add(current);
    const currentLevel = level.get(current) ?? 0;
    const neighbors = adj.get(current) ?? [];
    for (const next of neighbors) {
      const nextLevel = level.get(next) ?? 0;
      if (currentLevel + 1 > nextLevel) {
        level.set(next, currentLevel + 1);
      }
      const nextDeg = (inDegree.get(next) ?? 0) - 1;
      inDegree.set(next, nextDeg);
      if (nextDeg === 0) {
        queue.push(next);
      }
    }
  }

  let maxLevel = 0;
  for (const id of nodeIds) {
    const lv = level.get(id) ?? 0;
    if (lv > maxLevel) {
      maxLevel = lv;
    }
  }

  for (const id of nodeIds) {
    if (!visited.has(id)) {
      maxLevel += 1;
      level.set(id, maxLevel);
    }
  }

  const columns: NodeId[][] = Array.from(
    { length: maxLevel + 1 },
    () => [],
  );
  for (const id of nodeIds) {
    const colIdx = level.get(id) ?? 0;
    const col = columns[colIdx];
    if (col !== undefined) {
      col.push(id);
    }
  }

  return columns.filter((col) => col.length > 0);
}

interface LoopBlockLayout {
  readonly memberOffsets: ReadonlyMap<NodeId, { readonly dx: number; readonly dy: number }>;
  readonly loopHeaderOffsetY: number;
  readonly width: number;
  readonly height: number;
  readonly topOffsetFromMinMemberY: number;
}

function buildLoopBlockLayout(
  group: LoopExecutionGroup,
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
  forwardEdges: readonly FlowEdge[],
): LoopBlockLayout {
  const memberCols = computeTopologicalSubColumns(
    group.memberNodeIds,
    forwardEdges,
  );
  if (memberCols.length === 0) {
    return {
      memberOffsets: new Map(),
      loopHeaderOffsetY: 0,
      width: LOOP_PACKAGE_MIN_WIDTH,
      height: LOOP_PACKAGE_MIN_HEIGHT,
      topOffsetFromMinMemberY: 0,
    };
  }

  interface ColumnMetric {
    readonly col: readonly NodeId[];
    readonly maxCardWidth: number;
    readonly totalHeight: number;
  }

  const colMetrics: ColumnMetric[] = [];
  let maxTotalHeight = 0;

  for (const col of memberCols) {
    let maxCardWidth = 0;
    const heights: number[] = [];
    for (const id of col) {
      const node = nodeMap.get(id);
      if (node === undefined) {
        continue;
      }
      const dims = getNodeCardDimensions(node);
      heights.push(dims.height);
      if (dims.width > maxCardWidth) {
        maxCardWidth = dims.width;
      }
    }
    const totalHeight =
      heights.reduce((sum, h) => sum + h, 0) +
      LAYOUT_VERTICAL_GAP_Y * Math.max(0, heights.length - 1);
    if (totalHeight > maxTotalHeight) {
      maxTotalHeight = totalHeight;
    }
    colMetrics.push({ col, maxCardWidth, totalHeight });
  }

  const memberAbsPositions = new Map<NodeId, { readonly x: number; readonly y: number }>();
  const blockMidY = LAYOUT_MIN_TOP_Y + maxTotalHeight / 2;

  let innerX = LAYOUT_LOOP_INNER_OFFSET_X;
  let minMemberY = Number.POSITIVE_INFINITY;
  let maxMemberX = Number.NEGATIVE_INFINITY;
  let maxMemberBottom = Number.NEGATIVE_INFINITY;

  for (const metric of colMetrics) {
    let currentY = Math.max(
      LAYOUT_MIN_TOP_Y,
      snapLayoutGrid(blockMidY - metric.totalHeight / 2),
    );

    for (const id of metric.col) {
      const node = nodeMap.get(id);
      if (node === undefined) {
        continue;
      }
      const dims = getNodeCardDimensions(node);
      memberAbsPositions.set(id, { x: innerX, y: currentY });
      if (currentY < minMemberY) {
        minMemberY = currentY;
      }
      if (innerX > maxMemberX) {
        maxMemberX = innerX;
      }
      if (currentY + dims.height > maxMemberBottom) {
        maxMemberBottom = currentY + dims.height;
      }
      currentY = ceilLayoutGrid(
        currentY + dims.height + LAYOUT_VERTICAL_GAP_Y,
      );
    }

    innerX = ceilLayoutGrid(
      innerX + metric.maxCardWidth + LAYOUT_LOOP_INNER_GAP_X,
    );
  }

  if (minMemberY === Number.POSITIVE_INFINITY) {
    return {
      memberOffsets: new Map(),
      loopHeaderOffsetY: 0,
      width: LOOP_PACKAGE_MIN_WIDTH,
      height: LOOP_PACKAGE_MIN_HEIGHT,
      topOffsetFromMinMemberY: 0,
    };
  }

  const groupTop = minMemberY - LAYOUT_LOOP_HEADER_CLEARANCE;
  const groupLeft = 0;
  const groupRight = Math.max(
    groupLeft + LOOP_PACKAGE_MIN_WIDTH,
    maxMemberX + ESTIMATED_NODE_CARD_WIDTH + LOOP_PACKAGE_PADDING_X,
  );
  const groupBottom = Math.max(
    groupTop + LOOP_PACKAGE_MIN_HEIGHT,
    maxMemberBottom + LOOP_PACKAGE_PADDING_BOTTOM,
  );

  const memberOffsets = new Map<NodeId, { readonly dx: number; readonly dy: number }>();
  for (const [id, pos] of memberAbsPositions.entries()) {
    memberOffsets.set(id, {
      dx: pos.x - groupLeft,
      dy: pos.y - groupTop,
    });
  }

  return {
    memberOffsets,
    loopHeaderOffsetY: 0,
    width: groupRight - groupLeft,
    height: groupBottom - groupTop,
    topOffsetFromMinMemberY: minMemberY - groupTop,
  };
}

function placeVerticalStackCentered(
  items: readonly { readonly id: NodeId; readonly height: number }[],
  x: number,
  gapY: number,
  minTopY: number,
  centerY: number,
  positions: Map<NodeId, { readonly x: number; readonly y: number }>,
): void {
  if (items.length === 0) {
    return;
  }
  const totalHeight =
    items.reduce((sum, item) => sum + item.height, 0) +
    gapY * Math.max(0, items.length - 1);
  let y = Math.max(minTopY, snapLayoutGrid(centerY - totalHeight / 2));
  for (const item of items) {
    positions.set(item.id, { x: snapLayoutGrid(x), y });
    y = ceilLayoutGrid(y + item.height + gapY);
  }
}

function placeVerticalStack(
  items: readonly { readonly id: NodeId; readonly height: number }[],
  x: number,
  gapY: number,
  minTopY: number,
  positions: Map<NodeId, { readonly x: number; readonly y: number }>,
): void {
  placeVerticalStackCentered(items, x, gapY, minTopY, LAYOUT_MID_Y, positions);
}

function layoutColumnsHorizontally(
  colNodeIdsList: readonly (readonly NodeId[])[],
  startX: number,
  colGapX: number,
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
  loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>,
  forwardEdges: readonly FlowEdge[],
  positions: Map<NodeId, { readonly x: number; readonly y: number }>,
): number {
  let colX = snapLayoutGrid(startX);
  let maxRight = colX;

  for (const colIds of colNodeIdsList) {
    interface ColumnItem {
      readonly kind: 'node' | 'loop';
      readonly id: NodeId;
      readonly width: number;
      readonly height: number;
      readonly loopBlock?: LoopBlockLayout | undefined;
    }

    const colItems: ColumnItem[] = [];
    let maxColWidth = 0;

    for (const id of colIds) {
      const node = nodeMap.get(id);
      if (node === undefined) {
        continue;
      }
      const loopGroup = 'LoopController' in node.kind
        ? loopGroupByControllerId.get(id)
        : undefined;
      if (loopGroup !== undefined && loopGroup.memberNodeIds.length > 0) {
        const loopBlock = buildLoopBlockLayout(
          loopGroup,
          nodeMap,
          forwardEdges,
        );
        colItems.push({
          kind: 'loop',
          id,
          width: loopBlock.width,
          height: loopBlock.height,
          loopBlock,
        });
        if (loopBlock.width > maxColWidth) {
          maxColWidth = loopBlock.width;
        }
      } else {
        const dims = getNodeCardDimensions(node);
        colItems.push({
          kind: 'node',
          id,
          width: dims.width,
          height: dims.height,
        });
        if (dims.width > maxColWidth) {
          maxColWidth = dims.width;
        }
      }
    }

    if (colItems.length === 0) {
      continue;
    }

    const totalHeight =
      colItems.reduce((sum, item) => sum + item.height, 0) +
      LAYOUT_VERTICAL_GAP_Y * Math.max(0, colItems.length - 1);

    const containsLoop = colItems.some((item) => item.kind === 'loop');
    const minTopY = containsLoop ? LAYOUT_LOOP_MIN_TOP_Y : LAYOUT_MIN_TOP_Y;

    let currentY = Math.max(
      minTopY,
      snapLayoutGrid(LAYOUT_MID_Y - totalHeight / 2),
    );

    for (const item of colItems) {
      if (item.kind === 'loop' && item.loopBlock !== undefined) {
        const loopBlock = item.loopBlock;
        const loopLeft = colX;
        const loopTop = currentY;
        positions.set(item.id, {
          x: snapLayoutGrid(loopLeft),
          y: snapLayoutGrid(loopTop + loopBlock.loopHeaderOffsetY),
        });
        for (const [memberId, offset] of loopBlock.memberOffsets.entries()) {
          positions.set(memberId, {
            x: snapLayoutGrid(loopLeft + offset.dx),
            y: snapLayoutGrid(loopTop + offset.dy),
          });
        }
        const itemRight = loopLeft + loopBlock.width;
        if (itemRight > maxRight) {
          maxRight = itemRight;
        }
      } else {
        positions.set(item.id, { x: colX, y: currentY });
        const itemRight = colX + item.width;
        if (itemRight > maxRight) {
          maxRight = itemRight;
        }
      }
      currentY = ceilLayoutGrid(
        currentY + item.height + LAYOUT_VERTICAL_GAP_Y,
      );
    }

    colX = snapLayoutGrid(colX + maxColWidth + colGapX);
  }

  return maxRight;
}

export function autoLayoutFlowGraph(graph: FlowGraph): FlowGraph {
  if (graph.nodes.length === 0) {
    return graph;
  }

  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const loopGroupByControllerId = new Map<NodeId, LoopExecutionGroup>();
  const packagedMemberToLoopId = new Map<NodeId, NodeId>();

  for (const group of loopGroups) {
    loopGroupByControllerId.set(group.loopNodeId, group);
    if (group.memberNodeIds.length > 0) {
      for (const memberId of group.memberNodeIds) {
        packagedMemberToLoopId.set(memberId, group.loopNodeId);
      }
    }
  }

  const nodeMap = new Map<NodeId, FlowNode>();
  for (const node of graph.nodes) {
    if (!nodeMap.has(node.id)) {
      nodeMap.set(node.id, node);
    }
  }

  const forwardEdges = graph.edges.filter((edge) => edge.kind === 'Forward');
  const reverseForwardAdj = new Map<NodeId, NodeId[]>();
  for (const edge of forwardEdges) {
    const preds = reverseForwardAdj.get(edge.target_node);
    if (preds === undefined) {
      reverseForwardAdj.set(edge.target_node, [edge.source_node]);
    } else {
      preds.push(edge.source_node);
    }
  }

  const startNodes: FlowNode[] = [];
  const preTurnInputNodes: FlowNode[] = [];
  const endNodes: FlowNode[] = [];
  const middleNodes: FlowNode[] = [];

  for (const node of graph.nodes) {
    if ('Start' in node.kind) {
      startNodes.push(node);
    } else if ('End' in node.kind) {
      endNodes.push(node);
    } else if (packagedMemberToLoopId.has(node.id)) {
      // Packaged loop members are placed relative to their LoopController.
      continue;
    } else if (
      'Input' in node.kind &&
      (node.ui_meta?.turn_id === undefined ||
        node.ui_meta.turn_id === null ||
        node.ui_meta.turn_id.trim().length === 0)
    ) {
      preTurnInputNodes.push(node);
    } else {
      middleNodes.push(node);
    }
  }

  const sortedTurns = [...(graph.ui_meta?.turns ?? [])].sort(
    (a, b) => a.order_index - b.order_index,
  );
  const turnOrderById = new Map<string, number>();
  for (let i = 0; i < sortedTurns.length; i += 1) {
    const turn = sortedTurns[i];
    if (turn !== undefined) {
      turnOrderById.set(turn.id, i);
    }
  }

  const turnNodeIds = new Map<string, NodeId[]>();
  for (const turn of sortedTurns) {
    turnNodeIds.set(turn.id, []);
  }
  const unassignedMiddleNodes: FlowNode[] = [];

  for (const node of middleNodes) {
    const turnId = node.ui_meta?.turn_id ?? null;
    if (turnId !== null && turnOrderById.has(turnId)) {
      const bucket = turnNodeIds.get(turnId);
      if (bucket !== undefined) {
        bucket.push(node.id);
      }
    } else {
      unassignedMiddleNodes.push(node);
    }
  }

  // Assign each unassigned middle node to the corridor after its latest upstream turn.
  const preTurnMiddleIds: NodeId[] = [];
  const corridorAfterTurn = new Map<number, NodeId[]>();
  const resolvedAnchorTurn = new Map<NodeId, number | null>();

  const getEffectiveTurnIndex = (
    nodeId: NodeId,
    visiting: Set<NodeId>,
  ): number | null => {
    const cached = resolvedAnchorTurn.get(nodeId);
    if (cached !== undefined) {
      return cached;
    }
    if (visiting.has(nodeId)) {
      return null;
    }
    visiting.add(nodeId);

    const node = nodeMap.get(nodeId);
    const directTurnId = node?.ui_meta?.turn_id ?? null;
    if (directTurnId !== null) {
      const idx = turnOrderById.get(directTurnId);
      if (idx !== undefined) {
        resolvedAnchorTurn.set(nodeId, idx);
        return idx;
      }
    }

    const parentLoopId = packagedMemberToLoopId.get(nodeId);
    if (parentLoopId !== undefined) {
      const loopNode = nodeMap.get(parentLoopId);
      const loopTurnId = loopNode?.ui_meta?.turn_id ?? null;
      if (loopTurnId !== null) {
        const idx = turnOrderById.get(loopTurnId);
        if (idx !== undefined) {
          resolvedAnchorTurn.set(nodeId, idx);
          return idx;
        }
      }
    }

    let maxPredTurn: number | null = null;
    const preds = reverseForwardAdj.get(nodeId) ?? [];
    for (const predId of preds) {
      const predTurn = getEffectiveTurnIndex(predId, visiting);
      if (predTurn !== null && (maxPredTurn === null || predTurn > maxPredTurn)) {
        maxPredTurn = predTurn;
      }
    }
    resolvedAnchorTurn.set(nodeId, maxPredTurn);
    return maxPredTurn;
  };

  for (const node of unassignedMiddleNodes) {
    const anchor = getEffectiveTurnIndex(node.id, new Set<NodeId>());
    if (anchor === null) {
      preTurnMiddleIds.push(node.id);
    } else {
      const existing = corridorAfterTurn.get(anchor);
      if (existing === undefined) {
        corridorAfterTurn.set(anchor, [node.id]);
      } else {
        existing.push(node.id);
      }
    }
  }

  const positions = new Map<NodeId, { readonly x: number; readonly y: number }>();

  // 1. Pre-turn Input nodes (turn_id === null) at x = 40
  if (preTurnInputNodes.length > 0) {
    placeVerticalStack(
      preTurnInputNodes.map((n) => ({
        id: n.id,
        height: getNodeCardDimensions(n).height,
      })),
      40,
      LAYOUT_INPUT_GAP_Y,
      LAYOUT_MIN_TOP_Y,
      positions,
    );
  }

  let cursorX: number;
  if (preTurnInputNodes.length > 0) {
    cursorX = startNodes.length > 0 ? 620 : 400;
  } else if (startNodes.length > 0) {
    cursorX = 260;
  } else {
    cursorX = 80;
  }

  // 2a. Any unassigned middle nodes with no upstream turn (e.g. turnless flows)
  if (preTurnMiddleIds.length > 0) {
    const cols = computeTopologicalSubColumns(preTurnMiddleIds, forwardEdges);
    const maxRight = layoutColumnsHorizontally(
      cols,
      cursorX,
      LAYOUT_COL_GAP_X,
      nodeMap,
      loopGroupByControllerId,
      forwardEdges,
      positions,
    );
    cursorX = snapLayoutGrid(maxRight + LAYOUT_CORRIDOR_GAP_X);
  }

  // 2b. Ordered turns + post-turn corridors
  for (let i = 0; i < sortedTurns.length; i += 1) {
    const turn = sortedTurns[i];
    if (turn === undefined) {
      continue;
    }
    const members = turnNodeIds.get(turn.id) ?? [];
    if (members.length > 0) {
      const subCols = computeTopologicalSubColumns(members, forwardEdges);
      const maxContentRight = layoutColumnsHorizontally(
        subCols,
        cursorX,
        LAYOUT_COL_GAP_X,
        nodeMap,
        loopGroupByControllerId,
        forwardEdges,
        positions,
      );
      const hasPackagedLoop = members.some((memberId) => {
        const group = loopGroupByControllerId.get(memberId);
        return group !== undefined && group.memberNodeIds.length > 0;
      });
      const loopRightExtra = hasPackagedLoop ? LOOP_CONTAINER_MARGIN_X : 0;
      const turnRightBorder =
        maxContentRight + loopRightExtra + CONTAINER_PADDING_X;

      const corridorIds = corridorAfterTurn.get(i) ?? [];
      if (corridorIds.length > 0) {
        const corridorCols = computeTopologicalSubColumns(
          corridorIds,
          forwardEdges,
        );
        const corridorStart = snapLayoutGrid(
          turnRightBorder + LAYOUT_CORRIDOR_GAP_X,
        );
        const corridorRight = layoutColumnsHorizontally(
          corridorCols,
          corridorStart,
          LAYOUT_CORRIDOR_GAP_X,
          nodeMap,
          loopGroupByControllerId,
          forwardEdges,
          positions,
        );
        cursorX = snapLayoutGrid(corridorRight + LAYOUT_TURN_GAP_X);
      } else {
        cursorX = snapLayoutGrid(turnRightBorder + LAYOUT_TURN_GAP_X);
      }
    } else {
      const isInitialEmptyTurn =
        i === 0 &&
        preTurnInputNodes.length === 0 &&
        preTurnMiddleIds.length === 0;
      const emptyLeft = isInitialEmptyTurn
        ? EMPTY_TURN_DEFAULT_X
        : cursorX - CONTAINER_PADDING_X;
      const emptyRight = emptyLeft + EMPTY_TURN_WIDTH;

      const corridorIds = corridorAfterTurn.get(i) ?? [];
      if (corridorIds.length > 0) {
        const corridorCols = computeTopologicalSubColumns(
          corridorIds,
          forwardEdges,
        );
        const corridorStart = snapLayoutGrid(
          emptyRight + LAYOUT_CORRIDOR_GAP_X,
        );
        const corridorRight = layoutColumnsHorizontally(
          corridorCols,
          corridorStart,
          LAYOUT_CORRIDOR_GAP_X,
          nodeMap,
          loopGroupByControllerId,
          forwardEdges,
          positions,
        );
        cursorX = snapLayoutGrid(corridorRight + LAYOUT_TURN_GAP_X);
      } else {
        cursorX = snapLayoutGrid(emptyRight + LAYOUT_TURN_GAP_X);
      }
    }
  }

  const intermediateGraph: FlowGraph = {
    ...graph,
    nodes: graph.nodes.map((node) => {
      const pos = positions.get(node.id);
      return pos !== undefined ? { ...node, position: pos } : node;
    }),
  };
  const turnContainers = computeTurnGroupContainersInternal(intermediateGraph);

  // 3. Start nodes anchored snugly to Initial Turn (or first middle column)
  if (startNodes.length > 0) {
    let startX = 40;
    let startCenterY = LAYOUT_MID_Y;

    const firstTurn = turnContainers[0];
    if (firstTurn !== undefined) {
      startX = snapLayoutGrid(firstTurn.x - 180);
      startCenterY = firstTurn.y + firstTurn.height / 2;
    } else if (preTurnMiddleIds.length > 0) {
      let minMiddleX = Number.POSITIVE_INFINITY;
      let minMiddleY = Number.POSITIVE_INFINITY;
      let maxMiddleBottom = Number.NEGATIVE_INFINITY;
      for (const id of preTurnMiddleIds) {
        const node = nodeMap.get(id);
        const pos = positions.get(id);
        if (node === undefined || pos === undefined) {
          continue;
        }
        const dims = getNodeCardDimensions(node);
        if (pos.x < minMiddleX) {
          minMiddleX = pos.x;
        }
        if (pos.y < minMiddleY) {
          minMiddleY = pos.y;
        }
        if (pos.y + dims.height > maxMiddleBottom) {
          maxMiddleBottom = pos.y + dims.height;
        }
      }
      if (minMiddleX !== Number.POSITIVE_INFINITY) {
        startX = snapLayoutGrid(minMiddleX - 180);
        startCenterY = (minMiddleY + maxMiddleBottom) / 2;
      }
    }

    const minStartX =
      preTurnInputNodes.length > 0
        ? snapLayoutGrid(40 + INPUT_CARD_WIDTH + 60)
        : 20;
    startX = Math.max(minStartX, startX);

    placeVerticalStackCentered(
      startNodes.map((n) => ({
        id: n.id,
        height: getNodeCardDimensions(n).height,
      })),
      startX,
      LAYOUT_INPUT_GAP_Y,
      20,
      startCenterY,
      positions,
    );
  }

  // 4. End nodes anchored snugly to rightmost Turn / gate
  if (endNodes.length > 0) {
    let maxRightSoFar = 0;
    for (const container of turnContainers) {
      const right = container.x + container.width;
      if (right > maxRightSoFar) {
        maxRightSoFar = right;
      }
    }
    for (const node of graph.nodes) {
      if ('Start' in node.kind || 'End' in node.kind) {
        continue;
      }
      const pos = positions.get(node.id);
      if (pos === undefined) {
        continue;
      }
      const loopGroup = 'LoopController' in node.kind
        ? loopGroupByControllerId.get(node.id)
        : undefined;
      if (loopGroup !== undefined && loopGroup.memberNodeIds.length > 0) {
        const block = buildLoopBlockLayout(loopGroup, nodeMap, forwardEdges);
        const right = pos.x + block.width;
        if (right > maxRightSoFar) {
          maxRightSoFar = right;
        }
      } else {
        const dims = getNodeCardDimensions(node);
        const right = pos.x + dims.width;
        if (right > maxRightSoFar) {
          maxRightSoFar = right;
        }
      }
    }

    const finalTurnId = deriveEndTerminationTurnId(intermediateGraph);
    const finalTurnContainer =
      finalTurnId !== null
        ? turnContainers.find((container) => container.turn.id === finalTurnId)
        : undefined;
    const anchorTurn =
      finalTurnContainer ?? turnContainers[turnContainers.length - 1];
    const endCenterY =
      anchorTurn !== undefined
        ? anchorTurn.y + anchorTurn.height / 2
        : LAYOUT_MID_Y;

    const endX =
      maxRightSoFar > 0 ? snapLayoutGrid(maxRightSoFar + 60) : 40;
    placeVerticalStackCentered(
      endNodes.map((n) => ({
        id: n.id,
        height: getNodeCardDimensions(n).height,
      })),
      endX,
      LAYOUT_INPUT_GAP_Y,
      20,
      endCenterY,
      positions,
    );
  }

  const nextNodes: FlowNode[] = graph.nodes.map((node) => {
    const pos = positions.get(node.id);
    if (pos === undefined) {
      return node;
    }
    return {
      ...node,
      position: { x: pos.x, y: pos.y },
    };
  });

  return {
    ...graph,
    nodes: nextNodes,
  };
}

function computeTurnGroupContainersInternal(
  graph: FlowGraph,
): readonly TurnContainerLayout[] {
  const turns = graph.ui_meta?.turns ?? [];
  if (turns.length === 0) {
    return [];
  }

  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const loopGroupByControllerId = new Map<NodeId, LoopExecutionGroup>(
    loopGroups.map((group) => [group.loopNodeId, group] as const),
  );
  const nodeMap = new Map<NodeId, FlowNode>(
    graph.nodes.map((node) => [node.id, node] as const),
  );
  const loopParentByMemberId = new Map<NodeId, LoopExecutionGroup>();
  for (const group of loopGroups) {
    if (group.memberNodeIds.length === 0) {
      continue;
    }
    for (const memberId of group.memberNodeIds) {
      loopParentByMemberId.set(memberId, group);
    }
  }

  const sortedTurns = [...turns].sort(
    (a, b) => a.order_index - b.order_index,
  );
  const slots: (TurnContainerLayout | null)[] = sortedTurns.map(() => null);

  for (let index = 0; index < sortedTurns.length; index += 1) {
    const turn = sortedTurns[index];
    if (turn === undefined) {
      continue;
    }

    const memberNodes = graph.nodes.filter(
      (node) => node.ui_meta?.turn_id === turn.id,
    );
    if (memberNodes.length === 0) {
      continue;
    }

    let minX = Number.POSITIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxRight = Number.NEGATIVE_INFINITY;
    let maxBottom = Number.NEGATIVE_INFINITY;

    const consultAgentNames: string[] = [];
    const seenConsultNames = new Set<string>();

    for (const node of memberNodes) {
      const directLoopGroup = 'LoopController' in node.kind
        ? loopGroupByControllerId.get(node.id)
        : undefined;
      const parentLoopGroup = loopParentByMemberId.get(node.id);
      const parentLoopTurnId =
        parentLoopGroup !== undefined
          ? (nodeMap.get(parentLoopGroup.loopNodeId)?.ui_meta?.turn_id ?? null)
          : null;
      const enclosedLoopGroup =
        directLoopGroup !== undefined && directLoopGroup.memberNodeIds.length > 0
          ? directLoopGroup
          : parentLoopGroup !== undefined && parentLoopTurnId === turn.id
            ? parentLoopGroup
            : undefined;

      let left: number;
      let top: number;
      let right: number;
      let bottom: number;

      if (enclosedLoopGroup !== undefined) {
        left = enclosedLoopGroup.bounds.x - LOOP_CONTAINER_MARGIN_X;
        top = enclosedLoopGroup.bounds.y - LOOP_CONTAINER_MARGIN_TOP;
        right =
          enclosedLoopGroup.bounds.x +
          enclosedLoopGroup.bounds.width +
          LOOP_CONTAINER_MARGIN_X;
        bottom =
          enclosedLoopGroup.bounds.y +
          enclosedLoopGroup.bounds.height +
          LOOP_CONTAINER_MARGIN_BOTTOM;
      } else {
        const dims = getNodeCardDimensions(node);
        left = node.position.x;
        top = node.position.y;
        right = left + dims.width;
        bottom = top + dims.height;
      }

      if (left < minX) {
        minX = left;
      }
      if (top < minY) {
        minY = top;
      }
      if (right > maxRight) {
        maxRight = right;
      }
      if (bottom > maxBottom) {
        maxBottom = bottom;
      }

      const nodeConsults = node.ui_meta?.consult_agent_names ?? [];
      for (const agentName of nodeConsults) {
        const trimmed = agentName.trim();
        if (trimmed.length > 0 && !seenConsultNames.has(trimmed)) {
          seenConsultNames.add(trimmed);
          consultAgentNames.push(trimmed);
        }
      }
    }

    const footerHeight =
      consultAgentNames.length > 0 ? CONTAINER_FOOTER_CONSULT_HEIGHT : 0;
    const tone =
      TURN_CONTAINER_TONES[index % TURN_CONTAINER_TONES.length] ?? 'slate';

    slots[index] = {
      turn: { ...turn },
      tone,
      x: minX - CONTAINER_PADDING_X,
      y: minY - CONTAINER_HEADER_HEIGHT,
      width: maxRight - minX + CONTAINER_PADDING_X * 2,
      height:
        maxBottom -
        minY +
        CONTAINER_HEADER_HEIGHT +
        CONTAINER_PADDING_BOTTOM +
        footerHeight,
      memberNodeIds: memberNodes.map((node) => node.id),
      consultAgentNames,
    };
  }

  for (let index = 0; index < sortedTurns.length; index += 1) {
    if (slots[index] !== null) {
      continue;
    }
    const turn = sortedTurns[index];
    if (turn === undefined) {
      continue;
    }

    const prevLayout = index > 0 ? slots[index - 1] ?? undefined : undefined;
    const preferredX =
      prevLayout !== undefined
        ? prevLayout.x + prevLayout.width + EMPTY_TURN_GAP_X
        : EMPTY_TURN_DEFAULT_X;
    const preferredY =
      prevLayout !== undefined ? prevLayout.y : EMPTY_TURN_DEFAULT_Y;

    const occupied = slots
      .filter((slot): slot is TurnContainerLayout => slot !== null)
      .map((slot) => ({ x: slot.x, right: slot.x + slot.width }))
      .sort((a, b) => a.x - b.x);

    let candidateX = preferredX;
    for (const interval of occupied) {
      if (
        candidateX - EMPTY_TURN_MIN_CLEARANCE_X < interval.right &&
        candidateX + EMPTY_TURN_WIDTH + EMPTY_TURN_MIN_CLEARANCE_X > interval.x
      ) {
        candidateX = Math.max(
          candidateX,
          interval.right + EMPTY_TURN_GAP_X,
        );
      }
    }

    const tone =
      TURN_CONTAINER_TONES[index % TURN_CONTAINER_TONES.length] ?? 'slate';
    slots[index] = {
      turn: { ...turn },
      tone,
      x: candidateX,
      y: preferredY,
      width: EMPTY_TURN_WIDTH,
      height: EMPTY_TURN_HEIGHT,
      memberNodeIds: [],
      consultAgentNames: [],
    };
  }

  return slots.filter((slot): slot is TurnContainerLayout => slot !== null);
}

function resolveFlowConfigPath(flowId: string, isTemplate: boolean): string {
  return isTemplate
    ? `flow-templates/${flowId}.json`
    : `flows/${flowId}.json`;
}

export class TurnRoundFlowEngineClass implements FlowEngineBackendInterface {
  readonly className: string = 'TurnRoundFlowEngine';

  ensureStartAndEndNodes(graph: FlowGraph): FlowGraph {
    const hasStart = graph.nodes.some((node) => 'Start' in node.kind);
    const hasEnd = graph.nodes.some((node) => 'End' in node.kind);

    if (hasStart && hasEnd) {
      return graph;
    }

    let minX = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let anchorY = 210;

    if (graph.nodes.length > 0) {
      let ySum = 0;
      for (const node of graph.nodes) {
        if (node.position.x < minX) {
          minX = node.position.x;
        }
        if (node.position.x > maxX) {
          maxX = node.position.x;
        }
        ySum += node.position.y;
      }
      anchorY = Math.round(ySum / graph.nodes.length);
    }

    const nextNodes: FlowNode[] = [...graph.nodes];

    if (!hasStart) {
      const startId = generateUniqueEndpointId('node-start', nextNodes);
      const startX = graph.nodes.length > 0 ? minX - 220 : 40;
      const startNode = createEndpointNode(
        startId,
        'Start',
        startX,
        anchorY,
        { Start: {} },
      );
      nextNodes.unshift(startNode);
    }

    if (!hasEnd) {
      const endId = generateUniqueEndpointId('node-end', nextNodes);
      const endX = graph.nodes.length > 0 ? maxX + 360 : 640;
      const endNode = createEndpointNode(
        endId,
        'End',
        endX,
        anchorY,
        { End: {} },
      );
      nextNodes.push(endNode);
    }

    return {
      ...graph,
      nodes: nextNodes,
    };
  }

  extractConfigFile(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFile {
    const normalized = this.ensureStartAndEndNodes(graph);

    const startFlowNode = normalized.nodes.find((node) => 'Start' in node.kind);
    const endFlowNode = normalized.nodes.find((node) => 'End' in node.kind);

    const startNodeDef: FlowEndpointNodeDef =
      startFlowNode !== undefined
        ? {
            node_id: startFlowNode.id,
            label: startFlowNode.label,
            position: { ...startFlowNode.position },
          }
        : {
            node_id: 'node-start',
            label: 'Start',
            position: { x: 40, y: 210 },
          };

    const endNodeDef: FlowEndpointNodeDef =
      endFlowNode !== undefined
        ? {
            node_id: endFlowNode.id,
            label: endFlowNode.label,
            position: { ...endFlowNode.position },
          }
        : {
            node_id: 'node-end',
            label: 'End',
            position: { x: 640, y: 210 },
          };

    const rounds: FlowRoundDef[] = (normalized.ui_meta?.rounds ?? []).map(
      (round) => ({
        id: round.id,
        order_index: round.order_index,
        short_label: round.short_label,
        title: round.title,
        turn_ids: [...round.turn_ids],
        auto_advance: round.auto_advance,
      }),
    );

    const turns: FlowTurnDef[] = (normalized.ui_meta?.turns ?? []).map(
      (turn) => ({
        id: turn.id,
        order_index: turn.order_index,
        title: turn.title,
        description: turn.description,
      }),
    );

    const inputs: FlowInputBindingDef[] = [];
    const agents: FlowAgentBindingDef[] = [];
    const loops: FlowLoopBindingDef[] = [];

    for (const node of normalized.nodes) {
      if ('Start' in node.kind || 'End' in node.kind) {
        continue;
      }
      if ('Input' in node.kind) {
        const value = node.kind.Input.value;
        inputs.push({
          node_id: node.id,
          label: node.label,
          media_kind: inferInputMediaKind(node, value),
          value: cloneFlowValue(value),
          turn_id: node.ui_meta?.turn_id ?? null,
          position: { ...node.position },
        });
        continue;
      }
      if ('Harness' in node.kind) {
        const outputKind: OutputKind = node.ui_meta?.agent_output_kind ?? 'Any';
        agents.push({
          node_id: node.id,
          label: node.label,
          agent_id: node.ui_meta?.agent_id ?? null,
          agent_name: node.ui_meta?.agent_name ?? node.label,
          agent_role: node.ui_meta?.agent_role ?? 'Agent',
          cli_bin: node.kind.Harness.cli_bin,
          args_template: [...node.kind.Harness.args_template],
          prompt_template: node.kind.Harness.prompt_template,
          output_kind: outputKind,
          turn_id: node.ui_meta?.turn_id ?? null,
          round_id: node.ui_meta?.round_id ?? null,
          parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
          gate_role: node.ui_meta?.gate_role ?? null,
          consult_agent_names:
            node.ui_meta?.consult_agent_names !== undefined &&
            node.ui_meta.consult_agent_names !== null
              ? [...node.ui_meta.consult_agent_names]
              : null,
          output_globs:
            node.kind.Harness.output_globs.length > 0
              ? [...node.kind.Harness.output_globs]
              : null,
          position: { ...node.position },
        });
        continue;
      }
      if ('LoopController' in node.kind) {
        loops.push({
          node_id: node.id,
          label: node.label,
          turn_id: node.ui_meta?.turn_id ?? null,
          round_id: node.ui_meta?.round_id ?? null,
          member_node_ids:
            node.ui_meta?.loop_member_ids !== undefined &&
            node.ui_meta.loop_member_ids !== null
              ? [...node.ui_meta.loop_member_ids]
              : [],
          policy: cloneLoopPolicy(node.kind.LoopController.policy),
          position: { ...node.position },
        });
        continue;
      }
      const unreachable: never = node.kind;
      throw new Error(`Unsupported node kind: ${String(unreachable)}`);
    }

    const endNodeIds = new Set<NodeId>(
      normalized.nodes
        .filter((node) => 'End' in node.kind)
        .map((node) => node.id),
    );
    const connections: FlowConnectionDef[] = normalized.edges
      .filter(
        (edge) =>
          !endNodeIds.has(edge.source_node) && !endNodeIds.has(edge.target_node),
      )
      .map((edge) => {
        const interaction: EdgeInteraction = edge.interaction ?? 'OutputHandoff';
        return {
          id: edge.id,
          from_node: edge.source_node,
          from_port: edge.source_port,
          to_node: edge.target_node,
          to_port: edge.target_port,
          kind: edge.kind,
          interaction,
        };
      });

    const isTemplate =
      options?.isTemplate ?? normalized.ui_meta?.is_template ?? false;

    return {
      schema_version: 1,
      flow_id: normalized.id,
      name: normalized.name,
      description: normalized.description,
      is_template: isTemplate,
      template_badge: normalized.ui_meta?.template_badge ?? null,
      engine_class: this.className,
      start_node: startNodeDef,
      end_node: endNodeDef,
      rounds,
      turns,
      inputs,
      agents,
      loops,
      connections,
    };
  }

  buildConfigFileDocument(
    graph: FlowGraph,
    options?: { readonly isTemplate?: boolean | undefined },
  ): FlowConfigFileDocument {
    const config = this.extractConfigFile(graph, options);
    return {
      flow_id: config.flow_id,
      is_template: config.is_template,
      engine_class: config.engine_class,
      file_path: resolveFlowConfigPath(config.flow_id, config.is_template),
      config,
      raw_json: JSON.stringify(config, null, 2),
    };
  }

  compileConfigToGraph(config: FlowConfigFile): FlowGraph {
    const nodes: FlowNode[] = [];

    nodes.push(
      createEndpointNode(
        config.start_node.node_id,
        config.start_node.label,
        config.start_node.position.x,
        config.start_node.position.y,
        { Start: {} },
      ),
    );

    for (const inputDef of config.inputs) {
      const kind: NodeKind = { Input: { value: cloneFlowValue(inputDef.value) } };
      const ports = createDefaultPortsForKind(kind);
      nodes.push({
        id: inputDef.node_id,
        label: inputDef.label,
        position: { ...inputDef.position },
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: {
          ...makeEmptyNodeUiMeta(),
          turn_id: inputDef.turn_id ?? null,
          input_media_kind: inputDef.media_kind,
        },
      });
    }

    for (const loopDef of config.loops) {
      const kind: NodeKind = {
        LoopController: {
          policy: cloneLoopPolicy(loopDef.policy),
        },
      };
      const ports = createDefaultPortsForKind(kind);
      nodes.push({
        id: loopDef.node_id,
        label: loopDef.label,
        position: { ...loopDef.position },
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: {
          ...makeEmptyNodeUiMeta(),
          turn_id: loopDef.turn_id ?? null,
          round_id: loopDef.round_id ?? null,
          loop_member_ids: [...loopDef.member_node_ids],
        },
      });
    }

    for (const agentDef of config.agents) {
      const kind: NodeKind = {
        Harness: {
          cli_bin: agentDef.cli_bin,
          args_template: [...agentDef.args_template],
          prompt_template: agentDef.prompt_template,
          output_globs:
            agentDef.output_globs !== undefined &&
            agentDef.output_globs !== null
              ? [...agentDef.output_globs]
              : [],
        },
      };
      const ports = createDefaultPortsForKind(kind);
      nodes.push({
        id: agentDef.node_id,
        label: agentDef.label,
        position: { ...agentDef.position },
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: {
          ...makeEmptyNodeUiMeta(),
          turn_id: agentDef.turn_id ?? null,
          round_id: agentDef.round_id ?? null,
          parent_loop_id: agentDef.parent_loop_id ?? null,
          gate_role: agentDef.gate_role ?? null,
          consult_agent_names:
            agentDef.consult_agent_names !== undefined &&
            agentDef.consult_agent_names !== null
              ? [...agentDef.consult_agent_names]
              : null,
          agent_id: agentDef.agent_id ?? null,
          agent_name: agentDef.agent_name,
          agent_role: agentDef.agent_role,
          agent_output_kind: agentDef.output_kind,
        },
      });
    }

    nodes.push({
      ...createEndpointNode(
        config.end_node.node_id,
        config.end_node.label,
        config.end_node.position.x,
        config.end_node.position.y,
        { End: {} },
      ),
      inputs: [],
      outputs: [],
    });

    const endNodeId = config.end_node.node_id;
    const edges: FlowEdge[] = config.connections
      .filter(
        (conn) => conn.from_node !== endNodeId && conn.to_node !== endNodeId,
      )
      .map((conn) => ({
        id: conn.id,
        source_node: conn.from_node,
        source_port: conn.from_port,
        target_node: conn.to_node,
        target_port: conn.to_port,
        kind: conn.kind,
        interaction: conn.interaction,
      }));

    const rounds: FlowRoundDef[] = config.rounds.map((round) => ({
      id: round.id,
      order_index: round.order_index,
      short_label: round.short_label,
      title: round.title,
      turn_ids: [...round.turn_ids],
      auto_advance: round.auto_advance,
    }));

    const turns: FlowTurnDef[] = config.turns.map((turn) => ({
      id: turn.id,
      order_index: turn.order_index,
      title: turn.title,
      description: turn.description,
    }));

    const activeRoundId =
      rounds.length > 0 ? (rounds[rounds.length - 1]?.id ?? null) : null;

    const uiMeta: FlowGraphUiMeta = {
      turns,
      is_template: config.is_template,
      template_badge: config.template_badge ?? null,
      rounds,
      active_round_id: activeRoundId,
      engine_class: config.engine_class,
      config_file_path: resolveFlowConfigPath(
        config.flow_id,
        config.is_template,
      ),
    };

    return {
      id: config.flow_id,
      name: config.name,
      description: config.description,
      nodes,
      edges,
      ui_meta: uiMeta,
    };
  }

  validateConfigFile(config: FlowConfigFile): readonly ValidationError[] {
    return validateFlowGraph(this.compileConfigToGraph(config));
  }

  computeTurnGroupContainers(graph: FlowGraph): readonly TurnContainerLayout[] {
    return computeTurnGroupContainersInternal(graph);
  }

  hasNodeCardOverlap(graph: FlowGraph): boolean {
    return hasNodeCardOverlap(graph);
  }

  autoLayoutFlowGraph(graph: FlowGraph): FlowGraph {
    return autoLayoutFlowGraph(graph);
  }

  duplicateFlowGraph(
    source: FlowGraph,
    options?: {
      readonly asTemplate?: boolean | undefined;
      readonly customName?: string | undefined;
    },
  ): FlowGraph {
    const asTemplate = options?.asTemplate === true;
    const baseConfig = this.extractConfigFile(source, {
      isTemplate: asTemplate,
    });
    const trimmedCustomName = options?.customName?.trim() ?? '';
    const resolvedName =
      trimmedCustomName.length > 0
        ? trimmedCustomName
        : `${source.name} Copy`;

    const duplicatedConfig: FlowConfigFile = {
      ...baseConfig,
      flow_id: nextDuplicateFlowId(asTemplate),
      name: resolvedName,
      is_template: asTemplate,
    };

    const compiled = this.compileConfigToGraph(duplicatedConfig);
    const sourceActiveRoundId = source.ui_meta?.active_round_id ?? null;
    if (
      sourceActiveRoundId !== null &&
      compiled.ui_meta !== undefined &&
      compiled.ui_meta !== null &&
      compiled.ui_meta.rounds?.some((r) => r.id === sourceActiveRoundId) === true
    ) {
      return {
        ...compiled,
        ui_meta: {
          ...compiled.ui_meta,
          active_round_id: sourceActiveRoundId,
        },
      };
    }

    return compiled;
  }
}

export const turnRoundFlowEngine: FlowEngineBackendInterface =
  new TurnRoundFlowEngineClass();

export function getFlowEngineClass(
  className?: string,
): FlowEngineBackendInterface {
  if (
    className === undefined ||
    className.trim().length === 0 ||
    className === turnRoundFlowEngine.className
  ) {
    return turnRoundFlowEngine;
  }
  return turnRoundFlowEngine;
}
