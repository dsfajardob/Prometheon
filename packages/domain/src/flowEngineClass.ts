import {
  createDefaultPortsForKind,
  describeNodeAgent,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowAgentBindingDef,
  FlowCodeBindingDef,
  FlowConfigFile,
  FlowConfigFileDocument,
  FlowConnectionDef,
  FlowEdge,
  FlowEndpointNodeDef,
  FlowGraph,
  FlowGraphUiMeta,
  FlowSettings,
  FlowInputBindingDef,
  FlowInputMediaKind,
  FlowLoopBindingDef,
  FlowNode,
  FlowNodeUiMeta,
  FlowRoundDef,
  FlowRouterBindingDef,
  FlowSubFlowBindingDef,
  FlowTurnDef,
  FlowValue,
  NodeId,
  NodeKind,
  OutputKind,
  ValidationError,
} from '@prometheon/contracts';
import {
  cloneCodeProgram,
  cloneFlowValue,
  cloneLoopPolicy,
  cloneTurnDef,
  compileAgentBindingToNode,
  compileConfigMetaExtras,
  compileConnectionToEdge,
  compileRouterBindingToNode,
  compileSubFlowBindingToNode,
  extractAgentBindingDef,
  extractConnectionDef,
  extractGraphMetaExtras,
  extractRouterBindingDef,
  extractSubFlowBindingDef,
} from './flowConfigHelpers';
import { validateFlowGraph } from './validation';
import {
  detectLoopExecutionGroups,
  ESTIMATED_NODE_CARD_HEIGHT,
  ESTIMATED_NODE_CARD_WIDTH,
  LOOP_PACKAGE_HEADER_HEIGHT,
  LOOP_PACKAGE_MIN_HEIGHT,
  LOOP_PACKAGE_MIN_WIDTH,
  LOOP_PACKAGE_PADDING_BOTTOM,
  LOOP_PACKAGE_PADDING_X,
  LOOP_PACKAGE_ROUTER_LANE_WIDTH,
} from './loopGroups';
import type { LoopExecutionGroup } from './loopGroups';

export type TurnContainerTone = 'slate' | 'violet';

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

export interface FlowStepOutputSpec {
  readonly name: string;
  readonly kind: OutputKind;
  readonly isExplicit: boolean;
}

export function deriveDefaultStepOutputName(
  title: string,
  orderIndex: number,
): string {
  const withoutLeadingNumber = title.trim().replace(/^\d+\s*[.:)\-·]?\s*/, '');
  const slug = withoutLeadingNumber
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '_')
    .replace(/^_+|_+$/g, '');
  if (slug.length > 0) {
    return slug;
  }
  return `step_${String(Math.max(1, orderIndex))}_out`;
}

export function resolveFlowStepOutputSpec(
  turn: FlowTurnDef,
  memberNodes: readonly FlowNode[],
  roster?: readonly AgentProfile[],
): FlowStepOutputSpec {
  const explicitName = turn.output_name?.trim() ?? '';
  const explicitKind = turn.output_kind ?? null;
  let inferredKind: OutputKind = 'Text';
  for (let i = memberNodes.length - 1; i >= 0; i -= 1) {
    const member = memberNodes[i];
    if (
      member !== undefined &&
      ('Agent' in member.kind || 'Harness' in member.kind)
    ) {
      const described = describeNodeAgent(member, roster);
      if (described.outputKindKnown) {
        inferredKind = described.outputKind;
        break;
      }
    }
  }
  return {
    name:
      explicitName.length > 0
        ? explicitName
        : deriveDefaultStepOutputName(turn.title, turn.order_index),
    kind: explicitKind ?? inferredKind,
    isExplicit: explicitName.length > 0 || explicitKind !== null,
  };
}

export function formatFlowStepOutputBadge(spec: {
  readonly name: string;
  readonly kind: OutputKind;
}): string {
  return `${spec.name} · ${spec.kind}`;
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
];

/**
 * Tint of the step at `stepIndex` (its position in step order). The canvas step
 * frames and the Step DAG timeline both use it, so a step reads as the same
 * thing in both places.
 */
export function getTurnContainerTone(stepIndex: number): TurnContainerTone {
  const safeIndex = Number.isFinite(stepIndex)
    ? Math.max(0, Math.trunc(stepIndex))
    : 0;
  return (
    TURN_CONTAINER_TONES[safeIndex % TURN_CONTAINER_TONES.length] ?? 'slate'
  );
}

export const TURN_GROUP_PAD_X: number = 28;
export const TURN_GROUP_PAD_TOP: number = 54;
export const TURN_GROUP_PAD_BOTTOM: number = 34;
export const TURN_GROUP_CONSULT_FOOTER_HEIGHT: number = 48;
export const TURN_GROUP_MIN_WIDTH: number = 268;
export const TURN_GROUP_MIN_HEIGHT: number = 184;
export const INTER_BLOCK_GAP_X: number = 52;
export const MAX_PIPELINE_ROW_WIDTH: number = 1780;
export const INTER_ROW_CORRIDOR_Y: number = 120;

const EMPTY_TURN_WIDTH = TURN_GROUP_MIN_WIDTH;
const EMPTY_TURN_HEIGHT = TURN_GROUP_MIN_HEIGHT;
const EMPTY_TURN_GAP_X = INTER_BLOCK_GAP_X;
const EMPTY_TURN_DEFAULT_X = 172;
const EMPTY_TURN_DEFAULT_Y = 46;
const EMPTY_TURN_MIN_CLEARANCE_X = 36;
const LOOP_CONTAINER_MARGIN_X = 0;
const LOOP_CONTAINER_MARGIN_TOP = 0;
const LOOP_CONTAINER_MARGIN_BOTTOM = 0;
const ENDPOINT_WIDTH = 96;
const ENDPOINT_HEIGHT = 38;
const GATE_AUTO_CARD_WIDTH = 132;
const GATE_AUTO_CARD_HEIGHT = 64;
const GATE_HUMAN_REVIEW_CARD_WIDTH = 184;
const GATE_HUMAN_REVIEW_CARD_HEIGHT = 76;
const INPUT_CARD_WIDTH = 204;
const INPUT_CARD_HEIGHT = 84;
const LOOP_CARD_WIDTH = 240;
const LOOP_CARD_HEIGHT = 112;
const AGENT_CARD_WIDTH = 212;
// The tallest agent card: with its footer (input chips, or while selected) it measures 117-118 px.
const AGENT_CARD_HEIGHT = ESTIMATED_NODE_CARD_HEIGHT;
const CARD_OVERLAP_TOLERANCE_PX = 16;
const LAYOUT_GRID_PX = 20;
const LAYOUT_START_X = 20;
const LAYOUT_ROW0_TOP_Y = 40;
const LAYOUT_MID_Y = 240;
const LAYOUT_ENDPOINT_GAP_X = 48;
const LAYOUT_COL_GAP_X = 44;
const LAYOUT_LOOP_INNER_GAP_X = 44;
const LAYOUT_VERTICAL_GAP_Y = 40;
const LAYOUT_INPUT_GAP_Y = 40;
const LAYOUT_LOOP_HEADER_OFFSET_Y = LOOP_PACKAGE_HEADER_HEIGHT + 20;

let duplicateCounter = 0;

function nextDuplicateFlowId(isTemplate: boolean): string {
  duplicateCounter += 1;
  const prefix = isTemplate ? 'tpl' : 'flow';
  return `${prefix}-${Date.now().toString(36)}-${String(duplicateCounter)}`;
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
  if ('Router' in node.kind) {
    return { width: 180, height: 88 };
  }
  if ('Code' in node.kind || 'SubFlow' in node.kind) {
    return { width: AGENT_CARD_WIDTH, height: AGENT_CARD_HEIGHT };
  }
  if ('Agent' in node.kind || 'Harness' in node.kind) {
    const gateRole = node.ui_meta?.gate_role ?? null;
    if (gateRole !== null) {
      switch (gateRole) {
        case 'AutoDecision':
        case 'LoopRouter':
          return { width: GATE_AUTO_CARD_WIDTH, height: GATE_AUTO_CARD_HEIGHT };
        case 'HumanReview':
          return {
            width: GATE_HUMAN_REVIEW_CARD_WIDTH,
            height: GATE_HUMAN_REVIEW_CARD_HEIGHT,
          };
        default:
          return gateRole satisfies never;
      }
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

interface NodeCardBox {
  readonly x1: number;
  readonly y1: number;
  readonly x2: number;
  readonly y2: number;
}

export function hasNodeCardOverlap(graph: FlowGraph): boolean {
  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const nonEmptyLoopIds = new Set<NodeId>();
  for (const group of loopGroups) {
    if (group.memberNodeIds.length > 0) {
      nonEmptyLoopIds.add(group.loopNodeId);
    }
  }

  const boxes: NodeCardBox[] = [];
  for (const node of graph.nodes) {
    if (nonEmptyLoopIds.has(node.id)) {
      continue;
    }
    const dims = getNodeCardDimensions(node);
    const x1 = node.position.x;
    const y1 = node.position.y;
    boxes.push({
      x1,
      y1,
      x2: x1 + dims.width,
      y2: y1 + dims.height,
    });
  }

  if (boxes.length < 2) {
    return false;
  }

  // Sweep-line sorted by left edge `x1`: once `b.x1 >= a.x2 - tol`, no later box can overlap `a` on X.
  boxes.sort((a, b) => a.x1 - b.x1);

  for (let i = 0; i < boxes.length; i += 1) {
    const a = boxes[i];
    if (a === undefined) {
      continue;
    }
    const xStop = a.x2 - CARD_OVERLAP_TOLERANCE_PX;

    for (let j = i + 1; j < boxes.length; j += 1) {
      const b = boxes[j];
      if (b === undefined) {
        continue;
      }
      if (b.x1 >= xStop) {
        break;
      }
      const overlapX = Math.min(a.x2, b.x2) - b.x1;
      if (overlapX <= CARD_OVERLAP_TOLERANCE_PX) {
        continue;
      }
      const overlapY = Math.min(a.y2, b.y2) - Math.max(a.y1, b.y1);
      if (overlapY > CARD_OVERLAP_TOLERANCE_PX) {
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
  readonly memberOffsets: ReadonlyMap<
    NodeId,
    { readonly dx: number; readonly dy: number }
  >;
  readonly width: number;
  readonly height: number;
}

interface RelativeNodePlacement {
  readonly nodeId: NodeId;
  readonly dx: number;
  readonly dy: number;
}

interface SubColumnsLayoutResult {
  readonly placements: readonly RelativeNodePlacement[];
  readonly contentWidth: number;
  readonly contentHeight: number;
}

interface PipelineBlock {
  readonly kind: 'turn' | 'corridor' | 'preturn';
  readonly turnId: string | null;
  readonly leftInset: number;
  readonly topInset: number;
  readonly width: number;
  readonly height: number;
  readonly placements: readonly RelativeNodePlacement[];
}

interface PlacedRowItem {
  readonly block: PipelineBlock;
  readonly anchorX: number;
  readonly blockLeft: number;
  readonly blockRight: number;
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
      width: LOOP_PACKAGE_MIN_WIDTH,
      height: LOOP_PACKAGE_MIN_HEIGHT,
    };
  }

  interface ColumnNodeOffset {
    readonly id: NodeId;
    readonly localY: number;
    readonly width: number;
    readonly height: number;
  }

  interface BuiltColumn {
    readonly items: readonly ColumnNodeOffset[];
    readonly maxCardWidth: number;
    readonly actualHeight: number;
  }

  const builtColumns: BuiltColumn[] = [];
  let maxActualHeight = 0;

  for (const col of memberCols) {
    const items: ColumnNodeOffset[] = [];
    let localY = 0;
    let maxCardWidth = 0;
    let actualHeight = 0;

    for (const id of col) {
      const node = nodeMap.get(id);
      if (node === undefined) {
        continue;
      }
      const dims = getNodeCardDimensions(node);
      items.push({
        id,
        localY,
        width: dims.width,
        height: dims.height,
      });
      if (dims.width > maxCardWidth) {
        maxCardWidth = dims.width;
      }
      if (localY + dims.height > actualHeight) {
        actualHeight = localY + dims.height;
      }
      localY = ceilLayoutGrid(localY + dims.height + LAYOUT_VERTICAL_GAP_Y);
    }

    if (items.length > 0) {
      if (actualHeight > maxActualHeight) {
        maxActualHeight = actualHeight;
      }
      builtColumns.push({ items, maxCardWidth, actualHeight });
    }
  }

  if (builtColumns.length === 0) {
    return {
      memberOffsets: new Map(),
      width: LOOP_PACKAGE_MIN_WIDTH,
      height: LOOP_PACKAGE_MIN_HEIGHT,
    };
  }

  const memberOffsets = new Map<
    NodeId,
    { readonly dx: number; readonly dy: number }
  >();
  const startRelX = ceilLayoutGrid(LOOP_PACKAGE_ROUTER_LANE_WIDTH);
  const startRelY = ceilLayoutGrid(LAYOUT_LOOP_HEADER_OFFSET_Y);

  let innerX = startRelX;
  let maxMemberX = Number.NEGATIVE_INFINITY;
  let maxMemberBottom = Number.NEGATIVE_INFINITY;

  for (const col of builtColumns) {
    const colStartY =
      startRelY +
      Math.max(0, snapLayoutGrid((maxActualHeight - col.actualHeight) / 2));

    for (const item of col.items) {
      const memberY = colStartY + item.localY;
      memberOffsets.set(item.id, { dx: innerX, dy: memberY });
      if (innerX > maxMemberX) {
        maxMemberX = innerX;
      }
      if (memberY + item.height > maxMemberBottom) {
        maxMemberBottom = memberY + item.height;
      }
    }

    innerX = ceilLayoutGrid(
      innerX + col.maxCardWidth + LAYOUT_LOOP_INNER_GAP_X,
    );
  }

  const width = Math.max(
    LOOP_PACKAGE_MIN_WIDTH,
    maxMemberX + ESTIMATED_NODE_CARD_WIDTH + LOOP_PACKAGE_PADDING_X,
  );
  const height = Math.max(
    LOOP_PACKAGE_MIN_HEIGHT,
    maxMemberBottom + LOOP_PACKAGE_PADDING_BOTTOM,
  );

  return {
    memberOffsets,
    width,
    height,
  };
}

function buildSubColumnsRelative(
  nodeIds: readonly NodeId[],
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
  loopGroupByControllerId: ReadonlyMap<NodeId, LoopExecutionGroup>,
  forwardEdges: readonly FlowEdge[],
): SubColumnsLayoutResult {
  const colNodeIdsList = computeTopologicalSubColumns(nodeIds, forwardEdges);

  interface ColumnItem {
    readonly kind: 'node' | 'loop';
    readonly id: NodeId;
    readonly localY: number;
    readonly width: number;
    readonly height: number;
    readonly loopBlock?: LoopBlockLayout | undefined;
  }

  interface BuiltColumn {
    readonly items: readonly ColumnItem[];
    readonly maxColWidth: number;
    readonly actualHeight: number;
  }

  const builtColumns: BuiltColumn[] = [];
  let maxActualHeight = 0;

  for (const colIds of colNodeIdsList) {
    const items: ColumnItem[] = [];
    let localY = 0;
    let maxColWidth = 0;
    let actualHeight = 0;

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
        items.push({
          kind: 'loop',
          id,
          localY,
          width: loopBlock.width,
          height: loopBlock.height,
          loopBlock,
        });
        if (loopBlock.width > maxColWidth) {
          maxColWidth = loopBlock.width;
        }
        if (localY + loopBlock.height > actualHeight) {
          actualHeight = localY + loopBlock.height;
        }
        localY = ceilLayoutGrid(
          localY + loopBlock.height + LAYOUT_VERTICAL_GAP_Y,
        );
      } else {
        const dims = getNodeCardDimensions(node);
        items.push({
          kind: 'node',
          id,
          localY,
          width: dims.width,
          height: dims.height,
        });
        if (dims.width > maxColWidth) {
          maxColWidth = dims.width;
        }
        if (localY + dims.height > actualHeight) {
          actualHeight = localY + dims.height;
        }
        localY = ceilLayoutGrid(localY + dims.height + LAYOUT_VERTICAL_GAP_Y);
      }
    }

    if (items.length > 0) {
      if (actualHeight > maxActualHeight) {
        maxActualHeight = actualHeight;
      }
      builtColumns.push({ items, maxColWidth, actualHeight });
    }
  }

  const placements: RelativeNodePlacement[] = [];
  let colX = 0;
  let contentWidth = 0;
  let contentHeight = 0;

  for (const col of builtColumns) {
    const colStartY = Math.max(
      0,
      snapLayoutGrid((maxActualHeight - col.actualHeight) / 2),
    );

    for (const item of col.items) {
      const itemY = colStartY + item.localY;
      if (item.kind === 'loop' && item.loopBlock !== undefined) {
        placements.push({ nodeId: item.id, dx: colX, dy: itemY });
        for (const [memberId, offset] of item.loopBlock.memberOffsets.entries()) {
          placements.push({
            nodeId: memberId,
            dx: colX + offset.dx,
            dy: itemY + offset.dy,
          });
        }
      } else {
        placements.push({ nodeId: item.id, dx: colX, dy: itemY });
      }
      if (colX + item.width > contentWidth) {
        contentWidth = colX + item.width;
      }
      if (itemY + item.height > contentHeight) {
        contentHeight = itemY + item.height;
      }
    }

    colX = ceilLayoutGrid(colX + col.maxColWidth + LAYOUT_COL_GAP_X);
  }

  return {
    placements,
    contentWidth,
    contentHeight,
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

function resolveEffectiveNodeTurnId(
  node: FlowNode,
  loopParentByMemberId: ReadonlyMap<NodeId, LoopExecutionGroup>,
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
): string | null {
  const directTurnId = node.ui_meta?.turn_id ?? null;
  if (directTurnId !== null && directTurnId.trim().length > 0) {
    return directTurnId;
  }
  const parentGroup = loopParentByMemberId.get(node.id);
  if (parentGroup !== undefined) {
    const loopTurnId =
      nodeMap.get(parentGroup.loopNodeId)?.ui_meta?.turn_id ?? null;
    if (loopTurnId !== null && loopTurnId.trim().length > 0) {
      return loopTurnId;
    }
  }
  return null;
}

function resolveConsultPartnerLabel(node: FlowNode): string {
  return node.label.trim();
}

function collectTurnConsultAgentNames(
  turnId: string,
  memberNodes: readonly FlowNode[],
  edges: readonly FlowEdge[],
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
  loopParentByMemberId: ReadonlyMap<NodeId, LoopExecutionGroup>,
): readonly string[] {
  const consultAgentNames: string[] = [];
  const seen = new Set<string>();

  const pushConsultName = (raw: string): void => {
    const trimmed = raw.trim();
    if (trimmed.length > 0 && !seen.has(trimmed)) {
      seen.add(trimmed);
      consultAgentNames.push(trimmed);
    }
  };

  for (const node of memberNodes) {
    const nodeConsults = node.ui_meta?.consult_agent_names ?? [];
    for (const agentName of nodeConsults) {
      pushConsultName(agentName);
    }
  }

  for (const edge of edges) {
    if (edge.kind !== 'Forward' || edge.interaction !== 'Conversation') {
      continue;
    }
    const sourceNode = nodeMap.get(edge.source_node);
    const targetNode = nodeMap.get(edge.target_node);
    if (sourceNode === undefined || targetNode === undefined) {
      continue;
    }
    const sourceTurnId = resolveEffectiveNodeTurnId(
      sourceNode,
      loopParentByMemberId,
      nodeMap,
    );
    const targetTurnId = resolveEffectiveNodeTurnId(
      targetNode,
      loopParentByMemberId,
      nodeMap,
    );

    if (
      sourceTurnId === turnId &&
      targetTurnId !== null &&
      targetTurnId !== turnId
    ) {
      pushConsultName(resolveConsultPartnerLabel(targetNode));
    } else if (
      targetTurnId === turnId &&
      sourceTurnId !== null &&
      sourceTurnId !== turnId
    ) {
      pushConsultName(resolveConsultPartnerLabel(sourceNode));
    }
  }

  return consultAgentNames;
}

export function autoLayoutFlowGraph(graph: FlowGraph): FlowGraph {
  if (graph.nodes.length === 0) {
    return graph;
  }

  const loopGroups = detectLoopExecutionGroups(graph.nodes, graph.edges);
  const loopGroupByControllerId = new Map<NodeId, LoopExecutionGroup>();
  const packagedMemberToLoopId = new Map<NodeId, NodeId>();
  const loopParentByMemberId = new Map<NodeId, LoopExecutionGroup>();

  for (const group of loopGroups) {
    loopGroupByControllerId.set(group.loopNodeId, group);
    if (group.memberNodeIds.length > 0) {
      for (const memberId of group.memberNodeIds) {
        packagedMemberToLoopId.set(memberId, group.loopNodeId);
        loopParentByMemberId.set(memberId, group);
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
  const columnFlowEdges = forwardEdges.filter(
    (edge) => edge.interaction !== 'Conversation',
  );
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

  const turnLayoutNodeIds = new Map<string, NodeId[]>();
  const turnAllMemberNodes = new Map<string, FlowNode[]>();
  for (const turn of sortedTurns) {
    turnLayoutNodeIds.set(turn.id, []);
    turnAllMemberNodes.set(turn.id, []);
  }
  for (const node of graph.nodes) {
    const turnId = node.ui_meta?.turn_id ?? null;
    if (turnId !== null && turnOrderById.has(turnId)) {
      turnAllMemberNodes.get(turnId)?.push(node);
    }
  }

  const unassignedMiddleNodes: FlowNode[] = [];
  for (const node of middleNodes) {
    const turnId = node.ui_meta?.turn_id ?? null;
    if (turnId !== null && turnOrderById.has(turnId)) {
      const bucket = turnLayoutNodeIds.get(turnId);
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

  // Build ordered pipeline blocks (pre-turn inputs/middle, Turn blocks, corridor blocks)
  const orderedBlocks: PipelineBlock[] = [];

  if (preTurnInputNodes.length > 0) {
    const placements: RelativeNodePlacement[] = [];
    let relY = 0;
    let maxW = 0;
    let maxH = 0;
    for (const inputNode of preTurnInputNodes) {
      const dims = getNodeCardDimensions(inputNode);
      placements.push({ nodeId: inputNode.id, dx: 0, dy: relY });
      if (dims.width > maxW) {
        maxW = dims.width;
      }
      if (relY + dims.height > maxH) {
        maxH = relY + dims.height;
      }
      relY = ceilLayoutGrid(relY + dims.height + LAYOUT_INPUT_GAP_Y);
    }
    orderedBlocks.push({
      kind: 'preturn',
      turnId: null,
      leftInset: 0,
      topInset: 0,
      width: maxW,
      height: maxH,
      placements,
    });
  }

  if (preTurnMiddleIds.length > 0) {
    const layout = buildSubColumnsRelative(
      preTurnMiddleIds,
      nodeMap,
      loopGroupByControllerId,
      columnFlowEdges,
    );
    orderedBlocks.push({
      kind: 'preturn',
      turnId: null,
      leftInset: 0,
      topInset: 0,
      width: layout.contentWidth,
      height: layout.contentHeight,
      placements: layout.placements,
    });
  }

  for (let i = 0; i < sortedTurns.length; i += 1) {
    const turn = sortedTurns[i];
    if (turn === undefined) {
      continue;
    }

    const layoutIds = turnLayoutNodeIds.get(turn.id) ?? [];
    if (layoutIds.length > 0) {
      const layout = buildSubColumnsRelative(
        layoutIds,
        nodeMap,
        loopGroupByControllerId,
        columnFlowEdges,
      );
      const consultAgentNames = collectTurnConsultAgentNames(
        turn.id,
        turnAllMemberNodes.get(turn.id) ?? [],
        graph.edges,
        nodeMap,
        loopParentByMemberId,
      );
      const footerHeight =
        consultAgentNames.length > 0 ? TURN_GROUP_CONSULT_FOOTER_HEIGHT : 0;
      const width = Math.max(
        TURN_GROUP_MIN_WIDTH,
        layout.contentWidth + TURN_GROUP_PAD_X * 2,
      );
      const height = Math.max(
        TURN_GROUP_MIN_HEIGHT,
        layout.contentHeight +
          TURN_GROUP_PAD_TOP +
          TURN_GROUP_PAD_BOTTOM +
          footerHeight,
      );
      orderedBlocks.push({
        kind: 'turn',
        turnId: turn.id,
        leftInset: TURN_GROUP_PAD_X,
        topInset: TURN_GROUP_PAD_TOP,
        width,
        height,
        placements: layout.placements,
      });
    } else {
      orderedBlocks.push({
        kind: 'turn',
        turnId: turn.id,
        leftInset: TURN_GROUP_PAD_X,
        topInset: TURN_GROUP_PAD_TOP,
        width: EMPTY_TURN_WIDTH,
        height: EMPTY_TURN_HEIGHT,
        placements: [],
      });
    }

    const corridorIds = corridorAfterTurn.get(i) ?? [];
    if (corridorIds.length > 0) {
      const corridorLayout = buildSubColumnsRelative(
        corridorIds,
        nodeMap,
        loopGroupByControllerId,
        columnFlowEdges,
      );
      orderedBlocks.push({
        kind: 'corridor',
        turnId: null,
        leftInset: 0,
        topInset: 0,
        width: corridorLayout.contentWidth,
        height: corridorLayout.contentHeight,
        placements: corridorLayout.placements,
      });
    }
  }

  // Wrap ordered blocks into balanced rows
  const row0StartLeft =
    startNodes.length > 0
      ? LAYOUT_START_X + ENDPOINT_WIDTH + LAYOUT_ENDPOINT_GAP_X
      : 40;
  let alignedWrapStartLeft = row0StartLeft;
  let recordedRow0TurnLeft = false;

  const rows: PlacedRowItem[][] = [];
  let currentRow: PlacedRowItem[] = [];
  let currentRowTurnCount = 0;
  let currentRowRight = row0StartLeft;

  const placeItemInRow = (
    block: PipelineBlock,
    rowStartLeft: number,
    isFirstInRow: boolean,
    prevRowRight: number,
  ): PlacedRowItem => {
    const anchorX = isFirstInRow
      ? ceilLayoutGrid(rowStartLeft + block.leftInset)
      : ceilLayoutGrid(prevRowRight + INTER_BLOCK_GAP_X + block.leftInset);
    const blockLeft = anchorX - block.leftInset;
    return {
      block,
      anchorX,
      blockLeft,
      blockRight: blockLeft + block.width,
    };
  };

  for (let idx = 0; idx < orderedBlocks.length; idx += 1) {
    const block = orderedBlocks[idx];
    if (block === undefined) {
      continue;
    }

    const activeRowStart =
      rows.length === 0 ? row0StartLeft : alignedWrapStartLeft;
    const candidate = placeItemInRow(
      block,
      activeRowStart,
      currentRow.length === 0,
      currentRowRight,
    );

    let shouldWrap = false;
    if (currentRow.length > 0 && currentRowTurnCount >= 2) {
      if (block.kind === 'turn') {
        shouldWrap =
          currentRowTurnCount >= 4 ||
          candidate.blockRight > MAX_PIPELINE_ROW_WIDTH;
      } else if (block.kind === 'corridor') {
        const hasUpcomingTurn = orderedBlocks
          .slice(idx + 1)
          .some((upcoming) => upcoming.kind === 'turn');
        if (
          hasUpcomingTurn &&
          (currentRowTurnCount >= 4 ||
            candidate.blockRight > MAX_PIPELINE_ROW_WIDTH)
        ) {
          shouldWrap = true;
        }
      }
    }

    if (shouldWrap) {
      rows.push(currentRow);
      currentRow = [];
      currentRowTurnCount = 0;
      const wrappedItem = placeItemInRow(
        block,
        alignedWrapStartLeft,
        true,
        alignedWrapStartLeft,
      );
      currentRow.push(wrappedItem);
      currentRowRight = wrappedItem.blockRight;
      if (block.kind === 'turn') {
        currentRowTurnCount = 1;
      }
    } else {
      currentRow.push(candidate);
      currentRowRight = candidate.blockRight;
      if (block.kind === 'turn') {
        currentRowTurnCount += 1;
        if (rows.length === 0 && !recordedRow0TurnLeft) {
          alignedWrapStartLeft = candidate.blockLeft;
          recordedRow0TurnLeft = true;
        }
      }
    }
  }

  if (currentRow.length > 0) {
    rows.push(currentRow);
  }

  // Assign vertical row Y coordinates with >= INTER_ROW_CORRIDOR_Y clear space between rows
  const positions = new Map<NodeId, { readonly x: number; readonly y: number }>();
  let rowTopY = LAYOUT_ROW0_TOP_Y;

  interface PlacedRowMetrics {
    readonly items: readonly {
      readonly placed: PlacedRowItem;
      readonly actualTop: number;
      readonly actualBottom: number;
    }[];
  }

  const placedRows: PlacedRowMetrics[] = [];

  for (const row of rows) {
    const maxRowHeight = row.reduce(
      (maxH, item) => Math.max(maxH, item.block.height),
      0,
    );
    const rowMetrics: {
      readonly placed: PlacedRowItem;
      readonly actualTop: number;
      readonly actualBottom: number;
    }[] = [];
    let rowActualBottom = rowTopY;

    for (const placed of row) {
      const desiredTop = rowTopY + (maxRowHeight - placed.block.height) / 2;
      const minAnchorY = ceilLayoutGrid(rowTopY + placed.block.topInset);
      const anchorY = Math.max(
        minAnchorY,
        snapLayoutGrid(desiredTop + placed.block.topInset),
      );
      const actualTop = anchorY - placed.block.topInset;
      const actualBottom = actualTop + placed.block.height;

      for (const placement of placed.block.placements) {
        positions.set(placement.nodeId, {
          x: placed.anchorX + placement.dx,
          y: anchorY + placement.dy,
        });
      }

      if (actualBottom > rowActualBottom) {
        rowActualBottom = actualBottom;
      }
      rowMetrics.push({ placed, actualTop, actualBottom });
    }

    placedRows.push({ items: rowMetrics });
    rowTopY = rowActualBottom + INTER_ROW_CORRIDOR_Y;
  }

  // Anchor Start snugly 48px left of Row 0's first block (vertically centered on Turn 1)
  if (startNodes.length > 0) {
    const row0 = placedRows[0];
    const row0Turn =
      row0?.items.find((entry) => entry.placed.block.kind === 'turn') ??
      row0?.items[0];
    const startCenterY =
      row0Turn !== undefined
        ? row0Turn.actualTop + row0Turn.placed.block.height / 2
        : LAYOUT_MID_Y;

    placeVerticalStackCentered(
      startNodes.map((n) => ({
        id: n.id,
        height: getNodeCardDimensions(n).height,
      })),
      LAYOUT_START_X,
      LAYOUT_INPUT_GAP_Y,
      20,
      startCenterY,
      positions,
    );
  }

  // Anchor End snugly 48px right of the final row's last block (vertically centered on final block)
  if (endNodes.length > 0) {
    const finalRow = placedRows[placedRows.length - 1];
    const finalItem =
      finalRow !== undefined && finalRow.items.length > 0
        ? finalRow.items[finalRow.items.length - 1]
        : undefined;
    const endCenterY =
      finalItem !== undefined
        ? finalItem.actualTop + finalItem.placed.block.height / 2
        : LAYOUT_MID_Y;
    const endX =
      finalItem !== undefined
        ? ceilLayoutGrid(finalItem.placed.blockRight + LAYOUT_ENDPOINT_GAP_X)
        : 40;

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

function buildCrossTurnConsultLabelsByTurnId(
  edges: readonly FlowEdge[],
  nodeMap: ReadonlyMap<NodeId, FlowNode>,
  loopParentByMemberId: ReadonlyMap<NodeId, LoopExecutionGroup>,
): ReadonlyMap<string, readonly string[]> {
  const byTurnId = new Map<string, string[]>();
  const pushForTurn = (turnId: string, label: string): void => {
    const trimmed = label.trim();
    if (trimmed.length === 0) {
      return;
    }
    const bucket = byTurnId.get(turnId);
    if (bucket !== undefined) {
      bucket.push(trimmed);
    } else {
      byTurnId.set(turnId, [trimmed]);
    }
  };

  for (const edge of edges) {
    if (edge.kind !== 'Forward' || edge.interaction !== 'Conversation') {
      continue;
    }
    const sourceNode = nodeMap.get(edge.source_node);
    const targetNode = nodeMap.get(edge.target_node);
    if (sourceNode === undefined || targetNode === undefined) {
      continue;
    }
    const sourceTurnId = resolveEffectiveNodeTurnId(
      sourceNode,
      loopParentByMemberId,
      nodeMap,
    );
    const targetTurnId = resolveEffectiveNodeTurnId(
      targetNode,
      loopParentByMemberId,
      nodeMap,
    );
    if (
      sourceTurnId !== null &&
      targetTurnId !== null &&
      sourceTurnId !== targetTurnId
    ) {
      pushForTurn(sourceTurnId, resolveConsultPartnerLabel(targetNode));
      pushForTurn(targetTurnId, resolveConsultPartnerLabel(sourceNode));
    }
  }
  return byTurnId;
}

function collectTurnConsultAgentNamesFromIndex(
  turnId: string,
  memberNodes: readonly FlowNode[],
  crossTurnLabelsByTurnId: ReadonlyMap<string, readonly string[]>,
): readonly string[] {
  const consultAgentNames: string[] = [];
  const seen = new Set<string>();

  const pushConsultName = (raw: string): void => {
    const trimmed = raw.trim();
    if (trimmed.length > 0 && !seen.has(trimmed)) {
      seen.add(trimmed);
      consultAgentNames.push(trimmed);
    }
  };

  for (const node of memberNodes) {
    const nodeConsults = node.ui_meta?.consult_agent_names ?? [];
    for (const agentName of nodeConsults) {
      pushConsultName(agentName);
    }
  }

  for (const label of crossTurnLabelsByTurnId.get(turnId) ?? []) {
    pushConsultName(label);
  }

  return consultAgentNames;
}

interface OccupiedTurnBox {
  readonly x: number;
  readonly y: number;
  readonly right: number;
  readonly bottom: number;
}

const OCCUPIED_Y_BAND_PX = 256;

function addOccupiedBoxToBands(
  bands: Map<number, OccupiedTurnBox[]>,
  box: OccupiedTurnBox,
): void {
  const startBand = Math.floor(box.y / OCCUPIED_Y_BAND_PX);
  const endBand = Math.floor(box.bottom / OCCUPIED_Y_BAND_PX);
  for (let band = startBand; band <= endBand; band += 1) {
    const list = bands.get(band);
    if (list !== undefined) {
      list.push(box);
    } else {
      bands.set(band, [box]);
    }
  }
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
  const nodeMap = new Map<NodeId, FlowNode>();
  const nodesByTurnId = new Map<string, FlowNode[]>();
  let initialEmptyTurnX = EMPTY_TURN_DEFAULT_X;

  for (const node of graph.nodes) {
    nodeMap.set(node.id, node);
    const turnId = node.ui_meta?.turn_id ?? null;
    if (turnId !== null && turnId.length > 0) {
      const bucket = nodesByTurnId.get(turnId);
      if (bucket !== undefined) {
        bucket.push(node);
      } else {
        nodesByTurnId.set(turnId, [node]);
      }
    }
    if (turnId === null || turnId.trim().length === 0) {
      if ('Start' in node.kind) {
        const dims = getNodeCardDimensions(node);
        initialEmptyTurnX = Math.max(
          initialEmptyTurnX,
          node.position.x + dims.width + LAYOUT_ENDPOINT_GAP_X,
        );
      } else if ('Input' in node.kind) {
        const dims = getNodeCardDimensions(node);
        initialEmptyTurnX = Math.max(
          initialEmptyTurnX,
          node.position.x + dims.width + INTER_BLOCK_GAP_X,
        );
      }
    }
  }

  const loopParentByMemberId = new Map<NodeId, LoopExecutionGroup>();
  for (const group of loopGroups) {
    if (group.memberNodeIds.length === 0) {
      continue;
    }
    for (const memberId of group.memberNodeIds) {
      loopParentByMemberId.set(memberId, group);
    }
  }

  const crossTurnConsultLabelsByTurnId = buildCrossTurnConsultLabelsByTurnId(
    graph.edges,
    nodeMap,
    loopParentByMemberId,
  );

  const sortedTurns = [...turns].sort(
    (a, b) => a.order_index - b.order_index,
  );
  const slots: (TurnContainerLayout | null)[] = sortedTurns.map(() => null);
  let firstLayout: TurnContainerLayout | null = null;
  let hasEmptyTurn = false;

  for (let index = 0; index < sortedTurns.length; index += 1) {
    const turn = sortedTurns[index];
    if (turn === undefined) {
      continue;
    }

    const memberNodes = nodesByTurnId.get(turn.id);
    if (memberNodes === undefined || memberNodes.length === 0) {
      hasEmptyTurn = true;
      continue;
    }

    let minX = Number.POSITIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxRight = Number.NEGATIVE_INFINITY;
    let maxBottom = Number.NEGATIVE_INFINITY;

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
    }

    const consultAgentNames = collectTurnConsultAgentNamesFromIndex(
      turn.id,
      memberNodes,
      crossTurnConsultLabelsByTurnId,
    );

    const footerHeight =
      consultAgentNames.length > 0 ? TURN_GROUP_CONSULT_FOOTER_HEIGHT : 0;
    const tone = getTurnContainerTone(index);
    const rawWidth = maxRight - minX + TURN_GROUP_PAD_X * 2;
    const rawHeight =
      maxBottom -
      minY +
      TURN_GROUP_PAD_TOP +
      TURN_GROUP_PAD_BOTTOM +
      footerHeight;

    const layout: TurnContainerLayout = {
      turn: { ...turn },
      tone,
      x: minX - TURN_GROUP_PAD_X,
      y: minY - TURN_GROUP_PAD_TOP,
      width: Math.max(TURN_GROUP_MIN_WIDTH, rawWidth),
      height: Math.max(TURN_GROUP_MIN_HEIGHT, rawHeight),
      memberNodeIds: memberNodes.map((node) => node.id),
      consultAgentNames,
    };
    slots[index] = layout;
    if (firstLayout === null) {
      firstLayout = layout;
    }
  }

  if (hasEmptyTurn) {
    // Index occupied turn boxes into vertical bands so empty-turn placement inspects only
    // vertically neighboring boxes rather than re-filtering and re-sorting all slots O(T^2 log T).
    const occupiedBands = new Map<number, OccupiedTurnBox[]>();
    const rowYBands = new Map<number, OccupiedTurnBox[]>();
    const registerOccupied = (layout: TurnContainerLayout): void => {
      const box: OccupiedTurnBox = {
        x: layout.x,
        y: layout.y,
        right: layout.x + layout.width,
        bottom: layout.y + layout.height,
      };
      addOccupiedBoxToBands(occupiedBands, box);
      const yBand = Math.floor(box.y / EMPTY_TURN_HEIGHT);
      const bucket = rowYBands.get(yBand);
      if (bucket !== undefined) {
        bucket.push(box);
      } else {
        rowYBands.set(yBand, [box]);
      }
    };

    for (const slot of slots) {
      if (slot !== null) {
        registerOccupied(slot);
      }
    }

    for (let index = 0; index < sortedTurns.length; index += 1) {
      if (slots[index] !== null) {
        continue;
      }
      const turn = sortedTurns[index];
      if (turn === undefined) {
        continue;
      }

      const prevLayout = index > 0 ? (slots[index - 1] ?? undefined) : undefined;
      const rowStartX = firstLayout?.x ?? initialEmptyTurnX;

      let preferredX =
        prevLayout !== undefined
          ? prevLayout.x + prevLayout.width + EMPTY_TURN_GAP_X
          : initialEmptyTurnX;
      let preferredY =
        prevLayout !== undefined ? prevLayout.y : EMPTY_TURN_DEFAULT_Y;

      if (
        prevLayout !== undefined &&
        preferredX + EMPTY_TURN_WIDTH > MAX_PIPELINE_ROW_WIDTH
      ) {
        let maxSameRowBottom = prevLayout.y + prevLayout.height;
        const centerBand = Math.floor(prevLayout.y / EMPTY_TURN_HEIGHT);
        for (let b = centerBand - 1; b <= centerBand + 1; b += 1) {
          for (const box of rowYBands.get(b) ?? []) {
            if (
              Math.abs(box.y - prevLayout.y) < EMPTY_TURN_HEIGHT &&
              box.bottom > maxSameRowBottom
            ) {
              maxSameRowBottom = box.bottom;
            }
          }
        }
        preferredX = rowStartX;
        preferredY = maxSameRowBottom + INTER_ROW_CORRIDOR_Y;
      }

      const minY = preferredY - EMPTY_TURN_MIN_CLEARANCE_X;
      const maxY = preferredY + EMPTY_TURN_HEIGHT + EMPTY_TURN_MIN_CLEARANCE_X;
      const startBand = Math.floor(minY / OCCUPIED_Y_BAND_PX);
      const endBand = Math.floor(maxY / OCCUPIED_Y_BAND_PX);
      const overlappingY: OccupiedTurnBox[] = [];
      const seenBoxes = new Set<OccupiedTurnBox>();
      for (let b = startBand; b <= endBand; b += 1) {
        for (const box of occupiedBands.get(b) ?? []) {
          if (!seenBoxes.has(box) && minY < box.bottom && maxY > box.y) {
            seenBoxes.add(box);
            overlappingY.push(box);
          }
        }
      }
      overlappingY.sort((a, b) => a.x - b.x);

      let candidateX = preferredX;
      for (const box of overlappingY) {
        if (box.x >= candidateX + EMPTY_TURN_WIDTH + EMPTY_TURN_MIN_CLEARANCE_X) {
          break;
        }
        if (
          candidateX - EMPTY_TURN_MIN_CLEARANCE_X < box.right &&
          candidateX + EMPTY_TURN_WIDTH + EMPTY_TURN_MIN_CLEARANCE_X > box.x
        ) {
          candidateX = Math.max(candidateX, box.right + EMPTY_TURN_GAP_X);
        }
      }

      const tone = getTurnContainerTone(index);
      const placed: TurnContainerLayout = {
        turn: { ...turn },
        tone,
        x: candidateX,
        y: preferredY,
        width: EMPTY_TURN_WIDTH,
        height: EMPTY_TURN_HEIGHT,
        memberNodeIds: [],
        consultAgentNames: [],
      };
      slots[index] = placed;
      if (firstLayout === null) {
        firstLayout = placed;
      }
      registerOccupied(placed);
    }
  }

  return slots.filter((slot): slot is TurnContainerLayout => slot !== null);
}

function resolveFlowConfigPath(flowId: string, isTemplate: boolean): string {
  return isTemplate
    ? `flow-templates/${flowId}.json`
    : `flows/${flowId}.json`;
}

/** The YOLO switches a flow's settings turn on by default, carried on its graph as the daemon does. */
function flowDefaultYolo(settings: FlowSettings | null | undefined): Pick<FlowGraphUiMeta, 'default_yolo'> {
  const gates = settings?.auto_resolve_gates ?? null;
  const answer = settings?.auto_answer_questions ?? null;
  if (gates === null && answer === null) return {};
  return {
    default_yolo: {
      ...(gates !== null ? { auto_resolve_gates: [...gates] } : {}),
      ...(answer !== null ? { auto_answer_questions: answer } : {}),
    },
  };
}

/**
 * The settings a graph carries back into its flow file: only the YOLO switches
 * (`ui_meta.default_yolo`), as the daemon's engine extracts them. The daemon keeps the other
 * settings of a stored file when it writes over it.
 */
function graphFlowSettings(uiMeta: FlowGraphUiMeta | null | undefined): Pick<FlowConfigFile, 'settings'> {
  const gates = uiMeta?.default_yolo?.auto_resolve_gates ?? null;
  const answer = uiMeta?.default_yolo?.auto_answer_questions ?? null;
  if (gates === null && answer === null) return {};
  return {
    settings: {
      ...(gates !== null ? { auto_resolve_gates: [...gates] } : {}),
      ...(answer !== null ? { auto_answer_questions: answer } : {}),
    },
  };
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
      (turn) => cloneTurnDef(turn),
    );

    const inputs: FlowInputBindingDef[] = [];
    const agents: FlowAgentBindingDef[] = [];
    const codeNodes: FlowCodeBindingDef[] = [];
    const loops: FlowLoopBindingDef[] = [];
    const routers: FlowRouterBindingDef[] = [];
    const subflowNodes: FlowSubFlowBindingDef[] = [];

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
      if ('Agent' in node.kind) {
        agents.push(extractAgentBindingDef(node));
        continue;
      }
      if ('Harness' in node.kind) {
        throw new Error(
          `Raw Harness node "${node.id}" ("${node.label}") cannot be extracted into a FlowConfigFile; convert it to an Agent node first.`,
        );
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
      if ('Router' in node.kind) {
        routers.push(extractRouterBindingDef(node));
        continue;
      }
      if ('SubFlow' in node.kind) {
        subflowNodes.push(extractSubFlowBindingDef(node));
        continue;
      }
      if ('Code' in node.kind) {
        const codeKind = node.kind.Code;
        codeNodes.push({
          node_id: node.id,
          label: node.label,
          language: codeKind.language,
          script: codeKind.script,
          output_kind: codeKind.output_kind,
          writes_code: codeKind.writes_code ?? false,
          timeout_secs: codeKind.timeout_secs ?? 300,
          env_names: codeKind.env_names ? [...codeKind.env_names] : [],
          reviewed: codeKind.reviewed ?? true,
          ...(codeKind.data_fields ? { data_fields: codeKind.data_fields.map((def) => ({ ...def })) } : {}),
          ...(codeKind.program ? { program: cloneCodeProgram(codeKind.program) } : {}),
          turn_id: node.ui_meta?.turn_id ?? null,
          round_id: node.ui_meta?.round_id ?? null,
          parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
          position: { ...node.position },
          ...(node.ui_meta?.enabled !== undefined ? { enabled: node.ui_meta.enabled } : {}),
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
      .map((edge) => extractConnectionDef(edge));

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
      ...(routers.length > 0 ? { routers } : {}),
      ...(codeNodes.length > 0 ? { code_nodes: codeNodes } : {}),
      ...(subflowNodes.length > 0 ? { subflow_nodes: subflowNodes } : {}),
      connections,
      ...extractGraphMetaExtras(normalized.ui_meta),
      ...graphFlowSettings(normalized.ui_meta),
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
      nodes.push(compileAgentBindingToNode(agentDef, makeEmptyNodeUiMeta()));
    }

    for (const routerDef of config.routers ?? []) {
      nodes.push(compileRouterBindingToNode(routerDef, makeEmptyNodeUiMeta()));
    }

    for (const codeDef of config.code_nodes ?? []) {
      const codeKind: NodeKind = {
        Code: {
          language: codeDef.language,
          script: codeDef.script,
          output_kind: codeDef.output_kind,
          writes_code: codeDef.writes_code ?? false,
          timeout_secs: codeDef.timeout_secs ?? 300,
          env_names: codeDef.env_names ? [...codeDef.env_names] : [],
          reviewed: codeDef.reviewed ?? true,
          ...(codeDef.data_fields ? { data_fields: codeDef.data_fields.map((def) => ({ ...def })) } : {}),
          ...(codeDef.program ? { program: cloneCodeProgram(codeDef.program) } : {}),
        },
      };
      const codePorts = createDefaultPortsForKind(codeKind);
      nodes.push({
        id: codeDef.node_id,
        label: codeDef.label,
        position: { ...codeDef.position },
        kind: codeKind,
        inputs: codePorts.inputs,
        outputs: codePorts.outputs,
        ui_meta: {
          ...makeEmptyNodeUiMeta(),
          turn_id: codeDef.turn_id ?? null,
          round_id: codeDef.round_id ?? null,
          parent_loop_id: codeDef.parent_loop_id ?? null,
          ...(codeDef.enabled !== undefined ? { enabled: codeDef.enabled } : {}),
        },
      });
    }

    for (const subDef of config.subflow_nodes ?? []) {
      nodes.push(compileSubFlowBindingToNode(subDef, makeEmptyNodeUiMeta()));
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
      .map((conn) => compileConnectionToEdge(conn));

    const rounds: FlowRoundDef[] = (config.rounds ?? []).map((round) => ({
      id: round.id,
      order_index: round.order_index,
      short_label: round.short_label,
      title: round.title,
      turn_ids: [...round.turn_ids],
      auto_advance: round.auto_advance,
    }));

    const turns: FlowTurnDef[] = config.turns.map((turn) => cloneTurnDef(turn));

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
      ...compileConfigMetaExtras(config),
      ...flowDefaultYolo(config.settings),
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
