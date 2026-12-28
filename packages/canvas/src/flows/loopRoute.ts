/**
 * Pure loop-back edge routing helpers (GRAPH-06):
 * - `directLoopBackPath`: today's short return rail (matches `PrometheonLoopBackEdge`).
 * - `routeLoopUnderNodes`: routes a loop-back edge strictly below the lowest node box of its loop
 *   with obstacle-aware side escape legs and a label anchor on the long horizontal stretch.
 * - `serializeLoopNodeBoxes` / `parseLoopNodeBoxes`: stable string serialization for xyflow
 *   `useStore` selectors so panning, zooming, and selection trigger zero re-renders.
 * - `polylineSegments` / `segmentCrossesBox`: exported geometry checks used by unit tests.
 */
import { Position } from '@xyflow/react';
import { ESTIMATED_NODE_CARD_HEIGHT, ESTIMATED_NODE_CARD_WIDTH } from '@prometheon/domain';
import { round2 } from './edgePaths';

export interface LoopNodeBox {
  readonly id?: string | undefined;
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface DirectLoopRouteInput {
  readonly sourceX: number;
  readonly sourceY: number;
  readonly targetX: number;
  readonly targetY: number;
  readonly returnRailY?: number | undefined;
  readonly radius?: number | undefined;
}

export interface LoopRouteInput {
  readonly sourceX: number;
  readonly sourceY: number;
  readonly sourcePosition?: Position | undefined;
  readonly targetX: number;
  readonly targetY: number;
  readonly targetPosition?: Position | undefined;
  readonly nodeBoxes: readonly LoopNodeBox[];
  readonly returnRailY?: number | undefined;
  readonly radius?: number | undefined;
  readonly clearance?: number | undefined;
  readonly sideMargin?: number | undefined;
}

export interface LoopRouteResult {
  readonly path: string;
  readonly labelX: number;
  readonly labelY: number;
  readonly railY: number;
  readonly exitX: number;
  readonly entryX: number;
  readonly points: readonly (readonly [number, number])[];
}

export interface StoreLoopNodeLike {
  readonly id: string;
  readonly type?: string | undefined;
  readonly parentId?: string | undefined;
  readonly width?: number | undefined;
  readonly height?: number | undefined;
  readonly measured?: { readonly width?: number | undefined; readonly height?: number | undefined } | undefined;
  readonly data?: unknown;
  readonly internals: { readonly positionAbsolute: { readonly x: number; readonly y: number } };
}

export const LOOP_ROUTE_DEFAULT_CLEARANCE = 28;
export const LOOP_ROUTE_DEFAULT_SIDE_MARGIN = 24;
export const LOOP_ROUTE_MIN_VERTICAL_DROP = 18;
export const LOOP_ROUTE_DEFAULT_RADIUS = 8;
export const LOOP_ROUTE_MAX_RADIUS = 16;

const DIRECT_LOOP_EXIT_OFFSET = 14;
const DIRECT_LOOP_FALLBACK_DROP = 72;
const VISUAL_ROUTER_FALLBACK_WIDTH = 104;
const VISUAL_ROUTER_FALLBACK_HEIGHT = 34;
const LOOP_PACKAGE_TYPE = 'prometheon-loop-package';
const VISUAL_ROUTER_TYPE = 'prometheon-visual-loop-router';
const EPS = 0.01;

type Point = readonly [number, number];

const clampRadius = (radius: number | undefined): number =>
  radius === undefined || !Number.isFinite(radius) ? LOOP_ROUTE_DEFAULT_RADIUS : Math.min(LOOP_ROUTE_MAX_RADIUS, Math.max(0, radius));

const finiteOr = (value: number | undefined, fallback: number): number =>
  value !== undefined && Number.isFinite(value) ? value : fallback;

const fmtNum = (value: number): string => String(round2(value));

/** Returns `true` when axis-aligned segment `(x1, y1) -> (x2, y2)` passes strictly inside `box`. */
export function segmentCrossesBox(a: Point, b: Point, box: LoopNodeBox): boolean {
  const left = box.x + EPS;
  const right = box.x + box.width - EPS;
  const top = box.y + EPS;
  const bottom = box.y + box.height - EPS;
  if (left >= right || top >= bottom) return false;
  if (Math.abs(a[0] - b[0]) <= EPS) {
    const x = (a[0] + b[0]) * 0.5;
    if (x <= left || x >= right) return false;
    const minY = Math.min(a[1], b[1]);
    const maxY = Math.max(a[1], b[1]);
    return maxY > top && minY < bottom;
  }
  if (Math.abs(a[1] - b[1]) <= EPS) {
    const y = (a[1] + b[1]) * 0.5;
    if (y <= top || y >= bottom) return false;
    const minX = Math.min(a[0], b[0]);
    const maxX = Math.max(a[0], b[0]);
    return maxX > left && minX < right;
  }
  return false;
}

function firstBlockingVertical(x: number, yTop: number, yBot: number, boxes: readonly LoopNodeBox[]): LoopNodeBox | undefined {
  return boxes.find((box) => segmentCrossesBox([x, yTop], [x, yBot], box));
}

function firstBlockingHorizontal(x1: number, x2: number, y: number, boxes: readonly LoopNodeBox[]): LoopNodeBox | undefined {
  return boxes.find((box) => segmentCrossesBox([x1, y], [x2, y], box));
}

/**
 * Finds a vertical escape X offset in direction `dir` (`1` = right, `-1` = left) whose horizontal
 * stub from `(anchorX, yStart)` and vertical drop to `railY` do not cross any box in `boxes`.
 */
function findClearSideX(
  anchorX: number,
  yStart: number,
  railY: number,
  dir: 1 | -1,
  boxes: readonly LoopNodeBox[],
  sideMargin: number,
): number {
  let candidate = anchorX + dir * sideMargin;
  const limit = boxes.length + 2;
  for (let iter = 0; iter < limit; iter += 1) {
    const hBlock = firstBlockingHorizontal(anchorX, candidate, yStart, boxes);
    if (hBlock !== undefined) {
      const nearEdge = dir === 1 ? hBlock.x : hBlock.x + hBlock.width;
      return (anchorX + nearEdge) * 0.5;
    }
    const vBlock = firstBlockingVertical(candidate, yStart, railY, boxes);
    if (vBlock === undefined) return candidate;
    const pastX = dir === 1 ? vBlock.x + vBlock.width + sideMargin : vBlock.x - sideMargin;
    if (firstBlockingHorizontal(anchorX, pastX, yStart, boxes) !== undefined) {
      const nearEdge = dir === 1 ? vBlock.x : vBlock.x + vBlock.width;
      return (anchorX + nearEdge) * 0.5;
    }
    candidate = pastX;
  }
  return candidate;
}

interface LegPlan {
  readonly x: number;
  readonly jogY?: number;
}

function resolveLeg(
  anchorX: number,
  anchorY: number,
  position: Position,
  railY: number,
  defaultSide: 1 | -1,
  boxes: readonly LoopNodeBox[],
  sideMargin: number,
): LegPlan {
  if (position === Position.Bottom) {
    const blocker = firstBlockingVertical(anchorX, anchorY, railY, boxes);
    if (blocker === undefined) return { x: anchorX };
    const jogY = Math.max(anchorY + 6, blocker.y - Math.min(12, Math.max(4, (blocker.y - anchorY) * 0.5)));
    return { x: findClearSideX(anchorX, jogY, railY, defaultSide, boxes, sideMargin), jogY };
  }
  const dir: 1 | -1 = position === Position.Right ? 1 : position === Position.Left ? -1 : defaultSide;
  return { x: findClearSideX(anchorX, anchorY, railY, dir, boxes, sideMargin) };
}

function simplifyOrthogonalPoints(raw: readonly Point[]): readonly Point[] {
  const deduped: Point[] = [];
  for (const pt of raw) {
    const prev = deduped[deduped.length - 1];
    if (prev === undefined || Math.hypot(pt[0] - prev[0], pt[1] - prev[1]) > EPS) {
      deduped.push(pt);
    }
  }
  if (deduped.length <= 2) return deduped;
  const first = deduped[0];
  if (first === undefined) return deduped;
  const simplified: Point[] = [first];
  for (let i = 1; i < deduped.length - 1; i += 1) {
    const prev = simplified[simplified.length - 1];
    const curr = deduped[i];
    const next = deduped[i + 1];
    if (prev === undefined || curr === undefined || next === undefined) continue;
    const sameX = Math.abs(prev[0] - curr[0]) <= EPS && Math.abs(curr[0] - next[0]) <= EPS;
    const sameY = Math.abs(prev[1] - curr[1]) <= EPS && Math.abs(curr[1] - next[1]) <= EPS;
    if (!sameX && !sameY) simplified.push(curr);
  }
  const last = deduped[deduped.length - 1];
  if (last !== undefined) simplified.push(last);
  return simplified;
}

function buildRoundedOrthogonalPath(points: readonly Point[], radius: number): string {
  const first = points[0];
  if (first === undefined) return '';
  if (points.length === 1) return `M ${fmtNum(first[0])} ${fmtNum(first[1])}`;
  const commands: string[] = [`M ${fmtNum(first[0])} ${fmtNum(first[1])}`];
  for (let i = 1; i < points.length - 1; i += 1) {
    const prev = points[i - 1];
    const curr = points[i];
    const next = points[i + 1];
    if (prev === undefined || curr === undefined || next === undefined) continue;
    const lenIn = Math.hypot(curr[0] - prev[0], curr[1] - prev[1]);
    const lenOut = Math.hypot(next[0] - curr[0], next[1] - curr[1]);
    const r = Math.min(radius, lenIn * 0.5, lenOut * 0.5);
    if (r <= EPS) {
      commands.push(`L ${fmtNum(curr[0])} ${fmtNum(curr[1])}`);
      continue;
    }
    const dxIn = (curr[0] - prev[0]) / lenIn;
    const dyIn = (curr[1] - prev[1]) / lenIn;
    const dxOut = (next[0] - curr[0]) / lenOut;
    const dyOut = (next[1] - curr[1]) / lenOut;
    commands.push(`L ${fmtNum(curr[0] - dxIn * r)} ${fmtNum(curr[1] - dyIn * r)}`);
    commands.push(`Q ${fmtNum(curr[0])} ${fmtNum(curr[1])} ${fmtNum(curr[0] + dxOut * r)} ${fmtNum(curr[1] + dyOut * r)}`);
  }
  const last = points[points.length - 1];
  if (last !== undefined) commands.push(`L ${fmtNum(last[0])} ${fmtNum(last[1])}`);
  return commands.join(' ');
}

/** Today's short direct loop-back route (matches `PrometheonLoopBackEdge` in `FlowCanvas.tsx`). */
export function directLoopBackPath(input: DirectLoopRouteInput): string {
  const { sourceX, sourceY, targetX, targetY } = input;
  const radius = clampRadius(input.radius);
  const rawRailY = input.returnRailY !== undefined && Number.isFinite(input.returnRailY) ? input.returnRailY : undefined;
  const railY = Math.max(
    sourceY + LOOP_ROUTE_MIN_VERTICAL_DROP,
    targetY + LOOP_ROUTE_MIN_VERTICAL_DROP,
    rawRailY ?? Math.max(sourceY, targetY) + DIRECT_LOOP_FALLBACK_DROP,
  );
  const rightX = sourceX + DIRECT_LOOP_EXIT_OFFSET;
  return [
    `M ${String(sourceX)} ${String(sourceY)}`,
    `L ${String(rightX - radius)} ${String(sourceY)}`,
    `Q ${String(rightX)} ${String(sourceY)} ${String(rightX)} ${String(sourceY + radius)}`,
    `L ${String(rightX)} ${String(railY - radius)}`,
    `Q ${String(rightX)} ${String(railY)} ${String(rightX - radius)} ${String(railY)}`,
    `L ${String(targetX + radius)} ${String(railY)}`,
    `Q ${String(targetX)} ${String(railY)} ${String(targetX)} ${String(railY - radius)}`,
    `L ${String(targetX)} ${String(targetY)}`,
  ].join(' ');
}

/**
 * Pure under-node loop routing over the loop's node boxes. Guarantees the bottom return rail sits
 * strictly below every node in `nodeBoxes` and chooses obstacle-free vertical escape legs.
 */
export function routeLoopUnderNodes(input: LoopRouteInput): LoopRouteResult {
  const { sourceX, sourceY, targetX, targetY, nodeBoxes } = input;
  const sourcePosition = input.sourcePosition ?? Position.Right;
  const targetPosition = input.targetPosition ?? Position.Bottom;
  const clearance = Math.max(4, finiteOr(input.clearance, LOOP_ROUTE_DEFAULT_CLEARANCE));
  const sideMargin = Math.max(4, finiteOr(input.sideMargin, LOOP_ROUTE_DEFAULT_SIDE_MARGIN));
  const radius = clampRadius(input.radius);

  let lowestBottom = Number.NEGATIVE_INFINITY;
  for (const box of nodeBoxes) {
    if (Number.isFinite(box.y) && Number.isFinite(box.height)) {
      lowestBottom = Math.max(lowestBottom, box.y + box.height);
    }
  }
  const hasBoxes = Number.isFinite(lowestBottom);
  const rawRailY = input.returnRailY !== undefined && Number.isFinite(input.returnRailY) ? input.returnRailY : undefined;
  const endpointFloor = Math.max(sourceY, targetY) + LOOP_ROUTE_MIN_VERTICAL_DROP;
  const nodeFloor = hasBoxes ? lowestBottom + clearance : Number.NEGATIVE_INFINITY;
  const fallbackFloor = !hasBoxes && rawRailY === undefined ? Math.max(sourceY, targetY) + Math.max(clearance, DIRECT_LOOP_FALLBACK_DROP) : Number.NEGATIVE_INFINITY;
  const railY = round2(Math.max(endpointFloor, nodeFloor, rawRailY ?? Number.NEGATIVE_INFINITY, fallbackFloor));

  const exitLeg = resolveLeg(sourceX, sourceY, sourcePosition, railY, 1, nodeBoxes, sideMargin);
  const entryLeg = resolveLeg(targetX, targetY, targetPosition, railY, -1, nodeBoxes, sideMargin);

  const rawPoints: Point[] = [[sourceX, sourceY]];
  if (exitLeg.jogY !== undefined) {
    rawPoints.push([sourceX, exitLeg.jogY], [exitLeg.x, exitLeg.jogY]);
  } else {
    rawPoints.push([exitLeg.x, sourceY]);
  }
  rawPoints.push([exitLeg.x, railY], [entryLeg.x, railY]);
  if (entryLeg.jogY !== undefined) {
    rawPoints.push([entryLeg.x, entryLeg.jogY], [targetX, entryLeg.jogY]);
  } else {
    rawPoints.push([entryLeg.x, targetY]);
  }
  rawPoints.push([targetX, targetY]);

  const points = simplifyOrthogonalPoints(rawPoints);
  return {
    path: buildRoundedOrthogonalPath(points, radius),
    labelX: round2((exitLeg.x + entryLeg.x) * 0.5),
    labelY: railY,
    railY,
    exitX: round2(exitLeg.x),
    entryX: round2(entryLeg.x),
    points,
  };
}

function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function turnGroupLayoutDim(data: unknown, key: 'width' | 'height'): number | undefined {
  if (!isRecord(data)) return undefined;
  const layout = data['layout'];
  if (!isRecord(layout)) return undefined;
  const value = layout[key];
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined;
}

function toLoopNodeBox(node: StoreLoopNodeLike): LoopNodeBox {
  const defaultW = node.type === VISUAL_ROUTER_TYPE ? VISUAL_ROUTER_FALLBACK_WIDTH : ESTIMATED_NODE_CARD_WIDTH;
  const defaultH = node.type === VISUAL_ROUTER_TYPE ? VISUAL_ROUTER_FALLBACK_HEIGHT : ESTIMATED_NODE_CARD_HEIGHT;
  return {
    id: node.id,
    x: round2(node.internals.positionAbsolute.x),
    y: round2(node.internals.positionAbsolute.y),
    width: round2(node.measured?.width ?? node.width ?? turnGroupLayoutDim(node.data, 'width') ?? defaultW),
    height: round2(node.measured?.height ?? node.height ?? turnGroupLayoutDim(node.data, 'height') ?? defaultH),
  };
}

/** Collects the node boxes belonging to a loop edge from xyflow's `nodeLookup`. */
export function collectLoopNodeBoxes(
  nodeLookup: ReadonlyMap<string, StoreLoopNodeLike>,
  sourceId: string,
  targetId: string,
): readonly LoopNodeBox[] {
  const sourceNode = nodeLookup.get(sourceId);
  const targetNode = nodeLookup.get(targetId);
  const loopGroupId =
    targetNode?.type === LOOP_PACKAGE_TYPE
      ? targetNode.id
      : sourceNode?.parentId !== undefined && sourceNode.parentId === targetNode?.parentId
        ? sourceNode.parentId
        : sourceNode?.parentId !== undefined && targetNode?.id === sourceNode.parentId
          ? sourceNode.parentId
          : (sourceNode?.parentId ?? targetNode?.parentId);

  const collected: LoopNodeBox[] = [];
  if (loopGroupId !== undefined) {
    for (const node of nodeLookup.values()) {
      if (node.parentId === loopGroupId) collected.push(toLoopNodeBox(node));
    }
  } else if (sourceNode !== undefined && targetNode !== undefined) {
    const sourceBox = toLoopNodeBox(sourceNode);
    const targetBox = toLoopNodeBox(targetNode);
    const spanLeft = Math.min(sourceBox.x, targetBox.x);
    const spanRight = Math.max(sourceBox.x + sourceBox.width, targetBox.x + targetBox.width);
    const seen = new Set<string>([sourceBox.id ?? sourceNode.id, targetBox.id ?? targetNode.id]);
    collected.push(sourceBox);
    if (targetNode.id !== sourceNode.id) collected.push(targetBox);
    for (const node of nodeLookup.values()) {
      if (seen.has(node.id) || node.parentId !== undefined) continue;
      const box = toLoopNodeBox(node);
      if (box.x < spanRight && box.x + box.width > spanLeft) { collected.push(box); seen.add(node.id); }
    }
  } else {
    if (sourceNode !== undefined) collected.push(toLoopNodeBox(sourceNode));
    if (targetNode !== undefined && targetNode.id !== sourceNode?.id) collected.push(toLoopNodeBox(targetNode));
  }
  collected.sort((a, b) => (a.id ?? '').localeCompare(b.id ?? ''));
  return collected;
}

/** Serializes loop node boxes into a stable primitive string for Zustand `useStore` equality. */
export function serializeLoopNodeBoxes(
  nodeLookup: ReadonlyMap<string, StoreLoopNodeLike>,
  sourceId: string,
  targetId: string,
): string {
  return collectLoopNodeBoxes(nodeLookup, sourceId, targetId)
    .map((b) => `${b.id ?? ''}:${String(b.x)},${String(b.y)},${String(b.width)},${String(b.height)}`)
    .join('|');
}

/** Parses the string returned by `serializeLoopNodeBoxes` back into `LoopNodeBox[]`. */
export function parseLoopNodeBoxes(key: string): readonly LoopNodeBox[] {
  if (key.length === 0) return [];
  const boxes: LoopNodeBox[] = [];
  for (const entry of key.split('|')) {
    const colonIdx = entry.indexOf(':');
    if (colonIdx === -1) continue;
    const id = entry.slice(0, colonIdx);
    const nums = entry.slice(colonIdx + 1).split(',').map(Number);
    const [x, y, width, height] = nums;
    if (x !== undefined && y !== undefined && width !== undefined && height !== undefined && nums.every(Number.isFinite)) {
      boxes.push({ id, x, y, width, height });
    }
  }
  return boxes;
}
